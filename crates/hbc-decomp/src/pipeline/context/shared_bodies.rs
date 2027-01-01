// One body, several creators (S3_PARKED_ENV_PLAN.md S3.3).
//
// Hermes compiles a function once per source location, and hermesc inlines a
// small factory into each caller: one compiled inner function is then created
// by several functions, each on its own environment. Every creator renders
// the same body inline, but the body was named against one of them, so in the
// others it reads names that creator does not have (`sum` where the creator
// calls the slot `closure_1`), or worse, names that mean something else there.
//
// The fix is per creator, not per slot: each creator other than the one the
// body was named against gets a copy of the body (and of the nested functions
// that read the same scope) with the stamped slot references renamed to that
// creator's names, under a synthetic function id, and its own creation site
// points at the copy. Each creator keeps its own names and declarations, so
// creators that run at once never share a binding.
//
// One creator can also create it on several scopes: hermesc inlined the
// factory more than once into one function, and each inlined copy builds its
// own environment. Those scopes are live at once, so they first get names of
// their own (`separate_copy_names`, before anything reads the names), and
// each creation site, told apart by the environment it was created on
// (`Expression::Function::env`), gets the copy for its scope.
//
// A scope is left with the shared body, and counted, when the copy cannot be
// made faithfully: the creator names a slot twice, or a rename would land on a
// different variable.

use super::PipelineContext;
use crate::analysis::ClosureContext;
use crate::ir::{
    AssignTarget, Binding, Expression, FunctionId, MutVisitor, SlotRef, Statement, Value, Visitor,
};
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

// Synthetic function ids for the copies. Real ids are far below; block-scope
// ids count down from the top of the range.
pub(crate) const FIRST_VARIANT_ID: u32 = 0x4000_0000;

type Body = (Vec<String>, Vec<Statement>);

#[derive(Default)]
pub(super) struct Variants {
    // copy -> the function it copies.
    pub origin: BTreeMap<u32, u32>,
    // creator -> ((shared function, creation scope) -> its copy there).
    pub by_holder: BTreeMap<u32, BTreeMap<(u32, u32), u32>>,
    // creator -> what the shared bodies it renders write, as
    // `extra_writes_from_nested_bodies` counts it: a creator that is not the
    // body's parent, or that reads a copy under its own names, would
    // otherwise declare a slot the body assigns as `const`.
    pub writes: BTreeMap<u32, BTreeMap<String, usize>>,
    // creator -> variables of its own that nothing writes, or that only its
    // copies write and read
    // (a temporary hoisted out of an `__awaiter` generator): nothing in its
    // body says them, so nothing there declared them.
    pub undeclared: BTreeMap<u32, BTreeMap<String, SlotRef>>,
}

// The scope id a creation scope reference stands for, when it still exists.
fn owner_of(ctx: &ClosureContext, r: (u32, Option<u32>)) -> Option<u32> {
    ctx.known_scope_id(r)
}

// The scope a creation site in `g` creates `f` on: its only one there, or the
// one its environment tag names.
pub(super) fn site_owner(ctx: &ClosureContext, f: u32, g: u32, env: Option<u32>) -> Option<u32> {
    let Some(scopes) = ctx.shared_creations.get(&f).and_then(|c| c.get(&g)) else {
        // A family member `g` also creates directly (not a shared function
        // of its own: one of its creations is unplaced): the scope its
        // environment tag names.
        return match env? {
            0 => Some(g),
            l if l >= crate::ir::NESTED_ENV_LEVEL_BASE => ctx.block_index.get(&(g, l)).copied(),
            _ => None,
        };
    };
    let owners: BTreeSet<u32> = scopes.iter().filter_map(|r| owner_of(ctx, *r)).collect();
    if owners.len() == 1 {
        return owners.into_iter().next();
    }
    let owner = match env? {
        0 => g,
        l if l >= crate::ir::NESTED_ENV_LEVEL_BASE => *ctx.block_index.get(&(g, l))?,
        _ => return None,
    };
    owners.contains(&owner).then_some(owner)
}

impl PipelineContext {
    // Gives the creation scopes of a shared function names a copy of its body
    // can take: apart from each other within one creator (copies of an
    // inlined factory are live at once, and one name is one binding), and
    // apart from the body's own locals (a copy reading `warn` for the slot
    // would read the body's `let warn` instead). The scope the body was named
    // against keeps its names. Renames the stamped references in the IR and
    // the context's decided names, before anything downstream reads either.
    // Returns how many slots it renamed.
    pub(super) fn separate_copy_names(&mut self) -> usize {
        let Some(ctx) = self.closure_ctx.as_ref() else {
            return 0;
        };
        let mut renames: BTreeMap<SlotRef, String> = BTreeMap::new();
        let mut in_use_of: HashMap<u32, HashSet<String>> = HashMap::new();
        // The names the functions below a creator have for its slots. It need not
        // name such a slot itself: a helper's `let` read through the helper's
        // closure (esbuild's `__commonJS`, `obj3` in each body that asks for the
        // module).
        let mut named_below: Option<HashMap<u32, HashSet<String>>> = None;
        let factories = &self.registry.function_to_module;
        // Each shared function's creation scopes, those its family's names are for, and
        // the family's other names.
        type Family = (BTreeSet<(u32, u32)>, BTreeSet<u32>, HashSet<String>);
        let read = |f: u32, creators: &BTreeMap<u32, BTreeSet<(u32, Option<u32>)>>| {
            let all = creators
                .iter()
                .flat_map(|(&g, scopes)| scopes.iter().map(move |r| (g, *r)))
                .map(|(g, r)| Some((g, owner_of(ctx, r)?)))
                .collect::<Option<BTreeSet<(u32, u32)>>>()?;
            let scopes: HashSet<u32> = all.iter().map(|(_, o)| *o).collect();
            // The body and the nested functions it creates: what every
            // creation site renders.
            let mut family = vec![f];
            let mut seen = HashSet::from([f]);
            let mut i = 0;
            while i < family.len() {
                if let Some(b) = self.all_ir.get(&family[i]) {
                    for c in created(b) {
                        if !factories.contains_key(&c)
                            && self.all_ir.contains_key(&c)
                            && seen.insert(c)
                        {
                            family.push(c);
                        }
                    }
                }
                i += 1;
            }
            // The scope the body was named against keeps its names; every
            // other name the family uses is one a creation scope must not
            // have, or the copy for it would capture that variable.
            let mut named: BTreeSet<u32> = BTreeSet::new();
            let mut locals: HashSet<String> = HashSet::new();
            for id in &family {
                let body = &self.all_ir[id];
                for (name, slot) in slot_refs(body) {
                    match slot.filter(|s| scopes.contains(&s.owner)) {
                        Some(s) => {
                            named.insert(s.owner);
                        }
                        None => {
                            locals.insert(name.to_string());
                        }
                    }
                }
                locals.extend(bound_names(body));
            }
            Some((all, named, locals))
        };
        let families: Vec<Family> = (ctx.shared_creations.par_iter())
            .filter_map(|(&f, creators)| read(f, creators))
            .collect();
        for (all, named, locals) in families {
            let rep = (named.len() == 1).then(|| *named.iter().next().unwrap());
            let mut by_creator: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
            for &(g, owner) in &all {
                by_creator.entry(g).or_default().push(owner);
            }
            for (g, mut owners) in by_creator {
                owners.sort_by_key(|o| (Some(*o) != rep, *o));
                let Some(body) = self.all_ir.get(&g) else {
                    continue;
                };
                let in_use = in_use_of.entry(g).or_insert_with(|| {
                    let mut set: HashSet<String> = slot_refs(body)
                        .into_iter()
                        .map(|(n, _)| n.to_string())
                        .collect();
                    set.extend(bound_names(body));
                    set
                });
                let mut claimed: HashSet<String> = HashSet::new();
                for owner in owners {
                    for (slot, names) in owner_names(body, owner) {
                        let key = SlotRef { owner, slot };
                        let name = match renames.get(&key) {
                            Some(n) => n.clone(),
                            None if names.len() == 1 => names.into_iter().next().unwrap(),
                            None => continue,
                        };
                        if Some(owner) == rep
                            || (!locals.contains(&name) && claimed.insert(name.clone()))
                        {
                            claimed.insert(name);
                            continue;
                        }
                        let mut avoid: HashSet<String> = in_use.clone();
                        avoid.extend(locals.iter().cloned());
                        let below = named_below.get_or_insert_with(|| self.names_by_owner(ctx));
                        avoid.extend(below.get(&g).into_iter().flatten().cloned());
                        let fresh = fresh_name(&name, &avoid);
                        in_use.insert(fresh.clone());
                        claimed.insert(fresh.clone());
                        renames.insert(key, fresh);
                    }
                }
            }
        }
        if renames.is_empty() {
            return 0;
        }
        let n = renames.len();
        self.all_ir.par_iter_mut().for_each(|(_, stmts)| {
            RenameStamped { renames: &renames }.visit_statement_list(stmts);
        });
        if let Some(ctx) = self.closure_ctx.as_mut() {
            for (key, name) in &renames {
                if let Some(info) = ctx.function_closures.get_mut(&key.owner) {
                    info.names.insert(key.slot, name.clone());
                }
            }
        }
        log::debug!(target: "slots", "shared bodies: {n} creation-scope slots renamed apart");
        n
    }

