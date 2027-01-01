// INLINED_HELPERS_PLAN.md B2: call the surviving original.
//
// hermesc inlined a small function that creates a closure into each of its
// callers, and kept the function itself because it has other uses. The
// original is then one of the shared closures' creators, and its whole body
// is the copy (B0b): parameter copies, the stretch that fills its scope and
// creates the closures, a `return`. Every other creator holds a copy of that
// stretch (B1a's slice). Where a copy is the original's slice with the
// original's parameters replaced by the site's values, the copy is a call:
//
//     const c = (function counter(start, step) { … })(x, 10);
//
// at the copy's place, with the closures created inside the call on the
// original's own scope. W16g, which runs next, sees the original created at
// more than one place and declares it once where the places meet, so each
// site reads `counter(x, 10)`.
//
// Refused, and counted: a copy that differs from the original in anything but
// the parameters' values (B2a); an argument whose evaluation could move
// against an effect; an original created more than once, in a loop, on a
// block, or reading a scope the copy does not read the same way (B2c).

use super::inlined_slices::{
    assigned_by, binding_writes, body_is_stretch, creates_on, find_slice_on, has_effect,
    is_constant_literal, is_loop, key, reads_of, region, region_on, scopes_per_creator,
    scopes_written, whole_slice_on, with_stepped_effects, writes_of, Creations, Part, Slice,
};
use crate::analysis::ClosureContext;
use crate::ir::{
    map_nested_bodies_mut, AssignTarget, BinaryOp, Binding, Expression, MutVisitor, Statement,
    UnaryOp, Value, Var, Visitor,
};
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

mod branches;
mod joined;
mod made;
mod one_use;
mod traced;
pub use made::FIRST_HELPER_ID;

#[derive(Debug, Default)]
pub struct CallCensus {
    // Helpers with an original whose own slice qualifies, and their copies.
    pub helpers: usize,
    pub copies: usize,
    // Copies replaced by a call.
    pub replaced: usize,
    // Helpers whose original returns from its branches.
    pub one_exit: usize,
    // Helpers whose original returns nothing, matched by what it does.
    pub by_steps: usize,
    // Statements the replaced copies took, the calls not counted.
    pub statements_removed: usize,
    // Originals refused, and copies left, by reason.
    pub originals_refused: BTreeMap<&'static str, usize>,
    // Helpers built from their copies (B3a), the copies that call them, and
    // the helpers refused, by reason.
    pub made: usize,
    pub made_called: usize,
    pub made_refused: BTreeMap<&'static str, usize>,
    pub left: BTreeMap<&'static str, usize>,
}

// One slice, abstracted over the values its scope's slots are filled with.
struct Form {
    // The slice's kept statements, renamed (own slots by slot number, inputs
    // by order of first read, locals by order of appearance), slot fills as
    // `@arg{slot}`, the result as `@result`; serialized.
    shape: Vec<String>,
    // Each slot fill's value, as written, and where in the slice it sits.
    fills: BTreeMap<u32, Expression>,
    fill_index: BTreeMap<u32, usize>,
    // The inputs in the order the renaming numbered them: key, and the
    // variable as read.
    inputs: Vec<(String, Var)>,
    // Indices into the slice: the statements the call replaces (the last is
    // the result, rewritten), and the result statement.
    removed: Vec<usize>,
    last: usize,
    // The result's pre-order index among the last statement's expressions,
    // and (the original's) its renamed shape.
    result_at: usize,
    result_shape: Option<String>,
}

fn slot_of(s: &Statement, owner: u32) -> Option<u32> {
    match s {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(v)),
            ..
        } => v.slot.filter(|r| r.owner == owner).map(|r| r.slot),
        _ => None,
    }
}

// The renaming: like B1b's, but function ids and constants stay; only the
// creation envs are blanked.
struct Rename {
    owner: u32,
    written: HashSet<String>,
    inputs: Vec<(String, Var)>,
    locals: HashMap<String, String>,
}

impl Rename {
    fn var(&mut self, v: &mut Var) {
        if v.name.starts_with('@') {
            return;
        }
        let name = match v.slot {
            Some(s) if s.owner == self.owner => format!("s{}", s.slot),
            _ => {
                let k = key(v);
                if self.written.contains(&k) {
                    let n = self.locals.len();
                    self.locals
                        .entry(k)
                        .or_insert_with(|| format!("v{n}"))
                        .clone()
                } else {
                    let i = match self.inputs.iter().position(|(x, _)| *x == k) {
                        Some(i) => i,
                        None => {
                            self.inputs.push((k, v.clone()));
                            self.inputs.len() - 1
                        }
                    };
                    format!("in{i}")
                }
            }
        };
        *v = Var::from(name.as_str());
    }
}

impl MutVisitor for Rename {
    fn visit_statement(&mut self, s: &mut Statement) {
        // The value before the target, as it runs.
        match s {
            Statement::Let { name, value, .. } => {
                self.visit_expression(value);
                self.var(name);
            }
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(v)),
                value,
            } => {
                self.visit_expression(value);
                self.var(v);
            }
            _ => self.walk_statement(s),
        }
    }
    fn visit_assign_target(&mut self, t: &mut AssignTarget) {
        if let AssignTarget::Binding(Binding::Variable(v)) = t {
            self.var(v);
            return;
        }
        self.walk_assign_target(t);
    }
    fn visit_expression(&mut self, e: &mut Expression) {
        match e {
            Expression::Value(Value::Binding(Binding::Variable(v))) => {
                self.var(v);
                return;
            }
            // One id is one function, whatever a pass named it for the
            // property it is stored under.
            Expression::Function { env, name, .. } => {
                *env = None;
                *name = None;
            }
            _ => {}
        }
        self.walk_expression(e);
    }
}

// The expression at pre-order index `at`, taken out and replaced by `with`.
fn swap_at(s: &mut Statement, at: usize, with: Expression) -> Option<Expression> {
    struct W {
        at: usize,
        n: usize,
        with: Option<Expression>,
        out: Option<Expression>,
    }
    impl MutVisitor for W {
        fn visit_expression(&mut self, e: &mut Expression) {
            if self.out.is_some() {
                return;
            }
            let here = self.n;
            self.n += 1;
            if here == self.at {
                self.out = Some(std::mem::replace(e, self.with.take().unwrap()));
                return;
            }
            if matches!(e, Expression::Function { .. }) {
                return;
            }
            self.walk_expression(e);
        }
    }
    let mut w = W {
        at,
        n: 0,
        with: Some(with),
        out: None,
    };
    w.visit_statement(s);
    w.out
}

// Where a slice's result is, as the original decides it.
#[derive(Clone, Copy)]
enum Want<'a> {
    // The original's own slice: its last statement's whole value.
    Whole,
    // A copy of an original returning a value: the expression of the copy's
    // last statement that is the original's (renamed alike).
    Match(&'a str),
    // A copy's creation of the closure and nothing around it (B3c).
    Made,
    // The original returns no value of the slice's (nothing, a constant, a
    // parameter): the last statement is compared as it is, and the call
    // takes its place as a statement.
    Effect,
}

// The expression at pre-order index `at` among the statement's.
fn expr_at(s: &Statement, at: usize) -> Option<Expression> {
    struct G {
        at: usize,
        n: usize,
        out: Option<Expression>,
    }
    impl<'a> Visitor<'a> for G {
        fn visit_expression(&mut self, e: &'a Expression) {
            if self.out.is_some() {
                return;
            }
            let here = self.n;
            self.n += 1;
            if here == self.at {
                self.out = Some(e.clone());
                return;
            }
            if matches!(e, Expression::Function { .. }) {
                return;
            }
            self.walk_expression(e);
        }
    }
    let mut g = G {
        at,
        n: 0,
        out: None,
    };
    g.visit_statement(s);
    g.out
}

// Replaces each read of the variable `k` in `stmts` by `with`.
fn replace_reads(stmts: &mut [Statement], k: &str, with: &Expression) {
    struct R<'a>(&'a str, &'a Expression);
    impl MutVisitor for R<'_> {
        fn visit_expression(&mut self, e: &mut Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                if key(v) == self.0 {
                    *e = self.1.clone();
                }
                return;
            }
            if matches!(e, Expression::Function { .. }) {
                return;
            }
            self.walk_expression(e);
        }
    }
    let mut r = R(k, with);
    for s in stmts {
        r.visit_statement(s);
    }
}

// What hermesc's later passes did differently to each copy, undone alike in
// the original and the copies before they are compared:
// - a local that only aliases another variable (`v = x; if (v)`, where the
//   other copy reads `if (x)`) is read as that variable;
// - a variable stored into a slot of the scope and not written again is
//   read as the slot (one copy reads `arg`, another the slot it filled);
// - a register load nothing reads (`tmp = globalThis` in a branch) is dropped;
// - in a branch, a value stored through a local (`x = []; s = x; f(x)`) is
//   stored and read as the slot, and a plain copy (`v = arg`) stands before the
//   statements it does not depend on;
// - slots filled one after another from arguments or constants are filled in
//   the slots' order. The last statement stays last: it holds the result;
// - `undefined` stored into a slot of the scope before anything could read or
//   fill it is dropped: a fresh scope's slots hold it already.
fn canon(
    out: &mut Vec<Statement>,
    fills: &mut [(usize, Var, Expression)],
    owner: u32,
    fns: &BTreeSet<u32>,
) {
    let writes_after = |out: &[Statement], from: usize, k: &str| {
        out[from..].iter().any(|s| writes_of(s).contains(k))
    };
    let mut i = 0;
    while i + 1 < out.len() {
        let alias = match &out[i] {
            Statement::Let {
                name: l,
                value: x @ Expression::Value(Value::Binding(Binding::Variable(xv))),
                ..
            }
            | Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(l)),
                value: x @ Expression::Value(Value::Binding(Binding::Variable(xv))),
            } if l.slot.is_none() && key(l) != key(xv) => Some((key(l), key(xv), x.clone())),
            _ => None,
        };
        if let Some((kl, kx, x)) = alias {
            let once = out.iter().filter(|s| writes_of(s).contains(&kl)).count() == 1;
            if once && !writes_after(out, i + 1, &kx) && !fills.iter().any(|(p, ..)| *p == i) {
                replace_reads(&mut out[i + 1..], &kl, &x);
                out.remove(i);
                for f in fills.iter_mut() {
                    if f.0 > i {
                        f.0 -= 1;
                    }
                }
                continue;
            }
        }
        i += 1;
    }
    for (pos, slot, x) in fills.iter() {
        let Expression::Value(Value::Binding(Binding::Variable(xv))) = x else {
            continue;
        };
        let (kx, ks) = (key(xv), key(slot));
        if writes_after(out, pos + 1, &kx) || writes_after(out, pos + 1, &ks) {
            continue;
        }
        let read = Expression::Value(Value::Binding(Binding::Variable(slot.clone())));
        replace_reads(&mut out[pos + 1..], &kx, &read);
    }
    let read: HashSet<String> = out.iter().flat_map(reads_of).collect();
    for s in out.iter_mut() {
        map_nested_bodies_mut(s, |l| {
            let mut l = drop_unread_loads(l, &read);
            settle_branch(&mut l);
            l
        });
    }
    branches::settle(out);
    drop_first_undefined(out, owner, fns);
    order_fills(out);
}

fn drop_first_undefined(out: &mut Vec<Statement>, owner: u32, fns: &BTreeSet<u32>) {
    let any = Creations::any(fns);
    let mut seen: HashSet<String> = HashSet::new();
    let mut i = 0;
    while i + 1 < out.len() {
        let s = &out[i];
        if has_effect(s) || creates_on(s, &any) || !matches!(s, Statement::Assign { .. }) {
            break;
        }
        let unset = match s {
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(v)),
                value: Expression::Value(Value::Constant(crate::ir::Constant::Undefined)),
            } => v.slot.is_some_and(|r| r.owner == owner) && !seen.contains(&key(v)),
            _ => false,
        };
        if unset {
            out.remove(i);
            continue;
        }
        seen.extend(reads_of(s));
        seen.extend(writes_of(s));
        i += 1;
    }
}

fn order_fills(out: &mut [Statement]) {
    let slot = |s: &Statement| match s {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(v)),
            value,
        } => {
            let still = match value {
                Expression::Value(Value::Constant(_)) => true,
                Expression::Value(Value::Binding(Binding::Variable(x))) => {
                    x.name.starts_with("@arg")
                }
                _ => false,
            };
            v.slot.filter(|_| still).map(|r| (r.owner, r.slot))
        }
        _ => None,
    };
    let n = out.len().saturating_sub(1);
    for run in out[..n].chunk_by_mut(|a, b| slot(a).is_some() && slot(b).is_some()) {
        let mut seen = HashSet::new();
        if run.iter().all(|s| seen.insert(slot(s))) {
            run.sort_by_key(slot);
        }
    }
}

fn settle_branch(list: &mut Vec<Statement>) {
    for s in list.iter_mut() {
        map_nested_bodies_mut(s, |mut l| {
            settle_branch(&mut l);
            l
        });
    }
    let mut i = 0;
    while i + 1 < list.len() {
        let through = match (&list[i], &list[i + 1]) {
            (
                Statement::Assign {
                    target: AssignTarget::Binding(Binding::Variable(x)),
                    value,
                },
                Statement::Assign {
                    target: AssignTarget::Binding(Binding::Variable(s)),
                    value: Expression::Value(Value::Binding(Binding::Variable(y))),
                },
            ) if x.slot.is_none() && s.slot.is_some() && key(x) == key(y) => {
                Some((key(x), s.clone(), value.clone()))
            }
            _ => None,
        };
        if let Some((x, s, value)) = through {
            let written = |k: &str| list[i + 2..].iter().any(|t| writes_of(t).contains(k));
            if !written(&x) && !written(&key(&s)) {
                let read = Expression::Value(Value::Binding(Binding::Variable(s.clone())));
                list[i] = Statement::Assign {
                    target: AssignTarget::Binding(Binding::Variable(s)),
                    value,
                };
                list.remove(i + 1);
                replace_reads(&mut list[i + 1..], &x, &read);
                continue;
            }
        }
        i += 1;
    }
    let plain = |s: &Statement| {
        matches!(s, Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(v)),
            value: Expression::Value(Value::Binding(_) | Value::Parameter(_) | Value::Constant(_)),
        } if v.slot.is_none())
    };
    for i in 1..list.len() {
        if !plain(&list[i]) {
            continue;
        }
        let (w, r) = (writes_of(&list[i]), reads_of(&list[i]));
        let mut j = i;
        while j > 0 {
            let above = &list[j - 1];
            let pure_local = matches!(
                above,
                Statement::Assign {
                    target: AssignTarget::Binding(_),
                    ..
                }
            ) && !has_effect(above);
            let (aw, ar) = (writes_of(above), reads_of(above));
            if plain(above)
                || !pure_local
                || aw.iter().any(|k| w.contains(k) || r.contains(k))
                || ar.iter().any(|k| w.contains(k))
            {
                break;
            }
            list.swap(j, j - 1);
            j -= 1;
        }
    }
}

