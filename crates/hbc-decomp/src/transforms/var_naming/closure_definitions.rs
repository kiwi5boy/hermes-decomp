use super::capture_sync::names_in;
use super::closure_inference::infer_name_from_closure_usage;
use super::closure_usage::{
    collect_closure_usage_in_stmt, ident_from_property, is_closure_name, is_usable_object_key,
    unique_object_key, ClosureUsageInfo,
};
use crate::analysis::metro::FactoryRoles;
use crate::analysis::{ClosureContext, ClosureSlotValue};
use crate::ir::{AssignTarget, Binding, Expression, Statement, Value, Visitor};
use rayon::prelude::*;
use std::collections::BTreeMap;

// Cross-function closure naming: aggregates usage of `closure_N` across sibling functions
// (children of the same parent) to infer one consistent name per parent slot.
//
// After closure resolution a placeholder (`closure_N`, `closure_N$K`,
// `closure_L_S`) in function X names one slot of X or of one of its ancestors;
// the bake record says which. If sibling functions A, B, C all reference
// `closure_3.setToken()`, we infer "authStore" once and apply it everywhere, no
// `authStore`/`authStore2` inconsistency.
//
// Object-key ground truth (`{ login: closure_1_0 }`) also fills the parent
// parameter that was stored into that slot, so `forgotPassword(arg0)` becomes
// `forgotPassword(login)`.
//
// Returns the number of closure variables renamed.
pub fn rename_closure_variables_cross_function(
    all_ir: &mut BTreeMap<u32, Vec<Statement>>,
    closure_ctx: &mut ClosureContext,
    param_names: &mut BTreeMap<u32, Vec<Option<String>>>,
) -> usize {
    use std::collections::HashSet;

    // Phase 1: Collect usage per (parent_id, slot) across ALL functions
    // Key = (parent_function_id, slot_number)
    let mut slot_usage: BTreeMap<(u32, u32), ClosureUsageInfo> = BTreeMap::new();
    // Track which (func_id, closure_name) maps to which (parent_id, slot)
    let mut func_closure_to_slot: Vec<(u32, String, u32, u32)> = Vec::new(); // (func_id, closure_name, parent_id, slot)
                                                                             // The slot the function's own stamps give each of those names, if one.
    let mut stamp_of: Vec<Option<crate::ir::SlotRef>> = Vec::new();

    let ctx = &*closure_ctx;
    // One function's names, each with its usage, its key and its stamp.
    let collect = |func_id: u32, stmts: &[Statement]| {
        let mut found = Vec::new();
        let stamps = stamped_slots(stmts);
        // Collect usage in this function
        let mut usage_map: BTreeMap<String, ClosureUsageInfo> = BTreeMap::new();
        for stmt in stmts.iter() {
            collect_closure_usage_in_stmt(stmt, &mut usage_map);
        }

        // Map each closure_N to its parent slot
        let parent_id = ctx.parent_function.get(&func_id).copied();

        let mut usage_items: Vec<_> = usage_map.into_iter().collect();
        usage_items.sort_by(|a, b| a.0.cmp(&b.0));
        for (closure_name, info) in usage_items {
            let recorded = ctx.resolve_baked(func_id, &closure_name);
            let parsed = parse_closure_capture(&closure_name);
            if recorded.is_none() && parsed.is_none() {
                continue;
            }
            {
                // The bake recorded the exact (level, slot) every placeholder
                // came from, and that owner is the key. Since slot names are
                // allocated per owner, `closure_N` is no longer "slot N of the
                // direct parent": it is the function's own slot N, or slot N of
                // whichever ancestor first used the name, and keying it on the
                // direct parent gave the factory's `closure_2` (a native-bridge
                // object) the name of `genMethod`'s own slot 2 (`type`). The
                // direct parent remains only for a name with no record.
                // The stamp says it outright, where the body uses the name for
                // one slot only, and the slot is a function's: a block scope
                // has no body of its own to rename its binding in.
                // A stamp on a block scope's slot is not keyed by its level
                // either: the level walks the reader's chain, and a block
                // scope reached through a closure (an inlined call's copy
                // reading `record`'s variable) is not on it. Keyed so,
                // `obj.limit = <setup's limit>` named the module's slot 0
                // `limit`, the one `setup` stores `Queue` in.
                let stamped_slot = stamps.get(closure_name.as_str()).and_then(only_slot);
                if stamped_slot.is_some_and(|s| ctx.is_block_scope(s.owner)) {
                    continue;
                }
                let stamped = stamped_slot;
                let (pid, slot) = match (stamped, recorded, parsed) {
                    (Some(s), _, _) => (Some(s.owner), s.slot),
                    (None, Some((owner, slot)), _) => (Some(owner), slot),
                    (None, None, Some((0, slot))) => (parent_id, slot),
                    (None, None, Some((level, slot))) => (ctx.slot_owner(func_id, level), slot),
                    (None, None, None) => continue,
                };

                if let Some(pid) = pid {
                    found.push((closure_name, info, (pid, slot), stamped));
                }
            }
        }
        found
    };
    let found: Vec<(u32, Vec<_>)> = all_ir
        .par_iter()
        .map(|(&f, stmts)| (f, collect(f, stmts)))
        .collect();
    for (func_id, names) in found {
        for (closure_name, info, key, stamped) in names {
            func_closure_to_slot.push((func_id, closure_name, key.0, key.1));
            stamp_of.push(stamped);

            // Merge usage into the aggregated slot info
            let agg = slot_usage.entry(key).or_default();
            agg.properties.extend(info.properties);
            agg.methods.extend(info.methods);
            agg.object_keys.extend(info.object_keys);
            if info.called_as_function {
                agg.called_as_function = true;
            }
            agg.indexed_accesses += info.indexed_accesses;
            if info.spread {
                agg.spread = true;
            }
        }
    }

    if slot_usage.is_empty() {
        return apply_object_key_literals(all_ir, closure_ctx, param_names);
    }
    let owner_names = owner_slot_names(all_ir, closure_ctx);
    let stores = slot_stores(all_ir);
    // The global body has no parent and holds what every module sees.
    let module_level = |f: u32| {
        closure_ctx.module_factories.contains(&f) || !closure_ctx.parent_function.contains_key(&f)
    };

    // Phase 2: Infer one name per (parent_id, slot) from aggregated usage
    let mut slot_names: BTreeMap<(u32, u32), String> = BTreeMap::new();
    // Slots whose name came from an object/member key (ground truth) — these
    // also name the parameter stored into the slot.
    let mut object_key_slots: HashSet<(u32, u32)> = HashSet::new();
    // Track used names PER PARENT to avoid collisions only among siblings
    let mut per_parent_used: BTreeMap<u32, HashSet<String>> = BTreeMap::new();

    let mut slot_usage_keys: Vec<_> = slot_usage.keys().copied().collect();
    slot_usage_keys.sort();
    for key in &slot_usage_keys {
        let info = &slot_usage[key];
        let (parent_id, slot) = *key;
        // Try to get a name hint from ClosureContext (what value was stored in this slot)
        let slot_hint = closure_ctx
            .function_closures
            .get(&parent_id)
            .and_then(|ci| ci.slots.get(&slot))
            .map(|sv| match sv {
                ClosureSlotValue::Variable(v) => v.as_str(),
                ClosureSlotValue::Function { name: Some(n), .. } => n.as_str(),
                ClosureSlotValue::Constant(c) => c.as_str(),
                _ => "",
            })
            .filter(|s| !s.is_empty());
        let from_key = unique_object_key(info);
        if let Some(inferred) = infer_name_from_closure_usage(info, slot_hint) {
            // `lib`/`mod`/`obj` are type fallbacks. Do not paint an ancestor
            // capture with them: they stick and hide a later object-key name
            // (`{ login: closure_1_0 }` only appears after reconstruct).
            // `null` (a slot's constant) prints as `_null`.
            let weak = is_weak_usage_name(&inferred)
                || is_weak_usage_name(&super::suggestions::sanitize_name(&inferred));
            // The word for a value's field is not one for the value
            // (`const channelId = arg1; channelId.channelId`), save where the
            // variable walks that field (`sibling = x.sibling`). A module's
            // own variable keeps it: an import is often named after what the
            // other module exports.
            let field = info.properties.iter().chain(&info.methods);
            let mut own_field = field
                .filter(|f| **f == inferred || super::suggestions::sanitize_name(f) == inferred);
            let stored = stores.get(&crate::ir::SlotRef {
                owner: parent_id,
                slot,
            });
            let of_module = module_level(closure_ctx.scope_function(parent_id));
            let its_field = from_key.is_none()
                && !of_module
                && own_field.any(|f| stored.is_none_or(|s| !s.fields.contains(f)));
            let inferred = match its_field {
                true => stored.map_or("obj", Stored::word).to_string(),
                false => inferred,
            };
            if from_key.is_none() && weak && !its_field {
                continue;
            }
            let used = per_parent_used.entry(parent_id).or_default();
            let unique = make_unique_name(&inferred, used);
            if from_key.as_deref() == Some(inferred.as_str()) {
                object_key_slots.insert(*key);
            }
            slot_names.insert(*key, unique);
        }
    }

    // A body that only writes a named slot (`c388 = arg1` in React's
    // `renderWithHooks`) has no usage to collect, so it was left out of the
    // rename and kept the placeholder while the readers took the name
    // (`_null2.memoizedState`): two spellings, one variable, and the readers'
    // never declared. Its stamped references follow the slot like a reader's.
    {
        let listed: HashSet<(u32, String)> = func_closure_to_slot
            .iter()
            .map(|(f, n, _, _)| (*f, n.clone()))
            .collect();
        // The slot each readers' key stands for, by the readers' own stamps:
        // a block scope's slot is keyed on another id, and its index can
        // coincide with a slot of the function holding it.
        let mut key_of: BTreeMap<crate::ir::SlotRef, Option<(u32, u32)>> = BTreeMap::new();
        for ((_, _, pid, slot), stamped) in func_closure_to_slot.iter().zip(&stamp_of) {
            if let Some(s) = *stamped {
                key_of
                    .entry(s)
                    .and_modify(|k| {
                        if *k != Some((*pid, *slot)) {
                            *k = None;
                        }
                    })
                    .or_insert(Some((*pid, *slot)));
            }
        }
        let ctx = &*closure_ctx;
        let writers = |func_id: u32, stmts: &[Statement]| {
            let mut extra = Vec::new();
            let written = stamped_writes(stmts);
            for (name, slots) in stamped_slots(stmts) {
                // Writers only: a plain read (`tmp = c2`) of a slot the owner
                // keeps unnamed would take a name the owner never binds.
                if !written.contains(name) {
                    continue;
                }
                let Some(s) = only_slot(&slots) else { continue };
                let Some(Some((owner, slot))) = key_of.get(&s).copied() else {
                    continue;
                };
                if !slot_names.contains_key(&(owner, slot))
                    || !is_closure_name(name)
                    || listed.contains(&(func_id, name.to_string()))
                    || func_id == ctx.scope_function(s.owner)
                {
                    continue;
                }
                extra.push((func_id, name.to_string(), owner, slot));
            }
            extra
        };
        let extra: Vec<Vec<_>> = all_ir
            .par_iter()
            .map(|(&f, stmts)| writers(f, stmts))
            .collect();
        func_closure_to_slot.extend(extra.into_iter().flatten());
    }

    // Phase 3a: refuse a name that already means something else anywhere from
    // the owner down to a reader. A body that binds or refers to the name for
    // another variable -- or a parameter of that name -- would shadow the slot,
    // or have the slot shadow it, and two variables would print as one.
    let mut in_use: BTreeMap<u32, HashSet<String>> =
        all_ir.par_iter().map(|(&f, s)| (f, names_in(s))).collect();
    for (f, ps) in param_names.iter() {
        in_use
            .entry(*f)
            .or_default()
            .extend(ps.iter().flatten().cloned());
    }
    let mut readers: BTreeMap<(u32, u32), Vec<(u32, &String)>> = BTreeMap::new();
    for (func_id, closure_name, parent_id, slot) in &func_closure_to_slot {
        readers
            .entry((*parent_id, *slot))
            .or_default()
            .push((*func_id, closure_name));
    }
    let keys: Vec<(u32, u32)> = slot_names.keys().copied().collect();
    for key in keys {
        let (owner, slot) = key;
        let new_name = slot_names[&key].clone();
        // body -> the name it uses for this slot now, if it uses it
        let mut chain: BTreeMap<u32, Option<String>> = BTreeMap::new();
        // A block scope's slots are read from the function that holds it
        // as well as from below the scope, so the walk up from a reader
        // ends at either: past them it reached bodies the slot is not in
        // and refused names they use (a generator step's `byteLength`).
        let home = closure_ctx.scope_function(owner);
        chain.insert(
            home,
            Some(owner_var(closure_ctx, &owner_names, owner, slot)),
        );
        for &(reader, old) in readers.get(&key).map(|v| v.as_slice()).unwrap_or(&[]) {
            chain.insert(reader, Some(old.clone()));
            let mut seen = HashSet::from([reader]);
            let mut g = reader;
            while let Some(&p) = closure_ctx.parent_function.get(&g) {
                if g == home || p == owner || p == home || !seen.insert(p) {
                    break;
                }
                chain.entry(closure_ctx.scope_function(p)).or_insert(None);
                g = p;
            }
        }
        let clash = |name: &str| {
            chain.iter().any(|(body, old)| {
                old.as_deref() != Some(name) && in_use.get(body).is_some_and(|u| u.contains(name))
            })
        };
        // A name taken on the chain (the owner's parameter of that name, most
        // often) takes the first free number instead, as the context's
        // allocation would; dropped, the slot stayed a placeholder.
        let new_name = if clash(&new_name) {
            match (2..100)
                .map(|k| format!("{new_name}{k}"))
                .find(|n| !clash(n))
            {
                Some(n) => {
                    slot_names.insert(key, n.clone());
                    n
                }
                None => {
                    slot_names.remove(&key);
                    continue;
                }
            }
        } else {
            new_name
        };
        for body in chain.keys() {
            in_use.entry(*body).or_default().insert(new_name.clone());
        }
    }

    // Phase 3b: fill the parameter a slot holds from an object-key name. Look
    // up the param index before the slot is renamed (`arg0` -> `login`).
    for ((parent_id, slot), new_name) in &slot_names {
        if object_key_slots.contains(&(*parent_id, *slot)) {
            if let Some(idx) =
                param_index_stored_in_slot(*parent_id, *slot, closure_ctx, all_ir, param_names)
            {
                fill_param_name(param_names, *parent_id, idx, new_name);
            }
        }
        log::trace!(target: "closure_names", "slot ({parent_id}, {slot}) -> {new_name}");
    }

    // Each slot is renamed where its stamp is, in every body, and in the
    // context with it (IDENTITY_PLAN.md A3 step 5a); a body's own variable of
    // the old spelling keeps it.
    // W10 names what its readers call by a placeholder. A slot some body
    // already calls by a real name (the factory's `require`, a `navigation`
    // the owner binds) keeps that name, now in every body: renamed after its
    // placeholder readers, imports read `_require` and stopped resolving.
    let mut by_slot: BTreeMap<crate::ir::SlotRef, String> = slot_names
        .iter()
        .map(|(&(owner, slot), n)| (crate::ir::SlotRef { owner, slot }, n.clone()))
        .collect();
    let mut real: BTreeMap<crate::ir::SlotRef, BTreeMap<String, u32>> = BTreeMap::new();
    let named: Vec<Vec<(crate::ir::SlotRef, &str)>> = all_ir
        .par_iter()
        .map(|(_, stmts)| {
            crate::analysis::closure::stamps::var_refs(stmts)
                .into_iter()
                .filter_map(|(n, s)| Some((s.filter(|s| by_slot.contains_key(s))?, n)))
                .filter(|(_, n)| {
                    !crate::ir::placeholder::is_slot_placeholder(n)
                        && !crate::ir::placeholder::has_prefix(n)
                        && !is_weak_usage_name(n)
                })
                .collect()
        })
        .collect();
    for (s, n) in named.into_iter().flatten() {
        *real.entry(s).or_default().entry(n.to_string()).or_default() += 1;
    }
    for (s, names) in real {
        let Some(new) = by_slot.get_mut(&s) else {
            continue;
        };
        if names.contains_key(new.as_str()) {
            continue;
        }
        if let Some((best, _)) = names
            .iter()
            .max_by(|a, b| a.1.cmp(b.1).then_with(|| b.0.cmp(a.0)))
        {
            *new = best.clone();
        }
    }
    let renames: Vec<(crate::ir::SlotRef, String)> = by_slot.into_iter().collect();
    let done =
        crate::analysis::closure::rename::rename_slots(all_ir, closure_ctx, &renames, param_names);
    log::debug!(
        target: "slots",
        "W10 renamed {} slots ({} references), refused {}",
        done.slots.len(),
        done.refs,
        done.refused.len()
    );
    let mut total_renamed = done.refs;

    // After folding / reconstruct, `{ login: closure_1_0 }` (or `{ login: lib }`
    // if a weak name already stuck) is visible. Apply the key even when usage
    // collection saw no object literal.
    total_renamed += apply_object_key_literals(all_ir, closure_ctx, param_names);
    total_renamed
}

