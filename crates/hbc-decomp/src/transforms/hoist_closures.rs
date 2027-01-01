// Declare a closure once where hermesc creates it at every use.
//
// The optimizer turns a function declaration that never escapes into a fresh
// `CreateClosure` at each call site, so the bytecode literally reads
// `(function getRawTag(v) { ... })(x)` seventy times across a module. Rendered
// as written, every site embeds the whole body and the text of a big module
// grows with the number of sites rather than with the source.
//
// A function created in several places, or created only to be called on the
// spot under its own name, gets one declaration in the nearest scope shared
// by the sites (the common closure parent when there is one) and a plain
// name everywhere else. Anonymous one-off closures, callbacks passed once,
// stay as they are.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;

use crate::ir::{Binding, Expression, FunctionId, MutVisitor, Statement, Value, VarKind, Visitor};

// Where one function id shows up: the function holding the site, and whether
// the site is `(function ...)(...)`.
struct Site {
    holder: u32,
    iife: bool,
}

struct Shape {
    name: Option<String>,
    is_arrow: bool,
    is_async: bool,
    is_generator: bool,
}

pub fn hoist_repeated_closures(
    all_ir: &mut BTreeMap<u32, Vec<Statement>>,
    parent_of: &BTreeMap<u32, u32>,
    factories: &BTreeMap<u32, u32>,
    stay_at_sites: &BTreeSet<u32>,
) -> usize {
    hoist_repeated_closures_checked(all_ir, parent_of, factories, stay_at_sites, None)
}

