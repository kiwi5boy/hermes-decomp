// Undo hermesc's inlining of a closure call whose body reads the callee's own
// scope from a function that cannot name it.
//
// hermesc's inliner (lib/Optimizer/Scalar/Inlining.cpp) copies a callee's body
// into the call site. The copy reaches the callee's captured variables through
// the closure value (`GetClosureEnvironment`, emitted only there), and is
// preceded by `if (typeof f !== "function") throw new TypeError(...)` when the
// callee might not be a closure. Once every call is inlined, the callee's own
// body is deleted (a function of 0 bytes). When the callee was created in a
// scope the caller is not inside of (rrweb's `wrappedEmit`, created in
// `record()` and called from `record.takeFullSnapshot`), the copy reads
// variables no name in the caller reaches: rendered as is, it reads whatever
// binding of that name the caller sees, or nothing.
//
// Such a site is put back as the call: the statements after the guard, to the
// last read of the callee's scope, become `f(args)`, where the arguments are
// the values the copy takes from the caller. A callee whose body was deleted
// gets it back, generalised over every site: what the sites agree on is the
// body; a value that differs (a live-in local, a constant the inliner folded)
// is a parameter. A callee that still has a body, or sites that do not agree,
// are left as they are.

use crate::ir::{
    map_nested_bodies_mut, AssignTarget, Binding, Expression, MutVisitor, SlotRef, Statement,
    Value, Var, VarKind, Visitor,
};
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};

// What the pass needs from the context, resolved by the caller.
pub struct UninlineInput<'a> {
    // Caller -> the scopes (owner ids) it reads through a closure's
    // environment, off its own chain.
    pub off_chain: &'a BTreeMap<u32, BTreeSet<u32>>,
    // Callers whose `closure_unknown_N` are slots of an inlined closure's scope
    // that differs per creator of the closure or of the caller.
    pub unplaced: &'a BTreeSet<u32>,
    // Function -> the scope (owner id) it was created on and that scope's
    // ancestors, nearest first; empty where unknown.
    pub scope_chain: &'a (dyn Fn(u32) -> Vec<u32> + Sync),
    // Function -> how many parameters it declares (without `this`).
    pub arity: &'a (dyn Fn(u32) -> Option<u32> + Sync),
    // Whether hermesc deleted the function's body (0 bytes of bytecode).
    pub deleted: &'a (dyn Fn(u32) -> bool + Sync),
}

#[derive(Debug, Default)]
pub struct UninlineStats {
    pub sites: usize,
    pub rewritten: usize,
    pub bodies_rebuilt: usize,
    pub bodies_marked: usize,
    pub census: BTreeMap<&'static str, usize>,
}

// One inlined call: the guard at `index` in its list, the copy after it.
#[derive(Clone)]
struct Site {
    caller: u32,
    // Order of discovery within the caller, for the rewrite pass.
    ordinal: usize,
    callee_expr: Expression,
    callee: u32,
    // The scopes of the callee's the copy reads.
    scopes: BTreeSet<u32>,
    // The guard stays: calling a non-function throws its message, which a
    // plain call would word differently.
    guard: Statement,
    region: Vec<Statement>,
    // A local the caller just stored into a slot of the callee's scope, with
    // nothing between the store and the copy that could change the slot: the
    // copy's read of the local is a read of the slot. hermesc forwards the
    // stored value to the next copy (`id += 2` twice reads the first sum),
    // which then reads the caller's local where the callee reads its own
    // variable.
    forward: HashMap<String, Var>,
    // An inlined `new`: the object made with the callee's prototype just
    // before the guard (its variable, and the kind of its declaration), the
    // copy reading it where the callee reads `this`.
    construct: Option<(Var, Option<VarKind>)>,
    // A constructor's copy goes on past the last read of its scope with the
    // stores into the new object that follow (`this.items = []`), and a
    // `return obj`: as many of them as the callee's body has are its.
    tail: Vec<Statement>,
    // What follows, up to the next guard. A callee's body can end with
    // statements on scopes the caller sees too (`teardown = null`), which only
    // the body itself tells from the caller's own.
    more: Vec<Statement>,
}

// How many statements past the last read of the callee's scope are compared
// with the end of its body.
const MOST_MORE: usize = 32;

// Stands for the scope the callee was created on, whichever that is, until the
// callee of a copy is known. No scope has this id.
const CALLEE_SCOPE: u32 = u32::MAX;

