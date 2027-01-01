// Every load and store of a slot, and the scope and level the plan gives it.

use super::chains::{Asked, Chains};
use super::followers::level_on_chain;
use super::{count, AccessScopes, Census, Env, EnvOf, ExpectedScopes, ScopeRef, Sites};
use crate::analysis::closure::scope_graph::{Scope, ScopeGraph};
use crate::analysis::ClosureContext;
use crate::ir::{EnvPlan, UNKNOWN_ENV_LEVEL};
use crate::pipeline::ir_gen::FunctionEnv;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};

// What the accesses say, for the closure context.
#[derive(Default)]
pub(super) struct Accesses {
    pub(super) expected: ExpectedScopes,
    pub(super) scopes: AccessScopes,
    pub(super) plans: BTreeMap<u32, EnvPlan>,
    pub(super) uppers: BTreeMap<u32, BTreeMap<ScopeRef, BTreeMap<u32, ScopeRef>>>,
    // S3 (S3_PARKED_ENV_PLAN.md S3.0): for each parked (scope, slot), how many of the
    // accesses through an environment loaded out of it resolved, and how many did not. A
    // parking store is safe to drop only when every read through it resolved.
    pub(super) parked_reads: HashMap<(Scope, u32), (u32, u32)>,
    pub(super) guessed: Vec<(u32, u32, u32, u32)>,
    pub(super) unplaced_closures: BTreeMap<u32, bool>,
    pub(super) off_chain_blocks: BTreeSet<u32>,
    pub(super) closure_reached: BTreeSet<ScopeRef>,
    pub(super) off_chain_reads: BTreeMap<u32, BTreeSet<ScopeRef>>,
}

// One access: in which function, where, of which slot, and its level without a plan.
#[derive(Clone, Copy)]
struct Access {
    f: u32,
    off: u32,
    slot: u32,
    old: u32,
}

type Levels = BTreeMap<u32, u32>;

struct Planner<'a> {
    graph: &'a ScopeGraph,
    sites: &'a Sites,
    on: Chains<'a>,
    // The chains stay as they are while the accesses are planned, so what is known is kept.
    asked: RefCell<Asked>,
    done: Accesses,
    census: &'a mut Census,
}

pub(super) fn plan_accesses(
    ctx: &ClosureContext,
    graph: &ScopeGraph,
    env: EnvOf,
    sites: &Sites,
    on: Chains,
    census: &mut Census,
) -> Accesses {
    trace_unresolved(graph, env);
    let mut planner = Planner {
        graph,
        sites,
        on,
        asked: RefCell::default(),
        done: Accesses::default(),
        census,
    };
    for (f, e) in env {
        planner.function(*f, e, ctx.env_offset(*f));
    }
    planner.done
}

