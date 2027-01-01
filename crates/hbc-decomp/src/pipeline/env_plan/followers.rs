// The functions created on a scope above their own that is another for each creator: they
// go where their creator goes.

use super::chains::Chains;
use super::{count, Census, Creators, Env, EnvOf, Installed, ScopeRef, Sites};
use crate::analysis::closure::scope_graph::{Scope, ScopeGraph};
use crate::analysis::ClosureContext;
use crate::pipeline::ir_gen::FunctionEnv;
use std::collections::{BTreeMap, BTreeSet, HashMap};

// Each function not placed yet: who makes it, how many levels up.
type Made = BTreeMap<u32, BTreeSet<(u32, Option<u32>)>>;
// A function, the creator it goes with and how many levels above it, and the scope that is.
type Placed = (u32, (u32, u32), ScopeRef);

// The chains while the functions that make each other are placed.
struct Circle<'a> {
    sites: &'a Made,
    on: Chains<'a>,
}

impl Circle<'_> {
    // The shared function whose creation scope `child` is made on at every site, when all
    // the ways there are come to that one. A way that comes back to where it has been
    // makes the closure on a scope it already had.
    fn made_beside(&self, child: u32) -> Option<u32> {
        let mut found = BTreeSet::new();
        let mut seen = BTreeSet::from([((child, None), 1)]);
        for &(g, level) in self.sites.get(&child)? {
            self.ways((g, None), level?, &mut seen, &mut found)?;
        }
        let g = found.pop_first()?;
        found.is_empty().then_some(g)
    }

    // Adds to `found` the shared functions whose creation scope is `up` levels above `at`;
    // None where some way comes to anything else.
    fn ways(
        &self,
        at: ScopeRef,
        up: u32,
        seen: &mut BTreeSet<(ScopeRef, u32)>,
        found: &mut BTreeSet<u32>,
    ) -> Option<()> {
        if up == 0 || up > 64 {
            return None;
        }
        if !seen.insert((at, up)) {
            return Some(());
        }
        let g = at.0;
        if let Some(site) = at.1 {
            return match self.on.blocks.get(&(g, site)) {
                Some(&on) => self.ways(on, up - 1, seen, found),
                None => self.ways((g, None), up - 1 + self.on.built_on.get(&at)?, seen, found),
            };
        }
        if let Some(creators) = self.on.shared.get(&g) {
            if up == 1 {
                found.insert(g);
                return Some(());
            }
            for &s in creators.values().flatten() {
                self.ways(s, up - 1, seen, found)?;
            }
            return Some(());
        }
        if let Some(&(creator, level)) = self.on.follows.get(&g) {
            return self.ways((creator, None), up - 1 + level, seen, found);
        }
        if let Some(&on) = self.on.parents.get(&g) {
            return self.ways(on, up - 1, seen, found);
        }
        for &(creator, level) in self.sites.get(&g)? {
            self.ways((creator, None), up - 1 + level?, seen, found)?;
        }
        Some(())
    }
}

// The level of its own function's chain each block was built on that the graph has no
// parent for (its function is shared, or in a circle of functions that create each
// other).
pub(super) fn levels_built_on(
    ctx: &ClosureContext,
    graph: &ScopeGraph,
    env: EnvOf,
) -> HashMap<ScopeRef, u32> {
    let mut built_on = HashMap::new();
    for (g, e) in env {
        for (site, on) in &e.facts.created {
            if ctx.block_parents.contains_key(&(*g, *site)) {
                continue;
            }
            let level = on.as_ref().and_then(|on| match on {
                Env::Closure(m) => Some(*m),
                on => graph.chain_level(*g, on),
            });
            if let Some(m) = level.filter(|m| *m > 0) {
                built_on.insert((*g, Some(*site)), m);
            }
        }
    }
    built_on
}