// Gives each `closure_unknown_N` the callee's scope, or takes it back.
fn stamp_unplaced(body: &mut [Statement], on: bool) {
    struct S(bool);
    impl S {
        fn var(&self, v: &mut Var) {
            let Some(p) = crate::ir::placeholder::parse(&v.name)
                .filter(|p| p.level == crate::ir::UNKNOWN_ENV_LEVEL)
            else {
                return;
            };
            v.slot = self.0.then_some(SlotRef {
                owner: CALLEE_SCOPE,
                slot: p.slot,
            });
        }
    }
    impl MutVisitor for S {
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
    let mut stamp = S(on);
    for s in body {
        stamp.visit_statement(s);
    }
}

// Says the callee's scope in a copy that stands for it.
struct OnScope(u32);

impl OnScope {
    fn var(&self, v: &mut Var) {
        if let Some(s) = v.slot.as_mut().filter(|s| s.owner == CALLEE_SCOPE) {
            s.owner = self.0;
        }
    }
}

impl MutVisitor for OnScope {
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

pub fn uninline_closure_calls(
    all_ir: &mut BTreeMap<u32, Vec<Statement>>,
    input: &UninlineInput<'_>,
) -> UninlineStats {
    let mut off_chain = input.off_chain.clone();
    for f in input.unplaced {
        if let Some(body) = all_ir.get_mut(f) {
            stamp_unplaced(body, true);
            off_chain.entry(*f).or_default().insert(CALLEE_SCOPE);
        }
    }
    let input = &UninlineInput {
        off_chain: &off_chain,
        ..*input
    };
    // First the copies that hold copies: put back from the inside, the inner
    // calls would leave the outer copy unlike its callee's body.
    let outer = uninline_pass(all_ir, input, true);
    let mut stats = uninline_pass(all_ir, input, false);
    stats.sites += outer.sites;
    stats.rewritten += outer.rewritten;
    for f in input.unplaced {
        if let Some(body) = all_ir.get_mut(f) {
            stamp_unplaced(body, false);
        }
    }
    stats
}

// `nested`: only the copies with other guards in them, of callees that kept
// their body.
fn uninline_pass(
    all_ir: &mut BTreeMap<u32, Vec<Statement>>,
    input: &UninlineInput<'_>,
    nested: bool,
) -> UninlineStats {
    let mut stats = UninlineStats::default();
    let stored = slot_functions(all_ir);
    // How many guards each stored function's own body has at its top level.
    let guards: HashMap<u32, usize> = if nested {
        stored
            .values()
            .flatten()
            .filter_map(|&f| {
                let n = all_ir
                    .get(&f)?
                    .iter()
                    .filter(|s| crate::transforms::optimize::non_function_guard(s).is_some())
                    .count();
                (n > 0).then_some((f, n))
            })
            .collect()
    } else {
        HashMap::new()
    };
    let guards = nested.then_some(&guards);

    // Phase 1: find every site, on a copy of each caller's body.
    let mut by_callee: BTreeMap<u32, Vec<Site>> = BTreeMap::new();
    let find = |caller: u32, owners: &BTreeSet<u32>| {
        let body = all_ir.get(&caller)?;
        let mut census = BTreeMap::new();
        let mut copy = body.clone();
        let mut walk = Walk {
            caller,
            owners,
            stored: &stored,
            scope_chain: input.scope_chain,
            whole: body,
            ordinal: 0,
            found: Vec::new(),
            census: &mut census,
            guards,
            rewrite: None,
        };
        walk.list(&mut copy);
        let found = walk.found;
        Some((found, census))
    };
    let found: Vec<(Vec<Site>, BTreeMap<&'static str, usize>)> = (input.off_chain.par_iter())
        .filter_map(|(&caller, owners)| find(caller, owners))
        .collect();
    for (sites, census) in found {
        for s in sites {
            by_callee.entry(s.callee).or_default().push(s);
        }
        for (why, n) in census {
            *stats.census.entry(why).or_default() += n;
        }
    }

    // Phase 2: per callee, the call each site makes. A callee whose body
    // hermesc deleted gets one back, from the sites that agree on it; one
    // that kept its body is matched against each site.
    let mut rewrites: BTreeMap<u32, BTreeMap<usize, Vec<Statement>>> = BTreeMap::new();
    for (callee, sites) in &by_callee {
        stats.sites += sites.len();
        let mut forms: Vec<(&Site, Form)> = Vec::new();
        let read: Vec<_> = (sites.par_iter())
            .map(|s| (s, canonical(s, &all_ir[&s.caller])))
            .collect();
        for (s, form) in read {
            match form {
                Ok(f) => forms.push((s, f)),
                Err(why) => {
                    log::trace!(target: "uninline", "F{} -> F{callee}: {why}", s.caller);
                    *stats.census.entry(why).or_default() += 1
                }
            }
        }
        let arity = (input.arity)(*callee);
        let calls: Vec<(Site, Form, Vec<Expression>)> = if (input.deleted)(*callee) {
            // The largest run of sites, in order, one body generalises.
            let mut kept: Vec<usize> = Vec::new();
            let mut best: Option<(Vec<Statement>, Vec<Vec<Expression>>)> = None;
            for i in 0..forms.len() {
                let mut trial: Vec<&Form> = kept.iter().map(|&k| &forms[k].1).collect();
                trial.push(&forms[i].1);
                match generalise(&trial) {
                    Some((body, args)) if arity.is_none_or(|a| args[0].len() as u32 <= a) => {
                        kept.push(i);
                        best = Some((body, args));
                    }
                    _ => {
                        *stats
                            .census
                            .entry("site: disagrees with the others")
                            .or_default() += 1
                    }
                }
            }
            let Some((body, args)) = best else {
                continue;
            };
            all_ir.insert(*callee, body);
            stats.bodies_rebuilt += 1;
            kept.iter()
                .zip(args)
                .map(|(&k, a)| (forms[k].0.clone(), forms[k].1.clone(), a))
                .collect()
        } else {
            let Some(callee_form) = all_ir.get(callee).and_then(|b| callee_form(b)) else {
                *stats
                    .census
                    .entry("callee: its body does not canonicalise")
                    .or_default() += forms.len();
                continue;
            };
            let mut out = Vec::new();
            // The copy runs to the last read of the callee's scope, and a
            // constructor's on through the stores into its object; a later
            // copy, or the caller's own stores, can follow the callee's body
            // there. The longest start of it that is the body is the copy.
            let try_exact = |s: &Site| {
                let full = s.region.len() + s.tail.len() + s.more.len();
                (1..=full).rev().find_map(|k| {
                    let f = canonical_with(s, &all_ir[&s.caller], k).ok()?;
                    let args = match_body(&f.json, &callee_form, &f.args, arity.unwrap_or(0))?;
                    Some((f, args))
                })
            };
            // A variable of a scope both see is the callee's own read of it,
            // unless the callee takes it as an argument.
            let chain = (input.scope_chain)(*callee);
            let try_site = |s: &Site| {
                try_exact(s).or_else(|| {
                    let mut wide = s.clone();
                    wide.scopes.extend(chain.iter().copied());
                    (wide.scopes != s.scopes).then(|| try_exact(&wide))?
                })
            };
            // Not only the sites with a form of their own: a copy that writes a
            // variable of a scope both see has one once that scope counts as the
            // callee's (`c15 = false; resolve();`, Onyx's `resolveIsReadyPromise`).
            let matches: Vec<_> = (sites.par_iter())
                .map(|s| {
                    try_site(s).map(|(f, a)| (s.clone(), f, a)).or_else(|| {
                        let split = split_guarding_if(s, &callee_form)?;
                        try_site(&split).map(|(f, a)| (split, f, a))
                    })
                })
                .collect();
            for (s, matched) in sites.iter().zip(matches) {
                match matched {
                    Some(m) => out.push(m),
                    None => {
                        log::trace!(target: "uninline", "F{} -> F{callee}: no match\n  site   {:?}\n  callee {}", s.caller, s.region, callee_form);
                        *stats
                            .census
                            .entry("site: does not match the callee's body")
                            .or_default() += 1
                    }
                }
            }
            out
        };
        for (s, form, args) in calls {
            let call = if s.construct.is_some() {
                Expression::New {
                    callee: Box::new(s.callee_expr.clone()),
                    arguments: args,
                }
            } else {
                Expression::Call {
                    callee: Box::new(s.callee_expr.clone()),
                    arguments: args,
                }
            };
            let stmt = match &form.live_out {
                _ if form.returns => Statement::Return(Some(call)),
                Some((var, Some(kind))) => Statement::Let {
                    name: var.clone(),
                    value: call,
                    kind: *kind,
                },
                Some((var, None)) => Statement::Assign {
                    target: AssignTarget::Binding(Binding::Variable(var.clone())),
                    value: call,
                },
                None => Statement::Expr(call),
            };
            log::trace!(target: "uninline", "F{} -> F{callee}: put back", s.caller);
            let mut put = vec![s.guard.clone(), stmt];
            let s = &s;
            // The stores past the constructor's copy are the caller's.
            let after = s.region.iter().chain(&s.tail).chain(&s.more);
            put.extend(after.skip(form.taken).cloned());
            rewrites.entry(s.caller).or_default().insert(s.ordinal, put);
            stats.rewritten += 1;
        }
    }

    // A body hermesc deleted and no site gave back says so, rather than
    // rendering as a function that does nothing.
    let deleted: Vec<u32> = all_ir
        .iter()
        .filter(|(id, body)| {
            !nested
                && (input.deleted)(**id)
                && body.iter().all(|s| {
                    matches!(
                        s,
                        Statement::Return(None)
                            | Statement::Return(Some(Expression::Value(Value::Constant(
                                crate::ir::Constant::Undefined
                            ))))
                    )
                })
        })
        .map(|(id, _)| *id)
        .collect();
    for id in deleted {
        all_ir.insert(
            id,
            vec![Statement::Comment(
                "hermesc removed this body: every call to the function was inlined".into(),
            )],
        );
        stats.bodies_marked += 1;
    }

    // Phase 3: the same walk over the real bodies, replacing the sites.
    for (caller, map) in rewrites {
        let Some(mut body) = all_ir.remove(&caller) else {
            continue;
        };
        let whole = body.clone();
        let mut walk = Walk {
            caller,
            owners: &input.off_chain[&caller],
            stored: &stored,
            scope_chain: input.scope_chain,
            whole: &whole,
            ordinal: 0,
            found: Vec::new(),
            census: &mut BTreeMap::new(),
            guards,
            rewrite: Some(&map),
        };
        walk.list(&mut body);
        all_ir.insert(caller, body);
    }
    stats
}

// Every function stored into each slot: `slot = function ...`, or a local
// of the same body that holds one (`fn2 = function ...; fn22 = fn2`).
fn slot_functions(all_ir: &BTreeMap<u32, Vec<Statement>>) -> HashMap<SlotRef, BTreeSet<u32>> {
    // Each store of a name, with what it stores.
    struct S<'a>(Vec<(&'a Var, &'a Expression)>);
    impl<'a> Visitor<'a> for S<'a> {
        fn visit_statement(&mut self, s: &'a Statement) {
            match s {
                Statement::Let { name, value, .. } => self.0.push((name, value)),
                Statement::Assign {
                    target: AssignTarget::Binding(Binding::Variable(v)),
                    value,
                } => self.0.push((v, value)),
                _ => {}
            }
            self.walk_statement(s);
        }
    }
    let mut out: HashMap<SlotRef, BTreeSet<u32>> = HashMap::new();
    for body in all_ir.values() {
        let mut s = S(Vec::new());
        for st in body {
            s.visit_statement(st);
        }
        let mut local: HashMap<&str, BTreeSet<u32>> = HashMap::new();
        for (v, value) in &s.0 {
            if let (None, Expression::Function { id, .. }) = (v.slot, value) {
                local.entry(v.name.as_str()).or_default().insert(id.0);
            }
        }
        for (v, value) in &s.0 {
            let Some(slot) = v.slot else { continue };
            match value {
                Expression::Function { id, .. } => {
                    out.entry(slot).or_default().insert(id.0);
                }
                Expression::Value(Value::Binding(Binding::Variable(src))) if src.slot.is_none() => {
                    if let Some(fs) = local.get(src.name.as_str()) {
                        out.entry(slot).or_default().extend(fs.iter().copied());
                    }
                }
                _ => {}
            }
        }
    }
    out
}

struct Walk<'w> {
    caller: u32,
    owners: &'w BTreeSet<u32>,
    stored: &'w HashMap<SlotRef, BTreeSet<u32>>,
    scope_chain: &'w dyn Fn(u32) -> Vec<u32>,
    // The caller's whole body, for aliases of the guarded closure.
    whole: &'w [Statement],
    ordinal: usize,
    found: Vec<Site>,
    census: &'w mut BTreeMap<&'static str, usize>,
    // In the pass for copies that hold copies: the guards at the top level of
    // each function that has some.
    guards: Option<&'w HashMap<u32, usize>>,
    rewrite: Option<&'w BTreeMap<usize, Vec<Statement>>>,
}

impl Walk<'_> {
    // The sites of `list`, then of the bodies nested in its other statements
    // (a statement inside a site is the copy's, and is not looked into: the
    // rewrite replaces it, and both passes must count the same sites).
    fn list(&mut self, list: &mut Vec<Statement>) {
        let old = std::mem::take(list);
        let mut spans: Vec<(usize, usize, Option<Site>)> = Vec::new();
        let mut i = 0;
        let mut free_from = 0;
        while i < old.len() {
            if let Some((start, end, site)) = self.site_at(&old, i, free_from) {
                spans.push((start, end, site));
                i = end + 1;
                free_from = i;
            } else {
                i += 1;
            }
        }
        let mut out: Vec<Statement> = Vec::with_capacity(old.len());
        let mut spans = spans.into_iter().peekable();
        let mut inside: Option<(usize, bool)> = None; // (end, replaced)
        for (k, mut stmt) in old.into_iter().enumerate() {
            if let Some((end, replaced)) = inside {
                if k <= end {
                    if !replaced {
                        out.push(stmt);
                    }
                    continue;
                }
                inside = None;
            }
            if spans.peek().is_some_and(|(start, _, _)| *start == k) {
                let (_, end, site) = spans.next().unwrap();
                let ordinal = self.ordinal;
                self.ordinal += 1;
                if let (Some(site), None) = (site, self.rewrite) {
                    self.found.push(Site { ordinal, ..site });
                }
                match self.rewrite.and_then(|m| m.get(&ordinal)) {
                    Some(rep) => {
                        out.extend(rep.iter().cloned());
                        inside = Some((end, true));
                    }
                    None => {
                        out.push(stmt);
                        inside = Some((end, false));
                    }
                }
                continue;
            }
            map_nested_bodies_mut(&mut stmt, |mut b| {
                self.list(&mut b);
                b
            });
            out.push(stmt);
        }
        *list = out;
    }

    // A guard at `i` and the copy after it, to the last statement that reads
    // a scope off the caller's chain: (last index, the site if the callee is
    // known). None when `i` starts no copy.
    fn site_at(
        &mut self,
        list: &[Statement],
        i: usize,
        free_from: usize,
    ) -> Option<(usize, usize, Option<Site>)> {
        let x = crate::transforms::optimize::non_function_guard(&list[i])?;
        let mut end = None;
        let mut owners: BTreeSet<u32> = BTreeSet::new();
        // The guards the copy may hold: those its callee's body has.
        let inner = match self.guards {
            None => 0,
            Some(guards) => {
                let Expression::Value(Value::Binding(Binding::Variable(v))) = x else {
                    return None;
                };
                let slot = v.slot.or_else(|| alias_slot(self.whole, &v.name))?;
                let mut fs = self.stored.get(&slot)?.iter();
                let (Some(f), None) = (fs.next(), fs.next()) else {
                    return None;
                };
                *guards.get(f)?
            }
        };
        let mut left = inner;
        for (k, s) in list.iter().enumerate().skip(i + 1) {
            if crate::transforms::optimize::non_function_guard(s).is_some() {
                if left == 0 {
                    break;
                }
                left -= 1;
            }
            let here = off_chain_reads(s, self.owners);
            if !here.is_empty() {
                owners.extend(here);
                end = Some(k);
            }
        }
        let mut end = end?;
        // `obj = Object.create(f.prototype)` just before the guard: a `new`.
        let construct = i
            .checked_sub(1)
            .filter(|&k| k >= free_from)
            .and_then(|k| constructed_object(&list[k], x));
        let start = if construct.is_some() { i - 1 } else { i };
        let mut tail = Vec::new();
        if let Some((obj, _)) = &construct {
            for s in &list[end + 1..] {
                let store = matches!(s, Statement::Assign {
                    target: AssignTarget::Member { object, .. },
                    ..
                } if is_var(object, &obj.name));
                let ret = matches!(s, Statement::Return(Some(e)) if is_var(e, &obj.name));
                if !(store || ret) || unmovable_store(s) {
                    break;
                }
                tail.push(s.clone());
                if ret {
                    break;
                }
            }
            end += tail.len();
        }
        // None of these reads the callee's scope, so no site is inside them.
        // An object made for the next guard's `new` is that site's.
        let mut more: Vec<Statement> = Vec::new();
        for (k, s) in list.iter().enumerate().skip(end + 1).take(MOST_MORE) {
            let next = list.get(k + 1);
            let next = next.and_then(crate::transforms::optimize::non_function_guard);
            if crate::transforms::optimize::non_function_guard(s).is_some()
                || next.is_some_and(|x| constructed_object(s, x).is_some())
            {
                break;
            }
            more.push(s.clone());
        }
        let copied = end;
        end += more.len();
        let census = |w: &mut Self, why: &'static str| {
            *w.census.entry(why).or_default() += 1;
            Some((start, end, None))
        };
        let Expression::Value(Value::Binding(Binding::Variable(v))) = x else {
            return census(self, "site: the guarded closure is not a variable");
        };
        let Some(slot) = v.slot.or_else(|| alias_slot(self.whole, &v.name)) else {
            log::trace!(target: "uninline", "F{}: `{}` in no slot", self.caller, v.name);
            return census(self, "site: the guarded closure is in no slot");
        };
        // The one function ever stored in the slot; of several, the one whose
        // scope chain holds every scope the copy reads.
        let stored: Vec<u32> = self
            .stored
            .get(&slot)
            .map(|set| set.iter().copied().collect())
            .unwrap_or_default();
        let candidates: Vec<u32> = if stored.len() == 1 {
            stored
        } else {
            stored
                .into_iter()
                .filter(|&c| {
                    let chain = (self.scope_chain)(c);
                    owners.iter().all(|o| chain.contains(o))
                })
                .collect()
        };
        let [callee] = candidates[..] else {
            log::trace!(target: "uninline", "F{}: `{}` slot {slot:?} holds {:?}, scopes {owners:?}", self.caller, v.name, self.stored.get(&slot));
            return census(self, "site: not one function in the slot");
        };
        let mut region = list[i + 1..=copied - tail.len()].to_vec();
        if owners.remove(&CALLEE_SCOPE) {
            let Some(&on) = (self.scope_chain)(callee).first() else {
                return census(self, "site: the callee's scope is not known");
            };
            let mut on_scope = OnScope(on);
            for s in region.iter_mut().chain(&mut tail).chain(&mut more) {
                on_scope.visit_statement(s);
            }
            owners.insert(on);
        }
        Some((
            start,
            end,
            Some(Site {
                caller: self.caller,
                ordinal: 0,
                callee_expr: x.clone(),
                callee,
                scopes: owners,
                guard: list[i].clone(),
                region,
                forward: forwarded_slots(&list[..start], self.owners),
                construct,
                tail,
                more,
            }),
        ))
    }
}

