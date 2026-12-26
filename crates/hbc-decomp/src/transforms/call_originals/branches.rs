// An original that returns from its branches (`if (a) return x; … return y`)
// against copies of it, where hermesc made each `return` an assignment of one
// variable (Discord's `containsMatchingNode`). The original gets one exit on
// its trial body (`one_exit`), and the branches of both sides are brought to
// one shape before they are compared (`settle`).

use std::collections::HashMap;

use super::super::inlined_slices::{is_loop, key};
use super::joined::{count, out_name, read, Swap};
use crate::ir::utils::map_nested_bodies_mut;
use crate::ir::{
    AssignTarget, BinaryOp, Binding, Expression, FunctionId, MutVisitor, Statement, UnaryOp, Value,
    Var, Visitor,
};

fn set(v: &Var, value: Expression) -> Statement {
    Statement::Assign {
        target: AssignTarget::Binding(Binding::Variable(v.clone())),
        value,
    }
}

fn returns(s: &Statement) -> bool {
    struct R(bool);
    impl<'a> Visitor<'a> for R {
        fn visit_statement(&mut self, s: &'a Statement) {
            self.0 |= matches!(s, Statement::Return(_));
            self.walk_statement(s);
        }
        fn visit_expression(&mut self, _: &'a Expression) {}
    }
    let mut r = R(false);
    r.visit_statement(s);
    r.0
}

fn always_returns(list: &[Statement]) -> bool {
    match list.last() {
        Some(Statement::Return(_)) => true,
        Some(Statement::If {
            then_body,
            else_body,
            ..
        }) => always_returns(then_body) && always_returns(else_body),
        _ => false,
    }
}

// The list with every `return e` an assignment of `v`; None when a path ends
// without a value, or a loop, `try` or `switch` holds a `return`.
fn assigning(list: &[Statement], v: &Var) -> Option<Vec<Statement>> {
    let mut out = Vec::new();
    for (i, s) in list.iter().enumerate() {
        if !returns(s) {
            out.push(s.clone());
            continue;
        }
        match s {
            Statement::Return(Some(e)) => {
                out.push(set(v, e.clone()));
                return Some(out);
            }
            Statement::If {
                condition,
                then_body,
                else_body,
            } => {
                let rest = &list[i + 1..];
                let whole = |b: &[Statement]| {
                    if always_returns(b) {
                        return assigning(b, v);
                    }
                    let mut all = b.to_vec();
                    all.extend_from_slice(rest);
                    assigning(&all, v)
                };
                // One side at most takes the rest: it is not to be doubled.
                if !rest.is_empty() && !always_returns(then_body) && !always_returns(else_body) {
                    return None;
                }
                out.push(Statement::If {
                    condition: condition.clone(),
                    then_body: whole(then_body)?,
                    else_body: whole(else_body)?,
                });
                return Some(out);
            }
            _ => return None,
        }
    }
    None
}

// The body with one `return` at its end, of its joined result.
pub(super) fn one_exit(body: &[Statement], owner: u32) -> Option<Vec<Statement>> {
    if !body
        .iter()
        .any(|s| matches!(s, Statement::If { .. }) && returns(s))
    {
        return None;
    }
    let v = Var::from(format!("returned{owner}").as_str());
    let mut out = assigning(body, &v)?;
    let joined = Var::from(out_name(owner).as_str());
    out.push(set(&joined, read(&v)));
    out.push(Statement::Return(Some(read(&joined))));
    Some(out)
}

fn mentions(list: &[Statement], k: &str) -> usize {
    let c = count(list, k);
    c.1 + c.2
}

fn local(e: &Expression) -> Option<&Var> {
    match e {
        Expression::Value(Value::Binding(Binding::Variable(v)))
            if v.slot.is_none() && !v.name.starts_with('@') && !v.name.starts_with('%') =>
        {
            Some(v)
        }
        _ => None,
    }
}

// `r = x` between two locals: (r, x).
fn copy_of(s: &Statement) -> Option<(&Var, &Var)> {
    match s {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(r)),
            value,
        } if r.slot.is_none() && !r.name.starts_with('@') => {
            local(value).filter(|x| key(x) != key(r)).map(|x| (r, x))
        }
        _ => None,
    }
}

type Counts = HashMap<String, usize>;

fn rename(list: &mut [Statement], x: &Var, r: &Var, all: &mut Counts) {
    let k = key(x);
    for s in list {
        Swap(&k, r).visit_statement(s);
    }
    let n = all.remove(&k).unwrap_or(0);
    *all.entry(key(r)).or_default() += n;
}