    // Every name a body has for a slot, by the function whose scope it is.
    fn names_by_owner(&self, ctx: &ClosureContext) -> HashMap<u32, HashSet<String>> {
        let mut out: HashMap<u32, HashSet<String>> = HashMap::new();
        for body in self.all_ir.values() {
            for (name, slot) in slot_refs(body) {
                let Some(slot) = slot else { continue };
                let names = out.entry(ctx.scope_function(slot.owner)).or_default();
                if !names.contains(name) {
                    names.insert(name.to_string());
                }
            }
        }
        out
    }

    // INLINED_HELPERS_PLAN.md B0a, log only (`RUST_LOG=planb=debug`): each
    // shared function created on more than one scope, with its creators, its
    // creation scopes and the statements of its family (itself and what it
    // creates), ranked by what the copies past the first cost. Statements,
    // not printed lines: the copies are made later, at render.
    pub(super) fn log_shared_shapes(&self, prepared: &BTreeMap<u32, Body>) {
        if !log::log_enabled!(target: "planb", log::Level::Debug) {
            return;
        }
        let Some(ctx) = self.closure_ctx.as_ref() else {
            return;
        };
        struct Count(usize);
        impl<'a> Visitor<'a> for Count {
            fn visit_statement(&mut self, s: &'a Statement) {
                self.0 += 1;
                self.walk_statement(s);
            }
        }
        // (extra statements, function, creator functions, scopes, family size, statements per copy)
        let mut rows: Vec<(usize, u32, usize, usize, usize, usize)> = Vec::new();
        let mut no_body = 0usize;
        for (&f, creators) in &ctx.shared_creations {
            let scopes: usize = creators.values().map(BTreeSet::len).sum();
            if scopes < 2 {
                continue;
            }
            if !prepared.contains_key(&f) {
                no_body += 1;
                continue;
            }
            let family = descendants(f, prepared, &self.registry.function_to_module);
            let mut count = Count(0);
            for id in &family {
                for s in &prepared[id].1 {
                    count.visit_statement(s);
                }
            }
            let per_copy = count.0;
            rows.push((
                per_copy * (scopes - 1),
                f,
                creators.len(),
                scopes,
                family.len(),
                per_copy,
            ));
        }
        rows.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        let extra: usize = rows.iter().map(|r| r.0).sum();
        let copies: usize = rows.iter().map(|r| r.3).sum();
        log::debug!(
            target: "planb",
            "B0a shared functions on several scopes: {} ({no_body} without a body), {copies} creation scopes, {extra} statements in copies past the first",
            rows.len()
        );
        for (extra, f, creators, scopes, family, per_copy) in rows.iter().take(40) {
            let name = ctx.function_names.get(f).map_or("?", String::as_str);
            log::debug!(
                target: "planb",
                "B0a   F{f} {name}: {creators} creators, {scopes} scopes, family {family}, {per_copy} statements a copy, {extra} past the first"
            );
        }
    }

