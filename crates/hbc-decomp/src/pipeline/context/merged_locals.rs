// Which locals can print as the outer variable they are stored into.
//
// `x = f(); <outer x> = x` prints as `x = f()`: the local and the outer variable have
// one name, and the store between them goes. That holds the app's behaviour only where
// nothing can tell the two apart. From a write of the local to its store no code runs
// that could read the outer variable, and none leaves the body; and the local is not
// read once the outer variable may have moved on.

use crate::ir::{AssignTarget, Binding, Expression, Statement, Value, Var, Visitor};
use std::collections::{BTreeMap, HashMap, HashSet};

// A set of the names in `Walk::outer`, a bit each.
#[derive(Clone, PartialEq)]
struct Names(Vec<u64>);

impl Names {
    fn none_of(count: usize) -> Self {
        Self(vec![0; count.div_ceil(64)])
    }

    fn insert(&mut self, i: usize) {
        self.0[i / 64] |= 1 << (i % 64);
    }

    fn remove(&mut self, i: usize) {
        self.0[i / 64] &= !(1 << (i % 64));
    }

    fn contains(&self, i: usize) -> bool {
        self.0[i / 64] & (1 << (i % 64)) != 0
    }

    fn extend(&mut self, other: &Self) {
        for (a, b) in self.0.iter_mut().zip(&other.0) {
            *a |= b;
        }
    }
}

#[derive(Clone, PartialEq)]
struct State {
    // Locals written and not stored yet.
    unsaved: Names,
    // Locals whose outer variable may hold another value by now.
    stale: Names,
}

impl State {
    fn join(&mut self, other: &State) {
        self.unsaved.extend(&other.unsaved);
        self.stale.extend(&other.stale);
    }
}

struct Walk {
    // The outer variables a local of the same name is stored into, numbered.
    outer: HashMap<String, usize>,
    // Those a call may change.
    changing: Names,
    now: State,
    // Every local that was stale at some point: what a jump out of a loop may bring.
    ever_stale: Names,
    apart: Names,
}

// The locals stored into an outer variable of their name that a print under one name
// would keep exact. `may_change` tells whether a call can change a captured variable.
pub(super) fn merging_locals(
    body: &[Statement],
    may_change: &dyn Fn(&Binding) -> bool,
) -> HashSet<String> {
    let mut stores = Stores(BTreeMap::new());
    body.iter().for_each(|s| stores.visit_statement(s));
    if stores.0.is_empty() {
        return HashSet::new();
    }
    let none = Names::none_of(stores.0.len());
    let mut walk = Walk {
        outer: HashMap::new(),
        changing: none.clone(),
        now: State {
            unsaved: none.clone(),
            stale: none.clone(),
        },
        ever_stale: none.clone(),
        apart: none,
    };
    for (i, (name, var)) in stores.0.into_iter().enumerate() {
        walk.outer.insert(name, i);
        if may_change(&Binding::Variable(var)) {
            walk.changing.insert(i);
        }
    }
    walk.list(body);
    walk.leave();
    let apart = walk.apart;
    (walk.outer.into_iter())
        .filter(|&(_, i)| !apart.contains(i))
        .map(|(name, _)| name)
        .collect()
}

// `<slot x> = x`: the slot.
fn store_of_own_name(s: &Statement) -> Option<&Var> {
    let (to, value) = match s {
        Statement::Let { name, value, .. } => (name, value),
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(v)),
            value,
        } => (v, value),
        _ => return None,
    };
    let Expression::Value(Value::Binding(Binding::Variable(from))) = value else {
        return None;
    };
    (to.slot.is_some() && from.slot.is_none() && from.name == to.name).then_some(to)
}

struct Stores(BTreeMap<String, Var>);

impl<'a> Visitor<'a> for Stores {
    fn visit_statement(&mut self, s: &'a Statement) {
        if let Some(to) = store_of_own_name(s) {
            self.0.entry(to.name.clone()).or_insert_with(|| to.clone());
        }
        self.walk_statement(s);
    }
}

impl Walk {
    fn list(&mut self, body: &[Statement]) {
        body.iter().for_each(|s| self.visit_statement(s));
    }

    // Other code runs, or control leaves the body.
    fn leave(&mut self) {
        self.apart.extend(&self.now.unsaved);
        self.now.unsaved.0.fill(0);
    }

    fn call(&mut self) {
        self.leave();
        self.now.stale.extend(&self.changing);
        self.ever_stale.extend(&self.changing);
    }