// The name the owner's own body uses for an unnamed slot: the placeholder
// (`closure_3`, `c8`) its references to the slot are stamped with, when they
// all use one, else its decided placeholder. A name the owner's body gives
// the slot that is no placeholder (a parameter it aliases) is not renamed.
fn owner_var(
    closure_ctx: &ClosureContext,
    owner_names: &OwnerSlotNames,
    owner: u32,
    slot: u32,
) -> String {
    stamped_owner_var(owner_names, crate::ir::SlotRef { owner, slot })
        .unwrap_or_else(|| decided_owner_var(closure_ctx, owner, slot))
}

fn stamped_owner_var(owner_names: &OwnerSlotNames, slot: crate::ir::SlotRef) -> Option<String> {
    let names = owner_names.get(&slot).filter(|n| n.len() == 1)?;
    let name = names.iter().next()?;
    let placeholder = crate::ir::placeholder::parse(name).is_some()
        || (name.len() <= 7 && crate::ir::placeholder::is_counter_slot(name));
    placeholder.then(|| name.clone())
}

// The owner's decided placeholder for the slot, whether or not its body uses it.
fn decided_owner_var(closure_ctx: &ClosureContext, owner: u32, slot: u32) -> String {
    closure_ctx
        .function_closures
        .get(&owner)
        .map(|ci| ci.slot_name(slot))
        .filter(|n| n.source == crate::analysis::closure::info::NameSource::Placeholder)
        .map(|n| n.text)
        .unwrap_or_else(|| crate::ir::Value::closure_var_name(0, slot))
}