impl Planner<'_> {
    fn count(&mut self, what: &str) {
        count(self.census, what);
    }

    fn function(&mut self, f: u32, e: &FunctionEnv, shift: u32) {
        let raw: HashMap<u32, u32> = e.access_levels.iter().copied().collect();
        let mut levels = Levels::new();
        for (off, through, slot, _) in &e.facts.accesses {
            let Some(&raw_level) = raw.get(off) else {
                self.count("access: the builder made none");
                continue;
            };
            let access = Access {
                f,
                off: *off,
                slot: *slot,
                old: EnvPlan::shifted(shift, raw_level),
            };
            let resolved = self.access(access, e, through, &mut levels);
            let parked = parked_base(through)
                .and_then(|(inner, slot)| self.graph.resolve(f, inner).map(|s| (s, slot)));
            if let Some(key) = parked {
                let reads = self.done.parked_reads.entry(key).or_default();
                if resolved {
                    reads.0 += 1;
                } else {
                    reads.1 += 1;
                }
            }
        }
        if !levels.is_empty() {
            self.done.plans.insert(
                f,
                EnvPlan {
                    levels,
                    shift,
                    drop_stores: Default::default(),
                },
            );
        }
    }

    // Plans one access; whether its scope is known.
    fn access(&mut self, at: Access, e: &FunctionEnv, through: &Env, levels: &mut Levels) -> bool {
        let Access { f, off, old, .. } = at;
        let mut found = self.graph.resolve(f, through);
        // A slot that parks a scope of this function's own chain is read
        // as that level of it.
        let level = match (&found, through) {
            (None, Env::Closure(_)) => None,
            (None, _) => level_on_chain(self.graph, f, e, through),
            _ => None,
        };
        let on_chain = level.map(Env::Closure);
        let through = on_chain.as_ref().unwrap_or(through);
        if level.is_some() {
            found = self.graph.resolve(f, through);
            self.count("access: out of a slot, on the chain");
        } else if found.is_none() && !matches!(through, Env::Closure(_)) {
            found = self.place(f, through);
            if found.is_some() {
                self.count("access: out of a slot, every creator agrees");
            }
        }
        let Some(s) = found else {
            return self.unresolved(at, through, level, levels);
        };
        let kind = through.kind();
        match (self.on.level_for(self.sites, f, s), self.sites.scope_ref(s)) {
            (Some(l), Some(r)) => {
                self.done.scopes.insert((f, off), (r, l));
                if l != old {
                    levels.insert(off, l);
                    self.done.expected.insert((f, off), r);
                    self.count("access: level changed");
                } else {
                    self.count("access: level kept");
                }
                self.count(&format!("access: resolved, {kind}"));
                true
            }
            // The scope may be off this function's chain (a closure's, a
            // sibling block, `make("left")` inlined beside it, or one above
            // either: Sentry's click handler reads the module through the
            // callback it is given): it has no level to reach it, but the
            // access is that scope's, and takes its name and stamp from it.
            (None, Some(r)) => {
                let done = &mut self.done;
                done.scopes.insert((f, off), (r, old));
                if r.1.is_some() {
                    done.off_chain_blocks.insert(r.0);
                }
                done.closure_reached.insert(r);
                done.off_chain_reads.entry(f).or_default().insert(r);
                log::trace!(target: "slots", "closure env off the chain: F{f} @{off} {through} -> {r:?}");
                self.count(&format!("access: off the chain, {kind}"));
                true
            }
            _ => {
                self.count("access: resolved, not on the chain");
                self.count(&format!("access: resolved, not on the chain, {kind}"));
                false
            }
        }
    }

    // An access the graph has no scope for; `level` where it is on the function's own
    // chain. Whether the chain gave it one.
    fn unresolved(
        &mut self,
        at: Access,
        through: &Env,
        level: Option<u32>,
        levels: &mut Levels,
    ) -> bool {
        let Access { f, off, .. } = at;
        self.count(&format!("access: unresolved, {}", through.kind()));
        let mut placed = false;
        if let Env::Closure(n) = through {
            placed = self.on_installed_chain(at, *n, level, levels) && level.is_some();
        }
        if let Env::OfClosure(held) = through {
            let why = self.graph.why_closure_env(f, held);
            log::trace!(target: "slots", "closure env: F{f} @{off} {through}: {why}");
            self.count(&format!("unresolved closure's environment: {why}"));
        }
        // S3.4: an access through an environment loaded out of a
        // slot that the graph cannot place has no scope to name; the
        // level model would address a fake block scope keyed by the
        // slot number alone, shared with every other environment
        // parked in a slot of that number. An explicit unknown.
        if matches!(through, Env::InSlot(..) | Env::Up(..) | Env::OfClosure(_)) {
            levels.insert(off, UNKNOWN_ENV_LEVEL);
            let closure = matches!(through, Env::OfClosure(_));
            *self.done.unplaced_closures.entry(f).or_insert(true) &= closure;
            log::trace!(target: "unknown_env", "F{f} @{off}: {}, {through}: {}", through.kind(), self.graph.explain(f, through));
            self.count(&format!("access: unknown, {}", through.kind()));
        }
        placed
    }

    // S3.4: for an access `n` levels up, the chain's answer where it holds for every
    // creator, else an explicit unknown rather than whatever
    // the level model's walk reaches. Whether there was one.
    fn on_installed_chain(
        &mut self,
        at: Access,
        n: u32,
        level: Option<u32>,
        levels: &mut Levels,
    ) -> bool {
        let Access { f, off, slot, old } = at;
        // Why: the first link up its chain the graph does not have (S3.3).
        let why = self.graph.why_unresolved(f, n);
        self.count(&format!("unresolved closure: {why}"));
        let place = if self.in_shared_body(f, n) {
            "a shared body"
        } else {
            "elsewhere"
        };
        self.count(&format!("unresolved closure in {place}: {why}"));
        let answer = self.on.answer((f, None), n, self.asked.get_mut());
        let scope = match answer {
            Ok(r) => {
                self.count("unresolved closure: read on the chain");
                r
            }
            Err(Some((g, up))) => {
                let Some(above) = self.on.uppers_of(g, up) else {
                    log::trace!(target: "unknown_env", "F{f} @{off}: creation scopes disagree, level {n}");
                    levels.insert(off, UNKNOWN_ENV_LEVEL);
                    self.done.unplaced_closures.insert(f, false);
                    self.count("unresolved closure: unknown, creation scopes disagree");
                    return false;
                };
                let named = above[&self.on.parents[&g]];
                let uppers = self.done.uppers.entry(g).or_default();
                for (s, above) in above {
                    uppers.entry(s).or_default().insert(up, above);
                }
                self.count("unresolved closure: above the creation scope, per creator");
                named
            }
            Err(None) => {
                log::trace!(target: "unknown_env", "F{f} @{off}: chain broken, level {n}: {why}");
                if let Some(l) = level {
                    levels.insert(off, l);
                }
                self.done.guessed.push((f, off, level.unwrap_or(old), slot));
                self.count("unresolved closure: chain broken, level model");
                return false;
            }
        };
        if n != old {
            levels.insert(off, n);
        }
        self.done.expected.insert((f, off), scope);
        self.done.scopes.insert((f, off), (scope, n));
        true
    }

    // Whether the scope `n` levels up is a creation scope of a shared
    // function `f` sits in (itself at level 1, an
    // enclosing function higher up): each of those creators
    // reads its own copy of the body, so the graph's missing
    // single answer is served at render (shared_bodies.rs).
    fn in_shared_body(&self, f: u32, n: u32) -> bool {
        let mut cur = Some(f);
        for _ in 1..=n {
            let Some(g) = cur else { break };
            if self.on.shared.contains_key(&g) {
                return true;
            }
            cur = self.on.parents.get(&g).map(|&(p, _)| p);
        }
        false
    }

    // The scope an environment out of a slot is, where the graph has no answer
    // for the scope that slot is in and every creator that has one agrees
    // (`one_scope`): `un`, which creates a shared callback reading
    // `fst`/`snd` out of the module's slots.
    fn place(&self, f: u32, env: &Env) -> Option<Scope> {
        let scope = |(f, site): ScopeRef| match site {
            None => Scope::Fn(f),
            Some(site) => Scope::Created(f, site),
        };
        let reference = |s: Scope| match s {
            Scope::Fn(f) => (f, None),
            Scope::Created(f, site) => (f, Some(site)),
        };
        if let Some(s) = self.graph.resolve(f, env) {
            return Some(s);
        }
        match env {
            Env::Closure(n) => self.on.one_scope(f, *n, &self.asked).map(scope),
            Env::Up(inner, n) => {
                let from = self.place(f, inner)?;
                self.on.walk(reference(from), *n).map(scope)
            }
            Env::InSlot(inner, slot) => self.graph.parked_in(self.place(f, inner)?, *slot),
            Env::OfClosure(held) => {
                let Env::InSlot(inner, slot) = held.as_ref() else {
                    return None;
                };
                self.graph.closure_scope_in(self.place(f, inner)?, *slot)
            }
            _ => None,
        }
    }
}