// Inside branches only: a statement of the slice's own list has a place the
// form counts by.
fn drop_unread_loads(mut list: Vec<Statement>, read: &HashSet<String>) -> Vec<Statement> {
    list.retain(|s| {
        let (Statement::Let { name: v, value, .. }
        | Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(v)),
            value,
        }) = s
        else {
            return true;
        };
        let load = match value {
            Expression::Value(v) => !matches!(v, Value::This | Value::Arguments),
            Expression::Member { object, .. } => {
                matches!(&**object, Expression::Value(Value::Global))
            }
            _ => false,
        };
        v.slot.is_some() || !load || read.contains(&key(v))
    });
    for s in list.iter_mut() {
        map_nested_bodies_mut(s, |l| drop_unread_loads(l, read));
    }
    list
}

// The original's reads of its own parameters, as inputs a copy reads its
// arguments as (`%p{i}`).
struct Params;

impl MutVisitor for Params {
    fn visit_expression(&mut self, e: &mut Expression) {
        if let Expression::Value(Value::Parameter(i)) = e {
            *e = Expression::Value(Value::Binding(Binding::Variable(Var::from(
                format!("%p{i}").as_str(),
            ))));
            return;
        }
        self.walk_expression(e);
    }
}

fn form(
    slice: &Slice<'_>,
    owner: u32,
    on: &Creations<'_>,
    want: Want<'_>,
    literal: &BTreeSet<u32>,
    params: bool,
    unread_result: bool,
) -> Result<Form, &'static str> {
    form_as(
        slice,
        owner,
        on,
        want,
        literal,
        params,
        unread_result,
        false,
    )
}

// The form with a constant argument read back as its slot: hermesc folds
// `{ n: n }` to `{ n: 0 }` where it inlined `node(0)`, and the copy for
// `node(m)` keeps the read. None when no fill is such a constant.
fn form_unfolded(
    slice: &Slice<'_>,
    owner: u32,
    on: &Creations<'_>,
    want: Want<'_>,
    literal: &BTreeSet<u32>,
) -> Option<Form> {
    let constant = slice.stmts.iter().any(|s| {
        slot_of(s, owner).is_some_and(|k| !literal.contains(&k))
            && matches!(s, Statement::Assign { value, .. } if foldable(value).is_some())
    });
    constant
        .then(|| form_as(slice, owner, on, want, literal, true, false, true).ok())
        .flatten()
}

// Whether `feeder` sets a local, `fill` stores just that local, and nothing
// after the feeder writes the local, nor after the fill its slot.
fn filled_by_local(
    feeder: &Statement,
    fill: &Statement,
    after: &[usize],
    stmts: &[Statement],
) -> bool {
    let (
        Statement::Let { name: x, .. }
        | Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(x)),
            ..
        },
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(slot)),
            value: Expression::Value(Value::Binding(Binding::Variable(y))),
        },
    ) = (feeder, fill)
    else {
        return false;
    };
    let writes = |k: &str| {
        after
            .iter()
            .filter(|&&j| writes_of(&stmts[j]).contains(k))
            .count()
    };
    x.slot.is_none() && key(x) == key(y) && writes(&key(x)) == 0 && writes(&key(slot)) == 1
}

// A constant worth telling apart: `undefined`, `null` and booleans are
// everywhere, and say nothing about where they came from.
fn foldable(e: &Expression) -> Option<&crate::ir::Constant> {
    use crate::ir::Constant;
    match e {
        Expression::Value(Value::Constant(
            c @ (Constant::Number(_) | Constant::Integer(_) | Constant::String(_)),
        )) => Some(c),
        _ => None,
    }
}

// Reads the constants the fills store as their slots, after each fill.
fn unfold(out: &mut [Statement], fills: &[(usize, Var, Expression)]) {
    struct C<'a>(&'a Expression, &'a Expression);
    impl MutVisitor for C<'_> {
        fn visit_expression(&mut self, e: &mut Expression) {
            if e == self.0 {
                *e = self.1.clone();
                return;
            }
            if matches!(e, Expression::Function { .. }) {
                return;
            }
            self.walk_expression(e);
        }
    }
    for (pos, slot, x) in fills {
        let one = fills.iter().filter(|(.., y)| y == x).count() == 1;
        let k = key(slot);
        if foldable(x).is_none() || !one || out[pos + 1..].iter().any(|s| writes_of(s).contains(&k))
        {
            continue;
        }
        let read = Expression::Value(Value::Binding(Binding::Variable(slot.clone())));
        for s in &mut out[pos + 1..] {
            C(x, &read).visit_statement(s);
        }
    }
}

// `literal`: slots whose fills are part of the body, compared as they are,
// not arguments. `params`: the original's own slice, whose parameter reads
// are inputs.
#[allow(clippy::too_many_arguments)]
fn form_as(
    slice: &Slice<'_>,
    owner: u32,
    on: &Creations<'_>,
    want: Want<'_>,
    literal: &BTreeSet<u32>,
    params: bool,
    unread_result: bool,
    unfolded: bool,
) -> Result<Form, &'static str> {
    if slice.caller_frame {
        return Err("reads this, arguments or new.target");
    }
    let kept: Vec<usize> = (0..slice.stmts.len())
        .filter(|&i| slice.roles[i] != Part::SteppedOver)
        .collect();
    // The caller's argument computations: feeders read only by slot fills
    // and other such feeders (B1c).
    let mut left_out: HashSet<usize> = HashSet::new();
    for (n, &i) in kept.iter().enumerate().rev() {
        if slice.roles[i] != Part::Feeding {
            continue;
        }
        let w = writes_of(&slice.stmts[i]);
        let readers: Vec<usize> = kept[n + 1..]
            .iter()
            .copied()
            .filter(|&j| reads_of(&slice.stmts[j]).iter().any(|r| w.contains(r)))
            .collect();
        // `map = new Map(); s1 = map; … map.get(x)`: the body reads the slot
        // the local fills first (`canon`), so the local is the caller's too.
        let fills_first = readers.first().is_some_and(|&j| {
            slot_of(&slice.stmts[j], owner).is_some_and(|k| !literal.contains(&k))
                && filled_by_local(
                    &slice.stmts[i],
                    &slice.stmts[j],
                    &kept[n + 1..],
                    slice.stmts,
                )
        });
        if !readers.is_empty()
            && (fills_first
                || readers.iter().all(|j| {
                    left_out.contains(j)
                        || slot_of(&slice.stmts[*j], owner).is_some_and(|k| !literal.contains(&k))
                }))
        {
            left_out.insert(i);
        }
    }
    let last = *kept.last().ok_or("empty slice")?;
    let mut fills = BTreeMap::new();
    let mut fill_index = BTreeMap::new();
    let mut fill_at: Vec<(usize, Var, Expression)> = Vec::new();
    let mut out = Vec::new();
    let mut removed = Vec::new();
    for &i in &kept {
        if left_out.contains(&i) {
            continue;
        }
        removed.push(i);
        let mut st = slice.stmts[i].clone();
        if let Some(slot) = slot_of(&st, owner).filter(|k| !literal.contains(k)) {
            if let Statement::Assign {
                value,
                target: AssignTarget::Binding(Binding::Variable(sv)),
            } = &mut st
            {
                if fills.insert(slot, value.clone()).is_some() {
                    return Err("a slot is filled twice");
                }
                fill_index.insert(slot, i);
                let mut x = value.clone();
                if params {
                    Params.visit_expression(&mut x);
                }
                fill_at.push((out.len(), sv.clone(), x));
                *value = Expression::Value(Value::Binding(Binding::Variable(Var::from(
                    format!("@arg{slot}").as_str(),
                ))));
            }
            if i == last && !matches!(want, Want::Effect) {
                return Err("the result is no value");
            }
        } else if params {
            Params.visit_statement(&mut st);
        }
        // `v = p.catch(f)` where nothing reads `v`: the statement the original
        // has as `p.catch(f)`. Hermes keeps the value when the register joins
        // two branches (Discord LOGOUT's `catchPromise`).
        if i == last && unread_result && matches!(want, Want::Effect) {
            if let Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(v)),
                value,
            } = &st
            {
                if v.slot.is_none() {
                    st = Statement::Expr(value.clone());
                }
            }
        }
        out.push(st);
    }
    // A whole body's unread result, kept by one copy's registers and not the
    // other's (`arr = list.push(x)` beside `list.push(x)`), is the effect.
    if slice.whole && out.len() > 1 {
        let n = out.len() - 1;
        let read: HashSet<String> = out.iter().flat_map(reads_of).collect();
        for st in &mut out[..n] {
            let unread_value = match &*st {
                Statement::Assign {
                    target: AssignTarget::Binding(Binding::Variable(v)),
                    value,
                }
                | Statement::Let { name: v, value, .. }
                    if v.slot.is_none() && !v.name.starts_with('@') && !read.contains(&key(v)) =>
                {
                    Some(value.clone())
                }
                _ => None,
            };
            if let Some(value) = unread_value {
                *st = Statement::Expr(value);
            }
        }
    }
    if unfolded {
        unfold(&mut out, &fill_at);
    }
    canon(&mut out, &mut fill_at, owner, on.fns);
    // The slice's own variables. One it only stores into (`cache[0] = x`) is the
    // site's: React's compiled hooks each fill a cache of their caller's.
    let written: HashSet<String> = out
        .iter()
        .flat_map(assigned_by)
        .filter(|k| !k.starts_with('@'))
        .collect();
    let mut r = Rename {
        owner,
        written,
        inputs: Vec::new(),
        locals: HashMap::new(),
    };
    let n = out.len();
    let mut result_at = 0;
    let mut result_shape = None;
    let result_of = |e: Expression| Statement::Assign {
        target: AssignTarget::Binding(Binding::Variable(Var::from("@result"))),
        value: e,
    };
    match want {
        Want::Effect => r.visit_statement_list(&mut out),
        Want::Whole => {
            for st in out[..n - 1].iter_mut() {
                r.visit_statement(st);
            }
            let value = match &out[n - 1] {
                Statement::Return(Some(v))
                | Statement::Let { value: v, .. }
                | Statement::Assign {
                    target: AssignTarget::Binding(_),
                    value: v,
                } => v.clone(),
                _ => return Err("the result is no value"),
            };
            let mut st = result_of(value);
            r.visit_statement(&mut st);
            if let Statement::Assign { value, .. } = &st {
                result_shape = Some(serde_json::to_string(value).unwrap_or_default());
            }
            out[n - 1] = st;
        }
        Want::Match(_) | Want::Made => {
            let want_shape = match want {
                Want::Match(s) => Some(s),
                _ => None,
            };
            for st in out[..n - 1].iter_mut() {
                r.visit_statement(st);
            }
            let lastst = out[n - 1].clone();
            let mut found = None;
            let mut k = 0;
            // One statement can create the closures for two copies
            // (`then.call(p, resolve(a), resolve(b))`): this copy's is the one
            // on its own scope.
            let any = Creations::any(on.fns);
            while let Some(e) = expr_at(&lastst, k) {
                let as_stmt = Statement::Expr(e.clone());
                if creates_on(&as_stmt, &any) && !creates_on(&as_stmt, on) {
                    k += 1;
                    continue;
                }
                let mut probe = Rename {
                    owner,
                    written: r.written.clone(),
                    inputs: r.inputs.clone(),
                    locals: r.locals.clone(),
                };
                let mut st = result_of(e);
                probe.visit_statement(&mut st);
                if let Statement::Assign { value, .. } = &st {
                    let shape = serde_json::to_string(value).unwrap_or_default();
                    let is_it = match want_shape {
                        Some(want) => shape == want,
                        None => {
                            matches!(value, Expression::Function { id, .. } if on.fns.contains(&id.0))
                        }
                    };
                    if is_it {
                        result_shape = Some(shape);
                        found = Some((k, st, probe));
                        break;
                    }
                }
                k += 1;
            }
            let (k, st, probe) = found.ok_or("the original's result is not in the copy")?;
            // The rest of the statement stays: `{ go: R, val: F }` with only
            // `R` from the call leaves `F` on a scope that is gone.
            let mut rest = lastst.clone();
            if swap_at(
                &mut rest,
                k,
                Expression::constant(crate::ir::Constant::Undefined),
            )
            .is_some()
                && creates_on(&rest, on)
            {
                return Err("a closure on the copy's scope stays outside the result");
            }
            result_at = k;
            r = probe;
            out[n - 1] = st;
        }
    }
    Ok(Form {
        shape: out
            .iter()
            .map(|s| serde_json::to_string(s).unwrap_or_default())
            .collect(),
        fills,
        fill_index,
        inputs: r.inputs,
        removed,
        last,
        result_at,
        result_shape,
    })
}

// How a form writes the fill of slot `k` from an argument.
fn fill_line(k: u32) -> String {
    let st = Statement::Assign {
        target: AssignTarget::Binding(Binding::Variable(Var::from(format!("s{k}").as_str()))),
        value: Expression::Value(Value::Binding(Binding::Variable(Var::from(
            format!("@arg{k}").as_str(),
        )))),
    };
    serde_json::to_string(&st).unwrap_or_default()
}

// What a parameter of the original is fed by in its own slice.
#[derive(Clone, Copy, PartialEq)]
enum Feed {
    Slot(u32),
    Input(usize),
}

struct Original {
    id: u32,
    // The scope its copy fills: its own function's, or a block it builds.
    owner: u32,
    shape: Expression,
    form: Form,
    // Parameter index -> what fills it, in the original's slice.
    params: BTreeMap<u32, Vec<Feed>>,
    // Slots the original fills with a value of its own, not a parameter:
    // compared as part of the body.
    literal: BTreeSet<u32>,
    // A named original (PARENT_CYCLES_PLAN.md): the copies are of its whole
    // body, effects between its creations included, and each is called
    // through the variable hermesc's call guard reads, which is the one the
    // original is stored into (its key here). Only a copy behind that guard
    // is called.
    named: Option<String>,
    // The variables of other scopes its body writes: a copy must write the
    // same ones (the renaming makes every written variable a local).
    outer_writes: BTreeSet<String>,
    // Its slice took in effects `find_slice_on` stepped over
    // (`with_stepped_effects`): a copy is compared with them taken in too.
    // Holds the scopes that outlive a call and that its body writes: the
    // same scopes in a copy, whose own fresh scopes are its caller's.
    stepped_effects: Option<BTreeSet<u32>>,
}

