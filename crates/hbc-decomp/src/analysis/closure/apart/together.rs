// Where a temporary and a slot share a name because one is copied to the other,
// whether the one name can stand for both: every read of either finds the value the
// name was given last. `old = depth; f(); depth = old` lost its last store when `f`
// sets `depth`, and `n++` twice stored the second value over the first.

use crate::ir::{
    AssignTarget, BinaryOp, Binding, Expression, Statement, UnaryOp, Value, Var, Visitor,
};
use std::collections::{BTreeSet, HashMap};

// What the shared name may hold, a bit each: both values are one, only the
// temporary's, only the slot's.
const SAME: u8 = 1;
const TEMPORARY: u8 = 2;
const SLOT: u8 = 4;
// The temporary's, and the slot, one of the function's own, was never set: no code
// that runs looks for a value in it yet.
const FIRST: u8 = 8;

type State = Vec<u8>;

struct Walk<'a> {
    at: HashMap<&'a str, usize>,
    // A parameter or constant just stored in one of the two, until another statement
    // runs: stored in the other as well, the two are one (`obj = a; slot = a`).
    plain: HashMap<usize, &'a Expression>,
    // Whether a call may store the slot of each name.
    changing: Vec<bool>,
    state: State,
    apart: BTreeSet<usize>,
    // What held at each `break` and `continue`.
    jumps: State,
    // What held at any point of the `try` bodies being walked.
    thrown: State,
}

fn join(into: &mut State, from: &State) {
    for (a, b) in into.iter_mut().zip(from) {
        *a |= b;
    }
}

impl<'a> Walk<'a> {
    fn of(&self, v: &Var) -> Option<(usize, bool)> {
        let i = *self.at.get(v.name.as_str())?;
        Some((i, v.slot.is_some()))
    }

    fn set(&mut self, i: usize, to: u8) {
        self.state[i] = to;
        self.thrown[i] |= to;
    }

    fn temporary(&self, i: usize) -> u8 {
        if self.state[i] & !FIRST == 0 {
            FIRST
        } else {
            TEMPORARY
        }
    }

    fn read(&mut self, i: usize, slot: bool) {
        if self.state[i] & if slot { TEMPORARY | FIRST } else { SLOT } != 0 {
            self.apart.insert(i);
        }
    }

    fn store(&mut self, v: &Var, value: &'a Expression) {
        self.visit_expression(value);
        let Some((i, slot)) = self.of(v) else {
            return;
        };
        let copy = matches!(value, Expression::Value(Value::Binding(Binding::Variable(from)))
            if from.name == v.name && from.slot.is_some() != slot);
        let again = self.plain.get(&i).is_some_and(|p| *p == value);
        // `let x;`: still not set, as far as anything that reads it goes.
        let unset = Expression::Value(Value::Constant(crate::ir::Constant::Undefined));
        if slot && *value == unset && self.state[i] & !FIRST == 0 {
            return;
        }
        let to = match (copy || again, slot) {
            (true, _) => SAME,
            (false, true) => SLOT,
            (false, false) => self.temporary(i),
        };
        self.set(i, to);
        if is_plain(value) {
            self.plain.insert(i, value);
        }
    }

    // Other code runs: it reads the slot, and may store it.
    fn runs(&mut self) {
        for i in 0..self.state.len() {
            if self.state[i] & TEMPORARY != 0 {
                self.apart.insert(i);
            }
            if self.changing[i] && self.state[i] & !FIRST != 0 {
                self.set(i, SLOT);
            }
        }
    }

    fn leaves(&mut self) {
        self.state.iter_mut().for_each(|s| *s = 0);
    }

    fn body(&mut self, stmts: &'a [Statement]) {
        for s in stmts {
            self.visit_statement(s);
        }
    }

    // One of these runs, or none.
    fn one_of(&mut self, bodies: &[&dyn Fn(&mut Self)]) {
        let before = self.state.clone();
        let mut after = vec![0; before.len()];
        for b in bodies {
            self.state.clone_from(&before);
            b(self);
            join(&mut after, &self.state);
        }
        self.state = after;
    }

    // The second time round finds what the first left.
    fn repeated(&mut self, f: impl Fn(&mut Self)) {
        for _ in 0..2 {
            let before = self.state.clone();
            f(self);
            join(&mut self.state, &before);
            let jumps = self.jumps.clone();
            join(&mut self.state, &jumps);
        }
    }
}

