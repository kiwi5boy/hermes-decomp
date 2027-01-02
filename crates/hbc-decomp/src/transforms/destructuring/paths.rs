// Array patterns read off the iterator protocol by running it.
//
// `[a, b = D] = src` runs `next` once per element until the iterator is done, takes an
// element's default where it is undefined, and closes the iterator if it is not done.
// hermesc folds all of that together: a default's test goes into the done test's
// branches, the iterator moves between registers, and in a generator the state sits in
// slots. So the statements are not matched by shape. They are run symbolically, once
// for every way through: the iterator done after 0, 1, ... elements, and each element
// that is tested undefined or not. A pattern is printed only if on every way it steps,
// evaluates, stores and closes as the statements do.
//
// A pattern inside one (`[{ v }, [a, b]] = src`) reads its element before the next step:
// a property read of an element, or an inner pattern, which was read off first and is
// one statement by then, belongs to that element.
//
// A member the pattern sets (`[o.x, o.y] = src`) is a place like a register: the nth store
// of a way goes to the nth of them, which stands for the same target on every way.
//
// Runs on registers, before inlining (F5a), where `iter.next()` with no argument is
// always the opcode: it sets `iter` to undefined when done (`for_of/steps.rs`).

use crate::ir::{
    AssignTarget, BinaryOp, Binding, Constant, Expression, PropertyKey, Statement, UnaryOp, Value,
    Visitor,
};
use std::collections::{BTreeMap, BTreeSet, HashMap};

// The ways through a pattern; past this many it is left as it is.
const MOST_WAYS: usize = 600;

// A register or an environment slot.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
enum Loc {
    Reg(u32),
    Slot(u32, u32),
}

fn loc_of(b: &Binding) -> Option<Loc> {
    match b {
        Binding::Register(r) => Some(Loc::Reg(*r)),
        Binding::ClosureVar { level, slot, .. } => Some(Loc::Slot(*level, *slot)),
        Binding::Variable(_) => None,
    }
}

