// An original that returns nothing and goes on after its scope's last use
// (RxJS's `retry`: `subscribeForRetry` ends in `if (syncUnsub) { …;
// subscribeForRetry() }`). There is no value to compare and the copies keep
// other locals than the original does, so both are run on names: the loads,
// stores, calls and tests in order, each value by the step that made it. A
// copy with the original's steps is a call of the variable the original is
// stored in. The original runs itself, so copies sit in copies: the inner one
// goes first, and the outer one then ends in the call the original does.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use super::super::helper_census::nested_lists;
use super::super::inlined_slices::{is_loop, key, reads_of, region_on, writes_of, Creations};
use super::{made, Done, Edit};
use crate::analysis::ClosureContext;
use crate::ir::{
    AssignTarget, BinaryOp, Binding, Constant, Expression, MutVisitor, PropertyKey, SlotRef,
    Statement, UnaryOp, Value, Var, Visitor,
};

// Copies start at most this many statements before their scope's first use.
const LEAD: usize = 12;

fn place(s: SlotRef) -> String {
    format!("{}:{}", s.owner, s.slot)
}

// What the names of one function stand for, outside a stretch of it.
struct Around<'a> {
    ctx: &'a ClosureContext,
    body: &'a [Statement],
    // The slots stored into once in the program.
    once: &'a HashMap<String, usize>,
    // The scopes seen from where a helper goes that is built from its copies:
    // what a copy reads of any other is an argument.
    seen: Option<&'a BTreeSet<u32>>,
}

impl Around<'_> {
    fn once(&self, s: SlotRef) -> bool {
        self.once.get(&place(s)) == Some(&1)
    }

    fn sees(&self, s: SlotRef) -> bool {
        self.seen.is_none_or(|seen| seen.contains(&s.owner))
    }

    fn stable(&self, s: SlotRef) -> bool {
        self.once(s) && self.sees(s)
    }

    // The one value the body gives the local `k`; Err when it has several.
    fn only_value(&self, k: &str) -> Result<Option<&Expression>, ()> {
        struct V<'a, 'k>(&'k str, Vec<&'a Expression>, usize);
        impl<'a> Visitor<'a> for V<'a, '_> {
            fn visit_statement(&mut self, s: &'a Statement) {
                match s {
                    Statement::Let { name, value, .. } if key(name) == self.0 => {
                        self.1.push(value);
                        self.2 += 1;
                    }
                    Statement::Assign {
                        target: AssignTarget::Binding(Binding::Variable(v)),
                        value,
                    } if key(v) == self.0 => self.1.push(value),
                    _ => {}
                }
                self.walk_statement(s);
            }
            fn visit_assign_target(&mut self, t: &'a AssignTarget) {
                if let AssignTarget::Binding(Binding::Variable(v)) = t {
                    self.2 += (key(v) == self.0) as usize;
                }
                self.walk_assign_target(t);
            }
        }
        let mut v = V(k, Vec::new(), 0);
        self.body.iter().for_each(|s| v.visit_statement(s));
        match (v.1.as_slice(), v.2) {
            ([], 0) => Ok(None),
            ([e], 1) => Ok(Some(e)),
            _ => Err(()),
        }
    }

    // A parameter the body puts in a slot nothing else is put in is that slot.
    fn param(&self, i: u32) -> Option<String> {
        self.body.iter().find_map(|s| match s {
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(v)),
                value: Expression::Value(Value::Parameter(p)),
            } if *p == i => v
                .slot
                .filter(|s| self.stable(*s))
                .map(|s| format!("S{}", place(s))),
            _ => None,
        })
    }

    // A local the stretch reads and does not write.
    fn local(&self, v: &Var, depth: usize) -> Option<String> {
        if v.slot.is_some() || depth > 8 {
            return None;
        }
        match self.only_value(&key(v)).ok()? {
            // A name of no local: a global, the same in every function.
            None => Some(format!("N{}", v.name)),
            Some(Expression::Value(Value::Parameter(i))) => self.param(*i),
            Some(Expression::Value(Value::Constant(c))) => constant(c),
            Some(Expression::Value(Value::Binding(Binding::Variable(w)))) => match w.slot {
                Some(s) => self.stable(s).then(|| format!("S{}", place(s))),
                None => self.local(w, depth + 1),
            },
            Some(_) => None,
        }
    }

    // A function made on one scope wherever it is made.
    fn one_scope(&self, f: u32) -> bool {
        let Some(creators) = self.ctx.shared_creations.get(&f) else {
            return true;
        };
        let scopes: BTreeSet<_> = creators.values().flatten().collect();
        scopes.len() < 2
    }
}

