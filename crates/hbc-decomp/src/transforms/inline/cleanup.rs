use crate::ir::{
    is_nan_check, is_undefined_expr, AssignTarget, Binding, Expression, Statement, Value,
};

use super::esm_cleanup::{inline_hoisted_aliases_and_trim, remove_esm_boilerplate};

fn is_self_assign_value(var: &crate::ir::Var, value: &Expression) -> bool {
    let name = var.name.as_str();
    match value {
        // One spelling, two variables: a store into an environment slot of a
        // value named after it (`sum = sum` for `slot = local`) is the store. The
        // other way round, a local given an enclosing variable's value
        // (`num = num` for `local = slot`), is a read of another variable: dropped,
        // `num = 0; if (c) num = <outer num>` lost its `if`.
        //
        // Two registers' locals of one spelling are two variables too, and
        // `x = x` between them is a copy. Dropped where printing the two as one
        // reads the same; the others are kept (`kept_apart`) and render names
        // the local apart (BINDING_MODEL.md §5 step 2).
        Expression::Value(Value::Binding(Binding::Variable(val))) => {
            name == val.name
                && !matches!((var.slot, val.slot), (Some(a), Some(b)) if a != b)
                && !(var.slot.is_none() && val.slot.is_some())
        }
        Expression::Value(Value::Parameter(idx)) => name == format!("arg{idx}"),
        Expression::Value(Value::Constant(crate::ir::Constant::Bool(b))) => {
            (*b && name == "true") || (!*b && name == "false")
        }
        Expression::Value(Value::Constant(crate::ir::Constant::Null)) => name == "null",
        Expression::Value(Value::Constant(crate::ir::Constant::Undefined)) => name == "undefined",
        Expression::Value(Value::Global) => name == "globalThis",
        // `Error = globalThis.Error`, the Babel pattern that captures a global
        // BUILTIN into a same-named local (redundant, since bare `Error` already
        // resolves to the global). Only safe for actual builtins: for a user-local
        // like `f`, `f = globalThis.f` reads the global property into the local and
        // must NOT be dropped (it is a real, possibly-conditional assignment).
        Expression::Member {
            object,
            property: crate::ir::PropertyKey::Ident(prop),
            ..
        } => {
            prop == name
                && crate::ir::expr::display::is_builtin_global(name)
                && match &**object {
                    Expression::Value(Value::Global) => true,
                    Expression::Value(Value::Binding(Binding::Variable(v))) => v == "globalThis",
                    _ => false,
                }
        }
        _ => false,
    }
}

// What one top-level `cleanup_noise` call shares with its recursion.
#[derive(Default)]
struct Merge {
    depth: u32,
    // Whether the end of the list being cleaned is the end of the function. A
    // trailing `return;` is only noise there: at the end of an `if` arm with code
    // after the `if`, of a loop body or of a `case`, it is what stops that code.
    tail: bool,
    // Names the whole body writes without a stamp: its own locals. By name,
    // like the merge within one function (see `stamp_merged`).
    local_writes: std::collections::HashSet<String>,
    // Stores into a slot dropped as `x = x` where only the target is stamped:
    // the name, the slot and the local merged into it.
    dropped: Vec<(String, crate::ir::SlotRef, Option<crate::ir::LocalRef>)>,
    // Names stored this way into more than one slot. `stamp_merged` stamps no
    // local with two slots, so dropping those stores lost them: the closures
    // still read each slot, by then named apart (`fn5_2`), and nothing in the
    // body wrote it (moment.js's `addRegexToken`, inlined once per token, each
    // copy its own block scope holding the shared `match1to4`). They stay.
    split: std::collections::HashSet<String>,
    // Stores between two locals of one spelling that do not merge faithfully
    // (BINDING_MODEL.md §5 step 2): kept, and named apart at render.
    keep: std::collections::HashSet<(crate::ir::Identity, crate::ir::Identity)>,
}

thread_local! {
    static MERGE: std::cell::RefCell<Merge> = std::cell::RefCell::new(Merge::default());
}

pub fn cleanup_noise(stmts: Vec<Statement>) -> Vec<Statement> {
    MERGE.with(|m| {
        let mut m = m.borrow_mut();
        if m.depth == 0 {
            m.local_writes = unstamped_writes(&stmts);
            m.split = stored_into_several_slots(&stmts);
            m.keep = super::same_spelling::unsafe_local_merges(&stmts);
            if crate::analysis::closure::bindings::enabled() {
                super::same_spelling::note_merges(&stmts);
            }
            m.tail = true;
        }
        m.depth += 1;
    });
    let mut result = cleanup_noise_here(stmts);
    let dropped = MERGE.with(|m| {
        let mut m = m.borrow_mut();
        m.depth -= 1;
        if m.depth == 0 {
            m.local_writes.clear();
            m.split.clear();
            m.keep.clear();
            std::mem::take(&mut m.dropped)
        } else {
            Vec::new()
        }
    });
    if !dropped.is_empty() {
        drop_slot_initialisers(&mut result, &dropped);
        stamp_merged(&mut result, &dropped);
    }
    result
}

