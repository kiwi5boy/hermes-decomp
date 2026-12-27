// Stores between two variables of one spelling (BINDING_MODEL.md §5 step 2).
//
// `Var` compares by spelling, so a store `x = x` between two identities prints
// as a self-assignment and codegen drops it: the two variables are merged and
// the store between them is lost. The merges cleanup makes on purpose (a
// function's local or parameter stored into its own environment, `stamp_merged`)
// are not these: there the two are one variable from then on. What reaches
// render as `x = x` with two identities is a store cleanup kept: a local given
// an enclosing variable's value, one value stored into several slots, two
// environments' slots. Each is either printed as one variable, where that
// reads the same as the bytecode (`merge_is_safe`), or named apart, so the
// store prints and each name means one variable.
//
// Two places, because a slot is seen by every body that reads it and a local by
// its own body only:
// - `split_same_spelled_locals`, per body at render, after the render cleanup
//   (the parameter names are applied there): a local of the body takes a fresh
//   name in that body. The slot keeps its name, so every copy of every body
//   that reads it still agrees.
// - `separate_same_spelled_slot_stores`, whole-program, after the transforms,
//   for a store between two slots (no local to rename): the target slot takes a
//   fresh name everywhere its stamp is, through `rename_slots`, only where every
//   reader is printed after the store and no shared body's copy can pick the
//   name up by spelling.

use super::cleanup::rename_slots_apart;
use crate::ir::{
    AssignTarget, Binding, Expression, Identity, LocalRef, MutVisitor, SlotRef, Statement, Value,
    Var, Visitor,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

// A store `target = value` (or `let target = value`) between two variables of
// one spelling.
fn same_spelled_store(s: &Statement) -> Option<(&Var, &Var)> {
    let (t, v) = match s {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(t)),
            value: Expression::Value(Value::Binding(Binding::Variable(v))),
        } => (t, v),
        Statement::Let {
            name: t,
            value: Expression::Value(Value::Binding(Binding::Variable(v))),
            ..
        } => (t, v),
        _ => return None,
    };
    let (Some(a), Some(b)) = (t.identity(), v.identity()) else {
        return None;
    };
    (t.name == v.name && a != b).then_some((t, v))
}

fn is_own_local(v: &Var) -> Option<LocalRef> {
    v.local.filter(|l| v.slot.is_none() && !l.is_param())
}