fn constant(c: &Constant) -> Option<String> {
    Some(format!("C{}", serde_json::to_string(c).ok()?))
}

// Whether a value is the same wherever it is read.
fn is_settled(value: &str) -> bool {
    value.starts_with(['S', 'C', 'N', 'P'])
}

struct Steps<'a> {
    around: &'a Around<'a>,
    owner: u32,
    on: &'a Creations<'a>,
    // None for a local set on one way of an `if`, after it.
    locals: HashMap<String, Option<String>>,
    // What a slot holds, until something runs that could store into it.
    held: HashMap<String, String>,
    steps: Vec<String>,
    values: usize,
    // What the site gives, in the order it is first read.
    given: Vec<(String, Expression)>,
}

impl<'a> Steps<'a> {
    fn new(around: &'a Around<'a>, owner: u32, on: &'a Creations<'a>) -> Self {
        Steps {
            around,
            owner,
            on,
            locals: HashMap::new(),
            held: HashMap::new(),
            steps: Vec::new(),
            values: 0,
            given: Vec::new(),
        }
    }

    // A value of the site's own, which does not change while the copy runs.
    fn given(&mut self, k: String, e: Expression) -> Option<String> {
        self.around.seen?;
        let i = match self.given.iter().position(|(g, _)| *g == k) {
            Some(i) => i,
            None => {
                self.given.push((k, e));
                self.given.len() - 1
            }
        };
        Some(format!("P{i}"))
    }

    fn step(&mut self, what: String, runs: bool) -> String {
        if runs {
            self.held.clear();
        }
        self.values += 1;
        self.steps.push(what);
        format!("%{}", self.values)
    }

    fn slot(&self, s: SlotRef) -> String {
        if s.owner == self.owner {
            format!("own:{}", s.slot)
        } else {
            place(s)
        }
    }

    fn var(&mut self, v: &Var) -> Option<String> {
        let read = || Expression::Value(Value::Binding(Binding::Variable(v.clone())));
        let Some(s) = v.slot else {
            return match self.locals.get(&key(v)) {
                Some(value) => value.clone(),
                None => match self.around.local(v, 0) {
                    None => self.given(key(v), read()),
                    known => known,
                },
            };
        };
        if s.owner != self.owner && !self.around.sees(s) {
            return self
                .around
                .once(s)
                .then(|| self.given(key(v), read()))
                .flatten();
        }
        if s.owner != self.owner && self.around.stable(s) {
            return Some(format!("S{}", place(s)));
        }
        let at = self.slot(s);
        if let Some(value) = self.held.get(&at) {
            return Some(value.clone());
        }
        let value = self.step(format!("load {at}"), false);
        self.held.insert(at, value.clone());
        Some(value)
    }

    fn property(&mut self, p: &PropertyKey) -> Option<String> {
        match p {
            PropertyKey::Computed(e) => Some(format!("[{}]", self.value(e)?)),
            p => serde_json::to_string(p).ok(),
        }
    }

    fn arguments(&mut self, args: &[Expression]) -> Option<String> {
        let args: Option<Vec<String>> = args.iter().map(|a| self.value(a)).collect();
        Some(args?.join(", "))
    }