// `x = a; …; r = x` where nothing else mentions `x`, nor the statements since
// it first is mentioned `r`: `r` all along.
fn sink_copies(list: &mut Vec<Statement>, all: &mut Counts) {
    let mut i = 0;
    while i < list.len() {
        if let Some((r, x)) = copy_of(&list[i]).map(|(r, x)| (r.clone(), x.clone())) {
            let (kx, kr) = (key(&x), key(&r));
            let first = (0..i).find(|&j| mentions(&list[j..=j], &kx) > 0);
            if let Some(j) = first {
                let set = stands_for(&list[j..i], "", &kx, Set(false, false));
                if mentions(&list[j..=i], &kx) == all.get(&kx).copied().unwrap_or(0)
                    && mentions(&list[j..i], &kr) == 0
                    && set.is_some_and(|s| s.1)
                {
                    list.remove(i);
                    *all.entry(kr).or_default() -= 1;
                    *all.entry(kx).or_default() -= 1;
                    rename(&mut list[j..i], &x, &r, all);
                    continue;
                }
            }
        }
        i += 1;
    }
}

// What a path has done to `r`: maybe, surely set.
#[derive(Clone, Copy)]
struct Set(bool, bool);

// Whether `r` can stand for `x` down the list: no read of `x` once `r` may be
// set, none of `r` before it surely is, and `x` never written.
fn stands_for(list: &[Statement], x: &str, r: &str, mut at: Set) -> Option<Set> {
    let expr = |e: &Expression, at: Set| {
        let one = [Statement::Expr(e.clone())];
        (!at.0 || mentions(&one, x) == 0) && (at.1 || mentions(&one, r) == 0)
    };
    for s in list {
        match s {
            Statement::If {
                condition,
                then_body,
                else_body,
            } => {
                if !expr(condition, at) {
                    return None;
                }
                let a = stands_for(then_body, x, r, at)?;
                let b = stands_for(else_body, x, r, at)?;
                at = Set(a.0 || b.0, a.1 && b.1);
            }
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(v)),
                value,
            }
            | Statement::Let { name: v, value, .. } => {
                if key(v) == x || !expr(value, at) {
                    return None;
                }
                if key(v) == r {
                    at = Set(true, true);
                }
            }
            _ => {
                let one = std::slice::from_ref(s);
                let nested = is_loop(s) || !super::super::helper_census::nested_lists(s).is_empty();
                let (cx, cr) = (count(one, x), count(one, r));
                if cx.2 > 0 || cr.2 > 0 || (nested && cx.1 + cr.1 > 0) {
                    return None;
                }
                if (at.0 && cx.1 > 0) || (!at.1 && cr.1 > 0) {
                    return None;
                }
            }
        }
    }
    Some(at)
}

fn copies_in(s: &Statement, x: &str, out: &mut Vec<Var>) {
    for l in super::super::helper_census::nested_lists(s) {
        for s in l {
            if let Some((r, y)) = copy_of(s) {
                if key(y) == x && !out.contains(r) {
                    out.push(r.clone());
                }
            }
            copies_in(s, x, out);
        }
    }
}

fn drop_self_copies(list: &mut Vec<Statement>, r: &str, all: &mut Counts) {
    list.retain(|s| {
        let own = matches!(s, Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(v)),
            value: Expression::Value(Value::Binding(Binding::Variable(w))),
        } if key(v) == r && key(w) == r);
        if own {
            *all.entry(r.to_string()).or_default() -= 2;
        }
        !own
    });
    for s in list.iter_mut() {
        map_nested_bodies_mut(s, |mut l| {
            drop_self_copies(&mut l, r, all);
            l
        });
    }
}

// `x = f(n); if (x != null) { r = x } else { … r = b }` is
// `r = f(n); if (r == null) { … r = b }`.
fn share_result(list: &mut Vec<Statement>, all: &mut Counts) {
    for i in 0..list.len() {
        let Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(x)),
            ..
        } = &list[i]
        else {
            continue;
        };
        if x.slot.is_some() || x.name.starts_with('@') {
            continue;
        }
        let (x, kx) = (x.clone(), key(x));
        let total = all.get(&kx).copied().unwrap_or(0);
        let Some(j) = (i + 1..list.len())
            .find(|&j| mentions(&list[i..=j], &kx) == total)
            .filter(|&j| matches!(list[j], Statement::If { .. }))
        else {
            continue;
        };
        let mut into = Vec::new();
        copies_in(&list[j], &kx, &mut into);
        let [r] = into.as_slice() else { continue };
        let kr = key(r);
        if !stands_for(&list[i + 1..=j], &kx, &kr, Set(false, false)).is_some_and(|s| s.1) {
            continue;
        }
        let r = r.clone();
        rename(&mut list[i..=j], &x, &r, all);
        for s in &mut list[i + 1..=j] {
            map_nested_bodies_mut(s, |mut l| {
                drop_self_copies(&mut l, &kr, all);
                l
            });
        }
    }
}