    // Makes the copies, adds them to `prepared`, and points each creator in
    // `prepared` at its copy. Module factories and orphan roots are prepared
    // elsewhere; `codegen_statements` points them through `by_holder`.
    pub(super) fn shared_body_variants(&self, prepared: &mut BTreeMap<u32, Body>) -> Variants {
        let mut out = Variants::default();
        let Some(ctx) = self.closure_ctx.as_ref() else {
            return out;
        };
        let mut census: BTreeMap<&'static str, usize> = BTreeMap::new();
        let mut factory_bodies: HashMap<u32, Vec<Statement>> = HashMap::new();
        let mut others_of: HashMap<(u32, u32), HashSet<String>> = HashMap::new();
        let mut stamps_of: HashMap<u32, HashMap<String, BTreeSet<SlotRef>>> = HashMap::new();
        let mut next = FIRST_VARIANT_ID;
        // The names invented for a creator's slots it never names itself: one
        // per slot, whichever shared body asks. effector's store is inlined 24
        // times into one function, and its `on` and `un` write the listeners
        // its `emit` reads.
        let mut given: BTreeMap<u32, BTreeMap<String, SlotRef>> = BTreeMap::new();
        // How many creation sites each creator's body was pointed at a copy.
        let mut pointed: BTreeMap<u32, usize> = BTreeMap::new();
        for f in shared_order(ctx, prepared, &self.registry.function_to_module) {
            let creators = &ctx.shared_creations[&f];
            if !prepared.contains_key(&f) {
                log::trace!(target: "shared_body", "shared body F{f}: no body");
                *census.entry("no body").or_default() += 1;
                continue;
            }
            let wanted_count: usize = creators.values().map(BTreeSet::len).sum();
            let owners: BTreeSet<(u32, u32)> = creators
                .iter()
                .flat_map(|(&g, scopes)| scopes.iter().map(move |r| (g, *r)))
                .filter_map(|(g, r)| Some((g, owner_of(ctx, r)?)))
                .collect();
            if owners.len() != wanted_count {
                log::trace!(target: "shared_body", "shared body F{f}: a creation scope is gone ({creators:?})");
                *census.entry("a creation scope is gone").or_default() += 1;
                continue;
            }
            // Every scope a copy moves the body to: the creation scopes (tier
            // 0) and, where the body reads above them, each creator's own
            // scope there (`ClosureContext::shared_uppers`).
            let tiers: BTreeMap<(u32, u32), BTreeMap<u32, u32>> = ctx
                .shared_tiers(f)
                .into_iter()
                .map(|(g, tiers)| ((g, tiers[&0]), tiers))
                .collect();
            let tier_of: HashMap<u32, u32> = tiers
                .values()
                .flat_map(|t| t.iter().map(|(&tier, &id)| (id, tier)))
                .collect();
            let key_of = |s: SlotRef| tier_of.get(&s.owner).map(|&tier| (tier, s.slot));
            let scopes: HashSet<u32> = tier_of.keys().copied().collect();
            let family = descendants(f, prepared, &self.registry.function_to_module);
            // The slots of the creation scopes the family reads: by slot
            // index, each stamp (whichever creation scope the naming reached
            // from that member) and the name the body gives it. Every
            // creation scope of one compiled function has its layout, so a
            // stamp on any of them is that function's slot; the body is not
            // named against one representative scope (BINDING_MODEL.md §5
            // step 3): a family member stamped with another creator's scope
            // is renamed for each creator like the rest.
            let mut read: BTreeMap<(u32, u32), BTreeMap<u32, String>> = BTreeMap::new();
            for id in &family {
                for (name, slot) in slot_refs(&prepared[id].1) {
                    if let Some((s, key)) = slot.and_then(|s| Some((s, key_of(s)?))) {
                        read.entry(key)
                            .or_default()
                            .insert(s.owner, name.to_string());
                    }
                }
            }
            log::trace!(target: "shared_body", "shared body F{f}: family {family:?}, creators {owners:?}, reads {read:?}");
            if read.is_empty() {
                *census.entry("reads no creation scope").or_default() += 1;
                continue;
            }
            let mut stamped: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
            for ((tier, _), by_stamp) in &read {
                stamped.entry(*tier).or_default().extend(by_stamp.keys());
            }
            let several = stamped.values().any(|s| s.len() > 1);
            // A family that creates itself builds the creation scope again in
            // its own members (SC2b, SC3): which stamp is which run is not
            // the creation scope's alone, so such a family read on several
            // scopes is left as it was, with the shared body.
            let self_creating = owners.iter().any(|(g, _)| family.contains(g));
            if several {
                *census.entry("reads several creation scopes").or_default() += 1;
                if self_creating {
                    continue;
                }
            }
            // Every name the family binds or reads other than a creation
            // scope's: a rename onto one of them would capture it.
            let mut taken: HashSet<String> = HashSet::new();
            for id in &family {
                let (params, stmts) = &prepared[id];
                taken.extend(params.iter().cloned());
                for (name, slot) in slot_refs(stmts) {
                    if slot.is_none_or(|s| !scopes.contains(&s.owner)) {
                        taken.insert(name.to_string());
                    }
                }
                taken.extend(bound_names(stmts));
            }
            let movable = movable_locals(&family, prepared, |s| {
                !scopes.contains(&s) && family.contains(&ctx.scope_function(s))
            });
            // The slots of the creation scope the family itself stores into: by
            // the slot, as one of the family's own can have its name.
            let stored = {
                let mut scopes = scopes.clone();
                scopes.retain(|s| tier_of[s] == 0);
                slots_stored(&family, prepared, &scopes)
            };
            // A slot no instruction stores into (an argument the call left
            // out) is `undefined`: the creator declares it for the body. By
            // the bytecode's stores, not the text's: a store a pass lost
            // must stay an undeclared name, and so must a read placed on a
            // scope that has no such slot.
            let unset = |owner: u32, slot: u32| {
                ctx.scope_sizes
                    .get(&ctx.scope_ref(owner))
                    .is_some_and(|&n| slot < n)
                    && ctx
                        .function_closures
                        .get(&owner)
                        .is_none_or(|i| !i.slots.contains_key(&slot))
            };
            let never_stored =
                |owner: u32, slot: u32| !stored.contains(&slot) && unset(owner, slot);
            // The scopes each creator's body was named for, at any tier.
            let held: HashSet<(u32, u32)> = tiers
                .iter()
                .flat_map(|(&(g, _), t)| t.values().map(move |&id| (g, id)))
                .collect();
            for &(g, owner) in &owners {
                let here = &tiers[&(g, owner)];
                if stamped
                    .iter()
                    .all(|(tier, s)| s.len() == 1 && s.first() == here.get(tier))
                {
                    // Reads the body as named; it need not be its parent.
                    for ((_, slot), by_stamp) in read.iter().filter(|((t, _), _)| *t == 0) {
                        if let Some(name) =
                            by_stamp.get(&owner).filter(|_| never_stored(owner, *slot))
                        {
                            let slot = SlotRef { owner, slot: *slot };
                            out.undeclared
                                .entry(g)
                                .or_default()
                                .insert(name.clone(), slot);
                        }
                    }
                    let bodies: Vec<&[Statement]> =
                        family.iter().map(|id| prepared[id].1.as_slice()).collect();
                    add_writes(&mut out.writes, g, &self.parent_slot_names(g), &bodies);
                    continue;
                }
                let creator_params: &[String] = prepared
                    .get(&g)
                    .map(|(params, _)| params.as_slice())
                    .unwrap_or(&[]);
                let creator: &[Statement] = match prepared.get(&g) {
                    Some((_, stmts)) => stmts,
                    None => factory_bodies.entry(g).or_insert_with(|| {
                        self.all_ir
                            .get(&g)
                            .map(|s| self.codegen_statements(g, s))
                            .unwrap_or_default()
                    }),
                };
                let names: BTreeMap<(u32, u32), BTreeSet<String>> = here
                    .iter()
                    .flat_map(|(&tier, &id)| {
                        owner_names(creator, id)
                            .into_iter()
                            .map(move |(slot, names)| ((tier, slot), names))
                    })
                    .collect();
                let others = others_of.entry((g, owner)).or_insert_with(|| {
                    other_names(creator, &here.values().copied().collect::<Vec<_>>())
                });
                let stamps = stamps_of.entry(g).or_insert_with(|| name_stamps(creator));
                // A slot the copy cannot read under a name of the creator's
                // gets a name nothing has: undeclared, which fails loudly,
                // where the shared body's name would silently read another
                // scope's binding (or another variable of the creator).
                let mut locals: BTreeMap<String, String> = BTreeMap::new();
                let mut avoid: Option<HashSet<String>> = None;
                let mut unreadable =
                    |old: &str, why: &'static str, census: &mut BTreeMap<&'static str, usize>| {
                        *census.entry(why).or_default() += 1;
                        log::trace!(target: "shared_body", "shared body F{f} in F{g} (scope {owner}): `{old}` unreadable: {why}");
                        let avoid = avoid.get_or_insert_with(|| {
                            let mut a = taken.clone();
                            a.extend(others.iter().cloned());
                            a
                        });
                        let fresh = fresh_name(old, avoid);
                        avoid.insert(fresh.clone());
                        fresh
                    };
                // The slot's own name, when the creator never says it: the
                // name the context decided for it, which every body naming
                // the slot uses (IDENTITY_PLAN.md A3 step 5b), when nothing
                // else in the family or the creator has it.
                let decided = |owner: u32, slot: u32| {
                    ctx.function_closures
                        .get(&owner)
                        .and_then(|i| i.names.get(&slot))
                        .filter(|n| {
                            crate::util::is_valid_identifier(n)
                                && !taken.contains(*n)
                                && !others.contains(*n)
                        })
                        .cloned()
                };
                let mut rename: BTreeMap<SlotRef, String> = BTreeMap::new();
                for (key @ (tier, slot), by_stamp) in &read {
                    let Some(&owner) = here.get(tier) else {
                        // The scope is gone from this creator's chain.
                        let old = by_stamp.values().next().unwrap();
                        let new = unreadable(old, "slot: no scope above this creator", &mut census);
                        rename.extend(by_stamp.keys().map(|&s| {
                            let slot = SlotRef {
                                owner: s,
                                slot: *slot,
                            };
                            (slot, new.clone())
                        }));
                        continue;
                    };
                    // Stamped with this creator's own scope: the body already
                    // reads the slot under the name the context gave it for
                    // that scope, and every other stamp of the slot takes it.
                    if let Some(own) = by_stamp.get(&owner) {
                        for &s in by_stamp.keys() {
                            if s != owner {
                                rename.insert(
                                    SlotRef {
                                        owner: s,
                                        slot: *slot,
                                    },
                                    own.clone(),
                                );
                            }
                        }
                        continue;
                    }
                    let old = by_stamp.values().next().unwrap();
                    // The body's name is another scope's binding in this
                    // creator: it stamps the name as another slot, or it
                    // holds the creation scope the name was stamped with.
                    let held_elsewhere = by_stamp
                        .keys()
                        .any(|s| *s != owner && held.contains(&(g, *s)));
                    let mut invented = false;
                    let mut new = match names.get(key) {
                        Some(set) if set.len() == 1 => {
                            let new = set.iter().next().unwrap();
                            if new != old && taken.contains(new) {
                                if movable.contains(new.as_str()) && !locals.contains_key(new) {
                                    // The body's own local of that name moves
                                    // aside: the slot keeps the creator's name.
                                    let fresh = unreadable(
                                        new,
                                        "slot: the body's local of the creator's name renamed",
                                        &mut census,
                                    );
                                    locals.insert(new.clone(), fresh);
                                    new.clone()
                                } else {
                                    unreadable(
                                        old,
                                        "slot: the creator's name is another variable in the body",
                                        &mut census,
                                    )
                                }
                            } else {
                                new.clone()
                            }
                        }
                        Some(_) => unreadable(old, "slot: the creator names it twice", &mut census),
                        // The creator filled the slot from a parameter of the
                        // slot's name at entry, and render printed the two as
                        // one binding (`item = item` dropped): the slot is that
                        // parameter. Discord's VoiceStateStore: `mergeVoiceState`
                        // inlined into a `reduce` callback, whose `(acc, item)`
                        // the shared body must read, not `mergeVoiceState`'s
                        // `item10010`.
                        // A local or parameter of the body under that name moves
                        // aside, as above (`forEach((item) => … map((item) =>
                        // item.id !== item.id))`, both named for their role).
                        None if param_name(self.all_ir.get(&g), owner, *slot, creator_params)
                            .is_some_and(|n| {
                                n != old
                                    && (!taken.contains(n)
                                        || movable.contains(n) && !locals.contains_key(n))
                            }) =>
                        {
                            *census
                                .entry("slot: the creator's parameter it was copied from")
                                .or_default() += 1;
                            let new = param_name(self.all_ir.get(&g), owner, *slot, creator_params)
                                .unwrap()
                                .clone();
                            if taken.contains(&new) {
                                let fresh = unreadable(
                                    &new,
                                    "slot: the body's local of the creator's name renamed",
                                    &mut census,
                                );
                                locals.insert(new.clone(), fresh);
                            }
                            new
                        }
                        // The creator never mentions the slot by its stamp (only
                        // closures write it, nothing does, or a pass dropped the
                        // stamp of its own reference): the body's name stays,
                        // unless the creator stamps that name as another slot.
                        // An unstamped use of the name is no evidence either
                        // way, and is most often the slot itself (a creator's
                        // `const fn = ...` whose stamp went with a rewrite).
                        None if stamps.get(old.as_str()).is_some_and(|set| {
                            set.iter().any(|s| !(s.owner == owner && s.slot == *slot))
                        }) || held_elsewhere =>
                        {
                            invented = true;
                            if let Some(n) = decided(owner, *slot).filter(|n| n != old) {
                                *census
                                    .entry("slot: never named by the creator, its decided name")
                                    .or_default() += 1;
                                n
                            } else if !held_elsewhere {
                                unreadable(
                                old,
                                "slot: never named by the creator, which stamps the body's name as another slot",
                                &mut census,
                            )
                            } else {
                                // The creator also holds the scope the body
                                // was named against: the body's name is that
                                // copy's binding, in this very function,
                                // whatever the stamps kept.
                                unreadable(
                                    old,
                                    "slot: never named by the creator, which holds the named copy too",
                                    &mut census,
                                )
                            }
                        }
                        // A scope further out, which this creator need not
                        // name: the name its own function gives the slot.
                        // One the creator builds itself: the body's name, for a
                        // slot that has none of its own.
                        None if *tier > 0
                            && ctx.scope_function(owner) == g
                            && decided(owner, *slot).is_none()
                            && !others.contains(old)
                            && !creator_params.contains(old) =>
                        {
                            invented = true;
                            old.clone()
                        }
                        None if *tier > 0 => {
                            invented = ctx.scope_function(owner) == g;
                            let n = ctx
                                .function_closures
                                .get(&owner)
                                .map(|i| i.get_slot_name(*slot))
                                .filter(|n| crate::util::is_valid_identifier(n));
                            match n {
                                Some(n)
                                    if n == *old || !taken.contains(&n) && !others.contains(&n) =>
                                {
                                    n
                                }
                                _ => unreadable(
                                    old,
                                    "slot: above the creator, its name is taken",
                                    &mut census,
                                ),
                            }
                        }
                        None => {
                            // Kept for the first of the creator's scopes only.
                            invented = true;
                            let slots = ctx.function_closures.get(&owner).map(|i| &i.slots);
                            let empty = match slots.and_then(|s| s.get(slot)) {
                                None | Some(crate::ClosureSlotValue::Unknown) => true,
                                Some(crate::ClosureSlotValue::Constant(c)) => c == "undefined",
                                _ => false,
                            };
                            if owner == g
                                && empty
                                && !others.contains(old)
                                && !creator_params.contains(old)
                            {
                                let bodies: Vec<&[Statement]> =
                                    family.iter().map(|id| prepared[id].1.as_slice()).collect();
                                let written = crate::transforms::extra_writes_from_nested_bodies_of(
                                    g,
                                    &|name| name == old,
                                    &bodies,
                                );
                                if written.contains_key(old) {
                                    let slot = SlotRef { owner, slot: *slot };
                                    let to = out.undeclared.entry(g).or_default();
                                    to.insert(old.clone(), slot);
                                }
                            }
                            old.clone()
                        }
                    };
                    if invented && (*tier == 0 || ctx.scope_function(owner) == g) {
                        let slot = SlotRef { owner, slot: *slot };
                        let given = given.entry(g).or_default();
                        let usable =
                            |n: &str| !taken.contains(n) && (n == new || !others.contains(n));
                        if let Some((n, _)) = given.iter().find(|(n, s)| **s == slot && usable(n)) {
                            new.clone_from(n);
                        } else if given.get(&new).is_some_and(|s| *s != slot) {
                            let mut avoid = taken.clone();
                            avoid.extend(others.iter().cloned());
                            avoid.extend(given.keys().cloned());
                            new = fresh_name(&new, &avoid);
                        }
                        given.insert(new.clone(), slot);
                        // Only the closures write it: no store of the
                        // creator's is there to declare it.
                        if unset(owner, slot.slot)
                            && !others.contains(&new)
                            && !creator_params.contains(&new)
                        {
                            let to = out.undeclared.entry(g).or_default();
                            to.entry(new.clone()).or_insert(slot);
                        }
                    }
                    if *tier == 0 && !names.contains_key(key) && never_stored(owner, *slot) {
                        let slot = SlotRef { owner, slot: *slot };
                        let to = out.undeclared.entry(g).or_default();
                        if to.get(&new).is_some_and(|s| *s != slot) {
                            // Another scope of this creator's has the name.
                            let mut avoid = taken.clone();
                            avoid.extend(others.iter().cloned());
                            avoid.extend(to.keys().cloned());
                            new = fresh_name(&new, &avoid);
                        }
                        to.insert(new.clone(), slot);
                    }
                    for &s in by_stamp.keys() {
                        rename.insert(
                            SlotRef {
                                owner: s,
                                slot: *slot,
                            },
                            new.clone(),
                        );
                    }
                }
                // A family that reads several creation scopes is restamped
                // onto this creator's even where the names agree: the
                // declarations are by stamp, and a member stamped with
                // another creator's scope declares the slot itself
                // (`let stalled = true` in the stall timer).
                let restamp =
                    several && rename.keys().any(|s| !here.values().any(|h| *h == s.owner));
                if !restamp
                    && rename.iter().all(|(s, new)| {
                        read[&(tier_of[&s.owner], s.slot)].get(&s.owner) == Some(new)
                    })
                {
                    debug_assert!(locals.is_empty());
                    let bodies: Vec<&[Statement]> =
                        family.iter().map(|id| prepared[id].1.as_slice()).collect();
                    add_writes(&mut out.writes, g, &self.parent_slot_names(g), &bodies);
                    *census.entry("creator: same names").or_default() += 1;
                    continue;
                }
                let mut memo: HashMap<u32, Option<u32>> = HashMap::new();
                let mut made: Vec<(u32, u32, Body)> = Vec::new();
                let renames = Renames {
                    slots: rename,
                    locals,
                    restamp,
                    // Not in a family that creates itself: its members build
                    // the creation scope again for their own run (an
                    // inlined recursive `prepareMenu`), and the `let` in a
                    // member declares that run's slot.
                    declared: if self_creating {
                        BTreeSet::new()
                    } else {
                        names
                            .iter()
                            .filter(|(_, n)| n.len() == 1)
                            .map(|(&(tier, slot), _)| SlotRef {
                                owner: here[&tier],
                                slot,
                            })
                            .collect()
                    },
                    moved: tier_of
                        .iter()
                        .filter_map(|(&id, tier)| Some((id, *here.get(tier)?)))
                        .collect(),
                    scope_function: scopes.iter().map(|&o| (o, ctx.scope_function(o))).collect(),
                };
                let v = copy_renamed(
                    f, owner, &renames, prepared, &family, &mut memo, &mut next, &mut made,
                );
                let Some(v) = v else {
                    *census.entry("creator: nothing to rename").or_default() += 1;
                    continue;
                };
                let bodies: Vec<&[Statement]> =
                    made.iter().map(|(_, _, b)| b.1.as_slice()).collect();
                add_writes(&mut out.writes, g, &self.parent_slot_names(g), &bodies);
                // A copy declares what the functions it creates write, under
                // the names it gives them: its body was declared before any
                // copy existed (a member pointed at its own copy of a shared
                // body it creates, before this family was copied).
                for (id, of, body) in &made {
                    let inner: Vec<&[Statement]> = created(&body.1)
                        .into_iter()
                        .filter_map(|c| {
                            made.iter()
                                .find(|(m, _, _)| *m == c)
                                .map(|(_, _, b)| b.1.as_slice())
                                .or_else(|| prepared.get(&c).map(|b| b.1.as_slice()))
                        })
                        .collect();
                    if !inner.is_empty() {
                        let of = out.origin.get(of).copied().unwrap_or(*of);
                        add_writes(&mut out.writes, *id, &self.parent_slot_names(of), &inner);
                    }
                }
                let holder = out.by_holder.entry(g).or_default();
                for (id, of, body) in made {
                    // A copy of a copy (a member pointed at its own copy
                    // for this body, see `shared_order`) is the function the
                    // first one copies.
                    let of = out.origin.get(&of).copied().unwrap_or(of);
                    out.origin.insert(id, of);
                    prepared.insert(id, body);
                    // A member the creator also creates itself, on this
                    // scope, reads the same copy (the stall timer `start`
                    // creates beside its progress callback's): unless it is
                    // shared in its own right, with copies of its own.
                    if of != f && !self_creating && !ctx.shared_creations.contains_key(&of) {
                        holder.entry((of, owner)).or_insert(id);
                    }
                }
                holder.insert((f, owner), v);
                *census.entry("creator: body copied").or_default() += 1;
            }
            // Each creation site in `prepared` creates its scope's copy, now:
            // a shared body that creates this one copies the body pointed at
            // its own copy, not the one named for another creator.
            for &(g, _) in &owners {
                if let (Some(map), Some((_, stmts))) = (out.by_holder.get(&g), prepared.get_mut(&g))
                {
                    *pointed.entry(g).or_default() += point_at_copies(ctx, g, stmts, map);
                }
            }
        }
        for g in out.by_holder.keys() {
            if prepared.contains_key(g) && pointed.get(g).copied().unwrap_or(0) == 0 {
                *census
                    .entry("creator: no creation site in its body")
                    .or_default() += 1;
            }
        }
        log::debug!(target: "slots", "shared bodies: {census:?}");
        out
    }
}

