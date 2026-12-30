// Merge ancestor slot maps, reanalyze whole-program, IPA/Metro name hooks.
use super::super::info::{
    encode_level_slot, is_own_slot, level_of_key, slot_of_key, ClosureInfo, ClosureSlotValue,
    MAX_LEVEL,
};
use super::walk::is_parameter_placeholder;
use super::{ClosureContext, ScopeRef};
use crate::ir::Statement;
use std::collections::{BTreeMap, HashSet};

// The entry of the lowest key that holds `slot`.
fn under<V>(table: &BTreeMap<u32, V>, slot: u32) -> Option<&V> {
    table.get(&slot).or_else(|| {
        (table.iter().rev())
            .take_while(|(k, _)| !is_own_slot(**k))
            .filter(|(k, _)| slot_of_key(**k) == slot)
            .last()
            .map(|(_, v)| v)
    })
}

impl ClosureContext {
    // The block scopes `function_id` built and still holds, by builder level.
    fn built_blocks(&self, function_id: u32) -> impl Iterator<Item = (u32, u32)> + '_ {
        self.block_index
            .range((function_id, 0)..=(function_id, u32::MAX))
            .map(|(&(_, level), &scope)| (level, scope))
            .filter(move |(_, scope)| self.block_function.get(scope) == Some(&function_id))
    }

    /// `get_closure_info_for(owner).get_slot_name(slot)` for a slot of the
    /// owner's own, without merging what the owner sees of its ancestors.
    pub fn own_slot_name(&self, owner: u32, slot: u32) -> String {
        if !is_own_slot(slot) {
            return self.get_closure_info_for(owner).get_slot_name(slot);
        }
        let mut one = ClosureInfo::new();
        let local = self.function_closures.get(&owner);
        let level_0 = self
            .built_blocks(owner)
            .take_while(|(level, _)| *level == 0)
            .filter_map(|(_, scope)| self.function_closures.get(&scope));
        // The function's own table goes over a block's.
        for info in level_0.chain(local) {
            if let Some(value) = info.slots.get(&slot) {
                one.slots.insert(slot, value.clone());
            }
            if let Some(name) = info.names.get(&slot) {
                one.names.insert(slot, name.clone());
            }
        }
        one.get_slot_name(slot)
    }

    pub fn get_closure_info_for(&self, function_id: u32) -> ClosureInfo {
        let mut combined = ClosureInfo::new();

        // Build a list of all ancestors (parent, grandparent, etc.)
        // Use visited set to break cycles in parent_function map.
        let mut ancestors = Vec::new();
        let mut visited = std::collections::HashSet::new();
        visited.insert(function_id);
        let mut current = function_id;
        while let Some(&parent) = self.parent_function.get(&current) {
            if !visited.insert(parent) {
                break;
            }
            ancestors.push(parent);
            current = parent;
        }

        // The block environments this function built are addressed, inside
        // it, by the builder level the synthetic scope remembers.
        // A step's blocks a generator wrapper took over are the wrapper's.
        for (level, scope) in self.built_blocks(function_id) {
            if let Some(info) = self.function_closures.get(&scope) {
                for (&slot, value) in &info.slots {
                    combined
                        .slots
                        .entry(encode_level_slot(level, slot))
                        .or_insert_with(|| value.clone());
                }
                for (&slot, name) in &info.names {
                    combined
                        .names
                        .entry(encode_level_slot(level, slot))
                        .or_insert_with(|| name.clone());
                }
            }
        }

        // IR contract (see ir/builder/env_state.rs):
        //   ClosureVar.level 0 = this function's environment
        //   ClosureVar.level 1 = direct parent, 2 = grandparent, …
        // Ancestor depth d maps to IR level d+1. Keys never collide with local
        // level-0 slots that share the same slot *index*.
        for (depth, &ancestor) in ancestors.iter().enumerate() {
            if let Some(ancestor_info) = self.function_closures.get(&ancestor) {
                let ir_level = (depth as u32) + 1;
                for (&slot, value) in &ancestor_info.slots {
                    // A block scope of the ancestor is not one of its slots.
                    if !is_own_slot(slot) {
                        continue;
                    }
                    let key = encode_level_slot(ir_level, slot);
                    // Closer ancestors win if a deeper one already filled the key
                    // (should not happen, each level is unique).
                    combined.slots.entry(key).or_insert_with(|| value.clone());
                    if let Some(name) = ancestor_info.names.get(&slot) {
                        combined.names.entry(key).or_insert_with(|| name.clone());
                    }
                }
            }
        }

        // Local env (IR level 0) is this function's own environment and nothing
        // else: every closure-relative load is level 1 or more
        // (`EnvRegMap::parent_env_level`). Level 0 used to be read as "often the
        // captured parent environment", and an ancestor's slot was merged in at
        // level 0 when the local one was missing or looked temporary; once the
        // levels were right, that put a parent's variable under the name of the
        // function's own slot of the same index.
        if let Some(local_info) = self.function_closures.get(&function_id) {
            for (slot, value) in &local_info.slots {
                combined.slots.insert(*slot, value.clone());
            }
            for (slot, name) in &local_info.names {
                combined.names.insert(*slot, name.clone());
            }
        }

        combined
    }

    /// Whether `get_closure_info_for` has any slot.
    pub fn sees_slots(&self, function_id: u32) -> bool {
        let of = |f: u32| self.function_closures.get(&f);
        let any = |f: u32| of(f).is_some_and(|info| !info.slots.is_empty());
        any(function_id)
            || (self.built_blocks(function_id)).any(|(_, scope)| any(scope))
            || (self.ancestors_of(function_id).into_iter())
                .filter_map(of)
                .any(|info| info.slots.keys().any(|&slot| is_own_slot(slot)))
    }

    /// What `get_closure_info_for` has under `key` alone: in a function of
    /// thousands of slots, merging them all for each function inside is what took
    /// the time.
    pub fn closure_info_of(&self, function_id: u32, key: u32) -> ClosureInfo {
        let (level, slot) = (level_of_key(key), slot_of_key(key));
        let mut value = None;
        let mut name = None;
        for (_, scope) in self
            .built_blocks(function_id)
            .filter(|(built, _)| (*built).min(MAX_LEVEL) == level)
        {
            let Some(info) = self.function_closures.get(&scope) else {
                continue;
            };
            // Its own slot, or else one its table holds under a level.
            value = value.or_else(|| under(&info.slots, slot));
            name = name.or_else(|| under(&info.names, slot));
        }
        if level > 0 {
            let ancestors = self.ancestors_of(function_id);
            let count = if level == MAX_LEVEL { usize::MAX } else { 1 };
            for ancestor in ancestors.iter().skip(level as usize - 1).take(count) {
                let Some(info) = self.function_closures.get(ancestor) else {
                    continue;
                };
                if let Some(v) = info.slots.get(&slot) {
                    value = value.or(Some(v));
                    name = name.or_else(|| info.names.get(&slot));
                }
            }
        }
        if let Some(own) = self.function_closures.get(&function_id) {
            value = own.slots.get(&key).or(value);
            name = own.names.get(&key).or(name);
        }
        ClosureInfo {
            slots: value.map(|v| (key, v.clone())).into_iter().collect(),
            names: name.map(|n| (key, n.clone())).into_iter().collect(),
        }
    }

    pub fn resolve_closure_var(
        &self,
        function_id: u32,
        level: u32,
        slot: u32,
    ) -> Option<ClosureSlotValue> {
        // Walk up the parent chain to the appropriate level.
        // Break on cycles to avoid infinite loops.
        let mut current = function_id;
        let mut visited = std::collections::HashSet::new();
        visited.insert(current);
        for _ in 0..=level {
            let parent = *self.parent_function.get(&current)?;
            if !visited.insert(parent) {
                return None;
            }
            current = parent;
        }

        self.function_closures
            .get(&current)?
            .slots
            .get(&slot)
            .cloned()
    }

    // For each function, if its closure slots store generic `argN` names,
    // replace them with the IPA-inferred names from the same function.
    pub fn update_with_ipa_names(&mut self, param_names: &BTreeMap<u32, Vec<Option<String>>>) {
        for (&func_id, info) in self.function_closures.iter_mut() {
            if let Some(names) = param_names.get(&func_id) {
                info.update_with_param_names(names);
            }
        }
    }

    /// Apply Metro factory param role names (`arg1`→`require`, …) only to
    /// functions that are actual Metro factories (`is_factory`).
    ///
    /// Must not be applied to arbitrary functions: their `argN` are normal
    /// parameters, not Metro roles (see Babel helpers mislabeled as `require`).
    pub fn apply_metro_factory_param_roles(
        &mut self,
        roles_for: impl Fn(u32) -> Option<crate::analysis::metro::FactoryRoles>,
    ) {
        for (&func_id, info) in self.function_closures.iter_mut() {
            if let Some(roles) = roles_for(func_id) {
                info.apply_metro_param_roles(&roles);
            }
        }
    }

    pub fn get_function_name(&self, function_id: u32) -> Option<&str> {
        self.function_names.get(&function_id).map(|s| s.as_str())
    }

    /// Walk `level` hops up the parent chain from `from_fn`.
    /// level 1 → direct parent, level 2 → grandparent, …
    pub fn ancestor_at(&self, from_fn: u32, level: u32) -> Option<u32> {
        if level == 0 {
            return Some(from_fn);
        }
        let mut current = from_fn;
        let mut visited = HashSet::new();
        visited.insert(current);
        for _ in 0..level {
            let parent = *self.parent_function.get(&current)?;
            if !visited.insert(parent) {
                return None;
            }
            current = parent;
        }
        Some(current)
    }

    // Why `slot_owner(func, level)` has no answer, for the trace.
    pub fn why_no_owner(&self, func: u32, level: u32) -> String {
        if level >= crate::ir::NESTED_ENV_LEVEL_BASE {
            return format!(
                "block level {} not indexed",
                level - crate::ir::NESTED_ENV_LEVEL_BASE
            );
        }
        let mut current = func;
        let mut seen = HashSet::from([func]);
        for k in 0..level {
            match self.parent_function.get(&current) {
                None => return format!("F{current} (step {k}) has no parent"),
                Some(&p) if !seen.insert(p) => return format!("cycle at F{p}"),
                Some(&p) => current = p,
            }
        }
        "placed".to_string()
    }

    /// Re-scan all function IR to refresh slot maps and parent edges.
    ///
    /// Call after semantic naming / IPA so stores capture meaningful variable
    /// names, not only pre-naming `argN`/`tmp*`. Rebuilds `function_closures`
    /// while merging parent edges. Applies deferred level≥1 stores onto the
    /// correct ancestor (nested body writing into a parent env).
    pub fn reanalyze_all(&mut self, all_ir: &BTreeMap<u32, Vec<Statement>>) {
        self.function_closures.clear();
        // Block scopes keep their ids: they are keyed by creation site, and a
        // stamp baked before this scan (F26, the class pass's method bodies)
        // names them by id. Numbering them again sent those stamps to
        // whichever block took the number (lodash's `runInContext` classes read
        // F8682's block for F18926's; EARLY_STAMPS_PLAN.md).
        let mut deferred: Vec<super::walk::Deferred> = Vec::new();
        let mut keys: Vec<u32> = all_ir.keys().copied().collect();
        keys.sort();
        for fid in keys {
            let Some(stmts) = all_ir.get(&fid) else {
                continue;
            };
            self.analyze_function_collecting(fid, stmts, &mut deferred);
        }
        let broken = self.break_parent_cycles();
        log::debug!(target: "slots", "parent cycles: {broken} parents moved out of a loop");
        // A block only the recorded accesses name (one its builder reads and
        // nothing stores into or creates on) is a scope all the same.
        let recorded: Vec<ScopeRef> = self
            .access_scopes
            .values()
            .flat_map(|m| m.values().copied())
            .filter(|r| r.1.is_some())
            .collect();
        for r in recorded {
            if self.known_scope_id(r).is_none()
                && self.site_levels.contains_key(&(r.0, r.1.unwrap()))
            {
                self.scope_id(r);
            }
        }
        // Second pass: ancestor links and function names are complete.
        for (from_fn, level, slot, val, placed) in deferred {
            // A nested body storing one of its own parameters (`logFn = fn`
            // inside `setLogFn(fn)`) says nothing about the slot's name: the
            // index is the nested function's, and read as the owner's it
            // named the slot after a factory role (`global`).
            if matches!(&val, ClosureSlotValue::Variable(v) if is_parameter_placeholder(v)) {
                continue;
            }
            let target = match placed {
                Some(r) => Some(self.scope_id(r)),
                None => self.ancestor_at(from_fn, level),
            };
            if let Some(target) = target {
                super::walk::trace_store(target, slot, &val);
                self.note_private_method(target, slot, &val);
                self.function_closures
                    .entry(target)
                    .or_default()
                    .store_slot(slot, val);
            }
        }
        self.enrich_function_slot_names();
    }

    /// Fill `Function { id, name: None }` slots with resolved `function_names`.
    pub fn enrich_function_slot_names(&mut self) {
        let names = self.function_names.clone();
        let taken: HashSet<&str> = names.values().map(String::as_str).collect();
        for info in self.function_closures.values_mut() {
            for value in info.slots.values_mut() {
                match value {
                    ClosureSlotValue::Function { id, name } => {
                        if name.is_none() {
                            if let Some(n) = names.get(id) {
                                *name = Some(n.clone());
                            }
                        }
                    }
                    // A slot named after the text of the string it holds
                    // (`"GuildSelector"`) must not take the name of a function
                    // of the bundle: `const GuildSelector = "GuildSelector"`
                    // next to `function GuildSelector` binds the name twice.
                    ClosureSlotValue::Constant(text) => {
                        if let Some(derived) = super::super::info::name_from_constant_text(text) {
                            if taken.contains(derived.as_str()) {
                                *value = ClosureSlotValue::Variable(format!("{derived}_str"));
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}