fn is_var(e: &Expression, name: &str) -> bool {
    matches!(e, Expression::Value(Value::Binding(Binding::Variable(v))) if v.name == name && v.slot.is_none())
}

// A statement past the copy that cannot be the constructor's: it creates a
// closure (whose sites the walk counts) or reads the caller's `this`.
fn unmovable_store(s: &Statement) -> bool {
    unmovable(std::slice::from_ref(s)).is_some_and(|w| w != "site: returns from the caller")
}

// `obj = Object.create(f.prototype)` (from CreateThisForNew, `f` the guarded
// closure): the object variable and its declaration's kind.
fn constructed_object(s: &Statement, callee: &Expression) -> Option<(Var, Option<VarKind>)> {
    let (var, value, kind) = match s {
        Statement::Let { name, value, kind } => (name, value, Some(*kind)),
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(name)),
            value,
        } => (name, value, None),
        _ => return None,
    };
    if var.slot.is_some() {
        return None;
    }
    let Expression::Call {
        callee: f,
        arguments,
    } = value
    else {
        return None;
    };
    let [Expression::Member {
        object,
        property: crate::ir::PropertyKey::Ident(p),
        ..
    }] = &arguments[..]
    else {
        return None;
    };
    let is_object_create = matches!(f.as_ref(), Expression::Member {
        object: o,
        property: crate::ir::PropertyKey::Ident(c),
        ..
    } if c == "create" && match o.as_ref() {
        Expression::Value(Value::Binding(Binding::Variable(v))) => v.name == "Object",
        Expression::Member {
            object: g,
            property: crate::ir::PropertyKey::Ident(n),
            ..
        } => n == "Object" && matches!(g.as_ref(), Expression::Value(Value::Global)),
        _ => false,
    });
    let same = |a: &Expression, b: &Expression| match (a, b) {
        (
            Expression::Value(Value::Binding(Binding::Variable(a))),
            Expression::Value(Value::Binding(Binding::Variable(b))),
        ) => a.name == b.name || (a.slot.is_some() && a.slot == b.slot),
        _ => a == b,
    };
    (is_object_create && p == "prototype" && same(object, callee)).then(|| (var.clone(), kind))
}

// Reads of the constructed object become `this`.
fn read_object_as_this(region: &mut [Statement], name: &str) {
    struct R<'n>(&'n str);
    impl MutVisitor for R<'_> {
        fn visit_expression(&mut self, e: &mut Expression) {
            if is_var(e, self.0) {
                *e = Expression::Value(Value::This);
                return;
            }
            self.walk_expression(e);
        }
    }
    let mut r = R(name);
    for s in region.iter_mut() {
        r.visit_statement(s);
    }
}