// Declares in `stmts` the variables only the body's copies use. An earlier pass
// can have declared one for its nested readers, by name alone (`let closure_1_0;`
// for lodash's `createHybrid` with its function left out): that `let` is the
// variable's, unless the creator uses the name itself.
pub(super) fn declare_unsaid(stmts: &mut Vec<Statement>, names: &BTreeMap<String, SlotRef>) {
    let bound = bound_names(stmts);
    let mut uses: HashMap<String, usize> = HashMap::new();
    for (n, _) in slot_refs(stmts) {
        if names.contains_key(n) {
            *uses.entry(n.to_string()).or_default() += 1;
        }
    }
    // Only its own `let` says it.
    for s in stmts.iter_mut() {
        if let Statement::Let { name, value, .. } = s {
            if let Some(slot) = names.get(name.name.as_str()) {
                let bare = name.slot.is_none()
                    && name.local.is_none_or(|l| l.is_made())
                    && matches!(
                        value,
                        Expression::Value(crate::ir::Value::Constant(
                            crate::ir::Constant::Undefined
                        ))
                    );
                if bare && uses.get(name.name.as_str()).is_none_or(|&n| n <= 1) {
                    name.slot = Some(*slot);
                    name.local = None;
                }
            }
        }
    }
    let decls = names
        .iter()
        .filter(|(n, _)| !bound.contains(*n))
        .map(|(n, slot)| Statement::Let {
            name: crate::ir::Var {
                name: n.as_str().into(),
                slot: Some(*slot),
                local: None,
            },
            value: Expression::constant(crate::ir::Constant::Undefined),
            kind: crate::ir::VarKind::Let,
        })
        .collect::<Vec<_>>();
    stmts.splice(0..0, decls);
}

