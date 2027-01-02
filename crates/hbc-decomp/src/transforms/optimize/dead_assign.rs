use std::collections::HashSet;

use crate::ir::{stmt_uses_register, AssignTarget, Binding, Expression, Statement, Value};

// `captured`: the names a nested function uses. A call between two stores of
// one can run a closure that reads the first (`done = true; await show(); done =
// false`), and inside a `try` it can throw into code that reads the name.
pub(super) fn remove_dead_assignments(
    stmts: Vec<Statement>,
    captured: &HashSet<String>,
) -> Vec<Statement> {
    let mut first = FirstStores::default();
    for s in &stmts {
        crate::ir::Visitor::visit_statement(&mut first, s);
    }
    let cx = Reads {
        captured,
        unset: &first.unset,
    };
    drop_dead(stmts, &cx, &Thrown::Nowhere)
}

struct Reads<'a> {
    captured: &'a HashSet<String>,
    // Variables whose first store is their only one of `undefined`, outside any
    // loop: what they hold before it too, so it is dead whatever reads them. By
    // variable, not name: sibling blocks each start a slot of one spelling.
    unset: &'a HashSet<Which>,
}

// What reads a name when a statement throws.
enum Thrown {
    Nowhere,
    // The handlers around it, which leave the function.
    Handlers(HashSet<OwnedKey>),
    // A handler that runs on into the code after it.
    Anywhere,
}

impl Thrown {
    fn reads(&self, key: &Key) -> bool {
        match self {
            Thrown::Nowhere => false,
            Thrown::Handlers(keys) => keys.contains(&OwnedKey::of(key)),
            Thrown::Anywhere => true,
        }
    }

    // For the body of a `try` with this `catch` and `finally`.
    fn inside(&self, catch_body: &[Statement], finally_body: &[Statement]) -> Thrown {
        let leaves =
            |b: &[Statement]| matches!(b.last(), Some(Statement::Throw(_) | Statement::Return(_)));
        let mut keys = match self {
            Thrown::Anywhere => return Thrown::Anywhere,
            Thrown::Handlers(keys) => keys.clone(),
            Thrown::Nowhere => HashSet::new(),
        };
        // No handler body: the `catch` is empty and runs on, or there is only a
        // `finally`, which rethrows.
        if !leaves(catch_body) && !(catch_body.is_empty() && !finally_body.is_empty()) {
            return Thrown::Anywhere;
        }
        struct Keys<'k>(&'k mut HashSet<OwnedKey>);
        impl<'a> crate::ir::Visitor<'a> for Keys<'_> {
            fn visit_expression(&mut self, e: &'a Expression) {
                match e {
                    Expression::Value(Value::Binding(Binding::Variable(n))) => {
                        self.0.insert(OwnedKey::Var(n.name.clone()));
                    }
                    Expression::Value(Value::Binding(Binding::Register(r))) => {
                        self.0.insert(OwnedKey::Reg(*r));
                    }
                    _ => {}
                }
                self.walk_expression(e);
            }
        }
        let mut reads = Keys(&mut keys);
        for s in catch_body.iter().chain(finally_body) {
            crate::ir::Visitor::visit_statement(&mut reads, s);
        }
        Thrown::Handlers(keys)
    }
}

#[derive(Default)]
struct FirstStores {
    seen: HashSet<Which>,
    unset: HashSet<Which>,
    in_loop: bool,
}

impl<'a> crate::ir::Visitor<'a> for FirstStores {
    fn visit_statement(&mut self, s: &'a Statement) {
        if let Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(n)),
            value,
        } = s
        {
            let which = which(n);
            let first = self.seen.insert(which.clone());
            if is_undefined(value) {
                if first && !self.in_loop {
                    self.unset.insert(which);
                } else {
                    self.unset.remove(&which);
                }
            }
        }
        let was = self.in_loop;
        self.in_loop |= matches!(
            s,
            Statement::While { .. }
                | Statement::DoWhile { .. }
                | Statement::For { .. }
                | Statement::ForIn { .. }
                | Statement::ForOf { .. }
        );
        self.walk_statement(s);
        self.in_loop = was;
    }
}