fn loc_in(e: &Expression) -> Option<Loc> {
    match e {
        Expression::Value(Value::Binding(b)) => loc_of(b),
        _ => None,
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Val {
    Undefined,
    // The iterator, not done.
    Iter,
    // What the pattern takes apart.
    Source,
    // The element of this index, as `next` gave it.
    Elem(usize),
    Bool(bool),
    // A value the statements compute (`Way::made`).
    Made(usize),
    // An array of every element from here on.
    Rest,
    // What the inner pattern computed as this `Made` gives its binding of this number.
    Part(usize, usize),
}

#[derive(Clone)]
struct Made {
    // With the values it reads that are `Made` in place.
    value: Expression,
    // How many elements had been stepped to when it was computed.
    after: usize,
    // It does something, or reads what could change: used at most once, in order.
    counts: bool,
    // It may do something: used.
    acts: bool,
    // The pattern `value` is taken apart by.
    inner: Option<AssignTarget>,
}

#[derive(Clone)]
struct Way {
    at: BTreeMap<Loc, Val>,
    // How many elements `next` was asked for, and whether the last said done.
    steps: usize,
    done: bool,
    // Element -> whether it is undefined, where the statements test it.
    undefined: BTreeMap<usize, bool>,
    made: Vec<Made>,
    closed: bool,
    // The iterator ran out filling the rest element's array, `steps` elements before it.
    rested: bool,
    // The members set, in order.
    members: Vec<MemberStore>,
}

#[derive(Clone)]
struct MemberStore {
    // How many elements had been stepped to, and values computed, when it was set.
    after: usize,
    made: usize,
    // The values computed for its object and its key.
    reads: Vec<usize>,
}

// The register that stands for the `k`th member set.
fn member_register(k: usize) -> u32 {
    u32::MAX - k as u32
}

impl Way {
    fn missing(&self, i: usize) -> bool {
        self.steps <= i || (self.done && !self.rested && self.steps == i + 1)
    }
}

struct Run<'a> {
    source: &'a Expression,
    ways: usize,
    bindings: &'a mut BTreeMap<Loc, Binding>,
    // The elements a slot or register held at some time.
    held: BTreeMap<Loc, BTreeSet<usize>>,
    // What each member store sets.
    members: Vec<AssignTarget>,
}

type Refused = &'static str;

impl Run<'_> {
    fn value(&self, way: &Way, e: &Expression) -> Option<Val> {
        match e {
            Expression::Value(Value::Constant(Constant::Undefined)) => Some(Val::Undefined),
            Expression::Value(Value::Constant(Constant::Bool(b))) => Some(Val::Bool(*b)),
            Expression::Value(Value::Binding(Binding::Variable(_))) if e == self.source => {
                Some(Val::Source)
            }
            _ => loc_in(e).and_then(|l| way.at.get(&l)).copied(),
        }
    }

    // A condition on each way it can go.
    fn test(&mut self, way: Way, e: &Expression) -> Result<Vec<(Way, bool)>, Refused> {
        match e {
            Expression::Unary {
                op: UnaryOp::Not,
                operand,
            } => Ok(self
                .test(way, operand)?
                .into_iter()
                .map(|(w, b)| (w, !b))
                .collect()),
            Expression::Binary {
                op: op @ (BinaryOp::Or | BinaryOp::And | BinaryOp::LogicalOr | BinaryOp::LogicalAnd),
                left,
                right,
            } => {
                let mut out = Vec::new();
                for (w, b) in self.test(way, left)? {
                    if b == matches!(op, BinaryOp::Or | BinaryOp::LogicalOr) {
                        out.push((w, b));
                    } else {
                        out.extend(self.test(w, right)?);
                    }
                }
                Ok(out)
            }
            Expression::Binary {
                op: op @ (BinaryOp::StrictEq | BinaryOp::StrictNeq),
                left,
                right,
            } => {
                let (a, b) = (self.value(&way, left), self.value(&way, right));
                let other = match (a, b) {
                    (Some(Val::Undefined), Some(o)) | (Some(o), Some(Val::Undefined)) => o,
                    _ => return Err("a test of something else"),
                };
                let equal = matches!(op, BinaryOp::StrictEq);
                match other {
                    Val::Undefined => Ok(vec![(way, equal)]),
                    Val::Iter => Ok(vec![(way, !equal)]),
                    Val::Elem(i) => {
                        if let Some(&u) = way.undefined.get(&i) {
                            return Ok(vec![(way, u == equal)]);
                        }
                        self.ways += 1;
                        if self.ways > MOST_WAYS {
                            return Err("too many ways through");
                        }
                        let mut out = Vec::new();
                        for u in [true, false] {
                            let mut w = way.clone();
                            w.undefined.insert(i, u);
                            out.push((w, u == equal));
                        }
                        Ok(out)
                    }
                    _ => Err("a test of something else"),
                }
            }
            _ => match self.value(&way, e) {
                Some(Val::Bool(b)) => Ok(vec![(way, b)]),
                _ => Err("a test of something else"),
            },
        }
    }

    fn set(&mut self, way: &mut Way, b: &Binding, v: Val) -> Result<(), Refused> {
        let l = loc_of(b).ok_or("a store of a named variable")?;
        self.bindings.entry(l).or_insert_with(|| b.clone());
        if let Val::Elem(i) = v {
            self.held.entry(l).or_default().insert(i);
        }
        way.at.insert(l, v);
        Ok(())
    }

    // `e` with what this way knows of its registers in place.
    fn compute(&self, way: &Way, e: &Expression) -> Result<Made, Refused> {
        struct Put<'w> {
            way: &'w Way,
            refused: Option<Refused>,
        }
        impl crate::ir::MutVisitor for Put<'_> {
            fn visit_expression(&mut self, e: &mut Expression) {
                if let Some(v) = loc_in(e).and_then(|l| self.way.at.get(&l)) {
                    match v {
                        Val::Undefined => {
                            *e = Expression::Value(Value::Constant(Constant::Undefined))
                        }
                        Val::Bool(b) => *e = Expression::Value(Value::Constant(Constant::Bool(*b))),
                        Val::Made(m) => *e = marked(*m, self.way.made[*m].value.clone()),
                        Val::Elem(i) => *e = element(*i),
                        Val::Source => {}
                        Val::Iter | Val::Rest => {
                            self.refused = Some("the iterator is used otherwise")
                        }
                        Val::Part(..) => self.refused = Some("a value of an inner pattern's"),
                    }
                    return;
                }
                if matches!(
                    e,
                    Expression::Assignment { .. } | Expression::Unknown { .. }
                ) {
                    self.refused = Some("a value with a store in it");
                }
                self.walk_expression(e);
            }
        }
        use crate::ir::MutVisitor;
        let mut value = e.clone();
        let mut put = Put { way, refused: None };
        put.visit_expression(&mut value);
        match put.refused {
            Some(why) => Err(why),
            None => Ok(Made {
                counts: !quiet(e),
                acts: !quiet(e) && !matches!(e, Expression::Value(_)),
                value,
                after: way.steps,
                inner: None,
            }),
        }
    }

    // `o.x = v` or `o[k] = v`.
    fn set_member(
        &mut self,
        mut way: Way,
        target: &AssignTarget,
        value: &Expression,
    ) -> Result<Way, Refused> {
        let v = match self.value(&way, value) {
            Some(Val::Iter | Val::Bool(_) | Val::Source) => return Err("a member set otherwise"),
            Some(v) => v,
            None => {
                let made = self.compute(&way, value)?;
                way.made.push(made);
                Val::Made(way.made.len() - 1)
            }
        };
        let mut reads = Vec::new();
        let mut put = |e: &Expression| -> Result<Expression, Refused> {
            let mut e = self.compute(&way, e)?.value;
            unmark(&mut e, &mut reads);
            let mut unfit = Unfit(None);
            unfit.visit_expression(&e);
            match unfit.0 {
                Some(why) => Err(why),
                None => Ok(e),
            }
        };
        let target = match target {
            AssignTarget::Member {
                object,
                property,
                own,
            } => AssignTarget::Member {
                object: put(object)?,
                property: property.clone(),
                own: *own,
            },
            AssignTarget::Index { object, key } => AssignTarget::Index {
                object: put(object)?,
                key: put(key)?,
            },
            _ => return Err("a statement beside the protocol"),
        };
        let k = way.members.len();
        match self.members.get(k) {
            Some(t) if *t != target => return Err("members set in another order by way"),
            Some(_) => {}
            None => self.members.push(target),
        }
        way.members.push(MemberStore {
            after: way.steps,
            made: way.made.len(),
            reads,
        });
        self.set(&mut way, &Binding::Register(member_register(k)), v)?;
        Ok(way)
    }

    fn run(&mut self, ways: Vec<Way>, stmts: &[Statement]) -> Result<Vec<Way>, Refused> {
        let mut ways = ways;
        for s in stmts {
            let mut next = Vec::new();
            for way in ways {
                next.extend(self.one(way, s)?);
            }
            ways = next;
        }
        Ok(ways)
    }

    fn one(&mut self, mut way: Way, s: &Statement) -> Result<Vec<Way>, Refused> {
        match s {
            Statement::Comment(_) => Ok(vec![way]),
            Statement::Block(list) => self.run(vec![way], list),
            Statement::If {
                condition,
                then_body,
                else_body,
            } => {
                let mut out = Vec::new();
                for (w, b) in self.test(way, condition)? {
                    out.extend(self.run(vec![w], if b { then_body } else { else_body })?);
                }
                Ok(out)
            }
            Statement::TryCatch {
                try_body,
                catch_body,
                finally_body,
                ..
            } if finally_body.is_empty() && closes_and_rethrows(catch_body) => {
                self.run(vec![way], try_body)
            }
            // The same folded to a `finally` (`fold_awaited`), which runs on the way on too.
            Statement::TryCatch {
                try_body,
                catch_body,
                finally_body,
                ..
            } if catch_body.is_empty() && closes(finally_body) => {
                let ways = self.run(vec![way], try_body)?;
                self.run(ways, finally_body)
            }
            Statement::While { condition, body } if is_true(condition) => {
                Ok(vec![self.fill(way, body)?])
            }
            Statement::Expr(e) => match protocol_call(e) {
                Some((it, "return")) => {
                    let l = loc_of(it).ok_or("the iterator in a variable")?;
                    if way.at.get(&l) != Some(&Val::Iter) || way.closed {
                        return Err("closes something else");
                    }
                    way.closed = true;
                    Ok(vec![way])
                }
                Some((it, _)) => self.step(way, it, None),
                None => Err("a call beside the protocol"),
            },
            Statement::Assign {
                target: AssignTarget::Binding(b),
                value,
            } => {
                if let Some((it, "next")) = protocol_call(value) {
                    return self.step(way, it, Some(b));
                }
                if let Some(v) = self.value(&way, value) {
                    self.set(&mut way, b, v)?;
                    return Ok(vec![way]);
                }
                if is_test(value) {
                    if let Ok(tested) = self.test(way.clone(), value) {
                        let mut out = Vec::new();
                        for (mut w, t) in tested {
                            self.set(&mut w, b, Val::Bool(t))?;
                            out.push(w);
                        }
                        return Ok(out);
                    }
                }
                let made = self.compute(&way, value)?;
                way.made.push(made);
                let v = Val::Made(way.made.len() - 1);
                self.set(&mut way, b, v)?;
                Ok(vec![way])
            }
            Statement::Assign {
                target:
                    target @ (AssignTarget::DestructuringArray(_)
                    | AssignTarget::DestructuringArrayRest { .. }),
                value,
            } => {
                let inner = inner_bindings(target).ok_or("an inner pattern with a default")?;
                let mut made = self.compute(&way, value)?;
                made.counts = true;
                made.acts = true;
                made.inner = Some(target.clone());
                way.made.push(made);
                let m = way.made.len() - 1;
                for (k, b) in inner.iter().enumerate() {
                    self.set(&mut way, b, Val::Part(m, k))?;
                }
                Ok(vec![way])
            }
            Statement::Assign {
                target: target @ (AssignTarget::Member { .. } | AssignTarget::Index { .. }),
                value,
            } => Ok(vec![self.set_member(way, target, value)?]),
            _ => Err("a statement beside the protocol"),
        }
    }

    // `while (true) { v = iter.next(); if (iter === undefined) break; a[i] = v; i = i + 1; }`
    // with `a = []` and `i = 0`: the rest element.
    fn fill(&mut self, mut way: Way, body: &[Statement]) -> Result<Way, Refused> {
        const NOT: Refused = "a loop that fills no rest element";
        if way.done || way.closed || way.rested {
            return Err(NOT);
        }
        let list: Vec<&Statement> = body
            .iter()
            .filter(|s| !matches!(s, Statement::Comment(_)))
            .collect();
        let Some((
            Statement::If {
                condition,
                then_body,
                else_body,
            },
            front,
        )) = list.split_last()
        else {
            return Err(NOT);
        };
        // The step, and copies.
        let mut stepped: Option<Loc> = None;
        let mut written: BTreeSet<Loc> = BTreeSet::new();
        let mut inner = way.clone();
        for s in front {
            let Statement::Assign {
                target: AssignTarget::Binding(b),
                value,
            } = s
            else {
                return Err(NOT);
            };
            let l = loc_of(b).ok_or(NOT)?;
            written.insert(l);
            self.bindings.entry(l).or_insert_with(|| b.clone());
            match protocol_call(value) {
                Some((it, "next")) if stepped.is_none() => {
                    if loc_of(it).and_then(|i| inner.at.get(&i)) != Some(&Val::Iter) {
                        return Err(NOT);
                    }
                    stepped = Some(l);
                    inner.at.insert(l, Val::Elem(usize::MAX));
                }
                _ => {
                    let v = match self.value(&inner, value) {
                        Some(v) => v,
                        None if is_test(value) => match self.test(inner.clone(), value)?.as_slice()
                        {
                            [(_, t)] => Val::Bool(*t),
                            _ => return Err(NOT),
                        },
                        // A copy of something else, which nothing after may read.
                        None if quiet(value) => {
                            inner.at.remove(&l);
                            continue;
                        }
                        None => return Err(NOT),
                    };
                    inner.at.insert(l, v);
                }
            }
        }
        stepped.ok_or(NOT)?;
        // While there are elements, the test goes on to the store.
        let goes = match self.test(inner.clone(), condition)?.as_slice() {
            [(_, t)] => *t,
            _ => return Err(NOT),
        };
        let (stores, stops) = if goes {
            (then_body, else_body)
        } else {
            (else_body, then_body)
        };
        let breaks = stops.iter().any(|s| matches!(s, Statement::Break(None)))
            && stops
                .iter()
                .all(|s| matches!(s, Statement::Break(None) | Statement::Comment(_)));
        let mut stores = stores
            .iter()
            .filter(|s| !matches!(s, Statement::Comment(_) | Statement::Continue(None)));
        let Some(Statement::Assign {
            target: AssignTarget::Index { object, key },
            value,
        }) = stores.next()
        else {
            return Err(NOT);
        };
        let Some(Statement::Assign {
            target: AssignTarget::Binding(next),
            value:
                Expression::Binary {
                    op: BinaryOp::Add,
                    left,
                    right,
                },
        }) = stores.next()
        else {
            return Err(NOT);
        };
        let index = loc_in(key).ok_or(NOT)?;
        let is = |l: Option<Loc>, want: &dyn Fn(&Expression) -> bool| matches!(l.and_then(|l| inner.at.get(&l)), Some(Val::Made(m)) if want(&way.made[*m].value));
        let number = |e: &Expression, n: i32| match e {
            Expression::Value(Value::Constant(Constant::Integer(k))) => *k == n,
            Expression::Value(Value::Constant(Constant::Number(k))) => *k == f64::from(n),
            _ => false,
        };
        let one = number(right, 1) || is(loc_in(right), &|e| number(e, 1));
        let fills = breaks
            && stores.next().is_none()
            && self.value(&inner, value) == Some(Val::Elem(usize::MAX))
            && is(loc_in(object), &is_empty_array)
            && is(Some(index), &|e| number(e, 0))
            && loc_of(next)
                .and_then(|n| (n == index).then_some(n))
                .is_some()
            && self.value(&inner, left) == self.value(&inner, key)
            && one;
        if !fills {
            return Err(NOT);
        }
        let array = loc_in(object).and_then(|l| way.at.get(&l)).copied();
        for v in way.at.values_mut() {
            if Some(*v) == array {
                *v = Val::Rest;
            } else if *v == Val::Iter {
                *v = Val::Undefined;
            }
        }
        // What the last round leaves in the rest is nothing a pattern has.
        written.insert(index);
        for l in written {
            way.at.remove(&l);
        }
        way.done = true;
        way.rested = true;
        Ok(way)
    }

    fn step(
        &mut self,
        way: Way,
        it: &Binding,
        into: Option<&Binding>,
    ) -> Result<Vec<Way>, Refused> {
        let l = loc_of(it).ok_or("the iterator in a variable")?;
        if way.at.get(&l) != Some(&Val::Iter) || way.closed || way.done {
            return Err("steps something else");
        }
        self.ways += 1;
        if self.ways > MOST_WAYS {
            return Err("too many ways through");
        }
        let mut more = way.clone();
        more.steps += 1;
        let mut done = more.clone();
        done.done = true;
        // Every copy: the opcode writes one register, but the step does not show that
        // write, so copies of it are merged by now, and hermesc tests and closes only
        // the one just stepped.
        for v in done.at.values_mut() {
            if *v == Val::Iter {
                *v = Val::Undefined;
            }
        }
        if let Some(b) = into {
            self.set(&mut more, b, Val::Elem(way.steps))?;
            self.set(&mut done, b, Val::Undefined)?;
        }
        Ok(vec![more, done])
    }
}

