// INLINED_HELPERS_PLAN.md B0b: the surviving originals.
//
// hermesc inlined a small function that creates a closure into each of its
// callers, so one compiled closure has many creators, each on a scope of its
// own (`ClosureContext::shared_creations`). In a creator, the inlined copy is
// the stretch that touches that scope's slots and creates the shared closures
// on it. hermesc keeps the inlined function when it has other uses: it is then
// one of the creators, and its whole body is that stretch (with at most
// parameter copies before it and a `return` after). Where such an original
// exists and something else creates it, the copies can become calls to it
// (B2). Discord's `dispatchOrResetSocket` (F65764) is the known one.
//
// Log only (`RUST_LOG=planb=debug`); the IR is not changed.

use super::helper_census::{nested_lists, touches};
use crate::analysis::ClosureContext;
use crate::ir::{Expression, Statement, Value, Visitor};
use std::collections::{BTreeMap, BTreeSet, HashSet};

#[derive(Debug, Default)]
pub struct OriginalsCensus {
    // Helpers (sets of shared closures created together on one scope by
    // more than one site), and their creation sites.
    pub helpers: usize,
    pub sites: usize,
    // Sites whose creator's body is the stretch, and of those, the ones
    // something else creates: the B2 candidates (one per helper at most
    // counted in `helpers_with_original`).
    pub whole_body: usize,
    pub whole_body_created: usize,
    pub helpers_with_original: usize,
    // Copies those helpers have besides the original: what B2 would replace.
    pub copies_of_originals: usize,
    // Sites with no stretch found (the scope unknown, or nothing stamped).
    pub no_stretch: usize,
}

fn creates_any(s: &Statement, fns: &BTreeSet<u32>) -> bool {
    struct C<'f>(&'f BTreeSet<u32>, bool);
    impl<'a> Visitor<'a> for C<'_> {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Function { id, .. } = e {
                self.1 |= self.0.contains(&id.0);
            }
            self.walk_expression(e);
        }
    }
    let mut c = C(fns, false);
    c.visit_statement(s);
    c.1
}

fn hit(s: &Statement, owner: u32, fns: &BTreeSet<u32>) -> bool {
    touches(s, owner) || creates_any(s, fns) || sets_out(s, owner)
}

// The innermost statement list holding every statement that touches `owner`
// or creates one of `fns`, and the stretch of it from the first to the last.
pub(crate) fn region<'a>(
    list: &'a [Statement],
    owner: u32,
    fns: &BTreeSet<u32>,
) -> Option<&'a [Statement]> {
    let hits: Vec<usize> = (0..list.len())
        .filter(|&i| hit(&list[i], owner, fns))
        .collect();
    let (&first, &last) = (hits.first()?, hits.last()?);
    if first == last {
        if let Some(inner) = nested_lists(&list[first])
            .into_iter()
            .find_map(|l| region(l, owner, fns))
        {
            return Some(inner);
        }
    }
    Some(&list[first..=last])
}

// Whether the expression only reads (a variable, a parameter, a constant):
// the copies of parameters into locals a function opens with.
fn is_plain_read(e: &Expression) -> bool {
    matches!(e, Expression::Value(v) if !matches!(v, Value::This | Value::Arguments | Value::NewTarget))
}

// Whether `body` is the stretch: the stretch is a run of the body's own
// statement list, everything before it copies parameters or reads, and
// everything after it is a `return`. The stretch ending in the `return` of
// the closures is the common case.
pub(crate) fn body_is_stretch(body: &[Statement], stretch: &[Statement]) -> bool {
    let range = body.as_ptr_range();
    if !range.contains(&stretch.as_ptr()) {
        return false;
    }
    // SAFETY-free offset: both slices point into `body`.
    let start =
        (stretch.as_ptr() as usize - body.as_ptr() as usize) / std::mem::size_of::<Statement>();
    let end = start + stretch.len();
    let before = body[..start].iter().all(|s| match s {
        Statement::Let { value, .. } | Statement::Assign { value, .. } => is_plain_read(value),
        _ => false,
    });
    let after = body[end..]
        .iter()
        .all(|s| matches!(s, Statement::Return(_)));
    before && after
}

// Every function some body creates.
fn created_anywhere(all_ir: &BTreeMap<u32, Vec<Statement>>) -> HashSet<u32> {
    struct C(HashSet<u32>);
    impl<'a> Visitor<'a> for C {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Function { id, .. } = e {
                self.0.insert(id.0);
            }
            self.walk_expression(e);
        }
    }
    let mut c = C(HashSet::new());
    for body in all_ir.values() {
        for s in body {
            c.visit_statement(s);
        }
    }
    c.0
}

pub fn surviving_originals_census(
    all_ir: &BTreeMap<u32, Vec<Statement>>,
    ctx: &ClosureContext,
) -> OriginalsCensus {
    let mut out = OriginalsCensus::default();
    // Each creation site (a creator and the scope it builds) and the shared
    // closures created on it: one inlined copy creates them all.
    let mut sites: BTreeMap<(u32, u32), BTreeSet<u32>> = BTreeMap::new();
    for (&f, creators) in &ctx.shared_creations {
        if creators.values().map(BTreeSet::len).sum::<usize>() < 2 {
            continue;
        }
        for (&g, scopes) in creators {
            for &r in scopes {
                match ctx.known_scope_id(r) {
                    Some(owner) => {
                        sites.entry((g, owner)).or_default().insert(f);
                    }
                    None => out.no_stretch += 1,
                }
            }
        }
    }
    let mut helpers: BTreeMap<&BTreeSet<u32>, Vec<u32>> = BTreeMap::new();
    for ((g, _), fns) in &sites {
        helpers.entry(fns).or_default().push(*g);
    }
    helpers.retain(|_, creators| creators.len() >= 2);
    let created = created_anywhere(all_ir);
    // (copies, helper, originals) for the log, largest first.
    let mut found: Vec<(usize, &BTreeSet<u32>, Vec<u32>)> = Vec::new();
    for ((g, owner), fns) in &sites {
        if !helpers.contains_key(fns) {
            continue;
        }
        out.sites += 1;
        let Some(body) = all_ir.get(g) else {
            out.no_stretch += 1;
            continue;
        };
        let Some(stretch) = region(body, *owner, fns) else {
            out.no_stretch += 1;
            continue;
        };
        if !body_is_stretch(body, stretch) {
            continue;
        }
        out.whole_body += 1;
        if !created.contains(g) {
            continue;
        }
        out.whole_body_created += 1;
        match found.iter_mut().find(|(_, h, _)| *h == fns) {
            Some((_, _, originals)) if !originals.contains(g) => originals.push(*g),
            Some(_) => {}
            None => found.push((helpers[fns].len(), fns, vec![*g])),
        }
    }
    out.helpers = helpers.len();
    out.helpers_with_original = found.len();
    out.copies_of_originals = found.iter().map(|(n, _, _)| n - 1).sum();
    found.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(b.1)));
    let name = |f: &u32| {
        format!(
            "F{f} {}",
            ctx.function_names.get(f).map_or("?", String::as_str)
        )
    };
    for (copies, fns, originals) in found.iter().take(40) {
        log::debug!(
            target: "planb",
            "B0b   [{}]: {copies} creators; original {}",
            fns.iter().map(name).collect::<Vec<_>>().join(", "),
            originals.iter().map(name).collect::<Vec<_>>().join(", ")
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{AssignTarget, Binding, FunctionId, SlotRef, Var};

    fn slot(owner: u32, slot: u32) -> Var {
        let mut v = Var::from("s");
        v.slot = Some(SlotRef { owner, slot });
        v
    }
    fn create(f: u32) -> Expression {
        Expression::Function {
            id: FunctionId(f),
            name: None,
            is_arrow: false,
            is_async: false,
            is_generator: false,
            env: Some(7),
        }
    }
    fn store(v: Var, e: Expression) -> Statement {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(v)),
            value: e,
        }
    }
    fn param(i: u32) -> Expression {
        Expression::Value(Value::Parameter(i))
    }

    // `a = arg0; <slot> = a; return function F9`: the body is the stretch.
    // With a call before the stretch, it is not.
    #[test]
    fn a_body_that_is_only_the_copy_is_an_original() {
        let fns = BTreeSet::from([9]);
        let a = Var::from("a");
        let read_a = Expression::Value(Value::Binding(Binding::Variable(a.clone())));
        let body = vec![
            store(a.clone(), param(0)),
            store(slot(100, 0), read_a.clone()),
            Statement::Return(Some(create(9))),
        ];
        let stretch = region(&body, 100, &fns).unwrap();
        assert!(body_is_stretch(&body, stretch));

        let call = Expression::Call {
            callee: Box::new(read_a.clone()),
            arguments: vec![],
        };
        let busy = vec![
            store(a.clone(), call),
            store(slot(100, 0), read_a),
            Statement::Return(Some(create(9))),
        ];
        let stretch = region(&busy, 100, &fns).unwrap();
        assert!(!body_is_stretch(&busy, stretch));
    }
}

// INLINED_HELPERS_PLAN.md B0c: the self-creating shared functions SC2c made a
// factory of, and the ones it refused, by its reason and by what could reach
// them: B3 when every site cuts the same stretch up to names (SC2a's "one
// shape"), only a matcher by value (SC2b) when the stretches differ (in
// constants or more), neither when a site has no stretch at all.
#[derive(Debug, Default)]
pub struct FactoryCensus {
    pub factories: usize,
    pub refused: usize,
    pub by_reach: BTreeMap<&'static str, usize>,
    pub by_reason: BTreeMap<(&'static str, &'static str), usize>,
}