// The variable: its identity, or its name when it carries none.
type Which = (Option<crate::ir::Identity>, String);

fn which(v: &crate::ir::Var) -> Which {
    let id = v.identity();
    let name = if id.is_none() {
        v.name.clone()
    } else {
        String::new()
    };
    (id, name)
}

// Whether the first of two stores is kept for the readers below: where both write
// one variable, or each a slot of its own, which come apart later
// (`name_sharing_locals`). Any other two that share a name print over each other
// whatever is kept.
fn kept_for_readers(a: &Statement, b: &Statement) -> bool {
    let of = |s: &Statement| match s {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(v)),
            ..
        } => Some(which(v)),
        Statement::Let { name, .. } => Some(which(name)),
        _ => None,
    };
    let slot = |w: &Option<Which>| matches!(w, Some((Some(crate::ir::Identity::Slot(_)), _)));
    let (a, b) = (of(a), of(b));
    a == b || slot(&a) && slot(&b)
}

fn is_undefined(e: &Expression) -> bool {
    matches!(
        e,
        Expression::Value(Value::Constant(crate::ir::Constant::Undefined))
    )
}

fn drop_dead(stmts: Vec<Statement>, cx: &Reads<'_>, thrown: &Thrown) -> Vec<Statement> {
    // A store `X = value` is dead when, scanning forward in this flat sequence, a
    // later statement overwrites X before anything reads it. The scan stops at the
    // first control-flow statement (if/loop/return/...), which could read X in a
    // branch, so only straight-line runs are considered (safe and covers the Metro
    // bootstrap's flat `__d(...)` list). A dead pure store is dropped entirely; a
    // dead store of a side-effecting call keeps the call and drops the target.
    let n = stmts.len();
    let mut dead: Vec<bool> = vec![false; n];
    // The next statement in the same straight-line run that overwrites each
    // store's key: only up to there can a read make the store live, and with no
    // such statement the store is live. Found in one backward pass, so a long
    // flat run (the Metro bootstrap's) isn't rescanned from every store.
    let mut next_overwrite: Vec<Option<usize>> = vec![None; n];
    let mut ahead: std::collections::HashMap<OwnedKey, usize> = std::collections::HashMap::new();
    for (i, stmt) in stmts.iter().enumerate().rev() {
        if !is_straight_line(stmt) {
            ahead.clear();
            continue;
        }
        if let Statement::Assign { target, .. } = stmt {
            if let Some(key) = target_key(target) {
                next_overwrite[i] = ahead.get(&OwnedKey::of(&key)).copied();
            }
        }
        if let Some(key) = overwritten_key(stmt) {
            ahead.insert(key, i);
        }
    }
    for (i, stmt) in stmts.iter().enumerate() {
        if let Statement::Assign { target, value } = stmt {
            if let (Some(key), Some(end)) = (target_key(target), next_overwrite[i]) {
                let captured = matches!(&key, Key::Var(n) if cx.captured.contains(n))
                    && kept_for_readers(stmt, &stmts[end]);
                let held = is_undefined(value)
                    && matches!(target, AssignTarget::Binding(Binding::Variable(v)) if cx.unset.contains(&which(v)));
                let seen = !held && (captured || thrown.reads(&key));
                if overwritten_before_read(&stmts[..=end], i + 1, &key, seen) {
                    dead[i] = true;
                    if crate::analysis::closure::bindings::enabled() {
                        note_same_store(stmt, &stmts[end]);
                    }
                }
            }
        }
    }

    let mut result = Vec::with_capacity(n);
    for (i, stmt) in stmts.into_iter().enumerate() {
        if dead[i] {
            let Statement::Assign { target, value } = stmt else {
                unreachable!()
            };
            if is_trivial_value(&value) {
                // A pure copy or scalar constant carries no data, so a dead store of
                // it is pure noise and is dropped.
                continue;
            }
            // A literal object/array/string carries data a reader wants to see, so
            // the whole assignment is kept even when the store is dead. Register
            // reuse collapses several distinct literals onto one variable (`obj =
            // {A}; obj = {B}; exports = {a: obj, b: obj}`), and dropping the
            // overwritten ones would delete the A and B objects entirely. This holds
            // even when the literal reports side effects: an object whose method body
            // calls `require` (`{ inlineRequire() { return require(N) } }`) is side
            // effecting by that measure, but defining it runs nothing, so it must be
            // kept as an assignment rather than turned into a no-op object statement.
            if is_literal_data(&value) || !value.has_side_effects() {
                result.push(Statement::Assign { target, value });
                continue;
            }
            // A dead store of a bare side-effecting call keeps the call, drops the
            // target (`nativePerformanceNowResult = __d(...)` becomes `__d(...)`).
            result.push(Statement::Expr(value));
            continue;
        }
        let optimized = match stmt {
            Statement::If {
                condition,
                then_body,
                else_body,
            } => Statement::If {
                condition,
                then_body: drop_dead(then_body, cx, thrown),
                else_body: drop_dead(else_body, cx, thrown),
            },
            Statement::While { condition, body } => Statement::While {
                condition,
                body: drop_dead(body, cx, thrown),
            },
            Statement::DoWhile { body, condition } => Statement::DoWhile {
                body: drop_dead(body, cx, thrown),
                condition,
            },
            Statement::For {
                init,
                condition,
                update,
                body,
            } => Statement::For {
                init,
                condition,
                update,
                body: drop_dead(body, cx, thrown),
            },
            Statement::ForIn {
                variable,
                object,
                body,
            } => Statement::ForIn {
                variable,
                object,
                body: drop_dead(body, cx, thrown),
            },
            Statement::ForOf {
                variable,
                iterable,
                body,
            } => Statement::ForOf {
                variable,
                iterable,
                body: drop_dead(body, cx, thrown),
            },
            Statement::TryCatch {
                try_body,
                catch_body,
                finally_body,
                catch_param,
            } => Statement::TryCatch {
                try_body: {
                    let inner = thrown.inside(&catch_body, &finally_body);
                    drop_dead(try_body, cx, &inner)
                },
                catch_body: drop_dead(catch_body, cx, thrown),
                finally_body: drop_dead(finally_body, cx, thrown),
                catch_param,
            },
            Statement::Switch {
                discriminant,
                cases,
                default,
            } => Statement::Switch {
                discriminant,
                cases: cases
                    .into_iter()
                    .map(|(c, body)| (c, drop_dead(body, cx, thrown)))
                    .collect(),
                default: default.map(|d| drop_dead(d, cx, thrown)),
            },
            Statement::Block(inner) => Statement::Block(drop_dead(inner, cx, thrown)),
            _ => stmt,
        };
        result.push(optimized);
    }

    result
}

