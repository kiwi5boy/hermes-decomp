// Move a literal down to the fills that complete it, so they can fold.
//
// From HBC 97 a props object or array is created whole, with placeholders, and
// filled by `PutOwnBySlotIdx` / `DefineOwnInDenseArray` as each value is computed:
//
//   obj = { label: null, onPress: null };   items = [, ];
//   t = f();                                 items[0] = a;
//   obj.label = t;                           o = { ... };
//   obj.onPress = g;                         items[1] = h(o);
//
// The slot fold cannot take `obj.label = t` (its value is computed after the
// literal) and the array fold only takes fills that follow the array directly,
// so both literals print with placeholders and every value as a separate store.
// The source had one literal, evaluated where the last value is ready.
//
// This pass moves the literal, together with the fills that come before the
// chosen one, down to just before that fill. The statements between keep their
// order and move up. Nothing changes meaning when:
// - no statement in between mentions the object (it is fresh: nothing else can
//   see it, so creating it later is unobservable);
// - every moved value (the literal's own and each earlier fill's) reads no
//   binding a statement in between writes;
// - a moved value that is more than a read of bindings and constants (a call, a
//   property read) crosses no statement with an effect and no store into an
//   object other than a literal made in between.
// The existing folds then take the now-adjacent fills (`fold_slot_index_fills`,
// `fold_named_placeholder_fills_here`, `fold_array_literals`).
//
// Runs per statement list and recurses into nested bodies; it is called after
// generator reconstruction (W16i), where a reordered machine body can no longer
// hide a state machine from its matcher.

use crate::ir::{
    map_nested_bodies, AssignTarget, Binding, Constant, Expression, PropertyKey, Statement, Value,
    Visitor,
};

pub fn sink_literals_to_fills(stmts: Vec<Statement>) -> Vec<Statement> {
    let mut stmts: Vec<Statement> = stmts
        .into_iter()
        .map(|s| map_nested_bodies(s, sink_literals_to_fills))
        .collect();
    // After a move the statements that were between come up to `i`; look at
    // `i` again, or a literal among them is never considered. Literals only
    // move down, so this ends.
    let mut i = 0;
    while i < stmts.len() {
        if let Some(new_order) = plan(&stmts, i) {
            let tail = stmts.split_off(i);
            let mut segment: Vec<Option<Statement>> = tail.into_iter().map(Some).collect();
            let mut rebuilt: Vec<Statement> = new_order
                .iter()
                .map(|&k| segment[k - i].take().expect("each index once"))
                .collect();
            rebuilt.extend(segment.into_iter().flatten());
            stmts.extend(rebuilt);
            continue;
        }
        i += 1;
    }
    stmts
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum Obj {
    Register(u32),
    Name(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Object,
    Array,
}

// The new order of `stmts[i..=t]` when the literal at `i` should move, as
// absolute indices; `None` to leave it.
fn plan(stmts: &[Statement], i: usize) -> Option<Vec<usize>> {
    let (obj, kind) = literal_def(&stmts[i])?;
    // Scan the run of statements that leave the object alone, noting its fills.
    let mut fills: Vec<usize> = Vec::new();
    let mut end = i + 1;
    while end < stmts.len() {
        let s = &stmts[end];
        if fill_value(s, &obj, kind).is_some() {
            fills.push(end);
        } else if mentions(s, &obj) {
            break;
        }
        end += 1;
    }
    // Candidate targets, latest first: a fill with something other than a fill
    // between it and the literal. For an object, only a fill the slot fold
    // cannot take as it stands (its value reads a binding written in between),
    // so objects it already folds are left exactly as they are.
    let candidates: Vec<usize> = fills
        .iter()
        .copied()
        .filter(|&t| (i + 1..t).any(|k| !fills.contains(&k)))
        .filter(|&t| {
            kind == Kind::Array || {
                let written = writes_of(&stmts[i + 1..t]);
                let v = fill_value(&stmts[t], &obj, kind).expect("a fill");
                reads_any(v, &written)
            }
        })
        .rev()
        .collect();
    for t in candidates {
        let between: Vec<usize> = (i + 1..t).filter(|k| !fills.contains(k)).collect();
        let movers: Vec<usize> = std::iter::once(i)
            .chain(fills.iter().copied().filter(|&f| f < t))
            .collect();
        if obj_is_capturable(&obj) && between.iter().any(|&k| creates_function(&stmts[k])) {
            continue;
        }
        let ok = movers.iter().all(|&m| {
            let crossed: Vec<&Statement> = between
                .iter()
                .copied()
                .filter(|&k| k > m)
                .map(|k| &stmts[k])
                .collect();
            movable(&stmts[m], &crossed)
        });
        if ok {
            let mut order = between;
            order.extend(movers);
            order.push(t);
            return Some(order);
        }
    }
    None
}

fn literal_def(stmt: &Statement) -> Option<(Obj, Kind)> {
    let (obj, value) = match stmt {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(r)),
            value,
        } => (Obj::Register(*r), value),
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(v)),
            value,
        } => (Obj::Name(v.name.clone()), value),
        Statement::Let { name, value, .. } => (Obj::Name(name.name.clone()), value),
        _ => return None,
    };
    match value {
        Expression::Object { properties }
            if properties.iter().any(|p| is_placeholder(&p.value)) =>
        {
            Some((obj, Kind::Object))
        }
        Expression::Array { elements } if elements.iter().any(Option::is_none) => {
            Some((obj, Kind::Array))
        }
        _ => None,
    }
}