    // None for what has no steps of its own here: the stretch is no copy.
    fn value(&mut self, e: &Expression) -> Option<String> {
        match e {
            Expression::Value(Value::Constant(c)) => constant(c),
            Expression::Value(Value::Global) => Some("Nglobal".into()),
            Expression::Value(Value::Parameter(i)) => match self.around.param(*i) {
                None => self.given(format!("%p{i}"), e.clone()),
                known => known,
            },
            Expression::Value(Value::Binding(Binding::Variable(v))) => self.var(v),
            Expression::Member {
                object,
                property,
                optional: false,
            } => {
                let object = self.value(object)?;
                let property = self.property(property)?;
                Some(self.step(format!("get {object} {property}"), true))
            }
            Expression::Call { callee, arguments } => {
                let (this, callee) = match &**callee {
                    Expression::Member {
                        object,
                        property,
                        optional: false,
                    } => {
                        let object = self.value(object)?;
                        let property = self.property(property)?;
                        let callee = self.step(format!("get {object} {property}"), true);
                        (object, callee)
                    }
                    callee => (String::new(), self.value(callee)?),
                };
                let arguments = self.arguments(arguments)?;
                Some(self.step(format!("call {callee} on {this} ({arguments})"), true))
            }
            Expression::New { callee, arguments } => {
                let callee = self.value(callee)?;
                let arguments = self.arguments(arguments)?;
                Some(self.step(format!("new {callee} ({arguments})"), true))
            }
            Expression::Function { id, env, .. } => {
                if !self.on.fns.contains(&id.0) {
                    return self
                        .around
                        .one_scope(id.0)
                        .then(|| self.step(format!("function {}", id.0), false));
                }
                let here = self.on.envs.as_ref().is_none_or(|envs| envs.contains(env));
                here.then(|| self.step(format!("function {} on own", id.0), false))
            }
            Expression::Binary { op, left, right } => {
                if matches!(
                    op,
                    BinaryOp::LogicalAnd | BinaryOp::LogicalOr | BinaryOp::NullishCoalesce
                ) {
                    return None;
                }
                let left = self.value(left)?;
                let right = self.value(right)?;
                let runs = !matches!(op, BinaryOp::StrictEq | BinaryOp::StrictNeq);
                Some(self.step(format!("{op:?} {left} {right}"), runs))
            }
            Expression::Unary { op, operand } => {
                let operand = self.value(operand)?;
                let runs = !matches!(op, UnaryOp::Not | UnaryOp::TypeOf | UnaryOp::Void);
                Some(self.step(format!("{op:?} {operand}"), runs))
            }
            _ => None,
        }
    }

    fn store(&mut self, v: &Var, value: &Expression) -> Option<()> {
        let value = self.value(value)?;
        match v.slot {
            None => {
                self.locals.insert(key(v), Some(value));
            }
            Some(s) => {
                let at = self.slot(s);
                self.step(format!("store {at} {value}"), false);
                self.held.insert(at, value);
            }
        }
        Some(())
    }

    fn list(&mut self, list: &[Statement]) -> Option<()> {
        list.iter().try_for_each(|s| self.statement(s))
    }

    fn statement(&mut self, s: &Statement) -> Option<()> {
        match s {
            Statement::Comment(_) => {}
            Statement::Expr(e) => {
                self.value(e)?;
            }
            Statement::Let { name, value, .. } => self.store(name, value)?,
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(v)),
                value,
            } => self.store(v, value)?,
            Statement::Assign {
                target:
                    AssignTarget::Member {
                        object, property, ..
                    },
                value,
            } => {
                let object = self.value(object)?;
                let value = self.value(value)?;
                self.step(format!("set {object} {property:?} {value}"), true);
            }
            Statement::If {
                condition,
                then_body,
                else_body,
            } => {
                let condition = self.value(condition)?;
                self.steps.push(format!("if {condition}"));
                let (locals, held) = (self.locals.clone(), self.held.clone());
                self.list(then_body)?;
                self.steps.push("else".into());
                self.locals = locals.clone();
                self.held = held;
                self.list(else_body)?;
                self.steps.push("end".into());
                // Which way it went is not known from here on.
                self.locals = locals;
                self.held.clear();
                for k in then_body.iter().chain(else_body).flat_map(writes_of) {
                    self.locals.insert(k, None);
                }
            }
            _ => return None,
        }
        Some(())
    }
}