// For the wrong-variable check: `x = this; x = this` between two variables of
// one spelling. The first store goes as dead by name, which is the store of
// one into the other: both hold that value.
fn note_same_store(dead: &Statement, live: &Statement) {
    let parts = |s: &Statement| match s {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(v)),
            value: Expression::Value(value),
        }
        | Statement::Let {
            name: v,
            value: Expression::Value(value),
            ..
        } => Some((v.clone(), value.clone())),
        _ => None,
    };
    if let (Some((a, x)), Some((b, y))) = (parts(dead), parts(live)) {
        let same = match (&x, &y) {
            (Value::Binding(Binding::Variable(x)), Value::Binding(Binding::Variable(y))) => {
                x.identity().is_some() && x.identity() == y.identity()
            }
            (x, y) => x == y,
        };
        if same {
            crate::ir::merges::dropped(&b, &a);
        }
    }
}

// A value that carries no data worth preserving: a copy of another binding or a
// scalar constant. An object/array literal, a string, or any computed expression
// is NOT trivial (it holds data), so a dead store of it is kept.
pub(super) fn is_trivial_value(e: &Expression) -> bool {
    use crate::ir::Constant;
    match e {
        Expression::Value(Value::Binding(Binding::Variable(_)))
        | Expression::Value(Value::Binding(Binding::Register(_)))
        | Expression::Value(Value::Parameter(_))
        | Expression::Value(Value::This) => true,
        Expression::Value(Value::Constant(c)) => {
            !matches!(c, Constant::String(_) | Constant::BigInt(_))
        }
        // `x.y` / `a[0]` on a trivial base is a copy, not new data.
        Expression::Member { object, .. } => is_trivial_value(object),
        _ => false,
    }
}