// The parked slot an access goes through: `InSlot(E, s)` directly, or under
// a walk up from it (`Up(InSlot(E, s), n)`).
fn parked_base(env: &Env) -> Option<(&Env, u32)> {
    match env {
        Env::InSlot(inner, slot) => Some((inner, *slot)),
        Env::Up(inner, _) => parked_base(inner),
        _ => None,
    }
}

// Every environment the graph has no scope for, and why.
fn trace_unresolved(graph: &ScopeGraph, env: EnvOf) {
    if !log::log_enabled!(target: "unknown_env", log::Level::Trace) {
        return;
    }
    for (f, e) in env {
        for (site, on) in &e.facts.created {
            if let Some(on) = on.as_ref().filter(|on| graph.resolve(*f, on).is_none()) {
                log::trace!(
                    target: "unknown_env",
                    "F{f}@{site} is built on {on}: {}",
                    graph.explain(*f, on)
                );
            }
        }
        for (child, through) in &e.facts.closures {
            if graph.resolve(*f, through).is_none() {
                log::trace!(
                    target: "unknown_env",
                    "F{f} creates F{child} with {through}: {}",
                    graph.explain(*f, through)
                );
            }
        }
        for (through, slot, value) in &e.facts.parked {
            if graph.resolve(*f, value).is_none() {
                log::trace!(
                    target: "unknown_env",
                    "F{f} parks {value} in {through}[{slot}]: {}",
                    graph.explain(*f, value)
                );
            }
        }
    }
}