// A slot stored from another slot of its spelling (cleanup keeps a store
// between two slots, codegen drops it) takes a fresh name, `{name}_{k}`, where
// that is safe to print; see below. Returns the names given.
pub fn separate_same_spelled_slot_stores(
    all_ir: &mut BTreeMap<u32, Vec<Statement>>,
    param_names: &BTreeMap<u32, Vec<Option<String>>>,
    ctx: Option<&mut crate::analysis::ClosureContext>,
) -> BTreeMap<SlotRef, String> {
    // Without the context nothing says where a slot is read: leave them.
    let Some(ctx) = ctx else {
        return BTreeMap::new();
    };
    struct Scan<'a> {
        function: u32,
        // slot -> (its name, the bodies storing into it this way)
        found: &'a mut BTreeMap<SlotRef, (String, BTreeSet<u32>)>,
    }
    impl<'a> Visitor<'a> for Scan<'_> {
        fn visit_statement(&mut self, s: &'a Statement) {
            if let Some((t, v)) = same_spelled_store(s) {
                if let Some(slot) = t.slot {
                    let apart = v.slot.is_some();
                    log::trace!(
                        target: "binding",
                        "same-spelled slot store F{} `{}`: {:?} <- {:?}, apart {apart}",
                        self.function,
                        t.name,
                        t.identity(),
                        v.identity()
                    );
                    if apart {
                        self.found
                            .entry(slot)
                            .or_insert_with(|| (t.name.clone(), BTreeSet::new()))
                            .1
                            .insert(self.function);
                    }
                }
            }
            self.walk_statement(s);
        }
    }
    let mut found: BTreeMap<SlotRef, (String, BTreeSet<u32>)> = BTreeMap::new();
    for (&function, stmts) in all_ir.iter() {
        let mut scan = Scan {
            function,
            found: &mut found,
        };
        for s in stmts {
            scan.visit_statement(s);
        }
    }
    if found.is_empty() {
        return BTreeMap::new();
    }
    // Only where every body that reads the slot is the storing body or nested
    // in it, and printed once: the store then declares the new name above
    // each reader. A slot read from elsewhere (a shared body's copies, an
    // inlined helper's copy reading another copy's scope) keeps the spelling
    // that reaches it today; naming those copies is step 3's.
    let mut users: BTreeMap<SlotRef, BTreeSet<u32>> = BTreeMap::new();
    for (&fid, stmts) in all_ir.iter() {
        for (_, slot) in crate::analysis::closure::stamps::var_refs(stmts) {
            if let Some(s) = slot.filter(|s| found.contains_key(s)) {
                users.entry(s).or_default().insert(fid);
            }
        }
    }
    // The scopes a shared body is created on, and theirs above: its copies
    // name those scopes' slots from the context, at every creation site,
    // whether the store is in reach there or not.
    let mut shared_scopes: HashSet<u32> = HashSet::new();
    for creators in ctx.shared_creations.values() {
        for scopes in creators.values() {
            for &r in scopes {
                if let Some(id) = ctx.known_scope_id(r) {
                    if shared_scopes.insert(id) {
                        shared_scopes.extend(ctx.ancestors_of(id));
                    }
                }
            }
        }
    }
    // And the spellings a shared body uses: its copies are renamed per
    // creator by spelling (`shared_body_variants`), from the names the
    // context gives the creator's slots, so a slot of that spelling renamed
    // here can reach a copy printed where its store is not.
    let shared_names = crate::analysis::closure::rename::names_in_bodies(
        all_ir,
        ctx.shared_creations.keys().chain(ctx.shared_parents.keys()),
    );
    let mut split: BTreeMap<SlotRef, String> = BTreeMap::new();
    for (slot, (name, stores)) in found {
        if shared_scopes.contains(&slot.owner) || shared_names.contains(&name) {
            crate::ir::drop_census::split(crate::ir::drop_census::SPLIT_SLOT_LEFT, || {
                format!(
                    "slot {}:{} `{name}` (a shared body's scope)",
                    slot.owner, slot.slot
                )
            });
            continue;
        }
        let readers = users.get(&slot).cloned().unwrap_or_default();
        let under = readers.iter().all(|&u| {
            if stores.contains(&u) {
                return true;
            }
            // A shared body renders once per creator, each copy naming the
            // slots for its own creator's scope (S3.3), and a body reading
            // off its chain reads another function's scope: neither is
            // under the store as printed.
            if ctx.shared_parents.contains_key(&u)
                || ctx.shared_creations.contains_key(&u)
                || ctx.off_chain_reads.contains_key(&u)
            {
                return false;
            }
            let up = crate::analysis::closure::rename::enclosing(ctx, u);
            stores.iter().any(|f| up.contains(f))
        }) && {
            // And after the store as printed: in the storing body, every
            // reference and every creation of a reader (or of a function
            // around one) follows a store to the slot in its statement list.
            // A function created at several sites, some before the store
            // (hermesc's inlined copies), would read the new name where
            // nothing declares it.
            let mut around: HashSet<u32> = HashSet::new();
            for &u in &readers {
                around.extend(crate::analysis::closure::rename::enclosing(ctx, u));
            }
            stores.iter().all(|f| {
                let mut created = around.clone();
                created.remove(f);
                all_ir
                    .get(f)
                    .is_none_or(|b| after_store(b, slot, &created, false))
            })
        };
        log::trace!(
            target: "binding",
            "slot {}:{} `{name}`: stored in {stores:?}, read in {:?}, under {under}",
            slot.owner,
            slot.slot,
            users.get(&slot)
        );
        if under {
            split.insert(slot, name);
        } else {
            crate::ir::drop_census::split(crate::ir::drop_census::SPLIT_SLOT_LEFT, || {
                format!("slot {}:{} `{name}`", slot.owner, slot.slot)
            });
        }
    }
    let done = rename_slots_apart(all_ir, param_names, Some(ctx), split);
    for (slot, name) in &done {
        crate::ir::drop_census::split(crate::ir::drop_census::SPLIT_SLOT, || {
            format!("slot {}:{} -> `{name}`", slot.owner, slot.slot)
        });
    }
    done
}

