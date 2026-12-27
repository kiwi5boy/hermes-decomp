// A slot the function fills in where it is empty (lodash's
// `stack || (stack = new Stack)`), and whether a creation hands it over full.
//
// A factory's parameter is the created function's own variable, while the slot
// was shared with the site that filled it. The two are the same as long as the
// function never writes it, and it does not when each of its writes is under
// `if (!slot)` and the slot is full when the function is made.

use super::{paths, sites, vars, Path};
use crate::ir::{
    AssignTarget, Binding, Expression, PropertyKey, SlotRef, Statement, UnaryOp, Value, Var,
};
use std::collections::BTreeMap;

fn variable(e: &Expression) -> Option<&Var> {
    match e {
        Expression::Value(Value::Binding(Binding::Variable(v))) => Some(v),
        _ => None,
    }
}

pub(super) fn stored(s: &Statement) -> Option<(&Var, &Expression)> {
    match s {
        Statement::Let { name, value, .. } => Some((name, value)),
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(v)),
            value,
        } => Some((v, value)),
        _ => None,
    }
}

// `Object.create(p)`, which hermesc makes of `new C`, or `Object.create.call(p)`.
fn is_object_create(callee: &Expression) -> bool {
    let named = |e: &Expression, want: &str| match e {
        Expression::Member {
            object,
            property: PropertyKey::Ident(p),
            ..
        } => (p == want).then(|| (**object).clone()),
        _ => None,
    };
    let inner = named(callee, "call").unwrap_or_else(|| callee.clone());
    named(&inner, "create").is_some_and(|o| match &o {
        Expression::Value(Value::Binding(Binding::Variable(v))) => {
            v.name == "Object" && v.slot.is_none() && v.local.is_none()
        }
        Expression::Member {
            object,
            property: PropertyKey::Ident(p),
            ..
        } => p == "Object" && matches!(**object, Expression::Value(Value::Global)),
        _ => false,
    })
}

// Each `if (!x) { … }` of a body: its path, `x`, and the block.
type Guard = (Path, Var, Vec<Statement>);

// One variable of the body: a slot, whatever register it is copied from, or a
// register alone.
pub(super) fn same(a: &Var, b: &Var) -> bool {
    match (a.slot, b.slot) {
        (None, None) => a.local.is_some() && a.local == b.local,
        (x, y) => x == y,
    }
}

pub(super) struct Filling<'a> {
    body: &'a [Statement],
    slot: SlotRef,
    guards: Vec<Guard>,
    // The slot's writes in the body.
    writes: Vec<Path>,
}

// The statement of `list` that `outer` runs through is behind `w` in it, so
// `w` has run wherever `outer` is reached.
fn ran_before(w: &Path, outer: &Path) -> bool {
    let n = w.len();
    outer.len() >= n && w[..n - 1] == outer[..n - 1] && w[n - 1].0 < outer[n - 1].0
}

fn inside_then(p: &Path, guard: &Path) -> bool {
    let n = guard.len();
    p.len() > n && p[..n - 1] == guard[..n - 1] && p[n - 1] == (guard[n - 1].0, 0)
}

fn statements(body: &[Statement], hit: &dyn Fn(&Statement) -> bool) -> Vec<(Path, Statement)> {
    let found = std::cell::RefCell::new(Vec::new());
    let at = paths(body, &|s| {
        let h = hit(s);
        if h {
            found.borrow_mut().push(s.clone());
        }
        h
    });
    at.into_iter().zip(found.into_inner()).collect()
}

fn guards(body: &[Statement]) -> Vec<Guard> {
    fn walk(list: &[Statement], prefix: &mut Path, out: &mut Vec<Guard>) {
        for (i, s) in list.iter().enumerate() {
            if let Statement::If {
                condition:
                    Expression::Unary {
                        op: UnaryOp::Not,
                        operand,
                    },
                then_body,
                else_body,
            } = s
            {
                if let (Some(v), true) = (variable(operand), else_body.is_empty()) {
                    let mut p = prefix.clone();
                    p.push((i, super::HEAD));
                    out.push((p, v.clone(), then_body.clone()));
                }
            }
            let lists: Vec<&[Statement]> = match s {
                Statement::If {
                    then_body,
                    else_body,
                    ..
                } => vec![then_body, else_body],
                Statement::Block(b) => vec![b],
                _ => vec![],
            };
            for (l, inner) in lists.into_iter().enumerate() {
                prefix.push((i, l));
                walk(inner, prefix, out);
                prefix.pop();
            }
        }
    }
    let mut out = Vec::new();
    walk(body, &mut Vec::new(), &mut out);
    out
}

impl<'a> Filling<'a> {
    pub(super) fn new(body: &'a [Statement], slot: SlotRef) -> Self {
        let writes = paths(body, &|s| {
            vars(std::slice::from_ref(s))
                .iter()
                .any(|(v, w)| *w && v.slot == Some(slot))
        });
        Filling {
            body,
            slot,
            guards: guards(body),
            writes,
        }
    }

    fn writes_of(&self, x: &Var) -> Vec<(Path, Statement)> {
        statements(self.body, &|s| {
            vars(std::slice::from_ref(s))
                .iter()
                .any(|(v, w)| *w && same(v, x))
        })
    }