// HBC 99 stores `undefined` into a captured variable's environment slot before
// the code that computes it, then copies the computed local in:
//
//   mode = arg0.mode; if (mode === undefined) mode = null;   // local
//   <slot mode> = undefined;                                 // initialiser
//   if (!mode) mode = useSelector(selectMode);               // local
//   <slot mode> = mode;                                      // copy, dropped above
//
// Merging the local into the slot (`stamp_merged`) makes the initialiser a write
// of the one variable, which then clobbers the local: `if (!mode)` always took
// the selector (CoachRX TopbarApp). The initialiser stores what the slot
// already holds when the slot is the merged local's own function's (the body
// that created the environment at entry), it is that body's first store to the
// slot as a slot (a `local` write is the register's, not yet the environment's),
// it is at the top level (run once), and no function is created before it (an
// earlier closure, if called, could have stored to the slot). There it moves
// to the start of the body, where it stores what the slot holds just the same
// and no longer lands after the local's writes. Moved, not dropped: it is the
// write at the top the declaration pass hangs the variable's `let` on, and a
// closure made after a block that first writes the variable reads it
// (CoachRX `rrwebWrapped5` read a `replaceSync` declared inside an `if`).
// Anywhere else it is left, and the merge with it.
fn drop_slot_initialisers(
    stmts: &mut Vec<Statement>,
    dropped: &[(String, crate::ir::SlotRef, Option<crate::ir::LocalRef>)],
) {
    use crate::ir::Visitor;
    // Does a statement store to `slot` as a slot, or create a function?
    struct Scan<'s> {
        slot: &'s crate::ir::SlotRef,
        stores: bool,
        creates: bool,
    }
    impl<'a> Visitor<'a> for Scan<'_> {
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                self.stores |= v.slot.as_ref() == Some(self.slot) && v.local.is_none();
            }
            self.walk_assign_target(t);
        }
        fn visit_statement(&mut self, s: &'a Statement) {
            match s {
                Statement::Let { name, .. } => {
                    self.stores |= name.slot.as_ref() == Some(self.slot) && name.local.is_none();
                }
                Statement::Class { .. } => self.creates = true,
                _ => {}
            }
            self.walk_statement(s);
        }
        fn visit_expression(&mut self, e: &'a Expression) {
            if matches!(e, Expression::Function { .. }) {
                self.creates = true;
            }
            self.walk_expression(e);
        }
    }
    for (_, slot, local) in dropped {
        if local.is_none_or(|l| l.function != slot.owner) {
            continue;
        }
        let mut k = None;
        for (i, s) in stmts.iter().enumerate() {
            let mut scan = Scan {
                slot,
                stores: false,
                creates: false,
            };
            scan.visit_statement(s);
            if scan.stores {
                k = Some(i);
                break;
            }
            if scan.creates {
                break;
            }
        }
        let Some(k) = k else { continue };
        let is_initialiser = matches!(
            &stmts[k],
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(v)),
                value,
            } if v.slot.as_ref() == Some(slot) && v.local.is_none() && is_undefined_expr(value)
        );
        if is_initialiser {
            let init = stmts.remove(k);
            stmts.insert(0, init);
        }
    }
}

fn unstamped_writes(stmts: &[Statement]) -> std::collections::HashSet<String> {
    use crate::ir::Visitor;
    struct W(std::collections::HashSet<String>);
    impl<'a> Visitor<'a> for W {
        fn visit_statement(&mut self, s: &'a Statement) {
            if let Statement::Let { name, .. } = s {
                if name.slot.is_none() {
                    self.0.insert(name.name.clone());
                }
            }
            // A loop's own variable and a `catch`'s are written by the statement:
            // `for (const key in o) { <slot key> = key; … }`, where an inlined
            // helper's closures capture the key (Discord's mute timers).
            match s {
                Statement::ForIn { variable, .. } | Statement::ForOf { variable, .. } => {
                    self.0.insert(variable.clone());
                }
                Statement::TryCatch {
                    catch_param: Some(name),
                    ..
                } => {
                    self.0.insert(name.clone());
                }
                _ => {}
            }
            self.walk_statement(s);
        }
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                if v.slot.is_none() {
                    self.0.insert(v.name.clone());
                }
            }
            self.walk_assign_target(t);
        }
    }
    let mut w = W(std::collections::HashSet::new());
    for s in stmts {
        w.visit_statement(s);
    }
    w.0
}