// Parse a closure capture into (level, slot) by its spelling, for a name the
// bake record does not cover. `closure_5` / `c5` → (0, 5), `closure_1_5` →
// (1, 5). A disambiguated `closure_5$2` carries no level a reader could use.
fn parse_closure_capture(name: &str) -> Option<(u32, u32)> {
    use crate::ir::placeholder;
    if let Some(p) = placeholder::parse(name) {
        return p.variant.is_none().then_some((p.level, p.slot));
    }
    if name.len() <= 7 && placeholder::is_counter_slot(name) {
        return Some((0, name[1..].parse().ok()?));
    }
    None
}

// What the bodies store into one slot.
#[derive(Default)]
struct Stored {
    // `slot = x.next`: the fields read for it.
    fields: std::collections::HashSet<String>,
    this: usize,
    caught: usize,
    all: usize,
}

impl Stored {
    // A word for the value itself, when its uses give none.
    fn word(&self) -> &'static str {
        match self.all {
            0 => "obj",
            // Not `self`: a body that uses `this` prints that name for it.
            n if n == self.this => "_self",
            n if n == self.caught => "error",
            _ => "obj",
        }
    }
}

fn slot_stores(all_ir: &BTreeMap<u32, Vec<Statement>>) -> BTreeMap<crate::ir::SlotRef, Stored> {
    #[derive(Default)]
    struct Stores<'a> {
        caught: Vec<&'a str>,
        out: BTreeMap<crate::ir::SlotRef, Stored>,
    }
    impl<'a> Stores<'a> {
        fn store(&mut self, to: &'a crate::ir::Var, value: &'a Expression) {
            let Some(slot) = to.slot else { return };
            let stored = self.out.entry(slot).or_default();
            stored.all += 1;
            match value {
                Expression::Value(Value::This) => stored.this += 1,
                Expression::Value(Value::Binding(Binding::Variable(v))) => {
                    if v.trim_end_matches(|c: char| c.is_ascii_digit()) == "self" {
                        stored.this += 1;
                    } else if self.caught.contains(&v.as_str()) {
                        stored.caught += 1;
                    }
                }
                Expression::Member {
                    property: crate::ir::PropertyKey::Ident(field),
                    ..
                } => {
                    stored.fields.insert(field.clone());
                }
                _ => {}
            }
        }
    }
    impl<'a> Visitor<'a> for Stores<'a> {
        fn visit_statement(&mut self, s: &'a Statement) {
            match s {
                Statement::Assign {
                    target: AssignTarget::Binding(Binding::Variable(v)),
                    value,
                }
                | Statement::Let { name: v, value, .. } => self.store(v, value),
                Statement::TryCatch {
                    catch_param: Some(e),
                    ..
                } => self.caught.push(e),
                _ => {}
            }
            self.walk_statement(s);
        }
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Assignment { target, value } = e {
                if let AssignTarget::Binding(Binding::Variable(v)) = &**target {
                    self.store(v, value);
                }
            }
            self.walk_expression(e);
        }
    }
    let parts: Vec<_> = all_ir
        .par_iter()
        .map(|(_, stmts)| {
            let mut stores = Stores::default();
            for s in stmts {
                stores.visit_statement(s);
            }
            stores.out
        })
        .collect();
    let mut out: BTreeMap<crate::ir::SlotRef, Stored> = BTreeMap::new();
    for (slot, s) in parts.into_iter().flatten() {
        let to = out.entry(slot).or_default();
        to.fields.extend(s.fields);
        to.this += s.this;
        to.caught += s.caught;
        to.all += s.all;
    }
    out
}

// For each slot, the names its owner's body references it by, by stamp.
pub(super) type OwnerSlotNames = BTreeMap<crate::ir::SlotRef, std::collections::BTreeSet<String>>;

pub(super) fn owner_slot_names(
    all_ir: &BTreeMap<u32, Vec<Statement>>,
    closure_ctx: &ClosureContext,
) -> OwnerSlotNames {
    // A slot is its owner's, one function: no two maps share one.
    let parts: Vec<OwnerSlotNames> = all_ir
        .par_iter()
        .map(|(&func, stmts)| {
            let mut out = OwnerSlotNames::new();
            add_owner_slot_names(func, stmts, closure_ctx, &mut out);
            out
        })
        .collect();
    parts.into_iter().flatten().collect()
}

// The names `func`'s body references its own slots by. A name the body also
// uses for another slot, or unstamped, counts as two names for the slot: a
// rename by spelling would take the other variable with it (a `c12` that
// also spelled `dependencyMap`'s slot became `_undefined`).
fn add_owner_slot_names(
    func: u32,
    stmts: &[Statement],
    closure_ctx: &ClosureContext,
    out: &mut OwnerSlotNames,
) {
    let mut uses: std::collections::HashMap<
        &str,
        (std::collections::BTreeSet<crate::ir::SlotRef>, bool),
    > = std::collections::HashMap::new();
    for (name, slot) in crate::analysis::closure::stamps::var_refs(stmts) {
        let u = uses.entry(name).or_default();
        match slot {
            Some(slot) => {
                u.0.insert(slot);
            }
            None => u.1 = true,
        }
    }
    for (name, (slots, unstamped)) in uses {
        for slot in &slots {
            if closure_ctx.scope_function(slot.owner) != func {
                continue;
            }
            let names = out.entry(*slot).or_default();
            names.insert(name.to_string());
            if slots.len() > 1 || unstamped {
                names.insert(String::new());
            }
        }
    }
}

