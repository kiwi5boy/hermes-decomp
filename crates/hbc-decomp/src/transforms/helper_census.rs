// SC2a (SELF_CREATING_SHARED_PLAN.md): the census for rebuilding a helper
// hermesc inlined into a function it creates.
//
// A shared function that creates itself (d3-ease's `amplitude`, created by
// `custom`, which hermesc inlined into `amplitude`) cannot be given one copy
// per creation site: each inner creation reads a block its creator built, and a
// copy declared for it declares that block again. The exact form is the
// source's: the deleted helper, called at each site. Before building it, this
// counts, per family, the stretch of each creator's body that touches the
// creation block's slots, and whether the stretches agree once locals, slot
// owners and constants are blanked: if they do not, no body generalises them.
// Log only (`helper_census` trace); the IR is not changed.

use crate::analysis::ClosureContext;
use crate::ir::{AssignTarget, Binding, Expression, MutVisitor, Statement, Value, Var, Visitor};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Default)]
pub struct HelperCensus {
    pub families: usize,
    pub sites: usize,
    // Families whose sites all have one shape, and those whose shape agrees
    // once constants are blanked too.
    pub agree: usize,
    pub agree_but_constants: usize,
    pub no_region: usize,
}

// The functions that create themselves: created by themselves, or by a
// function they create (a mutual pair inlining one helper).
fn self_creating(ctx: &ClosureContext) -> BTreeSet<u32> {
    ctx.shared_creations
        .iter()
        .filter(|(g, creators)| {
            creators.keys().any(|c| {
                c == *g
                    || ctx
                        .shared_creations
                        .get(c)
                        .is_some_and(|cr| cr.contains_key(g))
            })
        })
        .map(|(g, _)| *g)
        .collect()
}

// Whether `s` names a slot of scope `owner`, anywhere inside it (nested
// function bodies are their own IR and are not walked).
pub(crate) fn touches(s: &Statement, owner: u32) -> bool {
    struct T(u32, bool);
    impl<'a> Visitor<'a> for T {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                self.1 |= v.slot.is_some_and(|r| r.owner == self.0);
            }
            self.walk_expression(e);
        }
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                self.1 |= v.slot.is_some_and(|r| r.owner == self.0);
            }
            self.walk_assign_target(t);
        }
        fn visit_statement(&mut self, s: &'a Statement) {
            if let Statement::Let { name, .. } = s {
                self.1 |= name.slot.is_some_and(|r| r.owner == self.0);
            }
            self.walk_statement(s);
        }
    }
    let mut t = T(owner, false);
    t.visit_statement(s);
    t.1
}

// The innermost statement list holding every statement that touches
// `owner`, and the stretch of it from the first to the last.
fn region(list: &[Statement], owner: u32) -> Option<Vec<Statement>> {
    let hits: Vec<usize> = (0..list.len())
        .filter(|&i| touches(&list[i], owner))
        .collect();
    let (&first, &last) = (hits.first()?, hits.last()?);
    if first == last {
        // One statement: the region may sit inside it.
        let inner = nested_lists(&list[first])
            .into_iter()
            .find_map(|l| region(l, owner));
        if inner.is_some() {
            return inner;
        }
    }
    Some(list[first..=last].to_vec())
}

pub(crate) fn nested_lists(s: &Statement) -> Vec<&[Statement]> {
    match s {
        Statement::If {
            then_body,
            else_body,
            ..
        } => vec![then_body, else_body],
        Statement::While { body, .. }
        | Statement::DoWhile { body, .. }
        | Statement::ForIn { body, .. }
        | Statement::ForOf { body, .. } => vec![body],
        Statement::For { body, .. } => vec![body],
        Statement::Block(b) => vec![b],
        Statement::Switch { cases, default, .. } => cases
            .iter()
            .map(|(_, b)| b.as_slice())
            .chain(default.as_deref())
            .collect(),
        Statement::TryCatch {
            try_body,
            catch_body,
            finally_body,
            ..
        } => vec![try_body, catch_body, finally_body],
        _ => vec![],
    }
}

// The region with locals numbered in order of appearance, slot owners and
// function ids blanked, and (with `constants`) every constant blanked too.
fn shape(region: &[Statement], constants: bool) -> String {
    struct B {
        names: BTreeMap<String, String>,
        constants: bool,
    }
    impl B {
        fn var(&mut self, v: &mut Var) {
            let n = self.names.len();
            let name = self
                .names
                .entry(v.name.clone())
                .or_insert_with(|| format!("v{n}"))
                .clone();
            let slot = v.slot.map(|mut r| {
                r.owner = 0;
                r
            });
            *v = Var::from(name.as_str());
            v.slot = slot;
        }
    }
    impl MutVisitor for B {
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
                    *id = crate::ir::FunctionId(0);
                    *env = None;
                }
                _ => {}
            }
            self.walk_expression(e);
        }
    }
    let mut r = region.to_vec();
    let mut b = B {
        names: BTreeMap::new(),
        constants,
    };
    b.visit_statement_list(&mut r);
    serde_json::to_string(&r).unwrap_or_default()
}

// Whether the sites of shared function `g` cut the same stretch (SC2a's
// verdict): "one shape", "one shape but constants", "shapes differ", or "a
// site has no region"; with the shapes, by the sites holding each.
pub(crate) fn family_verdict(
    all_ir: &BTreeMap<u32, Vec<Statement>>,
    ctx: &ClosureContext,
    g: u32,
) -> (&'static str, usize, BTreeMap<String, Vec<String>>) {
    let mut shapes: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut loose: BTreeSet<String> = BTreeSet::new();
    let mut missing = 0;
    let mut sites = 0;
    for (&creator, scopes) in ctx.shared_creations.get(&g).into_iter().flatten() {
        for &r in scopes {
            sites += 1;
            let (Some(owner), Some(body)) = (ctx.known_scope_id(r), all_ir.get(&creator)) else {
                missing += 1;
                continue;
            };
            let Some(reg) = region(body, owner) else {
                missing += 1;
                continue;
            };
            log::trace!(
                target: "helper_census",
                "F{g} site F{creator} {r:?}: {} statements\n{}",
                reg.len(),
                crate::pipeline::stage_dump::render(&reg)
            );
            shapes
                .entry(shape(&reg, false))
                .or_default()
                .push(format!("F{creator}{r:?}"));
            loose.insert(shape(&reg, true));
        }
    }
    let verdict = if missing > 0 || sites == 0 {
        "a site has no region"
    } else if shapes.len() == 1 {
        "one shape"
    } else if loose.len() == 1 {
        "one shape but constants"
    } else {
        "shapes differ"
    };
    (verdict, sites, shapes)
}

pub fn self_creating_census(
    all_ir: &BTreeMap<u32, Vec<Statement>>,
    ctx: &ClosureContext,
) -> HelperCensus {
    let mut out = HelperCensus::default();
    for g in self_creating(ctx) {
        out.families += 1;
        let (verdict, sites, shapes) = family_verdict(all_ir, ctx, g);
        out.sites += sites;
        match verdict {
            "a site has no region" => out.no_region += 1,
            "one shape" => out.agree += 1,
            "one shape but constants" => out.agree_but_constants += 1,
            _ => {}
        }
        log::trace!(
            target: "helper_census",
            "SC2a F{g}: {verdict}; {} shapes over {:?}",
            shapes.len(),
            shapes.values().collect::<Vec<_>>()
        );
    }
    out
}