// The same, refusing a hoist that takes a stamped slot out of the closure's
// reach when the closure context is known (IDENTITY_PLAN.md A3.0b step 2).
pub fn hoist_repeated_closures_checked(
    all_ir: &mut BTreeMap<u32, Vec<Statement>>,
    parent_of: &BTreeMap<u32, u32>,
    factories: &BTreeMap<u32, u32>,
    stay_at_sites: &BTreeSet<u32>,
    ctx: Option<&crate::analysis::closure::ClosureContext>,
) -> usize {
    use crate::pipeline::timing;
    let tt = timing::start("W16g/ collect sites");
    let mut refused_by_stamp = 0usize;
    let mut sites: BTreeMap<u32, Vec<Site>> = BTreeMap::new();
    let mut shapes: BTreeMap<u32, Shape> = BTreeMap::new();
    let mut own_objects: BTreeSet<u32> = BTreeSet::new();
    for (&holder, stmts) in all_ir.iter() {
        given_properties(stmts, &mut own_objects);
        let mut c = Collect {
            holder,
            sites: &mut sites,
            shapes: &mut shapes,
        };
        for s in stmts {
            c.visit_statement(s);
        }
    }

    // Strongly connected components of the creation graph. A function inside
    // a cycle (it creates a closure of itself, or of a function that creates
    // one of it back) can never be embedded in place: the renderer would
    // recurse through the cycle without end.
    tt.end();
    let tt = timing::start("W16g/ strongly connected");
    let mut by_name = called_by_name(&sites);
    let scc = strongly_connected(&sites, all_ir, &BTreeSet::new());
    // A built helper or a factory on a cycle is declared once and called by its name
    // (below), so what it creates is printed inside it: a function whose every
    // cycle goes through one is on none.
    let mut embedded = strongly_connected(&sites, all_ir, &by_name);
    tt.end();
    let tt = timing::start("W16g/ bound and read names per function");

    // The names each function reads or writes that it does not bind itself,
    // its nested functions included: what a hoisted copy would still need in
    // scope. A closure of `arrayPush` reading the holder's `index` and
    // `array` was declared once at the module level, out of their reach.
    let mut children: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for (&child, &parent) in parent_of {
        if all_ir.contains_key(&child) && all_ir.contains_key(&parent) {
            children.entry(parent).or_default().push(child);
        }
    }
    let reads = ctx.map(|ctx| Reads::new(ctx, all_ir, &children));
    let entered = match &reads {
        Some(reads) => declared_for_entries(&sites, &embedded, parent_of, reads),
        None => BTreeMap::new(),
    };
    if !entered.is_empty() {
        by_name.extend(entered.keys().copied());
        embedded = strongly_connected(&sites, all_ir, &by_name);
    }
    // For the capture check, by name only where there is no stamp (IDENTITY_PLAN.md
    // A3 step 3c): a stamped reference is a slot, which `slots_lost_by_hoist`
    // judges by identity, and a stamped write stores into an enclosing
    // variable rather than binding one. `refs_of` keeps every name read, for
    // choosing the binding's name.
    let mut bound_of: BTreeMap<u32, BTreeSet<String>> = BTreeMap::new();
    let mut refs_of: BTreeMap<u32, BTreeSet<String>> = BTreeMap::new();
    let mut unstamped_refs_of: BTreeMap<u32, BTreeSet<String>> = BTreeMap::new();
    // The names each body binds, without its own locals: `free_name` asks for
    // them for every hoisted function.
    let mut binds_of: BTreeMap<u32, BTreeSet<String>> = BTreeMap::new();
    let names_of = |fid: u32, stmts: &Vec<Statement>| {
        let mut bound = BTreeSet::new();
        let mut refs = BTreeSet::new();
        let mut unstamped = BTreeSet::new();
        {
            let mut b = Bound(&mut bound);
            let mut r = Refs(&mut refs, false);
            let mut u = Refs(&mut unstamped, true);
            for st in stmts {
                b.visit_statement(st);
                r.visit_statement(st);
                u.visit_statement(st);
            }
        }
        let binds = bound.clone();
        // A function's own locals are bound in it, declared or not: a
        // factory's parameters (SC2c) are read only by the function it
        // returns, with no declaration in the factory's body.
        {
            struct Own<'a>(u32, &'a mut BTreeSet<String>);
            impl<'b> Visitor<'b> for Own<'_> {
                fn visit_expression(&mut self, e: &'b crate::ir::Expression) {
                    if let crate::ir::Expression::Value(crate::ir::Value::Binding(
                        Binding::Variable(v),
                    )) = e
                    {
                        if v.slot.is_none() && v.local.is_some_and(|l| l.function == self.0) {
                            self.1.insert(v.name.clone());
                        }
                    }
                    self.walk_expression(e);
                }
            }
            let mut own = BTreeSet::new();
            // The function and its direct children: `children` holds exactly the
            // `parent_of` entries whose both ends have IR, as the scan over every
            // function did, and `own` is a set, so the order is immaterial.
            let kids = children.get(&fid).map(Vec::as_slice).unwrap_or(&[]);
            for g in std::iter::once(&fid).chain(kids) {
                if let Some(body) = all_ir.get(g) {
                    let mut o = Own(fid, &mut own);
                    for st in body {
                        o.visit_statement(st);
                    }
                }
            }
            bound.extend(own);
        }
        (fid, binds, bound, refs, unstamped)
    };
    let names: Vec<_> = {
        use rayon::prelude::*;
        let all_ir = &*all_ir;
        all_ir.par_iter().map(|(&f, s)| names_of(f, s)).collect()
    };
    for (fid, binds, bound, refs, unstamped) in names {
        binds_of.insert(fid, binds);
        bound_of.insert(fid, bound);
        refs_of.insert(fid, refs);
        unstamped_refs_of.insert(fid, unstamped);
    }
    tt.end();
    let tt = timing::start("W16g/ free names");
    let mut free_memo: BTreeMap<u32, BTreeSet<String>> = BTreeMap::new();
    for &fid in sites.keys() {
        free_names(
            fid,
            &children,
            &unstamped_refs_of,
            &bound_of,
            &mut free_memo,
            0,
        );
    }

    tt.end();
    let tt = timing::start("W16g/ plan");
    // function id -> (scopes that declare it, binding name)
    let mut plan: BTreeMap<u32, (Vec<u32>, String)> = BTreeMap::new();
    // scope -> names this pass already gave out there. Three different
    // helpers all named `T` must not all become `T2`.
    let mut planned: BTreeMap<u32, BTreeSet<String>> = BTreeMap::new();
    let maker_of = makers(&sites, all_ir);
    for (&fid, found) in &sites {
        if factories.contains_key(&fid) {
            continue;
        }
        let shape = &shapes[&fid];
        let full = &scc;
        let named_iife = found.iter().any(|s| s.iife) && shape.name.is_some();
        let scc = if by_name.contains(&fid) {
            &scc
        } else {
            &embedded
        };
        let cyclic = scc.cyclic.contains(&scc.component[&fid]);
        if found.len() < 2 && !named_iife && !cyclic {
            log::trace!(target: "hoist", "W16g leaves F{fid}: {} sites, not cyclic", found.len());
            continue;
        }
        // Created on a block environment: each site reads its own block's
        // bindings, which a declaration outside the block cannot reach. The
        // checks below walk only the functions between a site and the
        // declaring scope, never the blocks inside one. Likewise a shared
        // function, each of whose creators renders its own copy.
        if stay_at_sites.contains(&fid) && !cyclic {
            log::trace!(target: "hoist", "W16g leaves F{fid}: stays at its sites");
            continue;
        }
        // Each creation is an object of its own, which the holder sets
        // properties on (d3's `function scale(x) { … }; scale.domain = …`):
        // declared once, every call would fill the same one.
        if own_objects.contains(&fid) && !cyclic {
            log::trace!(target: "hoist", "W16g leaves F{fid}: its creations get properties");
            continue;
        }
        // The declaration goes outside the function itself and outside its
        // cycle; inside, the name is in scope through the declaring ancestor.
        let own = scc.component[&fid];
        let mut holders: BTreeSet<u32> = found
            .iter()
            .map(|s| s.holder)
            .filter(|h| *h != fid && scc.component.get(h) != Some(&own))
            .collect();
        if let Some(all) = entered.get(&fid) {
            holders.extend(all.iter().copied());
        }
        // Another member of a factory's or a helper's cycle can be created
        // outside it, and has to see the name it calls: declared where every
        // entry to the cycle sees it, when nothing it reads is lost there.
        // Called only from inside the cycle, it is declared where the cycle is
        // entered, beside the ones it calls: its own parent can be further out
        // (Discord 5745's array `optional`).
        if by_name.contains(&fid) && cyclic {
            let entries: BTreeSet<u32> = scc
                .members(own)
                .filter_map(|m| sites.get(&m))
                .flatten()
                .map(|s| s.holder)
                .filter(|h| scc.component.get(h) != Some(&own))
                .collect();
            let wide = common_scope(&entries, parent_of, all_ir);
            let seen_from_all = || {
                let (Some(scope), Some(reads)) = (wide, &reads) else {
                    return false;
                };
                wide != common_scope(&holders, parent_of, all_ir)
                    && reads.slots_lost(fid, &[scope]).is_empty()
            };
            if holders.is_empty() || seen_from_all() {
                holders = entries;
            }
        }
        // A function that makes such a factory's function and that it makes in turn names the
        // factory too: declared further out, by the scope one of them closes over, it would not
        // see it (RxJS's `onNext`, made again in `mergeInternals`' `_loop_1`).
        let circle = full.component[&fid];
        if !by_name.contains(&fid) && full.members(circle).any(|m| by_name.contains(&m)) {
            let entries: BTreeSet<u32> = full
                .members(circle)
                .filter_map(|m| sites.get(&m))
                .flatten()
                .map(|s| s.holder)
                .filter(|h| full.component.get(h) != Some(&circle))
                .collect();
            let inner = common_scope(&entries, parent_of, all_ir);
            let now = common_scope(&holders, parent_of, all_ir);
            let deeper = |i: u32| {
                now.is_some_and(|n| {
                    std::iter::successors(Some(i), |c| parent_of.get(c).copied())
                        .skip(1)
                        .take(64)
                        .any(|p| p == n)
                })
            };
            if inner.is_some_and(deeper) {
                holders = entries;
            }
        }
        // A shared function is printed by each function that creates it: what it
        // makes is declared where all of them see it, not where the one its scope
        // is recorded under does (redux-saga's channels, whose `put` and `close`
        // each make the callback that ends a taker).
        if let (Some(ctx), false) = (ctx, cyclic) {
            holders = with_every_creator(holders, ctx, parent_of, all_ir);
        }
        // A function that reads nothing of its module can close over a scope of the
        // global function's (Ajv's `shouldUseGroup`). Its sites are in the module all
        // the same: declared in the global function, the name is in no module's reach.
        let mut up = parent_of;
        let mut shared = common_scope(&holders, parent_of, all_ir);
        if shared.is_some_and(|s| !parent_of.contains_key(&s) && !holders.contains(&s)) {
            let made = common_scope(&holders, &maker_of, all_ir);
            if made.is_some_and(|m| parent_of.contains_key(&m)) {
                (up, shared) = (&maker_of, made);
            }
        }
        let scopes: Vec<u32> = match shared {
            Some(scope) if scc.component.get(&scope) != Some(&own) => vec![scope],
            // No shared ancestor is known: declare in every holder. That keeps
            // one copy per holder, which is finite, where a cycle is not.
            _ if !holders.is_empty() => holders.iter().copied().collect(),
            _ => {
                let parents: BTreeSet<u32> = scc
                    .members(own)
                    .filter_map(|m| parent_of.get(&m).copied())
                    .filter(|p| all_ir.contains_key(p) && scc.component.get(p) != Some(&own))
                    .collect();
                match common_scope(&parents, parent_of, all_ir) {
                    Some(scope) => vec![scope],
                    // Nothing outside the cycle refers to it: the names stay
                    // free and the members are rendered on their own.
                    None if cyclic => Vec::new(),
                    None => {
                        log::trace!(target: "hoist", "W16g leaves F{fid}: no scope for holders {holders:?}");
                        continue;
                    }
                }
            }
        };
        // A hoisted declaration must not leave behind a function whose
        // locals the closure captures. Between each holder and the scope
        // that declares it, no function on the way may bind a free name of
        // the closure. A cycle keeps its hoist regardless: embedding it never
        // ends, and a broken capture is the lesser evil there.
        if !cyclic {
            let free = free_memo.get(&fid).cloned().unwrap_or_default();
            let captures_on_the_way = found.iter().any(|site| {
                scopes.iter().any(|&scope| {
                    let mut cur = site.holder;
                    let mut hops = 0;
                    while cur != scope && hops < 64 {
                        if bound_of
                            .get(&cur)
                            .is_some_and(|b| b.iter().any(|n| free.contains(n)))
                        {
                            return true;
                        }
                        match up.get(&cur) {
                            Some(&p) => cur = p,
                            None => break,
                        }
                        hops += 1;
                    }
                    false
                })
            });
            if captures_on_the_way {
                log::trace!(target: "hoist", "W16g keeps F{fid} at its sites: a function on the way binds one of {free:?}");
                continue;
            }
            // The same by identity: no slot the closure or a function nested
            // in it names may be one the declaring scope cannot see.
            if let Some(reads) = &reads {
                let ctx = reads.ctx;
                // Out of a shared function it would be declared by one of
                // that function's creators and read by all of them.
                // By where functions are made, not by the scope each closes
                // over: a callback made in the shared one can close over the
                // creator's scope, past it.
                let leaves_shared = ctx.made_under_shared.contains(&fid) && {
                    let mut open: Vec<u32> = holders.iter().copied().collect();
                    let mut seen: BTreeSet<u32> = scopes.iter().copied().collect();
                    let mut found = false;
                    while let (false, Some(f)) = (found, open.pop()) {
                        if seen.insert(f) {
                            found = ctx.shared_creations.contains_key(&f);
                            open.extend(sites.get(&f).into_iter().flatten().map(|s| s.holder));
                        }
                    }
                    found
                };
                if leaves_shared {
                    log::trace!(target: "hoist", "W16g keeps F{fid} at its sites: {scopes:?} is outside a shared function");
                    continue;
                }
                let mut lost = reads.slots_lost(fid, &scopes);
                if !lost.is_empty() {
                    // One its only holder cannot see either is not lost by the move.
                    if let [site] = holders.iter().copied().collect::<Vec<_>>()[..] {
                        let before = reads.slots_lost(fid, &[site]);
                        lost.retain(|l| !before.contains(l));
                    }
                }
                if !lost.is_empty() {
                    refused_by_stamp += 1;
                    log::trace!(target: "hoist", "W16g keeps F{fid} at its sites: {scopes:?} cannot see {lost:?}");
                    continue;
                }
            }
        }
        let base = shape
            .name
            .as_deref()
            .filter(|n| crate::util::is_valid_identifier(n))
            .filter(|n| !crate::constants::is_reserved_word(n))
            .map(str::to_string)
            .or_else(|| {
                // A made function's number is nobody's.
                let of = ctx.filter(|_| CALLED_BY_NAME.contains(&fid))?;
                of.get_function_name(fid).map(str::to_string)
            })
            .unwrap_or_else(|| format!("f{fid}"));
        let mut check: BTreeSet<u32> = holders.clone();
        check.extend(scopes.iter().copied());
        check.insert(fid);
        // Every function between a holder and the declaring scope too: one that
        // binds the name would hide the declaration from the site below it
        // (IDENTITY_PLAN.md A3 step 3c).
        for &holder in &holders {
            for &scope in &scopes {
                let mut cur = holder;
                let mut hops = 0;
                while cur != scope && hops < 64 {
                    check.insert(cur);
                    match up.get(&cur) {
                        Some(&p) => cur = p,
                        None => break,
                    }
                    hops += 1;
                }
            }
        }
        let mut taken: BTreeSet<String> = scopes
            .iter()
            .filter_map(|s| planned.get(s))
            .flatten()
            .cloned()
            .collect();
        // And every name those functions read: one they read from above the
        // scope would be hidden from them by the new declaration (3c).
        for f in &check {
            if *f != fid {
                if let Some(refs) = refs_of.get(f) {
                    taken.extend(refs.iter().cloned());
                }
            }
        }
        let name = free_name(base, &check, &taken, &binds_of);
        for scope in &scopes {
            planned.entry(*scope).or_default().insert(name.clone());
        }
        log::debug!(
            target: "hoist",
            "{fid} as {name}: holders {:?} scopes {scopes:?} cyclic {cyclic}",
            holders
        );
        plan.insert(fid, (scopes, name));
    }
    // A cycle member made at one site only, inside a member that is declared
    // outside the cycle, stays at that site: the declared member ends the
    // embedding (its sites in the cycle read its name), and the member at its
    // site keeps reading its creator's locals. Hoisted beside its creator it
    // reads them from where they are not declared (jQuery's `mightThrow`
    // reading `resolve`'s `that` / `args`, CoachRX's upload retry reading the
    // error callback's details: PARENT_CYCLES_PLAN.md §7). So does one made at its one
    // site inside a member that stays at its own (`_loop_1` in RxJS's `mergeInternals`,
    // whose scheduled callback reads its `bufferedValue`).
    let declared_outside = |f: u32| -> bool {
        let own = scc.component.get(&f);
        sites.get(&f).is_some_and(|found| {
            found
                .iter()
                .any(|s| s.holder != f && scc.component.get(&s.holder) != own)
        }) && plan.get(&f).is_some_and(|(scopes, _)| {
            !scopes.is_empty() && scopes.iter().all(|sc| scc.component.get(sc) != own)
        })
    };
    let one_holder = |fid: u32| -> Option<u32> {
        let [only] = sites.get(&fid)?.as_slice() else {
            return None;
        };
        let own = scc.component.get(&fid)?;
        (only.holder != fid
            && scc.cyclic.contains(own)
            && scc.component.get(&only.holder) == Some(own))
        .then_some(only.holder)
    };
    let at_site: Vec<u32> = plan
        .keys()
        .copied()
        .filter(|&fid| {
            std::iter::successors(one_holder(fid), |&f| one_holder(f))
                .take(plan.len() + 1)
                .any(declared_outside)
        })
        .collect();
    for fid in at_site {
        log::trace!(target: "hoist", "W16g leaves F{fid} at its one site: its creator in the cycle is declared outside it");
        plan.remove(&fid);
    }
    tt.end();
    if ctx.is_some() {
        log::debug!(target: "slots", "W16g relocation check: {refused_by_stamp} hoists refused by stamp");
    }
    if plan.is_empty() {
        return 0;
    }

    // One made identity per hoisted function, shared by its declarations and
    // every site (IDENTITY_PLAN.md A3 step 2.0): a binding the pass creates has
    // neither register nor slot.
    let vars: BTreeMap<u32, crate::ir::Var> = plan
        .iter()
        .map(|(&fid, (scopes, name))| {
            let at = scopes.first().copied().unwrap_or(fid);
            (
                fid,
                crate::ir::Var::with_local(name.clone(), crate::ir::LocalRef::made(at)),
            )
        })
        .collect();

    // Replace every site by the name.
    let by_holder: BTreeMap<u32, BTreeMap<u32, crate::ir::Var>> = {
        let mut m: BTreeMap<u32, BTreeMap<u32, crate::ir::Var>> = BTreeMap::new();
        for (&fid, found) in &sites {
            if let Some(var) = vars.get(&fid) {
                for s in found {
                    m.entry(s.holder).or_default().insert(fid, var.clone());
                }
            }
        }
        m
    };
    for (holder, names) in &by_holder {
        if let Some(stmts) = all_ir.get_mut(holder) {
            let mut r = Replace { names };
            r.visit_statement_list(stmts);
        }
    }

    // Declare once, at the top of the shared scope, in a stable order.
    let mut decls: BTreeMap<u32, Vec<Statement>> = BTreeMap::new();
    for (&fid, (scopes, _)) in &plan {
        let shape = &shapes[&fid];
        for scope in scopes {
            decls.entry(*scope).or_default().push(Statement::Let {
                name: vars[&fid].clone(),
                value: Expression::Function {
                    id: FunctionId(fid),
                    name: shape.name.clone(),
                    is_arrow: shape.is_arrow,
                    is_async: shape.is_async,
                    is_generator: shape.is_generator,
                    env: None,
                },
                kind: VarKind::Const,
            });
        }
    }
    for (scope, mut new_decls) in decls {
        if let Some(stmts) = all_ir.get_mut(&scope) {
            let mut body = std::mem::take(stmts);
            new_decls.append(&mut body);
            *stmts = new_decls;
        }
    }
    plan.len()
}