// Every body's references to each slot, by stamp: (function, name).
fn stamped_slot_refs(
    all_ir: &BTreeMap<u32, Vec<Statement>>,
) -> BTreeMap<crate::ir::SlotRef, std::collections::BTreeSet<(u32, String)>> {
    let mut out: BTreeMap<crate::ir::SlotRef, std::collections::BTreeSet<(u32, String)>> =
        BTreeMap::new();
    let refs_of = |func: u32, stmts: &[Statement]| {
        let mut refs = std::collections::HashSet::new();
        for (name, slot) in crate::analysis::closure::stamps::var_refs(stmts) {
            if let Some(slot) = slot {
                refs.insert((slot, func, name.to_string()));
            }
        }
        // A class method's copy that renders from its own IR lives inside the
        // class statement, where no per-function rename reaches; a reference
        // there never follows.
        for (name, slot) in class_method_refs(stmts, all_ir) {
            if let Some(slot) = slot {
                refs.insert((slot, IN_CLASS, name));
            }
        }
        refs
    };
    let refs: Vec<_> = all_ir
        .par_iter()
        .map(|(&func, stmts)| refs_of(func, stmts))
        .collect();
    for (slot, func, name) in refs.into_iter().flatten() {
        out.entry(slot).or_default().insert((func, name));
    }
    out
}

// Stands for "inside a class statement" among function ids.
const IN_CLASS: u32 = u32::MAX;

// Every variable reference in the bodies of the class methods `stmts` hold,
// nested classes included (the IR walker does not visit methods). A method
// whose function has a body of its own is left out: codegen prints that body
// (`inline_bodies`), renamed with its function, not the copy in the class, so
// its references are that function's and follow its renames
// (EARLY_STAMPS_PLAN.md E3; lodash's `regex4`, read in `runInContext`'s classes).
fn class_method_refs(
    stmts: &[Statement],
    all_ir: &BTreeMap<u32, Vec<Statement>>,
) -> Vec<(String, Option<crate::ir::SlotRef>)> {
    struct Classes<'b>(
        Vec<(String, Option<crate::ir::SlotRef>)>,
        &'b BTreeMap<u32, Vec<Statement>>,
    );
    impl<'a> Visitor<'a> for Classes<'_> {
        fn visit_statement(&mut self, s: &'a Statement) {
            if let Statement::Class { methods, .. } = s {
                for m in methods {
                    if matches!(&m.value, Expression::Function { id, .. } if self.1.contains_key(&id.0))
                    {
                        continue;
                    }
                    if let Some(body) = &m.body {
                        for (n, slot) in crate::analysis::closure::stamps::var_refs(body) {
                            self.0.push((n.to_string(), slot));
                        }
                        for st in body {
                            self.visit_statement(st);
                        }
                    }
                }
            }
            self.walk_statement(s);
        }
    }
    let mut c = Classes(Vec::new(), all_ir);
    for s in stmts {
        c.visit_statement(s);
    }
    c.0
}

// `owner_slot_names` for one owner's body only.
fn owner_slot_names_of(
    all_ir: &BTreeMap<u32, Vec<Statement>>,
    closure_ctx: &ClosureContext,
    owner: u32,
) -> OwnerSlotNames {
    let func = closure_ctx.scope_function(owner);
    let mut out = OwnerSlotNames::new();
    if let Some(stmts) = all_ir.get(&func) {
        add_owner_slot_names(func, stmts, closure_ctx, &mut out);
    }
    out
}

// Each name `stmts` reference, with the slots its stamped references name.
fn stamped_slots(
    stmts: &[Statement],
) -> std::collections::HashMap<&str, std::collections::BTreeSet<crate::ir::SlotRef>> {
    let mut out: std::collections::HashMap<&str, std::collections::BTreeSet<crate::ir::SlotRef>> =
        std::collections::HashMap::new();
    for (name, slot) in crate::analysis::closure::stamps::var_refs(stmts) {
        if let Some(slot) = slot {
            out.entry(name).or_default().insert(slot);
        }
    }
    out
}

// The stamped names a body assigns.
fn stamped_writes(stmts: &[Statement]) -> std::collections::HashSet<String> {
    struct W(std::collections::HashSet<String>);
    impl<'a> Visitor<'a> for W {
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                if v.slot.is_some() {
                    self.0.insert(v.name.clone());
                }
            }
            self.walk_assign_target(t);
        }
    }
    let mut w = W(Default::default());
    for s in stmts {
        w.visit_statement(s);
    }
    w.0
}

// The one slot of a set, if it has exactly one: a body that uses one name
// for two slots (I2) says nothing about either.
fn only_slot(slots: &std::collections::BTreeSet<crate::ir::SlotRef>) -> Option<crate::ir::SlotRef> {
    (slots.len() == 1).then(|| *slots.iter().next().unwrap())
}

fn param_index_stored_in_slot(
    parent_id: u32,
    slot: u32,
    closure_ctx: &ClosureContext,
    all_ir: &BTreeMap<u32, Vec<Statement>>,
    param_names: &BTreeMap<u32, Vec<Option<String>>>,
) -> Option<u32> {
    let mut slot_var: Option<&str> = None;
    if let Some(info) = closure_ctx.function_closures.get(&parent_id) {
        if let Some(ClosureSlotValue::Variable(v)) = info.slots.get(&slot) {
            slot_var = Some(v.as_str());
            if let Some(idx) = FactoryRoles::extract_param_index(v) {
                return Some(idx);
            }
            if let Some(names) = param_names.get(&parent_id) {
                for (i, n) in names.iter().enumerate() {
                    if n.as_deref() == Some(v.as_str()) {
                        return Some(i as u32);
                    }
                }
            }
        }
    }
    let stmts = all_ir.get(&parent_id)?;
    param_index_from_slot_store(
        stmts,
        slot,
        &owner_var(
            closure_ctx,
            &owner_slot_names_of(all_ir, closure_ctx, parent_id),
            parent_id,
            slot,
        ),
        slot_var,
        param_names.get(&parent_id).map(|v| v.as_slice()),
    )
}

fn param_index_from_slot_store(
    stmts: &[Statement],
    slot: u32,
    owner: &str,
    slot_var: Option<&str>,
    param_names: Option<&[Option<String>]>,
) -> Option<u32> {
    for stmt in stmts {
        if let Some(idx) =
            param_index_from_slot_store_stmt(stmt, slot, owner, slot_var, param_names)
        {
            return Some(idx);
        }
    }
    None
}

fn param_index_from_slot_store_stmt(
    stmt: &Statement,
    slot: u32,
    owner: &str,
    slot_var: Option<&str>,
    param_names: Option<&[Option<String>]>,
) -> Option<u32> {
    match stmt {
        Statement::Assign { target, value } => {
            let writes_slot = match target {
                AssignTarget::Binding(Binding::Variable(n))
                    if n == owner || slot_var.is_some_and(|s| n == s) =>
                {
                    true
                }
                AssignTarget::Binding(Binding::ClosureVar {
                    level: 0, slot: s, ..
                }) if *s == slot => true,
                _ => false,
            };
            if writes_slot {
                if let Some(idx) = param_index_of_expr(value, param_names) {
                    return Some(idx);
                }
            }
            None
        }
        Statement::Let { name, value, .. }
            if name == owner || slot_var.is_some_and(|s| name == s) =>
        {
            param_index_of_expr(value, param_names)
        }
        Statement::If {
            then_body,
            else_body,
            ..
        } => param_index_from_slot_store(then_body, slot, owner, slot_var, param_names)
            .or_else(|| param_index_from_slot_store(else_body, slot, owner, slot_var, param_names)),
        Statement::While { body, .. }
        | Statement::DoWhile { body, .. }
        | Statement::For { body, .. }
        | Statement::ForIn { body, .. }
        | Statement::ForOf { body, .. }
        | Statement::Block(body) => {
            param_index_from_slot_store(body, slot, owner, slot_var, param_names)
        }
        Statement::TryCatch {
            try_body,
            catch_body,
            finally_body,
            ..
        } => param_index_from_slot_store(try_body, slot, owner, slot_var, param_names)
            .or_else(|| param_index_from_slot_store(catch_body, slot, owner, slot_var, param_names))
            .or_else(|| {
                param_index_from_slot_store(finally_body, slot, owner, slot_var, param_names)
            }),
        Statement::Switch { cases, default, .. } => {
            for (_, body) in cases {
                if let Some(idx) =
                    param_index_from_slot_store(body, slot, owner, slot_var, param_names)
                {
                    return Some(idx);
                }
            }
            default
                .as_ref()
                .and_then(|d| param_index_from_slot_store(d, slot, owner, slot_var, param_names))
        }
        _ => None,
    }
}