// `slot = local` of one spelling is dropped below, the two merged into one
// variable. That is right while the local holds the slot's value from then on,
// and wrong when the register is reused: hermesc inlined a helper twice, and
// the second copy's result went into the register the first copy's argument
// had held (`fn2 = /\d\d?/; <slot fn2> = fn2; if (…) fn2 = () => … fn2 …`):
// merged, the result overwrote the slot its own closure reads, and it
// returned itself. A slot stored from a local its body writes again after the
// store (in statement order) takes a name of its own, everywhere its stamp
// is, before anything merges. Writes before the store are the value's own
// (`self = …; if (!self) self = this; <slot self> = self`) and merge, and so
// does a later write computed from the local (`m = Object.keys(m)`, the
// re-export idiom the module printer folds into `export * from`).
// With the closure context, each name goes through `rename_slots`, which also
// renames the slot in the context and refuses a name an enclosing scope's
// variable holds where the slot is seen; a refused slot tries the next number.
//
// Nor is it right where the local is always written and the store is in a
// branch: `self = this; … if (tail) tail._next = self; else head = self;` (d3's
// timer list), both `self`, lost its `else`, and each timer became the head. Only
// an enclosing function's slot: it keeps its value from one call to the next.
pub fn separate_slots_from_reused_locals(
    all_ir: &mut std::collections::BTreeMap<u32, Vec<Statement>>,
    param_names: &std::collections::BTreeMap<u32, Vec<Option<String>>>,
    ctx: Option<&mut crate::analysis::ClosureContext>,
) -> std::collections::BTreeMap<crate::ir::SlotRef, String> {
    use crate::ir::{SlotRef, Visitor};
    use std::collections::{BTreeMap, HashMap};
    // The last unstamped write per name, by statement order, and the
    // same-spelling slot stores with their position.
    struct Scan<'a> {
        at: usize,
        depth: usize,
        first_write: HashMap<&'a str, usize>,
        last_write: HashMap<&'a str, usize>,
        // Where each slot is first given `undefined`, and whether in a block.
        initialised: HashMap<SlotRef, (&'a str, usize, bool)>,
        // The last unstamped read of each name.
        last_read: HashMap<&'a str, usize>,
        stores: Vec<(&'a str, SlotRef, usize)>,
        // The blocks around the statement, and those around each unstamped
        // write of a name.
        blocks: Vec<usize>,
        written_in: HashMap<&'a str, Vec<Vec<usize>>>,
        conditional: std::collections::HashSet<SlotRef>,
    }
    impl<'a> Visitor<'a> for Scan<'a> {
        fn visit_statement(&mut self, s: &'a Statement) {
            self.at += 1;
            if let Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(t)),
                value,
            } = s
            {
                if t.slot.is_none() && reads_name(value, &t.name) {
                    // A write computed from the local itself: not a reuse.
                    return self.visit_expression(value);
                }
            }
            match s {
                Statement::Let { name, .. } if name.slot.is_none() => {
                    self.first_write
                        .entry(name.name.as_str())
                        .or_insert(self.at);
                    self.last_write.insert(name.name.as_str(), self.at);
                    self.written_in
                        .entry(name.name.as_str())
                        .or_default()
                        .push(self.blocks.clone());
                }
                Statement::Assign {
                    target: AssignTarget::Binding(Binding::Variable(t)),
                    value,
                } if t.local.is_none() && is_undefined_expr(value) => {
                    if let Some(slot) = t.slot {
                        self.initialised.entry(slot).or_insert((
                            t.name.as_str(),
                            self.at,
                            self.depth > 0,
                        ));
                    }
                }
                Statement::Assign {
                    target: AssignTarget::Binding(Binding::Variable(t)),
                    value: Expression::Value(Value::Binding(Binding::Variable(v))),
                } if t.name == v.name && v.slot.is_none() => {
                    if let Some(slot) = t.slot {
                        self.stores.push((t.name.as_str(), slot, self.at));
                        if self.written_in.get(t.name.as_str()).is_some_and(|w| {
                            w.iter()
                                .any(|w| w.len() < self.blocks.len() && self.blocks.starts_with(w))
                        }) {
                            self.conditional.insert(slot);
                        }
                    }
                }
                _ => {}
            }
            self.depth += 1;
            if let Statement::If {
                condition,
                then_body,
                else_body,
            } = s
            {
                self.visit_expression(condition);
                for body in [then_body, else_body] {
                    self.at += 1;
                    self.blocks.push(self.at);
                    for s in body {
                        self.visit_statement(s);
                    }
                    self.blocks.pop();
                }
            } else {
                self.walk_statement(s);
            }
            self.depth -= 1;
        }
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                if v.slot.is_none() {
                    self.first_write.entry(v.name.as_str()).or_insert(self.at);
                    self.last_write.insert(v.name.as_str(), self.at);
                    self.written_in
                        .entry(v.name.as_str())
                        .or_default()
                        .push(self.blocks.clone());
                }
            }
            self.walk_assign_target(t);
        }
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                if v.slot.is_none() {
                    self.last_read.insert(v.name.as_str(), self.at);
                }
            }
            self.walk_expression(e);
        }
    }
    // One body's slots to name apart, each with the local's name.
    let apart = |fid: u32, stmts: &[Statement]| -> Vec<(SlotRef, String)> {
        let mut split = Vec::new();
        let mut scan = Scan {
            at: 0,
            depth: 0,
            first_write: HashMap::new(),
            last_write: HashMap::new(),
            initialised: HashMap::new(),
            last_read: HashMap::new(),
            stores: Vec::new(),
            blocks: Vec::new(),
            written_in: HashMap::new(),
            conditional: Default::default(),
        };
        for s in stmts {
            scan.visit_statement(s);
        }
        // The slot takes another value than the local (`t = flag; if (!t) t = 1;
        // <slot flag> = t`): no store to merge, so nothing moves the
        // initialiser from between the local's value and its read.
        for (slot, &(name, init, _)) in &scan.initialised {
            if !scan.stores.iter().any(|(_, s, _)| s == slot)
                && scan.first_write.get(name).is_some_and(|&w| w < init)
                && scan.last_read.get(name).is_some_and(|&r| r > init)
            {
                split.push((*slot, name.to_string()));
            }
        }
        for (name, slot, at) in scan.stores {
            // An initialiser `drop_slot_initialisers` cannot move to the top of
            // the body (an inlined call's scope, made in a block) between the
            // local's value and the copy: merged, it clears the local
            // (`path = o.PATH; <slot path> = undefined; if (path === undefined)
            // path = ""; <slot path> = path` lost `o.PATH`).
            let cleared = scan
                .initialised
                .get(&slot)
                .is_some_and(|&(_, init, nested)| {
                    (nested || slot.owner != fid)
                        && init < at
                        && scan.first_write.get(name).is_some_and(|&w| w < init)
                });
            let conditional = slot.owner != fid
                && scan.conditional.contains(&slot)
                && !ctx.as_ref().is_some_and(|c| c.is_block_scope(slot.owner));
            if cleared || conditional || scan.last_write.get(name).is_some_and(|&w| w > at) {
                split.push((slot, name.to_string()));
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
    rename_slots_apart(all_ir, param_names, ctx, split)
}

// Give each slot of `split` a fresh name `{base}_{k}` (the value is the base),
// free in every body that uses the slot; with the closure context, through
// `rename_slots`, a refused name trying the next number. Returns the names
// given.
pub(super) fn rename_slots_apart(
    all_ir: &mut std::collections::BTreeMap<u32, Vec<Statement>>,
    param_names: &std::collections::BTreeMap<u32, Vec<Option<String>>>,
    ctx: Option<&mut crate::analysis::ClosureContext>,
    split: std::collections::BTreeMap<crate::ir::SlotRef, String>,
) -> std::collections::BTreeMap<crate::ir::SlotRef, String> {
    use crate::ir::{MutVisitor, SlotRef};
    use std::collections::{BTreeMap, HashSet};
    if split.is_empty() {
        return BTreeMap::new();
    }
    // A fresh name per slot, free in every body that uses the slot.
    let mut users: BTreeMap<SlotRef, Vec<u32>> = BTreeMap::new();
    let mut names: BTreeMap<u32, HashSet<String>> = BTreeMap::new();
    for (&fid, stmts) in all_ir.iter() {
        let refs = crate::analysis::closure::stamps::var_refs(stmts);
        for (_, slot) in &refs {
            if let Some(s) = slot.filter(|s| split.contains_key(s)) {
                users.entry(s).or_default().push(fid);
            }
        }
        let here = names.entry(fid).or_default();
        here.extend(refs.into_iter().map(|(n, _)| n.to_string()));
        if let Some(ps) = param_names.get(&fid) {
            here.extend(ps.iter().flatten().cloned());
        }
    }
    let mut renames: BTreeMap<SlotRef, String> = BTreeMap::new();
    for (slot, base) in &split {
        let bodies = users.get(slot).cloned().unwrap_or_default();
        let taken = |n: &str| {
            bodies
                .iter()
                .any(|f| names.get(f).is_some_and(|s| s.contains(n)))
        };
        let mut k = 2;
        let fresh = loop {
            let candidate = format!("{base}_{k}");
            if !taken(&candidate) {
                break candidate;
            }
            k += 1;
        };
        for f in &bodies {
            names.entry(*f).or_default().insert(fresh.clone());
        }
        renames.insert(*slot, fresh);
    }
    if let Some(ctx) = ctx {
        let mut applied: BTreeMap<SlotRef, String> = BTreeMap::new();
        let mut pending: Vec<(SlotRef, String)> = renames.into_iter().collect();
        for _ in 0..8 {
            if pending.is_empty() {
                break;
            }
            let done =
                crate::analysis::closure::rename::rename_slots(all_ir, ctx, &pending, param_names);
            let accepted: HashSet<SlotRef> = done.slots.into_iter().collect();
            let mut next = Vec::new();
            for (slot, name) in pending {
                if accepted.contains(&slot) {
                    applied.insert(slot, name);
                    continue;
                }
                // `{base}_{k}` -> `{base}_{k+1}`.
                let (base, k) = name.rsplit_once('_').unwrap_or((name.as_str(), "1"));
                let k: u32 = k.parse().unwrap_or(1);
                next.push((slot, format!("{base}_{}", k + 1)));
            }
            pending = next;
        }
        return applied;
    }
    struct Rename<'a>(&'a BTreeMap<SlotRef, String>);
    impl Rename<'_> {
        fn var(&self, v: &mut crate::ir::Var) {
            if let Some(n) = v.slot.and_then(|s| self.0.get(&s)) {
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
    for stmts in all_ir.values_mut() {
        Rename(&renames).visit_statement_list(stmts);
    }
    renames
}

// Whether `e` reads the unstamped variable `name`.
fn reads_name(e: &Expression, name: &str) -> bool {
    use crate::ir::Visitor;
    struct R<'n>(&'n str, bool);
    impl<'a> Visitor<'a> for R<'_> {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                if v.slot.is_none() && v.name == self.0 {
                    self.1 = true;
                }
            }
            self.walk_expression(e);
        }
    }
    let mut r = R(name, false);
    r.visit_expression(e);
    r.1
}