// A body that reads an enclosing function's slot and one of its own scopes'
// slots under one spelling (identity I2 `TwoSlots`) prints one variable for
// both: the own declaration shadows the capture, and every read of the capture
// after it reads the own slot. hermesc's copy of an inlined helper made
// inside a closure gives the closure a block slot for each local of the copy,
// which naming spells after the original's locals while the closure still
// reads the original's slots by the same spelling (PARENT_CYCLES_PLAN.md §8,
// Discord's `loadImage` retry). The own slot takes a fresh name `{name}_{k}`;
// the captured one keeps its name, which its owner and its other readers
// share. Returns the names given.
//
// Two of its own slots clash too where one is used between uses of the other:
// calls hermesc inlined print flat, each with its scope (d3-scale's `bimap`:
// its `d0` and the divisor of the `normalize` it calls, both `first`, so the
// scale divided by a function). The one in between takes the fresh name. Used
// one after the other, as blocks are, they may share it.
pub fn separate_own_slots_from_captures(
    all_ir: &mut BTreeMap<u32, Vec<Statement>>,
    param_names: &BTreeMap<u32, Vec<Option<String>>>,
    ctx: Option<&mut crate::analysis::ClosureContext>,
) -> BTreeMap<SlotRef, String> {
    use crate::analysis::closure::stamps::{own_scopes, var_refs};
    let Some(ctx) = ctx else {
        return BTreeMap::new();
    };
    let known = &*ctx;
    let apart = |fid: u32, stmts: &[Statement]| -> Vec<(SlotRef, String)> {
        let mut split = Vec::new();
        let mut by_name: BTreeMap<&str, BTreeSet<SlotRef>> = BTreeMap::new();
        let mut in_order: BTreeMap<&str, Vec<SlotRef>> = BTreeMap::new();
        for (name, slot) in var_refs(stmts) {
            if let Some(slot) = slot {
                by_name.entry(name).or_default().insert(slot);
                let order = in_order.entry(name).or_default();
                if order.last() != Some(&slot) {
                    order.push(slot);
                }
            }
        }
        if by_name.values().all(|s| s.len() < 2) {
            return split;
        }
        let own = own_scopes(known, fid);
        // Only a slot of a function enclosing this one is a capture the own
        // slot can shadow: one of any other function is unreachable here
        // under any name (Expensify's SequentialQueue `flush`, reading the
        // `resolve` an inlined `resolveIsReadyPromise` captured).
        let above = crate::analysis::closure::rename::enclosing(known, fid);
        for (name, slots) in by_name {
            if slots.len() < 2 {
                continue;
            }
            let order = &in_order[name];
            let mut between: BTreeSet<SlotRef> = BTreeSet::new();
            for (i, s) in order.iter().enumerate() {
                if own.contains(&s.owner)
                    && order[..i].iter().any(|o| {
                        o != s
                            && own.contains(&o.owner)
                            && !between.contains(o)
                            && order[i..].contains(o)
                    })
                {
                    between.insert(*s);
                }
            }
            for s in between {
                split.push((s, name.to_string()));
            }
            if !slots
                .iter()
                .any(|s| !own.contains(&s.owner) && above.contains(&known.scope_function(s.owner)))
            {
                continue;
            }
            for s in slots.iter().filter(|s| own.contains(&s.owner)) {
                log::trace!(
                    target: "binding",
                    "F{fid}: own slot {}:{} `{name}` apart from a capture",
                    s.owner,
                    s.slot
                );
                split.push((*s, name.to_string()));
            }
        }
        split
    };
    let found: Vec<Vec<(SlotRef, String)>> = {
        use rayon::prelude::*;
        all_ir
            .par_iter()
            .map(|(&fid, stmts)| apart(fid, stmts))
            .collect()
    };
    let mut split: BTreeMap<SlotRef, String> = BTreeMap::new();
    for (slot, name) in found.into_iter().flatten() {
        split.entry(slot).or_insert(name);
    }
    rename_slots_apart(all_ir, param_names, Some(ctx), split)
}