fn param_index_of_expr(value: &Expression, param_names: Option<&[Option<String>]>) -> Option<u32> {
    match value {
        Expression::Value(Value::Parameter(idx)) => Some(*idx),
        Expression::Value(Value::Binding(Binding::Variable(n))) => {
            if let Some(idx) = FactoryRoles::extract_param_index(n) {
                return Some(idx);
            }
            if let Some(names) = param_names {
                for (i, name) in names.iter().enumerate() {
                    if name.as_deref() == Some(n.as_str()) {
                        return Some(i as u32);
                    }
                }
            }
            None
        }
        _ => None,
    }
}

fn fill_param_name(
    param_names: &mut BTreeMap<u32, Vec<Option<String>>>,
    func_id: u32,
    idx: u32,
    name: &str,
) {
    let idx = idx as usize;
    // A strict module cannot bind these (`function f(arguments)` does not parse).
    if idx >= crate::analysis::ipa::MAX_PARAM_SLOTS || matches!(name, "arguments" | "eval") {
        return;
    }
    let entry = param_names.entry(func_id).or_default();
    if entry.len() <= idx {
        entry.resize(idx + 1, None);
    }
    // Never collide with another parameter in this function.
    if entry
        .iter()
        .enumerate()
        .any(|(i, n)| i != idx && n.as_deref() == Some(name))
    {
        return;
    }
    match &entry[idx] {
        None => entry[idx] = Some(name.to_string()),
        Some(existing) if param_name_is_placeholder(existing) => {
            entry[idx] = Some(name.to_string());
        }
        Some(_) => {}
    }
}

fn param_name_is_placeholder(name: &str) -> bool {
    if crate::ir::placeholder::has_prefix(name) || name.starts_with("outer") {
        return true;
    }
    if let Some(rest) = name.strip_prefix("arg") {
        return rest.is_empty() || rest.chars().all(|c| c.is_ascii_digit());
    }
    matches!(name, "first" | "second" | "third" | "fourth" | "last")
}

// A type fallback, or a name made of the constant the slot first held
// (`_null`): renamed so in every body, it took the place of the name a later
// pass reads off the slot's real store (`set = new Set(items)`).
fn is_weak_usage_name(name: &str) -> bool {
    matches!(
        name,
        "lib" | "mod" | "obj" | "callback" | "arr" | "fn" | "table" | "ctor" | "store"
    ) || matches!(
        name.trim_end_matches(|c: char| c.is_ascii_digit()),
        "_null" | "_undefined" | "_true" | "_false"
    )
}

fn is_renamable_from_object_key(name: &str) -> bool {
    is_closure_name(name) || param_name_is_placeholder(name) || is_weak_usage_name(name)
}

// Walk object literals and `obj.key = var` after folding/reconstruct, and name
// the captured slot / parameter from the key even when the value is no longer
// a raw `closure_*` (a prior pass may have painted it `lib`).
fn apply_object_key_literals(
    all_ir: &mut BTreeMap<u32, Vec<Statement>>,
    closure_ctx: &mut ClosureContext,
    param_names: &mut BTreeMap<u32, Vec<Option<String>>>,
) -> usize {
    // (owner, slot) -> unique key, or None if ambiguous
    let mut slot_keys: BTreeMap<(u32, u32), Option<String>> = BTreeMap::new();
    // Same-function `{ login: arg0 }` / Parameter
    let mut direct_params: Vec<(u32, u32, String)> = Vec::new();

    let found: Vec<(u32, ObjectKeyHits)> = all_ir
        .par_iter()
        .map(|(&fid, stmts)| {
            let mut hits = ObjectKeyHits::default();
            for s in stmts {
                hits.visit_statement(s);
            }
            (fid, hits)
        })
        .collect();
    for (fid, hits) in &found {
        for hit in &hits.0 {
            if !is_usable_object_key(&hit.key) {
                continue;
            }
            if let Some(idx) = hit.param {
                direct_params.push((*fid, idx, hit.key.clone()));
            }
            let Some(var) = &hit.var else { continue };
            if !is_renamable_from_object_key(var) {
                continue;
            }
            // A block scope's slot, which the name's level does not find
            // (see the stamp check in `rename_closure_variables_cross_function`).
            if hit
                .slot
                .is_some_and(|s| closure_ctx.is_block_scope(s.owner))
            {
                continue;
            }
            if let Some(idx) = FactoryRoles::extract_param_index(var) {
                direct_params.push((*fid, idx, hit.key.clone()));
            }
            if let Some((owner, slot)) = resolve_var_to_slot(*fid, var, closure_ctx) {
                if slot_is_metro_role(closure_ctx, owner, slot) {
                    continue;
                }
                match slot_keys.get(&(owner, slot)) {
                    None => {
                        slot_keys.insert((owner, slot), Some(hit.key.clone()));
                    }
                    Some(Some(existing)) if existing != &hit.key => {
                        slot_keys.insert((owner, slot), None);
                    }
                    _ => {}
                }
            }
        }
    }

    for (fid, idx, key) in &direct_params {
        fill_param_name(param_names, *fid, *idx, key);
    }

    // A slot is renamed in every body that reads it, or not at all: renamed in
    // the owner alone, `exports.originalConsoleMethods = obj` left the
    // closures reading `obj`, which nothing bound any more.
    let stamped = stamped_slot_refs(all_ir);
    let mut names: BTreeMap<u32, std::collections::HashSet<String>> = BTreeMap::new();
    // A slot with two keys, or refused, keeps its name everywhere. Renamed in the
    // owner alone, `root.punycode = x; module.exports = x` printed the local as
    // `exports = {...}`, over the module's own, with its closures still reading `obj`.
    for ((owner, slot), key) in slot_keys.iter_mut() {
        let Some(k) = key.as_ref() else { continue };
        if !slot_readers(
            all_ir,
            closure_ctx,
            &stamped,
            &mut names,
            (*owner, *slot),
            k,
        ) {
            *key = None;
        }
    }

    // Each keyed slot is renamed where its stamp is, in every body, and in
    // the context (IDENTITY_PLAN.md A3 step 5a).
    let mut renames: Vec<(crate::ir::SlotRef, String)> = Vec::new();
    for ((owner, slot), key) in &slot_keys {
        let Some(key) = key else { continue };
        if let Some(idx) =
            param_index_stored_in_slot(*owner, *slot, closure_ctx, all_ir, param_names)
        {
            fill_param_name(param_names, *owner, idx, key);
        }
        renames.push((
            crate::ir::SlotRef {
                owner: *owner,
                slot: *slot,
            },
            key.clone(),
        ));
    }
    let done =
        crate::analysis::closure::rename::rename_slots(all_ir, closure_ctx, &renames, param_names);
    log::debug!(
        target: "slots",
        "object keys renamed {} slots ({} references), refused {}",
        done.slots.len(),
        done.refs,
        done.refused.len()
    );
    done.refs
}