// Stand-ins inside a computed value: an element, by index, and the value computed
// `m`th, so its place and its number of uses can be read off afterwards.
const ELEMENT: &str = "__pattern_element";
const MADE: &str = "__pattern_made";

fn element(i: usize) -> Expression {
    Expression::Unknown {
        opcode: ELEMENT.into(),
        operands: vec![i.to_string()],
    }
}

fn marked(m: usize, value: Expression) -> Expression {
    Expression::Call {
        callee: Box::new(Expression::Unknown {
            opcode: MADE.into(),
            operands: vec![m.to_string()],
        }),
        arguments: vec![value],
    }
}

// Why a member's object or key cannot be written in the pattern: an element stands in it,
// or a new object does, which something else may hold too.
struct Unfit(Option<Refused>);
impl<'a> Visitor<'a> for Unfit {
    fn visit_expression(&mut self, e: &'a Expression) {
        match e {
            Expression::Unknown { .. } => self.0 = Some("a member of an element is set"),
            Expression::Object { .. } | Expression::Array { .. } | Expression::Function { .. } => {
                self.0 = Some("a member of an object made here is set");
            }
            _ => self.walk_expression(e),
        }
    }
}

// Strips the marks, noting each in the order its value is computed.
fn unmark(e: &mut Expression, seen: &mut Vec<usize>) {
    struct Strip<'s>(&'s mut Vec<usize>);
    impl crate::ir::MutVisitor for Strip<'_> {
        fn visit_expression(&mut self, e: &mut Expression) {
            if let Expression::Call { callee, arguments } = e {
                if let Expression::Unknown { opcode, operands } = callee.as_ref() {
                    if opcode == MADE {
                        let m = operands[0].parse().unwrap_or(usize::MAX);
                        let mut inner = arguments
                            .pop()
                            .unwrap_or(Expression::Value(Value::Constant(Constant::Undefined)));
                        self.visit_expression(&mut inner);
                        self.0.push(m);
                        *e = inner;
                        return;
                    }
                }
            }
            self.walk_expression(e);
        }
    }
    use crate::ir::MutVisitor;
    Strip(seen).visit_expression(e);
}