    fn write(&mut self, to: &Var, value: &Expression) {
        let Some(&i) = self.outer.get(&to.name) else {
            return;
        };
        let from = match value {
            Expression::Value(Value::Binding(Binding::Variable(v))) if v.name == to.name => {
                Some(v.slot.is_some())
            }
            _ => None,
        };
        let copies_the_other = from == Some(to.slot.is_none());
        self.now.unsaved.remove(i);
        if copies_the_other {
            self.now.stale.remove(i);
        } else if to.slot.is_some() {
            self.now.stale.insert(i);
            self.ever_stale.insert(i);
        } else {
            self.now.stale.remove(i);
            self.now.unsaved.insert(i);
        }
    }

    // A list run from the state at hand, zero or more times.
    fn repeat(&mut self, mut run: impl FnMut(&mut Self)) {
        for _ in 0..2 {
            let before = self.now.clone();
            let ever = self.ever_stale.clone();
            run(self);
            self.now.join(&before);
            // Another run would start as this one did. Nested loops double the runs.
            if self.now == before && self.ever_stale == ever {
                break;
            }
        }
        self.after_jumps();
    }

    // Past a statement that jumps can leave: any state inside may be the one here.
    // What was unsaved at a jump is apart already.
    fn after_jumps(&mut self) {
        self.now.stale.extend(&self.ever_stale);
    }

    fn rebind(&mut self, name: &str) {
        if let Some(&i) = self.outer.get(name) {
            self.apart.insert(i);
        }
    }
}

impl<'a> Visitor<'a> for Walk {
    fn visit_statement(&mut self, s: &'a Statement) {
        match s {
            Statement::Let { name, value, .. } => {
                // The store itself reads the local, which is what it is for.
                self.visit_expression(value);
                self.write(name, value);
            }
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(v)),
                value,
            } => {
                self.visit_expression(value);
                self.write(v, value);
            }
            Statement::Return(_)
            | Statement::Throw(_)
            | Statement::Break(_)
            | Statement::Continue(_)
            | Statement::Goto(_)
            | Statement::CondGoto { .. } => {
                self.walk_statement(s);
                self.leave();
            }
            Statement::If {
                condition,
                then_body,
                else_body,
            } => {
                self.visit_expression(condition);
                let before = self.now.clone();
                self.list(then_body);
                let then = std::mem::replace(&mut self.now, before);
                self.list(else_body);
                self.now.join(&then);
            }
            Statement::While { condition, body } => self.repeat(|w| {
                w.visit_expression(condition);
                w.list(body);
            }),
            Statement::DoWhile { body, condition } => self.repeat(|w| {
                w.list(body);
                w.visit_expression(condition);
            }),
            Statement::For {
                init,
                condition,
                update,
                body,
            } => {
                if let Some(init) = init {
                    self.visit_statement(init);
                }
                self.repeat(|w| {
                    if let Some(c) = condition {
                        w.visit_expression(c);
                    }
                    w.list(body);
                    if let Some(u) = update {
                        w.visit_statement(u);
                    }
                });
            }
            Statement::ForOf {
                variable,
                iterable: over,
                body,
            }
            | Statement::ForIn {
                variable,
                object: over,
                body,
            } => {
                self.rebind(variable);
                self.visit_expression(over);
                self.repeat(|w| {
                    w.call();
                    w.list(body);
                });
            }
            Statement::Switch {
                discriminant,
                cases,
                default,
            } => {
                self.visit_expression(discriminant);
                let entry = self.now.clone();
                for (test, body) in cases {
                    self.now.join(&entry);
                    self.visit_expression(test);
                    self.list(body);
                }
                self.now.join(&entry);
                self.list(default.as_deref().unwrap_or(&[]));
                self.after_jumps();
            }
            Statement::TryCatch {
                try_body,
                catch_param,
                catch_body,
                finally_body,
            } => {
                if let Some(p) = catch_param {
                    self.rebind(p);
                }
                // Anything in the block may throw, a property read too.
                self.leave();
                self.list(try_body);
                self.leave();
                self.after_jumps();
                self.list(catch_body);
                self.after_jumps();
                self.list(finally_body);
            }
            Statement::Class { .. } => {
                self.call();
                self.walk_statement(s);
                self.call();
            }
            _ => self.walk_statement(s),
        }
    }

    fn visit_expression(&mut self, e: &'a Expression) {
        if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
            if let Some(&i) = self.outer.get(&v.name) {
                let split = match v.slot {
                    Some(_) => self.now.unsaved.contains(i),
                    None => self.now.stale.contains(i),
                };
                if split {
                    self.apart.insert(i);
                }
            }
        }
        self.walk_expression(e);
        if matches!(
            e,
            Expression::Call { .. }
                | Expression::New { .. }
                | Expression::Assignment { .. }
                | Expression::Yield { .. }
                | Expression::Await(_)
                | Expression::Unknown { .. }
        ) {
            self.call();
        }
    }

    // A variable written inside an expression or a pattern.
    fn visit_assign_target(&mut self, t: &'a AssignTarget) {
        if let AssignTarget::Binding(Binding::Variable(v)) = t {
            self.rebind(&v.name);
        }
        self.walk_assign_target(t);
    }
}