// Every function created, with how often and the creation expression.
fn creations(all_ir: &BTreeMap<u32, Vec<Statement>>) -> HashMap<u32, (usize, u32, Expression)> {
    struct C<'m>(
        u32,
        &'m mut HashMap<u32, (usize, u32, Expression)>,
        usize,
        bool,
    );
    impl<'a> Visitor<'a> for C<'_> {
        fn visit_statement(&mut self, s: &'a Statement) {
            let loop_ = is_loop(s);
            self.2 += loop_ as usize;
            self.walk_statement(s);
            self.2 -= loop_ as usize;
        }
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Function { id, .. } = e {
                let entry = self.1.entry(id.0).or_insert((0, self.0, e.clone()));
                entry.0 += 1;
                // Created in a loop: once per turn, which one declaration
                // would not be.
                if self.2 > 0 || self.3 {
                    entry.0 += 1;
                }
                // A function created inside a closure body is a creation by
                // that body, visited there.
                return;
            }
            self.walk_expression(e);
        }
    }
    let parts: Vec<HashMap<u32, (usize, u32, Expression)>> = all_ir
        .par_iter()
        .map(|(&g, body)| {
            let mut out = HashMap::new();
            let mut c = C(g, &mut out, 0, false);
            for s in body {
                c.visit_statement(s);
            }
            out
        })
        .collect();
    // The first body to create a function is the one kept, the counts add up.
    let mut out: HashMap<u32, (usize, u32, Expression)> = HashMap::new();
    for (id, made) in parts.into_iter().flatten() {
        match out.get_mut(&id) {
            Some(e) => e.0 += made.0,
            None => {
                out.insert(id, made);
            }
        }
    }
    out
}

fn original_for(
    all_ir: &BTreeMap<u32, Vec<Statement>>,
    ctx: &ClosureContext,
    made: &HashMap<u32, (usize, u32, Expression)>,
    o: u32,
    owner: u32,
    fns: &BTreeSet<u32>,
    whole: bool,
) -> Result<Original, &'static str> {
    let body = all_ir.get(&o).ok_or("no body")?;
    let stretch = region(body, owner, fns).ok_or("no stretch")?;
    if !body_is_stretch(body, stretch) {
        return Err("its body is more than the copy");
    }
    let (count, holder, shape) = made.get(&o).ok_or("never created")?;
    if *count != 1 {
        return Err("created more than once, or in a loop");
    }
    // Created on a block, it cannot be declared once where its creations
    // meet; a named call reads the variable it is stored into instead, where
    // hermesc's guard read it.
    if (!whole && ctx.block_created.contains(&o)) || ctx.shared_creations.contains_key(&o) {
        return Err("created on a block, or shared");
    }
    if let Expression::Function {
        is_async,
        is_generator,
        ..
    } = shape
    {
        if *is_async || *is_generator {
            return Err("async or a generator");
        }
    }
    let named = if whole {
        Some(
            bound_to(all_ir.get(holder).map_or(&[][..], Vec::as_slice), o)
                .ok_or("not stored into a variable")?,
        )
    } else {
        None
    };
    let slice = if whole {
        whole_slice_on(body, owner, &Creations::any(fns), None)?
    } else {
        find_slice_on(body, owner, &Creations::any(fns))?
    };
    let escapes = |scope: u32| ctx.scope_function(scope) != o;
    let (slice, stepped_effects) = match with_stepped_effects(&slice, owner, &escapes) {
        Some(s) => {
            if log::log_enabled!(target: "planb", log::Level::Trace) {
                for (i, st) in s.stmts.iter().enumerate() {
                    if s.roles[i] != slice.roles[i] {
                        log::trace!(target: "planb", "B2 original F{o}: takes in {}", crate::pipeline::stage_dump::render(std::slice::from_ref(st)));
                    }
                }
            }
            let outer = scopes_written(body).into_iter().filter(|&w| escapes(w));
            (s, Some(outer.collect()))
        }
        None => (slice, None),
    };
    // Its result is its last statement's whole value, which its `return`
    // returns; or it returns nothing of the slice's.
    let lastst = slice.stmts.last().ok_or("empty slice")?;
    let after = &body[body.len() - 1];
    let value_last = match lastst {
        Statement::Return(Some(_)) => true,
        Statement::Let { .. }
        | Statement::Assign {
            target: AssignTarget::Binding(_),
            ..
        } => {
            let result = super::inlined_slices::result_key(lastst);
            matches!(after, Statement::Return(Some(Expression::Value(Value::Binding(Binding::Variable(v))))) if Some(key(v)) == result)
        }
        _ => false,
    };
    let want = if value_last {
        Want::Whole
    } else {
        Want::Effect
    };
    // A whole body may write a slot more than once (`timeout = null`, then
    // the timer): only a slot written once can be an argument.
    let twice: BTreeSet<u32> = if whole {
        let mut seen: BTreeMap<u32, usize> = BTreeMap::new();
        for st in slice.stmts {
            if let Some(k) = slot_of(st, owner) {
                *seen.entry(k).or_default() += 1;
            }
        }
        seen.into_iter()
            .filter(|&(_, n)| n > 1)
            .map(|(k, _)| k)
            .collect()
    } else {
        BTreeSet::new()
    };
    let on = &Creations::any(fns);
    let first = form(&slice, owner, on, want, &twice, true, false)?;
    // The parameter copies before the stretch: local -> parameter.
    let mut param_local: HashMap<String, u32> = HashMap::new();
    for s in body {
        if std::ptr::eq(s, &stretch[0]) {
            break;
        }
        match s {
            Statement::Let {
                name,
                value: Expression::Value(Value::Parameter(i)),
                ..
            }
            | Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(name)),
                value: Expression::Value(Value::Parameter(i)),
            } => {
                param_local.insert(key(name), *i);
            }
            _ => {}
        }
    }
    // Returning nothing of the slice's: nothing, a constant, a parameter.
    if !value_last {
        let ends_in_stretch = std::ptr::eq(stretch.last().unwrap(), after);
        let quiet = match after {
            _ if ends_in_stretch && !matches!(after, Statement::Return(_)) => true,
            Statement::Return(None) => true,
            Statement::Return(Some(e)) => match e {
                Expression::Value(Value::Constant(_) | Value::Parameter(_)) => true,
                Expression::Value(Value::Binding(Binding::Variable(v))) => {
                    param_local.contains_key(&key(v))
                }
                _ => false,
            },
            _ => false,
        };
        if !quiet || (ends_in_stretch && matches!(after, Statement::Return(Some(_)))) {
            return Err("returns a value the copy computes");
        }
    }
    for i in 0..64 {
        param_local.insert(format!("%p{i}"), i);
    }
    // Slots it fills from a parameter are the arguments; the rest of its
    // fills are its body.
    let param_of = |value: &Expression| match value {
        Expression::Value(Value::Parameter(i)) => Some(*i),
        Expression::Value(Value::Binding(Binding::Variable(v))) => {
            param_local.get(&key(v)).copied()
        }
        _ => None,
    };
    let literal: BTreeSet<u32> = first
        .fills
        .iter()
        .filter(|(_, v)| param_of(v).is_none())
        .map(|(k, _)| *k)
        .chain(twice.iter().copied())
        .collect();
    let f = form(&slice, owner, on, want, &literal, true, false)?;
    if whole
        && slice
            .stmts
            .iter()
            .flat_map(writes_of)
            .any(|k| param_local.contains_key(&k))
    {
        return Err("writes a parameter");
    }
    let outer_writes = outer_writes(&slice, owner);
    let mut params: BTreeMap<u32, Vec<Feed>> = BTreeMap::new();
    for (&slot, value) in &f.fills {
        let i = param_of(value).ok_or("fills a slot with a value of its own")?;
        params.entry(i).or_default().push(Feed::Slot(slot));
    }
    for (j, (k, _)) in f.inputs.iter().enumerate() {
        if let Some(&i) = param_local.get(k) {
            params.entry(i).or_default().push(Feed::Input(j));
        }
    }
    Ok(Original {
        id: o,
        owner,
        shape: shape.clone(),
        form: f,
        params,
        literal,
        named,
        outer_writes,
        stepped_effects,
    })
}

// The variable `o` is created into in `body` (a declaration's binding), by
// key.
fn bound_to(body: &[Statement], o: u32) -> Option<String> {
    struct B(u32, Option<String>);
    impl<'a> Visitor<'a> for B {
        fn visit_statement(&mut self, s: &'a Statement) {
            match s {
                Statement::Let {
                    name,
                    value: Expression::Function { id, .. },
                    ..
                }
                | Statement::Assign {
                    target: AssignTarget::Binding(Binding::Variable(name)),
                    value: Expression::Function { id, .. },
                } if id.0 == self.0 => {
                    self.1.get_or_insert_with(|| key(name));
                }
                _ => {}
            }
            self.walk_statement(s);
        }
    }
    let mut b = B(o, None);
    for s in body {
        b.visit_statement(s);
    }
    b.1
}

// The variables of another function's scope a slice writes, by key.
fn outer_writes(slice: &Slice<'_>, owner: u32) -> BTreeSet<String> {
    let own = format!("#{owner}:");
    slice
        .stmts
        .iter()
        .zip(&slice.roles)
        .filter(|(_, r)| **r != Part::SteppedOver)
        .flat_map(|(s, _)| writes_of(s))
        .filter(|k| k.contains('#') && !k.contains(&own))
        .collect()
}

// hermesc's guard before an inlined call, `if (typeof f !== "function")
// throw new TypeError(…)`: the variable it reads.
fn call_guard_var(s: &Statement) -> Option<&Var> {
    let Statement::If {
        condition,
        then_body,
        else_body,
    } = s
    else {
        return None;
    };
    if !else_body.is_empty() || !matches!(then_body.as_slice(), [Statement::Throw(_)]) {
        return None;
    }
    fn find(e: &Expression) -> Option<&Var> {
        match e {
            Expression::Unary {
                op: UnaryOp::TypeOf,
                operand,
            } => match operand.as_ref() {
                Expression::Value(Value::Binding(Binding::Variable(v))) => Some(v),
                _ => None,
            },
            Expression::Unary { operand, .. } => find(operand),
            Expression::Binary { left, right, .. } => find(left).or_else(|| find(right)),
            _ => None,
        }
    }
    find(condition)
}

fn is_inlined_call_guard(s: &Statement) -> bool {
    call_guard_var(s).is_some()
        && serde_json::to_string(s).is_ok_and(|t| t.contains("\"Trying to call a non-function\""))
}

const NO_GUARD: &str = "no call guard on the original's variable";

// A copy of a named original's whole body: behind the guard on the variable
// the original is stored into, at most a few statements before the copy's
// stretch or inside it.
fn plan_named(
    body: &[Statement],
    on: &Creations<'_>,
    owner: u32,
    orig: &Original,
    slot_writes: &mut dyn FnMut(&str) -> usize,
) -> Result<Edit, &'static str> {
    let binding = orig.named.as_deref().ok_or("not named")?;
    // `before` and `stretch` are of the list the copy sits in, which may be
    // nested in `body`.
    let (before, stretch) = region_on(body, owner, on).ok_or("no statement touches the scope")?;
    let guard = before[before.len().saturating_sub(3)..]
        .iter()
        .chain(stretch)
        .find(|s| call_guard_var(s).is_some_and(|v| key(v) == binding))
        .ok_or(NO_GUARD)?;
    let var = call_guard_var(guard).unwrap().clone();
    plan_copy_in(
        body,
        body,
        on,
        owner,
        orig,
        slot_writes,
        Some((guard, &var)),
    )
}

// Whether an argument can be evaluated at the call instead of where the copy
// stored it: no call, no `new`, nothing that could run code but a getter.
fn is_quiet(e: &Expression) -> bool {
    match e {
        Expression::Value(v) => !matches!(v, Value::This | Value::Arguments | Value::NewTarget),
        Expression::Function { .. } => true,
        Expression::Member {
            object, property, ..
        } => is_quiet(object) && property.computed().is_none_or(is_quiet),
        // An object or array literal of quiet parts only builds a value
        // (Discord's dispatch helper is passed `{ type: "GUILD_UNAVAILABLE",
        // guildId: guild.id }` at 158 of its copies). A spread runs an
        // iterator or getters and is not quiet.
        Expression::Object { properties } => properties.iter().all(|p| {
            is_quiet(&p.value)
                && match &p.key {
                    crate::ir::PropertyKey::Computed(k) => is_quiet(k),
                    _ => true,
                }
        }),
        Expression::Array { elements } => elements.iter().flatten().all(is_quiet),
        // Operators that convert nothing: strict comparison, the logical
        // ones (they only test truthiness), `!`, `typeof` and `void`
        // (Discord's `shouldNotify: true === action.should_notify`).
        Expression::Binary { op, left, right } => {
            matches!(
                op,
                BinaryOp::StrictEq
                    | BinaryOp::StrictNeq
                    | BinaryOp::And
                    | BinaryOp::Or
                    | BinaryOp::LogicalAnd
                    | BinaryOp::LogicalOr
                    | BinaryOp::NullishCoalesce
            ) && is_quiet(left)
                && is_quiet(right)
        }
        Expression::Unary { op, operand } => {
            matches!(op, UnaryOp::Not | UnaryOp::TypeOf | UnaryOp::Void) && is_quiet(operand)
        }
        Expression::Conditional {
            condition,
            then_expr,
            else_expr,
        } => is_quiet(condition) && is_quiet(then_expr) && is_quiet(else_expr),
        e => is_constant_literal(e),
    }
}

fn reads_scope_stmt(s: &Statement, owner: u32) -> bool {
    struct R(u32, bool);
    impl<'a> Visitor<'a> for R {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                self.1 |= v.slot.is_some_and(|s| s.owner == self.0);
            }
            self.walk_expression(e);
        }
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                self.1 |= v.slot.is_some_and(|s| s.owner == self.0);
            }
            self.walk_assign_target(t);
        }
    }
    let mut r = R(owner, false);
    r.visit_statement(s);
    r.1
}

fn reads_scope(e: &Expression, owner: u32) -> bool {
    struct R(u32, bool);
    impl<'a> Visitor<'a> for R {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                self.1 |= v.slot.is_some_and(|s| s.owner == self.0);
            }
            self.walk_expression(e);
        }
    }
    let mut r = R(owner, false);
    r.visit_expression(e);
    r.1
}