// Whether, in `stmts`, every reference to `slot` and every creation of a
// function in `created` comes after a store to the slot in its own statement
// list (or a list enclosing it); `tail` says the list is already past one.
fn after_store(stmts: &[Statement], slot: SlotRef, created: &HashSet<u32>, tail: bool) -> bool {
    // What a statement holds outside its nested statement lists.
    struct Own<'a> {
        slot: SlotRef,
        created: &'a HashSet<u32>,
        depth: u32,
        found: bool,
    }
    impl<'a> Visitor<'a> for Own<'_> {
        fn visit_statement(&mut self, s: &'a Statement) {
            if self.depth > 0 {
                return;
            }
            if let Statement::Let { name, .. } = s {
                self.found |= name.slot == Some(self.slot);
            }
            self.depth += 1;
            self.walk_statement(s);
            self.depth -= 1;
        }
        fn visit_expression(&mut self, e: &'a Expression) {
            match e {
                Expression::Value(Value::Binding(Binding::Variable(v))) => {
                    self.found |= v.slot == Some(self.slot);
                }
                Expression::Function { id, .. } => {
                    self.found |= self.created.contains(&id.0);
                }
                _ => {}
            }
            self.walk_expression(e);
        }
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                self.found |= v.slot == Some(self.slot);
            }
            self.walk_assign_target(t);
        }
    }
    let mut tail = tail;
    for s in stmts {
        if tail {
            return true;
        }
        let store = matches!(
            s,
            Statement::Assign { target: AssignTarget::Binding(Binding::Variable(t)), .. }
                | Statement::Let { name: t, .. }
                if t.slot == Some(slot)
        );
        if store {
            tail = true;
            continue;
        }
        let mut own = Own {
            slot,
            created,
            depth: 0,
            found: false,
        };
        own.visit_statement(s);
        if own.found {
            return false;
        }
        let mut ok = true;
        crate::ir::for_each_nested_body(s, &mut |b| {
            ok &= after_store(b, slot, created, false);
        });
        if !ok {
            return false;
        }
    }
    true
}