pub fn creation_factory_census(
    all_ir: &BTreeMap<u32, Vec<Statement>>,
    ctx: &ClosureContext,
    outcome: &BTreeMap<u32, &'static str>,
) -> FactoryCensus {
    let mut out = FactoryCensus::default();
    for (&f, &why) in outcome {
        if why == "factory" {
            out.factories += 1;
            continue;
        }
        out.refused += 1;
        let (verdict, sites, _) = super::helper_census::family_verdict(all_ir, ctx, f);
        let reach = match verdict {
            "one shape" => "B3",
            "a site has no region" => "no stretch",
            _ => "SC2b only",
        };
        *out.by_reach.entry(reach).or_default() += 1;
        *out.by_reason.entry((why, reach)).or_default() += 1;
        log::trace!(
            target: "planb",
            "B0c F{f} {}: {why}; {sites} sites, {verdict}",
            ctx.function_names.get(&f).map_or("?", String::as_str)
        );
    }
    out
}

// INLINED_HELPERS_PLAN.md B1a: the slice of each creation site, by identity.
//
// In a creator, the inlined copy of a helper is the stretch (`region`) from
// the first statement touching the creation scope's slots, or creating the
// shared closures on it, to the last; within it, a statement that does
// neither belongs to the copy when a later statement of the copy reads what
// it writes (it computes a value the copy stores or passes on). Anything else
// in the stretch is the creator's own code interleaved with the copy. It is
// stepped over when it shares nothing with the slice (reads or writes nothing
// the slice reads or writes) and cannot be reordered against it: it has no
// effect (call, `new`, member store, `delete`, `yield`, `await`), or the slice
// has none on one side of it. Otherwise the slice is counted and left: the
// statement writes what the slice uses, or sits between two of the slice's
// effects (an order B4b would have to prove harmless). A variable the slice
// writes and the creator reads outside it afterwards, other than the scope's
// slots and the slice's result, is an output a call would not give back: the
// slice is left. The inputs are
// what the slice reads from outside it, in order of first read (the scope's
// own slots are the copy's, never inputs); an input the slice writes again is
// no input, and is counted and left. `this`, `arguments` and `new.target` are
// the caller's in an inlined copy, counted here and refused by B1c.
//
// Log only (`RUST_LOG=planb=debug`, a trace line per refused site).

use crate::ir::{AssignTarget, Binding, MutVisitor, Var};
use std::collections::HashMap;

#[derive(Debug, Default)]
pub struct SliceCensus {
    // Creation sites (a creator and one scope it builds) of shared closures
    // created by more than one site, and the slices found.
    pub sites: usize,
    pub found: usize,
    // Of the found: statements in all slices, and those that only feed the
    // slice (neither touch the scope nor create the closures).
    pub statements: usize,
    pub feeding: usize,
    // Statements of the creator's own inside the found slices' stretches,
    // stepped over, and the found slices that had any.
    pub stepped_over: usize,
    pub slices_stepping_over: usize,
    // Inputs over all found slices.
    pub inputs: usize,
    // Found, but reading the caller's frame (B1c refuses these).
    pub caller_frame: usize,
    // Left, by reason.
    pub left: BTreeMap<&'static str, usize>,
}

// A statement of the stretch, to the slice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Part {
    // Touches the scope or creates the closures.
    Direct,
    // Computes what a later statement of the slice reads.
    Feeding,
    // The creator's own, sharing nothing with the slice.
    SteppedOver,
}

// One creation site's slice.
#[derive(Debug)]
pub(crate) struct Slice<'a> {
    pub stmts: &'a [Statement],
    // Per statement of `stmts`: what it is to the slice.
    pub roles: Vec<Part>,
    // The inputs, by key (`name`, or `name#owner:slot` for another scope's
    // slot), in order of first read.
    pub inputs: Vec<String>,
    pub caller_frame: bool,
    // A copy of a function's whole body (`whole_slice_on`).
    pub whole: bool,
}

// The variables a statement writes, and those it reads, by `key` (a stamped
// one with its slot: another scope's slot the creator fills feeds the slice
// as much as a local does).
pub(crate) fn writes_of(s: &Statement) -> HashSet<String> {
    struct W(HashSet<String>);
    impl<'a> Visitor<'a> for W {
        fn visit_statement(&mut self, s: &'a Statement) {
            if let Statement::Let { name, .. } = s {
                self.0.insert(key(name));
            }
            self.walk_statement(s);
        }
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            match t {
                AssignTarget::Binding(Binding::Variable(v)) => {
                    self.0.insert(key(v));
                }
                // `obj.p = …` changes the object `obj` holds: a slice that
                // reads `obj` later reads the change.
                AssignTarget::Member {
                    object: Expression::Value(Value::Binding(Binding::Variable(v))),
                    ..
                }
                | AssignTarget::Index {
                    object: Expression::Value(Value::Binding(Binding::Variable(v))),
                    ..
                } => {
                    self.0.insert(key(v));
                }
                _ => {}
            }
            self.walk_assign_target(t);
        }
    }
    let mut w = W(HashSet::new());
    w.visit_statement(s);
    w.0
}

// The variables a statement gives a value, by `key`: not those whose object it
// changes, which `writes_of` has too.
pub(crate) fn assigned_by(s: &Statement) -> HashSet<String> {
    struct W(HashSet<String>);
    impl<'a> Visitor<'a> for W {
        fn visit_statement(&mut self, s: &'a Statement) {
            if let Statement::Let { name, .. } = s {
                self.0.insert(key(name));
            }
            self.walk_statement(s);
        }
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                self.0.insert(key(v));
            }
            self.walk_assign_target(t);
        }
    }
    let mut w = W(HashSet::new());
    w.visit_statement(s);
    w.0
}

pub(crate) fn reads_of(s: &Statement) -> HashSet<String> {
    struct R(HashSet<String>);
    impl<'a> Visitor<'a> for R {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                self.0.insert(key(v));
            }
            self.walk_expression(e);
        }
    }
    let mut r = R(HashSet::new());
    r.visit_statement(s);
    r.0
}

// The creations that belong to one site: the shared closures, created on an
// env that is this site's scope. A creator that builds several scopes for the
// same closures (hermesc inlined the helper more than once into it) creates
// them on each; only `envs` are this site's (`None`: any env, the creator
// builds one scope).
pub(crate) struct Creations<'a> {
    pub fns: &'a BTreeSet<u32>,
    pub envs: Option<HashSet<Option<u32>>>,
    // The slots of the site's scope the bytecode stores into, when known.
    pub stored: Option<BTreeSet<u32>>,
}

impl<'a> Creations<'a> {
    pub fn any(fns: &'a BTreeSet<u32>) -> Self {
        Creations {
            fns,
            envs: None,
            stored: None,
        }
    }

    // The envs of `g`'s creations of `fns` that are the scope `owner`, when
    // `g` builds more than one scope for them.
    pub(crate) fn of_site(
        ctx: &ClosureContext,
        g: u32,
        owner: u32,
        fns: &'a BTreeSet<u32>,
        body: &[Statement],
        scopes_in_g: usize,
    ) -> Self {
        let stored = ctx
            .function_closures
            .get(&owner)
            .map(|i| i.slots.keys().copied().collect());
        if scopes_in_g < 2 {
            return Creations {
                stored,
                ..Creations::any(fns)
            };
        }
        struct Envs<'f>(&'f BTreeSet<u32>, HashSet<Option<u32>>);
        impl<'a> Visitor<'a> for Envs<'_> {
            fn visit_expression(&mut self, e: &'a Expression) {
                if let Expression::Function { id, env, .. } = e {
                    if self.0.contains(&id.0) {
                        self.1.insert(*env);
                    }
                }
                self.walk_expression(e);
            }
        }
        let mut found = Envs(fns, HashSet::new());
        for s in body {
            found.visit_statement(s);
        }
        let envs = found
            .1
            .into_iter()
            .filter(|env| {
                let scope = match *env {
                    Some(0) => Some(g),
                    Some(l) if l >= crate::ir::NESTED_ENV_LEVEL_BASE => {
                        ctx.block_index.get(&(g, l)).copied()
                    }
                    _ => None,
                };
                scope == Some(owner)
            })
            .collect();
        Creations {
            fns,
            envs: Some(envs),
            stored,
        }
    }
}

pub(crate) fn creates_on(s: &Statement, on: &Creations) -> bool {
    struct C<'c, 'f>(&'c Creations<'f>, bool);
    impl<'a> Visitor<'a> for C<'_, '_> {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Function { id, env, .. } = e {
                self.1 |= self.0.fns.contains(&id.0)
                    && self.0.envs.as_ref().is_none_or(|envs| envs.contains(env));
            }
            self.walk_expression(e);
        }
    }
    let mut c = C(on, false);
    c.visit_statement(s);
    c.1
}

// The local a trial body holds a copy's joined result in, with the copy's scope
// after it (`call_originals/joined.rs`).
pub(crate) const OUT: &str = "@out";

pub(crate) fn sets_out(s: &Statement, owner: u32) -> bool {
    matches!(s, Statement::Assign {
        target: AssignTarget::Binding(Binding::Variable(v)),
        ..
    } if v.name.strip_prefix(OUT).is_some_and(|n| n == owner.to_string()))
}

fn hit_on(s: &Statement, owner: u32, on: &Creations) -> bool {
    touches(s, owner) || creates_on(s, on) || sets_out(s, owner)
}

// `region`, counting only this site's creations.
// The stretch, and the statements before it in its list.
#[allow(clippy::type_complexity)]
pub(crate) fn region_on<'a>(
    list: &'a [Statement],
    owner: u32,
    on: &Creations,
) -> Option<(&'a [Statement], &'a [Statement])> {
    let hits: Vec<usize> = (0..list.len())
        .filter(|&i| hit_on(&list[i], owner, on))
        .collect();
    let (&first, &last) = (hits.first()?, hits.last()?);
    if first == last {
        if let Some(inner) = nested_lists(&list[first])
            .into_iter()
            .find_map(|l| region_on(l, owner, on))
        {
            return Some(inner);
        }
    }
    Some((&list[..first], &list[first..=last]))
}