// A literal that holds data: an object or array literal, or a string/bigint
// constant. Kept as an assignment even when dead, and even when it reports side
// effects (a method body inside the object may reference a call).
fn is_literal_data(e: &Expression) -> bool {
    use crate::ir::Constant;
    matches!(
        e,
        Expression::Object { .. }
            | Expression::Array { .. }
            | Expression::Value(Value::Constant(Constant::String(_) | Constant::BigInt(_)))
    )
}

// Scan forward from `start` in a flat statement run: return true if `key` is
// overwritten by a full store before any statement reads it. Stops (returning
// false, i.e. treat as live) at the first control-flow statement, since a branch
// could read the value. `seen`: code run on the way can read it too.
fn overwritten_before_read(stmts: &[Statement], start: usize, key: &Key, seen: bool) -> bool {
    for stmt in &stmts[start..] {
        if !is_straight_line(stmt) {
            return false;
        }
        if uses_key(stmt, key) || (seen && runs_code(stmt)) {
            return false;
        }
        if overwrites(stmt, key) {
            return true;
        }
    }
    false
}

// Whether a straight-line statement can run other code, or throw.
fn runs_code(stmt: &Statement) -> bool {
    match stmt {
        Statement::Assign { target, value } => {
            !matches!(target, AssignTarget::Binding(_)) || calls(value)
        }
        Statement::Let { value, .. } | Statement::Expr(value) => calls(value),
        _ => true,
    }
}

fn is_math(e: &Expression) -> bool {
    use crate::ir::PropertyKey;
    match e {
        Expression::Value(Value::Binding(Binding::Variable(n))) => n.name == "Math",
        Expression::Member {
            object,
            property: PropertyKey::Ident(p),
            ..
        } => p == "Math" && matches!(object.as_ref(), Expression::Value(Value::Global)),
        _ => false,
    }
}

// Side effects other than loading a module or a `Math` function, which run
// none of this module's closures.
fn calls(value: &Expression) -> bool {
    match value {
        Expression::Call { callee, arguments } if matches!(callee.as_ref(), Expression::Member { object, .. } if is_math(object)) => {
            arguments.iter().any(calls)
        }
        Expression::Call { callee, .. }
            if matches!(
                callee.as_ref(),
                Expression::Value(Value::Binding(Binding::Variable(n))) if n.name == "require"
            ) =>
        {
            false
        }
        _ => value.has_side_effects(),
    }
}

// A statement with no control flow of its own: a plain assignment or a bare
// expression. Anything else may read the value inside a branch/loop/return, so the
// forward scan stops there.
fn is_straight_line(stmt: &Statement) -> bool {
    matches!(
        stmt,
        Statement::Assign { .. } | Statement::Expr(_) | Statement::Let { .. }
    )
}

// A location that a store can target and a later store can overwrite. Only simple
// register/variable targets are tracked; member/index stores are not dead-store
// candidates (they may alias).
enum Key {
    Reg(u32),
    Var(String),
}

// A `Key` to look up: what `overwrites` matches, by register or by name.
#[derive(Clone, PartialEq, Eq, Hash)]
enum OwnedKey {
    Reg(u32),
    Var(String),
}

