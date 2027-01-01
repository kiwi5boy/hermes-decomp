// Where the scope graph's word goes into the closure context (V98_ENV_PLAN.md
// E4): the parents it resolves, for functions and block environments, and the
// level of every load and store whose scope it places somewhere the builder's
// level does not reach.
//
// In order: the parents the graph has (`graph_parents`), the functions created on several
// scopes (`share_creations`, `leave_self_creators`), those that go where their creator
// goes (`followers`), each access (`accesses`), and what follows from all of it.

mod accesses;
mod chains;
mod followers;

use super::ir_gen::FunctionEnv;
use crate::analysis::closure::context::ScopeRef;
use crate::analysis::closure::scope_graph::{Scope, ScopeGraph};
use crate::analysis::ClosureContext;
use crate::ir::env_values::Env;
use crate::ir::EnvPlan;
use accesses::plan_accesses;
use chains::Chains;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

// Each function's environments, by function.
type EnvOf<'a> = &'a [(u32, FunctionEnv)];
pub(super) type Census = BTreeMap<String, u32>;
// The scopes a shared function is created on, by the function creating it there.
type Creators = BTreeMap<u32, BTreeSet<ScopeRef>>;

fn count(census: &mut Census, what: &str) {
    *census.entry(what.to_string()).or_default() += 1;
}

// The scope one level above `at`.
fn above(
    parents: &BTreeMap<u32, ScopeRef>,
    blocks: &BTreeMap<(u32, u32), ScopeRef>,
    at: ScopeRef,
) -> Option<ScopeRef> {
    match at {
        (g, None) => parents.get(&g).copied(),
        (g, Some(site)) => blocks.get(&(g, site)).copied(),
    }
}

// The level of each environment a function creates past its own, by (function, site).
struct Sites(HashMap<(u32, u32), u32>);

impl Sites {
    fn level(&self, f: u32, site: u32) -> Option<u32> {
        self.0.get(&(f, site)).copied()
    }

    // `s` as the closure context names it: a created scope the builder saw is the
    // context's block at that site.
    fn scope_ref(&self, s: Scope) -> Option<ScopeRef> {
        match s {
            Scope::Fn(g) => Some((g, None)),
            Scope::Created(g, site) => self.0.contains_key(&(g, site)).then_some((g, Some(site))),
        }
    }

    fn resolve(&self, graph: &ScopeGraph, f: u32, env: &Env) -> Option<ScopeRef> {
        graph.resolve(f, env).and_then(|s| self.scope_ref(s))
    }
}

// The chain the levels are counted on: the graph's single answers,
// and for a shared function its first creation scope (S3.4). It is the
// plan's alone (IDENTITY_PLAN.md A2d): `ctx.scope_parents` keeps only the
// graph's answers, so `parent_function` is the tree the creations make, not
// a representative's, and every access through a shared function is
// placed by the scope it records, not by a walk up that representative.
struct Installed {
    parents: BTreeMap<u32, ScopeRef>,
    // The functions whose parent is not the graph's own answer.
    functions: Vec<u32>,
}

impl Installed {
    fn install(&mut self, f: u32, at: ScopeRef) {
        self.parents.insert(f, at);
        self.functions.push(f);
    }
}