// Turns each `const` in `stmts` that `writes` names into a `let`: the
// creator's copies of a shared body assign it.
pub(super) fn relax_written_consts(stmts: &mut [Statement], writes: &BTreeMap<String, usize>) {
    struct Relax<'a>(&'a BTreeMap<String, usize>);
    impl MutVisitor for Relax<'_> {
        fn visit_statement(&mut self, s: &mut Statement) {
            if let Statement::Let { name, kind, .. } = s {
                if *kind == crate::ir::VarKind::Const && self.0.contains_key(&name.name) {
                    *kind = crate::ir::VarKind::Let;
                }
            }
            self.walk_statement(s);
        }
    }
    let mut r = Relax(writes);
    for s in stmts.iter_mut() {
        r.visit_statement(s);
    }
}

fn add_writes(
    writes: &mut BTreeMap<u32, BTreeMap<String, usize>>,
    g: u32,
    slots: &HashSet<String>,
    bodies: &[&[Statement]],
) {
    let into = writes.entry(g).or_default();
    for (name, n) in
        crate::transforms::extra_writes_from_nested_bodies_of(g, &|n| slots.contains(n), bodies)
    {
        *into.entry(name).or_default() += n;
    }
}

// The shared bodies, each after the shared bodies it creates (and that do not
// create it back): a copy of the outer body for one of its creators then copies
// the inner body as the outer one's copy reads it. Discord's ImageLoaderUtils:
// `onload` is shared by `loadImage` and the retry, and creates the `forEach`
// callback, itself shared by `onload` and `handleImageLoad`; the retry's copy
// of `onload` must copy the callback named for `onload` (reading `size`), not
// the one named for `handleImageLoad`. Otherwise in id order.
fn shared_order(
    ctx: &ClosureContext,
    prepared: &BTreeMap<u32, Body>,
    factories: &BTreeMap<u32, u32>,
) -> Vec<u32> {
    let family: BTreeMap<u32, BTreeSet<u32>> = ctx
        .shared_creations
        .keys()
        .filter(|f| prepared.contains_key(f))
        .map(|&f| (f, descendants(f, prepared, factories)))
        .collect();
    fn visit(
        f: u32,
        family: &BTreeMap<u32, BTreeSet<u32>>,
        done: &mut BTreeSet<u32>,
        out: &mut Vec<u32>,
    ) {
        if !done.insert(f) {
            return;
        }
        if let Some(members) = family.get(&f) {
            for &g in members {
                if g != f && family.get(&g).is_some_and(|m| !m.contains(&f)) {
                    visit(g, family, done, out);
                }
            }
        }
        out.push(f);
    }
    let mut done = BTreeSet::new();
    let mut out = Vec::new();
    for &f in ctx.shared_creations.keys() {
        visit(f, &family, &mut done, &mut out);
    }
    out
}

// `f` and every function reachable from its body by `Function { id }`, never
// a module factory (rendered as its module, not inline).
fn descendants(
    f: u32,
    prepared: &BTreeMap<u32, Body>,
    factories: &BTreeMap<u32, u32>,
) -> BTreeSet<u32> {
    let mut seen = BTreeSet::from([f]);
    let mut work = vec![f];
    while let Some(id) = work.pop() {
        let Some((_, stmts)) = prepared.get(&id) else {
            continue;
        };
        for c in created(stmts) {
            if prepared.contains_key(&c) && !factories.contains_key(&c) && seen.insert(c) {
                work.push(c);
            }
        }
    }
    seen
}

// The slots of `scopes` the family's bodies store into.
fn slots_stored(
    family: &BTreeSet<u32>,
    prepared: &BTreeMap<u32, Body>,
    scopes: &HashSet<u32>,
) -> HashSet<u32> {
    struct W<'s>(&'s HashSet<u32>, HashSet<u32>);
    impl<'a> Visitor<'a> for W<'_> {
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                if let Some(s) = v.slot.filter(|s| self.0.contains(&s.owner)) {
                    self.1.insert(s.slot);
                }
            }
            self.walk_assign_target(t);
        }
    }
    let mut w = W(scopes, HashSet::new());
    for s in family.iter().flat_map(|id| &prepared[id].1) {
        w.visit_statement(s);
    }
    w.1
}