// `region_on`'s stretch, begun at `guard` when that sits at most three
// statements before it in the same list (a named call's guard, which goes
// with the copy).
fn region_from<'a>(
    list: &'a [Statement],
    owner: u32,
    on: &Creations,
    guard: Option<&Statement>,
) -> Option<&'a [Statement]> {
    let hits: Vec<usize> = (0..list.len())
        .filter(|&i| hit_on(&list[i], owner, on))
        .collect();
    let (&first, &last) = (hits.first()?, hits.last()?);
    if first == last {
        if let Some(inner) = nested_lists(&list[first])
            .into_iter()
            .find_map(|l| region_from(l, owner, on, guard))
        {
            return Some(inner);
        }
    }
    let start = (first.saturating_sub(3)..first)
        .find(|&i| guard.is_some_and(|g| std::ptr::eq(&list[i], g)))
        .unwrap_or(first);
    Some(&list[start..=last])
}

// Per statement of the stretch: Some(true) touching the scope or creating
// the closures, Some(false) feeding a later statement of the slice
// (transitively), None foreign.
fn membership(stretch: &[Statement], owner: u32, on: &Creations) -> Vec<Option<bool>> {
    let mut part: Vec<Option<bool>> = stretch
        .iter()
        .map(|s| hit_on(s, owner, on).then_some(true))
        .collect();
    // Backwards, so a feeder of a feeder is found in one pass.
    let mut needed: HashSet<String> = HashSet::new();
    for i in (0..stretch.len()).rev() {
        if part[i].is_none() && writes_of(&stretch[i]).iter().any(|n| needed.contains(n)) {
            part[i] = Some(false);
        }
        if part[i].is_some() {
            needed.extend(reads_of(&stretch[i]));
        }
    }
    part
}

// Whether a statement may have an effect a reordering could expose: a call,
// `new`, a store through a member, `delete`, `yield` or `await`.
pub(crate) fn has_effect(s: &Statement) -> bool {
    struct E(bool);
    impl<'a> Visitor<'a> for E {
        fn visit_statement(&mut self, s: &'a Statement) {
            if matches!(s, Statement::Delete { .. }) {
                self.0 = true;
            }
            self.walk_statement(s);
        }
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if !matches!(t, AssignTarget::Binding(_)) {
                self.0 = true;
            }
            self.walk_assign_target(t);
        }
        fn visit_expression(&mut self, e: &'a Expression) {
            match e {
                // A closure's body is not run where it is created.
                Expression::Function { .. } => return,
                // A factory SC2c made creates a closure and nothing more.
                Expression::Call { callee, .. }
                    if matches!(&**callee, Expression::Function { id, .. }
                        if super::creation_factory::is_factory(id.0)) => {}
                Expression::Call { .. }
                | Expression::New { .. }
                | Expression::Unary {
                    op: crate::ir::UnaryOp::Delete,
                    ..
                }
                | Expression::Yield { .. }
                | Expression::Await(_) => self.0 = true,
                _ => {}
            }
            self.walk_expression(e);
        }
    }
    let mut e = E(false);
    e.visit_statement(s);
    e.0
}

// The statements of the stretch outside the slice: each stepped over, or the
// reason the slice is left. Reading what the slice writes is the output
// check's (`extra_output`), not this.
fn step_over(
    before: &[Statement],
    stretch: &[Statement],
    part: &[Option<bool>],
) -> Result<(), &'static str> {
    let mut reads: HashSet<String> = HashSet::new();
    let mut writes: HashSet<String> = HashSet::new();
    for (s, p) in stretch.iter().zip(part) {
        if p.is_some() {
            reads.extend(reads_of(s));
            writes.extend(writes_of(s));
        }
    }
    let effect: Vec<bool> = stretch
        .iter()
        .zip(part)
        .map(|(s, p)| p.is_some() && has_effect(s))
        .collect();
    for (i, (s, p)) in stretch.iter().zip(part).enumerate() {
        if p.is_some() {
            continue;
        }
        if writes_of(s)
            .iter()
            .filter(|n| reads.contains(*n) || writes.contains(*n))
            .any(|n| !store_into_fresh(before, stretch, part, i, n, &writes))
        {
            return Err("a statement between writes what the slice uses");
        }
        // Moved out of the slice, an effect is reordered against the
        // slice's only when the slice has one on each side of it.
        if has_effect(s) && effect[..i].contains(&true) && effect[i + 1..].contains(&true) {
            return Err("a statement between orders an effect against the slice's");
        }
    }
    Ok(())
}

// Whether the statement between at `i` only stores into the object `n` holds,
// where no part of the slice can see the change wherever it is computed:
//
//   obj = { id: a.id, userIgnored: null };     // fresh, before the stretch
//   s0 = { type: "RELATIONSHIP_ADD", relationship: obj };   // the slice
//   tmp = a.user_ignored || false;             // between
//   obj.userIgnored = tmp;                     // between: a store into `obj`
//   ...dispatch(s0)
//
// The slice puts the reference into a literal and nothing more, so built
// after the store (as the call to the original builds it) it holds the same
// object. That holds when `n` was last given a fresh object or array literal
// and is read nowhere since but as such a value in a slice statement before
// `i`, and those statements run nothing and read no property of a binding
// the stretch writes before `i` (which could hold `obj`).
fn store_into_fresh(
    before: &[Statement],
    stretch: &[Statement],
    part: &[Option<bool>],
    i: usize,
    n: &str,
    slice_writes: &HashSet<String>,
) -> bool {
    if slice_writes.contains(n) || binding_writes(&stretch[i]).contains(n) {
        return false;
    }
    let Some(def) = before.iter().rposition(|s| writes_of(s).contains(n)) else {
        return false;
    };
    let fresh = match &before[def] {
        Statement::Let { name, value, .. } => key(name) == n && is_literal_value(value),
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(v)),
            value,
        } => key(v) == n && is_literal_value(value),
        _ => false,
    };
    if !fresh || before[def + 1..].iter().any(|s| mentions(s, n)) {
        return false;
    }
    let mut written_before: HashSet<String> = HashSet::new();
    for (k, s) in stretch[..i].iter().enumerate() {
        if part[k].is_some() {
            if has_effect(s)
                || !only_as_literal_value(s, n)
                || reads_property_of(s, &written_before)
            {
                return false;
            }
        } else if !binding_writes(s).is_empty() && mentions(s, n) {
            return false;
        } else if mentions(s, n) && !binding_writes(s).contains(n) {
            // A store into it, like the one at `i`.
            if !matches!(s, Statement::Assign { target: AssignTarget::Member { .. }, value } if !mentions_expr(value, n))
            {
                return false;
            }
        }
        written_before.extend(writes_of(s));
    }
    true
}

fn is_literal_value(e: &Expression) -> bool {
    matches!(e, Expression::Object { .. } | Expression::Array { .. })
}

// The variables a statement binds, leaving out the objects it stores into.
pub(crate) fn binding_writes(s: &Statement) -> HashSet<String> {
    struct W(HashSet<String>);
    impl<'a> Visitor<'a> for W {
        fn visit_statement(&mut self, s: &'a Statement) {
            if let Statement::Let { name, .. } = s {
                self.0.insert(key(name));
            }
            self.walk_statement(s);
        }
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                self.0.insert(key(v));
            }
            self.walk_assign_target(t);
        }
    }
    let mut w = W(HashSet::new());
    w.visit_statement(s);
    w.0
}

fn mentions(s: &Statement, n: &str) -> bool {
    reads_of(s).contains(n) || writes_of(s).contains(n)
}

fn mentions_expr(e: &Expression, n: &str) -> bool {
    struct R<'n>(&'n str, bool);
    impl<'a> Visitor<'a> for R<'_> {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                self.1 |= key(v) == self.0;
            }
            self.walk_expression(e);
        }
    }
    let mut r = R(n, false);
    r.visit_expression(e);
    r.1
}

// Every read of `n` in `s` is a property value of an object literal or an
// element of an array literal.
fn only_as_literal_value(s: &Statement, n: &str) -> bool {
    struct R<'n> {
        n: &'n str,
        all: usize,
        held: usize,
    }
    impl<'a> Visitor<'a> for R<'_> {
        fn visit_expression(&mut self, e: &'a Expression) {
            let is_n = |x: &Expression| matches!(x, Expression::Value(Value::Binding(Binding::Variable(v))) if key(v) == self.n);
            match e {
                Expression::Value(Value::Binding(Binding::Variable(v))) if key(v) == self.n => {
                    self.all += 1
                }
                Expression::Object { properties } => {
                    self.held += properties.iter().filter(|p| is_n(&p.value)).count()
                }
                Expression::Array { elements } => {
                    self.held += elements.iter().flatten().filter(|x| is_n(x)).count()
                }
                _ => {}
            }
            self.walk_expression(e);
        }
    }
    let mut r = R { n, all: 0, held: 0 };
    r.visit_statement(s);
    r.all == r.held
}

// Whether `s` reads a property of one of `names`.
fn reads_property_of(s: &Statement, names: &HashSet<String>) -> bool {
    struct R<'n>(&'n HashSet<String>, bool);
    impl<'a> Visitor<'a> for R<'_> {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Member { object, .. } = e {
                if let Expression::Value(Value::Binding(Binding::Variable(v))) = &**object {
                    self.1 |= self.0.contains(&key(v));
                }
            }
            self.walk_expression(e);
        }
    }
    let mut r = R(names, false);
    r.visit_statement(s);
    r.1
}

// The variable the slice's last statement assigns, if any: its result, which
// the creator reads afterwards as it read the copy's value.
pub(crate) fn result_key(last: &Statement) -> Option<String> {
    match last {
        Statement::Let { name, .. } => Some(key(name)),
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(v)),
            ..
        } => Some(key(v)),
        // `items[1] = R`: the store into the object is the result's.
        Statement::Assign {
            target:
                AssignTarget::Member {
                    object: Expression::Value(Value::Binding(Binding::Variable(v))),
                    ..
                }
                | AssignTarget::Index {
                    object: Expression::Value(Value::Binding(Binding::Variable(v))),
                    ..
                },
            ..
        } => Some(key(v)),
        _ => None,
    }
}