// The original's steps: all of a body that takes nothing and returns nothing.
fn steps_of(around: &Around<'_>, owner: u32, on: &Creations<'_>) -> Option<Vec<String>> {
    let body = match around.body.split_last()? {
        (
            Statement::Return(None | Some(Expression::Value(Value::Constant(Constant::Undefined)))),
            rest,
        ) => rest,
        _ => around.body,
    };
    let mut s = Steps::new(around, owner, on);
    s.list(body)?;
    Some(s.steps)
}

// The list a copy sits in, and where in it its scope is first and last used.
fn span<'a>(
    list: &'a [Statement],
    stretch: &'a [Statement],
) -> Option<(&'a [Statement], usize, usize)> {
    if let Some(i) = list.iter().position(|s| std::ptr::eq(s, &stretch[0])) {
        return Some((list, i, i + stretch.len() - 1));
    }
    list.iter()
        .flat_map(nested_lists)
        .find_map(|l| span(l, stretch))
}

fn plan(
    around: &Around<'_>,
    owner: u32,
    on: &Creations<'_>,
    original: &[String],
    callee: &Expression,
) -> Result<Edit, &'static str> {
    let (_, stretch) = region_on(around.body, owner, on).ok_or("no statement touches the scope")?;
    let (list, first, last) = span(around.body, stretch).ok_or("the stretch is in no list")?;
    let (start, end, given) = (first.saturating_sub(LEAD)..=first)
        .rev()
        .find_map(|start| {
            let mut s = Steps::new(around, owner, on);
            for (end, statement) in list.iter().enumerate().skip(start) {
                s.statement(statement)?;
                if !original.starts_with(&s.steps) {
                    return None;
                }
                if end >= last && s.steps.len() == original.len() {
                    return Some((start, end, s.given));
                }
            }
            None
        })
        .ok_or("not the original's steps")?;
    let run = &list[start..=end];
    // What the creator still reads of the copy's locals: a variable or a
    // constant under another name, which stays, or no copy.
    let reads = |list: &[Statement]| {
        let mut n: HashMap<String, usize> = HashMap::new();
        struct R<'n>(&'n mut HashMap<String, usize>);
        impl<'a> Visitor<'a> for R<'_> {
            fn visit_expression(&mut self, e: &'a Expression) {
                if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                    *self.0.entry(key(v)).or_default() += 1;
                }
                self.walk_expression(e);
            }
        }
        list.iter().for_each(|s| R(&mut n).visit_statement(s));
        n
    };
    let (all, inside) = (reads(around.body), reads(run));
    let written: HashSet<String> = run
        .iter()
        .flat_map(super::super::inlined_slices::binding_writes)
        .filter(|k| !k.contains('#'))
        .collect();
    let mut after: BTreeSet<&String> = written
        .iter()
        .filter(|k| all.get(*k) > inside.get(*k))
        .collect();
    let mut kept: BTreeSet<usize> = BTreeSet::new();
    let mut s = Steps::new(around, owner, on);
    for (i, statement) in run.iter().enumerate() {
        s.statement(statement).ok_or("not the original's steps")?;
        let (Statement::Let { name, .. }
        | Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(name)),
            ..
        }) = statement
        else {
            continue;
        };
        let k = key(name);
        let same = s
            .locals
            .get(&k)
            .is_some_and(|v| v.as_deref().is_some_and(is_settled));
        if after.contains(&k) && same && reads_of(statement).iter().all(|r| !written.contains(r)) {
            kept.insert(i);
            after.remove(&k);
        }
    }
    if !after.is_empty() {
        return Err("a local of the copy is read after it");
    }
    let last = run.len() - 1;
    if kept.contains(&last) {
        return Err("the copy ends in a local that stays");
    }
    let removed: Vec<usize> = (0..run.len()).filter(|i| !kept.contains(i)).collect();
    Ok(Edit {
        at: run.as_ptr() as usize,
        taken: removed.len() - 1,
        removed,
        last,
        call: Statement::Expr(Expression::Call {
            callee: Box::new(callee.clone()),
            arguments: given.into_iter().map(|(_, e)| e).collect(),
        }),
        replaced: BTreeMap::new(),
    })
}