// What `slots_lost` asks of the context and of each body, kept from one question to
// the next: the functions in a module are nested in many of those asked about.
struct Reads<'a> {
    ctx: &'a crate::analysis::closure::ClosureContext,
    all_ir: &'a BTreeMap<u32, Vec<Statement>>,
    children: &'a BTreeMap<u32, Vec<u32>>,
    scopes: crate::analysis::closure::stamps::ScopeIndex,
    // Each body's stamped references.
    refs: RefCell<HashMap<u32, Rc<[NamedSlot<'a>]>>>,
}

type NamedSlot<'a> = (&'a str, Option<crate::ir::SlotRef>);

impl<'a> Reads<'a> {
    fn new(
        ctx: &'a crate::analysis::closure::ClosureContext,
        all_ir: &'a BTreeMap<u32, Vec<Statement>>,
        children: &'a BTreeMap<u32, Vec<u32>>,
    ) -> Self {
        Reads {
            ctx,
            all_ir,
            children,
            scopes: crate::analysis::closure::stamps::ScopeIndex::new(ctx),
            refs: RefCell::default(),
        }
    }

    fn of(&self, f: u32) -> Option<Rc<[NamedSlot<'a>]>> {
        let stmts = self.all_ir.get(&f)?;
        let mut kept = self.refs.borrow_mut();
        let refs = kept.entry(f).or_insert_with(|| {
            let refs = crate::analysis::closure::stamps::var_refs(stmts);
            refs.into_iter()
                .filter(|(_, slot)| slot.is_some())
                .collect()
        });
        Some(refs.clone())
    }