pub(crate) fn is_loop(s: &Statement) -> bool {
    matches!(
        s,
        Statement::While { .. }
            | Statement::DoWhile { .. }
            | Statement::For { .. }
            | Statement::ForIn { .. }
            | Statement::ForOf { .. }
    )
}

// Whether `s` holds `target` (by address) in one of its nested lists.
fn holds(s: &Statement, target: *const Statement) -> bool {
    nested_lists(s)
        .into_iter()
        .any(|l| l.as_ptr_range().contains(&target) || l.iter().any(|t| holds(t, target)))
}

// A variable the slice writes, other than the scope's own slots (the
// closures carry those) and its result, that the creator reads outside the
// slice after the slice wrote it: the copy has an output a call would not
// give back. In body order: the statements around the stretch, inside it but
// not the slice's, and after it.
fn extra_output(
    body: &[Statement],
    stretch: &[Statement],
    part: &[Option<bool>],
    owner: u32,
) -> Option<String> {
    let own = format!("#{owner}:");
    let result = stretch
        .iter()
        .zip(part)
        .rev()
        .find(|(_, p)| p.is_some())
        .and_then(|(s, _)| result_key(s));
    let slice: HashSet<*const Statement> = stretch
        .iter()
        .zip(part)
        .filter(|(_, p)| p.is_some())
        .map(|(s, _)| s as *const Statement)
        .collect();
    let first = stretch.as_ptr();
    struct Scan<'a> {
        slice: &'a HashSet<*const Statement>,
        first: *const Statement,
        own: &'a str,
        result: Option<&'a str>,
        written: HashSet<String>,
        outs: HashSet<String>,
    }
    impl Scan<'_> {
        fn list(&mut self, list: &[Statement]) -> Option<String> {
            for s in list {
                let at = s as *const Statement;
                if self.slice.contains(&at) {
                    self.written.extend(
                        writes_of(s)
                            .into_iter()
                            .filter(|n| !n.contains(self.own) && Some(n.as_str()) != self.result),
                    );
                } else if holds(s, self.first) {
                    // A loop around the copy runs it again: a read anywhere
                    // in the loop (before the copy, in its condition or
                    // update) can see what the last turn wrote.
                    if is_loop(s) {
                        if let Some(n) = self.read_in_loop(s) {
                            return Some(n);
                        }
                    }
                    for l in nested_lists(s) {
                        if let Some(n) = self.list(l) {
                            return Some(n);
                        }
                    }
                } else if let Some(n) = reads_of(s).into_iter().find(|n| self.written.contains(n)) {
                    return Some(n);
                }
            }
            None
        }
        fn read_in_loop(&self, s: &Statement) -> Option<String> {
            struct R<'a> {
                slice: &'a HashSet<*const Statement>,
                outs: &'a HashSet<String>,
                found: Option<String>,
            }
            impl<'a> Visitor<'a> for R<'_> {
                fn visit_statement(&mut self, s: &'a Statement) {
                    if self.found.is_none() && !self.slice.contains(&(s as *const Statement)) {
                        self.walk_statement(s);
                    }
                }
                fn visit_expression(&mut self, e: &'a Expression) {
                    if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                        let k = key(v);
                        if self.outs.contains(&k) {
                            self.found = Some(k);
                        }
                    }
                    self.walk_expression(e);
                }
            }
            let mut r = R {
                slice: self.slice,
                outs: &self.outs,
                found: None,
            };
            r.visit_statement(s);
            r.found
        }
    }
    // Every variable the slice writes that would be an output.
    let outs: HashSet<String> = stretch
        .iter()
        .zip(part)
        .filter(|(_, p)| p.is_some())
        .flat_map(|(s, _)| writes_of(s))
        .filter(|n| !n.contains(own.as_str()) && Some(n) != result.as_ref())
        .collect();
    let mut scan = Scan {
        slice: &slice,
        first,
        own: &own,
        result: result.as_deref(),
        written: HashSet::new(),
        outs,
    };
    scan.list(body)
}

pub(crate) fn key(v: &Var) -> String {
    match v.slot {
        Some(s) => format!("{}#{}:{}", v.name, s.owner, s.slot),
        None => v.name.clone(),
    }
}

// The slice's inputs: what it reads before it writes it, other than the
// scope's own slots. Written again after the read, it is no input.
#[derive(Default)]
struct Roles {
    owner: u32,
    inputs: Vec<String>,
    input_set: HashSet<String>,
    defined: HashSet<String>,
    input_written: Option<String>,
    caller_frame: bool,
}

impl Roles {
    fn own(&self, v: &Var) -> bool {
        v.slot.is_some_and(|s| s.owner == self.owner)
    }
    fn read(&mut self, v: &Var) {
        if self.own(v) {
            return;
        }
        let k = key(v);
        if !self.defined.contains(&k) && self.input_set.insert(k.clone()) {
            self.inputs.push(k);
        }
    }
    fn write(&mut self, v: &Var) {
        if self.own(v) {
            return;
        }
        let k = key(v);
        if self.input_set.contains(&k) && self.input_written.is_none() {
            self.input_written = Some(k.clone());
        }
        self.defined.insert(k);
    }
}

impl<'a> Visitor<'a> for Roles {
    fn visit_statement(&mut self, s: &'a Statement) {
        // The value before the target: `x = f(x)` reads `x` first.
        match s {
            Statement::Let { name, value, .. } => {
                self.visit_expression(value);
                self.write(name);
            }
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(v)),
                value,
            } => {
                self.visit_expression(value);
                self.write(v);
            }
            _ => self.walk_statement(s),
        }
    }
    fn visit_expression(&mut self, e: &'a Expression) {
        match e {
            Expression::Value(Value::Binding(Binding::Variable(v))) => self.read(v),
            Expression::Value(Value::This | Value::Arguments | Value::NewTarget) => {
                self.caller_frame = true
            }
            _ => {}
        }
        self.walk_expression(e);
    }
    fn visit_assign_target(&mut self, t: &'a AssignTarget) {
        if let AssignTarget::Binding(Binding::Variable(v)) = t {
            self.write(v);
        }
        self.walk_assign_target(t);
    }
}

// The slice of `body` for the scope `owner` creating `fns`, or why there is
// none.
#[cfg(test)]
pub(crate) fn find_slice<'a>(
    body: &'a [Statement],
    owner: u32,
    fns: &BTreeSet<u32>,
) -> Result<Slice<'a>, &'static str> {
    find_slice_on(body, owner, &Creations::any(fns))
}

pub(crate) fn find_slice_on<'a>(
    body: &'a [Statement],
    owner: u32,
    on: &Creations,
) -> Result<Slice<'a>, &'static str> {
    let (before, stretch) = region_on(body, owner, on).ok_or("no statement touches the scope")?;
    if !stretch.iter().any(|s| creates_on(s, on)) {
        return Err("no creation of the closures in the stretch");
    }
    let part = membership(stretch, owner, on);
    if let Err(why) = step_over(before, stretch, &part) {
        if log::log_enabled!(target: "planb", log::Level::Trace) {
            let foreign: Vec<String> = stretch
                .iter()
                .zip(&part)
                .filter(|(_, p)| p.is_none())
                .take(3)
                .map(|(s, _)| crate::pipeline::stage_dump::render(std::slice::from_ref(s)))
                .collect();
            log::trace!(
                target: "planb",
                "B1a stretch of {} statements, {} not the slice's, first: {foreign:?}",
                stretch.len(),
                part.iter().filter(|p| p.is_none()).count()
            );
        }
        return Err(why);
    }
    let mut roles = Roles {
        owner,
        ..Roles::default()
    };
    for (s, p) in stretch.iter().zip(&part) {
        if p.is_some() {
            roles.visit_statement(s);
        }
    }
    if roles.input_written.is_some() {
        return Err("an input is written inside");
    }
    if let Some(n) = extra_output(body, stretch, &part, owner) {
        log::trace!(target: "planb", "B1a output `{n}` read outside the copy");
        return Err("the copy has an output besides its result");
    }
    Ok(Slice {
        stmts: stretch,
        roles: part
            .into_iter()
            .map(|p| match p {
                Some(true) => Part::Direct,
                Some(false) => Part::Feeding,
                None => Part::SteppedOver,
            })
            .collect(),
        inputs: roles.inputs,
        caller_frame: roles.caller_frame,
        whole: false,
    })
}

// Whether running a statement a second time repeats an effect: a call or
// `new` whose result is dropped, a store through a member, a store into a
// scope that outlives the call (`escapes`, by scope id), `delete`, a `throw`
// (hermesc's call guard). A statement that only computes a local (`parts =
// arg0.split(" ")`, `obj = importDefault(584)`), or fills a scope the
// function builds afresh on each call (`closure_1 = substr.join(" ")` in
// Discord's `defaultCommandBucketing`), is taken not to: a getter or a call
// there could still have one, but nothing tells such a call from a pure one,
// and refusing them all loses calls whose copies only recompute a value.
fn repeats_effect(s: &Statement, escapes: &dyn Fn(u32) -> bool) -> bool {
    match s {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(v)),
            ..
        }
        | Statement::Let { name: v, .. } => v.slot.is_some_and(|r| escapes(r.owner)),
        Statement::If {
            then_body,
            else_body,
            ..
        } => then_body
            .iter()
            .chain(else_body)
            .any(|s| repeats_effect(s, escapes)),
        _ => has_effect(s),
    }
}