// Computing it does nothing, and gives the same wherever it is done.
fn quiet(e: &Expression) -> bool {
    match e {
        Expression::Value(v) => !matches!(
            v,
            Value::Binding(Binding::ClosureVar { .. } | Binding::Variable(_))
        ),
        Expression::Function { .. } => true,
        Expression::Member { object, .. } => {
            matches!(object.as_ref(), Expression::Value(Value::Global))
        }
        Expression::Array { elements } => elements.is_empty(),
        Expression::Object { properties } => properties.is_empty(),
        _ => false,
    }
}

fn is_true(e: &Expression) -> bool {
    matches!(e, Expression::Value(Value::Constant(Constant::Bool(true))))
}

fn is_empty_array(e: &Expression) -> bool {
    matches!(e, Expression::Array { elements } if elements.is_empty())
}

fn is_test(e: &Expression) -> bool {
    match e {
        Expression::Unary {
            op: UnaryOp::Not, ..
        } => true,
        Expression::Binary { op, .. } => matches!(
            op,
            BinaryOp::StrictEq
                | BinaryOp::StrictNeq
                | BinaryOp::Or
                | BinaryOp::And
                | BinaryOp::LogicalOr
                | BinaryOp::LogicalAnd
        ),
        _ => false,
    }
}

// `it.next()` or `it.return()`, the opcodes'.
fn protocol_call(e: &Expression) -> Option<(&Binding, &str)> {
    let Expression::Call { callee, arguments } = e else {
        return None;
    };
    let Expression::Member {
        object,
        property: PropertyKey::Ident(p),
        optional: false,
    } = callee.as_ref()
    else {
        return None;
    };
    let Expression::Value(Value::Binding(b)) = object.as_ref() else {
        return None;
    };
    (arguments.is_empty() && (p == "next" || p == "return")).then_some((b, p.as_str()))
}

// The catch around code of a pattern that can throw: it closes the iterator if it is
// not done, and rethrows.
fn closes_and_rethrows(body: &[Statement]) -> bool {
    fn throws(list: &[Statement]) -> bool {
        match list.last() {
            Some(Statement::Throw(_)) => true,
            Some(Statement::If {
                then_body,
                else_body,
                ..
            }) => throws(then_body) && throws(else_body),
            _ => false,
        }
    }
    throws(body) && closes(body)
}

// A list that closes an iterator, on some way through it, and does nothing else.
fn closes(body: &[Statement]) -> bool {
    let mut closes = false;
    only_closes(body, &mut closes) && closes
}

fn only_closes(list: &[Statement], closes: &mut bool) -> bool {
    list.iter().all(|s| match s {
        Statement::Comment(_) | Statement::Throw(_) => true,
        Statement::Assign {
            target: AssignTarget::Binding(_),
            value: Expression::Value(_),
        } => true,
        Statement::Expr(e) => {
            let close = matches!(protocol_call(e), Some((_, "return")));
            *closes |= close;
            close
        }
        Statement::If {
            then_body,
            else_body,
            ..
        } => only_closes(then_body, closes) && only_closes(else_body, closes),
        // One round, where the close is a block jumped out of.
        Statement::While { condition, body } => {
            is_true(condition) && breaks(body) && only_closes(body, closes)
        }
        Statement::Break(None) => true,
        _ => false,
    })
}

fn breaks(list: &[Statement]) -> bool {
    match list.last() {
        Some(Statement::Break(None)) => true,
        Some(Statement::If {
            then_body,
            else_body,
            ..
        }) => breaks(then_body) && breaks(else_body),
        _ => false,
    }
}

// What a pattern binds, in order; none when something in it is computed or is no
// register or slot.
fn inner_bindings(t: &AssignTarget) -> Option<Vec<Binding>> {
    fn walk(t: &AssignTarget, out: &mut Vec<Binding>) -> Option<()> {
        match t {
            AssignTarget::Binding(b) => out.push(b.clone()),
            AssignTarget::DestructuringArray(items) => list(items, out)?,
            AssignTarget::DestructuringArrayRest { elements, rest } => {
                list(elements, out)?;
                walk(rest, out)?;
            }
            AssignTarget::DestructuringObject(props) => {
                for (_, t, default) in props {
                    if !default.as_ref().is_none_or(quiet_alone) {
                        return None;
                    }
                    walk(t, out)?;
                }
            }
            _ => return None,
        }
        Some(())
    }
    fn list(
        items: &[Option<(AssignTarget, Option<Expression>)>],
        out: &mut Vec<Binding>,
    ) -> Option<()> {
        for (t, default) in items.iter().flatten() {
            if !default.as_ref().is_none_or(quiet_alone) {
                return None;
            }
            walk(t, out)?;
        }
        Some(())
    }
    // Quiet, and no register's value, which the statements around may change.
    fn quiet_alone(e: &Expression) -> bool {
        quiet(e) && !matches!(e, Expression::Value(Value::Binding(_)))
    }
    let mut out = Vec::new();
    walk(t, &mut out)?;
    Some(out)
}

// The same pattern, its bindings those of `to`; one with none is a hole.
fn rebound(
    t: &AssignTarget,
    to: &mut dyn Iterator<Item = Option<Binding>>,
) -> Option<AssignTarget> {
    type Items = Vec<Option<(AssignTarget, Option<Expression>)>>;
    fn list(items: &Items, to: &mut dyn Iterator<Item = Option<Binding>>) -> Items {
        items
            .iter()
            .map(|e| {
                let (t, default) = e.as_ref()?;
                Some((rebound(t, to)?, default.clone()))
            })
            .collect()
    }
    Some(match t {
        AssignTarget::Binding(b) => AssignTarget::Binding(to.next().flatten().unwrap_or(b.clone())),
        AssignTarget::DestructuringArray(items) => {
            AssignTarget::DestructuringArray(list(items, to))
        }
        AssignTarget::DestructuringArrayRest { elements, rest } => {
            AssignTarget::DestructuringArrayRest {
                elements: list(elements, to),
                rest: Box::new(rebound(rest, to)?),
            }
        }
        AssignTarget::DestructuringObject(props) => AssignTarget::DestructuringObject(
            props
                .iter()
                .map(|(k, t, default)| Some((k.clone(), rebound(t, to)?, default.clone())))
                .collect::<Option<_>>()?,
        ),
        _ => return None,
    })
}

// How often each register or slot is read.
#[derive(Default)]
pub struct Reads(HashMap<Loc, usize>);

impl Reads {
    pub fn of(stmts: &[Statement]) -> Self {
        let mut reads = Reads::default();
        for s in stmts {
            reads.visit_statement(s);
        }
        reads
    }

    // `gone` became `new`.
    pub fn replaced(&mut self, gone: &[Statement], new: &[Statement]) {
        for (l, n) in Reads::of(gone).0 {
            let e = self.0.entry(l).or_default();
            *e = e.saturating_sub(n);
        }
        new.iter().for_each(|s| self.visit_statement(s));
    }

    // How often what `e` names is read.
    pub fn count(&self, e: &Expression) -> usize {
        loc_in(e).map_or(0, |l| self.get(l))
    }