// The level of `g`'s own chain `through` is. One up from a block `g` built
// is the level it built the block on, also where that level is another
// scope for each creator: a generator's block, parked in a slot over a
// `yield`, with a callback made one up from it (CoachRX module 1563).
pub(super) fn level_on_chain(
    graph: &ScopeGraph,
    g: u32,
    e: &FunctionEnv,
    through: &Env,
) -> Option<u32> {
    if let Some(n) = graph.chain_level(g, through) {
        return Some(n);
    }
    let Env::Up(inner, n) = through else {
        return None;
    };
    let Some(Scope::Created(at, site)) = graph.resolve(g, inner) else {
        return None;
    };
    let (_, on) = e
        .facts
        .created
        .iter()
        .find(|(s, _)| at == g && *s == site)?;
    let on = match on.as_ref()? {
        Env::Closure(m) => *m,
        on => graph.chain_level(g, on)?,
    };
    Some(on + n.checked_sub(1)?)
}

// The functions whose creations the graph does not place, with the sites that make them,
// and for those it places in part, the creators it has.
fn unplaced(graph: &ScopeGraph, env: EnvOf, sites_of: &Sites) -> (Made, BTreeMap<u32, Creators>) {
    let mut sites = Made::new();
    // A creation the graph resolves beside one it does not is no single
    // answer, though it is the only one the graph has: Redux Toolkit's
    // `createPause`, whose `pause` makes its last callback on the scope
    // `pause` was made on, another for each, and which `fork` calls at
    // once, making the callback on a scope of its own.
    let mut also_on: BTreeMap<u32, Creators> = BTreeMap::new();
    let partly: BTreeSet<u32> = env
        .iter()
        .flat_map(|(g, e)| e.facts.closures.iter().map(move |c| (*g, c)))
        .filter(|(g, (_, through))| graph.resolve(*g, through).is_none())
        .map(|(_, (child, _))| *child)
        .filter(|child| graph.creations(*child).is_some())
        .collect();
    for (g, e) in env {
        for (child, through) in &e.facts.closures {
            if partly.contains(child) {
                if let Some(r) = sites_of.resolve(graph, *g, through) {
                    also_on
                        .entry(*child)
                        .or_default()
                        .entry(*g)
                        .or_default()
                        .insert(r);
                    continue;
                }
            } else if graph.creations(*child).is_some() {
                continue;
            }
            let level = level_on_chain(graph, *g, e, through).filter(|n| *n > 0);
            sites.entry(*child).or_default().insert((*g, level));
        }
    }
    // Made again by itself on the scope it was made on, it stays there.
    for (child, sites) in &mut sites {
        sites.remove(&(*child, Some(1)));
    }
    sites.retain(|child, sites| {
        !sites.is_empty()
            && sites.iter().all(|(g, level)| g != child && level.is_some())
            && (!partly.contains(child) || also_on.contains_key(child))
    });
    (sites, also_on)
}

// Made at several sites (a helper inlined into a handler and
// into the handler's own callbacks), all of them on one scope
// above one shared function: that many levels above it.
fn one_creator(sites: &BTreeSet<(u32, Option<u32>)>, on: Chains) -> Option<(u32, u32)> {
    let from = |&(g, level): &(u32, Option<u32>)| {
        let (mut g, mut level) = (g, level?);
        if sites.len() == 1 {
            return Some((g, level));
        }
        for _ in 0..64 {
            if level == 0 || on.shared.contains_key(&g) {
                break;
            }
            (g, level) = match (on.follows.get(&g), on.parents.get(&g)) {
                (Some(&(creator, up)), _) => (creator, up + level - 1),
                (None, Some(&(up, None))) => (up, level - 1),
                _ => return None,
            };
        }
        (level > 0 && on.shared.contains_key(&g)).then_some((g, level))
    };
    let one = sites.first().and_then(from)?;
    sites.iter().all(|s| from(s) == Some(one)).then_some(one)
}