// Whether the scope is used where the copy at `at` has run. None when the copy
// is not in the list.
fn used_after(list: &[Statement], at: usize, len: usize, owner: u32) -> Option<bool> {
    let uses = |list: &[Statement]| list.iter().any(|s| super::reads_scope_stmt(s, owner));
    if let Some(i) = list
        .iter()
        .position(|s| std::ptr::from_ref(s) as usize == at)
    {
        return Some(uses(&list[i + len..]));
    }
    list.iter().enumerate().find_map(|(i, s)| {
        let inner = nested_lists(s)
            .into_iter()
            .find_map(|l| used_after(l, at, len, owner))?;
        // In a loop every statement is after it.
        Some(inner || uses(&list[i + 1..]) || is_loop(s))
    })
}

// The variable the function `f` is stored in, a slot, and the statement of the
// body that does it.
fn stored_in(body: &[Statement], f: u32) -> Option<(usize, Var)> {
    body.iter().enumerate().find_map(|(i, s)| match s {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(v)),
            value: Expression::Function { id, .. },
        } if id.0 == f && v.slot.is_some() => Some((i, v.clone())),
        _ => None,
    })
}

// Whether `g` can read the variable where its copy is: it reads another of the
// same scope, and in the function that makes the original the copy is below.
fn in_reach(
    body: &[Statement],
    g: u32,
    owner: u32,
    on: &Creations<'_>,
    v: &Var,
    at: (u32, usize),
) -> bool {
    if g == at.0 {
        let hit = |s: &Statement| region_on(std::slice::from_ref(s), owner, on).is_some();
        return body.iter().position(hit).is_some_and(|i| i > at.1);
    }
    let scope = v.slot.map(|s| s.owner);
    struct S(Option<u32>, bool);
    impl<'a> Visitor<'a> for S {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                self.1 |= v.slot.map(|s| s.owner) == self.0;
            }
            self.walk_expression(e);
        }
    }
    let mut s = S(scope, false);
    body.iter().for_each(|st| s.visit_statement(st));
    s.1
}

// A function its copies call, and what it does.
struct Called<'a> {
    id: u32,
    callee: Expression,
    // The variable the callee is, and the statement that sets it.
    stored: Option<(&'a Var, (u32, usize))>,
    steps: &'a [String],
    seen: Option<&'a BTreeSet<u32>>,
}