// Fills the context's side of the plan. Returns the census, and the scope each planned
// access should reach once the parents are in (`verify_env_plans`).
pub(super) fn plan_env_levels(
    ctx: &mut ClosureContext,
    graph: &ScopeGraph,
    env: EnvOf,
) -> (Census, ExpectedScopes, AccessScopes) {
    let sites = Sites(
        env.iter()
            .flat_map(|(f, e)| e.sites.iter().map(move |&(site, l)| ((*f, site), l)))
            .collect(),
    );
    ctx.site_levels
        .extend(sites.0.iter().map(|(&key, &level)| (key, level)));
    let mut census = Census::new();
    graph_parents(ctx, graph, &sites, &mut census);
    let mut chain = share_creations(ctx, graph, env, &sites, &mut census);
    leave_self_creators(ctx, &mut chain, &mut census);
    let built_on = followers::levels_built_on(ctx, graph, env);
    let follows =
        followers::place_with_creators(ctx, graph, env, &sites, &mut chain, &built_on, &mut census);
    for g in &chain.functions {
        if let Some(&r) = chain.parents.get(g) {
            ctx.shared_parents.insert(*g, r);
        }
    }

    let on = Chains {
        shared: &ctx.shared_creations,
        parents: &chain.parents,
        blocks: &ctx.block_parents,
        follows: &follows,
        built_on: &built_on,
    };
    let planned = plan_accesses(ctx, graph, env, &sites, on, &mut census);
    ctx.env_plans.extend(planned.plans);
    ctx.shared_uppers = planned.uppers;
    ctx.guessed.extend(planned.guessed);
    ctx.unplaced_closures.extend(planned.unplaced_closures);
    ctx.off_chain_blocks.extend(planned.off_chain_blocks);
    ctx.closure_reached.extend(planned.closure_reached);
    ctx.off_chain_reads.extend(planned.off_chain_reads);

    ctx.scope_sizes = env
        .iter()
        .flat_map(|(g, e)| e.facts.sizes.iter().map(|&(site, n)| ((*g, site), n)))
        .collect();
    ctx.fresh_slots = env
        .iter()
        .flat_map(|(f, e)| e.facts.fresh_slots.iter().map(|&slot| (*f, slot)))
        .collect();
    (ctx.never_stored, ctx.unfilled) = never_stored(env, graph, &planned.scopes, &sites, ctx);
    changing_slots(ctx, graph, env, &sites);
    ctx.made_under_shared = follows.keys().copied().collect();
    made_under_shared(ctx, env, &chain.parents);
    drop_parking_stores(ctx, graph, env, &planned.parked_reads, &mut census);

    let (creation, parked) = graph.conflicts();
    census.insert("functions planned".to_string(), ctx.env_plans.len() as u32);
    census.insert("conflicts: functions".to_string(), creation as u32);
    census.insert("conflicts: slots".to_string(), parked as u32);
    (census, planned.expected, planned.scopes)
}

// The parents the graph has one answer for, of functions and of blocks.
fn graph_parents(ctx: &mut ClosureContext, graph: &ScopeGraph, sites: &Sites, census: &mut Census) {
    for f in graph.functions_created() {
        if let Some(r) = graph.creation(f).and_then(|s| sites.scope_ref(s)) {
            if r != (f, None) {
                ctx.scope_parents.insert(f, r);
                count(census, "parents: functions");
            }
        }
    }
    for &(g, site) in sites.0.keys() {
        let parent = graph.parent(Scope::Created(g, site));
        if let Some(r) = parent.and_then(|s| sites.scope_ref(s)) {
            if r != (g, Some(site)) {
                ctx.block_parents.insert((g, site), r);
                count(census, "parents: blocks");
            }
        }
    }
}

// S3.3: a function created with several scopes, by the function whose
// body creates it and every scope it creates it on there. Each creator
// renders the one body, so each scope needs its own reading of the body's
// slots: several creators each on one scope, or one creator on several
// (copies of an inlined factory).
fn share_creations(
    ctx: &mut ClosureContext,
    graph: &ScopeGraph,
    env: EnvOf,
    sites: &Sites,
    census: &mut Census,
) -> Installed {
    let mut creations_of: HashMap<u32, Vec<(u32, &Env)>> = HashMap::new();
    for (g, e) in env {
        for (child, through) in &e.facts.closures {
            if graph.creations(*child).is_some() {
                creations_of.entry(*child).or_default().push((*g, through));
            }
        }
    }
    // The scope graph leaves out a function's creations of itself (its chain
    // would run through its own scope): one created once outside and again by
    // itself still has two creation scopes (INLINED_HELPERS_PLAN.md B3a:
    // `arrayChainable` inlined into its own `optional`).
    creations_of.retain(|f, made| {
        graph.creations(*f).is_some_and(|set| set.len() > 1) || made.iter().any(|(g, _)| g == f)
    });
    let mut chain = Installed {
        parents: ctx.scope_parents.clone(),
        functions: Vec::new(),
    };
    for (f, made) in creations_of {
        let mut by_creator = Creators::new();
        let mut unresolved = false;
        for (g, through) in made {
            match sites.resolve(graph, g, through) {
                Some(r) => {
                    by_creator.entry(g).or_default().insert(r);
                }
                None => {
                    log::trace!(target: "slots", "S3.3 F{f} in F{g}: {through:?} unresolved");
                    unresolved = true
                }
            }
        }
        let scopes: usize = by_creator.values().map(|s| s.len()).sum();
        log::trace!(target: "slots", "S3.3 F{f}: creators {by_creator:?}");
        if unresolved || scopes < 2 {
            count(census, "shared: a creation scope unresolved");
            continue;
        }
        if by_creator.values().any(|s| s.len() > 1) {
            count(census, "shared: functions with copies in one creator");
        }
        // S3.4: the chain needs one parent for the function; take its first
        // creation scope. The body is named against that scope, and every
        // other creation scope reads a copy renamed onto its own slots, so a
        // read two levels down through the function lands on a slot the copy
        // renames, not past the function into whatever `add_child` linked.
        if let Some(&first) = by_creator.values().next().and_then(|s| s.iter().next()) {
            if !chain.parents.contains_key(&f) {
                chain.install(f, first);
            }
        }
        ctx.shared_creations.insert(f, by_creator);
        count(census, "shared: functions");
    }
    chain
}