impl<'a> Visitor<'a> for Walk<'a> {
    fn visit_expression(&mut self, e: &'a Expression) {
        match e {
            Expression::Value(Value::Binding(Binding::Variable(v))) => {
                if let Some((i, slot)) = self.of(v) {
                    self.read(i, slot);
                }
            }
            // Runs later, if at all.
            Expression::Function { .. } => {}
            Expression::Assignment { target, value } => match &**target {
                AssignTarget::Binding(Binding::Variable(v)) => self.store(v, value),
                t => {
                    self.walk_assign_target(t);
                    self.visit_expression(value);
                }
            },
            Expression::Conditional {
                condition,
                then_expr,
                else_expr,
            } => {
                self.visit_expression(condition);
                self.one_of(&[&|w| w.visit_expression(then_expr), &|w| {
                    w.visit_expression(else_expr)
                }]);
            }
            Expression::Binary {
                op: BinaryOp::And | BinaryOp::Or | BinaryOp::NullishCoalesce,
                left,
                right,
            } => {
                self.visit_expression(left);
                self.one_of(&[&|w| w.visit_expression(right), &|_| {}]);
            }
            _ => {
                self.walk_expression(e);
                if matches!(
                    e,
                    Expression::Call { .. }
                        | Expression::New { .. }
                        | Expression::Await(_)
                        | Expression::Yield { .. }
                        | Expression::Spread(_)
                        | Expression::Unknown { .. }
                ) {
                    self.runs();
                }
            }
        }
    }

    fn visit_assign_target(&mut self, t: &'a AssignTarget) {
        if let AssignTarget::Binding(Binding::Variable(v)) = t {
            if let Some((i, slot)) = self.of(v) {
                let to = if slot { SLOT } else { self.temporary(i) };
                self.set(i, to);
            }
        }
        self.walk_assign_target(t);
    }

    fn visit_statement(&mut self, s: &'a Statement) {
        let stores_plain = match s {
            Statement::Let { name: v, value, .. }
            | Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(v)),
                value,
            } => is_plain(value) && !is_param(v),
            _ => false,
        };
        if !stores_plain {
            self.plain.clear();
        }
        match s {
            Statement::Let { name, value, .. } => self.store(name, value),
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(v)),
                value,
            } => self.store(v, value),
            Statement::Assign { target, value } => {
                if matches!(
                    target,
                    AssignTarget::Member { .. } | AssignTarget::Index { .. }
                ) {
                    self.walk_assign_target(target);
                }
                self.visit_expression(value);
                if !matches!(
                    target,
                    AssignTarget::Member { .. } | AssignTarget::Index { .. }
                ) {
                    self.runs();
                    self.visit_assign_target(target);
                }
            }
            Statement::If {
                condition,
                then_body,
                else_body,
            } => {
                self.visit_expression(condition);
                self.one_of(&[&|w| w.body(then_body), &|w| w.body(else_body)]);
            }
            Statement::Switch {
                discriminant,
                cases,
                default,
            } => {
                self.visit_expression(discriminant);
                let before = self.state.clone();
                for (value, body) in cases {
                    self.visit_expression(value);
                    join(&mut self.state, &before);
                    self.body(body);
                }
                join(&mut self.state, &before);
                self.body(default.as_deref().unwrap_or_default());
                let jumps = self.jumps.clone();
                join(&mut self.state, &jumps);
            }
            Statement::DoWhile { body, condition } if runs_once(condition) => {
                self.body(body);
                let jumps = self.jumps.clone();
                join(&mut self.state, &jumps);
            }
            Statement::While { .. }
            | Statement::DoWhile { .. }
            | Statement::For { .. }
            | Statement::ForIn { .. }
            | Statement::ForOf { .. } => {
                self.repeated(|w| {
                    w.walk_statement(s);
                    if matches!(s, Statement::ForOf { .. }) {
                        w.runs();
                    }
                });
            }
            Statement::TryCatch {
                try_body,
                catch_body,
                finally_body,
                ..
            } => {
                let outer = std::mem::replace(&mut self.thrown, self.state.clone());
                self.body(try_body);
                let after = std::mem::replace(&mut self.state, self.thrown.clone());
                self.body(catch_body);
                join(&mut self.state, &after);
                if !finally_body.is_empty() {
                    // Also reached by a throw, which goes on after it.
                    let after = std::mem::replace(&mut self.state, self.thrown.clone());
                    join(&mut self.state, &after);
                    self.body(finally_body);
                }
                let inner = std::mem::replace(&mut self.thrown, outer);
                join(&mut self.thrown, &inner);
            }
            Statement::Return(_) | Statement::Throw(_) => {
                self.walk_statement(s);
                self.leaves();
            }
            Statement::Break(_) | Statement::Continue(_) => {
                let at = self.state.clone();
                join(&mut self.jumps, &at);
                self.leaves();
            }
            _ => self.walk_statement(s),
        }
    }
}

fn is_param(v: &Var) -> bool {
    v.local.is_some_and(|l| l.is_param())
}

fn is_plain(e: &Expression) -> bool {
    match e {
        Expression::Value(Value::Binding(Binding::Variable(v))) => is_param(v),
        Expression::Value(v) => !matches!(v, Value::Binding(_)),
        _ => false,
    }
}

// `label0: { … }`.
fn runs_once(condition: &Expression) -> bool {
    matches!(condition, Expression::Unary { op: UnaryOp::Not, operand }
        if matches!(operand.as_ref(),
            Expression::Value(Value::Constant(crate::ir::Constant::String(s))) if !s.is_empty()))
}

// Those of `names` that cannot stand for both. `changing`: whether a call may store
// the slot of that name; `own`: whether that slot is the function's.
pub(super) fn apart<'a>(
    stmts: &'a [Statement],
    names: &[&'a str],
    changing: impl Fn(&str) -> bool,
    own: impl Fn(&str) -> bool,
) -> Vec<&'a str> {
    let n = names.len();
    let mut w = Walk {
        at: names.iter().enumerate().map(|(i, n)| (*n, i)).collect(),
        plain: HashMap::new(),
        changing: names.iter().map(|n| changing(n)).collect(),
        state: (names.iter())
            .map(|n| if own(n) { 0 } else { SLOT })
            .collect(),
        apart: BTreeSet::new(),
        jumps: vec![0; n],
        thrown: vec![0; n],
    };
    w.body(stmts);
    w.apart.iter().map(|&i| names[i]).collect()
}