// An argument that could run code is evaluated at the call, not where the
// copy computed it: it holds when that changes nothing observable. Nothing
// the call leaves in place may sit between where it was computed and the
// call (the code would move past it), nothing the call removes may run
// before it other than slot fills (the original's body runs after its
// arguments), and the arguments are computed in parameter order (the call
// evaluates them so, and one that runs code could change what another
// reads; `None` for one no other code can change).
fn running_args_hold(
    slice: &Slice<'_>,
    f: &Form,
    computed: &[(Option<usize>, bool)],
) -> Result<(), &'static str> {
    if !computed.iter().any(|(_, running)| *running) {
        return Ok(());
    }
    let removed: HashSet<usize> = f.removed.iter().copied().collect();
    let fills: HashSet<usize> = f.fill_index.values().copied().collect();
    let mut prev = None;
    for &(at, running) in computed {
        if let Some(at) = at {
            if prev.is_some_and(|p| p > at) {
                return Err("an argument that runs code is computed out of order");
            }
            prev = Some(at);
        }
        if !running {
            continue;
        }
        let Some(at) = at else {
            return Err("an argument could run code");
        };
        for j in 0..slice.stmts.len() {
            let between = j > at && j < f.last;
            // A whole body's copy (a named call): the caller's own
            // statements before the call may stay ahead of the argument when
            // they have no effect and write nothing it reads (the guard,
            // `tmp = details`).
            let harmless = slice.whole
                && !has_effect(&slice.stmts[j])
                && writes_of(&slice.stmts[j])
                    .iter()
                    .all(|w| !reads_of(&slice.stmts[at]).contains(w));
            // hermesc's guard before the inlined call: the source computes
            // the arguments first, then finds out whether it can call.
            let guard = is_inlined_call_guard(&slice.stmts[j]);
            if between && !removed.contains(&j) && !harmless && !guard {
                log::trace!(target: "planb", "B2 running argument computed at {at} would move past {j}: {}", slice.stmts[j]);
                return Err("an argument that runs code would move past a statement");
            }
            // The body's own `items = undefined`: the code cannot see it.
            let constant = matches!(
                &slice.stmts[j],
                Statement::Assign {
                    target: AssignTarget::Binding(_),
                    value: Expression::Value(Value::Constant(_)),
                }
            ) && writes_of(&slice.stmts[j])
                .iter()
                .all(|w| !reads_of(&slice.stmts[at]).contains(w));
            if j < at && removed.contains(&j) && !fills.contains(&j) && !constant {
                return Err("an argument that runs code would move past the body");
            }
        }
    }
    Ok(())
}

// The edit one copy needs: where its stretch sits, which of its statements
// go, and the call that takes the result's place.
struct Edit {
    at: usize,
    removed: Vec<usize>,
    // The statements the call takes the place of, less the one it stands in.
    taken: usize,
    last: usize,
    call: Statement,
    // Statements rewritten in place: an argument the caller goes on building
    // after the copy filled it is kept as a local (`built_after`).
    replaced: BTreeMap<usize, Statement>,
}

// The statements after a copy's slot fills that only go on building an
// argument (Discord's dispatch copies: `obj.nonce = …` on the action after
// it was stored, `Object.assign(obj, …)`, and the locals those compute),
// found as the shortest run that, left to the caller, makes the copy the
// original. They touch no slot of the scope but the filled ones, and those
// only through their value: the fill is kept as a local and they read it.
// Returns the form without them, the run, and the slots they read.
fn built_after(
    slice: &Slice<'_>,
    owner: u32,
    on: &Creations<'_>,
    want: Want<'_>,
    orig: &Original,
    f: &Form,
    unread: bool,
) -> Option<(Form, Vec<usize>, BTreeSet<u32>)> {
    let fills: BTreeMap<usize, u32> = f.fill_index.iter().map(|(k, i)| (*i, *k)).collect();
    let after_fills = *fills.keys().max()?;
    let candidates: Vec<usize> = f
        .removed
        .iter()
        .copied()
        .filter(|&i| i > after_fills && i != f.last && !fills.contains_key(&i))
        .take(64)
        .collect();
    let mut read: BTreeSet<u32> = BTreeSet::new();
    for (n, &i) in candidates.iter().enumerate() {
        let st = &slice.stmts[i];
        if slot_of(st, owner).is_some() {
            return None;
        }
        let mut slots = SlotReads(owner, BTreeSet::new(), false);
        slots.visit_statement(st);
        if slots.2 || slots.1.iter().any(|k| !f.fill_index.contains_key(k)) {
            return None;
        }
        read.extend(slots.1);
        let mut roles = slice.roles.clone();
        for &j in &candidates[..=n] {
            roles[j] = Part::SteppedOver;
        }
        let trial = Slice {
            stmts: slice.stmts,
            roles,
            inputs: slice.inputs.clone(),
            caller_frame: slice.caller_frame,
            whole: slice.whole,
        };
        for drop_result in [false, unread] {
            if let Ok(g) = form(&trial, owner, on, want, &orig.literal, true, drop_result) {
                if g.shape == orig.form.shape {
                    return Some((g, candidates[..=n].to_vec(), read));
                }
            }
            if !unread {
                break;
            }
        }
    }
    None
}

// The slots of `owner` a statement reads, and whether it writes one.
struct SlotReads(u32, BTreeSet<u32>, bool);

impl<'a> Visitor<'a> for SlotReads {
    fn visit_expression(&mut self, e: &'a Expression) {
        if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
            if let Some(s) = v.slot.filter(|s| s.owner == self.0) {
                self.1.insert(s.slot);
            }
        }
        self.walk_expression(e);
    }
    fn visit_assign_target(&mut self, t: &'a AssignTarget) {
        if let AssignTarget::Binding(Binding::Variable(v)) = t {
            self.2 |= v.slot.is_some_and(|s| s.owner == self.0);
        }
        self.walk_assign_target(t);
    }
}

// Points the reads of the slots in `locals` at the local of the same name.
struct ToLocal<'a>(u32, &'a BTreeMap<u32, Var>);

impl MutVisitor for ToLocal<'_> {
    fn visit_expression(&mut self, e: &mut Expression) {
        if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
            if let Some(local) = v
                .slot
                .filter(|s| s.owner == self.0)
                .and_then(|s| self.1.get(&s.slot))
            {
                *v = local.clone();
                return;
            }
        }
        self.walk_expression(e);
    }
}

fn plan_copy(
    body: &[Statement],
    on: &Creations<'_>,
    owner: u32,
    orig: &Original,
    slot_writes: &mut dyn FnMut(&str) -> usize,
) -> Result<Edit, &'static str> {
    if orig.named.is_some() {
        return plan_named(body, on, owner, orig, slot_writes);
    }
    match plan_copy_in(body, body, on, owner, orig, slot_writes, None) {
        Err(why) => match plan_guarded(body, on, owner, orig, slot_writes) {
            Some(Ok(e)) => Ok(e),
            Some(Err(guarded)) => {
                log::trace!(target: "planb", "B2 guarded copy: {guarded}");
                Err(why)
            }
            None => Err(why),
        },
        ok => ok,
    }
}

// Sets the slot of the scope `owner` off every variable: a fill merged with
// the local of its name stays as that local (GUARDED_COPY_PLAN.md).
struct Unslot(u32);

impl MutVisitor for Unslot {
    fn visit_expression(&mut self, e: &mut Expression) {
        if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
            if v.slot.is_some_and(|s| s.owner == self.0) {
                v.slot = None;
            }
        }
        self.walk_expression(e);
    }
    fn visit_assign_target(&mut self, t: &mut AssignTarget) {
        if let AssignTarget::Binding(Binding::Variable(v)) = t {
            if v.slot.is_some_and(|s| s.owner == self.0) {
                v.slot = None;
            }
        }
        self.walk_assign_target(t);
    }
}

// A copy whose scope is created inside the `if` its fill guards
// (GUARDED_COPY_PLAN.md, Discord's `pinotReadyAction`): W6 names the slot
// after the local it is filled from and W13 merges the two, so the slot's
// write is the local's definition before the `if`, and the stretch is that
// definition and the whole `if`. The copy is the then-branch, with its fill
// given from the local: planned on `[slot = local, ...then]`, the call goes
// in the then-branch, and the definition and the test stay, as the local.
// None when the stretch is not of that shape.
fn plan_guarded(
    body: &[Statement],
    on: &Creations<'_>,
    owner: u32,
    orig: &Original,
    slot_writes: &mut dyn FnMut(&str) -> usize,
) -> Option<Result<Edit, &'static str>> {
    let (_, stretch) = region_on(body, owner, on)?;
    let (
        Statement::If {
            condition,
            then_body,
            else_body,
        },
        fills,
    ) = stretch.split_last()?
    else {
        return None;
    };
    if !else_body.is_empty() || fills.is_empty() || !then_body.iter().any(|s| creates_on(s, on)) {
        return None;
    }
    let mut filled: Vec<Var> = Vec::new();
    for s in fills {
        match s {
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(v)),
                ..
            } if v.slot.is_some_and(|k| k.owner == owner) => filled.push(v.clone()),
            _ => return None,
        }
    }
    // The test reads nothing of the scope but the filled slots.
    let mut slots = SlotReads(owner, BTreeSet::new(), false);
    slots.visit_expression(condition);
    if slots
        .1
        .iter()
        .any(|k| !filled.iter().any(|v| v.slot.is_some_and(|s| s.slot == *k)))
    {
        return Some(Err("the test reads another slot of the copy's scope"));
    }
    let n = filled.len();
    let mut list: Vec<Statement> = filled
        .iter()
        .map(|v| Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(v.clone())),
            value: Expression::Value(Value::Binding(Binding::Variable(Var {
                name: v.name.clone(),
                slot: None,
                local: v.local,
            }))),
        })
        .collect();
    list.extend(then_body.iter().cloned());
    let inner = match plan_copy_in(body, &list, on, owner, orig, slot_writes, None) {
        Ok(e) => e,
        Err(why) => return Some(Err(why)),
    };
    if inner.last < n
        || (0..n).any(|i| !inner.removed.contains(&i))
        || inner.replaced.keys().any(|&i| i < n)
    {
        return Some(Err("a guarded copy keeps its fill"));
    }
    let removed: HashSet<usize> = inner.removed.iter().copied().collect();
    let mut then = Vec::with_capacity(list.len());
    for (i, s) in list.into_iter().enumerate().skip(n) {
        if i == inner.last {
            then.push(inner.call.clone());
        } else if let Some(r) = inner.replaced.get(&i) {
            then.push(r.clone());
        } else if !removed.contains(&i) {
            then.push(s);
        }
    }
    let mut condition = condition.clone();
    Unslot(owner).visit_expression(&mut condition);
    let replaced = fills
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let mut s = s.clone();
            Unslot(owner).visit_statement(&mut s);
            (i, s)
        })
        .collect();
    Some(Ok(Edit {
        at: stretch.as_ptr() as usize,
        removed: Vec::new(),
        taken: inner.taken.saturating_sub(n),
        last: n,
        call: Statement::If {
            condition,
            then_body: then,
            else_body: Vec::new(),
        },
        replaced,
    }))
}