    fn get(&self, l: Loc) -> usize {
        self.0.get(&l).copied().unwrap_or(0)
    }
}

impl<'a> Visitor<'a> for Reads {
    fn visit_expression(&mut self, e: &'a Expression) {
        if let Some(l) = loc_in(e) {
            *self.0.entry(l).or_default() += 1;
        }
        self.walk_expression(e);
    }
}

// Where a pattern ends: the close, or the loop that fills its rest element.
fn closes_in(s: &Statement) -> bool {
    match s {
        Statement::While { condition, body } => {
            is_true(condition)
                && body.iter().any(|s| {
                    matches!(s, Statement::Assign { value, .. }
                        if matches!(protocol_call(value), Some((_, "next"))))
                })
        }
        Statement::Expr(e) => matches!(protocol_call(e), Some((_, "return"))),
        Statement::If {
            then_body,
            else_body,
            ..
        } => then_body.iter().chain(else_body).any(closes_in),
        Statement::Block(list) => list.iter().any(closes_in),
        Statement::TryCatch {
            try_body,
            catch_body,
            finally_body,
            ..
        } => try_body.iter().any(closes_in) || (catch_body.is_empty() && closes(finally_body)),
        _ => false,
    }
}

// The pattern that `stmts` starts with, `iter = source[Symbol.iterator]()` its first
// statement: how many statements it is, and what they become. `all` is every read of
// the function's.
pub fn read(
    stmts: &[Statement],
    iter: u32,
    source: &Expression,
    all: &Reads,
) -> Result<(usize, Vec<Statement>), Refused> {
    let end = 1 + stmts
        .iter()
        .skip(1)
        .position(closes_in)
        .ok_or("no close at this level")?;
    let range = &stmts[1..=end];

    let mut bindings = BTreeMap::new();
    bindings.insert(Loc::Reg(iter), Binding::Register(iter));
    let mut run = Run {
        source,
        ways: 0,
        bindings: &mut bindings,
        held: BTreeMap::new(),
        members: Vec::new(),
    };
    let mut start = Way {
        at: BTreeMap::new(),
        steps: 0,
        done: false,
        undefined: BTreeMap::new(),
        made: Vec::new(),
        closed: false,
        rested: false,
        members: Vec::new(),
    };
    if let Some(l) = loc_in(source) {
        start.at.insert(l, Val::Source);
    }
    start.at.insert(Loc::Reg(iter), Val::Iter);
    let ways = run.run(vec![start], range)?;
    let held = run.held;
    let members = run.members;
    if ways.iter().any(|w| w.members.len() != members.len()) {
        return Err("a member set on some ways only");
    }
    if ways.iter().any(|w| w.closed == w.done) {
        return Err("a way out leaves the iterator open");
    }
    let count = ways.iter().map(|w| w.steps).max().unwrap_or(0);
    // A way that is not done steps through every element.
    let whole = |w: &&Way| !w.done || w.rested;
    let rests = ways.iter().any(|w| w.rested);
    if (count == 0 && !rests)
        || ways
            .iter()
            .filter(whole)
            .any(|w| w.steps != count || w.rested != rests)
    {
        return Err("the ways through step differently");
    }

    // What each place holds after, that something outside reads or may read.
    let inside = Reads::of(&stmts[..=end]);
    let mut wanted: Vec<Loc> = Vec::new();
    let mut unread: Vec<Loc> = Vec::new();
    for &l in bindings.keys() {
        if all.get(l) > inside.get(l) {
            wanted.push(l);
        } else {
            unread.push(l);
        }
    }

    let mut out = Pattern {
        elements: vec![None; count],
        defaults: vec![None; count],
        inner: vec![None; count],
        before: Vec::new(),
        after: Vec::new(),
        used: vec![BTreeSet::new(); ways.len()],
        rest: None,
    };
    // The last register an element was copied to: only dead copies read the first ones.
    wanted.sort_by_key(|l| match l {
        Loc::Reg(r) => std::cmp::Reverse(*r),
        Loc::Slot(..) => std::cmp::Reverse(0),
    });
    // A slot is stored before a later default runs, which may read it by a call; with no
    // such default the register reads better.
    if ways.iter().any(|w| w.made.iter().any(|m| m.counts)) {
        wanted.sort_by_key(|l| matches!(l, Loc::Reg(_)));
    }
    // First: a register that holds the element too is then a copy of the member, refused
    // below, and not the reverse.
    let of_member = |l: &Loc| matches!(l, Loc::Reg(r) if u32::MAX - r < members.len() as u32);
    wanted.retain(|l| !of_member(l));
    unread.retain(|l| !of_member(l));
    for k in 0..members.len() {
        let l = Loc::Reg(member_register(k));
        out.place(l, &bindings[&l], &ways, source)?;
        out.member_in_order(k, &ways)?;
    }
    for &l in &wanted {
        out.place(l, &bindings[&l], &ways, source)?;
    }
    // A slot nothing here reads may be a variable a closure reads. The protocol's own:
    // the iterator, the done flag, and the one each element passes through.
    for &l in unread.iter().filter(|l| matches!(l, Loc::Slot(..))) {
        let own = ways
            .iter()
            .any(|w| matches!(w.at.get(&l), Some(Val::Iter | Val::Bool(_) | Val::Source)));
        let passes = held.get(&l).is_some_and(|h| h.len() > 1)
            && (0..count).all(|i| i + 1 < count || out.binds(i));
        if !own && !passes {
            out.place(l, &bindings[&l], &ways, source)?;
        }
    }
    // A default of an element nothing reads still runs: any register it went through.
    for &l in unread.iter().filter(|l| matches!(l, Loc::Reg(_))) {
        if out.all_used(&ways) {
            break;
        }
        let kept = out.clone();
        let held_default = ways
            .iter()
            .any(|w| matches!(w.at.get(&l), Some(Val::Made(_) | Val::Part(..))));
        if held_default && out.place(l, &bindings[&l], &ways, source).is_err() {
            out = kept;
        }
    }
    if !out.all_used(&ways) {
        return Err("something is computed that no default is");
    }
    if rests && out.rest.is_none() {
        return Err("a rest element nothing reads");
    }
    if !(0..count).any(|i| out.binds(i)) && !rests {
        return Err("nothing is bound");
    }
    out.members_apart(&ways)?;
    let mut new = out.statements(source)?;
    if !members.is_empty() {
        put_members(&mut new, &members)?;
    }
    Ok((end + 1, new))
}

// The members in place of the registers that stand for them. One anywhere but as an
// element or the rest would read the member back.
fn put_members(stmts: &mut [Statement], members: &[AssignTarget]) -> Result<(), Refused> {
    let member = |b: &Binding| match b {
        Binding::Register(r) => members.get((u32::MAX - r) as usize),
        _ => None,
    };
    let put = |t: &mut AssignTarget| {
        if let AssignTarget::Binding(b) = t {
            if let Some(m) = member(b) {
                *t = m.clone();
            }
        }
    };
    for s in stmts.iter_mut() {
        match s {
            Statement::Assign {
                target: AssignTarget::DestructuringArray(items),
                ..
            } => items.iter_mut().flatten().for_each(|(t, _)| put(t)),
            Statement::Assign {
                target: AssignTarget::DestructuringArrayRest { elements, rest },
                ..
            } => {
                elements.iter_mut().flatten().for_each(|(t, _)| put(t));
                put(rest);
            }
            _ => {}
        }
    }
    struct Left<'m>(&'m dyn Fn(&Binding) -> bool, bool);
    impl<'a> Visitor<'a> for Left<'_> {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(b)) = e {
                self.1 |= (self.0)(b);
            }
            self.walk_expression(e);
        }
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if let AssignTarget::Binding(b) = t {
                self.1 |= (self.0)(b);
            }
            self.walk_assign_target(t);
        }
    }
    let is_member = |b: &Binding| member(b).is_some();
    let mut left = Left(&is_member, false);
    stmts.iter().for_each(|s| left.visit_statement(s));
    match left.1 {
        true => Err("a member set is no element of its own"),
        false => Ok(()),
    }
}