// Replaces the copies, an inner one before the one it is in. Returns what was
// done and the statements it took.
#[allow(clippy::too_many_arguments)]
fn call_all(
    all_ir: &mut BTreeMap<u32, Vec<Statement>>,
    ctx: &mut ClosureContext,
    called: &Called<'_>,
    fns: &BTreeSet<u32>,
    sites: &[(u32, u32)],
    scopes: &dyn Fn(u32) -> usize,
    once: &HashMap<String, usize>,
    users: &HashMap<u32, BTreeSet<u32>>,
) -> (Done, usize) {
    let (o, family) = (called.id, super::family_of(all_ir, fns));
    let mut done = Done {
        replaced: 0,
        unguarded: 0,
        gone: BTreeSet::new(),
    };
    let mut taken = 0;
    loop {
        let before = done.replaced;
        for &(g, owner) in sites {
            if g == o || done.gone.contains(&owner) || super::other_above(ctx, fns, o, owner) {
                continue;
            }
            let others = users.get(&owner).into_iter().flatten();
            if others.into_iter().any(|f| *f != g && !family.contains(f)) {
                continue;
            }
            let body = &all_ir[&g];
            let on = Creations::of_site(ctx, g, owner, fns, body, scopes(g));
            if let Some((v, at)) = called.stored {
                if !in_reach(body, g, owner, &on, v, at) {
                    continue;
                }
            }
            let around = Around {
                ctx,
                body,
                once,
                seen: called.seen,
            };
            let edit = match plan(&around, owner, &on, called.steps, &called.callee) {
                Ok(edit) => edit,
                Err(why) => {
                    log::trace!(target: "planb", "B2 F{o} by its steps in F{g} (scope {owner}): {why}");
                    continue;
                }
            };
            // A creator that is one of the closures, or made by one, is itself
            // made on such a scope, and what it uses of that is stamped as this
            // copy's (`syncUnsub = true`, where the handler does not subscribe
            // again): on a way past the copy it is not the copy's.
            let below = family.contains(&g);
            if below && used_after(body, edit.at, edit.last + 1, owner) != Some(false) {
                continue;
            }
            let removed = edit.taken;
            let saved = body.clone();
            let mut edit = Some(edit);
            super::apply(all_ir.get_mut(&g).unwrap(), &mut edit);
            if !below && all_ir[&g].iter().any(|s| super::reads_scope_stmt(s, owner))
                || super::made_below(all_ir, ctx, g, owner)
            {
                all_ir.insert(g, saved);
                continue;
            }
            super::forget_site(ctx, fns, g, owner);
            done.gone.insert(owner);
            done.replaced += 1;
            taken += removed;
        }
        if done.replaced == before {
            return (done, taken);
        }
    }
}

// Calls the copies of an original that returns nothing.
#[allow(clippy::too_many_arguments)]
pub(super) fn call_traced(
    all_ir: &mut BTreeMap<u32, Vec<Statement>>,
    ctx: &mut ClosureContext,
    made: &HashMap<u32, (usize, u32, Expression)>,
    fns: &BTreeSet<u32>,
    sites: &[(u32, u32)],
    scopes: &dyn Fn(u32) -> usize,
    slot_counts: &mut Option<HashMap<String, usize>>,
    users: &HashMap<u32, BTreeSet<u32>>,
) -> Option<(Done, u32, usize)> {
    for &(o, own) in sites {
        if own != o || scopes(o) != 1 || ctx.shared_creations.contains_key(&o) {
            continue;
        }
        let Some((1, holder, shape)) = made.get(&o) else {
            continue;
        };
        if matches!(shape, Expression::Function { is_async, is_generator, .. } if *is_async || *is_generator)
        {
            continue;
        }
        let Some((at, var)) = all_ir.get(holder).and_then(|b| stored_in(b, o)) else {
            continue;
        };
        let once = &*slot_counts.get_or_insert_with(|| super::slot_store_counts(all_ir));
        if var.slot.is_none_or(|s| once.get(&place(s)) != Some(&1)) {
            continue;
        }
        let around = Around {
            ctx,
            body: &all_ir[&o],
            once,
            seen: None,
        };
        let Some(steps) = steps_of(&around, own, &Creations::any(fns)) else {
            continue;
        };
        let called = Called {
            id: o,
            callee: Expression::Value(Value::Binding(Binding::Variable(var.clone()))),
            stored: Some((&var, (*holder, at))),
            steps: &steps,
            seen: None,
        };
        let (done, taken) = call_all(all_ir, ctx, &called, fns, sites, scopes, once, users);
        if done.replaced > 0 {
            return Some((done, o, taken));
        }
    }
    None
}