// Whether every body other than the owner's that reads the slot can take
// `key`: none is a class method (no per-function rename reaches one), none
// reads that name unstamped without writing it (a read that may mean the slot
// or not), and neither they nor the bodies between them and the owner already
// use `key` for something else.
fn slot_readers(
    all_ir: &BTreeMap<u32, Vec<Statement>>,
    closure_ctx: &ClosureContext,
    stamped: &BTreeMap<crate::ir::SlotRef, std::collections::BTreeSet<(u32, String)>>,
    names: &mut BTreeMap<u32, std::collections::HashSet<String>>,
    (owner, slot): (u32, u32),
    key: &str,
) -> bool {
    let owner_fn = closure_ctx.scope_function(owner);
    let this = crate::ir::SlotRef { owner, slot };
    let refs = stamped.get(&this);
    let mut bodies = std::collections::BTreeSet::new();
    for (f, old) in refs.into_iter().flatten() {
        if *f == owner_fn {
            continue;
        }
        if *f == IN_CLASS {
            return false;
        }
        let others: Vec<Option<crate::ir::SlotRef>> = all_ir
            .get(f)
            .map(|stmts| {
                crate::analysis::closure::stamps::var_refs(stmts)
                    .into_iter()
                    .filter(|(n, s)| n == old && *s != Some(this))
                    .map(|(_, s)| s)
                    .collect()
            })
            .unwrap_or_default();
        if others.contains(&None) && !writes_unstamped(&all_ir[f], old) {
            return false;
        }
        bodies.insert(*f);
        let mut seen = std::collections::HashSet::from([*f]);
        let mut g = *f;
        while let Some(&p) = closure_ctx.parent_function.get(&g) {
            if p == owner_fn || !seen.insert(p) {
                break;
            }
            bodies.insert(p);
            g = p;
        }
    }
    let clash = bodies.iter().any(|f| {
        let reads_as_key = refs.into_iter().flatten().any(|(r, n)| r == f && n == key);
        !reads_as_key
            && names
                .entry(*f)
                .or_insert_with(|| all_ir.get(f).map(|s| names_in(s)).unwrap_or_default())
                .contains(key)
    });
    !clash
}

// Whether `stmts` assign `name` unstamped: a local of the body's own, which an
// unstamped read of that name means too (a slot read that lost its stamp
// would be shadowed by it already).
fn writes_unstamped(stmts: &[Statement], name: &str) -> bool {
    struct W<'n>(&'n str, bool);
    impl<'a> Visitor<'a> for W<'_> {
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                self.1 |= v.slot.is_none() && v.name == self.0;
            }
            self.walk_assign_target(t);
        }
        fn visit_statement(&mut self, s: &'a Statement) {
            if let Statement::Let { name, .. } = s {
                self.1 |= name.slot.is_none() && name.name == self.0;
            }
            self.walk_statement(s);
        }
    }
    let mut w = W(name, false);
    for s in stmts {
        w.visit_statement(s);
    }
    w.1
}

#[derive(Default)]
struct ObjectKeyHits(Vec<ObjectKeyHit>);

struct ObjectKeyHit {
    key: String,
    var: Option<String>,
    // The variable's stamp.
    slot: Option<crate::ir::SlotRef>,
    param: Option<u32>,
}

impl<'a> Visitor<'a> for ObjectKeyHits {
    fn visit_statement(&mut self, stmt: &'a Statement) {
        if let Statement::Assign {
            target: AssignTarget::Member { property, .. },
            value,
        } = stmt
        {
            self.record(property.clone(), value);
        }
        self.walk_statement(stmt);
    }

    fn visit_expression(&mut self, expr: &'a Expression) {
        if let Expression::Object { properties } = expr {
            for p in properties {
                if let Some(key) = ident_from_property(&p.key) {
                    self.record(key, &p.value);
                }
            }
        }
        self.walk_expression(expr);
    }
}

impl ObjectKeyHits {
    fn record(&mut self, key: String, value: &Expression) {
        match value {
            Expression::Value(Value::Binding(Binding::Variable(n))) => self.0.push(ObjectKeyHit {
                key,
                var: Some(n.name.clone()),
                slot: n.slot,
                param: None,
            }),
            Expression::Value(Value::Parameter(idx)) => self.0.push(ObjectKeyHit {
                key,
                var: None,
                slot: None,
                param: Some(*idx),
            }),
            _ => {}
        }
    }
}

fn slot_is_metro_role(closure_ctx: &ClosureContext, owner: u32, slot: u32) -> bool {
    matches!(
        closure_ctx
            .function_closures
            .get(&owner)
            .and_then(|info| info.slots.get(&slot)),
        Some(ClosureSlotValue::Variable(v))
            if matches!(
                v.as_str(),
                "require"
                    | "dependencyMap"
                    | "exports"
                    | "module"
                    | "global"
                    | "importDefault"
                    | "importAll"
                    | "args"
            )
    )
}

fn resolve_var_to_slot(
    func_id: u32,
    name: &str,
    closure_ctx: &ClosureContext,
) -> Option<(u32, u32)> {
    if let Some((level, slot)) = parse_closure_capture(name) {
        let owner = if level == 0 {
            closure_ctx.parent_function.get(&func_id).copied()
        } else {
            closure_ctx.slot_owner(func_id, level)
        };
        return owner.map(|o| (o, slot));
    }
    // Already-renamed capture: match the current slot value walking outward.
    let mut current = func_id;
    for _ in 0..8 {
        if let Some(info) = closure_ctx.function_closures.get(&current) {
            let mut matches: Vec<u32> = info
                .slots
                .iter()
                .filter_map(|(&slot, val)| match val {
                    ClosureSlotValue::Variable(v) if v == name => Some(slot),
                    _ => None,
                })
                .collect();
            if matches.len() == 1 {
                return Some((current, matches.remove(0)));
            }
        }
        current = *closure_ctx.parent_function.get(&current)?;
    }
    None
}

// Single-function fallback (for functions without a known parent in ClosureContext).
pub fn rename_closure_variables(stmts: &mut [Statement]) -> usize {
    let mut usage_map: BTreeMap<String, ClosureUsageInfo> = BTreeMap::new();
    for stmt in stmts.iter() {
        collect_closure_usage_in_stmt(stmt, &mut usage_map);
    }

    if usage_map.is_empty() {
        return 0;
    }

    let mut renames: BTreeMap<String, String> = BTreeMap::new();
    let mut used_names: std::collections::HashSet<String> = std::collections::HashSet::new();
    collect_existing_names(stmts, &mut used_names);

    for (closure_name, info) in &usage_map {
        if let Some(inferred) = infer_name_from_closure_usage(info, None) {
            let unique = make_unique_name(&inferred, &mut used_names);
            renames.insert(closure_name.clone(), unique);
        }
    }

    if renames.is_empty() {
        return 0;
    }

    let count = renames.len();
    crate::analysis::naming::rename_variables_in_stmts(stmts, &renames);
    count
}

// Collect all non-closure variable names already in use in the statement tree.
pub(super) fn collect_existing_names(
    stmts: &[Statement],
    names: &mut std::collections::HashSet<String>,
) {
    for stmt in stmts {
        collect_names_in_stmt(stmt, names);
    }
}

// The variables a pattern assigns.
fn pattern_variables(target: &AssignTarget) -> Vec<&crate::ir::Var> {
    struct Assigned<'a>(Vec<&'a crate::ir::Var>);
    impl<'a> crate::ir::Visitor<'a> for Assigned<'a> {
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                self.0.push(v);
            }
            self.walk_assign_target(t);
        }
    }
    if matches!(target, AssignTarget::Binding(_)) {
        return Vec::new();
    }
    let mut found = Assigned(Vec::new());
    crate::ir::Visitor::visit_assign_target(&mut found, target);
    found.0
}