// A shared function one of whose creators is itself or sits below it
// (ts-pattern's `optional`, whose inlined helper creates it again): it is
// declared once per creator, not copied, so a single parent would read one
// creator's scope from every declaration. It keeps no parent, and its reads the
// level model's answer.
fn leave_self_creators(ctx: &ClosureContext, chain: &mut Installed, census: &mut Census) {
    let creates_itself = |g: u32| {
        ctx.shared_creations[&g].keys().any(|&c| {
            let mut cur: ScopeRef = (c, None);
            for _ in 0..64 {
                if cur == (g, None) {
                    return true;
                }
                match above(&chain.parents, &ctx.block_parents, cur) {
                    Some(next) => cur = next,
                    None => return false,
                }
            }
            false
        })
    };
    let selfish: Vec<u32> = chain
        .functions
        .iter()
        .copied()
        .filter(|g| creates_itself(*g))
        .collect();
    for &g in &selfish {
        chain.parents.remove(&g);
        count(census, "shared: functions that create themselves");
        let class = self_creation(ctx, g);
        count(census, &format!("shared, creates itself: {class}"));
    }
}

// SC0 (SELF_CREATING_SHARED_PLAN.md): a function that creates itself by its creators
// outside itself (not itself, nor below it): (a) one, on several scopes,
// copies; (b) several; (c) one, on one scope, plain recursion through an
// inlined helper; (d) none. Listed under `trace` with its scopes and
// the parent of each, so SC1's condition can be read off real cases.
fn self_creation(ctx: &ClosureContext, g: u32) -> &'static str {
    let below_itself = |c: u32| -> bool {
        let mut cur: ScopeRef = (c, None);
        for _ in 0..64 {
            if cur.0 == g {
                return true;
            }
            let block = cur.1.map(|site| (cur.0, site));
            match ctx
                .scope_parents
                .get(&cur.0)
                .or_else(|| ctx.block_parents.get(&block?))
            {
                Some(next) => cur = *next,
                None => return false,
            }
        }
        false
    };
    // A creator in the same recursion is inner too: one `g` creates
    // (mutually recursive helpers created by each other and by one outside
    // function).
    let (inner, outside): (Vec<_>, Vec<_>) = ctx.shared_creations[&g].iter().partition(|(c, _)| {
        below_itself(**c)
            || ctx
                .shared_creations
                .get(*c)
                .is_some_and(|cr| cr.contains_key(&g))
    });
    let class = match outside.as_slice() {
        [] => "d: no outside creator",
        [(_, s)] if s.len() == 1 => "c: one outside scope",
        [_] => "a: one outside creator, several scopes",
        _ => "b: several outside creators",
    };
    let show = |v: &[(&u32, &BTreeSet<ScopeRef>)]| -> String {
        v.iter()
            .map(|(c, ss)| {
                let ss: Vec<String> = ss
                    .iter()
                    .map(|s| {
                        let parent = above(&ctx.scope_parents, &ctx.block_parents, *s);
                        format!("{s:?}^{parent:?}")
                    })
                    .collect();
                format!("F{c}: {}", ss.join(" "))
            })
            .collect::<Vec<_>>()
            .join("; ")
    };
    log::trace!(
        target: "slots",
        "SC0 F{g} {class}: outside [{}] inner [{}]",
        show(&outside),
        show(&inner)
    );
    class
}