pub(super) fn created(stmts: &[Statement]) -> Vec<u32> {
    struct Ids(Vec<u32>);
    impl<'a> Visitor<'a> for Ids {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Function { id, .. } = e {
                self.0.push(id.0);
            }
            self.walk_expression(e);
        }
    }
    let mut ids = Ids(Vec::new());
    for s in stmts {
        ids.visit_statement(s);
    }
    ids.0
}

fn slot_refs(stmts: &[Statement]) -> Vec<(&str, Option<SlotRef>)> {
    crate::analysis::closure::stamps::var_refs(stmts)
}

// The family's locals a copy can rename: bound by a `let`, catch, for-in or
// for-of with no slot stamp, or a parameter of a family member (the copy
// renames its parameter list with it: blur's `(substr, substr2, arg2,
// rounded, arg4)` beside the creator's slot `rounded`), and never a class's
// name or a method's parameter (whose body the visitor does not walk), nor
// stamped as a slot anywhere in the family but one of a scope the family's own
// functions make (`inside`): all that read such a slot are copied together
// (the `config` of React Native's animation `start`, which its callback reads,
// beside the creator's `obj2`).
fn movable_locals(
    family: &BTreeSet<u32>,
    prepared: &BTreeMap<u32, Body>,
    inside: impl Fn(u32) -> bool,
) -> HashSet<String> {
    struct Defs {
        lets: HashSet<String>,
        fixed: HashSet<String>,
    }
    impl<'a> Visitor<'a> for Defs {
        fn visit_statement(&mut self, s: &'a Statement) {
            match s {
                Statement::Let { name, value, .. } => {
                    if name.slot.is_none() {
                        self.lets.insert(name.name.clone());
                    }
                    self.visit_expression(value);
                    return;
                }
                Statement::Class { name, methods, .. } => {
                    self.fixed.insert(name.to_string());
                    for m in methods {
                        self.fixed.extend(m.params.iter().cloned());
                    }
                }
                _ => {}
            }
            self.walk_statement(s);
        }
        fn visit_binding_def(&mut self, name: &'a str) {
            self.lets.insert(name.to_string());
        }
    }
    let mut d = Defs {
        lets: HashSet::new(),
        fixed: HashSet::new(),
    };
    for id in family {
        let (params, stmts) = &prepared[id];
        d.lets.extend(params.iter().cloned());
        for (name, slot) in slot_refs(stmts) {
            match slot {
                Some(s) if inside(s.owner) => {
                    d.lets.insert(name.to_string());
                }
                Some(_) => {
                    d.fixed.insert(name.to_string());
                }
                None => {}
            }
        }
        for s in stmts {
            d.visit_statement(s);
        }
    }
    d.lets.retain(|n| !d.fixed.contains(n));
    d.lets
}

fn bound_names(stmts: &[Statement]) -> Vec<String> {
    struct Bound(Vec<String>);
    impl<'a> Visitor<'a> for Bound {
        fn visit_binding_def(&mut self, name: &'a str) {
            self.0.push(name.to_string());
        }
    }
    let mut b = Bound(Vec::new());
    for s in stmts {
        b.visit_statement(s);
    }
    b.0
}

// Every name `stmts` reads, writes or binds other than for a slot of `owners`.
fn other_names(stmts: &[Statement], owners: &[u32]) -> HashSet<String> {
    let mut out: HashSet<String> = slot_refs(stmts)
        .into_iter()
        .filter(|(_, s)| s.is_none_or(|s| !owners.contains(&s.owner)))
        .map(|(n, _)| n.to_string())
        .collect();
    out.extend(bound_names(stmts));
    out
}

// The parameter a creator copies into slot `slot` of `owner` at its top
// level (`item = arg1`), by the name the creator prints it under.
fn param_name<'a>(
    ir: Option<&Vec<Statement>>,
    owner: u32,
    slot: u32,
    params: &'a [String],
) -> Option<&'a String> {
    ir?.iter().find_map(|s| match s {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(t)),
            value: Expression::Value(v),
        } if t.slot.is_some_and(|r| r.owner == owner && r.slot == slot) => {
            let index = match v {
                Value::Parameter(i) => *i,
                Value::Binding(Binding::Variable(p)) if p.slot.is_none() => {
                    p.local.and_then(|l| l.param_index())?
                }
                _ => return None,
            };
            params.get(index as usize)
        }
        _ => None,
    })
}

// Every slot `stmts` stamps each name with.
fn name_stamps(stmts: &[Statement]) -> HashMap<String, BTreeSet<SlotRef>> {
    let mut out: HashMap<String, BTreeSet<SlotRef>> = HashMap::new();
    for (name, slot) in slot_refs(stmts) {
        if let Some(s) = slot {
            out.entry(name.to_string()).or_default().insert(s);
        }
    }
    out
}

// What `stmts` calls each slot of `owner`.
fn owner_names(stmts: &[Statement], owner: u32) -> BTreeMap<u32, BTreeSet<String>> {
    let mut out: BTreeMap<u32, BTreeSet<String>> = BTreeMap::new();
    for (name, slot) in slot_refs(stmts) {
        if let Some(s) = slot.filter(|s| s.owner == owner) {
            out.entry(s.slot).or_default().insert(name.to_string());
        }
    }
    out
}

// A copy of `id`'s body with the creation scopes' slots renamed, and of every family
// member it creates that needs one. None when nothing in it changed.
#[allow(clippy::too_many_arguments)]
fn copy_renamed(
    id: u32,
    owner: u32,
    rename: &Renames,
    prepared: &BTreeMap<u32, Body>,
    family: &BTreeSet<u32>,
    memo: &mut HashMap<u32, Option<u32>>,
    next: &mut u32,
    made: &mut Vec<(u32, u32, Body)>,
) -> Option<u32> {
    if let Some(done) = memo.get(&id) {
        return *done;
    }
    // A cycle back to `id` sees it unchanged.
    memo.insert(id, None);
    let (params, stmts) = &prepared[&id];
    let mut stmts = stmts.clone();
    let mut params = params.clone();
    let mut params_changed = false;
    for p in params.iter_mut() {
        if let Some(new) = rename.locals.get(p.as_str()) {
            *p = new.clone();
            params_changed = true;
        }
    }
    let mut r = RenameSlots {
        owner,
        rename: &rename.slots,
        locals: &rename.locals,
        moved: &rename.moved,
        restamp: rename.restamp,
        declared: &rename.declared,
        scope_function: &rename.scope_function,
        member: id,
        changed: false,
    };
    r.visit_statement_list(&mut stmts);
    let mut changed = r.changed || params_changed;
    let mut children: BTreeMap<u32, u32> = BTreeMap::new();
    for c in created(&stmts) {
        if family.contains(&c) && !children.contains_key(&c) {
            if let Some(v) = copy_renamed(c, owner, rename, prepared, family, memo, next, made) {
                children.insert(c, v);
            }
        }
    }
    if !children.is_empty() {
        point_children(&mut stmts, &children);
        changed = true;
    }
    if !changed {
        return None;
    }
    let v = *next;
    *next += 1;
    made.push((v, id, (params, stmts)));
    memo.insert(id, Some(v));
    Some(v)
}

// What a copy renames: the creation scopes' slots, by the stamp the body
// reads them with, and the family's own locals moved out of the way of a
// creator's name for a slot.
#[derive(Default)]
struct Renames {
    slots: BTreeMap<SlotRef, String>,
    locals: BTreeMap<String, String>,
    restamp: bool,
    declared: BTreeSet<SlotRef>,
    // Scope the body may be stamped with -> the copy's scope in its place
    // (the creation scope, for one not listed).
    moved: BTreeMap<u32, u32>,
    scope_function: BTreeMap<u32, u32>,
}