fn is_placeholder(e: &Expression) -> bool {
    matches!(
        e,
        Expression::Value(Value::Constant(Constant::Null | Constant::Undefined))
    )
}

fn is_obj(e: &Expression, obj: &Obj) -> bool {
    match (e, obj) {
        (Expression::Value(Value::Binding(Binding::Register(r))), Obj::Register(o)) => r == o,
        (Expression::Value(Value::Binding(Binding::Variable(v))), Obj::Name(n)) => v.name == *n,
        _ => false,
    }
}

// `obj[N] = v` (constant N), or for an object `obj.key = v`: the value.
fn fill_value<'a>(stmt: &'a Statement, obj: &Obj, kind: Kind) -> Option<&'a Expression> {
    let Statement::Assign { target, value } = stmt else {
        return None;
    };
    match target {
        AssignTarget::Index { object, key } if is_obj(object, obj) => match key {
            Expression::Value(Value::Constant(Constant::Integer(n))) if *n >= 0 => {
                (!mentions_expr(value, obj)).then_some(value)
            }
            _ => None,
        },
        AssignTarget::Member { object, .. } if kind == Kind::Object && is_obj(object, obj) => {
            (!mentions_expr(value, obj)).then_some(value)
        }
        _ => None,
    }
}

// A binding as this pass compares them: register, variable name, or env slot.
#[derive(PartialEq, Eq, Debug)]
enum Key {
    Reg(u32),
    Name(String),
    Slot(u32, u32),
}

fn key_of(b: &Binding) -> Key {
    match b {
        Binding::Register(r) => Key::Reg(*r),
        Binding::Variable(v) => Key::Name(v.name.clone()),
        Binding::ClosureVar { level, slot, .. } => Key::Slot(*level, *slot),
    }
}

fn obj_key(obj: &Obj) -> Key {
    match obj {
        Obj::Register(r) => Key::Reg(*r),
        Obj::Name(n) => Key::Name(n.clone()),
    }
}

// Every binding a statement reads or writes, at any depth.
#[derive(Default)]
struct Refs {
    reads: Vec<Key>,
    writes: Vec<Key>,
    functions: bool,
}

impl<'a> Visitor<'a> for Refs {
    fn visit_expression(&mut self, e: &'a Expression) {
        match e {
            Expression::Value(Value::Binding(b)) => self.reads.push(key_of(b)),
            Expression::Function { .. } => self.functions = true,
            _ => {}
        }
        self.walk_expression(e);
    }
    fn visit_assign_target(&mut self, t: &'a AssignTarget) {
        if let AssignTarget::Binding(b) = t {
            self.writes.push(key_of(b));
        }
        self.walk_assign_target(t);
    }
    fn visit_binding_def(&mut self, name: &'a str) {
        self.writes.push(Key::Name(name.to_string()));
    }
}

fn refs(stmt: &Statement) -> Refs {
    let mut r = Refs::default();
    r.visit_statement(stmt);
    r
}

fn mentions(stmt: &Statement, obj: &Obj) -> bool {
    let r = refs(stmt);
    let k = obj_key(obj);
    r.reads.contains(&k) || r.writes.contains(&k)
}

fn mentions_expr(e: &Expression, obj: &Obj) -> bool {
    let mut r = Refs::default();
    r.visit_expression(e);
    r.reads.contains(&obj_key(obj))
}

fn writes_of(stmts: &[Statement]) -> Vec<Key> {
    stmts.iter().flat_map(|s| refs(s).writes).collect()
}

fn reads_any(e: &Expression, keys: &[Key]) -> bool {
    let mut r = Refs::default();
    r.visit_expression(e);
    r.reads.iter().any(|k| keys.contains(k))
}

fn creates_function(stmt: &Statement) -> bool {
    refs(stmt).functions
}

// A register cannot be captured by a closure; a name might be.
fn obj_is_capturable(obj: &Obj) -> bool {
    matches!(obj, Obj::Name(_))
}