impl OwnedKey {
    fn of(key: &Key) -> Self {
        match key {
            Key::Reg(r) => OwnedKey::Reg(*r),
            Key::Var(name) => OwnedKey::Var(name.clone()),
        }
    }
}

// The key `stmt` overwrites, as `overwrites` sees it.
fn overwritten_key(stmt: &Statement) -> Option<OwnedKey> {
    match stmt {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(r)),
            ..
        } => Some(OwnedKey::Reg(*r)),
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(n)),
            ..
        } => Some(OwnedKey::Var(n.name.clone())),
        Statement::Let { name, .. } => Some(OwnedKey::Var(name.name.clone())),
        _ => None,
    }
}

fn target_key(target: &AssignTarget) -> Option<Key> {
    match target {
        AssignTarget::Binding(Binding::Register(r)) => Some(Key::Reg(*r)),
        AssignTarget::Binding(Binding::Variable(name)) => Some(Key::Var(name.name.clone())),
        _ => None,
    }
}

fn overwrites(stmt: &Statement, key: &Key) -> bool {
    match (stmt, key) {
        (
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(r)),
                ..
            },
            Key::Reg(k),
        ) => r == k,
        (
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(n)),
                ..
            },
            Key::Var(k),
        ) => n == k,
        (Statement::Let { name, .. }, Key::Var(k)) => name == k,
        _ => false,
    }
}

fn uses_key(stmt: &Statement, key: &Key) -> bool {
    match key {
        Key::Reg(r) => stmt_uses_register(stmt, *r),
        Key::Var(name) => stmt_uses_variable(stmt, name),
    }
}