// Renames the stamped creation-scope slots and stamps them as `owner`'s: the
// copy reads the creation scope it is created on, not the one a member was
// named against. A local named in `locals` takes its new name.
struct RenameSlots<'a> {
    owner: u32,
    rename: &'a BTreeMap<SlotRef, String>,
    locals: &'a BTreeMap<String, String>,
    moved: &'a BTreeMap<u32, u32>,
    // A changed stamp alone makes a copy (a family reading several creation
    // scopes).
    restamp: bool,
    // The slots the creator names (and so declares).
    declared: &'a BTreeSet<SlotRef>,
    // The function each creation scope belongs to, and the member renamed.
    scope_function: &'a BTreeMap<u32, u32>,
    member: u32,
    changed: bool,
}

impl RenameSlots<'_> {
    fn target(&self, s: SlotRef) -> SlotRef {
        SlotRef {
            owner: self.moved.get(&s.owner).copied().unwrap_or(self.owner),
            slot: s.slot,
        }
    }

    fn var(&mut self, v: &mut crate::ir::Var) {
        if let Some(s) = v.slot {
            if let Some(new) = self.rename.get(&s) {
                if v.name != *new {
                    v.name = new.clone();
                    self.changed = true;
                }
                let to = self.target(s);
                if s != to && self.restamp {
                    self.changed = true;
                }
                v.slot = Some(to);
                return;
            }
        }
        // A local, or a slot of a scope the family makes (`movable_locals`).
        if let Some(new) = self.locals.get(&v.name) {
            v.name = new.clone();
            self.changed = true;
        }
    }
}

impl MutVisitor for RenameSlots<'_> {
    fn visit_statement_list(&mut self, stmts: &mut Vec<Statement>) {
        self.walk_statement_list(stmts);
        {
            stmts.retain(|s| !matches!(s, Statement::Block(b) if b.is_empty()));
        }
    }
    fn visit_statement(&mut self, s: &mut Statement) {
        // A member stamped with another creator's scope was declared where
        // it first wrote the slot (nothing visible declared that scope): in
        // the copy the slot is this creator's, which names it and so
        // declares it, so the `let` becomes the write it stands for
        // (`stalled = true`), and a bare `let x;` goes. Not in the member
        // that owns the stamped scope: a self-creating family's member
        // builds that scope itself (regenerator's `invoke` inlined into its
        // own callbacks) and declares its slot for its own run.
        {
            if let Statement::Let { name, value, .. } = s {
                if name.slot.is_some_and(|r| {
                    self.target(r) != r
                        && self.rename.contains_key(&r)
                        && self.declared.contains(&self.target(r))
                        && self.scope_function.get(&r.owner) != Some(&self.member)
                }) {
                    let mut v = name.clone();
                    self.var(&mut v);
                    let mut value = std::mem::replace(
                        value,
                        Expression::Value(Value::Constant(crate::ir::Constant::Undefined)),
                    );
                    self.visit_expression(&mut value);
                    *s = match value {
                        Expression::Value(Value::Constant(crate::ir::Constant::Undefined)) => {
                            Statement::Block(Vec::new())
                        }
                        value => Statement::Assign {
                            target: AssignTarget::Binding(Binding::Variable(v)),
                            value,
                        },
                    };
                    self.changed = true;
                    return;
                }
            }
        }
        if let Statement::Let { name, value, .. } = s {
            // Not walked: the walk would hand the (renamed) name to
            // `visit_binding_def` as well.
            self.var(name);
            self.visit_expression(value);
            return;
        }
        if let Statement::Class { name, .. } = s {
            self.var(name);
        }
        self.walk_statement(s);
    }
    // A catch, for-in or for-of binding (a `let` is handled above).
    fn visit_binding_def(&mut self, name: &mut String) {
        if let Some(new) = self.locals.get(name.as_str()) {
            *name = new.clone();
            self.changed = true;
        }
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

// Points each creation site in creator `g` at the copy for the scope it
// creates the function on; returns how many.
pub(super) fn point_at_copies(
    ctx: &ClosureContext,
    g: u32,
    stmts: &mut Vec<Statement>,
    map: &BTreeMap<(u32, u32), u32>,
) -> usize {
    struct Point<'a> {
        ctx: &'a ClosureContext,
        g: u32,
        map: &'a BTreeMap<(u32, u32), u32>,
        n: usize,
    }
    impl MutVisitor for Point<'_> {
        // A class creates its methods; the walker does not visit them.
        fn visit_statement(&mut self, s: &mut Statement) {
            if let Statement::Class { methods, .. } = s {
                for m in methods.iter_mut() {
                    self.visit_expression(&mut m.value);
                }
            }
            self.walk_statement(s);
        }
        fn visit_expression(&mut self, e: &mut Expression) {
            if let Expression::Function { id, env, .. } = e {
                let v = site_owner(self.ctx, id.0, self.g, *env)
                    .and_then(|owner| self.map.get(&(id.0, owner)));
                if let Some(&v) = v {
                    *id = FunctionId(v);
                    self.n += 1;
                }
            }
            self.walk_expression(e);
        }
    }
    let mut p = Point { ctx, g, map, n: 0 };
    p.visit_statement_list(stmts);
    p.n
}

// Points each `Function { id }` in `map` at its copy, whatever its scope:
// inside a copy, a nested family member has one reading only.
fn point_children(stmts: &mut Vec<Statement>, map: &BTreeMap<u32, u32>) {
    struct Point<'a>(&'a BTreeMap<u32, u32>);
    impl MutVisitor for Point<'_> {
        fn visit_expression(&mut self, e: &mut Expression) {
            if let Expression::Function { id, .. } = e {
                if let Some(&v) = self.0.get(&id.0) {
                    *id = FunctionId(v);
                }
            }
            self.walk_expression(e);
        }
    }
    Point(map).visit_statement_list(stmts);
}

// `name` made distinct from everything in `in_use`.
pub(super) fn fresh_name(name: &str, in_use: &HashSet<String>) -> String {
    let sep = if name.ends_with(|c: char| c.is_ascii_digit()) {
        "_"
    } else {
        ""
    };
    (2u32..)
        .map(|k| format!("{name}{sep}{k}"))
        .find(|c| !in_use.contains(c))
        .unwrap()
}

// Renames every stamped reference to a slot in `renames`.
pub(super) struct RenameStamped<'a> {
    pub renames: &'a BTreeMap<SlotRef, String>,
}

impl RenameStamped<'_> {
    fn var(&mut self, v: &mut crate::ir::Var) {
        if let Some(new) = v.slot.and_then(|s| self.renames.get(&s)) {
            v.name = new.clone();
        }
    }
}