fn collect_names_in_stmt(stmt: &Statement, names: &mut std::collections::HashSet<String>) {
    // A class binds its name like a `let` does; a capture named after
    // `NativeModules.ExternalPip` next to `class ExternalPip` does not parse.
    if let Statement::Class { name, .. } = stmt {
        names.insert(name.name.clone());
    }
    match stmt {
        Statement::Assign { target, value } => {
            if let AssignTarget::Binding(Binding::Variable(v)) = target {
                if !is_closure_name(v) {
                    names.insert(v.name.clone());
                }
            }
            for v in pattern_variables(target) {
                if !is_closure_name(v) {
                    names.insert(v.name.clone());
                }
            }
            collect_names_in_expr(value, names);
        }
        Statement::Let { name, value, .. } => {
            if !is_closure_name(name) {
                names.insert(name.name.clone());
            }
            collect_names_in_expr(value, names);
        }
        Statement::Expr(e) | Statement::Return(Some(e)) | Statement::Throw(e) => {
            collect_names_in_expr(e, names);
        }
        Statement::If {
            condition,
            then_body,
            else_body,
        } => {
            collect_names_in_expr(condition, names);
            for s in then_body {
                collect_names_in_stmt(s, names);
            }
            for s in else_body {
                collect_names_in_stmt(s, names);
            }
        }
        Statement::While { condition, body } | Statement::DoWhile { body, condition } => {
            collect_names_in_expr(condition, names);
            for s in body {
                collect_names_in_stmt(s, names);
            }
        }
        Statement::For {
            init,
            condition,
            update,
            body,
        } => {
            if let Some(s) = init {
                collect_names_in_stmt(s, names);
            }
            if let Some(e) = condition {
                collect_names_in_expr(e, names);
            }
            if let Some(s) = update {
                collect_names_in_stmt(s, names);
            }
            for s in body {
                collect_names_in_stmt(s, names);
            }
        }
        Statement::ForOf {
            variable,
            iterable,
            body,
        } => {
            names.insert(variable.clone());
            collect_names_in_expr(iterable, names);
            for s in body {
                collect_names_in_stmt(s, names);
            }
        }
        Statement::ForIn {
            variable,
            object,
            body,
        } => {
            names.insert(variable.clone());
            collect_names_in_expr(object, names);
            for s in body {
                collect_names_in_stmt(s, names);
            }
        }
        Statement::TryCatch {
            try_body,
            catch_body,
            finally_body,
            ..
        } => {
            for s in try_body {
                collect_names_in_stmt(s, names);
            }
            for s in catch_body {
                collect_names_in_stmt(s, names);
            }
            for s in finally_body {
                collect_names_in_stmt(s, names);
            }
        }
        Statement::Switch {
            discriminant,
            cases,
            default,
        } => {
            collect_names_in_expr(discriminant, names);
            for (e, stmts) in cases {
                collect_names_in_expr(e, names);
                for s in stmts {
                    collect_names_in_stmt(s, names);
                }
            }
            if let Some(stmts) = default {
                for s in stmts {
                    collect_names_in_stmt(s, names);
                }
            }
        }
        Statement::Block(stmts) => {
            for s in stmts {
                collect_names_in_stmt(s, names);
            }
        }
        _ => {}
    }
}

fn collect_names_in_expr(expr: &Expression, names: &mut std::collections::HashSet<String>) {
    match expr {
        Expression::Value(Value::Binding(Binding::Variable(v))) => {
            if !is_closure_name(v) {
                names.insert(v.name.clone());
            }
        }
        Expression::Call { callee, arguments } => {
            collect_names_in_expr(callee, names);
            for a in arguments {
                collect_names_in_expr(a, names);
            }
        }
        Expression::Member { object, .. } => {
            collect_names_in_expr(object, names);
        }
        Expression::Binary { left, right, .. } => {
            collect_names_in_expr(left, names);
            collect_names_in_expr(right, names);
        }
        Expression::Unary { operand, .. } => {
            collect_names_in_expr(operand, names);
        }
        Expression::Assignment { target, value } => {
            crate::ir::for_each_target_expression(target, &mut |e| collect_names_in_expr(e, names));
            collect_names_in_expr(value, names);
        }
        _ => {}
    }
}