// The slots of `owners` the statements before a copy leave equal to a local:
// `slot = local` with, after it, only guards and copies between locals or
// of constants (none of them calls anything that could write the slot).
fn forwarded_slots(before: &[Statement], owners: &BTreeSet<u32>) -> HashMap<String, Var> {
    let mut out: HashMap<String, Var> = HashMap::new();
    let mut written: BTreeSet<String> = BTreeSet::new();
    let plain = |e: &Expression| {
        matches!(
            e,
            Expression::Value(Value::Binding(Binding::Variable(_)))
                | Expression::Value(Value::Constant(_))
        )
    };
    for s in before.iter().rev() {
        if crate::transforms::optimize::non_function_guard(s).is_some() {
            continue;
        }
        match s {
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(t)),
                value: Expression::Value(Value::Binding(Binding::Variable(v))),
            } if t.slot.is_some_and(|x| owners.contains(&x.owner)) && v.slot.is_none() => {
                if !written.contains(&v.name) && !out.values().any(|w| w.slot == t.slot) {
                    out.entry(v.name.clone()).or_insert_with(|| t.clone());
                }
                written.insert(t.name.clone());
            }
            Statement::Let { name: t, value, .. } if plain(value) && t.slot.is_none() => {
                written.insert(t.name.clone());
            }
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(t)),
                value,
            } if plain(value) && t.slot.is_none() => {
                written.insert(t.name.clone());
            }
            _ => break,
        }
    }
    out
}

// Reads of a forwarded local become reads of its slot, unless the copy
// writes the local.
fn read_forwarded_slots(region: &mut [Statement], forward: &HashMap<String, Var>) {
    if forward.is_empty() {
        return;
    }
    let mut keep = forward.clone();
    struct W<'k>(&'k mut HashMap<String, Var>);
    impl<'a> Visitor<'a> for W<'_> {
        fn visit_statement(&mut self, s: &'a Statement) {
            if let Statement::Let { name, .. } = s {
                self.0.remove(&name.name);
            }
            self.walk_statement(s);
        }
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                self.0.remove(&v.name);
            }
            self.walk_assign_target(t);
        }
    }
    let mut w = W(&mut keep);
    for s in region.iter() {
        w.visit_statement(s);
    }
    struct R<'k>(&'k HashMap<String, Var>);
    impl MutVisitor for R<'_> {
        fn visit_expression(&mut self, e: &mut Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                if v.slot.is_none() {
                    if let Some(slot) = self.0.get(&v.name) {
                        *v = slot.clone();
                    }
                }
                return;
            }
            self.walk_expression(e);
        }
    }
    let mut r = R(&keep);
    for s in region.iter_mut() {
        r.visit_statement(s);
    }
}

// `alias = slotted` in the caller: the slot the alias copies.
fn alias_slot(whole: &[Statement], name: &str) -> Option<SlotRef> {
    struct A<'n> {
        name: &'n str,
        found: Option<SlotRef>,
    }
    impl<'a> Visitor<'a> for A<'_> {
        fn visit_statement(&mut self, s: &'a Statement) {
            let copy = match s {
                Statement::Let {
                    name,
                    value: Expression::Value(Value::Binding(Binding::Variable(v))),
                    ..
                } => Some((name, v)),
                Statement::Assign {
                    target: AssignTarget::Binding(Binding::Variable(name)),
                    value: Expression::Value(Value::Binding(Binding::Variable(v))),
                } => Some((name, v)),
                _ => None,
            };
            if let Some((name, v)) = copy {
                if name.name == self.name && v.slot.is_some() {
                    self.found = v.slot;
                }
            }
            self.walk_statement(s);
        }
    }
    let mut a = A { name, found: None };
    for s in whole {
        a.visit_statement(s);
    }
    a.found
}

// The off-chain scopes `s` reads or writes a slot of.
fn off_chain_reads(s: &Statement, owners: &BTreeSet<u32>) -> BTreeSet<u32> {
    let mut out = BTreeSet::new();
    for (_, slot) in crate::analysis::closure::stamps::var_refs(std::slice::from_ref(s)) {
        if let Some(slot) = slot.filter(|x| owners.contains(&x.owner)) {
            out.insert(slot.owner);
        }
    }
    out
}

// A site with its locals renamed to `__u{n}`, the caller's values it reads
// replaced by `Parameter(k)` (in order of first use), and its one live-out
// returned.
#[derive(Clone)]
struct Form {
    json: serde_json::Value,
    // The caller's value for each `Parameter(k)`.
    args: Vec<Expression>,
    // The local's name in the copy, for the body rebuilt from this site.
    names: Vec<String>,
    // The caller's variable the call's result goes to, and the kind of its
    // declaration when the copy declares it.
    live_out: Option<(Var, Option<VarKind>)>,
    // The copy ends `return <the callee's result>`.
    returns: bool,
    // How many statements of the site's region and constructor tail the
    // copy took; the rest are the caller's.
    taken: usize,
}

fn canonical(site: &Site, whole: &[Statement]) -> Result<Form, &'static str> {
    canonical_with(site, whole, site.region.len() + site.tail.len())
}

// The site with the first `taken` statements of its region and tail.
fn canonical_with(site: &Site, whole: &[Statement], taken: usize) -> Result<Form, &'static str> {
    let scope = &site.scopes;
    let mut region: Vec<Statement> = site
        .region
        .iter()
        .chain(&site.tail)
        .chain(&site.more)
        .take(taken)
        .cloned()
        .collect();
    drop_unread_copies(&mut region, whole);
    fold_plain_literals(&mut region, whole);
    read_forwarded_slots(&mut region, &site.forward);
    // A constructor's `return obj` is the `new`'s value.
    let returns_object = site.construct.as_ref().is_some_and(|(obj, _)| {
        matches!(region.last(), Some(Statement::Return(Some(e))) if is_var(e, &obj.name))
    });
    if returns_object {
        region.pop();
    }
    // `return f(x)` inlined: the copy ends returning the callee's result.
    let returns = returns_object || matches!(region.last(), Some(Statement::Return(Some(_))));
    let returns_value = returns && !returns_object;
    if let Some(why) = unmovable(&region[..region.len() - returns_value as usize]) {
        return Err(why);
    }
    if returns_value
        && unmovable(std::slice::from_ref(region.last().unwrap()))
            .is_some_and(|w| w != "site: returns from the caller")
    {
        return Err("site: the returned value cannot move");
    }
    if let Some((obj, _)) = &site.construct {
        read_object_as_this(&mut region, &obj.name);
    }
    // What the copy defines, in order, and what it reads before defining.
    let order = definitions_first(&region, scope);
    let defined: BTreeSet<String> = order.defined.iter().cloned().collect();
    if order.read_before_defined {
        return Err("site: reads a local before the copy defines it");
    }
    // A defined name read past the copy is its result.
    let total = reads(whole);
    let inside = reads(&region);
    let mut outs: Vec<&String> = order
        .defined
        .iter()
        .filter(|n| total.get(*n).copied().unwrap_or(0) > inside.get(*n).copied().unwrap_or(0))
        .collect();
    outs.dedup();
    let object_result = site.construct.is_some() && !returns_object;
    if outs.len() + returns as usize + object_result as usize > 1 {
        return Err("site: more than one result");
    }
    let live_out = match outs.first() {
        None if !returns => site.construct.clone(),
        None => None,
        Some(name) => {
            let (var, kind) = top_level_definition(&region, name)
                .ok_or("site: the result is not defined at the copy's top level")?;
            Some((var, kind))
        }
    };
    // Rename and abstract.
    let mut ab = Abstract {
        scope,
        defined: &defined,
        locals: HashMap::new(),
        names: Vec::new(),
        params: Vec::new(),
        param_of: HashMap::new(),
        failed: None,
    };
    ab.visit_statement_list(&mut region);
    if let Some(why) = ab.failed {
        return Err(why);
    }
    if let Some((var, _)) = live_out.as_ref().filter(|_| site.construct.is_none()) {
        let n = ab.local(&var.name);
        region.push(Statement::Return(Some(Expression::Value(Value::Binding(
            Binding::Variable(Var::free(n)),
        )))));
    }
    fold_returned_temporary(&mut region);
    let json = serde_json::to_value(&region).map_err(|_| "site: not serialisable")?;
    Ok(Form {
        json,
        args: ab.params,
        names: ab.names,
        live_out,
        returns,
        taken,
    })
}