// The expressions a moved statement evaluates: a literal's values, a fill's value.
fn evaluated(stmt: &Statement) -> Vec<&Expression> {
    match stmt {
        Statement::Assign { target, value } => {
            let mut v = vec![value];
            if let AssignTarget::Index { key, .. } = target {
                v.push(key);
            }
            v
        }
        Statement::Let { value, .. } => vec![value],
        _ => Vec::new(),
    }
}

// Whether the statement `m` can be evaluated after `crossed` instead of before.
fn movable(m: &Statement, crossed: &[&Statement]) -> bool {
    let crossed_refs: Vec<Refs> = crossed.iter().map(|s| refs(s)).collect();
    let written: Vec<&Key> = crossed_refs.iter().flat_map(|r| r.writes.iter()).collect();
    let fresh = fresh_literals(crossed);
    for e in evaluated(m) {
        let mut r = Refs::default();
        r.visit_expression(e);
        if r.reads.iter().any(|k| written.contains(&k)) {
            return false;
        }
        if !is_plain(e) && crossed.iter().any(|s| is_barrier(s, &fresh)) {
            return false;
        }
        // A value with effects (a call) can change what a property read in
        // between sees: `items[0] = em.addListener(..); em2 = this._eventEmitter`
        // must not become the read first.
        if e.has_side_effects() && crossed.iter().any(|s| reads_heap(s, &fresh)) {
            return false;
        }
    }
    true
}

// Whether a statement reads anything a call could change: a property of an
// object other than a literal made in between.
fn reads_heap(stmt: &Statement, fresh: &[Key]) -> bool {
    struct H<'f>(&'f [Key], bool);
    impl<'a> Visitor<'a> for H<'_> {
        fn visit_expression(&mut self, e: &'a Expression) {
            match e {
                Expression::Member { object, .. } => {
                    let own = matches!(object.as_ref(),
                        Expression::Value(Value::Binding(b)) if self.0.contains(&key_of(b)));
                    self.1 |= !own;
                }
                Expression::Call { .. } | Expression::New { .. } => self.1 = true,
                _ => {}
            }
            self.walk_expression(e);
        }
    }
    let mut h = H(fresh, false);
    h.visit_statement(stmt);
    h.1
}

// Reads of bindings and constants, and literals and closures built from them:
// nothing a statement in between can change except by writing a binding.
fn is_plain(e: &Expression) -> bool {
    match e {
        Expression::Value(_) => true,
        Expression::Unary { operand, .. } => is_plain(operand),
        Expression::Binary { left, right, .. } => is_plain(left) && is_plain(right),
        Expression::Array { elements } => elements.iter().flatten().all(is_plain),
        Expression::Object { properties } => properties
            .iter()
            .all(|p| is_plain(&p.value) && !matches!(p.key, PropertyKey::Computed(_))),
        Expression::Function { .. } => true,
        _ => false,
    }
}

// Registers and names that statements in between bind to a new literal: a store
// into one of those changes nothing another read could see.
fn fresh_literals(stmts: &[&Statement]) -> Vec<Key> {
    stmts
        .iter()
        .filter_map(|s| match s {
            Statement::Assign {
                target: AssignTarget::Binding(b),
                value: Expression::Object { .. } | Expression::Array { .. },
            } => Some(key_of(b)),
            Statement::Let {
                name,
                value: Expression::Object { .. } | Expression::Array { .. },
                ..
            } => Some(Key::Name(name.name.clone())),
            _ => None,
        })
        .collect()
}