// The scope `level` levels above `g`. Past a shared function, where its creators agree, or
// each reaches a scope of its own there, which its copy
// renames (`shared_uppers`): TypeScript's `step`, made
// by the `verb` closures of two inlined `__generator`s.
fn scope_above(g: u32, level: u32, on: Chains) -> Option<ScopeRef> {
    let mut cur: ScopeRef = (g, None);
    for hop in 0..level {
        let above = level - hop - 1;
        if let (f, None) = cur {
            if let Some(creators) = on.shared.get(&f).filter(|_| above > 0) {
                let reached: BTreeSet<_> = creators
                    .values()
                    .flatten()
                    .filter_map(|&s| on.walk(s, above))
                    .collect();
                if reached.len() != 1 && !on.own_uppers(creators, above) {
                    return None;
                }
            }
        }
        cur = on.above(cur)?;
    }
    Some(cur)
}

// The functions of `sites` whose place is known from the chains as they stand.
fn next_placed(sites: &Made, also_on: &BTreeMap<u32, Creators>, on: Chains) -> Vec<Placed> {
    let mut placed = Vec::new();
    for (&child, made_at) in sites {
        let Some((g, level)) = one_creator(made_at, on).filter(|(g, _)| *g != child) else {
            continue;
        };
        if let Some(at) = scope_above(g, level, on).filter(|at| at.0 != child) {
            placed.push((child, (g, level), at));
        }
    }
    // Functions that make each other wait for each other's place: RxJS's
    // `mergeInternals`, whose `doInnerSub` hermesc inlined into the callbacks it
    // makes. Every way out of the circle has to come to one scope.
    if placed.is_empty() {
        let circle = Circle { sites, on };
        for &child in sites.keys().filter(|c| !also_on.contains_key(c)) {
            let g = circle.made_beside(child);
            if let Some((g, at)) = g.and_then(|g| Some((g, *on.parents.get(&g)?))) {
                placed.push((child, (g, 1), at));
            }
        }
    }
    placed
}

// A function a shared one creates on a scope it was itself created with
// (an async function's generator: both closures get the outer
// environment) has as many creation scopes as its creator, and no single
// one. It goes where its creator goes: its chain is the creator's, and
// the copy of the creator's body for another scope renames it too.
//
// Each such function, with that creator and how many levels above it.
pub(super) fn place_with_creators(
    ctx: &mut ClosureContext,
    graph: &ScopeGraph,
    env: EnvOf,
    sites_of: &Sites,
    chain: &mut Installed,
    built_on: &HashMap<ScopeRef, u32>,
    census: &mut Census,
) -> HashMap<u32, (u32, u32)> {
    let mut follows = HashMap::new();
    let (mut sites, mut also_on) = unplaced(graph, env, sites_of);
    loop {
        let on = Chains {
            shared: &ctx.shared_creations,
            parents: &chain.parents,
            blocks: &ctx.block_parents,
            follows: &follows,
            built_on,
        };
        let placed = next_placed(&sites, &also_on, on);
        if placed.is_empty() {
            return follows;
        }
        for (child, from, at) in placed {
            sites.remove(&child);
            // One creation scope per creator, as any shared function has:
            // its creator's, which that one's copies rename in this body
            // too, and those of the others.
            if let Some(mut creators) = also_on.remove(&child) {
                if creators.contains_key(&from.0) || creators.values().flatten().any(|r| *r == at) {
                    continue;
                }
                creators.insert(from.0, BTreeSet::from([at]));
                log::trace!(target: "partly_placed", "S3.3 F{child}: creators {creators:?}, one through its creator");
                ctx.shared_creations.insert(child, creators);
                ctx.scope_parents.remove(&child);
                chain.install(child, at);
                count(
                    census,
                    "shared: functions placed with one creator, and others",
                );
                continue;
            }
            follows.insert(child, from);
            chain.install(child, at);
            count(census, "shared: functions placed with their creator");
        }
    }
}