// `x = a.b; r = f(x, y)` where nothing else mentions `x`: `r = f(a.b, y)`. The
// callee and the arguments before it only read registers and slots.
fn inline_arguments(list: &mut Vec<Statement>, all: &mut Counts) {
    let still = |e: &Expression| {
        matches!(
            e,
            Expression::Value(Value::Binding(_) | Value::Constant(_) | Value::Parameter(_))
                | Expression::Function { .. }
        )
    };
    let mut i = 0;
    while i + 1 < list.len() {
        let (a, b) = list.split_at_mut(i + 1);
        let hit = (|| {
            let Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(x)),
                value: from,
            } = &a[i]
            else {
                return false;
            };
            let k = key(x);
            if x.slot.is_some() || all.get(&k) != Some(&2) {
                return false;
            }
            let (Statement::Assign {
                target: AssignTarget::Binding(_),
                value:
                    Expression::Call {
                        callee, arguments, ..
                    },
            }
            | Statement::Expr(Expression::Call {
                callee, arguments, ..
            })) = &mut b[0]
            else {
                return false;
            };
            let Some(n) = arguments
                .iter()
                .position(|e| local(e).is_some_and(|v| key(v) == k))
            else {
                return false;
            };
            if !still(callee) || !arguments[..n].iter().all(still) {
                return false;
            }
            arguments[n] = from.clone();
            all.remove(&k);
            true
        })();
        if hit {
            list.remove(i);
            i = i.saturating_sub(1);
        } else {
            i += 1;
        }
    }
}

// In the bodies compared, a call through the variable the original is stored
// in is a call of the original, as the ones put in place of copies are. The
// name marks it, to be put back.
const SELF: &str = "@self";

pub(super) struct ByName<'k> {
    pub id: u32,
    pub key: &'k str,
    pub var: Option<Var>,
}

impl MutVisitor for ByName<'_> {
    fn visit_expression(&mut self, e: &mut Expression) {
        if let Expression::Call { callee, .. } = e {
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = &**callee {
                if key(v) == self.key {
                    self.var = Some(v.clone());
                    **callee = Expression::Function {
                        id: FunctionId(self.id),
                        name: Some(SELF.to_string()),
                        is_arrow: false,
                        is_async: false,
                        is_generator: false,
                        env: None,
                    };
                }
            }
        }
        self.walk_expression(e);
    }
}

pub(super) struct ToName<'v>(pub &'v Var);

impl MutVisitor for ToName<'_> {
    fn visit_expression(&mut self, e: &mut Expression) {
        if matches!(e, Expression::Function { name: Some(n), .. } if n == SELF) {
            *e = read(self.0);
            return;
        }
        self.walk_expression(e);
    }
}

// The test without its negation, and whether it had one.
fn positive(e: &Expression) -> (Expression, bool) {
    match e {
        Expression::Unary {
            op: UnaryOp::Not,
            operand,
        } => {
            let (e, n) = positive(operand);
            (e, !n)
        }
        Expression::Binary { op, left, right } => {
            let op = match op {
                BinaryOp::StrictNeq => BinaryOp::StrictEq,
                BinaryOp::Neq => BinaryOp::Eq,
                _ => return (e.clone(), false),
            };
            let e = Expression::Binary {
                op,
                left: left.clone(),
                right: right.clone(),
            };
            (e, true)
        }
        _ => (e.clone(), false),
    }
}

fn settle_list(list: &mut Vec<Statement>, all: &mut Counts) {
    for s in list.iter_mut() {
        map_nested_bodies_mut(s, |mut l| {
            settle_list(&mut l, all);
            l
        });
    }
    sink_copies(list, all);
    share_result(list, all);
    inline_arguments(list, all);
    for s in list.iter_mut() {
        if let Statement::If {
            condition,
            then_body,
            else_body,
        } = s
        {
            let (test, negated) = positive(condition);
            *condition = test;
            if negated {
                std::mem::swap(then_body, else_body);
            }
        }
    }
}

// Brings the branches to one shape, for comparing only. The last statement
// holds the result and stays as it is.
pub(super) fn settle(out: &mut Vec<Statement>) {
    if !out.iter().any(|s| matches!(s, Statement::If { .. })) {
        return;
    }
    struct All(Counts);
    impl<'a> Visitor<'a> for All {
        fn visit_statement(&mut self, s: &'a Statement) {
            if let Statement::Let { name, .. } = s {
                *self.0.entry(key(name)).or_default() += 1;
            }
            self.walk_statement(s);
        }
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                *self.0.entry(key(v)).or_default() += 1;
            }
            self.walk_expression(e);
        }
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                *self.0.entry(key(v)).or_default() += 1;
            }
            self.walk_assign_target(t);
        }
    }
    let mut all = All(Counts::new());
    for s in out.iter() {
        all.visit_statement(s);
    }
    let last = out.pop();
    settle_list(out, &mut all.0);
    out.extend(last);
}