    // The stamped slots `fid` and the functions nested in it name that a
    // declaration in one of `scopes` could not see.
    fn slots_lost(&self, fid: u32, scopes: &[u32]) -> Vec<(String, crate::ir::SlotRef)> {
        use crate::analysis::closure::stamps;
        let mut subtree = vec![fid];
        let mut seen = HashSet::from([fid]);
        let mut i = 0;
        while i < subtree.len() && subtree.len() < 4096 {
            let kids = self.children.get(&subtree[i]).into_iter().flatten();
            subtree.extend(kids.copied().filter(|k| seen.insert(*k)));
            i += 1;
        }
        let inside: HashSet<u32> = (subtree.iter())
            .flat_map(|f| self.scopes.own_scopes(*f))
            .collect();
        let reach: Vec<HashSet<u32>> = (scopes.iter())
            .map(|&to| stamps::reach_of(self.ctx, self.scopes.own_scopes(to), to))
            .collect();
        let mut lost = Vec::new();
        for refs in subtree.iter().filter_map(|f| self.of(*f)) {
            for reach in &reach {
                lost.extend(stamps::lost_outside(self.ctx, &refs, &inside, reach));
            }
        }
        lost
    }
}

struct Components {
    // function id -> component index
    component: BTreeMap<u32, usize>,
    // component index -> its members
    groups: Vec<Vec<u32>>,
    // components that contain a cycle: two or more members, or a self edge
    cyclic: BTreeSet<usize>,
}

impl Components {
    fn members(&self, c: usize) -> impl Iterator<Item = u32> + '_ {
        self.groups[c].iter().copied()
    }
}

// SC2c's factories and B3's helpers. Those on one cycle are declared side by
// side (ts-pattern's array `optional`, `select` and the helper of both).
const CALLED_BY_NAME: std::ops::Range<u32> = super::creation_factory::FIRST_FACTORY_ID..0x4000_0000;

// Those, and every function called at one of several places it is created: an
// original B2 found the copies of (Discord's `containsMatchingNode`). It is
// declared once, so a closure it creates that calls it back is no cycle.
fn called_by_name(sites: &BTreeMap<u32, Vec<Site>>) -> BTreeSet<u32> {
    sites
        .iter()
        .filter(|(fid, found)| {
            CALLED_BY_NAME.contains(fid) || (found.len() > 1 && found.iter().any(|s| s.iife))
        })
        .map(|(&fid, _)| fid)
        .collect()
}

// B4a: a cycle entered at several members, from functions that do not see each
// other's declarations (Reanimated's `isInlineStyleTransform` and
// `hasInlineStyles`, one creating each of two callbacks). Each member declared
// where it is entered, the others would not be in scope there. One member that
// reads nothing of its creators and breaks the cycle is declared where every
// entry sees it; the rest are printed at their sites, inside it too.
// Member -> the functions outside the cycle that create any of its members.
fn declared_for_entries(
    sites: &BTreeMap<u32, Vec<Site>>,
    embedded: &Components,
    parent_of: &BTreeMap<u32, u32>,
    reads: &Reads<'_>,
) -> BTreeMap<u32, BTreeSet<u32>> {
    let all_ir = reads.all_ir;
    let mut out = BTreeMap::new();
    for &c in &embedded.cyclic {
        let group: BTreeSet<u32> = embedded.members(c).collect();
        let outside = |m: u32| -> BTreeSet<u32> {
            let found = sites.get(&m).into_iter().flatten().map(|s| s.holder);
            found.filter(|h| !group.contains(h)).collect()
        };
        let entries: Vec<BTreeSet<u32>> = group
            .iter()
            .map(|&m| outside(m))
            .filter(|h| !h.is_empty())
            .collect();
        let scopes: BTreeSet<Option<u32>> = entries
            .iter()
            .map(|h| common_scope(h, parent_of, all_ir))
            .collect();
        if scopes.len() < 2 {
            continue;
        }
        let all: BTreeSet<u32> = entries.into_iter().flatten().collect();
        let Some(scope) = common_scope(&all, parent_of, all_ir) else {
            continue;
        };
        let chosen = group.iter().copied().find(|&m| {
            !group.contains(&scope)
                && breaks_cycle(&group, m, sites)
                && reads.slots_lost(m, &[scope]).is_empty()
        });
        log::trace!(target: "slots", "W16g cycle {group:?} entered from {all:?}: {chosen:?} declared in F{scope}");
        if let Some(m) = chosen {
            out.insert(m, all);
        }
    }
    out
}