// `const self = this` the lowering of a `new` leaves behind, or
// `const _document = document` before each use of the global, read nowhere: one
// of two equal bodies can have lost it already.
fn drop_unread_copies(region: &mut Vec<Statement>, whole: &[Statement]) {
    let total = reads(whole);
    let copy = |e: &Expression| match e {
        Expression::Value(Value::This) => true,
        Expression::Member {
            object,
            property: crate::ir::PropertyKey::Ident(_),
            ..
        } => matches!(object.as_ref(), Expression::Value(Value::Global)),
        _ => false,
    };
    fn strip(
        list: &mut Vec<Statement>,
        total: &HashMap<String, usize>,
        copy: &dyn Fn(&Expression) -> bool,
    ) {
        list.retain(|s| {
            let name = match s {
                Statement::Let { name, value, .. }
                | Statement::Assign {
                    target: AssignTarget::Binding(Binding::Variable(name)),
                    value,
                } if name.slot.is_none() && copy(value) => name,
                _ => return true,
            };
            total.get(&name.name).copied().unwrap_or(0) > 0
        });
        for s in list.iter_mut() {
            map_nested_bodies_mut(s, |mut b| {
                strip(&mut b, total, copy);
                b
            });
        }
    }
    strip(region, &total, &copy);
}

// Why the copy cannot move into another function, if it cannot: it returns,
// breaks or continues on the caller's behalf, reads the caller's `this`,
// `arguments` or `new.target`, waits, creates a closure (whose scope would
// change), or still holds a register.
fn unmovable(region: &[Statement]) -> Option<&'static str> {
    struct U(Option<&'static str>);
    impl<'a> Visitor<'a> for U {
        fn visit_statement(&mut self, s: &'a Statement) {
            match s {
                Statement::Return(_) => self.0 = Some("site: returns from the caller"),
                Statement::Break(_) | Statement::Continue(_) => {
                    self.0 = Some("site: breaks or continues")
                }
                Statement::Goto(_) | Statement::CondGoto { .. } => {
                    self.0 = Some("site: unstructured")
                }
                Statement::Class { .. } => self.0 = Some("site: declares a class"),
                _ => {}
            }
            self.walk_statement(s);
        }
        fn visit_expression(&mut self, e: &'a Expression) {
            match e {
                Expression::Value(Value::This | Value::Arguments | Value::NewTarget) => {
                    self.0 = Some("site: reads the caller's this or arguments")
                }
                Expression::Value(Value::Binding(
                    Binding::Register(_) | Binding::ClosureVar { .. },
                )) => self.0 = Some("site: holds a register"),
                Expression::Await(_) | Expression::Yield { .. } => self.0 = Some("site: waits"),
                Expression::Function { .. } => self.0 = Some("site: creates a closure"),
                _ => {}
            }
            self.walk_expression(e);
        }
    }
    let mut u = U(None);
    for s in region {
        u.visit_statement(s);
    }
    u.0
}

struct Order {
    defined: Vec<String>,
    read_before_defined: bool,
}

// The names the copy writes, in order, other than slots of `scope`'s; and
// whether it reads one of them before its first write (in evaluation order:
// a value before the name it is stored to).
fn definitions_first(region: &[Statement], scope: &BTreeSet<u32>) -> Order {
    struct D<'s> {
        scope: &'s BTreeSet<u32>,
        defined: Vec<String>,
        read: BTreeSet<String>,
        bad: bool,
    }
    impl D<'_> {
        fn define(&mut self, v: &Var) {
            if v.slot.is_some_and(|s| self.scope.contains(&s.owner)) {
                return;
            }
            // A slot of another scope: the caller's variable, which its
            // closures may read; it cannot become the callee's local.
            if v.slot.is_some() {
                self.bad = true;
            }
            if !self.defined.contains(&v.name) {
                if self.read.contains(&v.name) {
                    self.bad = true;
                }
                self.defined.push(v.name.clone());
            }
        }
    }
    impl<'a> Visitor<'a> for D<'_> {
        fn visit_statement(&mut self, s: &'a Statement) {
            match s {
                Statement::Let { name, value, .. } => {
                    self.visit_expression(value);
                    self.define(name);
                }
                Statement::Assign {
                    target: AssignTarget::Binding(Binding::Variable(v)),
                    value,
                } => {
                    self.visit_expression(value);
                    self.define(v);
                }
                Statement::Assign { target, value } => {
                    self.visit_expression(value);
                    self.visit_assign_target(target);
                }
                _ => self.walk_statement(s),
            }
        }
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                self.define(v);
                return;
            }
            self.walk_assign_target(t);
        }
        fn visit_binding_def(&mut self, name: &'a str) {
            let v = Var::free(name);
            self.define(&v);
        }
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                if !self.defined.contains(&v.name) {
                    self.read.insert(v.name.clone());
                }
            }
            self.walk_expression(e);
        }
    }
    let mut d = D {
        scope,
        defined: Vec::new(),
        read: BTreeSet::new(),
        bad: false,
    };
    for s in region {
        d.visit_statement(s);
    }
    // A name read first and written later is a live-in the copy updates.
    let bad = d.bad;
    Order {
        defined: d.defined,
        read_before_defined: bad,
    }
}

// Reads of each name in `stmts`.
fn reads(stmts: &[Statement]) -> HashMap<String, usize> {
    struct R(HashMap<String, usize>);
    impl<'a> Visitor<'a> for R {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                *self.0.entry(v.name.clone()).or_default() += 1;
            }
            self.walk_expression(e);
        }
        fn visit_statement(&mut self, s: &'a Statement) {
            // A class's methods are read where the class is.
            self.walk_statement(s);
        }
    }
    let mut r = R(HashMap::new());
    for s in stmts {
        r.visit_statement(s);
    }
    r.0
}

// Where the copy defines `name` at its top level: a `let` (with its kind) or
// an assignment.
fn top_level_definition(region: &[Statement], name: &str) -> Option<(Var, Option<VarKind>)> {
    for s in region {
        match s {
            Statement::Let { name: v, kind, .. } if v.name == name => {
                return Some((v.clone(), Some(*kind)));
            }
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(v)),
                ..
            } if v.name == name => return Some((v.clone(), None)),
            _ => {}
        }
    }
    None
}

struct Abstract<'d> {
    scope: &'d BTreeSet<u32>,
    defined: &'d BTreeSet<String>,
    locals: HashMap<String, String>,
    // The original name of `__u{n}`.
    names: Vec<String>,
    params: Vec<Expression>,
    param_of: HashMap<String, u32>,
    failed: Option<&'static str>,
}

impl Abstract<'_> {
    fn local(&mut self, name: &str) -> String {
        if let Some(n) = self.locals.get(name) {
            return n.clone();
        }
        let n = format!("__u{}", self.names.len());
        self.names.push(name.to_string());
        self.locals.insert(name.to_string(), n.clone());
        n
    }
    fn param(&mut self, key: String, value: Expression) -> Expression {
        let k = *self.param_of.entry(key).or_insert_with(|| {
            self.params.push(value);
            (self.params.len() - 1) as u32
        });
        Expression::Value(Value::Parameter(k))
    }
    fn rename(&mut self, v: &mut Var) {
        if v.slot.is_some_and(|s| self.scope.contains(&s.owner)) {
            v.local = None;
            return;
        }
        if self.defined.contains(&v.name) {
            let n = self.local(&v.name);
            *v = Var::free(n);
        } else {
            self.failed = Some("site: writes a variable of the caller");
        }
    }
}

impl MutVisitor for Abstract<'_> {
    fn visit_statement(&mut self, s: &mut Statement) {
        if let Statement::Let { name, value, .. } = s {
            self.visit_expression(value);
            self.rename(name);
            return;
        }
        self.walk_statement(s);
    }
    fn visit_binding_def(&mut self, name: &mut String) {
        if self.defined.contains(name.as_str()) {
            *name = self.local(name);
        }
    }
    fn visit_assign_target(&mut self, t: &mut AssignTarget) {
        if let AssignTarget::Binding(Binding::Variable(v)) = t {
            self.rename(v);
            return;
        }
        self.walk_assign_target(t);
    }
    fn visit_expression(&mut self, e: &mut Expression) {
        match e {
            Expression::Value(Value::Binding(Binding::Variable(v))) => {
                if v.slot.is_some_and(|s| self.scope.contains(&s.owner)) {
                    v.local = None;
                } else if self.defined.contains(&v.name) {
                    let n = self.local(&v.name);
                    *v = Var::free(n);
                } else {
                    let key = format!("v:{}", v.name);
                    let value = e.clone();
                    *e = self.param(key, value);
                }
                return;
            }
            Expression::Value(Value::Parameter(i)) => {
                let key = format!("p:{i}");
                let value = e.clone();
                *e = self.param(key, value);
                return;
            }
            _ => {}
        }
        self.walk_expression(e);
    }
}