// Plans the copy on `list`, a statement list of `body` or one standing for
// it; `body` is the creator's whole body, for what reads a local.
fn plan_copy_in(
    body: &[Statement],
    list: &[Statement],
    on: &Creations<'_>,
    owner: u32,
    orig: &Original,
    slot_writes: &mut dyn FnMut(&str) -> usize,
    named: Option<(&Statement, &Var)>,
) -> Result<Edit, &'static str> {
    let slice = match named {
        Some((guard, _)) => whole_slice_on(list, owner, on, Some(guard))?,
        None => find_slice_on(list, owner, on)?,
    };
    // The original runs the effects its slice stepped over; its copy must
    // have them, and they go with it.
    let slice = match &orig.stepped_effects {
        Some(outer) => {
            with_stepped_effects(&slice, owner, &|w| outer.contains(&w)).unwrap_or(slice)
        }
        None => slice,
    };
    let want = match &orig.form.result_shape {
        Some(r) => Want::Match(r),
        None => Want::Effect,
    };
    // A result nothing reads is the original's effect only when the
    // original does not keep it too (`const item = set.forEach(…)` in both
    // is the same shape as it stands).
    let unread = unread_result(body, &slice);
    // A named call takes the guard's place too: the call itself throws the
    // TypeError, after its arguments, as the guard did.
    let guard_at = match named {
        Some((guard, _)) => Some(
            slice
                .stmts
                .iter()
                .position(|s| std::ptr::eq(s, guard))
                .ok_or("the call guard is outside the copy")?,
        ),
        None => None,
    };
    let mut f = match form(&slice, owner, on, want, &orig.literal, true, false) {
        Ok(f) if f.shape == orig.form.shape => f,
        other => match form_unfolded(&slice, owner, on, want, &orig.literal) {
            Some(g) if g.shape == orig.form.shape => g,
            _ => other?,
        },
    };
    if unread && f.shape != orig.form.shape {
        if let Ok(g) = form(&slice, owner, on, want, &orig.literal, true, true) {
            if g.shape == orig.form.shape {
                f = g;
            }
        }
    }
    let mut built: Vec<usize> = Vec::new();
    let mut localized: BTreeMap<u32, Var> = BTreeMap::new();
    // A call that left an argument out: the slot is never filled, by the
    // bytecode's stores, and the argument is `undefined`.
    let absent: BTreeSet<u32> = orig
        .form
        .fills
        .keys()
        .filter(|k| !f.fills.contains_key(k))
        .copied()
        .collect();
    let left_out =
        !absent.is_empty() && on.stored.as_ref().is_some_and(|s| absent.is_disjoint(s)) && {
            let gone: HashSet<String> = absent.iter().map(|&k| fill_line(k)).collect();
            let rest = orig.form.shape.iter().filter(|l| !gone.contains(*l));
            rest.eq(f.shape.iter())
        };
    if f.shape != orig.form.shape && !left_out {
        match built_after(&slice, owner, on, want, orig, &f, unread) {
            Some((g, run, read)) => {
                for k in read {
                    let i = f.fill_index[&k];
                    if let Statement::Assign {
                        target: AssignTarget::Binding(Binding::Variable(v)),
                        ..
                    } = &slice.stmts[i]
                    {
                        localized.insert(
                            k,
                            Var {
                                name: v.name.clone(),
                                slot: None,
                                local: None,
                            },
                        );
                    }
                }
                f = g;
                built = run;
            }
            None => {
                log::trace!(target: "planb", "B2 differs\n--- original\n{}\n--- copy\n{}", orig.form.shape.join("\n"), f.shape.join("\n"));
                return Err("differs from the original");
            }
        }
    }
    if named.is_some() && outer_writes(&slice, owner) != orig.outer_writes {
        return Err("writes other variables than the original does");
    }
    // The inputs that are not parameters are the same variable in both.
    let param_inputs: BTreeSet<usize> = orig
        .params
        .values()
        .flatten()
        .filter_map(|p| match p {
            Feed::Input(j) => Some(*j),
            Feed::Slot(_) => None,
        })
        .collect();
    for (j, (k, _)) in orig.form.inputs.iter().enumerate() {
        if param_inputs.contains(&j) {
            continue;
        }
        let Some((x, _)) = f.inputs.get(j) else {
            return Err("reads another variable than the original does");
        };
        if x != k && alias_of(body, x, slot_writes).as_ref() != Some(k) {
            return Err("reads another variable than the original does");
        }
    }
    let n = orig.params.keys().max().map_or(0, |m| m + 1);
    let mut args = Vec::new();
    // Where each argument's value was computed in the copy, when a slot
    // fill gave it, and whether it could run code.
    let mut computed: Vec<(Option<usize>, bool)> = Vec::new();
    for i in 0..n {
        let mut values: Vec<Expression> = Vec::new();
        for feed in orig.params.get(&i).into_iter().flatten() {
            values.push(match feed {
                Feed::Slot(k) if localized.contains_key(k) => {
                    Expression::Value(Value::Binding(Binding::Variable(localized[k].clone())))
                }
                Feed::Slot(k) if left_out && absent.contains(k) => {
                    Expression::Value(Value::Constant(crate::ir::Constant::Undefined))
                }
                Feed::Slot(k) => f.fills.get(k).cloned().ok_or("a slot is not filled")?,
                Feed::Input(j) => {
                    let v = &f.inputs.get(*j).ok_or("an input is missing")?.1;
                    match v.name.strip_prefix("%p").and_then(|n| n.parse().ok()) {
                        Some(i) if v.slot.is_none() => Expression::Value(Value::Parameter(i)),
                        _ => Expression::Value(Value::Binding(Binding::Variable(v.clone()))),
                    }
                }
            });
        }
        let at = orig
            .params
            .get(&i)
            .into_iter()
            .flatten()
            .filter_map(|feed| match feed {
                Feed::Slot(k) => f.fill_index.get(k).copied(),
                Feed::Input(_) => None,
            })
            .min();
        let arg = match values.split_first() {
            None => Expression::constant(crate::ir::Constant::Undefined),
            Some((first, rest)) => {
                if rest.iter().any(|v| v != first) {
                    return Err("one parameter, two values");
                }
                first.clone()
            }
        };
        if reads_scope(&arg, owner) {
            return Err("an argument reads the copy's scope");
        }
        // A parameter, a constant or a register no code but this function's
        // can change: where it is read does not matter to the others.
        let still = match &arg {
            Expression::Value(Value::Parameter(_) | Value::Constant(_)) => true,
            Expression::Value(Value::Binding(Binding::Variable(v))) => v.slot.is_none(),
            _ => false,
        };
        computed.push((at.filter(|_| !still), !is_quiet(&arg)));
        args.push(arg);
    }
    if let Some(g) = guard_at {
        if g > f.last {
            return Err("the call guard is after the copy's result");
        }
        f.removed.push(g);
        f.removed.sort_unstable();
    }
    running_args_hold(&slice, &f, &computed)?;
    // Moving the fills to the call: nothing left in between may write what
    // an argument reads, and no effect of the copy may move past one of the
    // creator's.
    // A fill kept as a local stays where it is.
    let removed: HashSet<usize> = f
        .removed
        .iter()
        .copied()
        .filter(|i| !localized.keys().any(|k| f.fill_index.get(k) == Some(i)))
        .collect();
    let mut arg_reads: HashSet<String> = HashSet::new();
    let mut effect_before = false;
    for (i, s) in slice.stmts.iter().enumerate() {
        if removed.contains(&i) {
            if slot_of(s, owner).is_some() {
                arg_reads.extend(reads_of(s));
            }
            effect_before |= i != f.last && has_effect(s);
            continue;
        }
        // A statement B1a stepped over may store into a fresh object the
        // fills hold (`store_into_fresh`): the object, not what they read.
        let w = if slice.roles[i] == Part::SteppedOver {
            binding_writes(s)
        } else {
            writes_of(s)
        };
        if w.iter().any(|w| arg_reads.contains(w)) {
            log::trace!(target: "planb", "B2 writes what a fill reads: {:?} at {i} ({:?}) writes {w:?}, fills read {arg_reads:?}\n{}", s, slice.roles[i], slice.stmts.iter().enumerate().map(|(j, s)| format!("{j} {:?} {}{}", slice.roles[j], if removed.contains(&j) { "- " } else { "  " }, s)).collect::<Vec<_>>().join("\n"));
            return Err("a statement after a fill writes what it reads");
        }
        if effect_before && has_effect(s) {
            return Err("an effect of the copy would move past the creator's");
        }
    }
    let call = Expression::Call {
        callee: Box::new(match (&orig.shape, named) {
            (_, Some((_, v))) => Expression::Value(Value::Binding(Binding::Variable(v.clone()))),
            (
                Expression::Function {
                    id,
                    name,
                    is_arrow,
                    is_async,
                    is_generator,
                    ..
                },
                None,
            ) => Expression::Function {
                id: *id,
                name: name.clone(),
                is_arrow: *is_arrow,
                is_async: *is_async,
                is_generator: *is_generator,
                env: None,
            },
            _ => return Err("the original's creation is no function"),
        }),
        arguments: args,
    };
    let call_stmt = if orig.form.result_shape.is_some() {
        let mut st = slice.stmts[f.last].clone();
        swap_at(&mut st, f.result_at, call).ok_or("the result is no value")?;
        st
    } else {
        Statement::Expr(call)
    };
    if reads_scope_stmt(&call_stmt, owner) {
        return Err("the creator reads the copy's scope around the result");
    }
    let call = call_stmt;
    // The argument built on after its fill: the fill becomes a local, and
    // the statements building it read that local.
    let mut replaced = BTreeMap::new();
    let mut removed = f.removed;
    for (k, local) in &localized {
        let i = f.fill_index[k];
        removed.retain(|&j| j != i);
        replaced.insert(
            i,
            Statement::Let {
                name: local.clone(),
                value: f.fills[k].clone(),
                kind: crate::ir::VarKind::Const,
            },
        );
    }
    for &i in &built {
        let mut st = slice.stmts[i].clone();
        ToLocal(owner, &localized).visit_statement(&mut st);
        replaced.insert(i, st);
    }
    Ok(Edit {
        at: slice.stmts.as_ptr() as usize,
        taken: removed.len() - 1,
        removed,
        last: f.last,
        call,
        replaced,
    })
}

// The variable the local `x` copies, when it is the copy's one store into
// `x` and reads an environment slot that no function but one stores into
// and this one does not: `tmp = closure_1_1` that hermesc hoisted above two
// inlined copies (Discord GUILD_UPDATE / GUILD_UNAVAILABLE) reads the import
// the original reads at its call.
fn alias_of(
    body: &[Statement],
    x: &str,
    slot_writes: &mut dyn FnMut(&str) -> usize,
) -> Option<String> {
    struct Stores<'x> {
        x: &'x str,
        values: Vec<Expression>,
        assigns: usize,
        targets: usize,
    }
    impl<'a> Visitor<'a> for Stores<'_> {
        fn visit_statement(&mut self, s: &'a Statement) {
            match s {
                Statement::Let { name, value, .. } if key(name) == self.x => {
                    self.values.push(value.clone())
                }
                Statement::Assign {
                    target: AssignTarget::Binding(Binding::Variable(v)),
                    value,
                } if key(v) == self.x => {
                    self.values.push(value.clone());
                    self.assigns += 1;
                }
                _ => {}
            }
            self.walk_statement(s);
        }
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                self.targets += usize::from(key(v) == self.x);
            }
            self.walk_assign_target(t);
        }
    }
    if x.contains('#') {
        return None;
    }
    let mut st = Stores {
        x,
        values: Vec::new(),
        assigns: 0,
        targets: 0,
    };
    for s in body {
        st.visit_statement(s);
    }
    let [Expression::Value(Value::Binding(Binding::Variable(v)))] = st.values.as_slice() else {
        return None;
    };
    let slot = v.slot?;
    if st.targets != st.assigns {
        return None;
    }
    let k = key(v);
    let place = format!("{}:{}", slot.owner, slot.slot);
    (!body.iter().any(|s| writes_of(s).contains(&k)) && slot_writes(&place) <= 1).then_some(k)
}

// Each environment slot's stores across the program, by `owner:slot`.
fn slot_store_counts(all_ir: &BTreeMap<u32, Vec<Statement>>) -> HashMap<String, usize> {
    struct C<'m>(&'m mut HashMap<String, usize>);
    impl<'a> Visitor<'a> for C<'_> {
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                if let Some(s) = v.slot {
                    *self.0.entry(format!("{}:{}", s.owner, s.slot)).or_default() += 1;
                }
            }
            self.walk_assign_target(t);
        }
    }
    let mut m = HashMap::new();
    for body in all_ir.values() {
        let mut c = C(&mut m);
        for s in body {
            c.visit_statement(s);
        }
    }
    m
}

// Whether the slice's last statement assigns a local nothing in `body` reads.
fn unread_result(body: &[Statement], slice: &Slice<'_>) -> bool {
    let Some(last) = (0..slice.stmts.len())
        .rev()
        .find(|&i| slice.roles[i] != Part::SteppedOver)
    else {
        return false;
    };
    let Statement::Assign {
        target: AssignTarget::Binding(Binding::Variable(v)),
        ..
    } = &slice.stmts[last]
    else {
        return false;
    };
    let k = key(v);
    v.slot.is_none() && !body.iter().any(|s| reads_of(s).contains(&k))
}

// Applies `edit` to the statement list holding its stretch.
fn apply(list: &mut Vec<Statement>, edit: &mut Option<Edit>) {
    let Some(e) = edit.as_ref() else { return };
    let base = list.as_ptr() as usize;
    let size = std::mem::size_of::<Statement>();
    if e.at >= base && e.at < base + list.len() * size {
        let e = edit.take().unwrap();
        let start = (e.at - base) / size;
        let gone: HashSet<usize> = e.removed.iter().map(|i| start + i).collect();
        let mut out = Vec::with_capacity(list.len());
        for (i, s) in std::mem::take(list).into_iter().enumerate() {
            if i == start + e.last {
                out.push(e.call.clone());
            } else if let Some(r) = i.checked_sub(start).and_then(|j| e.replaced.get(&j)) {
                out.push(r.clone());
            } else if !gone.contains(&i) {
                out.push(s);
            }
        }
        *list = out;
        return;
    }
    for s in list.iter_mut() {
        if edit.is_none() {
            return;
        }
        map_nested_bodies_mut(s, |mut l| {
            apply(&mut l, edit);
            l
        });
    }
}

pub fn call_surviving_originals(
    all_ir: &mut BTreeMap<u32, Vec<Statement>>,
    ctx: &mut ClosureContext,
    param_names: &mut BTreeMap<u32, Vec<Option<String>>>,
) -> CallCensus {
    let mut out = CallCensus::default();
    let mut sites: BTreeMap<(u32, u32), BTreeSet<u32>> = BTreeMap::new();
    for (&f, creators) in &ctx.shared_creations {
        if creators.values().map(BTreeSet::len).sum::<usize>() < 2 {
            continue;
        }
        for (&g, scopes) in creators {
            for &r in scopes {
                if let Some(owner) = ctx.known_scope_id(r) {
                    sites.entry((g, owner)).or_default().insert(f);
                }
            }
        }
    }
    let scopes_in: HashMap<(u32, BTreeSet<u32>), usize> = scopes_per_creator(&sites)
        .into_iter()
        .map(|((g, fns), n)| ((g, fns.clone()), n))
        .collect();
    let mut helpers: BTreeMap<BTreeSet<u32>, Vec<(u32, u32)>> = BTreeMap::new();
    for ((g, owner), fns) in &sites {
        helpers.entry(fns.clone()).or_default().push((*g, *owner));
    }
    helpers.retain(|_, s| s.len() >= 2);
    let (made, mut users) = rayon::join(|| creations(all_ir), || scope_users(all_ir));
    let mut slot_counts: Option<HashMap<String, usize>> = None;
    let mut next = made::FIRST_HELPER_ID;
    let mut helper_names: HashSet<String> = HashSet::new();
    let mut renamed: HashMap<String, u32> = HashMap::new();
    let factories: HashMap<String, u32> = ctx
        .function_names
        .range(super::creation_factory::FIRST_FACTORY_ID..made::FIRST_HELPER_ID)
        .map(|(&id, n)| (n.clone(), id))
        .collect();
    let name = |ctx: &ClosureContext, f: u32| {
        format!(
            "F{f} {}",
            ctx.function_names.get(&f).map_or("?", String::as_str)
        )
    };
    for (fns, sites) in &helpers {
        // The original: a creator on its own function scope whose body is the
        // copy, the first that qualifies.
        let mut orig = None;
        let mut why_not = None;
        for &(g, owner) in sites {
            if scopes_in[&(g, fns.clone())] != 1 {
                continue;
            }
            // B0b's test first: the whole body is the copy.
            let Some(body) = all_ir.get(&g) else { continue };
            if !region(body, owner, fns).is_some_and(|st| body_is_stretch(body, st)) {
                continue;
            }
            match original_for(all_ir, ctx, &made, g, owner, fns, false) {
                Ok(o) => {
                    orig = Some(o);
                    break;
                }
                Err(why) => {
                    log::trace!(target: "planb", "B2 original F{g}: {why}\n{}", crate::pipeline::stage_dump::render(body));
                    why_not = Some(why)
                }
            }
        }
        // None qualifies as a slice: a named original, called only where
        // hermesc's guard reads it (PARENT_CYCLES_PLAN.md).
        if orig.is_none() {
            for &(g, owner) in sites {
                if scopes_in[&(g, fns.clone())] != 1 {
                    continue;
                }
                let Some(body) = all_ir.get(&g) else { continue };
                if !region(body, owner, fns).is_some_and(|st| body_is_stretch(body, st)) {
                    continue;
                }
                match original_for(all_ir, ctx, &made, g, owner, fns, true) {
                    Ok(o) => {
                        log::trace!(target: "planb", "B2 named original F{g}");
                        orig = Some(o);
                        break;
                    }
                    Err(why) => log::trace!(target: "planb", "B2 named original F{g}: {why}"),
                }
            }
        }
        let scopes = |g: u32| scopes_in.get(&(g, fns.clone())).copied().unwrap_or(1);
        if let Some(orig) = orig {
            out.helpers += 1;
            let done = call_copies(
                all_ir,
                ctx,
                &orig,
                fns,
                sites,
                &scopes,
                &mut slot_counts,
                &users,
                &mut out,
            );
            settle(all_ir, ctx, (orig.id, orig.owner), fns, &done);
            // The closures read the original's scope from here on.
            let family = family_of(all_ir, fns);
            users.entry(orig.owner).or_default().extend(family);
            // A named original with no copy behind its guard is no helper.
            if orig.named.is_some() && sites.len() - 1 == done.unguarded {
                out.helpers -= 1;
            } else {
                log::debug!(
                    target: "planb",
                    "B2   [{}]: original {}, {} of {} copies called",
                    fns.iter().map(|&f| name(ctx, f)).collect::<Vec<_>>().join(", "),
                    name(ctx, orig.id),
                    done.replaced,
                    sites.len() - 1 - done.unguarded
                );
            }
            if done.replaced > 0 {
                continue;
            }
        } else if let Some(why) = why_not {
            *out.originals_refused.entry(why).or_default() += 1;
        }
        // An original that returns from its branches, on trial bodies.
        if let Some((done, orig, c)) = call_one_exit(
            all_ir,
            ctx,
            &made,
            &factories,
            fns,
            sites,
            &scopes,
            &mut slot_counts,
            &users,
        ) {
            settle(all_ir, ctx, (orig.id, orig.owner), fns, &done);
            let family = family_of(all_ir, fns);
            users.entry(orig.owner).or_default().extend(family);
            log::debug!(
                target: "planb",
                "B2   [{}]: original {} by its one exit, {} of {} copies called; {:?}",
                fns.iter().map(|&f| name(ctx, f)).collect::<Vec<_>>().join(", "),
                name(ctx, orig.id),
                done.replaced,
                sites.len() - 1,
                c.left
            );
            out.one_exit += 1;
            out.helpers += 1;
            out.copies += sites.len() - 1;
            out.replaced += done.replaced;
            out.statements_removed += c.statements_removed;
            continue;
        }
        // An original that returns nothing, by what it does.
        if let Some((done, orig, removed)) = traced::call_traced(
            all_ir,
            ctx,
            &made,
            fns,
            sites,
            &scopes,
            &mut slot_counts,
            &users,
        ) {
            settle(all_ir, ctx, (orig, orig), fns, &done);
            let family = family_of(all_ir, fns);
            users.entry(orig).or_default().extend(family);
            log::debug!(
                target: "planb",
                "B2   [{}]: original {} by its steps, {} of {} copies called",
                fns.iter().map(|&f| name(ctx, f)).collect::<Vec<_>>().join(", "),
                name(ctx, orig),
                done.replaced,
                sites.len() - 1,
            );
            out.by_steps += 1;
            out.helpers += 1;
            out.copies += sites.len() - 1;
            out.replaced += done.replaced;
            out.statements_removed += removed;
            continue;
        }
        // B3a: no original, or one no copy is a copy of (ts-pattern's `not`,
        // whose whole body is one inlined `chainable`).
        let helper = next;
        let mut folded = one_use::fold(all_ir, &factories, fns, sites);
        one_use::fills_from_locals(all_ir, sites, &mut folded);
        one_use::fills_after_guards(all_ir, sites, &mut folded);
        let mut joined = joined::split(all_ir, ctx, fns, sites, &scopes, &mut folded);
        let orig = match made::from_copies(
            all_ir,
            ctx,
            param_names,
            fns,
            sites,
            &scopes,
            helper,
            &mut helper_names,
        ) {
            Ok(o) => o,
            Err(why) => {
                all_ir.extend(folded);
                match traced::make_traced(
                    all_ir,
                    ctx,
                    param_names,
                    fns,
                    sites,
                    &scopes,
                    helper,
                    &mut helper_names,
                    &mut slot_counts,
                    &users,
                ) {
                    Ok((done, removed)) => {
                        next += 1;
                        settle(all_ir, ctx, (helper, helper), fns, &done);
                        let family = family_of(all_ir, fns);
                        users.entry(helper).or_default().extend(family);
                        made::name_apart(all_ir, ctx, helper);
                        log::debug!(
                            target: "planb",
                            "B3   [{}]: made F{helper} from the steps of {} copies",
                            fns.iter().map(|&f| name(ctx, f)).collect::<Vec<_>>().join(", "),
                            sites.len(),
                        );
                        out.made += 1;
                        out.made_called += done.replaced;
                        out.statements_removed += removed;
                        continue;
                    }
                    Err(why) => log::trace!(target: "planb", "B3   {fns:?} by steps: {why}"),
                }
                log::trace!(target: "planb", "B3   {fns:?} in {sites:?}: no helper: {why}");
                *out.made_refused.entry(why).or_default() += 1;
                continue;
            }
        };
        next += 1;
        let before: Vec<(u32, Vec<Statement>)> = sites
            .iter()
            .filter_map(|(g, _)| Some((*g, all_ir.get(g)?.clone())))
            .collect();
        let creations_before: Vec<_> = fns
            .iter()
            .filter_map(|f| Some((*f, ctx.shared_creations.get(f)?.clone())))
            .collect();
        let mut c = CallCensus::default();
        let done = call_copies(
            all_ir,
            ctx,
            &orig,
            fns,
            sites,
            &scopes,
            &mut slot_counts,
            &users,
            &mut c,
        );
        log::debug!(
            target: "planb",
            "B3   [{}]: made F{helper}, {} of {} copies call it; {:?}",
            fns.iter().map(|&f| name(ctx, f)).collect::<Vec<_>>().join(", "),
            done.replaced,
            sites.len(),
            c.left
        );
        if done.replaced < 2 {
            for (g, body) in before {
                all_ir.insert(g, body);
            }
            all_ir.extend(folded);
            ctx.shared_creations.extend(creations_before);
            made::forget(all_ir, ctx, param_names, fns, helper);
            *out.made_refused
                .entry("fewer than two copies call it")
                .or_default() += 1;
            continue;
        }
        if let Some(v) = joined::of_helper(all_ir, helper) {
            joined.insert(helper, (helper, v));
        }
        joined::restore(all_ir, &joined);
        for (g, body) in folded {
            let called = |&(f, owner): &(u32, u32)| f == g && done.gone.contains(&owner);
            if sites.iter().any(called) {
                one_use::named_in(&body, &factories, &mut renamed);
            } else {
                all_ir.insert(g, body);
            }
        }
        settle(all_ir, ctx, (orig.id, orig.owner), fns, &done);
        // The closures read the original's scope from here on.
        let family = family_of(all_ir, fns);
        users.entry(orig.owner).or_default().extend(family);
        made::name_apart(all_ir, ctx, helper);
        out.made += 1;
        out.made_called += done.replaced;
        out.statements_removed += c.statements_removed;
    }
    one_use::by_function(all_ir, &renamed);
    out
}