// Whether no cycle is left in `group` without `gone`.
fn breaks_cycle(group: &BTreeSet<u32>, gone: u32, sites: &BTreeMap<u32, Vec<Site>>) -> bool {
    let mut left: BTreeSet<u32> = group.iter().copied().filter(|&m| m != gone).collect();
    // Take away whatever nothing left creates, until nothing is or none can be.
    while !left.is_empty() {
        let free: Vec<u32> = left
            .iter()
            .copied()
            .filter(|m| {
                let found = sites.get(m).into_iter().flatten();
                !found.into_iter().any(|s| left.contains(&s.holder))
            })
            .collect();
        if free.is_empty() {
            return false;
        }
        for m in free {
            left.remove(&m);
        }
    }
    true
}

// Tarjan's algorithm, iterative, over the graph whose edges go from a holder
// to every function it creates, but those in `past`.
fn strongly_connected(
    sites: &BTreeMap<u32, Vec<Site>>,
    all_ir: &BTreeMap<u32, Vec<Statement>>,
    past: &BTreeSet<u32>,
) -> Components {
    let mut edges: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    let mut self_edge: BTreeSet<u32> = BTreeSet::new();
    for (&fid, found) in sites {
        if past.contains(&fid) {
            continue;
        }
        for s in found {
            if s.holder == fid {
                self_edge.insert(fid);
            }
            edges.entry(s.holder).or_default().push(fid);
        }
    }
    let nodes: Vec<u32> = all_ir.keys().copied().collect();
    let mut index: BTreeMap<u32, usize> = BTreeMap::new();
    let mut low: BTreeMap<u32, usize> = BTreeMap::new();
    let mut on_stack: BTreeSet<u32> = BTreeSet::new();
    let mut stack: Vec<u32> = Vec::new();
    let mut component: BTreeMap<u32, usize> = BTreeMap::new();
    let mut groups: Vec<Vec<u32>> = Vec::new();
    let mut next = 0usize;
    let empty: Vec<u32> = Vec::new();
    for &root in &nodes {
        if index.contains_key(&root) {
            continue;
        }
        // (node, position in its edge list)
        let mut work: Vec<(u32, usize)> = vec![(root, 0)];
        index.insert(root, next);
        low.insert(root, next);
        next += 1;
        stack.push(root);
        on_stack.insert(root);
        while let Some(&mut (v, ref mut i)) = work.last_mut() {
            let out = edges.get(&v).unwrap_or(&empty);
            if *i < out.len() {
                let w = out[*i];
                *i += 1;
                if let std::collections::btree_map::Entry::Vacant(slot) = index.entry(w) {
                    slot.insert(next);
                    low.insert(w, next);
                    next += 1;
                    stack.push(w);
                    on_stack.insert(w);
                    work.push((w, 0));
                } else if on_stack.contains(&w) {
                    let lw = index[&w];
                    let lv = low[&v];
                    low.insert(v, lv.min(lw));
                }
                continue;
            }
            work.pop();
            if let Some(&(parent, _)) = work.last() {
                let lv = low[&v];
                let lp = low[&parent];
                low.insert(parent, lp.min(lv));
            }
            if low[&v] == index[&v] {
                let c = groups.len();
                let mut members = Vec::new();
                while let Some(w) = stack.pop() {
                    on_stack.remove(&w);
                    component.insert(w, c);
                    members.push(w);
                    if w == v {
                        break;
                    }
                }
                groups.push(members);
            }
        }
    }
    let cyclic: BTreeSet<usize> = groups
        .iter()
        .enumerate()
        .filter(|(_, g)| g.len() > 1 || g.iter().any(|m| self_edge.contains(m)))
        .map(|(c, _)| c)
        .collect();
    Components {
        component,
        groups,
        cyclic,
    }
}

// `holders`, and for each shared function between one of them and the scope they
// have in common, the functions that create it.
fn with_every_creator(
    mut holders: BTreeSet<u32>,
    ctx: &crate::analysis::closure::ClosureContext,
    parent_of: &BTreeMap<u32, u32>,
    all_ir: &BTreeMap<u32, Vec<Statement>>,
) -> BTreeSet<u32> {
    while let Some(scope) = common_scope(&holders, parent_of, all_ir) {
        let mut more: BTreeSet<u32> = BTreeSet::new();
        for &holder in &holders {
            let mut cur = holder;
            for _ in 0..64 {
                if cur == scope {
                    break;
                }
                if let Some(by) = ctx.shared_creations.get(&cur) {
                    more.extend(by.keys().filter(|g| all_ir.contains_key(g)));
                }
                match parent_of.get(&cur) {
                    Some(&p) => cur = p,
                    None => break,
                }
            }
        }
        let before = holders.len();
        holders.extend(more);
        if holders.len() == before {
            break;
        }
    }
    holders
}

// Each function's maker: the one whose body creates it, or the innermost function
// around all of them where several do. Not the scope it closes over, which can be
// further out than its maker.
fn makers(
    sites: &BTreeMap<u32, Vec<Site>>,
    all_ir: &BTreeMap<u32, Vec<Statement>>,
) -> BTreeMap<u32, u32> {
    let mut out: BTreeMap<u32, u32> = BTreeMap::new();
    let mut several: Vec<(u32, BTreeSet<u32>)> = Vec::new();
    for (&fid, found) in sites {
        let by: BTreeSet<u32> = found
            .iter()
            .map(|s| s.holder)
            .filter(|h| *h != fid)
            .collect();
        match by.len() {
            0 => {}
            1 => out.extend(by.first().map(|&h| (fid, h))),
            _ => several.push((fid, by)),
        }
    }
    // One made by several can be above another: again while that settles any.
    while !several.is_empty() {
        let before = several.len();
        several.retain(|(fid, by)| match common_scope(by, &out, all_ir) {
            Some(scope) if scope != *fid => {
                out.insert(*fid, scope);
                false
            }
            _ => true,
        });
        if several.len() == before {
            break;
        }
    }
    out
}

// The innermost function that contains every holder: a holder itself when
// there is one, else the closure parent they all share, walking up as far
// as the chain goes. A set with no common ancestor is left alone.
fn common_scope(
    holders: &BTreeSet<u32>,
    parent_of: &BTreeMap<u32, u32>,
    all_ir: &BTreeMap<u32, Vec<Statement>>,
) -> Option<u32> {
    let mut it = holders.iter();
    let first = *it.next()?;
    if holders.len() == 1 && all_ir.contains_key(&first) {
        return Some(first);
    }
    let mut chain: Vec<u32> = vec![first];
    let mut cur = first;
    while let Some(&p) = parent_of.get(&cur) {
        if chain.contains(&p) || chain.len() > 64 {
            break;
        }
        chain.push(p);
        cur = p;
    }
    for &h in it {
        let mut anc: Vec<u32> = vec![h];
        let mut cur = h;
        while let Some(&p) = parent_of.get(&cur) {
            if anc.contains(&p) || anc.len() > 64 {
                break;
            }
            anc.push(p);
            cur = p;
        }
        chain.retain(|c| anc.contains(c));
        if chain.is_empty() {
            return None;
        }
    }
    chain.into_iter().find(|c| all_ir.contains_key(c))
}