    // Whether `x`, tested by the guard at `at`, is the slot as it was: the slot
    // itself, or a variable copied from it ahead of the guard and written nowhere
    // else but under it.
    fn tests_slot(&self, x: &Var, at: &Path) -> bool {
        if x.slot == Some(self.slot) {
            return true;
        }
        let mut copies = 0;
        for (p, s) in self.writes_of(x) {
            if inside_then(&p, at) {
                continue;
            }
            let copy = stored(&s)
                .and_then(|(_, v)| variable(v))
                .is_some_and(|v| v.slot == Some(self.slot));
            if !copy || !ran_before(&p, at) {
                return false;
            }
            copies += 1;
        }
        copies == 1
    }

    // Whether the slot is full at `p`, every write to it storing an object: one
    // has run, or a guard that fills it has.
    fn full_at(&self, p: &Path) -> bool {
        self.writes.iter().any(|w| ran_before(w, p))
            || self.guards.iter().any(|(g, x, then)| {
                ran_before(g, p)
                    && self.tests_slot(x, g)
                    && then
                        .iter()
                        .take_while(|s| {
                            matches!(
                                s,
                                Statement::Let { .. }
                                    | Statement::Assign { .. }
                                    | Statement::Expr(_)
                            )
                        })
                        .any(|s| stored(s).is_some_and(|(v, _)| v.slot == Some(self.slot)))
            })
    }

    // Whether `e`, read at `p`, is an object.
    fn is_object(&self, e: &Expression, p: &Path, depth: usize) -> bool {
        if depth == 0 {
            return false;
        }
        match e {
            Expression::Object { .. }
            | Expression::Array { .. }
            | Expression::New { .. }
            | Expression::Function { .. }
            | Expression::RegExp { .. } => true,
            Expression::Call { callee, .. } => is_object_create(callee),
            _ => {
                let Some(v) = variable(e) else { return false };
                if v.slot == Some(self.slot) {
                    return self.full_at(p);
                }
                let writes = self.writes_of(v);
                // The copy a guard ahead of `p` tested: full, or filled under it.
                let tested = self
                    .guards
                    .iter()
                    .find(|(g, x, _)| same(x, v) && ran_before(g, p) && self.tests_slot(x, g));
                let filled = |(at, s): &(Path, Statement)| {
                    stored(s).is_some_and(|(_, v)| self.is_object(v, at, depth - 1))
                };
                match tested {
                    Some((g, _, then)) => {
                        let mut under = writes
                            .iter()
                            .filter(|(at, _)| inside_then(at, g))
                            .peekable();
                        under.peek().is_some()
                            && under.all(filled)
                            && then
                                .iter()
                                .any(|s| stored(s).is_some_and(|(t, _)| same(t, v)))
                    }
                    None => {
                        writes.len() == 1 && writes.iter().all(|w| ran_before(&w.0, p) && filled(w))
                    }
                }
            }
        }
    }

    // Whether the function only ever fills the slot in where it is empty.
    fn only_fills(&self) -> bool {
        !self.writes.is_empty()
            && statements(self.body, &|s| {
                vars(std::slice::from_ref(s))
                    .iter()
                    .any(|(v, w)| *w && v.slot == Some(self.slot))
            })
            .iter()
            .all(|(p, s)| {
                stored(s).is_some_and(|(v, value)| {
                    v.slot == Some(self.slot) && self.is_object(value, p, 4)
                }) && self
                    .guards
                    .iter()
                    .any(|(g, x, _)| inside_then(p, g) && self.tests_slot(x, g))
            })
    }

    // Whether the creation at `at`, in this same body, hands `given` over full,
    // so that what it makes never writes it.
    pub(super) fn handed_over_full(&self, given: &Var, at: &Path) -> bool {
        self.only_fills()
            && self.is_object(
                &Expression::Value(Value::Binding(Binding::Variable(given.clone()))),
                at,
                4,
            )
    }
}

// Whether `f` is made once on the scope a site is on: one site, in no loop. Two
// functions made on one scope share what either writes there.
pub(super) fn made_once(holder: &[Statement], f: u32, env: Option<u32>) -> bool {
    fn count(list: &[Statement], f: u32) -> usize {
        sites(&BTreeMap::from([(0, list.to_vec())]), f).len()
    }
    fn in_loop(list: &[Statement], f: u32) -> bool {
        list.iter().any(|s| match s {
            Statement::While { .. }
            | Statement::DoWhile { .. }
            | Statement::For { .. }
            | Statement::ForOf { .. }
            | Statement::ForIn { .. } => count(std::slice::from_ref(s), f) > 0,
            Statement::If {
                then_body,
                else_body,
                ..
            } => in_loop(then_body, f) || in_loop(else_body, f),
            Statement::Block(b) => in_loop(b, f),
            Statement::Switch { cases, default, .. } => {
                cases.iter().any(|(_, b)| in_loop(b, f))
                    || default.as_ref().is_some_and(|b| in_loop(b, f))
            }
            Statement::TryCatch {
                try_body,
                catch_body,
                finally_body,
                ..
            } => in_loop(try_body, f) || in_loop(catch_body, f) || in_loop(finally_body, f),
            _ => false,
        })
    }
    sites(&BTreeMap::from([(0, holder.to_vec())]), f)
        .iter()
        .filter(|(_, e, _)| *e == env)
        .count()
        == 1
        && !in_loop(holder, f)
}