// A callee's own body in the form `canonical` gives a site: locals renamed
// in order of first use, parameters left as they are, every slot kept.
fn callee_form(body: &[Statement]) -> Option<serde_json::Value> {
    let mut body = body.to_vec();
    let whole = body.clone();
    drop_unread_copies(&mut body, &whole);
    fold_plain_literals(&mut body, &whole);
    read_this_alias_as_this(&mut body);
    if unmovable_callee(&body) {
        return None;
    }
    let order = definitions_first(&body, &BTreeSet::new());
    let defined: BTreeSet<String> = order.defined.iter().cloned().collect();
    struct C<'d> {
        defined: &'d BTreeSet<String>,
        locals: HashMap<String, String>,
    }
    impl C<'_> {
        fn local(&mut self, name: &str) -> String {
            let n = self.locals.len();
            self.locals
                .entry(name.to_string())
                .or_insert_with(|| format!("__u{n}"))
                .clone()
        }
        fn var(&mut self, v: &mut Var) {
            if v.slot.is_some() {
                v.local = None;
            } else if self.defined.contains(&v.name) {
                let n = self.local(&v.name);
                *v = Var::free(n);
            }
        }
    }
    impl MutVisitor for C<'_> {
        fn visit_statement(&mut self, s: &mut Statement) {
            if let Statement::Let { name, value, .. } = s {
                self.visit_expression(value);
                self.var(name);
                return;
            }
            self.walk_statement(s);
        }
        fn visit_binding_def(&mut self, name: &mut String) {
            if self.defined.contains(name.as_str()) {
                *name = self.local(name);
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
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                self.var(v);
                return;
            }
            self.walk_expression(e);
        }
    }
    let mut c = C {
        defined: &defined,
        locals: HashMap::new(),
    };
    c.visit_statement_list(&mut body);
    // A trailing `return;` is the same as falling off the end.
    if matches!(
        body.last(),
        Some(Statement::Return(None))
            | Some(Statement::Return(Some(Expression::Value(Value::Constant(
                crate::ir::Constant::Undefined
            )))))
    ) {
        body.pop();
    }
    fold_returned_temporary(&mut body);
    serde_json::to_value(&body).ok()
}

// A callee whose body ends `if (c) { A } else { throw ... }` (a class-call
// check): its copy's `if` also holds the caller's code after the call,
// which only runs past the check. The `if` keeps A's length of its then
// branch and the rest follows it, the same program.
fn split_guarding_if(site: &Site, callee: &serde_json::Value) -> Option<Site> {
    let body = callee.as_array()?;
    let at = body.len().checked_sub(1)?;
    let keep = body[at].get("If")?.get("then_body")?.as_array()?.len();
    let mut s = site.clone();
    let Statement::If {
        then_body,
        else_body,
        ..
    } = s.region.get_mut(at)?
    else {
        return None;
    };
    if then_body.len() <= keep || !matches!(else_body.last(), Some(Statement::Throw(_))) {
        return None;
    }
    let rest = then_body.split_off(keep);
    let at = at + 1;
    s.region.splice(at..at, rest);
    Some(s)
}

// `self = this` at the top of a constructor, the alias written once: its
// reads are `this`, as the copy, whose object reads as `this`, has them.
fn read_this_alias_as_this(body: &mut Vec<Statement>) {
    let alias = body.iter().position(|s| {
        matches!(s,
            Statement::Let { name, value: Expression::Value(Value::This), .. }
            | Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(name)),
                value: Expression::Value(Value::This),
            } if name.slot.is_none())
    });
    let Some(i) = alias else { return };
    let (Statement::Let { name, .. }
    | Statement::Assign {
        target: AssignTarget::Binding(Binding::Variable(name)),
        ..
    }) = &body[i]
    else {
        return;
    };
    let name = name.name.clone();
    struct W<'n>(&'n str, usize);
    impl<'a> Visitor<'a> for W<'_> {
        fn visit_statement(&mut self, s: &'a Statement) {
            if let Statement::Let { name, .. } = s {
                self.1 += (name.name == self.0) as usize;
            }
            self.walk_statement(s);
        }
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                self.1 += (v.name == self.0) as usize;
            }
            self.walk_assign_target(t);
        }
    }
    let mut w = W(&name, 0);
    for s in body.iter() {
        w.visit_statement(s);
    }
    if w.1 != 1 {
        return;
    }
    body.remove(i);
    read_object_as_this(body, &name);
}

// `t = { a: x }; f(y, t)`, the literal read once and right after, is `f(y, { a: x })`:
// the callee and its copy differ in which has the local. Only values nothing the next
// statement runs could change: constants, parameters and locals.
fn fold_plain_literals(body: &mut Vec<Statement>, whole: &[Statement]) {
    fn plain(e: &Expression) -> bool {
        match e {
            Expression::Value(Value::Constant(_) | Value::Parameter(_)) => true,
            Expression::Value(Value::Binding(Binding::Variable(v))) => v.slot.is_none(),
            _ => false,
        }
    }
    struct Put<'a>(&'a str, Option<Expression>);
    impl MutVisitor for Put<'_> {
        fn visit_expression(&mut self, e: &mut Expression) {
            if is_var(e, self.0) {
                if let Some(value) = self.1.take() {
                    *e = value;
                }
                return;
            }
            self.walk_expression(e);
        }
    }
    let total = reads(whole);
    let mut i = 0;
    while i + 1 < body.len() {
        let (name, value) = match &body[i] {
            Statement::Let { name, value, .. }
            | Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(name)),
                value,
            } => (name, value),
            _ => {
                i += 1;
                continue;
            }
        };
        let literal = match value {
            Expression::Object { properties } => properties
                .iter()
                .all(|p| plain(&p.value) && !matches!(p.key, crate::ir::PropertyKey::Computed(_))),
            _ => false,
        };
        let next = std::slice::from_ref(&body[i + 1]);
        if !literal
            || name.slot.is_some()
            || total.get(&name.name).copied() != Some(1)
            || reads(next).get(&name.name).copied() != Some(1)
            || !matches!(
                next[0],
                Statement::Return(_)
                    | Statement::Expr(_)
                    | Statement::Let { .. }
                    | Statement::Assign { .. }
            )
        {
            i += 1;
            continue;
        }
        let (name, value) = (name.name.clone(), value.clone());
        let mut put = Put(&name, Some(value));
        put.visit_statement(&mut body[i + 1]);
        body.remove(i);
        i = i.saturating_sub(1);
    }
}

// `t = e; return t` with `t` read nowhere else is `return e`: the copy keeps
// the result in the caller's variable, the callee returns it directly.
fn fold_returned_temporary(body: &mut Vec<Statement>) {
    let n = body.len();
    if n < 2 {
        return;
    }
    let Statement::Return(Some(Expression::Value(Value::Binding(Binding::Variable(t))))) =
        &body[n - 1]
    else {
        return;
    };
    if t.slot.is_some() || reads(body).get(&t.name).copied() != Some(1) {
        return;
    }
    let value = match &body[n - 2] {
        Statement::Let { name, value, .. } if name.name == t.name && name.slot.is_none() => value,
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(name)),
            value,
        } if name.name == t.name && name.slot.is_none() => value,
        _ => return,
    };
    // A local defined once: a second write elsewhere would make it a
    // variable, not a temporary.
    let writes = body
        .iter()
        .filter(|s| top_level_definition(std::slice::from_ref(s), &t.name).is_some())
        .count();
    if writes != 1 {
        return;
    }
    let value = value.clone();
    body.truncate(n - 2);
    body.push(Statement::Return(Some(value)));
}

// A callee body may read `arguments` of its own; such a body is not matched
// (its copy reads the caller's, which `canonical` refuses anyway). One that
// reads `this` matches only a constructor's copy, whose object reads as
// `this`: a call's copy that reads the caller's `this` is refused before.
fn unmovable_callee(body: &[Statement]) -> bool {
    struct U(bool);
    impl<'a> Visitor<'a> for U {
        fn visit_expression(&mut self, e: &'a Expression) {
            if matches!(
                e,
                Expression::Value(Value::Arguments | Value::NewTarget)
                    | Expression::Function { .. }
            ) {
                self.0 = true;
            }
            self.walk_expression(e);
        }
    }
    let mut u = U(false);
    for s in body {
        u.visit_statement(s);
    }
    u.0
}

// The arguments that make the callee's body the site's copy: each callee
// parameter matched to the caller's value or the constant the inliner put
// in its place, consistently; every value the copy takes from the caller
// matched to a parameter. None when the two differ in any other way.
fn match_body(
    site: &serde_json::Value,
    callee: &serde_json::Value,
    site_args: &[Expression],
    arity: u32,
) -> Option<Vec<Expression>> {
    use serde_json::Value as J;
    fn param_of(v: &J) -> Option<u64> {
        v.get("Value")?.get("Parameter")?.as_u64()
    }
    fn walk(s: &J, c: &J, bound: &mut BTreeMap<u64, J>) -> bool {
        if let Some(i) = param_of(c) {
            if !is_value_leaf(s) {
                return false;
            }
            return match bound.get(&i) {
                Some(b) => b == s,
                None => {
                    bound.insert(i, s.clone());
                    true
                }
            };
        }
        // A slot is the same variable whatever each body calls it.
        let slot = |v: &J| v.get("slot").filter(|x| !x.is_null()).cloned();
        if let (Some(a), Some(b)) = (slot(s), slot(c)) {
            if s.get("name").is_some() && c.get("name").is_some() {
                return a == b;
            }
        }
        match (s, c) {
            (J::Object(a), J::Object(b)) => {
                a.len() == b.len()
                    && a.iter()
                        .all(|(k, v)| b.get(k).is_some_and(|w| walk(v, w, bound)))
            }
            (J::Array(a), J::Array(b)) => {
                a.len() == b.len() && a.iter().zip(b).all(|(v, w)| walk(v, w, bound))
            }
            _ => s == c,
        }
    }
    let mut bound: BTreeMap<u64, J> = BTreeMap::new();
    if !walk(site, callee, &mut bound) {
        return None;
    }
    // Every caller value must reach a parameter.
    let used: BTreeSet<u64> = bound.values().filter_map(param_of).collect();
    if (0..site_args.len() as u64).any(|k| !used.contains(&k)) {
        return None;
    }
    let n = bound.keys().max().map_or(0, |m| m + 1).max(arity as u64);
    let mut args = Vec::new();
    for i in 0..n {
        let e = match bound.get(&i) {
            None => Expression::Value(Value::Constant(crate::ir::Constant::Undefined)),
            Some(v) => match param_of(v) {
                Some(k) => site_args.get(k as usize)?.clone(),
                None => serde_json::from_value(v.clone()).ok()?,
            },
        };
        args.push(e);
    }
    // Trailing `undefined`s are the call's own default.
    while matches!(
        args.last(),
        Some(Expression::Value(Value::Constant(
            crate::ir::Constant::Undefined
        )))
    ) {
        args.pop();
    }
    Some(args)
}