// A name none of the given functions already binds. The function's own name
// is preferred; a clash takes a numeric suffix.
fn free_name(
    base: String,
    check: &BTreeSet<u32>,
    taken: &BTreeSet<String>,
    binds_of: &BTreeMap<u32, BTreeSet<String>>,
) -> String {
    let is_bound = |name: &str| {
        taken.contains(name)
            || check
                .iter()
                .filter_map(|f| binds_of.get(f))
                .any(|b| b.contains(name))
    };
    if !is_bound(&base) {
        return base;
    }
    let mut n = 2;
    loop {
        let candidate = format!("{base}{n}");
        if !is_bound(&candidate) {
            return candidate;
        }
        n += 1;
    }
}

// The free names of `fid`: everything it or a function nested in it refers
// to, minus what it binds itself.
fn free_names(
    fid: u32,
    children: &BTreeMap<u32, Vec<u32>>,
    refs_of: &BTreeMap<u32, BTreeSet<String>>,
    bound_of: &BTreeMap<u32, BTreeSet<String>>,
    memo: &mut BTreeMap<u32, BTreeSet<String>>,
    depth: usize,
) -> BTreeSet<String> {
    if let Some(f) = memo.get(&fid) {
        return f.clone();
    }
    let mut free: BTreeSet<String> = refs_of.get(&fid).cloned().unwrap_or_default();
    if depth < 32 {
        if let Some(kids) = children.get(&fid) {
            for &kid in kids {
                free.extend(free_names(
                    kid,
                    children,
                    refs_of,
                    bound_of,
                    memo,
                    depth + 1,
                ));
            }
        }
    }
    if let Some(bound) = bound_of.get(&fid) {
        free.retain(|n| !bound.contains(n));
    }
    memo.insert(fid, free.clone());
    free
}

// Every variable name a body reads or writes.
// The names referred to; with `.1`, only references without a slot stamp.
struct Refs<'a>(&'a mut BTreeSet<String>, bool);

impl<'b> Visitor<'b> for Refs<'_> {
    fn visit_assign_target(&mut self, t: &'b crate::ir::AssignTarget) {
        if let crate::ir::AssignTarget::Binding(Binding::Variable(n)) = t {
            if !(self.1 && n.slot.is_some()) {
                self.0.insert(n.name.clone());
            }
        }
        self.walk_assign_target(t);
    }
    fn visit_expression(&mut self, e: &'b Expression) {
        if let Expression::Value(Value::Binding(Binding::Variable(n))) = e {
            if !(self.1 && n.slot.is_some()) {
                self.0.insert(n.name.clone());
            }
        }
        self.walk_expression(e);
    }
}

struct Bound<'a>(&'a mut BTreeSet<String>);

impl<'b> Visitor<'b> for Bound<'_> {
    fn visit_binding_def(&mut self, name: &'b str) {
        self.0.insert(name.to_string());
    }
    fn visit_assign_target(&mut self, t: &'b crate::ir::AssignTarget) {
        if let crate::ir::AssignTarget::Binding(Binding::Variable(n)) = t {
            // A store into a slot is not a binding of the function's own.
            if n.slot.is_none() {
                self.0.insert(n.name.clone());
            }
        }
        self.walk_assign_target(t);
    }
    fn visit_expression(&mut self, e: &'b Expression) {
        // A function id is fine to see again; its body is separate IR.
        self.walk_expression(e);
    }
}

// The functions `stmts` create into a variable whose properties they then set
// (`f.a = 1`, `f.prototype.b = …`).
fn given_properties(stmts: &[Statement], out: &mut BTreeSet<u32>) {
    use crate::ir::{AssignTarget, Var};
    #[derive(Default)]
    struct V {
        made: Vec<(Var, u32)>,
        filled: Vec<Var>,
    }
    impl V {
        fn bind(&mut self, v: &Var, value: &Expression) {
            if let Expression::Function { id, .. } = value {
                self.made.push((v.clone(), id.0));
            }
        }
    }
    impl<'b> Visitor<'b> for V {
        fn visit_statement(&mut self, s: &'b Statement) {
            match s {
                Statement::Let { name, value, .. } => self.bind(name, value),
                Statement::Assign {
                    target: AssignTarget::Binding(Binding::Variable(v)),
                    value,
                } => self.bind(v, value),
                Statement::Assign {
                    target: AssignTarget::Member { object, .. } | AssignTarget::Index { object, .. },
                    ..
                } => {
                    let mut root = object;
                    while let Expression::Member { object, .. } = root {
                        root = object;
                    }
                    if let Expression::Value(Value::Binding(Binding::Variable(v))) = root {
                        self.filled.push(v.clone());
                    }
                }
                _ => {}
            }
            self.walk_statement(s);
        }
    }
    let mut v = V::default();
    for s in stmts {
        v.visit_statement(s);
    }
    if v.filled.is_empty() {
        return;
    }
    out.extend(
        v.made
            .iter()
            .filter(|(m, _)| {
                v.filled
                    .iter()
                    .any(|f| f.name == m.name && f.slot == m.slot)
            })
            .map(|(_, id)| *id),
    );
}

struct Collect<'a> {
    holder: u32,
    sites: &'a mut BTreeMap<u32, Vec<Site>>,
    shapes: &'a mut BTreeMap<u32, Shape>,
}

impl Collect<'_> {
    fn record(&mut self, e: &Expression, iife: bool) {
        if let Expression::Function {
            id,
            name,
            is_arrow,
            is_async,
            is_generator,
            ..
        } = e
        {
            self.sites.entry(id.0).or_default().push(Site {
                holder: self.holder,
                iife,
            });
            self.shapes.entry(id.0).or_insert_with(|| Shape {
                name: name.clone(),
                is_arrow: *is_arrow,
                is_async: *is_async,
                is_generator: *is_generator,
            });
        }
    }
}

impl<'b> Visitor<'b> for Collect<'_> {
    // A class body is its own declaration of every method it holds; the
    // constructor seen there is not a site to hoist, and a hoisted copy of it
    // would bind the class name a second time.
    fn visit_statement(&mut self, s: &'b Statement) {
        if !matches!(s, Statement::Class { .. }) {
            self.walk_statement(s);
        }
    }
    fn visit_expression(&mut self, e: &'b Expression) {
        match e {
            Expression::Call { callee, arguments }
                if matches!(callee.as_ref(), Expression::Function { .. }) =>
            {
                self.record(callee, true);
                for a in arguments {
                    self.visit_expression(a);
                }
            }
            Expression::Function { .. } => self.record(e, false),
            _ => self.walk_expression(e),
        }
    }
}

struct Replace<'a> {
    names: &'a BTreeMap<u32, crate::ir::Var>,
}