// Generate a unique name that doesn't collide with existing names.
pub(super) fn make_unique_name(base: &str, used: &mut std::collections::HashSet<String>) -> String {
    let sanitized = super::suggestions::sanitize_name(base);
    if used.insert(sanitized.clone()) {
        return sanitized;
    }
    let mut counter = 2u32;
    loop {
        let candidate = format!("{sanitized}{counter}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
        counter += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::ClosureInfo;
    use crate::ir::{ObjectProperty, PropertyKey};

    fn var(name: &str) -> Expression {
        Expression::Value(Value::Binding(Binding::Variable(name.into())))
    }

    fn object_with(key: &str, value: Expression) -> Expression {
        Expression::Object {
            properties: vec![ObjectProperty {
                key: PropertyKey::Ident(key.to_string()),
                value,
            }],
        }
    }

    #[test]
    fn parse_two_number_capture() {
        assert_eq!(parse_closure_capture("closure_1_0"), Some((1, 0)));
        assert_eq!(parse_closure_capture("closure_0"), Some((0, 0)));
        assert_eq!(parse_closure_capture("closure_1_6"), Some((1, 6)));
        assert_eq!(parse_closure_capture("c3"), Some((0, 3)));
        assert!(parse_closure_capture("login").is_none());
    }

    // `const channelId = arg0; () => channelId.channelId`: the field's word is
    // not the parameter's. An import read the same way keeps it.
    #[test]
    fn a_captured_value_is_not_named_after_its_field() {
        let name_of = |value: Expression, module: bool| {
            let mut ctx = ClosureContext::new();
            ctx.add_child(0, 1);
            ctx.add_child(1, 2);
            if module {
                ctx.module_factories.insert(1);
            }
            let slot = |name: &str| {
                Binding::Variable(crate::ir::Var::with_slot(
                    name,
                    Some(crate::ir::SlotRef { owner: 1, slot: 0 }),
                ))
            };
            let store = Statement::Assign {
                target: AssignTarget::Binding(slot("closure_0")),
                value,
            };
            let read = Statement::Return(Some(Expression::Member {
                object: Box::new(Expression::Value(Value::Binding(slot("closure_1_0")))),
                property: PropertyKey::Ident("channelId".into()),
                optional: false,
            }));
            let mut all_ir = BTreeMap::from([(1, vec![store]), (2, vec![read])]);
            rename_closure_variables_cross_function(&mut all_ir, &mut ctx, &mut BTreeMap::new());
            match &all_ir[&1][0] {
                Statement::Assign {
                    target: AssignTarget::Binding(Binding::Variable(v)),
                    ..
                } => v.name.clone(),
                s => panic!("{s:?}"),
            }
        };
        assert_eq!(
            name_of(Expression::Value(Value::Parameter(0)), false),
            "obj"
        );
        assert_eq!(name_of(var("tmp"), false), "obj");
        assert_eq!(name_of(Expression::Value(Value::This), false), "_self");
        let walk = Expression::Member {
            object: Box::new(var("tmp")),
            property: PropertyKey::Ident("channelId".into()),
            optional: false,
        };
        assert_eq!(name_of(walk, false), "channelId");
        assert_eq!(name_of(var("tmp"), true), "channelId");
    }

    #[test]
    fn object_key_names_captured_param() {
        // Parent (fid 1) stores param 0 into env slot 0. Child (fid 2) uses
        // `{ login: closure_1_0 }`. The key is ground truth for the param.
        let mut ctx = ClosureContext::new();
        ctx.add_child(1, 2);
        let mut info = ClosureInfo::new();
        info.store_slot(0, ClosureSlotValue::Variable("arg0".into()));
        ctx.add_closure_info(1, info);

        let mut all_ir = BTreeMap::new();
        all_ir.insert(
            1,
            vec![Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(crate::ir::Var::with_slot(
                    "closure_0",
                    Some(crate::ir::SlotRef { owner: 1, slot: 0 }),
                ))),
                value: Expression::Value(Value::Parameter(0)),
            }],
        );
        all_ir.insert(
            2,
            vec![Statement::Return(Some(object_with(
                "login",
                // Stamped, as every reference is by W10.
                Expression::Value(Value::Binding(Binding::Variable(
                    crate::ir::Var::with_slot(
                        "closure_1_0",
                        Some(crate::ir::SlotRef { owner: 1, slot: 0 }),
                    ),
                ))),
            )))],
        );

        let mut param_names = BTreeMap::new();
        let renamed =
            rename_closure_variables_cross_function(&mut all_ir, &mut ctx, &mut param_names);
        assert!(renamed > 0, "child capture should be renamed");
        assert_eq!(
            param_names
                .get(&1)
                .and_then(|v| v.first())
                .cloned()
                .flatten(),
            Some("login".to_string())
        );

        let child = format!("{:?}", all_ir.get(&2).unwrap());
        assert!(
            child.contains("login"),
            "child body should use login, got {child}"
        );
        assert!(
            !child.contains("closure_1_0"),
            "child should not keep the diagnostic capture name, got {child}"
        );
    }

    #[test]
    fn object_key_overrides_placeholder_param() {
        let mut ctx = ClosureContext::new();
        ctx.add_child(1, 2);
        let mut info = ClosureInfo::new();
        info.store_slot(0, ClosureSlotValue::Variable("arg0".into()));
        ctx.add_closure_info(1, info);

        let mut all_ir = BTreeMap::new();
        all_ir.insert(
            1,
            vec![Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable("closure_0".into())),
                value: Expression::Value(Value::Parameter(0)),
            }],
        );
        all_ir.insert(
            2,
            vec![Statement::Expr(object_with("login", var("closure_1_0")))],
        );

        let mut param_names = BTreeMap::new();
        param_names.insert(1, vec![Some("closure_1_6".into())]);
        rename_closure_variables_cross_function(&mut all_ir, &mut ctx, &mut param_names);
        assert_eq!(
            param_names
                .get(&1)
                .and_then(|v| v.first())
                .cloned()
                .flatten(),
            Some("login".to_string()),
            "object-key ground truth must replace a leaked closure_* param name"
        );
    }

    #[test]
    fn member_assign_key_names_capture() {
        let mut ctx = ClosureContext::new();
        ctx.add_child(1, 2);
        let mut info = ClosureInfo::new();
        info.store_slot(0, ClosureSlotValue::Variable("arg0".into()));
        ctx.add_closure_info(1, info);

        let mut all_ir = BTreeMap::new();
        all_ir.insert(1, vec![]);
        all_ir.insert(
            2,
            vec![Statement::Assign {
                target: AssignTarget::Member {
                    object: var("obj"),
                    property: "login".into(),
                },
                value: var("closure_1_0"),
            }],
        );

        let mut param_names = BTreeMap::new();
        rename_closure_variables_cross_function(&mut all_ir, &mut ctx, &mut param_names);
        assert_eq!(
            param_names
                .get(&1)
                .and_then(|v| v.first())
                .cloned()
                .flatten(),
            Some("login".to_string())
        );
    }

    #[test]
    fn recovers_login_from_already_renamed_lib() {
        // W10 painted the capture `lib` (type fallback). After reconstruct the
        // object key is visible as `{ login: lib }` and must still recover login.
        let mut ctx = ClosureContext::new();
        ctx.add_child(1, 2);
        let mut info = ClosureInfo::new();
        info.store_slot(0, ClosureSlotValue::Variable("lib".into()));
        ctx.add_closure_info(1, info);

        let mut all_ir = BTreeMap::new();
        all_ir.insert(
            1,
            vec![Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable("lib".into())),
                value: Expression::Value(Value::Parameter(0)),
            }],
        );
        all_ir.insert(
            2,
            vec![Statement::Return(Some(object_with("login", var("lib"))))],
        );

        let mut param_names = BTreeMap::new();
        rename_closure_variables_cross_function(&mut all_ir, &mut ctx, &mut param_names);
        assert_eq!(
            param_names
                .get(&1)
                .and_then(|v| v.first())
                .cloned()
                .flatten(),
            Some("login".to_string())
        );
        let child = format!("{:?}", all_ir.get(&2).unwrap());
        assert!(
            child.contains("login") && !child.contains("Variable(\"lib\")"),
            "lib must be renamed to login, got {child}"
        );
    }

    #[test]
    fn an_object_key_renames_the_slot_in_every_reader() {
        // `exports.originalConsoleMethods = obj` in the owner names its slot;
        // the child reading the slot, by stamp, follows (the module oracle's
        // never-assigned `obj`).
        let mut ctx = ClosureContext::new();
        ctx.add_child(1, 2);
        let mut info = ClosureInfo::new();
        info.store_slot(0, ClosureSlotValue::Variable("obj".into()));
        ctx.add_closure_info(1, info);
        let stamped = || {
            Expression::Value(Value::Binding(Binding::Variable(crate::ir::Var {
                name: "obj".into(),
                slot: Some(crate::ir::SlotRef { owner: 1, slot: 0 }),
                local: None,
            })))
        };
        let mut all_ir = BTreeMap::new();
        all_ir.insert(
            1,
            vec![Statement::Assign {
                target: AssignTarget::Member {
                    object: var("exports"),
                    property: "originalConsoleMethods".into(),
                },
                value: stamped(),
            }],
        );
        // The child also has a local `obj` of its own, which stays.
        all_ir.insert(
            2,
            vec![
                Statement::Assign {
                    target: AssignTarget::Binding(Binding::Variable("obj".into())),
                    value: Expression::Object { properties: vec![] },
                },
                Statement::Return(Some(Expression::member(stamped(), "log"))),
            ],
        );
        let mut param_names = BTreeMap::new();
        rename_closure_variables_cross_function(&mut all_ir, &mut ctx, &mut param_names);
        let child = &all_ir[&2];
        assert_eq!(
            child[1],
            Statement::Return(Some(Expression::member(
                Expression::Value(Value::Binding(Binding::Variable(crate::ir::Var {
                    name: "originalConsoleMethods".into(),
                    slot: Some(crate::ir::SlotRef { owner: 1, slot: 0 }),
                    local: None,
                }))),
                "log"
            )))
        );
        assert!(
            matches!(&child[0], Statement::Assign { target: AssignTarget::Binding(Binding::Variable(v)), .. } if v.name == "obj"),
            "the child's own `obj` was renamed: {:?}",
            child[0]
        );
    }

    #[test]
    fn a_slot_with_two_object_keys_keeps_its_name_everywhere() {
        // `root.punycode = obj; freeModule.exports = obj`: neither key names the
        // slot. Renaming the owner's copy anyway printed the local as `exports`,
        // over the module's own, with the child still reading `obj`.
        let mut ctx = ClosureContext::new();
        ctx.add_child(1, 2);
        let mut info = ClosureInfo::new();
        info.store_slot(0, ClosureSlotValue::Variable("obj".into()));
        ctx.add_closure_info(1, info);
        let stamped = || {
            Expression::Value(Value::Binding(Binding::Variable(crate::ir::Var {
                name: "obj".into(),
                slot: Some(crate::ir::SlotRef { owner: 1, slot: 0 }),
                local: None,
            })))
        };
        let store = |property: &str| Statement::Assign {
            target: AssignTarget::Member {
                object: var("target"),
                property: property.into(),
            },
            value: stamped(),
        };
        let mut all_ir = BTreeMap::new();
        all_ir.insert(1, vec![store("punycode"), store("exports")]);
        all_ir.insert(2, vec![Statement::Return(Some(stamped()))]);
        let mut param_names = BTreeMap::new();
        rename_closure_variables_cross_function(&mut all_ir, &mut ctx, &mut param_names);
        assert_eq!(all_ir[&1], vec![store("punycode"), store("exports")]);
        assert_eq!(all_ir[&2], vec![Statement::Return(Some(stamped()))]);
    }

    #[test]
    fn does_not_rename_metro_require_from_object_key() {
        let mut ctx = ClosureContext::new();
        ctx.add_child(1, 2);
        let mut info = ClosureInfo::new();
        info.store_slot(1, ClosureSlotValue::Variable("require".into()));
        ctx.add_closure_info(1, info);

        let mut all_ir = BTreeMap::new();
        all_ir.insert(1, vec![]);
        all_ir.insert(
            2,
            // Stamped, as every capture is by W10 (renamed by its stamp).
            vec![Statement::Return(Some(object_with(
                "login",
                Expression::Value(Value::Binding(Binding::Variable(
                    crate::ir::Var::with_slot(
                        "closure_1_1",
                        Some(crate::ir::SlotRef { owner: 1, slot: 1 }),
                    ),
                ))),
            )))],
        );

        let mut param_names = BTreeMap::new();
        rename_closure_variables_cross_function(&mut all_ir, &mut ctx, &mut param_names);
        assert!(
            !param_names.contains_key(&1)
                || param_names[&1]
                    .iter()
                    .all(|n| n.as_deref() != Some("login")),
            "must not steal the require slot name from an object key"
        );
        let child = format!("{:?}", all_ir.get(&2).unwrap());
        assert!(
            child.contains("require") || child.contains("closure_1_1"),
            "require capture must not become login, got {child}"
        );
    }
}