// The longest stretch around a copy that has steps, and as much of the others'
// too: where in its list it is, its steps and what the site gives.
struct Run<'a> {
    stmts: &'a [Statement],
    steps: Vec<String>,
    given: Vec<(String, Expression)>,
}

fn runs<'a>(around: &Around<'a>, owner: u32, on: &Creations<'_>) -> Vec<Run<'a>> {
    let mut out = Vec::new();
    let Some((list, first, last)) =
        region_on(around.body, owner, on).and_then(|(_, stretch)| span(around.body, stretch))
    else {
        return out;
    };
    for start in first.saturating_sub(LEAD)..=first {
        let mut s = Steps::new(around, owner, on);
        let mut n = 0;
        for (end, statement) in list.iter().enumerate().skip(start) {
            if end > last + LEAD || s.statement(statement).is_none() {
                break;
            }
            // A statement without a step says nothing of where the copy ends.
            if end >= last && (s.steps.len() > n || end == last) {
                out.push(Run {
                    stmts: &list[start..=end],
                    steps: s.steps.clone(),
                    given: s.given.clone(),
                });
            }
            n = s.steps.len();
        }
    }
    out.sort_by_key(|r| (std::cmp::Reverse(r.steps.len()), r.stmts.len()));
    out
}

// Whether the run stands on its own once what the site gives is a parameter:
// every other local it reads is one it writes, or a global.
fn stands_alone(around: &Around<'_>, run: &Run<'_>) -> bool {
    let writes: HashSet<String> = run.stmts.iter().flat_map(writes_of).collect();
    run.stmts.iter().flat_map(reads_of).all(|k| {
        k.contains('#')
            || writes.contains(&k)
            || run.given.iter().any(|(g, _)| *g == k)
            || around.only_value(&k) == Ok(None)
    })
}