// Names stored as `slot = local` (one spelling, the value unstamped) into more
// than one slot.
fn stored_into_several_slots(stmts: &[Statement]) -> std::collections::HashSet<String> {
    use std::collections::{HashMap, HashSet};
    fn walk(stmts: &[Statement], seen: &mut HashMap<String, HashSet<crate::ir::SlotRef>>) {
        for s in stmts {
            if let Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(name)),
                value: Expression::Value(Value::Binding(Binding::Variable(v))),
            } = s
            {
                if let (Some(slot), None) = (name.slot, v.slot) {
                    if name.name == v.name {
                        seen.entry(name.name.clone()).or_default().insert(slot);
                    }
                }
            }
            crate::ir::for_each_nested_body(s, &mut |b| walk(b, seen));
        }
    }
    let mut seen = HashMap::new();
    walk(stmts, &mut seen);
    seen.into_iter()
        .filter(|(_, slots)| slots.len() > 1)
        .map(|(name, _)| name)
        .collect()
}

// `slot = local` printed `x = x`: the naming gave a value the name of the slot
// it is stored into, so the two are one variable from here on. Dropping the
// store is right only if the local's other references are the slot's too:
// stamp them, or a later pass takes the unstamped write before the store
// (`x = x + 1`) for a local of its own and the store is lost for good.
//
// The local's references are those of its spelling from its own function: a
// pass may have rebuilt some without an identity, and another register of that
// function under the name cannot be printed apart from it until names come from
// identities (A3 step 5). A local of another function, inlined beside it, is
// another variable and keeps no stamp. A name merged into two slots stamps
// nothing, and a merged value with no identity stamps by name, as before.
fn stamp_merged(
    stmts: &mut [Statement],
    dropped: &[(String, crate::ir::SlotRef, Option<crate::ir::LocalRef>)],
) {
    use crate::ir::{MutVisitor, SlotRef};
    use std::collections::HashMap;
    fn put<K: std::hash::Hash + Eq>(m: &mut HashMap<K, Option<SlotRef>>, k: K, s: SlotRef) {
        m.entry(k)
            .and_modify(|e| {
                if *e != Some(s) {
                    *e = None;
                }
            })
            .or_insert(Some(s));
    }
    // Each merged spelling's slot,
    let mut by_name: HashMap<&str, Option<SlotRef>> = HashMap::new();
    // and the functions whose locals were merged under it; none when a merged
    // value had no identity.
    let mut functions: HashMap<&str, Option<std::collections::HashSet<u32>>> = HashMap::new();
    for (n, s, l) in dropped {
        put(&mut by_name, n.as_str(), *s);
        let f = functions
            .entry(n.as_str())
            .or_insert_with(|| Some(Default::default()));
        match (f.as_mut(), l) {
            (Some(f), Some(l)) => {
                f.insert(l.function);
            }
            _ => *f = None,
        }
    }
    struct Stamp<'a> {
        by_name: &'a HashMap<&'a str, Option<SlotRef>>,
        functions: &'a HashMap<&'a str, Option<std::collections::HashSet<u32>>>,
    }
    impl Stamp<'_> {
        fn var(&self, v: &mut crate::ir::Var) {
            if v.slot.is_some() {
                return;
            }
            let other_function = match (v.local, self.functions.get(v.name.as_str())) {
                (Some(l), Some(Some(f))) => !f.contains(&l.function),
                _ => false,
            };
            if other_function {
                return;
            }
            let found = self.by_name.get(v.name.as_str());
            if let Some(Some(s)) = found {
                v.slot = Some(*s);
            }
        }
    }
    impl MutVisitor for Stamp<'_> {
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
    let mut st = Stamp {
        by_name: &by_name,
        functions: &functions,
    };
    for s in stmts.iter_mut() {
        st.visit_statement(s);
    }
}