// The slots a function other than their own stores into, and who reads them.
fn changing_slots(ctx: &mut ClosureContext, graph: &ScopeGraph, env: EnvOf, sites: &Sites) {
    ctx.changing_slots.clear();
    for (f, e) in env {
        for (_, through, slot, _) in e.facts.accesses.iter().filter(|(.., store)| *store) {
            if let Some(r) = sites.resolve(graph, *f, through).filter(|r| r.0 != *f) {
                ctx.changing_slots.entry((r, *slot)).or_default().insert(*f);
            }
        }
    }
    ctx.changing_seen.clear();
    for (f, e) in env {
        for (_, through, slot, _) in &e.facts.accesses {
            let at = sites.resolve(graph, *f, through);
            let Some((r, by)) = at.and_then(|r| Some((r, ctx.changing_slots.get(&(r, *slot))?)))
            else {
                continue;
            };
            let others = by.iter().any(|g| g != f);
            *ctx.changing_seen
                .entry(*f)
                .or_default()
                .entry((r.0 == *f, *slot))
                .or_default() |= others;
        }
    }
}

// Adds the functions made inside a shared one on a scope above it that its creators do
// not have one each of.
fn made_under_shared(ctx: &mut ClosureContext, env: EnvOf, parents: &BTreeMap<u32, ScopeRef>) {
    for (g, e) in env {
        for (child, _) in &e.facts.closures {
            let Some(&at) = parents.get(child) else {
                continue;
            };
            let on = at.0;
            let mut cur = *g;
            for _ in 0..64 {
                if cur == on {
                    break;
                }
                // A scope every creator reaches is one variable: a single
                // declaration there serves them all.
                let own = ctx.shared_creations.get(&cur);
                let above = ctx.shared_uppers.get(&cur);
                if own.is_some_and(|c| c.values().any(|s| s.contains(&at)))
                    || above.is_some_and(|u| u.values().any(|t| t.values().any(|s| *s == at)))
                {
                    ctx.made_under_shared.insert(*child);
                    break;
                }
                let Some(&(up, _)) = parents.get(&cur) else {
                    break;
                };
                cur = up;
            }
        }
    }
}

// Each parking store, by whether the reads through what it parks
// resolved. One whose reads all resolved, or that nobody reads, is
// dropped from the output (S3.1); the parked scope must be the graph's
// one answer for that slot, or another creator's reads could need it.
fn drop_parking_stores(
    ctx: &mut ClosureContext,
    graph: &ScopeGraph,
    env: EnvOf,
    parked_reads: &HashMap<(Scope, u32), (u32, u32)>,
    census: &mut Census,
) {
    let mut drops: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
    for (f, e) in env {
        for ((through, slot, _), at) in e.facts.parked.iter().zip(&e.facts.parked_at) {
            let scope = graph.resolve(*f, through);
            let (class, drop) = match scope.and_then(|s| parked_reads.get(&(s, *slot))) {
                None if scope.is_some() => ("parking: store, never read", true),
                None => ("parking: store, slot unresolved", false),
                Some(&(_, 0)) => ("parking: store, every read resolved", true),
                Some(_) => ("parking: store, a read unresolved", false),
            };
            count(census, class);
            if drop {
                drops.entry(*f).or_default().insert(*at);
            }
        }
    }
    // A plan that only drops stores moves no level: the function is rebuilt
    // unshifted (shift 0) and keeps its environment offset, so the shift
    // after the build (`shift_env_levels`) applies to it exactly as to a
    // function built without a plan, and dropping the stores is the only
    // difference between the two builds.
    let mut drop_only: HashSet<u32> = HashSet::new();
    for (f, set) in drops {
        let plan = ctx.env_plans.entry(f).or_insert_with(|| {
            drop_only.insert(f);
            EnvPlan {
                levels: BTreeMap::new(),
                shift: 0,
                drop_stores: Default::default(),
            }
        });
        plan.drop_stores = set;
    }
    for f in ctx.env_plans.keys().filter(|f| !drop_only.contains(f)) {
        ctx.env_offsets.remove(f);
    }
}

type Slots = BTreeSet<(ScopeRef, u32)>;