// Calls the copies of an original that returns from its branches. A copy in
// another copy of it (it runs itself, inlined) goes first: the outer one then
// holds the call the original does.
#[allow(clippy::too_many_arguments)]
fn call_one_exit(
    all_ir: &mut BTreeMap<u32, Vec<Statement>>,
    ctx: &mut ClosureContext,
    made: &HashMap<u32, (usize, u32, Expression)>,
    factories: &HashMap<String, u32>,
    fns: &BTreeSet<u32>,
    sites: &[(u32, u32)],
    scopes: &dyn Fn(u32) -> usize,
    slot_counts: &mut Option<HashMap<String, usize>>,
    users: &HashMap<u32, BTreeSet<u32>>,
) -> Option<(Done, Original, CallCensus)> {
    for &(g, owner) in sites {
        if scopes(g) != 1 || made.get(&g).is_none_or(|m| m.0 != 1) {
            continue;
        }
        let Some(body) = all_ir.get(&g) else { continue };
        let Some(trial) = branches::one_exit(body, owner) else {
            continue;
        };
        let body = std::mem::replace(all_ir.get_mut(&g).unwrap(), trial);
        // The variable it is stored in, once, which it may call itself by.
        let stored =
            bound_to(all_ir.get(&made[&g].1).map_or(&[][..], Vec::as_slice), g).filter(|k| {
                let counts = slot_counts.get_or_insert_with(|| slot_store_counts(all_ir));
                k.split_once('#').and_then(|(_, at)| counts.get(at)) == Some(&1)
            });
        let mut by_name = None;
        let bodies: BTreeSet<u32> = sites.iter().map(|s| s.0).collect();
        if let Some(k) = &stored {
            let mut n = branches::ByName {
                id: g,
                key: k,
                var: None,
            };
            for s in all_ir.get_mut(&g).into_iter().flatten() {
                n.visit_statement(s);
            }
            // Only where the original does: elsewhere there is nothing to match.
            if n.var.is_some() {
                for h in bodies.iter().filter(|&&h| h != g) {
                    for s in all_ir.get_mut(h).into_iter().flatten() {
                        n.visit_statement(s);
                    }
                }
            }
            by_name = n.var;
        }
        let unnamed = |all_ir: &mut BTreeMap<u32, Vec<Statement>>| {
            let Some(v) = &by_name else { return };
            for h in &bodies {
                for s in all_ir.get_mut(h).into_iter().flatten() {
                    branches::ToName(v).visit_statement(s);
                }
            }
        };
        let orig = match original_for(all_ir, ctx, made, g, owner, fns, false) {
            Ok(o) => o,
            Err(why) => {
                log::trace!(target: "planb", "B2 original F{g} by its one exit: {why}");
                unnamed(all_ir);
                all_ir.insert(g, body);
                continue;
            }
        };
        let others: Vec<(u32, u32)> = sites.iter().copied().filter(|s| s.0 != g).collect();
        let mut folded = one_use::fold(all_ir, factories, fns, &others);
        one_use::fills_from_locals(all_ir, &others, &mut folded);
        let mut joined = joined::split(all_ir, ctx, fns, &others, scopes, &mut folded);
        let mut c = CallCensus::default();
        let mut done = Done {
            replaced: 0,
            unguarded: 0,
            gone: BTreeSet::new(),
        };
        loop {
            let left: Vec<(u32, u32)> = others
                .iter()
                .copied()
                .filter(|s| !done.gone.contains(&s.1))
                .collect();
            c.left.clear();
            let d = call_copies(
                all_ir,
                ctx,
                &orig,
                fns,
                &left,
                scopes,
                slot_counts,
                users,
                &mut c,
            );
            joined::restore_gone(all_ir, &mut joined, &d.gone);
            done.replaced += d.replaced;
            done.gone.extend(d.gone);
            if d.replaced == 0 {
                break;
            }
        }
        joined::restore(all_ir, &joined);
        for (h, body) in &mut folded {
            std::mem::swap(all_ir.get_mut(h).unwrap(), body);
        }
        unnamed(all_ir);
        for (h, body) in &mut folded {
            std::mem::swap(all_ir.get_mut(h).unwrap(), body);
        }
        unnamed(all_ir);
        all_ir.insert(g, body);
        for (h, body) in folded {
            let called = |&(f, owner): &(u32, u32)| f == h && done.gone.contains(&owner);
            if !others.iter().any(called) {
                all_ir.insert(h, body);
            }
        }
        if done.replaced > 0 {
            return Some((done, orig, c));
        }
    }
    None
}

// The functions that read or write each scope's slots.
fn scope_users(all_ir: &BTreeMap<u32, Vec<Statement>>) -> HashMap<u32, BTreeSet<u32>> {
    struct U<'m>(u32, &'m mut HashMap<u32, BTreeSet<u32>>);
    impl U<'_> {
        fn var(&mut self, v: &Var) {
            if let Some(s) = v.slot {
                self.1.entry(s.owner).or_default().insert(self.0);
            }
        }
    }
    impl<'a> Visitor<'a> for U<'_> {
        fn visit_statement(&mut self, s: &'a Statement) {
            if let Statement::Let { name, .. } = s {
                self.var(name);
            }
            self.walk_statement(s);
        }
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                self.var(v);
            }
            self.walk_expression(e);
        }
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                self.var(v);
            }
            self.walk_assign_target(t);
        }
    }
    let parts: Vec<HashMap<u32, BTreeSet<u32>>> = all_ir
        .par_iter()
        .map(|(&f, body)| {
            let mut out = HashMap::new();
            let mut u = U(f, &mut out);
            for s in body {
                u.visit_statement(s);
            }
            out
        })
        .collect();
    let mut out: HashMap<u32, BTreeSet<u32>> = HashMap::new();
    for (owner, users) in parts.into_iter().flatten() {
        out.entry(owner).or_default().extend(users);
    }
    out
}

// What replacing an original's copies did.
struct Done {
    replaced: usize,
    // A named original's copies are those behind its guard; the rest are no
    // copies of it (they are not counted).
    unguarded: usize,
    // The replaced copies' scopes.
    gone: BTreeSet<u32>,
}

// Whether one of the shared closures reads, above the scope `b`, a scope that
// is not the one it reads above `a`. Where either is not known, no.
fn other_above(ctx: &ClosureContext, fns: &BTreeSet<u32>, a: u32, b: u32) -> bool {
    let (a, b) = (ctx.scope_ref(a), ctx.scope_ref(b));
    fns.iter().any(|f| {
        let Some(above) = ctx.shared_uppers.get(f) else {
            return false;
        };
        matches!((above.get(&a), above.get(&b)), (Some(x), Some(y)) if x != y)
    })
}

// Whether `g` makes a shared closure on a block inside `owner`, one of its own
// scopes, that reads `owner` above it. hermesc inlined the function the copy
// returned too (redux-thunk's `createThunk()(api)`): what that one makes reads
// the copy's variables, and a call would take them away.
fn made_below(
    all_ir: &BTreeMap<u32, Vec<Statement>>,
    ctx: &ClosureContext,
    g: u32,
    owner: u32,
) -> bool {
    struct Made<'c>(&'c ClosureContext, u32, BTreeSet<(u32, u32)>);
    impl<'a> Visitor<'a> for Made<'_> {
        // A class's functions are not walked: Babel's error classes, made by a function
        // hermesc inlined, whose constructor reads what that function was given.
        fn visit_statement(&mut self, s: &'a Statement) {
            if let Statement::Class { methods, .. } = s {
                methods.iter().for_each(|m| self.visit_expression(&m.value));
            }
            self.walk_statement(s);
        }
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Function { id, env, .. } = e {
                let on = super::creation_factory::site_scope(self.0, id.0, self.1, *env);
                self.2.extend(on.map(|on| (id.0, on)));
            }
            self.walk_expression(e);
        }
    }
    let mut made = Made(ctx, g, BTreeSet::new());
    for s in &all_ir[&g] {
        made.visit_statement(s);
    }
    let gone = ctx.scope_ref(owner);
    made.2
        .into_iter()
        .filter(|(_, on)| *on != owner)
        .any(|(f, on)| {
            let on = ctx.scope_ref(on);
            // The scopes above, where the creators' differ.
            if let Some(ups) = ctx.shared_uppers.get(&f).and_then(|u| u.get(&on)) {
                return ups.values().any(|r| *r == gone);
            }
            let up = |(g, site): (u32, Option<u32>)| ctx.block_parents.get(&(g, site?)).copied();
            let mut above = std::iter::successors(up(on), |r| up(*r));
            above.any(|r| r == gone)
                && family_of(all_ir, &BTreeSet::from([f])).iter().any(|h| {
                    let body = all_ir.get(h).into_iter().flatten();
                    body.into_iter().any(|s| reads_scope_stmt(s, owner))
                })
        })
}