impl MutVisitor for Replace<'_> {
    fn visit_statement(&mut self, s: &mut Statement) {
        if !matches!(s, Statement::Class { .. }) {
            self.walk_statement(s);
        }
    }
    fn visit_expression(&mut self, e: &mut Expression) {
        if let Expression::Function { id, .. } = e {
            if let Some(var) = self.names.get(&id.0) {
                *e = Expression::Value(Value::Binding(Binding::Variable(var.clone())));
                return;
            }
        }
        self.walk_expression(e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::Constant;

    fn func(id: u32, name: &str) -> Expression {
        Expression::Function {
            id: FunctionId(id),
            name: Some(name.into()),
            is_arrow: false,
            is_async: false,
            is_generator: false,
            env: None,
        }
    }

    fn iife(id: u32, name: &str) -> Statement {
        Statement::Expr(Expression::Call {
            callee: Box::new(func(id, name)),
            arguments: vec![Expression::constant(Constant::Integer(1))],
        })
    }

    #[test]
    fn sites_in_sibling_functions_declare_once_in_the_parent() {
        let mut all_ir = BTreeMap::new();
        all_ir.insert(1, vec![Statement::Return(None)]);
        all_ir.insert(2, vec![iife(9, "getRawTag")]);
        all_ir.insert(3, vec![iife(9, "getRawTag")]);
        let parent_of: BTreeMap<u32, u32> = [(2, 1), (3, 1), (9, 2)].into_iter().collect();
        let n =
            hoist_repeated_closures(&mut all_ir, &parent_of, &BTreeMap::new(), &BTreeSet::new());
        assert_eq!(n, 1);
        assert!(matches!(
            &all_ir[&1][0],
            Statement::Let { name, value: Expression::Function { id, .. }, .. }
                if name == "getRawTag" && id.0 == 9
        ));
        for holder in [2, 3] {
            let Statement::Expr(Expression::Call { callee, .. }) = &all_ir[&holder][0] else {
                panic!("call kept");
            };
            assert_eq!(
                **callee,
                Expression::Value(Value::Binding(Binding::Variable("getRawTag".into())))
            );
        }
    }

    // A module's functions that read nothing of it close over the global function's
    // scope: what they share is still declared in the module that makes them.
    #[test]
    fn sites_that_close_over_the_global_scope_declare_in_their_maker() {
        let mut all_ir = BTreeMap::new();
        all_ir.insert(0, vec![Statement::Expr(func(1, "factory"))]);
        all_ir.insert(
            1,
            vec![Statement::Expr(func(2, "a")), Statement::Expr(func(3, "b"))],
        );
        all_ir.insert(2, vec![iife(9, "getRawTag")]);
        all_ir.insert(3, vec![iife(9, "getRawTag")]);
        let parent_of: BTreeMap<u32, u32> = [(1, 0), (2, 0), (3, 0), (9, 0)].into_iter().collect();
        let n =
            hoist_repeated_closures(&mut all_ir, &parent_of, &BTreeMap::new(), &BTreeSet::new());
        assert_eq!(n, 1);
        assert!(matches!(
            &all_ir[&1][0],
            Statement::Let { value: Expression::Function { id, .. }, .. } if id.0 == 9
        ));
        assert_eq!(all_ir[&0].len(), 1);
    }

    // `put` (4) and `close` (5) are printed by both functions that create them (2 and
    // 3), and both make the callback 9: declared in 2, the copies in 3 cannot see it.
    #[test]
    fn what_shared_functions_make_is_declared_above_every_creator() {
        let mut all_ir = BTreeMap::new();
        let makes = |ids: &[u32]| -> Vec<Statement> {
            ids.iter().map(|&i| Statement::Expr(func(i, "f"))).collect()
        };
        all_ir.insert(1, makes(&[2, 3]));
        all_ir.insert(2, makes(&[4, 5]));
        all_ir.insert(3, makes(&[4, 5]));
        all_ir.insert(4, vec![iife(9, "end")]);
        all_ir.insert(5, vec![iife(9, "end")]);
        let parent_of: BTreeMap<u32, u32> = [(2, 1), (3, 1), (4, 2), (5, 2), (9, 1)]
            .into_iter()
            .collect();
        let mut ctx = crate::analysis::closure::ClosureContext::default();
        for shared in [4, 5] {
            let by = [2, 3].map(|g| (g, BTreeSet::new()));
            ctx.shared_creations.insert(shared, BTreeMap::from(by));
        }
        let n = hoist_repeated_closures_checked(
            &mut all_ir,
            &parent_of,
            &BTreeMap::new(),
            &BTreeSet::from([4, 5]),
            Some(&ctx),
        );
        assert_eq!(n, 1);
        assert!(matches!(
            &all_ir[&1][0],
            Statement::Let { value: Expression::Function { id, .. }, .. } if id.0 == 9
        ));
    }

    #[test]
    fn a_single_anonymous_callback_is_left_alone() {
        let mut all_ir = BTreeMap::new();
        all_ir.insert(
            1,
            vec![Statement::Expr(Expression::Call {
                callee: Box::new(Expression::Value(Value::Binding(Binding::Variable(
                    "map".into(),
                )))),
                arguments: vec![Expression::Function {
                    id: FunctionId(9),
                    name: None,
                    is_arrow: true,
                    is_async: false,
                    is_generator: false,
                    env: None,
                }],
            })],
        );
        let before = all_ir.clone();
        let n = hoist_repeated_closures(
            &mut all_ir,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &BTreeSet::new(),
        );
        assert_eq!(n, 0);
        assert_eq!(all_ir, before);
    }

    #[test]
    fn a_named_iife_in_one_function_is_declared_there() {
        let mut all_ir = BTreeMap::new();
        all_ir.insert(1, vec![iife(9, "sum")]);
        let n = hoist_repeated_closures(
            &mut all_ir,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &BTreeSet::new(),
        );
        assert_eq!(n, 1);
        assert_eq!(all_ir[&1].len(), 2);
        assert!(matches!(&all_ir[&1][0], Statement::Let { name, .. } if name == "sum"));
    }

    // hermesc inlined a factory twice: each copy builds a block environment
    // and creates F9 on it. Declared once, F9 would read neither copy's
    // binding, so both sites keep their closure.
    #[test]
    fn a_function_created_on_block_environments_stays_at_its_sites() {
        let mut all_ir = BTreeMap::new();
        all_ir.insert(
            1,
            vec![
                Statement::Expr(func(9, "wrap")),
                Statement::Expr(func(9, "wrap")),
            ],
        );
        let before = all_ir.clone();
        let block_created: BTreeSet<u32> = [9].into_iter().collect();
        let n = hoist_repeated_closures(
            &mut all_ir,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &block_created,
        );
        assert_eq!(n, 0);
        assert_eq!(all_ir, before);
        let n = hoist_repeated_closures(
            &mut all_ir,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &BTreeSet::new(),
        );
        assert_eq!(n, 1);
    }

    #[test]
    fn a_function_creating_itself_is_declared_outside_and_named_inside() {
        // F9 builds `{ optional: F9 }`; F1 (its parent) also creates F9 once.
        let mut all_ir = BTreeMap::new();
        all_ir.insert(1, vec![Statement::Expr(func(9, "optional"))]);
        all_ir.insert(
            9,
            vec![Statement::Return(Some(Expression::Object {
                properties: vec![crate::ir::ObjectProperty {
                    key: crate::ir::PropertyKey::Ident("optional".into()),
                    value: func(9, "optional"),
                }],
            }))],
        );
        let parent_of: BTreeMap<u32, u32> = [(9, 1)].into_iter().collect();
        let n =
            hoist_repeated_closures(&mut all_ir, &parent_of, &BTreeMap::new(), &BTreeSet::new());
        assert_eq!(n, 1);
        assert!(matches!(&all_ir[&1][0], Statement::Let { name, .. } if name == "optional"));
        let body = format!("{:?}", all_ir[&9]);
        assert!(
            !body.contains("Function"),
            "self reference became a name: {body}"
        );
    }

    #[test]
    fn a_two_member_cycle_is_declared_in_the_outside_holder() {
        // F1 creates F8; F8 creates F9; F9 creates F8. F8 and F9 form a cycle.
        let mut all_ir = BTreeMap::new();
        all_ir.insert(1, vec![Statement::Expr(func(8, "or"))]);
        all_ir.insert(8, vec![Statement::Expr(func(9, "optional"))]);
        all_ir.insert(9, vec![Statement::Expr(func(8, "or"))]);
        let parent_of: BTreeMap<u32, u32> = [(8, 1), (9, 8)].into_iter().collect();
        hoist_repeated_closures(&mut all_ir, &parent_of, &BTreeMap::new(), &BTreeSet::new());
        let body8 = format!("{:?}", all_ir[&8]);
        let body9 = format!("{:?}", all_ir[&9]);
        assert!(
            !body9.contains("Function"),
            "F9 no longer embeds F8: {body9}"
        );
        // F8 keeps at most the declaration of F9, never a site of itself.
        assert!(
            !body8.contains("FunctionId(8)"),
            "F8 no longer embeds itself: {body8}"
        );
        assert!(matches!(&all_ir[&1][0], Statement::Let { name, .. } if name == "or"));
    }

    #[test]
    fn two_helpers_with_one_name_get_distinct_bindings() {
        let mut all_ir = BTreeMap::new();
        all_ir.insert(1, vec![iife(8, "T"), iife(9, "T")]);
        hoist_repeated_closures(
            &mut all_ir,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &BTreeSet::new(),
        );
        let names: Vec<String> = all_ir[&1]
            .iter()
            .filter_map(|s| match s {
                Statement::Let { name, .. } => Some(name.name.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(names, vec!["T".to_string(), "T2".to_string()]);
    }

    fn hoisted_name(stmts: &[Statement]) -> String {
        stmts
            .iter()
            .find_map(|s| match s {
                Statement::Let {
                    name,
                    value: Expression::Function { .. },
                    ..
                } => Some(name.name.clone()),
                _ => None,
            })
            .expect("hoisted")
    }

    // A function between a holder and the declaring scope binds the name: the
    // holder's site would read that local, not the hoisted function (IDENTITY_PLAN.md
    // A3 step 3c).
    #[test]
    fn a_name_bound_between_a_holder_and_the_scope_is_not_taken() {
        let mut all_ir = BTreeMap::new();
        all_ir.insert(1, vec![Statement::Return(None)]);
        all_ir.insert(
            4,
            vec![Statement::Let {
                name: "getRawTag".into(),
                value: Expression::constant(Constant::Integer(0)),
                kind: VarKind::Let,
            }],
        );
        all_ir.insert(2, vec![iife(9, "getRawTag")]);
        all_ir.insert(3, vec![iife(9, "getRawTag")]);
        let parent_of: BTreeMap<u32, u32> = [(4, 1), (2, 4), (3, 1), (9, 2)].into_iter().collect();
        hoist_repeated_closures(&mut all_ir, &parent_of, &BTreeMap::new(), &BTreeSet::new());
        assert_ne!(hoisted_name(&all_ir[&1]), "getRawTag");
    }

    // A holder reads the name from above the declaring scope: a `const` of it
    // there would hide that variable from the holder (A3 step 3c).
    #[test]
    fn a_name_a_holder_reads_from_above_is_not_taken() {
        let read = || {
            Statement::Expr(Expression::Value(Value::Binding(Binding::Variable(
                "getRawTag".into(),
            ))))
        };
        let mut all_ir = BTreeMap::new();
        all_ir.insert(1, vec![Statement::Return(None)]);
        all_ir.insert(2, vec![iife(9, "getRawTag"), read()]);
        all_ir.insert(3, vec![iife(9, "getRawTag")]);
        let parent_of: BTreeMap<u32, u32> = [(2, 1), (3, 1), (9, 2)].into_iter().collect();
        hoist_repeated_closures(&mut all_ir, &parent_of, &BTreeMap::new(), &BTreeSet::new());
        assert_ne!(hoisted_name(&all_ir[&1]), "getRawTag");
    }

    #[test]
    fn a_name_the_scope_already_binds_takes_a_suffix() {
        let mut all_ir = BTreeMap::new();
        all_ir.insert(
            1,
            vec![
                Statement::Let {
                    name: "sum".into(),
                    value: Expression::constant(Constant::Integer(0)),
                    kind: VarKind::Let,
                },
                iife(9, "sum"),
            ],
        );
        hoist_repeated_closures(
            &mut all_ir,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &BTreeSet::new(),
        );
        assert!(matches!(&all_ir[&1][0], Statement::Let { name, .. } if name == "sum2"));
    }
    // A3.0b step 2: F9 reads holder F2's slot under a name F2 binds nowhere in
    // its text, so the check by name lets the hoist into F1 through; the stamp
    // says F1 cannot see that slot, and the hoist is refused. A slot of F1's
    // own goes with no objection.
    #[test]
    fn a_hoist_that_takes_a_stamped_slot_out_of_reach_is_refused() {
        use crate::analysis::closure::ClosureContext;
        let read = |owner: u32| {
            Statement::Expr(Expression::Value(Value::Binding(Binding::Variable(
                crate::ir::Var::with_slot("x", Some(crate::ir::SlotRef { owner, slot: 0 })),
            ))))
        };
        let parent_of: BTreeMap<u32, u32> = [(2, 1), (3, 1), (9, 2)].into_iter().collect();
        let mut ctx = ClosureContext::new();
        ctx.parent_function = parent_of.clone();
        for (owner, hoisted) in [(2, 0), (1, 1)] {
            let mut all_ir = BTreeMap::new();
            all_ir.insert(1, vec![Statement::Return(None)]);
            all_ir.insert(2, vec![iife(9, "getRawTag")]);
            all_ir.insert(3, vec![iife(9, "getRawTag")]);
            all_ir.insert(9, vec![read(owner)]);
            let mut unchecked = all_ir.clone();
            let n = hoist_repeated_closures(
                &mut unchecked,
                &parent_of,
                &BTreeMap::new(),
                &BTreeSet::new(),
            );
            assert_eq!(n, 1, "the check by name lets it through");
            let n = hoist_repeated_closures_checked(
                &mut all_ir,
                &parent_of,
                &BTreeMap::new(),
                &BTreeSet::new(),
                Some(&ctx),
            );
            assert_eq!(n, hoisted, "slot owned by F{owner}");
        }
    }
}