// Whether a statement reads variable `name` anywhere in its expressions.
fn stmt_uses_variable(stmt: &Statement, name: &str) -> bool {
    use crate::ir::Visitor;
    struct V<'a> {
        name: &'a str,
        found: bool,
    }
    impl<'a> Visitor<'a> for V<'_> {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(n))) = e {
                if n == self.name {
                    self.found = true;
                }
            }
            self.walk_expression(e);
        }
    }
    let mut v = V { name, found: false };
    v.visit_statement(stmt);
    v.found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{Constant, PropertyKey};

    fn call(name: &str) -> Expression {
        // A call has side effects by default in `has_side_effects`.
        Expression::Call {
            callee: Box::new(Expression::Value(Value::Binding(Binding::Variable(
                name.into(),
            )))),
            arguments: vec![Expression::Value(Value::Constant(Constant::Integer(0)))],
        }
    }

    #[test]
    fn dead_store_of_side_effecting_call_keeps_call_drops_target() {
        // `x = __d(0); x = __r(0);` -> the first store is dead, keep the call only.
        let stmts = vec![
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable("x".into())),
                value: call("__d"),
            },
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable("x".into())),
                value: call("__r"),
            },
        ];
        let out = remove_dead_assignments(stmts, &HashSet::new());
        // First becomes a bare Expr(call), second stays (last store, not overwritten).
        assert!(matches!(&out[0], Statement::Expr(Expression::Call { .. })));
        assert!(matches!(&out[1], Statement::Assign { .. }));
    }

    #[test]
    fn live_store_is_kept() {
        // `x = f(); g(x);` -> x is read, keep the assignment.
        let stmts = vec![
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable("x".into())),
                value: call("f"),
            },
            Statement::Expr(Expression::Call {
                callee: Box::new(Expression::Value(Value::Binding(Binding::Variable(
                    "g".into(),
                )))),
                arguments: vec![Expression::Value(Value::Binding(Binding::Variable(
                    "x".into(),
                )))],
            }),
        ];
        let out = remove_dead_assignments(stmts, &HashSet::new());
        assert!(matches!(&out[0], Statement::Assign { .. }));
    }

    #[test]
    fn read_before_overwrite_is_kept() {
        // `x = f(); y.k = x; x = g();` -> next stmt reads x, so the first store lives.
        let stmts = vec![
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable("x".into())),
                value: call("f"),
            },
            Statement::Assign {
                target: AssignTarget::Member {
                    object: Expression::Value(Value::Binding(Binding::Variable("y".into()))),
                    property: "k".into(),
                    own: false,
                },
                value: Expression::Value(Value::Binding(Binding::Variable("x".into()))),
            },
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable("x".into())),
                value: call("g"),
            },
        ];
        let out = remove_dead_assignments(stmts, &HashSet::new());
        assert!(matches!(&out[0], Statement::Assign { .. }));
        let _ = PropertyKey::Ident("k".into());
    }

    fn set(name: &str, value: Expression) -> Statement {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(name.into())),
            value,
        }
    }

    fn flag(b: bool) -> Expression {
        Expression::Value(Value::Constant(Constant::Bool(b)))
    }

    // `done = true; show(); done = false`: `show` reads `done`.
    #[test]
    fn a_captured_store_before_a_call_is_kept() {
        let stmts = || {
            vec![
                set("done", flag(true)),
                Statement::Expr(call("show")),
                set("done", flag(false)),
            ]
        };
        let captured = HashSet::from(["done".to_string()]);
        assert_eq!(remove_dead_assignments(stmts(), &captured).len(), 3);
        assert_eq!(remove_dead_assignments(stmts(), &HashSet::new()).len(), 2);
    }

    // Two blocks each start a `v` of their own at `undefined`: both stores are
    // what the variable holds already, though they share a name.
    #[test]
    fn the_first_undefined_store_is_counted_per_variable() {
        let slot = |owner: u32, value: Expression| {
            let mut v = crate::ir::Var::from("v");
            v.slot = Some(crate::ir::SlotRef { owner, slot: 0 });
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(v)),
                value,
            }
        };
        let block = |owner: u32| {
            vec![
                slot(owner, Expression::constant(Constant::Undefined)),
                Statement::Expr(call("show")),
                slot(owner, flag(true)),
            ]
        };
        let stmts = vec![Statement::Block(block(1)), Statement::Block(block(2))];
        let captured = HashSet::from(["v".to_string()]);
        for b in remove_dead_assignments(stmts, &captured) {
            assert!(matches!(&b, Statement::Block(b) if b.len() == 2), "{b:?}");
        }
    }

    // The same name on two variables: they print over each other either way.
    #[test]
    fn a_store_overwritten_by_another_variable_of_its_name_is_not_kept() {
        let mut first = crate::ir::Var::from("done");
        first.local = Some(crate::ir::LocalRef {
            function: 1,
            reg: 5,
        });
        let stmts = vec![
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(first)),
                value: flag(true),
            },
            Statement::Expr(call("show")),
            set("done", flag(false)),
        ];
        let captured = HashSet::from(["done".to_string()]);
        assert_eq!(remove_dead_assignments(stmts, &captured).len(), 2);
    }

    // Two slots under one name take names of their own later: both stores stay.
    #[test]
    fn a_store_overwritten_by_another_slot_of_its_name_is_kept() {
        let slot = |owner: u32, value: bool| {
            let mut v = crate::ir::Var::from("done");
            v.slot = Some(crate::ir::SlotRef { owner, slot: 0 });
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(v)),
                value: flag(value),
            }
        };
        let stmts = vec![slot(1, true), Statement::Expr(call("show")), slot(2, false)];
        let captured = HashSet::from(["done".to_string()]);
        assert_eq!(remove_dead_assignments(stmts, &captured).len(), 3);
    }

    // `try { n = 1; n = f(); } catch { use(n) }`: `f` can throw.
    #[test]
    fn a_store_before_a_call_in_a_try_is_kept() {
        let out = remove_dead_assignments(
            vec![Statement::TryCatch {
                try_body: vec![set("n", flag(true)), set("n", call("f"))],
                catch_param: None,
                catch_body: Vec::new(),
                finally_body: Vec::new(),
            }],
            &HashSet::new(),
        );
        let Statement::TryCatch { try_body, .. } = &out[0] else {
            panic!("{out:?}");
        };
        assert_eq!(try_body.len(), 2);
    }
}