// Replaces each copy that is `orig`'s body with a call to it.
#[allow(clippy::too_many_arguments)]
fn call_copies(
    all_ir: &mut BTreeMap<u32, Vec<Statement>>,
    ctx: &mut ClosureContext,
    orig: &Original,
    fns: &BTreeSet<u32>,
    sites: &[(u32, u32)],
    scopes_in: &dyn Fn(u32) -> usize,
    slot_counts: &mut Option<HashMap<String, usize>>,
    users: &HashMap<u32, BTreeSet<u32>>,
    out: &mut CallCensus,
) -> Done {
    let family = family_of(all_ir, fns);
    let mut replaced = 0;
    // A named original's copies are those behind its guard; the rest
    // are no copies of it (they are not counted).
    let mut unguarded = 0;
    let mut gone: BTreeSet<u32> = BTreeSet::new();
    for &(g, owner) in sites {
        if g == orig.id {
            continue;
        }
        out.copies += 1;
        // Its closures read other scopes above theirs than the original's
        // do: the state of the `__generator` around that copy.
        if other_above(ctx, fns, orig.owner, owner) {
            *out.left
                .entry("the closures read other scopes above the copy")
                .or_default() += 1;
            continue;
        }
        // hermesc inlined a call to one of the closures too (lodash's
        // `baseLength`, `property("length")`): that function reads the copy's
        // variables where they are, and a call would take them away.
        if users
            .get(&owner)
            .is_some_and(|u| u.iter().any(|f| *f != g && !family.contains(f)))
        {
            *out.left
                .entry("another function reads the copy's scope")
                .or_default() += 1;
            continue;
        }
        let edit = {
            let Some(body) = all_ir.get(&g) else {
                *out.left.entry("the creator has no body").or_default() += 1;
                continue;
            };
            let on = Creations::of_site(ctx, g, owner, fns, body, scopes_in(g));
            let counts = &mut *slot_counts;
            let ir = &*all_ir;
            plan_copy(body, &on, owner, orig, &mut |k| {
                counts
                    .get_or_insert_with(|| slot_store_counts(ir))
                    .get(k)
                    .copied()
                    .unwrap_or(0)
            })
        };
        match edit {
            Ok(e) => {
                let removed = e.taken;
                let mut e = Some(e);
                let saved = all_ir[&g].clone();
                apply(all_ir.get_mut(&g).unwrap(), &mut e);
                if e.is_some() {
                    *out.left
                        .entry("the stretch was not found again")
                        .or_default() += 1;
                    continue;
                }
                // Nothing else in the creator may still use the copy's
                // scope: the call does not build it.
                if all_ir[&g].iter().any(|s| reads_scope_stmt(s, owner)) {
                    all_ir.insert(g, saved);
                    *out.left
                        .entry("the creator uses the copy's scope elsewhere")
                        .or_default() += 1;
                    continue;
                }
                if made_below(all_ir, ctx, g, owner) {
                    all_ir.insert(g, saved);
                    *out.left
                        .entry("a closure made on a block inside the copy's scope reads it")
                        .or_default() += 1;
                    continue;
                }
                out.statements_removed += removed;
                forget_site(ctx, fns, g, owner);
                gone.insert(owner);
                out.replaced += 1;
                replaced += 1;
            }
            Err(NO_GUARD) if orig.named.is_some() => {
                out.copies -= 1;
                unguarded += 1;
            }
            Err(why) => {
                log::trace!(target: "planb", "B2 F{} in F{g}: {why}", orig.id);
                *out.left.entry(why).or_default() += 1;
            }
        }
    }
    Done {
        replaced,
        unguarded,
        gone,
    }
}

fn settle(
    all_ir: &mut BTreeMap<u32, Vec<Statement>>,
    ctx: &mut ClosureContext,
    (orig, owner): (u32, u32),
    fns: &BTreeSet<u32>,
    Done { gone, .. }: &Done,
) {
    if gone.is_empty() {
        return;
    }
    let family = family_of(all_ir, fns);
    move_scopes(ctx, &family, gone, owner);
    if restamp(all_ir, &family, gone, orig, owner) {
        // The closures now read the original's scope as theirs: it is
        // their place in the tree, as the slots their writes reach.
        let place = ctx.scope_ref(owner);
        for &f in fns {
            ctx.parent_function.insert(f, owner);
            ctx.shared_parents.insert(f, place);
        }
    }
}

// The closures and every function they create, down.
fn family_of(all_ir: &BTreeMap<u32, Vec<Statement>>, fns: &BTreeSet<u32>) -> BTreeSet<u32> {
    let mut family: BTreeSet<u32> = fns.clone();
    let mut work: Vec<u32> = fns.iter().copied().collect();
    while let Some(f) = work.pop() {
        if let Some(body) = all_ir.get(&f) {
            for c in created_by(body) {
                if family.insert(c) {
                    work.push(c);
                }
            }
        }
    }
    family
}

// A function of the family can be created on the copy's scope itself, not on
// one of the family's (hermesc inlined `stop` into the handler, and the
// callback `stop` makes closes over the scope `stop` did): where that scope is
// gone, the original's is its place too.
fn move_scopes(ctx: &mut ClosureContext, family: &BTreeSet<u32>, gone: &BTreeSet<u32>, to: u32) {
    let refs: BTreeSet<_> = gone.iter().map(|&g| ctx.scope_ref(g)).collect();
    let here = ctx.scope_ref(to);
    for f in family {
        if let Some(p) = ctx.parent_function.get_mut(f).filter(|p| gone.contains(p)) {
            *p = to;
        }
        for map in [&mut ctx.scope_parents, &mut ctx.shared_parents] {
            if let Some(r) = map.get_mut(f).filter(|r| refs.contains(r)) {
                *r = here;
            }
        }
        for ups in ctx
            .shared_uppers
            .get_mut(f)
            .into_iter()
            .flat_map(BTreeMap::values_mut)
        {
            for r in ups.values_mut().filter(|r| refs.contains(r)) {
                *r = here;
            }
        }
    }
    for ((f, _), r) in &mut ctx.block_parents {
        if family.contains(f) && refs.contains(r) {
            *r = here;
        }
    }
}

// The site's scope stops being a creation scope of the closures: the call
// creates them on the original's.
fn forget_site(ctx: &mut ClosureContext, fns: &BTreeSet<u32>, g: u32, owner: u32) {
    for f in fns {
        let keep: Option<BTreeSet<_>> =
            ctx.shared_creations
                .get(f)
                .and_then(|c| c.get(&g))
                .map(|scopes| {
                    scopes
                        .iter()
                        .copied()
                        .filter(|&r| ctx.known_scope_id(r) != Some(owner))
                        .collect()
                });
        if let (Some(keep), Some(creators)) = (keep, ctx.shared_creations.get_mut(f)) {
            if keep.is_empty() {
                creators.remove(&g);
            } else {
                creators.insert(g, keep);
            }
        }
    }
}

// The closures, and what they create, read the scope of the copy they were
// stamped with (the shared bodies render each creator's copy from that one):
// where that copy is gone, they read the original's scope, under the
// original's names for its slots.
fn restamp(
    all_ir: &mut BTreeMap<u32, Vec<Statement>>,
    family: &BTreeSet<u32>,
    gone: &BTreeSet<u32>,
    orig: u32,
    owner: u32,
) -> bool {
    let mut names: BTreeMap<u32, String> = BTreeMap::new();
    struct N<'n>(u32, &'n mut BTreeMap<u32, String>);
    impl<'a> Visitor<'a> for N<'_> {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                self.var(v);
            }
            self.walk_expression(e);
        }
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                self.var(v);
            }
            self.walk_assign_target(t);
        }
    }
    impl N<'_> {
        fn var(&mut self, v: &Var) {
            if let Some(s) = v.slot.filter(|s| s.owner == self.0) {
                self.1.entry(s.slot).or_insert_with(|| v.name.clone());
            }
        }
    }
    if let Some(body) = all_ir.get(&orig) {
        let mut n = N(owner, &mut names);
        for s in body {
            n.visit_statement(s);
        }
    }
    struct R<'a> {
        gone: &'a BTreeSet<u32>,
        orig: u32,
        names: &'a BTreeMap<u32, String>,
        hit: bool,
    }
    impl R<'_> {
        fn var(&mut self, v: &mut Var) {
            if let Some(s) = v.slot.filter(|s| self.gone.contains(&s.owner)) {
                self.hit = true;
                v.slot = Some(crate::ir::SlotRef {
                    owner: self.orig,
                    slot: s.slot,
                });
                if let Some(n) = self.names.get(&s.slot) {
                    v.name = n.clone();
                }
            }
        }
    }
    impl MutVisitor for R<'_> {
        fn visit_statement(&mut self, s: &mut Statement) {
            if let Statement::Let { name, .. } = s {
                self.var(name);
            }
            self.walk_statement(s);
        }
        fn visit_expression(&mut self, e: &mut Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                self.var(v);
            }
            self.walk_expression(e);
        }
        fn visit_assign_target(&mut self, t: &mut AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                self.var(v);
            }
            self.walk_assign_target(t);
        }
    }
    let mut r = R {
        gone,
        orig: owner,
        names: &names,
        hit: false,
    };
    for f in family {
        if let Some(body) = all_ir.get_mut(f) {
            r.visit_statement_list(body);
        }
    }
    r.hit
}