// The body every form agrees on, with each value that differs between them
// (a constant here, a caller's value there) made a parameter after the
// forms' own; and each site's arguments. None when the forms differ in shape.
fn generalise(forms: &[&Form]) -> Option<(Vec<Statement>, Vec<Vec<Expression>>)> {
    let base = forms.iter().map(|f| f.args.len()).max().unwrap_or(0);
    let mut extra: Vec<Vec<serde_json::Value>> = Vec::new();
    let nodes: Vec<&serde_json::Value> = forms.iter().map(|f| &f.json).collect();
    let json = unify(&nodes, base, &mut extra)?;
    let mut body: Vec<Statement> = serde_json::from_value(json).ok()?;
    // Each site's arguments: its own values, then those of the generalised
    // positions.
    let mut args: Vec<Vec<Expression>> = Vec::new();
    for (s, f) in forms.iter().enumerate() {
        let mut a = f.args.clone();
        while a.len() < base {
            a.push(Expression::Value(Value::Constant(
                crate::ir::Constant::Undefined,
            )));
        }
        for column in &extra {
            let node = &column[s];
            let e: Expression = serde_json::from_value(node.clone()).ok()?;
            let e = match e {
                Expression::Value(Value::Parameter(k)) => f.args.get(k as usize)?.clone(),
                other => other,
            };
            a.push(e);
        }
        args.push(a);
    }
    // Locals take the first site's names back where nothing else uses them.
    restore_names(&mut body, &forms[0].names);
    Some((body, args))
}

fn is_value_leaf(v: &serde_json::Value) -> bool {
    v.get("Value")
        .is_some_and(|inner| inner.get("Constant").is_some() || inner.get("Parameter").is_some())
}

fn unify(
    nodes: &[&serde_json::Value],
    base: usize,
    extra: &mut Vec<Vec<serde_json::Value>>,
) -> Option<serde_json::Value> {
    use serde_json::Value as J;
    let first = nodes[0];
    if nodes.iter().all(|n| *n == first) {
        return Some(first.clone());
    }
    if nodes.iter().all(|n| is_value_leaf(n)) {
        let column: Vec<J> = nodes.iter().map(|n| (*n).clone()).collect();
        let k = match extra.iter().position(|c| *c == column) {
            Some(k) => k,
            None => {
                extra.push(column);
                extra.len() - 1
            }
        };
        let p = Expression::Value(Value::Parameter((base + k) as u32));
        return serde_json::to_value(p).ok();
    }
    match first {
        J::Object(map) => {
            let mut out = serde_json::Map::new();
            for (key, v) in map {
                let mut kids = vec![v];
                for n in &nodes[1..] {
                    let o = n.as_object()?;
                    if o.len() != map.len() {
                        return None;
                    }
                    kids.push(o.get(key)?);
                }
                out.insert(key.clone(), unify(&kids, base, extra)?);
            }
            Some(J::Object(out))
        }
        J::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for (i, v) in items.iter().enumerate() {
                let mut kids = vec![v];
                for n in &nodes[1..] {
                    let a = n.as_array()?;
                    if a.len() != items.len() {
                        return None;
                    }
                    kids.push(&a[i]);
                }
                out.push(unify(&kids, base, extra)?);
            }
            Some(J::Array(out))
        }
        _ => None,
    }
}