impl MutVisitor for RenameStamped<'_> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::Var;

    fn read(name: &str, owner: u32, slot: u32) -> Expression {
        Expression::Value(Value::Binding(Binding::Variable(Var {
            name: name.into(),
            slot: Some(SlotRef { owner, slot }),
            local: None,
        })))
    }

    // A `let` a pass made for the nested readers is the unset slot's; one whose
    // name the creator reads for something else is not.
    #[test]
    fn a_let_made_by_name_becomes_the_unset_slots() {
        let made = || Statement::Let {
            name: Var::with_local("closure_1_0", crate::ir::LocalRef::made(1)),
            value: Expression::constant(crate::ir::Constant::Undefined),
            kind: crate::ir::VarKind::Let,
        };
        let slot = SlotRef { owner: 9, slot: 0 };
        let names = BTreeMap::from([("closure_1_0".to_string(), slot)]);
        let declared = |mut stmts: Vec<Statement>| {
            declare_unsaid(&mut stmts, &names);
            let lets: Vec<_> = stmts
                .iter()
                .filter_map(|s| match s {
                    Statement::Let { name, .. } => Some(name.slot),
                    _ => None,
                })
                .collect();
            lets
        };
        assert_eq!(declared(vec![made()]), vec![Some(slot)]);
        assert_eq!(declared(vec![]), vec![Some(slot)]);
        let used = Statement::Expr(Expression::Value(Value::Binding(Binding::Variable(
            Var::new("closure_1_0"),
        ))));
        assert_eq!(declared(vec![made(), used]), vec![None]);
    }

    fn func(id: u32) -> Expression {
        Expression::Function {
            id: FunctionId(id),
            name: None,
            is_arrow: true,
            is_async: false,
            is_generator: false,
            env: None,
        }
    }

    // F3 reads slot 1 of F2 (the creator it was named against) and creates
    // F4, which reads it too; F5 reads nothing of F2. The copy for another
    // creator renames both reads and copies F4, not F5.
    #[test]
    fn a_copy_renames_the_shared_scope_through_nested_functions() {
        let mut prepared: BTreeMap<u32, Body> = BTreeMap::new();
        prepared.insert(
            3,
            (
                vec![],
                vec![
                    Statement::Expr(read("sum", 2, 1)),
                    Statement::Expr(func(4)),
                    Statement::Return(Some(func(5))),
                ],
            ),
        );
        prepared.insert(
            4,
            (vec![], vec![Statement::Return(Some(read("sum", 2, 1)))]),
        );
        prepared.insert(5, (vec![], vec![Statement::Return(Some(read("x", 9, 0)))]));
        let family = descendants(3, &prepared, &BTreeMap::new());
        assert_eq!(family, BTreeSet::from([3, 4, 5]));
        let rename = Renames {
            slots: BTreeMap::from([(SlotRef { owner: 2, slot: 1 }, "closure_1".to_string())]),
            ..Default::default()
        };
        let mut memo = HashMap::new();
        let mut next = FIRST_VARIANT_ID;
        let mut made = Vec::new();
        let v = copy_renamed(
            3, 7, &rename, &prepared, &family, &mut memo, &mut next, &mut made,
        );
        assert!(v.is_some());
        let copied: BTreeMap<u32, u32> = made.iter().map(|(id, of, _)| (*of, *id)).collect();
        assert_eq!(copied.keys().copied().collect::<Vec<_>>(), vec![3, 4]);
        let body3 = &made.iter().find(|(_, of, _)| *of == 3).unwrap().2 .1;
        let refs = slot_refs(body3);
        let names: Vec<&str> = refs.iter().map(|(n, _)| *n).collect();
        assert_eq!(names, vec!["closure_1"]);
        assert_eq!(
            refs[0].1,
            Some(SlotRef { owner: 7, slot: 1 }),
            "stamped as the copy's scope"
        );
        assert_eq!(created(body3), vec![copied[&4], 5]);
    }

    // A creator declared before its copies existed: the slot a copy assigns
    // becomes `let`, the rest stay as declared.
    #[test]
    fn a_const_a_copy_assigns_becomes_let() {
        let decl = |n: &str| Statement::Let {
            name: n.into(),
            value: Expression::Value(Value::Constant(crate::ir::Constant::Integer(0))),
            kind: crate::ir::VarKind::Const,
        };
        let mut stmts = vec![decl("count2"), decl("other")];
        relax_written_consts(&mut stmts, &BTreeMap::from([("count2".to_string(), 2)]));
        let kinds: Vec<_> = stmts
            .iter()
            .map(|s| match s {
                Statement::Let { kind, .. } => *kind,
                _ => unreachable!(),
            })
            .collect();
        assert_eq!(
            kinds,
            vec![crate::ir::VarKind::Let, crate::ir::VarKind::Const]
        );
    }

    // The creator calls the shared slot `params2`, a name the body gives a
    // local of its own: the local moves aside (`params2_2`) and the slot
    // keeps the creator's name, which the creator declares. A parameter of
    // that name moves the same way, in the copy's parameter list too (blur's
    // `rounded` parameter beside the creator's slot `rounded`).
    #[test]
    fn a_clashing_body_local_moves_aside_for_the_creators_name() {
        let local = |n: &str| Statement::Let {
            name: n.into(),
            value: Expression::Value(Value::Constant(crate::ir::Constant::Integer(0))),
            kind: crate::ir::VarKind::Const,
        };
        let unstamped = |n: &str| {
            Expression::Value(Value::Binding(Binding::Variable(Var {
                name: n.into(),
                slot: None,
                local: None,
            })))
        };
        let mut prepared: BTreeMap<u32, Body> = BTreeMap::new();
        prepared.insert(
            3,
            (
                vec!["command".to_string()],
                vec![
                    Statement::Expr(read("params", 2, 1)),
                    local("params2"),
                    Statement::Return(Some(unstamped("params2"))),
                ],
            ),
        );
        let family = descendants(3, &prepared, &BTreeMap::new());
        let movable = movable_locals(&family, &prepared, |_| false);
        assert!(movable.contains("params2"));
        assert!(movable.contains("command"), "a parameter moves too");
        let rename = Renames {
            slots: BTreeMap::from([(SlotRef { owner: 2, slot: 1 }, "params2".to_string())]),
            locals: BTreeMap::from([
                ("params2".to_string(), "params2_2".to_string()),
                ("command".to_string(), "command2".to_string()),
            ]),
            restamp: false,
            declared: BTreeSet::new(),
            moved: BTreeMap::new(),
            scope_function: BTreeMap::new(),
        };
        let (mut memo, mut next, mut made) = (HashMap::new(), FIRST_VARIANT_ID, Vec::new());
        copy_renamed(
            3, 7, &rename, &prepared, &family, &mut memo, &mut next, &mut made,
        )
        .expect("a copy");
        let names: Vec<(String, Option<SlotRef>)> = slot_refs(&made[0].2 .1)
            .into_iter()
            .map(|(n, s)| (n.to_string(), s))
            .collect();
        assert_eq!(
            names,
            vec![
                ("params2".to_string(), Some(SlotRef { owner: 7, slot: 1 })),
                ("params2_2".to_string(), None),
                ("params2_2".to_string(), None),
            ]
        );
        assert_eq!(made[0].2 .0, vec!["command2".to_string()]);
    }

    #[test]
    fn nothing_to_rename_makes_no_copy() {
        let mut prepared: BTreeMap<u32, Body> = BTreeMap::new();
        prepared.insert(
            3,
            (vec![], vec![Statement::Return(Some(read("sum", 2, 1)))]),
        );
        let family = descendants(3, &prepared, &BTreeMap::new());
        let rename = Renames {
            slots: BTreeMap::from([(SlotRef { owner: 2, slot: 1 }, "sum".to_string())]),
            ..Default::default()
        };
        let (mut memo, mut next, mut made) = (HashMap::new(), FIRST_VARIANT_ID, Vec::new());
        let v = copy_renamed(
            3, 7, &rename, &prepared, &family, &mut memo, &mut next, &mut made,
        );
        assert_eq!(v, None);
        assert!(made.is_empty());
    }

    // F1 `start` makes the slot 1:0 its callback F2 reads; 9 is the creation
    // scope, and `cfg` a slot of it.
    #[test]
    fn a_copy_can_move_a_slot_its_own_functions_make() {
        let family = BTreeSet::from([1, 2]);
        let body = |s: Statement| (Vec::<String>::new(), vec![s]);
        let prepared: BTreeMap<u32, Body> = BTreeMap::from([
            (1, body(Statement::Expr(read("obj2", 1, 0)))),
            (2, body(Statement::Return(Some(read("obj2", 1, 0))))),
        ]);
        let movable = movable_locals(&family, &prepared, |s| s == 1);
        assert_eq!(movable, HashSet::from(["obj2".to_string()]));

        // The name is also a slot of the creation scope: it stays.
        let mut mixed = prepared.clone();
        mixed.insert(2, body(Statement::Expr(read("obj2", 9, 1))));
        assert!(movable_locals(&family, &mixed, |s| s == 1).is_empty());

        // Every reference moves, and keeps its slot; the creation scope's
        // slot takes the creator's name.
        let slots = BTreeMap::from([(SlotRef { owner: 9, slot: 1 }, "obj2".to_string())]);
        let locals = BTreeMap::from([("obj2".to_string(), "obj2_2".to_string())]);
        let none = BTreeMap::new();
        let mut r = RenameSlots {
            owner: 7,
            rename: &slots,
            locals: &locals,
            moved: &none,
            restamp: false,
            declared: &BTreeSet::new(),
            scope_function: &none,
            member: 1,
            changed: false,
        };
        let mut stmts = vec![
            Statement::Expr(read("obj2", 1, 0)),
            Statement::Expr(read("cfg", 9, 1)),
        ];
        r.visit_statement_list(&mut stmts);
        assert_eq!(
            stmts,
            vec![
                Statement::Expr(read("obj2_2", 1, 0)),
                Statement::Expr(read("obj2", 7, 1)),
            ]
        );
    }
}