// The functions `stmts` create.
pub(super) fn created_by(stmts: &[Statement]) -> BTreeSet<u32> {
    struct C(BTreeSet<u32>);
    impl<'a> Visitor<'a> for C {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Function { id, .. } = e {
                self.0.insert(id.0);
            }
            self.walk_expression(e);
        }
    }
    let mut c = C(BTreeSet::new());
    for s in stmts {
        c.visit_statement(s);
    }
    c.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{Constant, FunctionId, SlotRef, VarKind};

    fn slot(owner: u32, slot: u32) -> Var {
        let mut v = Var::from("s");
        v.slot = Some(SlotRef { owner, slot });
        v
    }
    fn read(name: &str) -> Expression {
        Expression::Value(Value::Binding(Binding::Variable(Var::from(name))))
    }
    fn assign(v: Var, e: Expression) -> Statement {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(v)),
            value: e,
        }
    }
    fn create(f: u32, env: u32) -> Expression {
        Expression::Function {
            id: FunctionId(f),
            name: None,
            is_arrow: false,
            is_async: false,
            is_generator: false,
            env: Some(env),
        }
    }
    fn param(i: u32) -> Expression {
        Expression::Value(Value::Parameter(i))
    }
    fn int(i: i32) -> Expression {
        Expression::Value(Value::Constant(Constant::Integer(i)))
    }
    fn call(callee: Expression, args: Vec<Expression>) -> Expression {
        Expression::Call {
            callee: Box::new(callee),
            arguments: args,
        }
    }

    // F1 `counter(start, step)` fills its scope's two slots from its
    // parameters and returns F9; F0 creates F1 once.
    fn program(copy: Vec<Statement>) -> BTreeMap<u32, Vec<Statement>> {
        BTreeMap::from([
            (0, vec![Statement::Expr(create(1, 0))]),
            (
                1,
                vec![
                    assign(slot(1, 0), param(0)),
                    assign(slot(1, 1), param(1)),
                    Statement::Return(Some(create(9, 0))),
                ],
            ),
            (2, copy),
        ])
    }

    fn plan(all_ir: &BTreeMap<u32, Vec<Statement>>) -> Result<Edit, &'static str> {
        let ctx = ClosureContext::default();
        let fns = BTreeSet::from([9]);
        let made = creations(all_ir);
        let orig = original_for(all_ir, &ctx, &made, 1, 1, &fns, false)?;
        plan_copy(&all_ir[&2], &Creations::any(&fns), 50, &orig, &mut |_| 0)
    }

    fn the_call(args: Vec<Expression>) -> Expression {
        call(
            Expression::Function {
                id: FunctionId(1),
                name: None,
                is_arrow: false,
                is_async: false,
                is_generator: false,
                env: None,
            },
            args,
        )
    }

    // `<s0> = x; <s1> = 10; let c = function F9`: the copy is `counter(x, 10)`.
    #[test]
    fn a_copy_becomes_a_call_to_the_original() {
        let mut all_ir = program(vec![
            assign(slot(50, 0), read("x")),
            assign(slot(50, 1), int(10)),
            Statement::Let {
                name: Var::from("c"),
                value: create(9, 3),
                kind: VarKind::Const,
            },
            Statement::Return(Some(read("c"))),
        ]);
        let edit = plan(&all_ir).unwrap();
        let mut e = Some(edit);
        apply(all_ir.get_mut(&2).unwrap(), &mut e);
        assert!(e.is_none());
        assert_eq!(
            all_ir[&2],
            vec![
                Statement::Let {
                    name: Var::from("c"),
                    value: the_call(vec![read("x"), int(10)]),
                    kind: VarKind::Const,
                },
                Statement::Return(Some(read("c"))),
            ]
        );
    }

    // The copy's result is one element of what the creator builds:
    // `use([function F9])` becomes `use([counter(x, y)])`.
    #[test]
    fn a_result_inside_an_expression_is_replaced_there() {
        let mut all_ir = program(vec![
            assign(slot(50, 0), read("x")),
            assign(slot(50, 1), read("y")),
            Statement::Expr(call(
                read("use"),
                vec![Expression::Array {
                    elements: vec![Some(create(9, 3))],
                }],
            )),
        ]);
        let mut e = Some(plan(&all_ir).unwrap());
        apply(all_ir.get_mut(&2).unwrap(), &mut e);
        assert_eq!(
            all_ir[&2],
            vec![Statement::Expr(call(
                read("use"),
                vec![Expression::Array {
                    elements: vec![Some(the_call(vec![read("x"), read("y")]))],
                }],
            ))]
        );
    }

    // An argument that calls something would run at the call, after what
    // the copy did between: left as a copy.
    #[test]
    fn an_argument_that_could_run_code_moves_when_nothing_is_between() {
        let all_ir = program(vec![
            assign(slot(50, 0), call(read("make"), vec![])),
            assign(slot(50, 1), int(1)),
            Statement::Return(Some(create(9, 3))),
        ]);
        assert!(plan(&all_ir).is_ok());
    }

    // The call would run `make()` after the creator's `log()`, not before.
    #[test]
    fn an_argument_that_could_run_code_does_not_move_past_a_statement() {
        let all_ir = program(vec![
            assign(slot(50, 0), call(read("make"), vec![])),
            Statement::Expr(call(read("log"), vec![])),
            assign(slot(50, 1), int(1)),
            Statement::Return(Some(create(9, 3))),
        ]);
        assert_eq!(
            plan(&all_ir).err(),
            Some("an argument that runs code would move past a statement")
        );
    }

    // An object literal of reads only builds a value: it moves into the
    // call; one with a call in it does not move past the creator's code.
    #[test]
    fn an_object_literal_of_reads_is_an_argument() {
        let obj = |v: Expression| Expression::Object {
            properties: vec![crate::ir::ObjectProperty {
                key: crate::ir::PropertyKey::Ident("type".into()),
                value: v,
            }],
        };
        let all_ir = program(vec![
            assign(slot(50, 0), obj(read("x"))),
            assign(slot(50, 1), int(1)),
            Statement::Return(Some(create(9, 3))),
        ]);
        assert!(plan(&all_ir).is_ok());
        let all_ir = program(vec![
            assign(slot(50, 0), obj(call(read("make"), vec![]))),
            Statement::Expr(call(read("log"), vec![])),
            assign(slot(50, 1), int(1)),
            Statement::Return(Some(create(9, 3))),
        ]);
        assert_eq!(
            plan(&all_ir).err(),
            Some("an argument that runs code would move past a statement")
        );
    }

    // The caller goes on building the argument after storing it
    // (`<s0> = { type: x }; <s1> = 10; <s0>.extra = y`): the store stays the
    // caller's, on a local, and the call takes the local.
    #[test]
    fn an_argument_built_on_after_its_fill_stays_the_callers() {
        let obj = Expression::Object {
            properties: vec![crate::ir::ObjectProperty {
                key: crate::ir::PropertyKey::Ident("type".into()),
                value: read("x"),
            }],
        };
        let store = |on: Var| Statement::Assign {
            target: AssignTarget::Member {
                object: Expression::Value(Value::Binding(Binding::Variable(on))),
                property: "extra".into(),
            },
            value: read("y"),
        };
        let mut all_ir = program(vec![
            assign(slot(50, 0), obj.clone()),
            assign(slot(50, 1), int(10)),
            store(slot(50, 0)),
            Statement::Return(Some(create(9, 3))),
        ]);
        let mut e = Some(plan(&all_ir).unwrap());
        apply(all_ir.get_mut(&2).unwrap(), &mut e);
        let local = Var::from("s");
        assert_eq!(
            all_ir[&2],
            vec![
                Statement::Let {
                    name: local.clone(),
                    value: obj,
                    kind: VarKind::Const,
                },
                store(local.clone()),
                Statement::Return(Some(the_call(vec![
                    Expression::Value(Value::Binding(Binding::Variable(local))),
                    int(10)
                ]))),
            ]
        );
    }

    // `obj = { id: x }; <s0> = { rel: obj }; <s1> = 10; obj.extra = y`: the
    // store between changes the object, not what the slice reads, so the
    // call built after it passes the same object.
    #[test]
    fn a_store_into_a_fresh_object_the_slice_holds_is_stepped_over() {
        let lit = |k: &str, v: Expression| Expression::Object {
            properties: vec![crate::ir::ObjectProperty {
                key: crate::ir::PropertyKey::Ident(k.into()),
                value: v,
            }],
        };
        let store = Statement::Assign {
            target: AssignTarget::Member {
                object: read("obj"),
                property: "extra".into(),
            },
            value: read("y"),
        };
        let mut all_ir = program(vec![
            assign(Var::from("obj"), lit("id", read("x"))),
            assign(slot(50, 0), lit("rel", read("obj"))),
            assign(slot(50, 1), int(10)),
            store.clone(),
            Statement::Return(Some(create(9, 3))),
        ]);
        let mut e = Some(plan(&all_ir).unwrap());
        apply(all_ir.get_mut(&2).unwrap(), &mut e);
        assert_eq!(
            all_ir[&2],
            vec![
                assign(Var::from("obj"), lit("id", read("x"))),
                store.clone(),
                Statement::Return(Some(the_call(vec![lit("rel", read("obj")), int(10)]))),
            ]
        );
        // Reading a property of it, the slice would see the store.
        let all_ir = program(vec![
            assign(Var::from("obj"), lit("id", read("x"))),
            assign(
                slot(50, 0),
                lit(
                    "rel",
                    Expression::Member {
                        object: Box::new(read("obj")),
                        property: crate::ir::PropertyKey::Ident("extra".into()),
                        optional: false,
                    },
                ),
            ),
            assign(slot(50, 1), int(10)),
            store,
            Statement::Return(Some(create(9, 3))),
        ]);
        assert_eq!(
            plan(&all_ir).err(),
            Some("a statement between writes what the slice uses")
        );
    }

    // Discord's RELATIONSHIP_ADD: the action is built in a local, the
    // relationship it holds is stored into after, then the copy's slot is
    // filled from the local and the body dispatches it. The action holds
    // `true === action.should_notify`, which runs no code at the call.
    #[test]
    fn an_action_built_in_a_local_and_stored_into_after_is_the_argument() {
        let lit = |k: &str, v: Expression| Expression::Object {
            properties: vec![crate::ir::ObjectProperty {
                key: crate::ir::PropertyKey::Ident(k.into()),
                value: v,
            }],
        };
        let m = |o: Expression, p: &str| Expression::Member {
            object: Box::new(o),
            property: crate::ir::PropertyKey::Ident(p.into()),
            optional: false,
        };
        let store = Statement::Assign {
            target: AssignTarget::Member {
                object: read("obj"),
                property: "extra".into(),
            },
            value: read("y"),
        };
        let body = |a: Expression, env: u32| {
            let c = call(m(read("r"), "catch"), vec![create(9, env)]);
            vec![
                assign(Var::from("t"), call(read("g"), vec![])),
                assign(Var::from("r"), call(m(read("t"), "dispatch"), vec![a])),
                if env == 0 {
                    Statement::Expr(c)
                } else {
                    assign(Var::from("c"), c)
                },
                Statement::Return(None),
            ]
        };
        let mut orig = vec![assign(slot(1, 0), param(0))];
        orig.extend(body(param(0), 0));
        let mut copy = vec![
            assign(Var::from("obj"), lit("id", read("x"))),
            assign(
                Var::from("obj1"),
                Expression::Object {
                    properties: vec![
                        crate::ir::ObjectProperty {
                            key: crate::ir::PropertyKey::Ident("rel".into()),
                            value: read("obj"),
                        },
                        crate::ir::ObjectProperty {
                            key: crate::ir::PropertyKey::Ident("notify".into()),
                            value: Expression::Binary {
                                op: BinaryOp::StrictEq,
                                left: Box::new(Expression::Value(Value::Constant(Constant::Bool(
                                    true,
                                )))),
                                right: Box::new(m(read("x"), "n")),
                            },
                        },
                    ],
                },
            ),
            assign(Var::from("y"), m(read("x"), "q")),
            store.clone(),
            assign(slot(50, 0), read("obj1")),
        ];
        copy.extend(body(read("obj1"), 3));
        let all_ir = BTreeMap::from([
            (0, vec![Statement::Expr(create(1, 0))]),
            (1, orig),
            (2, copy),
        ]);
        assert_eq!(plan(&all_ir).err(), None);
    }

    // `t = <outer slot>` hoisted above the copy: the copy reading `t` reads
    // what the original reads, when nothing else stores into the slot.
    #[test]
    fn a_local_copy_of_an_outer_slot_reads_the_same_variable() {
        let mut all_ir = program(vec![
            assign(
                Var::from("t"),
                Expression::Value(Value::Binding(Binding::Variable(slot(7, 0)))),
            ),
            assign(slot(50, 0), read("x")),
            assign(slot(50, 1), read("t")),
            Statement::Return(Some(create(9, 3))),
        ]);
        all_ir.insert(
            1,
            vec![
                assign(slot(1, 0), param(0)),
                assign(
                    slot(1, 1),
                    Expression::Value(Value::Binding(Binding::Variable(slot(7, 0)))),
                ),
                Statement::Return(Some(create(9, 0))),
            ],
        );
        assert!(plan(&all_ir).is_ok());
        let ctx = ClosureContext::default();
        let fns = BTreeSet::from([9]);
        let made = creations(&all_ir);
        let orig = original_for(&all_ir, &ctx, &made, 1, 1, &fns, false).unwrap();
        assert_eq!(
            plan_copy(&all_ir[&2], &Creations::any(&fns), 50, &orig, &mut |_| 2).err(),
            Some("reads another variable than the original does")
        );
    }

    // The original ends on `use(F9)`; the copy keeps that value in a local
    // nothing reads (`r = use(F9)`): the same statement.
    #[test]
    fn an_unread_result_is_the_originals_effect() {
        let mut all_ir = program(vec![
            assign(slot(50, 0), read("x")),
            assign(slot(50, 1), int(1)),
            assign(Var::from("r"), call(read("use"), vec![create(9, 3)])),
        ]);
        all_ir.insert(
            1,
            vec![
                assign(slot(1, 0), param(0)),
                assign(slot(1, 1), param(1)),
                Statement::Expr(call(read("use"), vec![create(9, 0)])),
            ],
        );
        let mut e = Some(plan(&all_ir).unwrap());
        apply(all_ir.get_mut(&2).unwrap(), &mut e);
        assert_eq!(
            all_ir[&2],
            vec![Statement::Expr(the_call(vec![read("x"), int(1)]))]
        );
        // Read afterwards, it is a value the original does not return.
        all_ir.insert(
            2,
            vec![
                assign(slot(50, 0), read("x")),
                assign(slot(50, 1), int(1)),
                assign(Var::from("r"), call(read("use"), vec![create(9, 3)])),
                Statement::Return(Some(read("r"))),
            ],
        );
        assert!(plan(&all_ir).is_err());
        // The original keeps its unread result too (CoachRX's flushValue,
        // `const item1 = set.forEach(…)`): the copy matches it as it stands.
        all_ir.insert(
            1,
            vec![
                assign(slot(1, 0), param(0)),
                assign(slot(1, 1), param(1)),
                assign(Var::from("item"), call(read("use"), vec![create(9, 0)])),
            ],
        );
        all_ir.insert(
            2,
            vec![
                assign(slot(50, 0), read("x")),
                assign(slot(50, 1), int(1)),
                assign(Var::from("r"), call(read("use"), vec![create(9, 3)])),
            ],
        );
        assert!(plan(&all_ir).is_ok());
    }

    // Discord's `pinotReadyAction` (GUARDED_COPY_PLAN.md): the copy's scope is
    // created inside `if (null != a)`, but its first slot is the local `a`
    // itself, named like the slot and merged with it before the `if`.
    fn guarded_copy() -> BTreeMap<u32, Vec<Statement>> {
        let mut a = Var::from("a");
        a.slot = Some(SlotRef { owner: 50, slot: 0 });
        program(vec![
            assign(a.clone(), call(read("pick"), vec![])),
            Statement::If {
                condition: Expression::Unary {
                    op: UnaryOp::Not,
                    operand: Box::new(Expression::Binary {
                        op: BinaryOp::Eq,
                        left: Box::new(Expression::Value(Value::Constant(Constant::Null))),
                        right: Box::new(Expression::Value(Value::Binding(Binding::Variable(a)))),
                    }),
                },
                then_body: vec![
                    assign(slot(50, 1), int(10)),
                    Statement::Return(Some(create(9, 3))),
                ],
                else_body: vec![],
            },
        ])
    }

    // The copy is the then-branch with the local as its first argument: the
    // definition and the test stay, as the local, and the call goes in the
    // branch.
    #[test]
    fn a_copy_guarded_by_its_filled_local_is_called_in_the_branch() {
        let mut all_ir = guarded_copy();
        let mut e = Some(plan(&all_ir).unwrap());
        apply(all_ir.get_mut(&2).unwrap(), &mut e);
        assert!(e.is_none());
        assert_eq!(
            all_ir[&2],
            vec![
                assign(Var::from("a"), call(read("pick"), vec![])),
                Statement::If {
                    condition: Expression::Unary {
                        op: UnaryOp::Not,
                        operand: Box::new(Expression::Binary {
                            op: BinaryOp::Eq,
                            left: Box::new(Expression::Value(Value::Constant(Constant::Null))),
                            right: Box::new(read("a")),
                        }),
                    },
                    then_body: vec![Statement::Return(Some(the_call(vec![read("a"), int(10)])))],
                    else_body: vec![],
                },
            ]
        );
        assert!(!all_ir[&2].iter().any(|s| reads_scope_stmt(s, 50)));
        // An else branch, or a test reading another slot, is no such copy.
        let mut all_ir = guarded_copy();
        if let Statement::If { else_body, .. } = &mut all_ir.get_mut(&2).unwrap()[1] {
            else_body.push(Statement::Expr(call(read("other"), vec![])));
        }
        assert_eq!(plan(&all_ir).err(), Some("differs from the original"));
    }

    // A copy that does something the original does not is no call.
    #[test]
    fn a_copy_that_differs_is_refused() {
        let all_ir = program(vec![
            assign(slot(50, 0), read("x")),
            assign(slot(50, 1), int(1)),
            assign(slot(50, 0), int(2)),
            Statement::Return(Some(create(9, 3))),
        ]);
        assert!(plan(&all_ir).is_err());
    }

    // An original created twice would be two functions, which one
    // declaration cannot be.
    #[test]
    fn an_original_created_twice_is_refused() {
        let mut all_ir = program(vec![]);
        all_ir
            .get_mut(&0)
            .unwrap()
            .push(Statement::Expr(create(1, 0)));
        let ctx = ClosureContext::default();
        let made = creations(&all_ir);
        assert_eq!(
            original_for(&all_ir, &ctx, &made, 1, 1, &BTreeSet::from([9]), false).err(),
            Some("created more than once, or in a loop")
        );
    }

    // The helper's slot 0 has the name of its closure's own slot 0, which the
    // closure inside that one reads it past.
    #[test]
    fn a_built_helpers_slot_is_named_apart_from_its_closures_slots() {
        let var = |owner: u32, name: &str| {
            let mut v = slot(owner, 0);
            v.name = name.into();
            v
        };
        let value = |v: Var| Expression::Value(Value::Binding(Binding::Variable(v)));
        let program = |helpers: &str| {
            BTreeMap::from([
                (
                    100,
                    vec![
                        assign(var(100, helpers), param(0)),
                        Statement::Return(Some(create(5, 0))),
                    ],
                ),
                (
                    5,
                    vec![
                        assign(var(5, "closure_0"), param(0)),
                        Statement::Return(Some(create(6, 0))),
                    ],
                ),
                (
                    6,
                    vec![Statement::Return(Some(call(
                        value(var(100, helpers)),
                        vec![value(var(5, "closure_0"))],
                    )))],
                ),
            ])
        };
        let mut all_ir = program("closure_0");
        let mut ctx = ClosureContext::default();
        ctx.function_closures.insert(100, Default::default());
        made::name_apart(&mut all_ir, &mut ctx, 100);
        assert_eq!(all_ir, program("closure_0$2"));
        assert_eq!(ctx.function_closures[&100].names[&0], "closure_0$2");
    }

    // `obj.pause = function pause() {…}`: a pass named the closure for the
    // property, and the original returns it without a name.
    #[test]
    fn a_closure_named_for_its_property_is_the_same_closure() {
        let mut named = create(9, 0);
        if let Expression::Function { name, .. } = &mut named {
            *name = Some("pause".into());
        }
        let all_ir = program(vec![
            assign(slot(50, 0), int(3)),
            assign(slot(50, 1), int(4)),
            Statement::Assign {
                target: AssignTarget::Member {
                    object: read("obj"),
                    property: "pause".into(),
                },
                value: named,
            },
        ]);
        assert!(plan(&all_ir).is_ok());
    }

    // The closure was stamped against a copy that is gone: it reads the
    // original's slot, by the original's name.
    #[test]
    fn the_closures_read_the_originals_scope_once_their_copy_is_gone() {
        let mut named = slot(1, 0);
        named.name = "start".into();
        let mut stamped = slot(50, 0);
        stamped.name = "n".into();
        let mut all_ir = BTreeMap::from([
            (1, vec![assign(named.clone(), param(0))]),
            (
                9,
                vec![Statement::Return(Some(Expression::Value(Value::Binding(
                    Binding::Variable(stamped),
                ))))],
            ),
        ]);
        assert!(restamp(
            &mut all_ir,
            &BTreeSet::from([9]),
            &BTreeSet::from([50]),
            1,
            1
        ));
        assert_eq!(
            all_ir[&9],
            vec![Statement::Return(Some(Expression::Value(Value::Binding(
                Binding::Variable(named)
            ))))]
        );
    }
}