// The pattern an element is taken apart by.
#[derive(Clone)]
enum Inner {
    // The properties read of it: which `Made` each is, by way, its name and its binding.
    Object(Vec<(Vec<usize>, String, Binding)>),
    // An inner pattern as it was read off, by way the `Made` it is, and the binding each
    // of its own got.
    Whole(Vec<usize>, AssignTarget, Vec<Option<Binding>>),
}

// The value a property is read of, as `compute` wrote it.
fn holder(e: &Expression) -> Option<Val> {
    match e {
        Expression::Value(Value::Constant(Constant::Undefined)) => Some(Val::Undefined),
        Expression::Unknown { opcode, operands } if opcode == ELEMENT => {
            operands[0].parse().ok().map(Val::Elem)
        }
        Expression::Call { callee, .. } => match callee.as_ref() {
            Expression::Unknown { opcode, operands } if opcode == MADE => {
                operands[0].parse().ok().map(Val::Made)
            }
            _ => None,
        },
        _ => None,
    }
}

#[derive(Clone)]
struct Pattern {
    elements: Vec<Option<Binding>>,
    defaults: Vec<Option<Expression>>,
    // An element is bound or taken apart.
    inner: Vec<Option<Inner>>,
    before: Vec<Statement>,
    after: Vec<Statement>,
    rest: Option<Binding>,
    // By way: the element whose default holds a computed value, and the value.
    used: Vec<BTreeSet<(usize, usize)>>,
}

impl Pattern {
    fn binds(&self, i: usize) -> bool {
        self.elements[i].is_some() || self.inner[i].is_some()
    }

    // The element, or the rest, that the `k`th member gets.
    fn member_at(&self, k: usize) -> Option<usize> {
        let is = |b: &Option<Binding>| *b == Some(Binding::Register(member_register(k)));
        let at = self.elements.iter().position(is);
        at.or(is(&self.rest).then_some(self.elements.len()))
    }

    // A pattern computes the object before it steps, and stores before it steps again.
    fn member_in_order(&mut self, k: usize, ways: &[Way]) -> Result<(), Refused> {
        const NOT: Refused = "a member set out of order";
        let i = self
            .member_at(k)
            .ok_or("a member set is no element of its own")?;
        for (w, used) in ways.iter().zip(&mut self.used) {
            let m = &w.members[k];
            if m.after > i + 1 {
                return Err(NOT);
            }
            for &r in &m.reads {
                let made = &w.made[r];
                // A captured variable read once for two members: hermesc does that only
                // where nothing in between can set it, so each may read it.
                if !made.acts {
                    continue;
                }
                if made.after != i.min(w.steps) || used.iter().any(|u| u.1 == r) {
                    return Err(NOT);
                }
                used.insert((i, r));
            }
        }
        Ok(())
    }

    // Each member is set after what its element computes, and before what a later one does.
    fn members_apart(&self, ways: &[Way]) -> Result<(), Refused> {
        for (w, used) in ways.iter().zip(&self.used) {
            let mut last = None;
            for (k, m) in w.members.iter().enumerate() {
                let i = self.member_at(k);
                if i.is_none() || i <= last {
                    return Err("members set in another order than their elements");
                }
                last = i;
                if used
                    .iter()
                    .any(|&(e, made)| (Some(e) > i) != (made >= m.made))
                {
                    return Err("a member set out of order");
                }
            }
        }
        Ok(())
    }

    // `l` holds a property of an element, or what an inner pattern took out of it.
    // False when it holds neither.
    fn place_inner(
        &mut self,
        binding: &Binding,
        ways: &[Way],
        vals: &[Option<Val>],
    ) -> Result<bool, Refused> {
        const NOT: Refused = "an inner pattern on some ways only";
        // By way: the `Made`, and the number of the binding in an inner pattern.
        let mut made: Vec<usize> = Vec::new();
        let mut part: Option<usize> = None;
        for v in vals {
            match v {
                Some(Val::Made(m)) if part.is_none() => made.push(*m),
                Some(Val::Part(m, k))
                    if part.is_none_or(|p| p == *k) && (part.is_some() || made.is_empty()) =>
                {
                    part = Some(*k);
                    made.push(*m);
                }
                _ => return if part.is_some() { Err(NOT) } else { Ok(false) },
            }
        }
        let mut of: Vec<Option<Val>> = Vec::new();
        let mut name: Option<&String> = None;
        for (w, &m) in ways.iter().zip(&made) {
            let held = match (&w.made[m].value, part) {
                (e, Some(_)) => holder(e),
                (
                    Expression::Member {
                        object,
                        property: PropertyKey::Ident(p),
                        optional: false,
                    },
                    None,
                ) if name.is_none_or(|n| n == p) => {
                    name = Some(p);
                    holder(object)
                }
                _ => None,
            };
            let Some(held) = held else {
                return if part.is_some() { Err(NOT) } else { Ok(false) };
            };
            of.push(Some(held));
        }
        let element = of.iter().filter_map(|v| match v {
            Some(Val::Elem(i)) => Some(*i),
            _ => None,
        });
        let Some(i) = element.max() else {
            return if part.is_some() { Err(NOT) } else { Ok(false) };
        };
        if self.elements[i].is_some() {
            return Err("an element bound and taken apart");
        }
        // Read before the next step.
        if ways
            .iter()
            .zip(&made)
            .any(|(w, &m)| w.made[m].after > i + 1)
        {
            return Err("an inner pattern read late");
        }
        let copy = |of: &Binding| Statement::Assign {
            target: AssignTarget::Binding(binding.clone()),
            value: Expression::Value(Value::Binding(of.clone())),
        };
        // A copy of what is placed already.
        match (&mut self.inner[i], part) {
            (Some(Inner::Object(props)), None) => {
                if let Some((_, _, first)) = props.iter().find(|(m, ..)| *m == made) {
                    self.after.push(copy(first));
                    return Ok(true);
                }
            }
            (Some(Inner::Whole(m, _, to)), Some(k)) if *m == made => {
                match &to[k] {
                    Some(first) => self.after.push(copy(first)),
                    None => to[k] = Some(binding.clone()),
                }
                return Ok(true);
            }
            (None, _) => {}
            _ => return Err("an element taken apart twice"),
        }
        let default = self.default_of(i, ways, &of)?;
        if self.inner[i].is_some() && self.defaults[i] != default {
            return Err("one element with two defaults");
        }
        self.defaults[i] = default;
        for (used, &m) in self.used.iter_mut().zip(&made) {
            used.insert((i, m));
        }
        match (part, name) {
            (Some(k), _) => {
                let target = ways[0].made[made[0]].inner.clone().ok_or(NOT)?;
                let mut to = vec![None; inner_bindings(&target).ok_or(NOT)?.len()];
                to[k] = Some(binding.clone());
                self.inner[i] = Some(Inner::Whole(made, target, to));
            }
            (None, Some(name)) => {
                let prop = (made, name.clone(), binding.clone());
                match &mut self.inner[i] {
                    Some(Inner::Object(props)) => props.push(prop),
                    inner => *inner = Some(Inner::Object(vec![prop])),
                }
            }
            (None, None) => return Err(NOT),
        }
        Ok(true)
    }