// The slice with every stepped-over statement whose effect would repeat
// (`repeats_effect`) taken in, with what feeds it, or None when it steps over
// no such statement. A function's stretch is all its own: an effect
// `find_slice_on` stepped over there (`map.delete(e.url)` between the slot
// fills and the forEach in Discord's image loader `handle`) still runs when
// the function is called, so its copies must have it too and lose it with the
// call. The roles are worked out again, so an input or a caller-frame read
// the effect brings in counts.
pub(crate) fn with_stepped_effects<'a>(
    slice: &Slice<'a>,
    owner: u32,
    escapes: &dyn Fn(u32) -> bool,
) -> Option<Slice<'a>> {
    let stretch = slice.stmts;
    if !stretch
        .iter()
        .zip(&slice.roles)
        .any(|(s, r)| *r == Part::SteppedOver && repeats_effect(s, escapes))
    {
        return None;
    }
    let mut roles = slice.roles.clone();
    let mut needed: HashSet<String> = HashSet::new();
    for i in (0..stretch.len()).rev() {
        if roles[i] == Part::SteppedOver {
            if repeats_effect(&stretch[i], escapes) {
                roles[i] = Part::Direct;
            } else if writes_of(&stretch[i]).iter().any(|n| needed.contains(n)) {
                roles[i] = Part::Feeding;
            }
        }
        if roles[i] != Part::SteppedOver {
            needed.extend(reads_of(&stretch[i]));
        }
    }
    let mut r = Roles {
        owner,
        ..Roles::default()
    };
    for (s, p) in stretch.iter().zip(&roles) {
        if *p != Part::SteppedOver {
            r.visit_statement(s);
        }
    }
    Some(Slice {
        stmts: stretch,
        roles,
        inputs: r.inputs,
        caller_frame: slice.caller_frame || r.caller_frame,
        whole: slice.whole,
    })
}

// The scopes the statements assign a slot of, closures' bodies apart.
pub(crate) fn scopes_written(stmts: &[Statement]) -> BTreeSet<u32> {
    struct W(BTreeSet<u32>);
    impl<'a> Visitor<'a> for W {
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                self.0.extend(v.slot.map(|r| r.owner));
            }
            self.walk_assign_target(t);
        }
    }
    let mut w = W(BTreeSet::new());
    for s in stmts {
        w.visit_statement(s);
    }
    w.0
}

// The slice of a copy of a function's whole body (B2's named calls,
// PARENT_CYCLES_PLAN.md): every statement of the stretch is the copy's, as
// the function's own body is, but those `skip` says belong to the caller
// (hermesc's call guard), which are stepped over. Feeders still feed, so the
// caller's argument computations stay the caller's. No step-over test: the
// statements between are the body's own effects, in the body's order. An
// input written inside is allowed; the caller compares what both write.
pub(crate) fn whole_slice_on<'a>(
    body: &'a [Statement],
    owner: u32,
    on: &Creations,
    guard: Option<&Statement>,
) -> Result<Slice<'a>, &'static str> {
    let stretch = region_from(body, owner, on, guard).ok_or("no statement touches the scope")?;
    let skip = |s: &Statement| guard.is_some_and(|g| std::ptr::eq(s, g));
    if !stretch.iter().any(|s| creates_on(s, on)) {
        return Err("no creation of the closures in the stretch");
    }
    let part: Vec<Option<bool>> = membership(stretch, owner, on)
        .into_iter()
        .zip(stretch)
        .map(|(p, s)| match p {
            None if skip(s) => None,
            None => Some(true),
            p => p,
        })
        .collect();
    let mut roles = Roles {
        owner,
        ..Roles::default()
    };
    for (s, p) in stretch.iter().zip(&part) {
        if p.is_some() {
            roles.visit_statement(s);
        }
    }
    if let Some(n) = extra_output(body, stretch, &part, owner) {
        log::trace!(target: "planb", "B2 named: output `{n}` read outside the copy");
        return Err("the copy has an output besides its result");
    }
    Ok(Slice {
        stmts: stretch,
        roles: part
            .into_iter()
            .map(|p| match p {
                Some(true) => Part::Direct,
                Some(false) => Part::Feeding,
                None => Part::SteppedOver,
            })
            .collect(),
        inputs: roles.inputs,
        caller_frame: roles.caller_frame,
        whole: true,
    })
}

// How many scopes each creator builds for the same shared closures.
pub(crate) fn scopes_per_creator(
    sites: &BTreeMap<(u32, u32), BTreeSet<u32>>,
) -> HashMap<(u32, &BTreeSet<u32>), usize> {
    let mut n: HashMap<(u32, &BTreeSet<u32>), usize> = HashMap::new();
    for ((g, _), fns) in sites {
        *n.entry((*g, fns)).or_default() += 1;
    }
    n
}

pub fn slice_census(all_ir: &BTreeMap<u32, Vec<Statement>>, ctx: &ClosureContext) -> SliceCensus {
    let mut out = SliceCensus::default();
    // Each creation site and the shared closures created on it: one inlined
    // copy creates them all.
    let mut sites: BTreeMap<(u32, u32), BTreeSet<u32>> = BTreeMap::new();
    for (&f, creators) in &ctx.shared_creations {
        if creators.values().map(BTreeSet::len).sum::<usize>() < 2 {
            continue;
        }
        for (&g, scopes) in creators {
            for &r in scopes {
                match ctx.known_scope_id(r) {
                    Some(owner) => {
                        sites.entry((g, owner)).or_default().insert(f);
                    }
                    None => {
                        out.sites += 1;
                        *out.left.entry("the scope is unknown").or_default() += 1;
                        log::trace!(target: "planb", "B1a F{f} in F{g} {r:?}: the scope is unknown");
                    }
                }
            }
        }
    }
    let scopes_in = scopes_per_creator(&sites);
    for ((g, owner), fns) in &sites {
        out.sites += 1;
        let result = match all_ir.get(g) {
            Some(body) => {
                let on = Creations::of_site(ctx, *g, *owner, fns, body, scopes_in[&(*g, fns)]);
                find_slice_on(body, *owner, &on)
            }
            None => Err("the creator has no body"),
        };
        match result {
            Ok(slice) => {
                out.found += 1;
                let count = |r: Part| slice.roles.iter().filter(|&&x| x == r).count();
                let stepped = count(Part::SteppedOver);
                out.statements += slice.stmts.len() - stepped;
                out.feeding += count(Part::Feeding);
                out.stepped_over += stepped;
                if stepped > 0 {
                    out.slices_stepping_over += 1;
                }
                out.inputs += slice.inputs.len();
                if slice.caller_frame {
                    out.caller_frame += 1;
                }
            }
            Err(why) => {
                *out.left.entry(why).or_default() += 1;
                log::trace!(target: "planb", "B1a {fns:?} in F{g} (scope {owner}): {why}");
            }
        }
    }
    out
}

// INLINED_HELPERS_PLAN.md B1b: whether the copies of one helper match.
//
// Sites are grouped into helpers by the set of shared closures they create.
// Two slices match when their statements (stepped-over ones left out) are
// identical once the scope's slots are named by slot number, the inputs by
// order of first read and the slice's own locals by order of appearance, and
// creation envs are blanked; function ids stay (the copies create the same
// compiled closures). Per helper, the most common shape, when two or more
// slices share it, is the model, and every other slice is classified against
// it. Log only (`RUST_LOG=planb=debug`, `planb=trace` for the groups).

#[derive(Debug, Default)]
pub struct MatchCensus {
    // Helpers with two or more found slices, and their sites.
    pub helpers_compared: usize,
    pub sites_compared: usize,
    // Helpers whose slices all match the model.
    pub helpers_all_match: usize,
    // Sites whose slice is the model's shape.
    pub matched: usize,
    pub mismatched: BTreeMap<&'static str, usize>,
    // Found slices alone in their helper (nothing to compare with).
    pub alone: usize,
    // Of the "no two alike" sites, those in helpers where two or more
    // slices are alike once constants are blanked.
    pub no_two_alike_but_constants: usize,
    // Matched sites in matching sets one of whose slices reads `this`,
    // `arguments` or `new.target`: B1c refuses the set.
    pub caller_frame_refused: usize,
}

impl MatchCensus {
    // The B1 exit figure: the share of compared sites that match.
    pub fn matched_share(&self) -> f64 {
        if self.sites_compared == 0 {
            0.0
        } else {
            self.matched as f64 / self.sites_compared as f64
        }
    }
}

// The slice's own statements with every variable renamed to its role and
// creation envs blanked; with `constants`, every constant blanked too. A
// function the slice creates that is not one of the helper's shared closures
// is the site's own (a callback the caller passed to the inlined helper): it
// is numbered by order of appearance, like an input.
fn blank(slice: &Slice<'_>, owner: u32, fns: &BTreeSet<u32>, constants: bool) -> Vec<Statement> {
    let mut out: Vec<Statement> = slice
        .stmts
        .iter()
        .zip(&slice.roles)
        .filter(|(_, r)| **r != Part::SteppedOver)
        .map(|(s, _)| s.clone())
        .collect();
    let mut b = Blank {
        owner,
        fns,
        own_fns: HashMap::new(),
        inputs: slice
            .inputs
            .iter()
            .enumerate()
            .map(|(i, k)| (k.clone(), i))
            .collect(),
        written: None,
        locals: HashMap::new(),
        constants,
    };
    b.visit_statement_list(&mut out);
    out
}

// The renaming `blank` and `abstracted` share. With `written` (B1c), the
// inputs are numbered as they appear: whatever the statements read and do not
// write, the argument computations being gone.
struct Blank<'r> {
    owner: u32,
    fns: &'r BTreeSet<u32>,
    own_fns: HashMap<u32, u32>,
    inputs: HashMap<String, usize>,
    written: Option<HashSet<String>>,
    locals: HashMap<String, String>,
    constants: bool,
}