// Whether printing `target` and `value` (two identities of one spelling) as
// one variable reads the same as the bytecode in this body, by statement order
// (a loop around two events makes each come after the other):
// - the target is not read before the first store `target = value`;
// - after a write of the target other than the store, the value is not read
//   (the stores read it too): the write would land on both. A slot is read by
//   closures this body does not show, so a slot value takes no such write;
// - the value is not written after the first store, or in a loop around one,
//   unless the target is a local not read after that write (a slot target
//   must see the value stay put).
// Then wherever either is read, the two hold one value.
pub(crate) fn merge_is_safe(
    stmts: &[Statement],
    target: Identity,
    value: Identity,
    name: &str,
) -> bool {
    // A position in statement order, with the loops around it.
    type At = (u32, Vec<u32>);
    #[derive(Default)]
    struct Scan {
        pos: u32,
        loop_ids: Vec<u32>,
        next_loop: u32,
        stores: Vec<At>,
        target_writes: Vec<At>,
        target_reads: Vec<At>,
        value_writes: Vec<At>,
        value_reads: Vec<At>,
        unknown: bool,
    }
    struct V<'n> {
        target: Identity,
        value: Identity,
        name: &'n str,
        s: Scan,
    }
    impl V<'_> {
        fn at(&self) -> At {
            (self.s.pos, self.s.loop_ids.clone())
        }
        fn write(&mut self, v: &Var) {
            let at = self.at();
            if v.identity() == Some(self.value) {
                self.s.value_writes.push(at);
            } else if v.identity() == Some(self.target) {
                self.s.target_writes.push(at);
            }
        }
    }
    impl<'a> Visitor<'a> for V<'_> {
        fn visit_statement(&mut self, st: &'a Statement) {
            self.s.pos += 1;
            if let Some((t, v)) = same_spelled_store(st) {
                if t.identity() == Some(self.target) && v.identity() == Some(self.value) {
                    let at = self.at();
                    self.s.stores.push(at.clone());
                    self.s.value_reads.push(at);
                    return;
                }
            }
            match st {
                Statement::Let { name, .. } => self.write(name),
                Statement::ForOf { variable, .. } | Statement::ForIn { variable, .. }
                    if variable == self.name =>
                {
                    self.s.unknown = true;
                }
                _ => {}
            }
            let looping = matches!(
                st,
                Statement::While { .. }
                    | Statement::DoWhile { .. }
                    | Statement::For { .. }
                    | Statement::ForOf { .. }
                    | Statement::ForIn { .. }
            );
            if looping {
                self.s.next_loop += 1;
                self.s.loop_ids.push(self.s.next_loop);
            }
            self.walk_statement(st);
            if looping {
                self.s.loop_ids.pop();
            }
        }
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                let at = self.at();
                if v.identity() == Some(self.target) {
                    self.s.target_reads.push(at);
                } else if v.identity() == Some(self.value) {
                    self.s.value_reads.push(at);
                }
            }
            self.walk_expression(e);
        }
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                self.write(v);
            }
            self.walk_assign_target(t);
        }
    }
    // `b` can run after `a`: later in order, or in a loop around both.
    fn after(a: &At, b: &At) -> bool {
        b.0 > a.0 || a.1.iter().any(|l| b.1.contains(l))
    }
    let mut v = V {
        target,
        value,
        name,
        s: Scan::default(),
    };
    for st in stmts {
        v.visit_statement(st);
    }
    let s = v.s;
    let Some(first) = s.stores.iter().min_by_key(|(p, _)| *p).cloned() else {
        return false;
    };
    let target_slot = matches!(target, Identity::Slot(_));
    let value_slot = matches!(value, Identity::Slot(_));
    !s.unknown
        && s.target_reads.iter().all(|r| r.0 > first.0)
        && (s.target_writes.is_empty()
            || !value_slot
                && s.target_writes
                    .iter()
                    .all(|w| !s.value_reads.iter().any(|r| after(w, r))))
        && s.value_writes.iter().all(|w| {
            let settled = w.0 < first.0 && !s.stores.iter().any(|st| after(st, w) && w.0 < st.0);
            settled || !target_slot && !s.target_reads.iter().any(|r| after(w, r))
        })
}

// The stores between two locals of one spelling (registers, made bindings,
// parameters; no slot) in a body that cleanup must keep: those where printing
// the two as one would not read the same (`merge_is_safe`). Cleanup drops the
// rest as before; render names a kept one's local apart.
pub(super) fn unsafe_local_merges(stmts: &[Statement]) -> HashSet<(Identity, Identity)> {
    struct Scan(Vec<(Identity, Identity, String)>);
    impl<'a> Visitor<'a> for Scan {
        fn visit_statement(&mut self, s: &'a Statement) {
            if let Some((t, v)) = same_spelled_store(s) {
                if t.slot.is_none() && v.slot.is_none() {
                    if let (Some(a), Some(b)) = (t.identity(), v.identity()) {
                        if !self.0.iter().any(|(x, y, _)| (*x, *y) == (a, b)) {
                            self.0.push((a, b, t.name.clone()));
                        }
                    }
                }
            }
            self.walk_statement(s);
        }
    }
    let mut scan = Scan(Vec::new());
    for s in stmts {
        scan.visit_statement(s);
    }
    scan.0
        .into_iter()
        .filter(|(a, b, name)| !merge_is_safe(stmts, *a, *b, name))
        .map(|(a, b, _)| (a, b))
        .collect()
}