    // Finds what `l` is after the pattern: an element with or without a default, or
    // the same quiet value on every way.
    fn place(
        &mut self,
        l: Loc,
        binding: &Binding,
        ways: &[Way],
        source: &Expression,
    ) -> Result<(), Refused> {
        let assign = |value: Expression| Statement::Assign {
            target: AssignTarget::Binding(binding.clone()),
            value,
        };
        let vals: Vec<Option<Val>> = ways.iter().map(|w| w.at.get(&l).copied()).collect();
        log::trace!(target: "array_pattern", "{l:?} is {vals:?} after");
        if vals.iter().all(|v| *v == Some(Val::Source)) {
            if loc_in(source) != Some(l) {
                self.before.push(assign(source.clone()));
            }
            return Ok(());
        }
        if vals.iter().all(|v| *v == Some(Val::Undefined)) {
            self.before.push(assign(Expression::Value(Value::Constant(
                Constant::Undefined,
            ))));
            return Ok(());
        }
        if vals.contains(&Some(Val::Rest)) {
            let empty = ways.iter().zip(&vals).all(|(w, v)| match v {
                Some(Val::Rest) => w.rested,
                Some(Val::Made(m)) => !w.rested && is_empty_array(&w.made[*m].value),
                _ => false,
            });
            if !empty {
                return Err("a rest element on some ways only");
            }
            match &self.rest {
                None => self.rest = Some(binding.clone()),
                Some(first) => self
                    .after
                    .push(assign(Expression::Value(Value::Binding(first.clone())))),
            }
            return Ok(());
        }
        if self.place_inner(binding, ways, &vals)? {
            return Ok(());
        }
        // The last one: a default can be an earlier element (`[a, b = a]`).
        let found = vals
            .iter()
            .filter_map(|v| match v {
                Some(Val::Elem(i)) => Some(*i),
                _ => None,
            })
            .max();
        let Some(i) = found else {
            // One quiet value: a constant hermesc loaded here.
            let mut one: Option<Expression> = None;
            for (w, v) in ways.iter().zip(&vals) {
                let Some(Val::Made(m)) = v else {
                    return Err("read after, and not an element");
                };
                let made = &w.made[*m];
                if made.counts
                    || !quiet(&made.value)
                    || one.as_ref().is_some_and(|o| *o != made.value)
                {
                    return Err("read after, and not an element");
                }
                one = Some(made.value.clone());
            }
            self.before
                .push(assign(one.ok_or("read after, and not an element")?));
            return Ok(());
        };
        if self.inner[i].is_some() {
            return Err("an element bound and taken apart");
        }
        let default = self.default_of(i, ways, &vals)?;
        if self.elements[i].is_some() && self.defaults[i] != default {
            return Err("one element with two defaults");
        }
        match &self.elements[i] {
            None => {
                self.elements[i] = Some(binding.clone());
                self.defaults[i] = default;
            }
            Some(first) => self
                .after
                .push(assign(Expression::Value(Value::Binding(first.clone())))),
        }
        Ok(())
    }

    // The default of element `i`, which a place holding `vals` by way holds.
    fn default_of(
        &mut self,
        i: usize,
        ways: &[Way],
        vals: &[Option<Val>],
    ) -> Result<Option<Expression>, Refused> {
        let mut default: Option<Expression> = None;
        // Ways where the element is there but was never tested for undefined.
        let mut untested = false;
        // By way with nothing there: the earlier elements that are undefined on it.
        let mut plains: Vec<BTreeSet<usize>> = Vec::new();
        let earlier_undefined = |is: &dyn Fn(usize) -> bool, i: usize| -> BTreeSet<usize> {
            (0..i).filter(|&k| is(k)).collect()
        };
        for (n, (w, v)) in ways.iter().zip(vals).enumerate() {
            let earlier = |k: usize| w.missing(k) || w.undefined.get(&k) == Some(&true);
            let missing = w.missing(i);
            let is_undefined = missing || w.undefined.get(&i) == Some(&true);
            match v {
                Some(Val::Elem(k)) if *k == i && !missing => {
                    if w.undefined.get(&i) != Some(&false) {
                        untested = true;
                    }
                }
                Some(Val::Elem(k)) if *k < i && is_undefined => {
                    if default.as_ref().is_some_and(|d| *d != element(*k)) {
                        return Err("a default that differs by way");
                    }
                    default = Some(element(*k));
                }
                Some(Val::Undefined) if is_undefined => {
                    // Or the default was an element that is undefined too.
                    plains.push(earlier_undefined(&earlier, i));
                }
                Some(Val::Made(m)) if is_undefined => {
                    let made = &w.made[*m];
                    // After the element's own step, before the next one's.
                    if made.after > i + 1 {
                        return Err("a default computed late");
                    }
                    let mut value = marked(*m, made.value.clone());
                    let mut seen = Vec::new();
                    unmark(&mut value, &mut seen);
                    let count = |m: &usize| seen.iter().filter(|x| *x == m).count();
                    let kept: Vec<usize> =
                        seen.iter().copied().filter(|&m| w.made[m].counts).collect();
                    if kept.iter().any(|m| count(m) > 1) || !kept.is_sorted() {
                        return Err("a default computed in another order");
                    }
                    if default.as_ref().is_some_and(|d| *d != value) {
                        return Err("a default that differs by way");
                    }
                    // A copy of the target holds the same value again.
                    if self.defaults[i].is_none()
                        && kept.iter().any(|m| self.used[n].iter().any(|u| u.1 == *m))
                    {
                        return Err("a default used twice");
                    }
                    self.used[n].extend(kept.into_iter().map(|m| (i, m)));
                    default = Some(value);
                }
                _ => return Err("an element on some ways only"),
            }
        }
        let plain = plains
            .iter()
            .any(|undefined| !undefined.iter().any(|&k| default == Some(element(k))));
        if default.is_some() && (untested || plain) {
            return Err("a default on some ways only");
        }
        Ok(default)
    }

    fn all_used(&self, ways: &[Way]) -> bool {
        ways.iter().zip(&self.used).all(|(w, used)| {
            used.iter().map(|u| u.1).is_sorted()
                && (0..w.made.len()).all(|m| !w.made[m].acts || used.iter().any(|u| u.1 == m))
        })
    }