impl Blank<'_> {
    fn var(&mut self, v: &mut Var) {
        if v.name.starts_with('@') {
            return;
        }
        let name = match v.slot {
            Some(s) if s.owner == self.owner => format!("s{}", s.slot),
            _ => {
                let k = key(v);
                let input = match &self.written {
                    Some(w) if !w.contains(&k) => {
                        let n = self.inputs.len();
                        Some(*self.inputs.entry(k.clone()).or_insert(n))
                    }
                    Some(_) => None,
                    None => self.inputs.get(&k).copied(),
                };
                match input {
                    Some(i) => format!("in{i}"),
                    None => {
                        let n = self.locals.len();
                        self.locals
                            .entry(k)
                            .or_insert_with(|| format!("v{n}"))
                            .clone()
                    }
                }
            }
        };
        *v = Var::from(name.as_str());
    }
}

// An array or object literal of constants only (`["x", "y"]`): with
// constants blanked, a value like any other constant.
pub(crate) fn is_constant_literal(e: &Expression) -> bool {
    match e {
        Expression::Value(Value::Constant(_)) => true,
        Expression::Array { elements } => elements.iter().flatten().all(is_constant_literal),
        Expression::Object { properties } => properties.iter().all(|p| {
            matches!(
                p.key,
                crate::ir::PropertyKey::Ident(_) | crate::ir::PropertyKey::String(_)
            ) && is_constant_literal(&p.value)
        }),
        _ => false,
    }
}

impl MutVisitor for Blank<'_> {
    fn visit_statement(&mut self, s: &mut Statement) {
        if let Statement::Let { name, .. } = s {
            self.var(name);
        }
        self.walk_statement(s);
    }
    fn visit_assign_target(&mut self, t: &mut AssignTarget) {
        if let AssignTarget::Binding(Binding::Variable(v)) = t {
            self.var(v);
            return;
        }
        self.walk_assign_target(t);
    }
    fn visit_expression(&mut self, e: &mut Expression) {
        if self.constants && self.written.is_some() && is_constant_literal(e) {
            *e = Expression::constant(crate::ir::Constant::Undefined);
            return;
        }
        match e {
            Expression::Value(Value::Binding(Binding::Variable(v))) => {
                self.var(v);
                return;
            }
            Expression::Value(Value::Constant(_)) if self.constants => {
                *e = Expression::constant(crate::ir::Constant::Undefined);
                return;
            }
            Expression::Function { id, env, .. } => {
                *env = None;
                if !self.fns.contains(&id.0) {
                    let n = self.own_fns.len() as u32;
                    *id = crate::ir::FunctionId(*self.own_fns.entry(id.0).or_insert(n));
                }
            }
            _ => {}
        }
        self.walk_expression(e);
    }
}

fn shapes(stmts: &[Statement]) -> Vec<String> {
    stmts
        .iter()
        .map(|s| serde_json::to_string(s).unwrap_or_default())
        .collect()
}

// The statements with every nested list flattened into the sequence, behind
// a marker naming the statement that held it.
fn leaves(stmts: &[Statement], out: &mut Vec<String>) {
    for s in stmts {
        let lists = nested_lists(s);
        if lists.is_empty() {
            out.push(serde_json::to_string(s).unwrap_or_default());
        } else {
            out.push(format!("<{}>", nested_kind(s)));
            for l in lists {
                leaves(l, out);
            }
        }
    }
}

fn nested_kind(s: &Statement) -> &'static str {
    match s {
        Statement::If { .. } => "if",
        Statement::Switch { .. } => "switch",
        Statement::TryCatch { .. } => "try",
        Statement::Block(_) => "block",
        _ => "loop",
    }
}

fn is_subsequence(short: &[String], long: &[String]) -> bool {
    let mut it = long.iter();
    short.iter().all(|s| it.any(|l| l == s))
}

// One found slice, blanked.
struct Shape {
    site: String,
    exact: Vec<String>,
    loose: Vec<String>,
    leaves: Vec<String>,
    caller_frame: bool,
    // B1c: the parameters (slot arguments, then free inputs) and how many
    // argument expressions the site passes.
    params: String,
    args: usize,
}

fn shape_of(slice: &Slice<'_>, owner: u32, fns: &BTreeSet<u32>, site: String) -> Shape {
    let exact = blank(slice, owner, fns, false);
    let mut l = Vec::new();
    leaves(&exact, &mut l);
    Shape {
        site,
        exact: shapes(&exact),
        loose: shapes(&blank(slice, owner, fns, true)),
        leaves: l,
        caller_frame: slice.caller_frame,
        params: String::new(),
        args: 0,
    }
}

// B1c: the slice with the inlined function's arguments and its result
// abstracted. Each top-level store into a creation-scope slot fills one of
// the inlined function's parameters: its value is the caller's argument,
// `@arg{slot}`, and the statements that only compute such values (feeders
// read by nothing but slot stores and other such feeders) are the caller's
// argument computation and are left out. The final statement's destination
// is `@result` (`x = R`, `obj.p = R` and `return R` alike). Constants, and
// array or object literals of constants only, are blanked: one that differs
// between copies is an argument too. Inputs are numbered as the remaining
// statements read them.
fn abstracted(
    slice: &Slice<'_>,
    owner: u32,
    fns: &BTreeSet<u32>,
) -> (Vec<Statement>, Vec<u32>, usize) {
    let kept: Vec<usize> = (0..slice.stmts.len())
        .filter(|&i| slice.roles[i] != Part::SteppedOver)
        .collect();
    let slot_of = |s: &Statement| match s {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(v)),
            ..
        } => v.slot.filter(|r| r.owner == owner).map(|r| r.slot),
        _ => None,
    };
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
        if !readers.is_empty()
            && readers
                .iter()
                .all(|j| left_out.contains(j) || slot_of(&slice.stmts[*j]).is_some())
        {
            left_out.insert(i);
        }
    }
    let last = kept.last().copied();
    let mut slots: Vec<u32> = Vec::new();
    let mut out: Vec<Statement> = Vec::new();
    for &i in &kept {
        if left_out.contains(&i) {
            continue;
        }
        let mut st = slice.stmts[i].clone();
        if let Some(slot) = slot_of(&st) {
            if let Statement::Assign { value, .. } = &mut st {
                *value = Expression::Value(Value::Binding(Binding::Variable(Var::from(
                    format!("@arg{slot}").as_str(),
                ))));
            }
            slots.push(slot);
        } else if Some(i) == last {
            let result = AssignTarget::Binding(Binding::Variable(Var::from("@result")));
            st = match st {
                Statement::Assign { value, .. } | Statement::Let { value, .. } => {
                    Statement::Assign {
                        target: result,
                        value,
                    }
                }
                Statement::Return(Some(value)) => Statement::Assign {
                    target: result,
                    value,
                },
                other => other,
            };
        }
        out.push(st);
    }
    let written: HashSet<String> = out
        .iter()
        .flat_map(writes_of)
        .filter(|k| !k.starts_with('@'))
        .collect();
    let mut b = Blank {
        owner,
        fns,
        own_fns: HashMap::new(),
        inputs: HashMap::new(),
        written: Some(written),
        locals: HashMap::new(),
        constants: true,
    };
    b.visit_statement_list(&mut out);
    slots.sort_unstable();
    slots.dedup();
    let inputs = b.inputs.len();
    (out, slots, inputs)
}

fn abstract_shape_of(slice: &Slice<'_>, owner: u32, fns: &BTreeSet<u32>, site: String) -> Shape {
    let (stmts, slots, inputs) = abstracted(slice, owner, fns);
    let mut l = Vec::new();
    leaves(&stmts, &mut l);
    let exact = shapes(&stmts);
    Shape {
        site,
        loose: exact.clone(),
        exact,
        leaves: l,
        caller_frame: slice.caller_frame,
        params: format!("slots {slots:?} + {inputs} inputs"),
        args: slots.len() + inputs,
    }
}

// Why a slice is not the model's shape.
fn mismatch(c: &Shape, m: &Shape) -> &'static str {
    if c.loose == m.loose {
        return "a constant folded in";
    }
    let (mut a, mut b) = (c.exact.clone(), m.exact.clone());
    a.sort();
    b.sort();
    if a == b {
        return "order";
    }
    let markers = |l: &[String]| l.iter().filter(|s| s.starts_with('<')).count();
    if is_subsequence(&c.leaves, &m.leaves) || is_subsequence(&m.leaves, &c.leaves) {
        if markers(&c.leaves) != markers(&m.leaves) {
            return "a dropped branch";
        }
        return "partial inlining";
    }
    "other"
}