// For the wrong-variable check: a verdict on each store between two variables
// of one spelling, while the stores are still there.
pub(super) fn note_merges(stmts: &[Statement]) {
    struct Scan(HashMap<(Identity, Identity), String>);
    impl<'a> Visitor<'a> for Scan {
        fn visit_statement(&mut self, s: &'a Statement) {
            if let Some((t, v)) = same_spelled_store(s) {
                if let (Some(a), Some(b)) = (t.identity(), v.identity()) {
                    self.0.insert((a, b), t.name.clone());
                }
            }
            self.walk_statement(s);
        }
    }
    let mut scan = Scan(HashMap::new());
    for s in stmts {
        scan.visit_statement(s);
    }
    for ((a, b), name) in scan.0 {
        crate::ir::merges::judged((a, b), merge_is_safe(stmts, a, b, &name));
    }
}

// `name` made distinct from everything in `in_use` (the render's spelling for
// a split local: `self2`, `module_59_2`).
fn fresh_name(name: &str, in_use: &HashSet<String>) -> String {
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

// In one body about to render: each store between two variables of one
// spelling where one side is a local of the body (a register or a made
// binding, not a parameter, whose name the signature prints) as the target
// gives that local a fresh name in the body. A slot stored from a local is
// `separate_same_spelled_slot_stores`'s, or left merged where it leaves it. Names
// in `outer` (what nested functions read from above, the parameters) are not
// given. Returns how many locals were renamed.
pub fn split_same_spelled_locals(stmts: &mut [Statement], outer: &HashSet<String>) -> usize {
    if crate::analysis::closure::bindings::enabled() {
        note_merges(stmts);
    }
    // Each pair of identities stored one into the other, with the local to
    // rename and the spelling.
    struct Scan(Vec<(Identity, Identity, LocalRef, String)>);
    impl<'a> Visitor<'a> for Scan {
        fn visit_statement(&mut self, s: &'a Statement) {
            if let Some((t, v)) = same_spelled_store(s) {
                if let Some(l) = is_own_local(t).or_else(|| is_own_local(v)) {
                    let (Some(a), Some(b)) = (t.identity(), v.identity()) else {
                        unreachable!("a same-spelled store has two identities");
                    };
                    if !self.0.iter().any(|(x, y, _, _)| (*x, *y) == (a, b)) {
                        self.0.push((a, b, l, t.name.clone()));
                    }
                }
            }
            self.walk_statement(s);
        }
    }
    let mut pairs = Scan(Vec::new());
    for s in stmts.iter() {
        pairs.visit_statement(s);
    }
    if pairs.0.is_empty() {
        return 0;
    }
    // A pair the merge prints faithfully stays merged; the store is dropped
    // as before.
    let mut apart: Vec<LocalRef> = Vec::new();
    for (a, b, l, name) in &pairs.0 {
        if merge_is_safe(stmts, *a, *b, name) {
            crate::ir::drop_census::split(crate::ir::drop_census::MERGE_SAFE, || {
                let f = crate::ir::current_function().unwrap_or(u32::MAX);
                format!("F{f} `{name}`: {a:?} <- {b:?}")
            });
        } else if !apart.contains(l) {
            apart.push(*l);
        }
    }
    if apart.is_empty() {
        return 0;
    }
    let mut taken: HashSet<String> = crate::analysis::closure::stamps::var_refs(stmts)
        .into_iter()
        .map(|(n, _)| n.to_string())
        .collect();
    taken.extend(outer.iter().cloned());
    // The local's spelling, from its first reference.
    struct Spelling<'w>(&'w [LocalRef], HashMap<LocalRef, String>);
    impl Spelling<'_> {
        fn see(&mut self, v: &Var) {
            if let Some(l) = is_own_local(v).filter(|l| self.0.contains(l)) {
                self.1.entry(l).or_insert_with(|| v.name.clone());
            }
        }
    }
    impl<'a> Visitor<'a> for Spelling<'_> {
        fn visit_statement(&mut self, s: &'a Statement) {
            if let Statement::Let { name, .. } = s {
                self.see(name);
            }
            self.walk_statement(s);
        }
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                self.see(v);
            }
            self.walk_expression(e);
        }
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                self.see(v);
            }
            self.walk_assign_target(t);
        }
    }
    let mut sp = Spelling(&apart, HashMap::new());
    for s in stmts.iter() {
        sp.visit_statement(s);
    }
    let mut renames: HashMap<LocalRef, String> = HashMap::new();
    for l in &apart {
        let Some(base) = sp.1.get(l) else { continue };
        let fresh = fresh_name(base, &taken);
        taken.insert(fresh.clone());
        crate::ir::drop_census::split(crate::ir::drop_census::SPLIT_LOCAL, || {
            let f = crate::ir::current_function().unwrap_or(u32::MAX);
            format!("F{f} `{base}` -> `{fresh}`: reg {}:{}", l.function, l.reg)
        });
        renames.insert(*l, fresh);
    }
    struct Rename<'a>(&'a HashMap<LocalRef, String>);
    impl Rename<'_> {
        fn var(&self, v: &mut Var) {
            if let Some(n) = is_own_local(v).and_then(|l| self.0.get(&l)) {
                v.name = n.clone();
            }
        }
    }
    impl MutVisitor for Rename<'_> {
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
    let mut r = Rename(&renames);
    for s in stmts.iter_mut() {
        r.visit_statement(s);
    }
    renames.len()
}