// A store between two locals of one spelling this body keeps (`Merge::keep`).
fn kept_apart(var: &crate::ir::Var, value: &Expression) -> bool {
    let Expression::Value(Value::Binding(Binding::Variable(v))) = value else {
        return false;
    };
    match (var.identity(), v.identity()) {
        (Some(a), Some(b)) if a != b => MERGE.with(|m| m.borrow().keep.contains(&(a, b))),
        _ => false,
    }
}

fn cleanup_noise_here(stmts: Vec<Statement>) -> Vec<Statement> {
    let mut result = Vec::new();
    let tail = MERGE.with(|m| m.borrow().tail);

    for (i, stmt) in stmts.iter().enumerate() {
        match stmt {
            // Remove self-assignments: `x = x;` and `x = globalThis.x;` (Babel global captures)
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(name)),
                value,
            } => {
                let split = name.slot.is_some()
                    && MERGE.with(|m| m.borrow().split.contains(name.name.as_str()));
                if is_self_assign_value(name, value) && !split && !kept_apart(name, value) {
                    let mut restamped = false;
                    if let (Some(slot), Expression::Value(Value::Binding(Binding::Variable(v)))) =
                        (name.slot, value)
                    {
                        if v.slot.is_none() {
                            // Only the target is the slot. A value the body
                            // writes is its local, one variable with the slot
                            // from here on: stamp it so. One it only reads (a
                            // captured parameter) is the slot's binding as
                            // printed, and the store has nothing to add.
                            MERGE.with(|m| {
                                let mut m = m.borrow_mut();
                                if m.local_writes.contains(&v.name) {
                                    m.dropped.push((name.name.clone(), slot, v.local));
                                    restamped = true;
                                }
                            });
                        }
                    }
                    if let Expression::Value(Value::Binding(Binding::Variable(v))) = value {
                        crate::ir::drop_census::record(
                            if restamped {
                                crate::ir::drop_census::CLEANUP_RESTAMPED
                            } else {
                                crate::ir::drop_census::CLEANUP_ASSIGN
                            },
                            name,
                            v,
                        );
                    }
                    continue;
                }
                result.push(stmt.clone());
            }
            // Remove self-assignments in let declarations: `let Error = Error;` (Babel global captures)
            Statement::Let { name, value, .. } => {
                if is_self_assign_value(name, value) && !kept_apart(name, value) {
                    if let Expression::Value(Value::Binding(Binding::Variable(v))) = value {
                        crate::ir::drop_census::record(
                            crate::ir::drop_census::CLEANUP_LET,
                            name,
                            v,
                        );
                    }
                    continue;
                }
                result.push(stmt.clone());
            }
            // `return undefined;` -> `return;` or remove if last statement
            Statement::Return(Some(expr)) => {
                if is_undefined_expr(expr) {
                    // Last in the function: drop it entirely
                    if tail && i == stmts.len() - 1 {
                        continue;
                    }
                    // Otherwise convert to bare return
                    result.push(Statement::Return(None));
                } else {
                    result.push(stmt.clone());
                }
            }
            // Remove trailing bare `return;` if it's the last statement
            Statement::Return(None) if tail && i == stmts.len() - 1 => {
                continue;
            }
            // Remove dead `while (x !== x)` loops (NaN check artifact from Hermes bytecode)
            // `x !== x` is only true when x is NaN, but these loops are always dead code
            Statement::While { condition, .. } if is_nan_check(condition) => {
                continue;
            }
            // Remove empty while/for loops (artifact of structure recovery)
            Statement::While { body, .. }
            | Statement::DoWhile { body, .. }
            | Statement::For { body, .. }
            | Statement::ForIn { body, .. }
            | Statement::ForOf { body, .. }
                if body.is_empty() && !head_has_effects(stmt) =>
            {
                continue;
            }
            // Remove ESM interop guard: `if (!this) { BODY } else { ... }` -> BODY
            // In ESM, `this` is always undefined, so the then-branch always executes
            Statement::If {
                condition,
                then_body,
                ..
            } if is_not_this(condition) => {
                for s in then_body {
                    result.push(s.clone());
                }
                continue;
            }
            _ => result.push(stmt.clone()),
        }
    }

    // Remove ESM boilerplate patterns
    result = remove_esm_boilerplate(result);

    // Inline hoisted parameter aliases and remove dead code after return/throw
    result = inline_hoisted_aliases_and_trim(result);

    // Recurse into sub-blocks
    let last = result.len().wrapping_sub(1);
    for (i, stmt) in result.iter_mut().enumerate() {
        let inner = tail
            && i == last
            && matches!(
                stmt,
                Statement::If { .. } | Statement::TryCatch { .. } | Statement::Block(_)
            );
        MERGE.with(|m| m.borrow_mut().tail = inner);
        cleanup_noise_recurse(stmt);
    }
    MERGE.with(|m| m.borrow_mut().tail = tail);

    // An `if` left with nothing in it still evaluates its condition: React's
    // `if (!window.dispatchEvent(event)) return;` at the end of a function.
    for stmt in result.iter_mut() {
        if let Statement::If {
            condition,
            then_body,
            else_body,
        } = stmt
        {
            if is_effectively_empty_body(then_body)
                && is_effectively_empty_body(else_body)
                && condition.has_side_effects()
            {
                let mut effect = condition.clone();
                while let Expression::Unary {
                    op: crate::ir::UnaryOp::Not,
                    operand,
                } = effect
                {
                    effect = *operand;
                }
                *stmt = Statement::Expr(effect);
            }
        }
    }

    // Post-recursion: remove empty loops, empty if blocks, and empty blocks
    result.retain(|stmt| match stmt {
        Statement::While { body, .. }
        | Statement::DoWhile { body, .. }
        | Statement::For { body, .. }
        | Statement::ForIn { body, .. }
        | Statement::ForOf { body, .. } => {
            !is_effectively_empty_body(body) || head_has_effects(stmt)
        }
        Statement::If {
            then_body,
            else_body,
            ..
        } => !is_effectively_empty_body(then_body) || !is_effectively_empty_body(else_body),
        Statement::Block(inner) => !is_effectively_empty_body(inner),
        _ => true,
    });

    result
}