// Builds the function that returns nothing again from its copies, all of which
// do the same steps on what their sites give (RxJS's `mergeInternals`:
// `doInnerSub(value)`), and calls it in each.
#[allow(clippy::too_many_arguments)]
pub(super) fn make_traced(
    all_ir: &mut BTreeMap<u32, Vec<Statement>>,
    ctx: &mut ClosureContext,
    param_names: &mut BTreeMap<u32, Vec<Option<String>>>,
    fns: &BTreeSet<u32>,
    sites: &[(u32, u32)],
    scopes: &dyn Fn(u32) -> usize,
    helper: u32,
    names: &mut HashSet<String>,
    slot_counts: &mut Option<HashMap<String, usize>>,
    users: &HashMap<u32, BTreeSet<u32>>,
) -> Result<(Done, usize), &'static str> {
    let (home, seen) = made::placed(all_ir, ctx, fns, sites, sites)?;
    let once = &*slot_counts.get_or_insert_with(|| super::slot_store_counts(all_ir));
    let nothing = Expression::constant(Constant::Undefined);
    let at = |&(g, owner): &(u32, u32)| {
        let around = Around {
            ctx,
            body: &all_ir[&g],
            once,
            seen: Some(&seen),
        };
        let on = Creations::of_site(ctx, g, owner, fns, around.body, scopes(g));
        (around, on)
    };
    let mut found = None;
    'sites: for site in sites {
        let (around, on) = at(site);
        for run in runs(&around, site.1, &on) {
            if !stands_alone(&around, &run) {
                continue;
            }
            let same = |other: &(u32, u32)| {
                let (around, on) = at(other);
                plan(&around, other.1, &on, &run.steps, &nothing).is_ok_and(|e| {
                    matches!(&e.call, Statement::Expr(Expression::Call { arguments, .. })
                        if arguments.len() == run.given.len())
                })
            };
            if sites.iter().all(same) {
                found = Some((site.1, on.envs, run.stmts.to_vec(), run.steps, run.given));
                break 'sites;
            }
        }
    }
    let (like, envs, mut stmts, steps, given) = found.ok_or("the copies do not do the same")?;
    let others: BTreeSet<u32> = super::created_by(&stmts)
        .into_iter()
        .filter(|f| !fns.contains(f))
        .collect();
    let around_it = |f: &u32| ctx.parent_function.get(f).is_some_and(|p| seen.contains(p));
    if !others.iter().all(around_it) {
        return Err("creates a closure on the creator's scope");
    }
    let params: BTreeMap<String, u32> = given
        .iter()
        .enumerate()
        .map(|(i, (k, _))| (k.clone(), i as u32))
        .collect();
    let mut to = made::ToHelper {
        owner: like,
        helper,
        params: &params,
        fns,
        others: &others,
        envs: envs.as_ref(),
        refused: false,
    };
    for s in &mut stmts {
        to.visit_statement(s);
    }
    if to.refused {
        return Err("creates a closure on the creator's scope");
    }
    let wanted = given
        .iter()
        .map(|(_, e)| match e {
            Expression::Value(Value::Binding(Binding::Variable(v))) => v.name.clone(),
            _ => String::new(),
        })
        .collect();
    let bodies: Vec<(u32, Vec<Statement>)> =
        sites.iter().map(|(g, _)| (*g, all_ir[g].clone())).collect();
    let creations: Vec<_> = fns
        .iter()
        .filter_map(|f| Some((*f, ctx.shared_creations.get(f)?.clone())))
        .collect();
    let callee = made::register(
        all_ir,
        ctx,
        param_names,
        fns,
        (helper, stmts),
        wanted,
        (like, home),
        names,
    );
    let called = Called {
        id: helper,
        callee,
        stored: None,
        steps: &steps,
        seen: Some(&seen),
    };
    let (done, taken) = call_all(all_ir, ctx, &called, fns, sites, scopes, once, users);
    if done.replaced < sites.len() {
        all_ir.extend(bodies);
        ctx.shared_creations.extend(creations);
        made::forget(all_ir, ctx, param_names, fns, helper);
        return Err("not every copy can call it");
    }
    Ok((done, taken))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(owner: u32) -> Statement {
        let mut v = Var::from("c0");
        v.slot = Some(SlotRef { owner, slot: 0 });
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(v)),
            value: Expression::constant(Constant::Undefined),
        }
    }

    fn branch(then_body: Vec<Statement>, else_body: Vec<Statement>) -> Statement {
        Statement::If {
            condition: Expression::constant(Constant::Undefined),
            then_body,
            else_body,
        }
    }

    // The copy of scope 50 is the first statement of the `then` side.
    fn after(list: &[Statement]) -> Option<bool> {
        let at = match &list[0] {
            Statement::If { then_body, .. } => then_body.as_ptr() as usize,
            Statement::While { body, .. } => body.as_ptr() as usize,
            _ => unreachable!(),
        };
        used_after(list, at, 1, 50)
    }

    // `if (sub) { <copy> } else { syncUnsub = true; }`: the store is on a way
    // that does not run the copy.
    #[test]
    fn the_other_side_of_an_if_is_not_after_the_copy() {
        assert_eq!(after(&[branch(vec![set(50)], vec![set(50)])]), Some(false));
        assert_eq!(after(&[branch(vec![set(50)], vec![]), set(7)]), Some(false));
    }

    #[test]
    fn what_follows_the_copy_or_its_loop_is_after_it() {
        assert_eq!(after(&[branch(vec![set(50)], vec![]), set(50)]), Some(true));
        assert_eq!(after(&[branch(vec![set(50), set(50)], vec![])]), Some(true));
        let looped = Statement::While {
            condition: Expression::constant(Constant::Undefined),
            body: vec![set(50)],
        };
        assert_eq!(after(&[looped]), Some(true));
    }
}