// A class method's body is rendered from the copy the class took, which the
// render cleanup does not see: its `slot = local` stores of one spelling, the
// merges cleanup makes on purpose in the method's own body, reach codegen,
// which drops them by spelling. Counted apart (log only), so the census tells
// them from the stores step 2 names apart.
pub fn note_class_method_stores(method: u32, body: &[Statement]) {
    if !crate::ir::drop_census::enabled() {
        return;
    }
    struct Scan;
    impl<'a> Visitor<'a> for Scan {
        fn visit_statement(&mut self, s: &'a Statement) {
            if let Some((t, v)) = same_spelled_store(s) {
                crate::ir::drop_census::record(crate::ir::drop_census::CLASS_METHOD, t, v);
            }
            self.walk_statement(s);
        }
    }
    let _here = crate::ir::in_function(method);
    for s in body {
        Scan.visit_statement(s);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::Constant;

    fn reg(name: &str, reg: u32) -> Var {
        Var::with_local(name, LocalRef { function: 7, reg })
    }
    fn slot(name: &str, s: u32) -> Var {
        Var::with_slot(name, Some(SlotRef { owner: 7, slot: s }))
    }
    fn read(v: &Var) -> Expression {
        Expression::Value(Value::Binding(Binding::Variable(v.clone())))
    }
    fn set(t: &Var, value: Expression) -> Statement {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(t.clone())),
            value,
        }
    }
    fn num(n: i32) -> Expression {
        Expression::Value(Value::Constant(Constant::Integer(n)))
    }
    fn names(stmts: &[Statement]) -> Vec<String> {
        crate::analysis::closure::stamps::var_refs(stmts)
            .into_iter()
            .map(|(n, _)| n.to_string())
            .collect()
    }

    // `x = 1; <slot x> = x; f(<slot x>)`: one value from the store on, printed
    // as one variable, the store dropped as before.
    #[test]
    fn a_fill_that_reads_the_same_stays_merged() {
        let (l, s) = (reg("x", 1), slot("x", 0));
        let mut body = vec![
            set(&l, num(1)),
            set(&s, read(&l)),
            Statement::Expr(read(&s)),
        ];
        assert!(merge_is_safe(
            &body,
            s.identity().unwrap(),
            l.identity().unwrap(),
            "x"
        ));
        assert_eq!(split_same_spelled_locals(&mut body, &HashSet::new()), 0);
        assert_eq!(names(&body), ["x", "x", "x", "x"]);
    }

    // `x = 1; <slot x> = x; x = 2`: the local moves on after the store, so
    // the slot is another variable: the local takes a name of its own.
    #[test]
    fn a_local_written_after_the_store_is_named_apart() {
        let (l, s) = (reg("x", 1), slot("x", 0));
        let mut body = vec![
            set(&l, num(1)),
            set(&s, read(&l)),
            set(&l, num(2)),
            Statement::Expr(read(&s)),
        ];
        assert!(!merge_is_safe(
            &body,
            s.identity().unwrap(),
            l.identity().unwrap(),
            "x"
        ));
        assert_eq!(split_same_spelled_locals(&mut body, &HashSet::new()), 1);
        assert_eq!(names(&body), ["x2", "x", "x2", "x2", "x"]);
    }

    // A store per loop iteration of a value the loop changes (a block
    // scope's `let` per iteration) is not one variable.
    #[test]
    fn a_store_in_the_loop_that_writes_the_value_is_named_apart() {
        let (l, s) = (reg("x", 1), slot("x", 0));
        let body = vec![Statement::While {
            condition: num(1),
            body: vec![set(&l, num(1)), set(&s, read(&l))],
        }];
        assert!(!merge_is_safe(
            &body,
            s.identity().unwrap(),
            l.identity().unwrap(),
            "x"
        ));
    }

    // `uri = <slot uri>` in one arm, `uri = other` in the other: the local is
    // written apart from the store, so it is the one renamed.
    #[test]
    fn a_local_given_a_slot_and_written_elsewhere_is_named_apart() {
        let (l, s, o) = (reg("uri", 1), slot("uri", 0), reg("other", 2));
        let mut body = vec![Statement::If {
            condition: num(1),
            then_body: vec![set(&l, read(&s))],
            else_body: vec![set(&l, read(&o))],
        }];
        assert_eq!(split_same_spelled_locals(&mut body, &HashSet::new()), 1);
        assert_eq!(names(&body), ["uri2", "uri", "uri2", "other"]);
    }

    // `str = arg; if (c) str = String(str); use(str)`: the parameter is not
    // read once its copy is written, so the copy prints as the parameter.
    #[test]
    fn a_copy_of_a_parameter_written_later_stays_merged() {
        let p = Var::with_local("str", LocalRef::param(7, 0));
        let l = reg("str", 1);
        let call = Expression::Call {
            callee: Box::new(read(&reg("String", 9))),
            arguments: vec![read(&l)],
        };
        let body = vec![
            set(&l, read(&p)),
            Statement::If {
                condition: num(1),
                then_body: vec![set(&l, call)],
                else_body: vec![],
            },
            Statement::Expr(read(&l)),
        ];
        assert!(merge_is_safe(
            &body,
            l.identity().unwrap(),
            p.identity().unwrap(),
            "str"
        ));
        // Read after the copy is written, the parameter is another value.
        let mut later = body.clone();
        later.push(Statement::Expr(read(&p)));
        assert!(!merge_is_safe(
            &later,
            l.identity().unwrap(),
            p.identity().unwrap(),
            "str"
        ));
    }

    // A fresh name is never one a nested function reads from above.
    #[test]
    fn the_fresh_name_avoids_outer_names() {
        let (l, s) = (reg("x", 1), slot("x", 0));
        let mut body = vec![set(&s, read(&l)), set(&l, num(2))];
        let outer = HashSet::from(["x2".to_string()]);
        assert_eq!(split_same_spelled_locals(&mut body, &outer), 1);
        assert_eq!(names(&body), ["x", "x3", "x3"]);
    }
}