// Check if expression is `!this` (ESM interop guard condition)
fn is_not_this(expr: &Expression) -> bool {
    if let Expression::Unary {
        op: crate::ir::UnaryOp::Not,
        operand,
    } = expr
    {
        return matches!(&**operand, Expression::Value(Value::This));
    }
    false
}

// What a loop evaluates outside its body does something: `while (step());`.
fn head_has_effects(stmt: &Statement) -> bool {
    match stmt {
        Statement::While { condition, .. } | Statement::DoWhile { condition, .. } => {
            condition.has_side_effects()
        }
        Statement::For {
            init,
            condition,
            update,
            ..
        } => {
            condition.as_ref().is_some_and(|c| c.has_side_effects())
                || [init, update]
                    .into_iter()
                    .flatten()
                    .any(|s| crate::ir::stmt_has_side_effects(s))
        }
        Statement::ForIn { object, .. } => object.has_side_effects(),
        Statement::ForOf { iterable, .. } => iterable.has_side_effects(),
        _ => false,
    }
}

// Check if a body is effectively empty (no meaningful statements).
fn is_effectively_empty_body(stmts: &[Statement]) -> bool {
    stmts.iter().all(|s| {
        matches!(s,
            Statement::Block(inner) if inner.is_empty() || is_effectively_empty_body(inner)
        ) || matches!(s, Statement::Comment(_))
    })
}