// `__u{n}` back to the name the first site gave the local, unless the body
// already uses that name for something else; then `{name}_2`.
fn restore_names(body: &mut [Statement], names: &[String]) {
    let used: BTreeSet<String> = crate::analysis::closure::stamps::var_refs(body)
        .into_iter()
        .map(|(n, _)| n.to_string())
        .filter(|n| !n.starts_with("__u"))
        .collect();
    let mut map: HashMap<String, String> = HashMap::new();
    let mut taken = used.clone();
    for (i, n) in names.iter().enumerate() {
        let mut name = n.clone();
        let mut k = 2;
        while taken.contains(&name) {
            name = format!("{n}_{k}");
            k += 1;
        }
        taken.insert(name.clone());
        map.insert(format!("__u{i}"), name);
    }
    struct R<'m>(&'m HashMap<String, String>);
    impl MutVisitor for R<'_> {
        fn visit_statement(&mut self, s: &mut Statement) {
            if let Statement::Let { name, .. } = s {
                if let Some(n) = self.0.get(&name.name) {
                    name.name = n.clone();
                }
            }
            self.walk_statement(s);
        }
        fn visit_binding_def(&mut self, name: &mut String) {
            if let Some(n) = self.0.get(name.as_str()) {
                *name = n.clone();
            }
        }
        fn visit_expression(&mut self, e: &mut Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                if let Some(n) = self.0.get(&v.name) {
                    v.name = n.clone();
                }
            }
            self.walk_expression(e);
        }
        fn visit_assign_target(&mut self, t: &mut AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                if let Some(n) = self.0.get(&v.name) {
                    v.name = n.clone();
                }
            }
            self.walk_assign_target(t);
        }
    }
    let mut r = R(&map);
    for s in body.iter_mut() {
        r.visit_statement(s);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{BinaryOp, Constant, LocalRef};

    const SCOPE: u32 = 7;

    fn slot(name: &str, slot: u32) -> Expression {
        Expression::Value(Value::Binding(Binding::Variable(Var {
            name: name.into(),
            slot: Some(SlotRef { owner: SCOPE, slot }),
            local: None,
        })))
    }
    fn local(name: &str, f: u32, reg: u32) -> Var {
        Var {
            name: name.into(),
            slot: None,
            local: Some(LocalRef { function: f, reg }),
        }
    }
    fn read(v: &Var) -> Expression {
        Expression::Value(Value::Binding(Binding::Variable(v.clone())))
    }
    fn int(n: i32) -> Expression {
        Expression::Value(Value::Constant(Constant::Integer(n)))
    }
    fn site(caller: u32, region: Vec<Statement>) -> Site {
        Site {
            caller,
            ordinal: 0,
            callee_expr: Expression::Value(Value::Binding(Binding::Variable("f".into()))),
            callee: 9,
            scopes: BTreeSet::from([SCOPE]),
            guard: Statement::Comment("guard".into()),
            region,
            forward: HashMap::new(),
            construct: None,
            tail: Vec::new(),
            more: Vec::new(),
        }
    }

    // rrweb's `wrappedEmit`: each copy reads the callee's `o` and takes the
    // caller's local. One body, `o.emit(arg0)`, and each site's local as the
    // argument.
    #[test]
    fn copies_that_take_different_locals_share_one_body() {
        let a = local("obj", 1, 3);
        let b = local("event", 2, 5);
        let region = |v: &Var| {
            vec![Statement::Expr(Expression::call(
                Expression::member(slot("o", 0), "emit"),
                vec![read(v)],
            ))]
        };
        let (sa, sb) = (site(1, region(&a)), site(2, region(&b)));
        let fa = canonical(&sa, &sa.region).unwrap();
        let fb = canonical(&sb, &sb.region).unwrap();
        let (body, args) = generalise(&[&fa, &fb]).unwrap();
        assert_eq!(args, vec![vec![read(&a)], vec![read(&b)]]);
        let Statement::Expr(Expression::Call { arguments, .. }) = &body[0] else {
            panic!("{body:?}")
        };
        assert_eq!(arguments, &vec![Expression::Value(Value::Parameter(0))]);
    }

    // A constant the inliner folded in differs between the copies: it is a
    // parameter of the rebuilt body, and the result goes to each caller's
    // variable.
    #[test]
    fn a_folded_constant_that_differs_is_a_parameter() {
        let region = |t: &Var, n: i32| {
            vec![
                Statement::Let {
                    name: t.clone(),
                    value: Expression::binary(BinaryOp::Add, slot("id", 1), int(n)),
                    kind: VarKind::Const,
                },
                Statement::Assign {
                    target: AssignTarget::Binding(Binding::Variable(Var {
                        name: "id".into(),
                        slot: Some(SlotRef {
                            owner: SCOPE,
                            slot: 1,
                        }),
                        local: None,
                    })),
                    value: read(t),
                },
            ]
        };
        let (t1, t2) = (local("sum", 1, 1), local("next", 2, 1));
        let used_after = |t: &Var| Statement::Return(Some(read(t)));
        let s1 = site(1, region(&t1, 2));
        let s2 = site(2, region(&t2, 3));
        let mut w1 = s1.region.clone();
        w1.push(used_after(&t1));
        let mut w2 = s2.region.clone();
        w2.push(used_after(&t2));
        let f1 = canonical(&s1, &w1).unwrap();
        let f2 = canonical(&s2, &w2).unwrap();
        assert_eq!(
            f1.live_out.as_ref().map(|(v, _)| v.name.as_str()),
            Some("sum")
        );
        let (body, args) = generalise(&[&f1, &f2]).unwrap();
        assert_eq!(args, vec![vec![int(2)], vec![int(3)]]);
        assert!(matches!(body.last(), Some(Statement::Return(Some(_)))));
        // The local keeps the first site's name.
        assert!(matches!(&body[0], Statement::Let { name, .. } if name.name == "sum"));
    }

    // A copy that returns for the caller, or writes the caller's own slot,
    // does not move.
    #[test]
    fn a_copy_that_writes_the_callers_slot_stays() {
        let region = vec![Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(Var {
                name: "count".into(),
                slot: Some(SlotRef { owner: 1, slot: 0 }),
                local: None,
            })),
            value: slot("id", 1),
        }];
        let s = site(1, region);
        assert!(canonical(&s, &s.region).is_err());
    }

    // A callee that kept its body: the copy matches it with the constant the
    // inliner put in place of the parameter, which becomes the argument.
    #[test]
    fn a_copy_matches_the_body_the_callee_kept() {
        let callee = vec![Statement::Return(Some(Expression::binary(
            BinaryOp::Add,
            Expression::Value(Value::Parameter(0)),
            slot("base", 2),
        )))];
        let s = site(
            1,
            vec![Statement::Return(Some(Expression::binary(
                BinaryOp::Add,
                int(5),
                slot("base_renamed_here", 2),
            )))],
        );
        let form = canonical(&s, &s.region).unwrap();
        assert!(form.returns);
        let body = callee_form(&callee).unwrap();
        assert_eq!(
            match_body(&form.json, &body, &form.args, 1),
            Some(vec![int(5)])
        );
    }

    fn assign(target: Var, value: Expression) -> Statement {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(target)),
            value,
        }
    }
    fn slot_var(name: &str, slot: u32) -> Var {
        Var {
            name: name.into(),
            slot: Some(SlotRef { owner: SCOPE, slot }),
            local: None,
        }
    }

    // `id += 2` inlined twice: hermesc forwards the first sum to the second
    // copy, which reads the caller's local where the callee reads `id`. Read
    // as the slot, the two copies are one body.
    #[test]
    fn a_stored_local_read_by_the_next_copy_is_the_slot() {
        let first = local("sum", 1, 1);
        let before = vec![
            assign(
                first.clone(),
                Expression::binary(BinaryOp::Add, slot("id", 1), int(2)),
            ),
            assign(slot_var("id", 1), read(&first)),
        ];
        let forward = forwarded_slots(&before, &BTreeSet::from([SCOPE]));
        assert_eq!(forward.get("sum"), Some(&slot_var("id", 1)));
        let second = local("sum2", 1, 2);
        let mut s = site(
            1,
            vec![
                assign(
                    second.clone(),
                    Expression::binary(BinaryOp::Add, read(&first), int(2)),
                ),
                assign(slot_var("id", 1), read(&second)),
            ],
        );
        s.forward = forward;
        let mut whole = s.region.clone();
        whole.push(Statement::Return(Some(read(&second))));
        let form = canonical(&s, &whole).unwrap();
        assert!(form.args.is_empty(), "{:?}", form.args);
        // A call between the store and the copy could change the slot.
        let mut called = before.clone();
        called.insert(
            2,
            Statement::Expr(Expression::call(read(&local("f", 1, 9)), vec![])),
        );
        assert!(forwarded_slots(&called, &BTreeSet::from([SCOPE])).is_empty());
    }

    // An inlined `new`: the object made just before the guard is `this` in
    // the copy, and the stores into it that follow belong to the
    // constructor as far as its body goes.
    #[test]
    fn an_inlined_new_matches_the_constructor() {
        let obj = local("obj", 1, 4);
        let callee_var = Expression::Value(Value::Binding(Binding::Variable(slot_var("Queue", 0))));
        let made = Statement::Let {
            name: obj.clone(),
            value: Expression::call(
                Expression::member(
                    Expression::member(Expression::Value(Value::Global), "Object"),
                    "create",
                ),
                vec![Expression::member(callee_var.clone(), "prototype")],
            ),
            kind: VarKind::Const,
        };
        let construct = constructed_object(&made, &callee_var);
        assert_eq!(
            construct.as_ref().map(|(v, _)| v.name.as_str()),
            Some("obj")
        );
        let store = |p: &str, v: Expression| Statement::Assign {
            target: AssignTarget::Member {
                object: read(&obj),
                property: p.into(),
            },
            value: v,
        };
        let mut s = site(1, vec![store("limit", slot("limit", 3))]);
        s.construct = construct;
        s.tail = vec![
            store("items", Expression::Array { elements: vec![] }),
            store("extra", int(1)),
        ];
        let this_store = |p: &str, v: Expression| Statement::Assign {
            target: AssignTarget::Member {
                object: Expression::Value(Value::This),
                property: p.into(),
            },
            value: v,
        };
        let callee = vec![
            this_store("limit", slot("limit", 3)),
            this_store("items", Expression::Array { elements: vec![] }),
        ];
        let body = callee_form(&callee).unwrap();
        let whole = vec![made];
        // With every store after it the copy is not the body; with the one
        // the body has, it is.
        let all = canonical(&s, &whole).unwrap();
        assert_eq!(match_body(&all.json, &body, &all.args, 0), None);
        let one = canonical_with(&s, &whole, 2).unwrap();
        assert_eq!(match_body(&one.json, &body, &one.args, 0), Some(vec![]));
        assert!(matches!(&one.live_out, Some((v, Some(VarKind::Const))) if v.name == "obj"));
    }

    // TanStack's `continueFn?.()`: the copy of `f` holds the guard of the call
    // `f` makes, which the callee's body has too. The whole copy is one call.
    #[test]
    fn a_copy_that_holds_a_guard_is_one_call() {
        let of = |name: &str, slot| {
            Expression::Value(Value::Binding(Binding::Variable(Var {
                name: name.into(),
                slot: Some(SlotRef { owner: 5, slot }),
                local: None,
            })))
        };
        let guard = |x: Expression| Statement::If {
            condition: Expression::binary(
                BinaryOp::StrictNeq,
                Expression::Unary {
                    op: crate::ir::UnaryOp::TypeOf,
                    operand: Box::new(x),
                },
                Expression::Value(Value::Constant(Constant::String("function".into()))),
            ),
            then_body: vec![Statement::Throw(Expression::New {
                callee: Box::new(Expression::member(
                    Expression::Value(Value::Global),
                    "TypeError",
                )),
                arguments: vec![Expression::Value(Value::Constant(Constant::String(
                    "Trying to call a non-function".into(),
                )))],
            })],
            else_body: vec![],
        };
        let call = |callee: Expression| {
            Statement::Expr(Expression::Call {
                callee: Box::new(callee),
                arguments: vec![],
            })
        };
        let store = |slot, id| Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(Var {
                name: "s".into(),
                slot: Some(SlotRef { owner: 5, slot }),
                local: None,
            })),
            value: Expression::Function {
                id: crate::ir::FunctionId(id),
                name: None,
                is_arrow: true,
                is_async: false,
                is_generator: false,
                env: None,
            },
        };
        let resolve = || call(slot("resolve", 0));
        let mut all_ir = BTreeMap::from([
            (5, vec![store(0, 9), store(1, 8)]),
            (8, vec![Statement::Return(None)]),
            (9, vec![guard(of("g", 1)), resolve()]),
            (1, vec![guard(of("f", 0)), guard(of("g", 1)), resolve()]),
        ]);
        let stats = uninline_closure_calls(
            &mut all_ir,
            &UninlineInput {
                off_chain: &BTreeMap::from([(1, BTreeSet::from([SCOPE]))]),
                unplaced: &BTreeSet::new(),
                scope_chain: &|_| vec![SCOPE, 5],
                arity: &|_| Some(0),
                deleted: &|_| false,
            },
        );
        assert_eq!(stats.rewritten, 1);
        assert_eq!(all_ir[&1], vec![guard(of("f", 0)), call(of("f", 0))]);
    }
}
