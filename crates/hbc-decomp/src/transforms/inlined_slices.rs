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
    touches(s, owner) || creates_any(s, fns)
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
fn body_is_stretch(body: &[Statement], stretch: &[Statement]) -> bool {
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
