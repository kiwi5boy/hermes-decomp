// A copy whose result is a variable its last `if` sets on each way (`value =
// v; if (…) { …; value = items } push(value)`, Sentry's `dropUndefinedKeys`)
// ends in no value to compare. On trial bodies the value is given a statement
// of its own after the `if`, `@out = value`, which is then the copy's result;
// what the creator reads after it is `@out`. Once the calls are in place the
// name goes back to the variable's own (`restore`).

use std::collections::{BTreeMap, BTreeSet};

use super::super::helper_census::nested_lists;
use super::super::inlined_slices::{key, region_on, writes_of, Creations, OUT};
use crate::analysis::ClosureContext;
use crate::ir::utils::map_nested_bodies_mut;
use crate::ir::{AssignTarget, Binding, Expression, MutVisitor, Statement, Value, Var, Visitor};

pub(super) fn out_name(owner: u32) -> String {
    format!("{OUT}{owner}")
}

pub(super) fn read(name: &Var) -> Expression {
    Expression::Value(Value::Binding(Binding::Variable(name.clone())))
}

// How often `k` is read and written.
pub(super) struct Count<'k>(&'k str, pub usize, pub usize, Option<Var>);

impl<'a> Visitor<'a> for Count<'_> {
    fn visit_statement(&mut self, s: &'a Statement) {
        if let Statement::Let { name, .. } = s {
            self.2 += (key(name) == self.0) as usize;
        }
        self.walk_statement(s);
    }
    fn visit_expression(&mut self, e: &'a Expression) {
        if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
            self.1 += (key(v) == self.0) as usize;
        }
        self.walk_expression(e);
    }
    fn visit_assign_target(&mut self, t: &'a AssignTarget) {
        if let AssignTarget::Binding(Binding::Variable(v)) = t {
            if key(v) == self.0 {
                self.2 += 1;
                self.3 = Some(v.clone());
            }
        }
        self.walk_assign_target(t);
    }
}

pub(super) fn count<'k>(list: &[Statement], k: &'k str) -> Count<'k> {
    let mut c = Count(k, 0, 0, None);
    for s in list {
        c.visit_statement(s);
    }
    c
}

pub(super) struct Swap<'v>(pub &'v str, pub &'v Var);

impl MutVisitor for Swap<'_> {
    fn visit_expression(&mut self, e: &mut Expression) {
        if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
            if key(v) == self.0 {
                *v = self.1.clone();
            }
        }
        self.walk_expression(e);
    }
    fn visit_assign_target(&mut self, t: &mut AssignTarget) {
        if let AssignTarget::Binding(Binding::Variable(v)) = t {
            if key(v) == self.0 {
                *v = self.1.clone();
            }
        }
        self.walk_assign_target(t);
    }
}

// The list holding `at`, and where in it.
fn list_of(list: &[Statement], at: *const Statement) -> Option<(&[Statement], usize)> {
    for (i, s) in list.iter().enumerate() {
        if std::ptr::eq(s, at) {
            return Some((list, i));
        }
        if let Some(found) = nested_lists(s).into_iter().find_map(|l| list_of(l, at)) {
            return Some(found);
        }
    }
    None
}

fn insert(list: &mut Vec<Statement>, here: usize, at: usize, owner: u32, v: &Var) {
    if list.as_ptr() as usize == here {
        let out = Var::from(out_name(owner).as_str());
        for s in &mut list[at + 1..] {
            Swap(&key(v), &out).visit_statement(s);
        }
        list.insert(
            at + 1,
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(out)),
                value: read(v),
            },
        );
        return;
    }
    for s in list.iter_mut() {
        map_nested_bodies_mut(s, |mut l| {
            insert(&mut l, here, at, owner, v);
            l
        });
    }
}

// The variables given a statement, by the scope of their copy.
pub(super) type Joined = BTreeMap<u32, (u32, Var)>;

// Adds the statements, and the bodies it changed to `before`, as they were.
pub(super) fn split(
    all_ir: &mut BTreeMap<u32, Vec<Statement>>,
    ctx: &ClosureContext,
    fns: &BTreeSet<u32>,
    sites: &[(u32, u32)],
    scopes_in: &dyn Fn(u32) -> usize,
    before: &mut BTreeMap<u32, Vec<Statement>>,
) -> Joined {
    let mut out = Joined::new();
    for &(g, owner) in sites {
        let Some(body) = all_ir.get(&g) else { continue };
        let on = Creations::of_site(ctx, g, owner, fns, body, scopes_in(g));
        let Some((_, stretch)) = region_on(body, owner, &on) else {
            continue;
        };
        let Some(last @ Statement::If { .. }) = stretch.last() else {
            continue;
        };
        let Some((list, at)) = list_of(body, last) else {
            continue;
        };
        // Read after the copy in its own list, and nowhere else but in it;
        // written by the copy only.
        let mut found: Vec<Var> = Vec::new();
        for k in writes_of(last) {
            let after = count(&list[at + 1..], &k);
            if after.1 == 0 {
                continue;
            }
            let (all, own) = (count(body, &k), count(stretch, &k));
            match own.3 {
                Some(v) if v.slot.is_none() && all.1 == own.1 + after.1 && all.2 == own.2 => {
                    found.push(v)
                }
                _ => {
                    found.clear();
                    break;
                }
            }
        }
        let [v] = found.as_slice() else { continue };
        let (here, v) = (list.as_ptr() as usize, v.clone());
        before.entry(g).or_insert_with(|| body.clone());
        insert(all_ir.get_mut(&g).unwrap(), here, at, owner, &v);
        out.insert(owner, (g, v));
    }
    out
}

fn drop_own(list: &mut Vec<Statement>, k: &str) {
    list.retain(|s| {
        !matches!(s, Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(v)),
            value: Expression::Value(Value::Binding(Binding::Variable(w))),
        } if key(v) == k && key(w) == k)
    });
    for s in list.iter_mut() {
        map_nested_bodies_mut(s, |mut l| {
            drop_own(&mut l, k);
            l
        });
    }
}

// The statements that set a helper's joined result, and its value.
pub(super) fn result(helper: u32, value: Expression) -> (Statement, Expression) {
    let out = Var::from(out_name(helper).as_str());
    let set = Statement::Assign {
        target: AssignTarget::Binding(Binding::Variable(out.clone())),
        value,
    };
    (set, read(&out))
}

// A made helper's joined result, to restore with the copies'.
pub(super) fn of_helper(all_ir: &BTreeMap<u32, Vec<Statement>>, helper: u32) -> Option<Var> {
    let name = out_name(helper);
    all_ir.get(&helper)?.iter().find_map(|s| match s {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(v)),
            value: Expression::Value(Value::Binding(Binding::Variable(w))),
        } if v.name == name => Some(w.clone()),
        _ => None,
    })
}

// Gives those of the replaced copies their names back.
pub(super) fn restore_gone(
    all_ir: &mut BTreeMap<u32, Vec<Statement>>,
    joined: &mut Joined,
    gone: &BTreeSet<u32>,
) {
    let (done, left) = std::mem::take(joined)
        .into_iter()
        .partition(|(o, _)| gone.contains(o));
    *joined = left;
    restore(all_ir, &done);
}

// Gives the variables their names back.
pub(super) fn restore(all_ir: &mut BTreeMap<u32, Vec<Statement>>, joined: &Joined) {
    for (&owner, (g, v)) in joined {
        let Some(body) = all_ir.get_mut(g) else {
            continue;
        };
        for s in body.iter_mut() {
            Swap(&out_name(owner), v).visit_statement(s);
        }
        drop_own(body, &key(v));
    }
}