fn is_barrier(stmt: &Statement, fresh: &[Key]) -> bool {
    match stmt {
        Statement::Assign {
            target: AssignTarget::Member { object, .. } | AssignTarget::Index { object, .. },
            value,
        } => {
            let into_fresh = matches!(
                object,
                Expression::Value(Value::Binding(b)) if fresh.contains(&key_of(b))
            );
            !into_fresh || value.has_side_effects()
        }
        Statement::Assign { value, .. } | Statement::Let { value, .. } => value.has_side_effects(),
        Statement::Comment(_) => false,
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reg(r: u32) -> Expression {
        Expression::Value(Value::Binding(Binding::Register(r)))
    }
    fn int(n: i32) -> Expression {
        Expression::Value(Value::Constant(Constant::Integer(n)))
    }
    fn set(r: u32, value: Expression) -> Statement {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(r)),
            value,
        }
    }
    fn index(r: u32, n: i32, value: Expression) -> Statement {
        Statement::Assign {
            target: AssignTarget::Index {
                object: reg(r),
                key: int(n),
            },
            value,
        }
    }
    fn call(f: u32) -> Expression {
        Expression::Call {
            callee: Box::new(reg(f)),
            arguments: vec![],
        }
    }
    fn order(stmts: &[Statement]) -> Vec<String> {
        stmts.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn an_array_moves_down_to_its_last_fill() {
        // r1 = [, ]; r1[0] = r2; r3 = f(); r1[1] = r3;
        let stmts = vec![
            set(
                1,
                Expression::Array {
                    elements: vec![None, None],
                },
            ),
            index(1, 0, reg(2)),
            set(3, call(9)),
            index(1, 1, reg(3)),
        ];
        let out = sink_literals_to_fills(stmts.clone());
        let want = vec![
            stmts[2].clone(),
            stmts[0].clone(),
            stmts[1].clone(),
            stmts[3].clone(),
        ];
        assert_eq!(order(&out), order(&want));
    }

    #[test]
    fn a_moved_value_never_crosses_a_write_of_what_it_reads() {
        // r1 = [, ]; r1[0] = r2; r2 = f(); r1[1] = r2;  -- r1[0] must read the old r2
        let stmts = vec![
            set(
                1,
                Expression::Array {
                    elements: vec![None, None],
                },
            ),
            index(1, 0, reg(2)),
            set(2, call(9)),
            index(1, 1, reg(2)),
        ];
        let out = sink_literals_to_fills(stmts.clone());
        assert_eq!(order(&out), order(&stmts));
    }

    #[test]
    fn a_call_is_never_moved_past_another_effect() {
        // r1 = [, ]; r1[0] = f(); r3 = g(); r1[1] = r3;
        let stmts = vec![
            set(
                1,
                Expression::Array {
                    elements: vec![None, None],
                },
            ),
            index(1, 0, call(8)),
            set(3, call(9)),
            index(1, 1, reg(3)),
        ];
        let out = sink_literals_to_fills(stmts.clone());
        assert_eq!(order(&out), order(&stmts));
    }

    #[test]
    fn a_literal_moved_up_by_another_move_is_still_considered() {
        // r1 = [, ]; r1[0] = r2; r3 = {a: null}; r4 = f(); r3[0] = r4; r1[1] = r3;
        let obj = Expression::Object {
            properties: vec![crate::ir::ObjectProperty {
                key: PropertyKey::Ident("a".into()),
                value: Expression::Value(Value::Constant(Constant::Null)),
            }],
        };
        let stmts = vec![
            set(
                1,
                Expression::Array {
                    elements: vec![None, None],
                },
            ),
            index(1, 0, reg(2)),
            set(3, obj),
            set(4, call(9)),
            index(3, 0, reg(4)),
            index(1, 1, reg(3)),
        ];
        let out = sink_literals_to_fills(stmts.clone());
        let want = vec![
            stmts[3].clone(),
            stmts[2].clone(),
            stmts[4].clone(),
            stmts[0].clone(),
            stmts[1].clone(),
            stmts[5].clone(),
        ];
        assert_eq!(order(&out), order(&want));
    }

    #[test]
    fn a_call_is_never_moved_past_a_property_read() {
        // r1 = [, ]; r1[0] = f(); r3 = r4.p; r1[1] = r3;
        let read = Expression::Member {
            object: Box::new(reg(4)),
            property: PropertyKey::Ident("p".into()),
            optional: false,
        };
        let stmts = vec![
            set(
                1,
                Expression::Array {
                    elements: vec![None, None],
                },
            ),
            index(1, 0, call(9)),
            set(3, read),
            index(1, 1, reg(3)),
        ];
        let out = sink_literals_to_fills(stmts.clone());
        assert_eq!(order(&out), order(&stmts));
    }

    #[test]
    fn an_object_used_in_between_stays() {
        // r1 = {a: null}; r2 = r1; r3 = f(); r1[0] = r3;
        let obj = Expression::Object {
            properties: vec![crate::ir::ObjectProperty {
                key: PropertyKey::Ident("a".into()),
                value: Expression::Value(Value::Constant(Constant::Null)),
            }],
        };
        let stmts = vec![
            set(1, obj),
            set(2, reg(1)),
            set(3, call(9)),
            index(1, 0, reg(3)),
        ];
        let out = sink_literals_to_fills(stmts.clone());
        assert_eq!(order(&out), order(&stmts));
    }

    #[test]
    fn an_object_moves_to_a_fill_whose_value_comes_later() {
        // r1 = {a: null}; r3 = f(); r1[0] = r3;
        let obj = Expression::Object {
            properties: vec![crate::ir::ObjectProperty {
                key: PropertyKey::Ident("a".into()),
                value: Expression::Value(Value::Constant(Constant::Null)),
            }],
        };
        let stmts = vec![set(1, obj), set(3, call(9)), index(1, 0, reg(3))];
        let out = sink_literals_to_fills(stmts.clone());
        let want = vec![stmts[1].clone(), stmts[0].clone(), stmts[2].clone()];
        assert_eq!(order(&out), order(&want));
    }
}