#[cfg(test)]
mod tests {
    use super::merging_locals;
    use crate::ir::{AssignTarget, Binding, Constant, Expression, SlotRef, Statement, Value, Var};

    fn var(name: &str, outer: bool) -> Expression {
        Expression::Value(Value::Binding(Binding::Variable(target(name, outer))))
    }

    fn target(name: &str, outer: bool) -> Var {
        Var {
            name: name.into(),
            slot: outer.then_some(SlotRef { owner: 1, slot: 0 }),
            local: None,
        }
    }

    fn set(name: &str, outer: bool, value: Expression) -> Statement {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(target(name, outer))),
            value,
        }
    }

    fn num() -> Expression {
        Expression::constant(Constant::Integer(1))
    }

    fn call() -> Expression {
        Expression::call(var("f", false), vec![])
    }

    fn store() -> Statement {
        set("x", true, var("x", false))
    }

    fn when(condition: Expression, then_body: Vec<Statement>) -> Statement {
        Statement::If {
            condition,
            then_body,
            else_body: vec![],
        }
    }

    // Whether `x` can print as the outer `x`, which a call may change if `changes`.
    fn merges(body: &[Statement], changes: bool) -> bool {
        merging_locals(body, &|_| changes).contains("x")
    }

    #[test]
    fn a_value_stored_at_once_merges() {
        assert!(merges(&[set("x", false, call()), store()], false));
    }

    // `x = x || f()`: the outer variable is read, then written once either way.
    #[test]
    fn a_default_worked_out_in_steps_merges() {
        let body = [
            set("x", false, var("x", true)),
            when(var("x", false), vec![set("x", false, call())]),
            store(),
        ];
        assert!(merges(&body, true));
    }

    #[test]
    fn a_write_that_is_never_stored_is_apart() {
        let body = [set("x", false, call()), store(), set("x", false, num())];
        assert!(!merges(&body, false));
    }

    #[test]
    fn a_call_before_the_store_sees_the_old_value() {
        let body = [set("x", false, num()), Statement::Expr(call()), store()];
        assert!(!merges(&body, false));
    }

    #[test]
    fn a_read_of_the_outer_variable_before_the_store_is_apart() {
        let body = [
            set("x", false, num()),
            set("y", false, var("x", true)),
            store(),
        ];
        assert!(!merges(&body, false));
    }

    #[test]
    fn a_return_before_the_store_is_apart() {
        let body = [
            set("x", false, num()),
            when(var("y", false), vec![Statement::Return(None)]),
            store(),
        ];
        assert!(!merges(&body, false));
    }

    #[test]
    fn a_read_after_a_call_is_apart_only_if_the_call_may_change_the_variable() {
        let body = [
            set("x", false, num()),
            store(),
            Statement::Expr(call()),
            Statement::Return(Some(var("x", false))),
        ];
        assert!(merges(&body, false));
        assert!(!merges(&body, true));
    }

    // Two walks of each loop's body are 2^40 of the innermost one's.
    #[test]
    fn loops_forty_deep_are_walked_in_time() {
        let mut body = vec![set("x", false, call()), store(), Statement::Expr(call())];
        for _ in 0..40 {
            body = vec![Statement::While {
                condition: var("y", false),
                body,
            }];
        }
        assert!(merges(&body, false));
        assert!(merges(&body, true));
    }

    #[test]
    fn a_read_on_the_next_turn_of_a_loop_counts() {
        let body = [
            set("x", false, num()),
            store(),
            Statement::While {
                condition: var("y", false),
                body: vec![set("z", false, var("x", false)), set("x", true, num())],
            },
        ];
        assert!(!merges(&body, false));
    }
}