    fn statements(self, source: &Expression) -> Result<Vec<Statement>, Refused> {
        struct Name<'p> {
            elements: &'p [Option<Binding>],
            at: usize,
            refused: bool,
        }
        impl crate::ir::MutVisitor for Name<'_> {
            fn visit_expression(&mut self, e: &mut Expression) {
                if let Expression::Unknown { opcode, operands } = e {
                    if opcode == ELEMENT {
                        let i = operands[0].parse().unwrap_or(usize::MAX);
                        match self.elements.get(i) {
                            Some(Some(b)) if i < self.at => {
                                *e = Expression::Value(Value::Binding(b.clone()))
                            }
                            _ => self.refused = true,
                        }
                        return;
                    }
                }
                self.walk_expression(e);
            }
        }
        use crate::ir::MutVisitor;
        let mut targets = Vec::new();
        for (i, (target, default)) in self.elements.iter().zip(self.defaults).enumerate() {
            let target = match (target, &self.inner[i]) {
                (Some(b), _) => Some(AssignTarget::Binding(b.clone())),
                (None, Some(inner)) => Some(inner.target()?),
                (None, None) => None,
            };
            let default = match default {
                Some(mut d) => {
                    let mut name = Name {
                        elements: &self.elements,
                        at: i,
                        refused: false,
                    };
                    name.visit_expression(&mut d);
                    if name.refused {
                        return Err("a default reads an element nothing binds");
                    }
                    Some(d)
                }
                None => None,
            };
            targets.push(target.map(|t| (t, default)));
        }
        let mut out = self.before;
        out.push(Statement::Assign {
            target: match self.rest {
                Some(rest) => AssignTarget::DestructuringArrayRest {
                    elements: targets,
                    rest: Box::new(AssignTarget::Binding(rest)),
                },
                None => AssignTarget::DestructuringArray(targets),
            },
            value: source.clone(),
        });
        out.extend(self.after);
        Ok(out)
    }
}

impl Inner {
    fn target(&self) -> Result<AssignTarget, Refused> {
        match self {
            Inner::Object(props) => {
                let mut props = props.clone();
                props.sort();
                // In the order they are read, on every way.
                let ordered = |n: usize| props.iter().map(|(made, ..)| made[n]).is_sorted();
                if !(0..props[0].0.len()).all(ordered) {
                    return Err("properties read in another order by way");
                }
                Ok(AssignTarget::DestructuringObject(
                    props
                        .into_iter()
                        .map(|(_, name, b)| (name, AssignTarget::Binding(b), None))
                        .collect(),
                ))
            }
            Inner::Whole(_, target, to) => {
                rebound(target, &mut to.iter().cloned()).ok_or("an inner pattern of another kind")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reg(r: u32) -> Expression {
        Expression::Value(Value::Binding(Binding::Register(r)))
    }
    fn set(r: u32, value: Expression) -> Statement {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(r)),
            value,
        }
    }
    fn undefined() -> Expression {
        Expression::Value(Value::Constant(Constant::Undefined))
    }
    fn number(n: i32) -> Expression {
        Expression::Value(Value::Constant(Constant::Integer(n)))
    }
    fn method(name: &str) -> Expression {
        Expression::call(Expression::member(reg(7), name), vec![])
    }
    fn is_undefined(r: u32) -> Expression {
        Expression::Binary {
            op: BinaryOp::StrictEq,
            left: Box::new(reg(r)),
            right: Box::new(undefined()),
        }
    }
    fn when(condition: Expression, then: Vec<Statement>, other: Vec<Statement>) -> Statement {
        Statement::If {
            condition,
            then_body: then,
            else_body: other,
        }
    }
    // One element into `to`; `done` holds the test after it.
    fn step(to: u32, done: u32) -> Vec<Statement> {
        vec![
            set(9, method("next")),
            set(done, is_undefined(7)),
            when(reg(done), vec![], vec![set(to, reg(9))]),
        ]
    }
    // `[r13, r14] = r5`, with `between` after the second element, then a read of both.
    fn two(between: Vec<Statement>, close: Vec<Statement>) -> Vec<Statement> {
        let mut v = vec![
            set(
                7,
                Expression::call(Expression::member(reg(5), "begin"), vec![]),
            ),
            set(13, undefined()),
            set(14, undefined()),
        ];
        v.extend(step(13, 10));
        v.push(when(reg(10), vec![], step(14, 10)));
        v.extend(between);
        v.extend(close);
        v.push(Statement::Expr(Expression::call(
            reg(20),
            vec![reg(13), reg(14)],
        )));
        v
    }
    fn close() -> Vec<Statement> {
        vec![when(
            reg(10),
            vec![],
            vec![Statement::Expr(method("return"))],
        )]
    }
    fn pattern(stmts: &[Statement]) -> Result<Vec<Option<Option<Expression>>>, Refused> {
        let (_, out) = read(stmts, 7, &reg(5), &Reads::of(stmts))?;
        out.into_iter()
            .find_map(|s| match s {
                Statement::Assign {
                    target: AssignTarget::DestructuringArray(items),
                    ..
                } => Some(items.into_iter().map(|e| e.map(|(_, d)| d)).collect()),
                _ => None,
            })
            .ok_or("no pattern")
    }

    #[test]
    fn two_elements() {
        assert_eq!(pattern(&two(vec![], close())), Ok(vec![Some(None); 2]));
    }

    #[test]
    fn a_default_stays_with_its_element() {
        let default = when(is_undefined(14), vec![set(14, number(5))], vec![]);
        assert_eq!(
            pattern(&two(vec![default], close())),
            Ok(vec![Some(None), Some(Some(number(5)))])
        );
    }

    #[test]
    fn an_earlier_element_is_a_default() {
        let default = when(is_undefined(14), vec![set(14, reg(13))], vec![]);
        assert_eq!(
            pattern(&two(vec![default], close())),
            Ok(vec![Some(None), Some(Some(reg(13)))])
        );
    }

    #[test]
    fn a_member_is_set_as_an_element() {
        let store = |object: Expression, of: u32| Statement::Assign {
            target: AssignTarget::Member {
                object,
                property: "x".into(),
                own: false,
            },
            value: reg(of),
        };
        // `r14` is read by the store alone.
        let mut good = two(vec![store(reg(30), 14)], close());
        good.pop();
        good.push(Statement::Expr(Expression::call(reg(20), vec![reg(13)])));
        assert_eq!(pattern(&good), Ok(vec![Some(None); 2]));
        // The first element's, after the second was stepped to.
        assert!(pattern(&two(vec![store(reg(30), 13)], close())).is_err());
        // An element's own member, and one of an object made in between.
        assert!(pattern(&two(vec![store(reg(13), 14)], close())).is_err());
        let made = set(15, Expression::Object { properties: vec![] });
        assert!(pattern(&two(vec![made, store(reg(15), 14)], close())).is_err());
    }

    #[test]
    fn an_iterator_left_open_on_a_way_is_no_pattern() {
        assert!(pattern(&two(vec![], vec![])).is_err());
        let half = when(is_undefined(13), vec![], close());
        assert!(pattern(&two(vec![], vec![half])).is_err());
    }

    #[test]
    fn a_call_beside_the_elements_is_no_pattern() {
        let call = || Expression::call(reg(21), vec![]);
        assert!(pattern(&two(vec![Statement::Expr(call())], close())).is_err());
        assert!(pattern(&two(vec![set(15, call())], close())).is_err());
    }

    #[test]
    fn a_default_for_an_element_that_is_there_is_no_pattern() {
        let swapped = when(is_undefined(14), vec![], vec![set(14, number(5))]);
        assert!(pattern(&two(vec![swapped], close())).is_err());
    }
}