// Classifies each helper's shapes against its model, into `out`.
fn compare_helpers(
    helpers: &BTreeMap<BTreeSet<u32>, Vec<Shape>>,
    ctx: Option<&ClosureContext>,
    label: &str,
    out: &mut MatchCensus,
) {
    let mut ranked: Vec<(&BTreeSet<u32>, &Vec<Shape>)> = helpers.iter().collect();
    ranked.sort_by_key(|(fns, copies)| (std::cmp::Reverse(copies.len()), *fns));
    let mut logged = 0;
    for (fns, copies) in ranked {
        if copies.len() < 2 {
            out.alone += copies.len();
            continue;
        }
        out.helpers_compared += 1;
        out.sites_compared += copies.len();
        let mut by_shape: HashMap<&Vec<String>, Vec<usize>> = HashMap::new();
        for (i, c) in copies.iter().enumerate() {
            by_shape.entry(&c.exact).or_default().push(i);
        }
        let mut groups: Vec<Vec<usize>> = by_shape.into_values().collect();
        groups.sort_by_key(|g| (std::cmp::Reverse(g.len()), g[0]));
        let top = &groups[0];
        let matched = if top.len() >= 2 { top.len() } else { 0 };
        out.matched += matched;
        if matched == copies.len() {
            out.helpers_all_match += 1;
        }
        let model = &copies[top[0]];
        if matched > 0 && top.iter().any(|&i| copies[i].caller_frame) {
            out.caller_frame_refused += matched;
        }
        let loose_shared = matched == 0 && {
            let mut seen: HashSet<&Vec<String>> = HashSet::new();
            copies.iter().any(|c| !seen.insert(&c.loose))
        };
        let mut why: BTreeMap<&'static str, usize> = BTreeMap::new();
        for (i, c) in copies.iter().enumerate() {
            if matched > 0 && top.contains(&i) {
                continue;
            }
            let w = if matched == 0 {
                if loose_shared {
                    out.no_two_alike_but_constants += 1;
                }
                "no two alike"
            } else {
                mismatch(c, model)
            };
            *why.entry(w).or_default() += 1;
            *out.mismatched.entry(w).or_default() += 1;
        }
        let names = || {
            fns.iter()
                .map(|f| {
                    let name = ctx
                        .and_then(|c| c.function_names.get(f))
                        .map_or("?", String::as_str);
                    format!("F{f} {name}")
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        if logged < 40 {
            logged += 1;
            log::debug!(
                target: "planb",
                "{label}   [{}]: {} slices, {matched} match ({} statements); {why:?}",
                names(),
                copies.len(),
                model.exact.len()
            );
            if matched > 0 && !model.params.is_empty() {
                let args: BTreeSet<usize> = top.iter().map(|&i| copies[i].args).collect();
                log::debug!(
                    target: "planb",
                    "{label}   [{}]: parameters {}; argument expressions per site {args:?}",
                    names(),
                    model.params
                );
            }
        }
        if matched == 0 && logged <= 40 {
            log::trace!(
                target: "planb",
                "{label}   [{}]: first two shapes\n{}\n{}",
                names(),
                copies[0].exact.join("\n"),
                copies[1].exact.join("\n")
            );
        }
        log::trace!(
            target: "planb",
            "{label}   [{}]: shapes by size {:?}",
            names(),
            groups
                .iter()
                .map(|g| g.iter().map(|&i| copies[i].site.as_str()).collect::<Vec<_>>())
                .collect::<Vec<_>>()
        );
    }
}

// B1b's comparison of the slices as they are, and B1c's of the slices with
// their arguments and result abstracted.
pub fn slice_comparison(
    all_ir: &BTreeMap<u32, Vec<Statement>>,
    ctx: &ClosureContext,
) -> (MatchCensus, MatchCensus) {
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
    let mut helpers: BTreeMap<BTreeSet<u32>, Vec<Shape>> = BTreeMap::new();
    let mut abstract_helpers: BTreeMap<BTreeSet<u32>, Vec<Shape>> = BTreeMap::new();
    let scopes_in = scopes_per_creator(&sites);
    for ((g, owner), fns) in &sites {
        let Some(body) = all_ir.get(g) else { continue };
        let on = Creations::of_site(ctx, *g, *owner, fns, body, scopes_in[&(*g, fns)]);
        if let Ok(slice) = find_slice_on(body, *owner, &on) {
            abstract_helpers
                .entry(fns.clone())
                .or_default()
                .push(abstract_shape_of(
                    &slice,
                    *owner,
                    fns,
                    format!("F{g}/{owner}"),
                ));
            helpers.entry(fns.clone()).or_default().push(shape_of(
                &slice,
                *owner,
                fns,
                format!("F{g}/{owner}"),
            ));
        }
    }
    let mut out = MatchCensus::default();
    compare_helpers(&helpers, Some(ctx), "B1b", &mut out);
    let mut abstracted_out = MatchCensus::default();
    compare_helpers(&abstract_helpers, Some(ctx), "B1c", &mut abstracted_out);
    (out, abstracted_out)
}

#[cfg(test)]
mod b1a_tests {
    use super::*;
    use crate::ir::{FunctionId, SlotRef};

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
    fn create(f: u32) -> Expression {
        Expression::Function {
            id: FunctionId(f),
            name: None,
            is_arrow: false,
            is_async: false,
            is_generator: false,
            env: Some(7),
        }
    }
    fn call(name: &str) -> Expression {
        Expression::Call {
            callee: Box::new(read(name)),
            arguments: vec![],
        }
    }

    // `before(); <slot 0> = pattern; obj = function F9; after()`: the slice
    // is the two middle statements, reading `pattern` from outside.
    #[test]
    fn a_contiguous_slice_with_one_input() {
        let fns = BTreeSet::from([9]);
        let body = vec![
            Statement::Expr(call("before")),
            assign(slot(100, 0), read("pattern")),
            assign(Var::from("obj"), create(9)),
            Statement::Expr(call("after")),
        ];
        let s = find_slice(&body, 100, &fns).unwrap();
        assert_eq!(s.stmts.len(), 2);
        assert_eq!(s.inputs, vec!["pattern".to_string()]);
        assert_eq!(s.roles, vec![Part::Direct, Part::Direct]);
        assert!(!s.caller_frame);
    }

    // `<slot 0> = pattern; other = require(7); obj = function F9`: the
    // creator's own import between the store and the creation shares nothing
    // with the slice, which has no effect of its own: stepped over.
    #[test]
    fn an_unrelated_require_is_stepped_over() {
        let fns = BTreeSet::from([9]);
        let body = vec![
            assign(slot(100, 0), read("pattern")),
            assign(Var::from("other"), call("require")),
            assign(Var::from("obj"), create(9)),
        ];
        let s = find_slice(&body, 100, &fns).unwrap();
        assert_eq!(s.roles, vec![Part::Direct, Part::SteppedOver, Part::Direct]);
        assert_eq!(s.inputs, vec!["pattern".to_string()]);
    }

    // `<slot 0> = pattern; pattern = next(); obj = function F9`: the
    // statement between writes the slice's input: left.
    #[test]
    fn a_statement_writing_a_slice_input_is_refused() {
        let fns = BTreeSet::from([9]);
        let body = vec![
            assign(slot(100, 0), read("pattern")),
            assign(Var::from("pattern"), call("next")),
            assign(Var::from("obj"), create(9)),
        ];
        assert_eq!(
            find_slice(&body, 100, &fns).unwrap_err(),
            "a statement between writes what the slice uses"
        );
    }

    // `t = make(); other = log(); <slot 2> = again(); obj = function F9`:
    // the slice calls on both sides of the unrelated call, which cannot be
    // moved out without reordering them.
    #[test]
    fn an_effect_between_effects_of_the_slice_is_refused() {
        let fns = BTreeSet::from([9]);
        let body = vec![
            assign(slot(100, 1), read("x")),
            assign(Var::from("t"), call("make")),
            assign(Var::from("other"), call("log")),
            assign(slot(100, 0), read("t")),
            assign(slot(100, 2), call("again")),
            assign(Var::from("obj"), create(9)),
        ];
        assert_eq!(
            find_slice(&body, 100, &fns).unwrap_err(),
            "a statement between orders an effect against the slice's"
        );
    }

    // `other = log()` before the slice's only call: moved out, it still runs
    // before it. Stepped over.
    #[test]
    fn an_effect_before_all_the_slices_is_stepped_over() {
        let fns = BTreeSet::from([9]);
        let body = vec![
            assign(slot(100, 1), read("x")),
            assign(Var::from("other"), call("log")),
            assign(Var::from("t"), call("make")),
            assign(slot(100, 0), read("t")),
            assign(Var::from("obj"), create(9)),
        ];
        let s = find_slice(&body, 100, &fns).unwrap();
        assert_eq!(s.roles[1], Part::SteppedOver);
    }

    // `t = make()` feeds the slot, and the creator reads `t` again after the
    // stretch: an output a call would not give back.
    #[test]
    fn an_output_read_after_the_stretch_is_refused() {
        let fns = BTreeSet::from([9]);
        let body = vec![
            assign(slot(100, 1), read("x")),
            assign(Var::from("t"), call("make")),
            assign(slot(100, 0), read("t")),
            assign(Var::from("obj"), create(9)),
            Statement::Expr(Expression::Call {
                callee: Box::new(read("use")),
                arguments: vec![read("t")],
            }),
        ];
        assert_eq!(
            find_slice(&body, 100, &fns).unwrap_err(),
            "the copy has an output besides its result"
        );
    }

    // In a loop, `use(t)` before the copy reads what the last turn's copy
    // wrote into `t`: an output.
    #[test]
    fn a_read_before_the_copy_in_its_loop_is_an_output() {
        let fns = BTreeSet::from([9]);
        let body = vec![Statement::While {
            condition: read("more"),
            body: vec![
                Statement::Expr(Expression::Call {
                    callee: Box::new(read("use")),
                    arguments: vec![read("t")],
                }),
                assign(slot(100, 1), read("x")),
                assign(Var::from("t"), call("make")),
                assign(slot(100, 0), read("t")),
                assign(Var::from("obj"), create(9)),
            ],
        }];
        assert_eq!(
            find_slice(&body, 100, &fns).unwrap_err(),
            "the copy has an output besides its result"
        );
    }

    // The creator reading `obj`, the variable the slice's last statement
    // assigns, is reading the result.
    #[test]
    fn reading_the_result_is_allowed() {
        let fns = BTreeSet::from([9]);
        let body = vec![
            assign(slot(100, 0), read("x")),
            assign(Var::from("obj"), create(9)),
            Statement::Expr(Expression::Call {
                callee: Box::new(read("use")),
                arguments: vec![read("obj")],
            }),
        ];
        assert!(find_slice(&body, 100, &fns).is_ok());
    }

    // `<slot 0> = a; a = function F9`: the input `a` is written inside.
    #[test]
    fn an_input_written_inside_is_left() {
        let fns = BTreeSet::from([9]);
        let body = vec![
            assign(slot(100, 0), read("a")),
            assign(Var::from("a"), create(9)),
        ];
        assert_eq!(
            find_slice(&body, 100, &fns).unwrap_err(),
            "an input is written inside"
        );
    }

    // `<slot 0> = x; t = make(); <slot 1> = t; obj = function F9`: `t = make()`
    // touches nothing of the scope but feeds it, so it is part of the slice,
    // and `t` is no input.
    #[test]
    fn a_statement_feeding_the_slice_is_part_of_it() {
        let fns = BTreeSet::from([9]);
        let body = vec![
            assign(slot(100, 0), read("x")),
            assign(Var::from("t"), call("make")),
            assign(slot(100, 1), read("t")),
            assign(Var::from("obj"), create(9)),
        ];
        let s = find_slice(&body, 100, &fns).unwrap();
        assert_eq!(s.stmts.len(), 4);
        assert_eq!(
            s.roles,
            vec![Part::Direct, Part::Feeding, Part::Direct, Part::Direct]
        );
        assert_eq!(s.inputs, vec!["x".to_string(), "make".to_string()]);
    }

    // `obj = {}; obj.p = null; <slot 0> = obj; f = function F9`: the member
    // store changes what the slot is given, so it is part of the slice.
    #[test]
    fn a_store_into_an_object_the_slice_reads_is_part_of_it() {
        let fns = BTreeSet::from([9]);
        let body = vec![
            assign(slot(100, 1), read("y")),
            assign(Var::from("obj"), call("make")),
            Statement::Assign {
                target: AssignTarget::Member {
                    object: read("obj"),
                    property: "p".into(),
                    own: false,
                },
                value: read("z"),
            },
            assign(slot(100, 0), read("obj")),
            assign(Var::from("f"), create(9)),
        ];
        let s = find_slice(&body, 100, &fns).unwrap();
        assert_eq!(
            s.roles,
            vec![
                Part::Direct,
                Part::Feeding,
                Part::Feeding,
                Part::Direct,
                Part::Direct
            ]
        );
    }
}

#[cfg(test)]
mod b1b_tests {
    use super::*;
    use crate::ir::{Constant, FunctionId, SlotRef};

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
    fn call(name: &str, args: Vec<Expression>) -> Expression {
        Expression::Call {
            callee: Box::new(read(name)),
            arguments: args,
        }
    }
    fn shape(body: &[Statement], owner: u32) -> Shape {
        let fns = BTreeSet::from([9]);
        let slice = find_slice(body, owner, &fns).unwrap();
        shape_of(&slice, owner, &fns, format!("{owner}"))
    }
    // The class of `b` against the model `a` (with a second copy of `a` so
    // `a`'s shape is shared by two).
    fn classify(a: &[Statement], b: &[Statement]) -> MatchCensus {
        let mut helpers = BTreeMap::new();
        helpers.insert(
            BTreeSet::from([9]),
            vec![shape(a, 100), shape(a, 100), shape(b, 100)],
        );
        let mut out = MatchCensus::default();
        compare_helpers(&helpers, None, "B1b", &mut out);
        out
    }

    // `<slot 0> = pattern; t = wrap(pattern); <slot 1> = t; obj = function F9`
    // in two creators, under other names and envs: one shape.
    #[test]
    fn slices_differing_only_in_names_match() {
        let copy = |owner: u32, input: &str, local: &str, result: &str, env: u32| {
            vec![
                assign(slot(owner, 0), read(input)),
                assign(Var::from(local), call("wrap", vec![read(input)])),
                assign(slot(owner, 1), read(local)),
                assign(Var::from(result), create(9, env)),
            ]
        };
        let a = shape(&copy(100, "pattern", "t", "obj", 3), 100);
        let b = shape(&copy(200, "arg0", "tmp", "fn2", 8), 200);
        assert_eq!(a.exact, b.exact);
        let mut helpers = BTreeMap::new();
        helpers.insert(BTreeSet::from([9]), vec![a, b]);
        let mut out = MatchCensus::default();
        compare_helpers(&helpers, None, "B1b", &mut out);
        assert_eq!(out.matched, 2);
        assert_eq!(out.matched_share(), 1.0);
    }

    // `<slot 0> = function F21` (the caller's callback, its own compiled
    // function) where the other copy has `function F22`: one shape.
    #[test]
    fn a_sites_own_callback_is_numbered_like_an_input() {
        let copy = |cb: u32| {
            vec![
                assign(slot(100, 0), create(cb, 3)),
                assign(Var::from("obj"), create(9, 3)),
            ]
        };
        assert_eq!(shape(&copy(21), 100).exact, shape(&copy(22), 100).exact);
    }

    // One creator inlined the helper twice, on envs 3 and 4: the slice of
    // the env-3 scope ends at its own creation.
    #[test]
    fn a_second_copy_in_the_creator_is_not_in_the_first_slice() {
        let fns = BTreeSet::from([9]);
        let body = vec![
            assign(slot(100, 0), read("x")),
            assign(Var::from("a"), create(9, 3)),
            assign(slot(200, 0), read("y")),
            assign(Var::from("b"), create(9, 4)),
        ];
        let on = Creations {
            fns: &fns,
            envs: Some(HashSet::from([Some(3)])),
            stored: None,
        };
        let slice = find_slice_on(&body, 100, &on).unwrap();
        assert_eq!(slice.stmts.len(), 2);
    }

    // `<slot 1> = 2` where the model stores `<slot 1> = 1`.
    #[test]
    fn a_constant_difference_is_a_constant_folded_in() {
        let copy = |k: i32| {
            vec![
                assign(slot(100, 0), read("x")),
                assign(
                    slot(100, 1),
                    Expression::Value(Value::Constant(Constant::Integer(k))),
                ),
                assign(Var::from("obj"), create(9, 3)),
            ]
        };
        let out = classify(&copy(1), &copy(2));
        assert_eq!(out.matched, 2);
        assert_eq!(out.mismatched.get("a constant folded in"), Some(&1));
    }

    // The two slot stores the other way round.
    #[test]
    fn a_reordered_pair_is_order() {
        let a = vec![
            assign(slot(100, 0), read("x")),
            assign(slot(100, 1), read("x")),
            assign(Var::from("obj"), create(9, 3)),
        ];
        let b = vec![
            assign(slot(100, 1), read("x")),
            assign(slot(100, 0), read("x")),
            assign(Var::from("obj"), create(9, 3)),
        ];
        let out = classify(&a, &b);
        assert_eq!(out.mismatched.get("order"), Some(&1));
    }
}

#[cfg(test)]
mod b1c_tests {
    use super::*;
    use crate::ir::{Constant, FunctionId, ObjectProperty, PropertyKey, SlotRef};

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
    fn create(f: u32) -> Expression {
        Expression::Function {
            id: FunctionId(f),
            name: None,
            is_arrow: false,
            is_async: false,
            is_generator: false,
            env: Some(3),
        }
    }
    fn call(name: &str, args: Vec<Expression>) -> Expression {
        Expression::Call {
            callee: Box::new(read(name)),
            arguments: args,
        }
    }
    fn abs(body: &[Statement]) -> Shape {
        let fns = BTreeSet::from([9]);
        let slice = find_slice(body, 100, &fns).unwrap();
        abstract_shape_of(&slice, 100, &fns, String::new())
    }
    fn compare(a: Shape, b: Shape) -> MatchCensus {
        let mut helpers = BTreeMap::new();
        helpers.insert(BTreeSet::from([9]), vec![a, b]);
        let mut out = MatchCensus::default();
        compare_helpers(&helpers, None, "B1c", &mut out);
        out
    }

    // `t = make(x); <slot 0> = t; obj = function F9` and `<slot 0> = y; obj =
    // function F9`: the argument is computed at one site and read at the other.
    #[test]
    fn an_argument_computed_differently_matches() {
        let a = vec![
            assign(Var::from("t"), call("make", vec![read("x")])),
            assign(slot(100, 0), read("t")),
            assign(Var::from("obj"), create(9)),
        ];
        let b = vec![
            assign(slot(100, 0), read("y")),
            assign(Var::from("obj"), create(9)),
        ];
        let (sa, sb) = (abs(&a), abs(&b));
        assert_eq!(sa.exact, sb.exact);
        assert_eq!(compare(sa, sb).matched, 2);
    }

    // `obj = { k: 1, f: function F9 }` against `{ k: 2, … }`: the constant
    // is an argument.
    #[test]
    fn a_differing_constant_is_an_argument() {
        let copy = |k: i32| {
            vec![
                assign(slot(100, 0), read("x")),
                assign(
                    Var::from("obj"),
                    Expression::Object {
                        properties: vec![
                            ObjectProperty {
                                key: PropertyKey::Ident("k".into()),
                                value: Expression::Value(Value::Constant(Constant::Integer(k))),
                            },
                            ObjectProperty {
                                key: PropertyKey::Ident("f".into()),
                                value: create(9),
                            },
                        ],
                    },
                ),
            ]
        };
        assert_eq!(abs(&copy(1)).exact, abs(&copy(2)).exact);
    }

    // `obj = function F9` against `holder.p = function F9`: the result goes
    // elsewhere, the copy is the same.
    #[test]
    fn a_result_stored_into_a_member_matches_one_in_a_local() {
        let a = vec![
            assign(slot(100, 0), read("x")),
            assign(Var::from("obj"), create(9)),
        ];
        let b = vec![
            assign(slot(100, 0), read("x")),
            Statement::Assign {
                target: AssignTarget::Member {
                    object: read("holder"),
                    property: "p".into(),
                    own: false,
                },
                value: create(9),
            },
        ];
        assert_eq!(abs(&a).exact, abs(&b).exact);
    }

    // Two copies storing `this` into the slot match, and B1c refuses them.
    #[test]
    fn a_slice_reading_this_is_refused() {
        let copy = || {
            vec![
                assign(slot(100, 0), Expression::Value(Value::This)),
                assign(Var::from("obj"), create(9)),
            ]
        };
        let out = compare(abs(&copy()), abs(&copy()));
        assert_eq!(out.matched, 2);
        assert_eq!(out.caller_frame_refused, 2);
    }
}