// The slots read somewhere and stored nowhere. A store whose scope the graph
// does not have counts against that slot number in every scope whose function
// makes the storing one, directly or below. And `ClosureContext::unfilled`.
fn never_stored(
    env: EnvOf,
    graph: &ScopeGraph,
    scopes: &AccessScopes,
    sites: &Sites,
    ctx: &ClosureContext,
) -> (Slots, BTreeSet<(u32, ScopeRef, u32)>) {
    let mut read = BTreeSet::new();
    let mut stored = BTreeSet::new();
    let mut loose: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for (f, e) in env {
        for (off, through, slot, store) in &e.facts.accesses {
            if !store {
                if let Some((r, _)) = scopes.get(&(*f, *off)) {
                    read.insert((*r, *slot));
                }
                continue;
            }
            match sites.resolve(graph, *f, through) {
                Some(r) => {
                    stored.insert((r, *slot));
                }
                None => loose.entry(*slot).or_default().push(*f),
            }
        }
    }
    let made: HashMap<u32, &[(u32, Env)]> = env
        .iter()
        .map(|(f, e)| (*f, e.facts.closures.as_slice()))
        .collect();
    let below = |from: u32, any: &[u32]| {
        let mut seen = BTreeSet::new();
        let mut work = vec![from];
        while let Some(g) = work.pop() {
            if !seen.insert(g) {
                continue;
            }
            if any.contains(&g) {
                return true;
            }
            work.extend(made.get(&g).into_iter().flat_map(|c| c.iter().map(|c| c.0)));
        }
        false
    };
    read.retain(|key| {
        !stored.contains(key) && !loose.get(&key.1).is_some_and(|any| below(key.0 .0, any))
    });
    let mut unfilled = BTreeSet::new();
    for (&f, creators) in ctx
        .shared_creations
        .iter()
        .filter(|(f, c)| c.contains_key(f))
    {
        for &r in creators.values().flatten() {
            for slot in 0..ctx.scope_sizes.get(&r).copied().unwrap_or(0) {
                let others: Vec<u32> = loose
                    .get(&slot)
                    .into_iter()
                    .flatten()
                    .copied()
                    .filter(|&g| g != f)
                    .collect();
                if !stored.contains(&(r, slot)) && (others.is_empty() || !below(r.0, &others)) {
                    unfilled.insert((f, r, slot));
                }
            }
        }
    }
    (read, unfilled)
}

// The scope each planned level should reach, by (function, offset)
// (`verify_env_plans`).
pub(super) type ExpectedScopes = BTreeMap<(u32, u32), ScopeRef>;

// Each access the plan places, by (function, offset): its scope and the level
// it is built with (IDENTITY_PLAN.md A1a1).
pub(super) type AccessScopes = BTreeMap<(u32, u32), (ScopeRef, u32)>;

// A1a1: the scope of every access the plan places, kept for the builder to
// address it by (A1a3), and checked against what its level reaches the way
// everything downstream reads it (`slot_owner`); the census counts both.
pub(super) fn record_access_scopes(
    ctx: &mut ClosureContext,
    scopes: &AccessScopes,
    census: &mut Census,
) {
    for (&(f, off), &(r, level)) in scopes {
        // A block only read from the bodies that build it (Expensify F71548's
        // second inlined `inspect`) is built here, by its site (A2c).
        let known = ctx.known_scope_id(r).or_else(|| match r {
            (g, Some(site)) if ctx.site_levels.contains_key(&(g, site)) => {
                *census
                    .entry("scopes: built for its accesses".to_string())
                    .or_default() += 1;
                Some(ctx.scope_id(r))
            }
            _ => None,
        });
        let class = match known {
            None => {
                log::trace!(target: "slots", "access scope: F{f} @{off} level {level}: {r:?} never built");
                "scopes: block scope never built"
            }
            Some(id) => {
                ctx.access_scopes.entry(f).or_default().insert(off, r);
                if ctx.slot_owner(f, level) == Some(id) {
                    "scopes: the level agrees"
                } else {
                    log::trace!(target: "slots", "access scope: F{f} @{off} level {level} reaches {:?}, not {r:?}", ctx.slot_owner(f, level).map(|id| ctx.scope_ref(id)));
                    "scopes: the level disagrees"
                }
            }
        };
        *census.entry(class.to_string()).or_default() += 1;
    }
}

// Whether each planned level, read the way everything downstream reads it
// (`slot_owner` over the parent chain), reaches the scope the graph gave it.
pub(super) fn verify_env_plans(
    ctx: &ClosureContext,
    expected: &ExpectedScopes,
    census: &mut Census,
) {
    for (&(f, off), &want) in expected {
        let Some(&level) = ctx.env_plans.get(&f).and_then(|p| p.levels.get(&off)) else {
            continue;
        };
        let class = match ctx.slot_owner(f, level) {
            Some(id) if ctx.scope_ref(id) == want => "verify: reaches its scope",
            Some(id) => {
                log::trace!(target: "slots", "env plan: F{f} @{off} level {level} reaches {:?}, not {want:?}", ctx.scope_ref(id));
                "verify: reaches another scope"
            }
            None => {
                log::trace!(target: "slots", "env plan: F{f} @{off} level {level} reaches nothing, not {want:?}");
                "verify: reaches nothing"
            }
        };
        *census.entry(class.to_string()).or_default() += 1;
    }
}