fn cleanup_noise_recurse(stmt: &mut Statement) {
    crate::ir::map_nested_bodies_mut(stmt, cleanup_noise);

    // Post-pass: invert empty then-body: `if (x) {} else { ... }` -> `if (!x) { ... }`
    if let Statement::If {
        condition,
        then_body,
        else_body,
    } = stmt
    {
        if then_body.is_empty() && !else_body.is_empty() {
            let mut temp_else = std::mem::take(else_body);
            std::mem::swap(then_body, &mut temp_else);
            let old_cond = std::mem::replace(
                condition,
                Expression::Value(Value::Constant(crate::ir::Constant::Undefined)),
            );
            *condition = crate::transforms::logic_simplify::negate_expr(old_cond);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{Constant, VarKind};

    // `<slot fn> = fn` and the register written again after it: the slot takes
    // a name of its own everywhere. Written only before, or rewritten from
    // itself (`m = Object.keys(m)`), it stays merged.
    #[test]
    fn a_slot_copied_from_a_reused_register_is_named_apart() {
        use crate::ir::{LocalRef, SlotRef, Var};
        use std::collections::BTreeMap;
        let slot = SlotRef { owner: 0, slot: 0 };
        let local = || {
            let mut v = Var::from("fn");
            v.local = Some(LocalRef {
                function: 0,
                reg: 1,
            });
            v
        };
        let stamped = || {
            let mut v = Var::from("fn");
            v.slot = Some(slot);
            v
        };
        let assign = |t: Var, value: Expression| Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(t)),
            value,
        };
        let read = |v: Var| Expression::Value(Value::Binding(Binding::Variable(v)));
        let store = || assign(stamped(), read(local()));
        let closure_read = || vec![Statement::Return(Some(read(stamped())))];
        let run = |body: Vec<Statement>| {
            let mut all = BTreeMap::from([(0u32, body), (1u32, closure_read())]);
            let renames = separate_slots_from_reused_locals(&mut all, &BTreeMap::new(), None);
            (renames, all)
        };
        let one = || Expression::constant(Constant::Integer(1));
        let (renames, all) = run(vec![
            assign(local(), one()),
            store(),
            assign(local(), one()),
        ]);
        assert_eq!(renames.get(&slot).map(String::as_str), Some("fn_2"));
        assert!(
            matches!(&all[&1][0], Statement::Return(Some(Expression::Value(Value::Binding(Binding::Variable(v))))) if v == "fn_2"),
            "{:?}",
            all[&1]
        );
        let (renames, _) = run(vec![
            assign(local(), one()),
            assign(local(), one()),
            store(),
        ]);
        assert!(renames.is_empty());
        let keys = Expression::call(
            Expression::member(read(Var::from("Object")), "keys"),
            vec![read(local())],
        );
        let (renames, _) = run(vec![assign(local(), one()), store(), assign(local(), keys)]);
        assert!(renames.is_empty());

        // `<slot fn> = undefined` between the local's value and the copy: at
        // the top it moves away (`drop_slot_initialisers`), in a block it can't.
        let init = || assign(stamped(), Expression::constant(Constant::Undefined));
        let body = || vec![assign(local(), one()), init(), store()];
        let (renames, _) = run(body());
        assert!(renames.is_empty());
        let (renames, _) = run(vec![Statement::If {
            condition: read(Var::from("c")),
            then_body: body(),
            else_body: vec![],
        }]);
        assert_eq!(renames.get(&slot).map(String::as_str), Some("fn_2"));
        // Read after it by something else than the copy: apart as well.
        let (renames, _) = run(vec![
            assign(local(), one()),
            init(),
            assign(Var::from("t"), read(local())),
            assign(stamped(), read(Var::from("t"))),
        ]);
        assert_eq!(renames.get(&slot).map(String::as_str), Some("fn_2"));
    }

    #[test]
    fn return_undefined_stops_the_code_after_its_arm() {
        let call = || {
            Statement::Expr(Expression::Value(Value::Binding(Binding::Variable(
                "f".into(),
            ))))
        };
        let ret = || Statement::Return(Some(Expression::constant(Constant::Undefined)));
        let arm = |then_body| Statement::If {
            condition: Expression::Value(Value::Binding(Binding::Variable("a".into()))),
            then_body,
            else_body: vec![],
        };
        // Only a return in the arm: the whole `if` went with it.
        let kept = cleanup_noise(vec![arm(vec![ret()]), call()]);
        assert_eq!(kept.len(), 2, "the `if` is gone: {kept:?}");
        let body = vec![Statement::While {
            condition: Expression::Value(Value::Binding(Binding::Variable("a".into()))),
            body: vec![call(), ret()],
        }];
        let kept = cleanup_noise(body);
        assert!(
            matches!(&kept[0], Statement::While { body, .. } if body.len() == 2),
            "a loop body's end is not the function's: {kept:?}"
        );
        let dropped = cleanup_noise(vec![arm(vec![call(), ret()])]);
        assert!(
            matches!(&dropped[0], Statement::If { then_body, .. } if then_body.len() == 1),
            "in tail position: {dropped:?}"
        );
    }

    #[test]
    fn a_bare_return_stops_the_code_after_its_arm() {
        let call = || {
            Statement::Expr(Expression::Value(Value::Binding(Binding::Variable(
                "f".into(),
            ))))
        };
        let arm = |then_body| Statement::If {
            condition: Expression::Value(Value::Binding(Binding::Variable("a".into()))),
            then_body,
            else_body: vec![],
        };
        let kept = cleanup_noise(vec![arm(vec![call(), Statement::Return(None)]), call()]);
        assert!(
            matches!(&kept[0], Statement::If { then_body, .. } if then_body.len() == 2),
            "code follows the arm: {kept:?}"
        );
        // Nothing follows: the function ends here anyway.
        let dropped = cleanup_noise(vec![arm(vec![call(), Statement::Return(None)])]);
        assert!(
            matches!(&dropped[0], Statement::If { then_body, .. } if then_body.len() == 1),
            "in tail position: {dropped:?}"
        );
    }

    fn local(name: &str, reg: u32) -> crate::ir::Var {
        crate::ir::Var::with_local(name, crate::ir::LocalRef { function: 7, reg })
    }

    fn read(v: crate::ir::Var) -> Expression {
        Expression::Value(Value::Binding(Binding::Variable(v)))
    }

    fn assign(target: crate::ir::Var, value: Expression) -> Statement {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(target)),
            value,
        }
    }

    // The store `slot = x` merges function 7's `x` into the slot, register 1's
    // and the others of that function under the name; function 8's `x`,
    // inlined beside it, is another variable and keeps no stamp.
    #[test]
    fn a_merge_stamps_the_merged_register_only() {
        let slot = crate::ir::SlotRef { owner: 3, slot: 0 };
        let stamped = crate::ir::Var::with_slot("x", Some(slot));
        let one = || Expression::constant(crate::ir::Constant::Integer(1));
        let out = cleanup_noise(vec![
            assign(local("x", 1), one()),
            assign(stamped, read(local("x", 1))),
            assign(
                crate::ir::Var::with_local(
                    "x",
                    crate::ir::LocalRef {
                        function: 8,
                        reg: 1,
                    },
                ),
                one(),
            ),
            Statement::Expr(read(local("x", 3))),
        ]);
        let slots: Vec<_> = out
            .iter()
            .map(|s| match s {
                Statement::Assign {
                    target: AssignTarget::Binding(Binding::Variable(v)),
                    ..
                }
                | Statement::Expr(Expression::Value(Value::Binding(Binding::Variable(v)))) => {
                    v.slot
                }
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(slots, vec![Some(slot), None, Some(slot)], "{out:?}");
    }

    // HBC 99: `<slot> = undefined` sits between the local's writes and the copy
    // `<slot> = mode`. Once the copy merges the local into the slot, the
    // initialiser would clobber it; as the function's first write to its own
    // slot it moves to the top. In another function's slot it stays (and so does the
    // meaning: the merge is the existing behaviour there).
    #[test]
    fn a_merge_moves_the_slots_initialiser_to_the_top() {
        let run = |owner: u32| {
            let slot = crate::ir::SlotRef { owner, slot: 5 };
            let stamped = || crate::ir::Var::with_slot("mode", Some(slot));
            cleanup_noise(vec![
                assign(local("mode", 1), Expression::Value(Value::Parameter(0))),
                assign(
                    stamped(),
                    Expression::Value(Value::Constant(Constant::Undefined)),
                ),
                Statement::If {
                    condition: read(local("mode", 1)),
                    then_body: vec![assign(
                        local("mode", 1),
                        Expression::Value(Value::Constant(Constant::Null)),
                    )],
                    else_body: vec![],
                },
                assign(stamped(), read(local("mode", 1))),
                Statement::Return(Some(read(local("mode", 1)))),
            ])
        };
        let is_init = |s: &Statement| {
            matches!(
                s,
                Statement::Assign {
                    value: Expression::Value(Value::Constant(Constant::Undefined)),
                    ..
                }
            )
        };
        let own = run(7);
        assert_eq!(own.len(), 4, "{own:?}");
        assert!(is_init(&own[0]), "{own:?}");
        assert!(!own[1..].iter().any(is_init), "{own:?}");
        let other = run(3);
        assert_eq!(other.len(), 4, "{other:?}");
        assert!(is_init(&other[1]), "{other:?}");
    }

    // if (!f()) { return; }  and  while (f()) {}
    #[test]
    fn a_condition_that_calls_outlives_its_empty_body() {
        let call = || {
            Expression::call(
                Expression::Value(Value::Binding(Binding::Variable("f".into()))),
                vec![],
            )
        };
        let out = cleanup_noise(vec![Statement::If {
            condition: Expression::Unary {
                op: crate::ir::UnaryOp::Not,
                operand: Box::new(call()),
            },
            then_body: vec![Statement::Return(None)],
            else_body: vec![],
        }]);
        assert_eq!(out, vec![Statement::Expr(call())]);
        let spin = Statement::While {
            condition: call(),
            body: vec![],
        };
        assert_eq!(cleanup_noise(vec![spin.clone()]), vec![spin]);
    }

    #[test]
    fn test_let_self_assign_variable_removed() {
        // `let Error = Error;` should be removed (Babel global capture)
        let stmts = vec![Statement::Let {
            name: "Error".into(),
            value: Expression::Value(Value::Binding(Binding::Variable("Error".into()))),
            kind: VarKind::Let,
        }];
        let result = cleanup_noise(stmts);
        assert!(
            result.is_empty(),
            "Self-assign `let Error = Error` should be removed"
        );
    }

    #[test]
    fn test_let_self_assign_constant_removed() {
        // `let null = null;` and `let undefined = undefined;` should be removed
        let stmts = vec![
            Statement::Let {
                name: "null".into(),
                value: Expression::Value(Value::Constant(Constant::Null)),
                kind: VarKind::Let,
            },
            Statement::Let {
                name: "undefined".into(),
                value: Expression::Value(Value::Constant(Constant::Undefined)),
                kind: VarKind::Let,
            },
        ];
        let result = cleanup_noise(stmts);
        assert!(result.is_empty(), "Self-assign constants should be removed");
    }

    #[test]
    fn test_let_non_self_assign_preserved() {
        // `let x = y;` should NOT be removed (different names)
        let stmts = vec![Statement::Let {
            name: "x".into(),
            value: Expression::Value(Value::Binding(Binding::Variable("y".into()))),
            kind: VarKind::Let,
        }];
        let result = cleanup_noise(stmts);
        assert_eq!(result.len(), 1, "Non-self-assign should be preserved");
    }

    #[test]
    fn test_let_global_member_self_assign_removed() {
        // `let Error = globalThis.Error;` should be removed
        let stmts = vec![Statement::Let {
            name: "Error".into(),
            value: Expression::Member {
                object: Box::new(Expression::Value(Value::Global)),
                property: crate::ir::PropertyKey::Ident("Error".to_string()),
                optional: false,
            },
            kind: VarKind::Let,
        }];
        let result = cleanup_noise(stmts);
        assert!(
            result.is_empty(),
            "Global member self-assign should be removed"
        );
    }
}
