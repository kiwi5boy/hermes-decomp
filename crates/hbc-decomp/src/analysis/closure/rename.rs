// Renaming a slot by its identity (IDENTITY_PLAN.md A3 step 5a).
//
// A naming pass decides a slot's name once; before this it then renamed each
// body by spelling (`rename_variables_in_stmts`), body by body, and the
// context separately (`update_slot_variable`). A rename that reached some
// bodies and not others gave one variable two names (I1), and one that met a
// body's own variable of the old spelling renamed that too (I2). Here the slot
// is renamed where its stamp is, in every body, and in the context with it.
//
// The new name is refused when it already means another variable anywhere the
// slot's bodies can see (I2): in a body that uses the slot or lies between a
// reader and the slot's owner, another slot, a local, a parameter or a
// declared function of that name; or a slot of an enclosing function that a
// body under the slot's owner reads under that name, which the slot would
// then shadow. The owner's own local or parameter of the name is no refusal
// when the slot is stored from it: the slot
// is named after the value stored into it, and the two print as one variable
// (an alias, as the identity checker counts it). Once parameter names are
// final (`params_settled`, W11f), a parameter the slot does not copy is
// another variable: `instrumentPageLoad = arg0.instrumentPageLoad` printed as
// a store over the parameter of that name, read afterwards as the options
// object. Before, W11f drops the parameter's name instead.

use super::ClosureContext;
use crate::ir::{
    AssignTarget, Binding, Expression, Identity, MutVisitor, SlotRef, Statement, Value,
};
use crate::ir::{Var, Visitor};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Mutex;
use std::time::{Duration, Instant};

// Time spent in `rename_slots`, by step (index build, the `taken_at` checks,
// the body walks), for the timing log; `take_times` reads and clears it.
static TIMES: Mutex<[Duration; 6]> = Mutex::new([Duration::ZERO; 6]);

fn add_time(i: usize, at: Instant) {
    if let Ok(mut t) = TIMES.lock() {
        t[i] += at.elapsed();
    }
}

pub(crate) fn take_times() -> [Duration; 6] {
    TIMES
        .lock()
        .map(|mut t| std::mem::take(&mut *t))
        .unwrap_or_default()
}

// What renaming did: the slots renamed, the references changed, and the slots
// refused with the body where the name was taken.
#[derive(Debug, Default)]
pub struct Renamed {
    pub slots: Vec<SlotRef>,
    pub refs: usize,
    pub refused: Vec<(SlotRef, u32)>,
}

// Every name each body uses, with the identities it stands for there, and the
// bodies each slot is used in. Built once per batch and kept up to date as
// renames are accepted.
struct Index {
    names: HashMap<u32, BodyNames>,
    by_name: HashMap<String, HashSet<(u32, Option<Identity>)>>,
    bodies: HashMap<SlotRef, BTreeSet<u32>>,
}

fn for_each_var(stmts: &[Statement], f: &mut dyn FnMut(&Var)) {
    struct C<'f>(&'f mut dyn FnMut(&Var));
    impl<'a> Visitor<'a> for C<'_> {
        fn visit_statement(&mut self, s: &'a Statement) {
            if let Statement::Let { name, .. } = s {
                (self.0)(name);
            }
            self.walk_statement(s);
        }
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                (self.0)(v);
            }
            self.walk_expression(e);
        }
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                (self.0)(v);
            }
            self.walk_assign_target(t);
        }
    }
    let mut c = C(f);
    for s in stmts {
        c.visit_statement(s);
    }
}

// Each name of one body, with how often it stands for each identity there.
type BodyNames = HashMap<String, HashMap<Option<Identity>, u32>>;

// One body's names, and the slots it uses.
fn names_and_slots(stmts: &[Statement]) -> (BodyNames, HashSet<SlotRef>) {
    let mut names = BodyNames::new();
    let mut slots = HashSet::new();
    for_each_var(stmts, &mut |v| {
        if !names.contains_key(&v.name) {
            names.insert(v.name.clone(), HashMap::new());
        }
        if let Some(ids) = names.get_mut(&v.name) {
            *ids.entry(v.identity()).or_default() += 1;
        }
        slots.extend(v.slot);
    });
    (names, slots)
}

impl Index {
    fn build(all_ir: &BTreeMap<u32, Vec<Statement>>) -> Self {
        use rayon::prelude::*;
        let parts: Vec<(u32, BodyNames, HashSet<SlotRef>)> = all_ir
            .par_iter()
            .map(|(&fid, stmts)| {
                let (names, slots) = names_and_slots(stmts);
                (fid, names, slots)
            })
            .collect();
        let (by_name, bodies) = rayon::join(
            || {
                let mut by_name: HashMap<String, HashSet<(u32, Option<Identity>)>> = HashMap::new();
                for (fid, names, _) in &parts {
                    for (n, ids) in names {
                        let ids = ids.keys().map(|id| (*fid, *id));
                        match by_name.get_mut(n) {
                            Some(e) => e.extend(ids),
                            None => {
                                by_name.insert(n.clone(), ids.collect());
                            }
                        }
                    }
                }
                by_name
            },
            || {
                let mut bodies: HashMap<SlotRef, BTreeSet<u32>> = HashMap::new();
                for (fid, _, slots) in &parts {
                    for s in slots {
                        bodies.entry(*s).or_default().insert(*fid);
                    }
                }
                bodies
            },
        );
        Index {
            names: parts
                .into_iter()
                .map(|(fid, names, _)| (fid, names))
                .collect(),
            by_name,
            bodies,
        }
    }

    fn add_body(&mut self, fid: u32, stmts: &[Statement]) {
        let (names, slots) = names_and_slots(stmts);
        for s in slots {
            self.bodies.entry(s).or_default().insert(fid);
        }
        for (n, ids) in &names {
            let e = self.by_name.entry(n.clone()).or_default();
            for id in ids.keys() {
                e.insert((fid, *id));
            }
        }
        self.names.insert(fid, names);
    }

    // Index `fid` again from its statements as they are now, as a fresh
    // build would: what the index held for it goes first.
    fn reindex(&mut self, fid: u32, stmts: Option<&[Statement]>) {
        if let Some(old) = self.names.remove(&fid) {
            for (n, ids) in old {
                for id in ids.keys() {
                    if let Some(e) = self.by_name.get_mut(&n) {
                        e.remove(&(fid, *id));
                    }
                    if let Some(Identity::Slot(s)) = id {
                        if let Some(b) = self.bodies.get_mut(s) {
                            b.remove(&fid);
                        }
                    }
                }
            }
        }
        if let Some(stmts) = stmts {
            self.add_body(fid, stmts);
        }
    }

    // Move `count` references of `id` in `body` from `old` to `new`.
    fn moved(&mut self, body: u32, id: Option<Identity>, old: &str, new: &str, count: u32) {
        let names = self.names.entry(body).or_default();
        if let Some(ids) = names.get_mut(old) {
            if let Some(c) = ids.get_mut(&id) {
                *c = c.saturating_sub(count);
                if *c == 0 {
                    ids.remove(&id);
                    if let Some(e) = self.by_name.get_mut(old) {
                        e.remove(&(body, id));
                    }
                }
            }
            if ids.is_empty() {
                names.remove(old);
            }
        }
        *names
            .entry(new.to_string())
            .or_default()
            .entry(id)
            .or_default() += count;
        self.by_name
            .entry(new.to_string())
            .or_default()
            .insert((body, id));
    }
}

// The functions on the way from each body using `slot` up to the function that
// holds it, both ends included.
fn chain_of(ctx: &ClosureContext, slot: SlotRef, readers: &BTreeSet<u32>) -> BTreeSet<u32> {
    let home = ctx.scope_function(slot.owner);
    let mut out = BTreeSet::from([home]);
    for &r in readers {
        out.insert(r);
        let mut seen = HashSet::from([r]);
        let mut g = r;
        while let Some(&p) = ctx.parent_function.get(&g) {
            let f = ctx.scope_function(p);
            if g == home || f == home || !seen.insert(p) {
                break;
            }
            out.insert(f);
            g = p;
        }
    }
    out
}

// The functions enclosing `body`, block scopes mapped to theirs, `body` included.
pub(crate) fn enclosing(ctx: &ClosureContext, body: u32) -> HashSet<u32> {
    let mut out: HashSet<u32> = ctx
        .ancestors_of(body)
        .into_iter()
        .map(|s| ctx.scope_function(s))
        .collect();
    out.insert(body);
    out
}

// Whether `slot` is a copy of parameter `index` of its owner `home`, as
// itself or through the local it was baked into (`copies`).
fn copies_param(
    all_ir: &BTreeMap<u32, Vec<Statement>>,
    home: u32,
    readers: &BTreeSet<u32>,
    slot: SlotRef,
    index: u32,
) -> bool {
    let is_param =
        |v: &Var| v.slot.is_none() && v.local.and_then(|l| l.param_index()) == Some(index);
    copies(
        all_ir,
        home,
        readers,
        slot,
        0,
        &|value| match value {
            Expression::Value(Value::Parameter(i)) => *i == index,
            Expression::Value(Value::Binding(Binding::Variable(v))) => is_param(v),
            _ => false,
        },
        &is_param,
    )
}

// Whether `slot` is a copy of the owner's local `local` (`copies`).
fn copies_local(
    all_ir: &BTreeMap<u32, Vec<Statement>>,
    home: u32,
    readers: &BTreeSet<u32>,
    slot: SlotRef,
    local: crate::ir::LocalRef,
) -> bool {
    let is_local = |v: &Var| v.slot.is_none() && v.local == Some(local);
    copies(
        all_ir,
        home,
        readers,
        slot,
        1,
        &|value| matches!(value, Expression::Value(Value::Binding(Binding::Variable(v))) if is_local(v)),
        &is_local,
    )
}

// Whether the slot and a variable of its owner hold one value wherever either
// is read, so that they may print as one: the owner stores the variable into
// the slot unconditionally (a statement of its body's top level), no body
// stores anything else into the slot, and the variable is written no more
// than its definition (`writes`: 0 for a parameter, 1 for a local). A store
// under an `if` left the slot undefined where the parameter was not
// (Reanimated's `withSequence`: `reduceMotion` printed as the animation
// argument); a parameter written again (`status = status.status` in
// `resolveThenable`) parts from the copy taken before.
fn copies(
    all_ir: &BTreeMap<u32, Vec<Statement>>,
    home: u32,
    readers: &BTreeSet<u32>,
    slot: SlotRef,
    writes: usize,
    value_is: &dyn Fn(&Expression) -> bool,
    is_var: &dyn Fn(&Var) -> bool,
) -> bool {
    fn store(s: &Statement) -> Option<(&Var, &Expression)> {
        match s {
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(v)),
                value,
            } => Some((v, value)),
            Statement::Let { name, value, .. } => Some((name, value)),
            _ => None,
        }
    }
    let Some(body) = all_ir.get(&home) else {
        return false;
    };
    let top = body
        .iter()
        .filter_map(store)
        .any(|(t, value)| t.slot == Some(slot) && value_is(value));
    if !top {
        return false;
    }
    struct S<'f> {
        slot: SlotRef,
        value_is: &'f dyn Fn(&Expression) -> bool,
        is_var: &'f dyn Fn(&Var) -> bool,
        other: bool,
        writes: usize,
    }
    impl<'a> Visitor<'a> for S<'_> {
        fn visit_statement(&mut self, s: &'a Statement) {
            if let Some((t, value)) = store(s) {
                if t.slot == Some(self.slot) && !(self.value_is)(value) {
                    self.other = true;
                }
                if (self.is_var)(t) {
                    self.writes += 1;
                }
            }
            self.walk_statement(s);
        }
    }
    let mut v = S {
        slot,
        value_is,
        is_var,
        other: false,
        writes: 0,
    };
    for s in body {
        v.visit_statement(s);
    }
    if v.other || v.writes > writes {
        return false;
    }
    for b in readers.iter().filter(|b| **b != home) {
        let mut r = S {
            slot,
            value_is,
            is_var: &|_| false,
            other: false,
            writes: 0,
        };
        for s in all_ir.get(b).into_iter().flatten() {
            r.visit_statement(s);
        }
        if r.other {
            return false;
        }
    }
    true
}

// `ClosureContext::declared_function_names` for every function at once, keyed
// by the function (a block scope's names are its function's): one pass over
// the tree, where asking per body went over all of it for each.
pub(crate) fn declared_by_owner(ctx: &ClosureContext) -> HashMap<u32, HashSet<String>> {
    let mut out: HashMap<u32, HashSet<String>> = HashMap::new();
    for (child, parent) in &ctx.parent_function {
        if ctx.is_block_scope(*child) {
            continue;
        }
        if let Some(name) = ctx.function_names.get(child) {
            out.entry(ctx.scope_function(*parent))
                .or_default()
                .insert(name.clone());
        }
    }
    out
}

// Where `name` already means another variable for `slot`'s bodies, if it does.
fn taken_at(
    all_ir: &BTreeMap<u32, Vec<Statement>>,
    ctx: &ClosureContext,
    index: &Index,
    slot: SlotRef,
    name: &str,
    params: &BTreeMap<u32, Vec<Option<String>>>,
    declared: &mut Option<HashMap<u32, HashSet<String>>>,
) -> Option<u32> {
    let none = BTreeSet::new();
    let readers = index.bodies.get(&slot).unwrap_or(&none);
    let chain = chain_of(ctx, slot, readers);
    let me = Some(Identity::Slot(slot));
    let home = ctx.scope_function(slot.owner);
    for &b in &chain {
        let alias = |id: &Option<Identity>| match id {
            Some(Identity::Local(l)) => b == home && copies_local(all_ir, home, readers, slot, *l),
            _ => false,
        };
        let at = Instant::now();
        let other = index
            .names
            .get(&b)
            .and_then(|n| n.get(name))
            .is_some_and(|ids| ids.keys().any(|id| *id != me && !alias(id)));
        let param = params.get(&b).is_some_and(|ps| {
            ps.iter().enumerate().any(|(i, p)| {
                p.as_deref() == Some(name)
                    && (b != home
                        || ctx.params_settled
                            && !copies_param(all_ir, home, readers, slot, i as u32))
            })
        });
        add_time(3, at);
        let at = Instant::now();
        let function = declared
            .get_or_insert_with(|| declared_by_owner(ctx))
            .get(&ctx.scope_function(b))
            .is_some_and(|names| names.contains(name));
        add_time(4, at);
        if other || param || function {
            return Some(b);
        }
    }
    // A body under the slot's owner reading an enclosing function's slot of
    // this name: the slot's binding would shadow it there. Or any body using
    // another slot of the same owner by it: the two are declared side by side.
    // An owner that mentions neither has no such name in its own body, and
    // their readers need not meet (d3-zoom's touch and wheel timers, both
    // `timeout`, were one variable).
    let at = Instant::now();
    let above = enclosing(ctx, home);
    for &(b, id) in index.by_name.get(name).into_iter().flatten() {
        let Some(Identity::Slot(t)) = id else {
            continue;
        };
        let t_home = ctx.scope_function(t.owner);
        if t.owner == slot.owner && t.slot != slot.slot {
            add_time(5, at);
            return Some(b);
        }
        if t != slot
            && t_home != home
            && above.contains(&t_home)
            && enclosing(ctx, b).contains(&home)
        {
            add_time(5, at);
            return Some(b);
        }
    }
    add_time(5, at);
    None
}

// Rename each slot to its name in every body and in the context, in order,
// refusing a name another variable holds where the slot is seen.
pub fn rename_slots(
    all_ir: &mut BTreeMap<u32, Vec<Statement>>,
    ctx: &mut ClosureContext,
    renames: &[(SlotRef, String)],
    params: &BTreeMap<u32, Vec<Option<String>>>,
) -> Renamed {
    if renames.is_empty() {
        return Renamed::default();
    }
    let at = Instant::now();
    let mut index = Index::build(all_ir);
    add_time(0, at);
    rename_slots_indexed(all_ir, ctx, &mut index, renames, params)
}

// `rename_slots` over an index already built and kept up to date: the
// incremental form of a fresh `Index::build`, which a caller renaming one slot
// at a time (W11c's moves) would otherwise rebuild over the whole program for
// each.
fn rename_slots_indexed(
    all_ir: &mut BTreeMap<u32, Vec<Statement>>,
    ctx: &mut ClosureContext,
    index: &mut Index,
    renames: &[(SlotRef, String)],
    params: &BTreeMap<u32, Vec<Option<String>>>,
) -> Renamed {
    let mut out = Renamed::default();
    let mut declared: Option<HashMap<u32, HashSet<String>>> = None;
    for (slot, name) in renames {
        let at = Instant::now();
        let taken = taken_at(all_ir, ctx, index, *slot, name, params, &mut declared);
        add_time(1, at);
        if let Some(b) = taken {
            log::trace!(target: "slots", "rename refused: F{}:{} `{name}` taken at F{b}", slot.owner, slot.slot);
            out.refused.push((*slot, b));
            continue;
        }
        let bodies: Vec<u32> = index
            .bodies
            .get(slot)
            .map(|b| b.iter().copied().collect())
            .unwrap_or_default();
        let at = Instant::now();
        for b in bodies {
            let Some(stmts) = all_ir.get_mut(&b) else {
                continue;
            };
            let mut olds: BTreeMap<String, u32> = BTreeMap::new();
            rename_slot_in(stmts, *slot, name, &mut olds);
            for (old, count) in olds {
                out.refs += count as usize;
                index.moved(b, Some(Identity::Slot(*slot)), &old, name, count);
            }
        }
        add_time(2, at);
        ctx.update_slot_variable(slot.owner, slot.slot, name.clone());
        out.slots.push(*slot);
    }
    out
}

// Carry what a context-only naming step changed (the context's slot table was
// `before` it ran) into the bodies: each slot whose
// name moved goes through `rename_slots`, in every body that names it. A slot
// renamed keeps the value `update` gave it; a refused one keeps its old value,
// so the context and the bodies never disagree (IDENTITY_PLAN.md A3 5a, the
// context-only renames).
pub fn carry_context_renames(
    all_ir: &mut BTreeMap<u32, Vec<Statement>>,
    ctx: &mut ClosureContext,
    before: &BTreeMap<u32, super::ClosureInfo>,
    params: &BTreeMap<u32, Vec<Option<String>>>,
) -> Renamed {
    let mut changes: Vec<(SlotRef, String)> = Vec::new();
    for (&owner, info) in &ctx.function_closures {
        let Some(old) = before.get(&owner) else {
            continue;
        };
        for &slot in info.slots.keys() {
            if !old.slots.contains_key(&slot) {
                continue;
            }
            let new = info.get_slot_name(slot);
            if old.get_slot_name(slot) != new {
                changes.push((SlotRef { owner, slot }, new));
            }
        }
    }
    if changes.is_empty() {
        return Renamed::default();
    }
    // Each changed slot as it was, the new value kept aside.
    let mut after: HashMap<SlotRef, (Option<super::ClosureSlotValue>, Option<String>)> =
        HashMap::new();
    for (s, _) in &changes {
        let (Some(info), Some(old)) = (
            ctx.function_closures.get_mut(&s.owner),
            before.get(&s.owner),
        ) else {
            continue;
        };
        let value = old.slots.get(&s.slot).cloned();
        let name = old.names.get(&s.slot).cloned();
        let new_value = match value {
            Some(v) => info.slots.insert(s.slot, v),
            None => info.slots.remove(&s.slot),
        };
        let new_name = match name {
            Some(n) => info.names.insert(s.slot, n),
            None => info.names.remove(&s.slot),
        };
        after.insert(*s, (new_value, new_name));
    }
    // A name the owner's parameter has (or will have: W9 runs before the IR
    // spells the parameters by name, W11f) is the slot's only where the slot
    // copies that parameter; else the two would print as one.
    if changes
        .iter()
        .any(|(s, n)| owner_param(params, ctx, *s, n).is_some())
    {
        let index = Index::build(all_ir);
        let none = BTreeSet::new();
        // Not a copy: the slot is another variable, and its name is left to
        // the naming passes (W10's object key, `reduceMotion`), not derived
        // from the parameter's.
        changes.retain(|(s, n)| match owner_param(params, ctx, *s, n) {
            Some((home, i)) => {
                copies_param(all_ir, home, index.bodies.get(s).unwrap_or(&none), *s, i)
            }
            None => true,
        });
    }
    let done = rename_slots(all_ir, ctx, &changes, params);
    for s in &done.slots {
        let (Some(info), Some((value, name))) =
            (ctx.function_closures.get_mut(&s.owner), after.remove(s))
        else {
            continue;
        };
        if let Some(v) = value {
            info.slots.insert(s.slot, v);
        }
        match name {
            Some(n) => info.names.insert(s.slot, n),
            None => info.names.remove(&s.slot),
        };
    }
    done
}

// The owner function and index of the parameter of `slot`'s owner named `name`.
fn owner_param(
    params: &BTreeMap<u32, Vec<Option<String>>>,
    ctx: &ClosureContext,
    slot: SlotRef,
    name: &str,
) -> Option<(u32, u32)> {
    let home = ctx.scope_function(slot.owner);
    let i = params
        .get(&home)?
        .iter()
        .position(|p| p.as_deref() == Some(name))?;
    Some((home, i as u32))
}

// The variables other than `except` that `name` stands for in `body`.
pub fn others_named(
    all_ir: &BTreeMap<u32, Vec<Statement>>,
    body: u32,
    name: &str,
    except: Identity,
) -> Vec<Option<Identity>> {
    let mut out: Vec<Option<Identity>> = Vec::new();
    if let Some(stmts) = all_ir.get(&body) {
        for_each_var(stmts, &mut |v| {
            if v.name == name && v.identity() != Some(except) && !out.contains(&v.identity()) {
                out.push(v.identity());
            }
        });
    }
    out
}

// Every name used in these bodies.
pub fn names_in_bodies<'a>(
    all_ir: &'a BTreeMap<u32, Vec<Statement>>,
    bodies: impl IntoIterator<Item = &'a u32>,
) -> HashSet<String> {
    let mut out = HashSet::new();
    for b in bodies {
        if let Some(stmts) = all_ir.get(b) {
            for_each_var(stmts, &mut |v| {
                out.insert(v.name.clone());
            });
        }
    }
    out
}

// Give a function's local (a register it was named from) `name` wherever it
// is referenced.
pub fn rename_local(
    all_ir: &mut BTreeMap<u32, Vec<Statement>>,
    local: crate::ir::LocalRef,
    name: &str,
) -> usize {
    struct R<'a>(crate::ir::LocalRef, &'a str, usize);
    impl R<'_> {
        fn var(&mut self, v: &mut Var) {
            if v.slot.is_none() && v.local == Some(self.0) && v.name != self.1 {
                v.name = self.1.to_string();
                self.2 += 1;
            }
        }
    }
    impl MutVisitor for R<'_> {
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
    let mut r = R(local, name, 0);
    for stmts in all_ir.values_mut() {
        for s in stmts.iter_mut() {
            r.visit_statement(s);
        }
    }
    r.2
}

// Give every reference stamped `slot` in these statements `name`, counting the
// names it had.
pub fn rename_slot_in(
    stmts: &mut [Statement],
    slot: SlotRef,
    name: &str,
    olds: &mut BTreeMap<String, u32>,
) {
    struct R<'a> {
        slot: SlotRef,
        name: &'a str,
        olds: &'a mut BTreeMap<String, u32>,
    }
    impl R<'_> {
        fn var(&mut self, v: &mut Var) {
            if v.slot == Some(self.slot) && v.name != self.name {
                *self.olds.entry(std::mem::take(&mut v.name)).or_default() += 1;
                v.name = self.name.to_string();
            }
        }
    }
    impl MutVisitor for R<'_> {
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
    let mut r = R { slot, name, olds };
    for s in stmts {
        r.visit_statement(s);
    }
}

// Renames one variable at a time against one index of the whole program, kept
// up to date as it goes, where `rename_slots` and `rename_local` would each
// walk or index every body again. The same renames in the same order give the
// same bodies: the index holds the counts a fresh build would.
pub struct Renamer {
    index: Index,
    locals: HashMap<crate::ir::LocalRef, BTreeSet<u32>>,
}

impl Renamer {
    pub fn new(all_ir: &BTreeMap<u32, Vec<Statement>>) -> Self {
        let index = Index::build(all_ir);
        let mut locals: HashMap<crate::ir::LocalRef, BTreeSet<u32>> = HashMap::new();
        for (&fid, stmts) in all_ir {
            for_each_var(stmts, &mut |v| {
                if let (None, Some(l)) = (v.slot, v.local) {
                    locals.entry(l).or_default().insert(fid);
                }
            });
        }
        Renamer { index, locals }
    }

    pub fn rename_slots(
        &mut self,
        all_ir: &mut BTreeMap<u32, Vec<Statement>>,
        ctx: &mut ClosureContext,
        renames: &[(SlotRef, String)],
        params: &BTreeMap<u32, Vec<Option<String>>>,
    ) -> Renamed {
        rename_slots_indexed(all_ir, ctx, &mut self.index, renames, params)
    }

    // `rename_local`, in the bodies that reference the local only.
    pub fn rename_local(
        &mut self,
        all_ir: &mut BTreeMap<u32, Vec<Statement>>,
        local: crate::ir::LocalRef,
        name: &str,
    ) -> usize {
        let bodies: Vec<u32> = self
            .locals
            .get(&local)
            .map(|b| b.iter().copied().collect())
            .unwrap_or_default();
        let mut total = 0usize;
        for b in bodies {
            let Some(stmts) = all_ir.get_mut(&b) else {
                continue;
            };
            let mut olds: BTreeMap<String, u32> = BTreeMap::new();
            rename_local_in(stmts, local, name, &mut olds);
            for (old, count) in olds {
                total += count as usize;
                self.index
                    .moved(b, Some(Identity::Local(local)), &old, name, count);
            }
        }
        total
    }
}

// `rename_slots` for a caller that renames now and then while it changes
// bodies in between (SC2c's factories): one index of the whole program, kept,
// with the bodies changed since the last rename indexed again, where
// `rename_slots` would build it afresh for each call. `changed` names those
// bodies; renames themselves keep the index up to date.
#[derive(Default)]
pub struct SlotRenamer {
    index: Option<Index>,
    changed: BTreeSet<u32>,
}

impl SlotRenamer {
    pub fn changed(&mut self, body: u32) {
        self.changed.insert(body);
    }

    pub fn rename_slots(
        &mut self,
        all_ir: &mut BTreeMap<u32, Vec<Statement>>,
        ctx: &mut ClosureContext,
        renames: &[(SlotRef, String)],
        params: &BTreeMap<u32, Vec<Option<String>>>,
    ) -> Renamed {
        if renames.is_empty() {
            return Renamed::default();
        }
        let at = Instant::now();
        let index = match &mut self.index {
            Some(index) => {
                for b in std::mem::take(&mut self.changed) {
                    index.reindex(b, all_ir.get(&b).map(Vec::as_slice));
                }
                index
            }
            None => {
                self.changed.clear();
                self.index.insert(Index::build(all_ir))
            }
        };
        add_time(0, at);
        rename_slots_indexed(all_ir, ctx, index, renames, params)
    }
}

// Give every unslotted reference to `local` in these statements `name`,
// counting the names it had.
fn rename_local_in(
    stmts: &mut [Statement],
    local: crate::ir::LocalRef,
    name: &str,
    olds: &mut BTreeMap<String, u32>,
) {
    struct R<'a> {
        local: crate::ir::LocalRef,
        name: &'a str,
        olds: &'a mut BTreeMap<String, u32>,
    }
    impl R<'_> {
        fn var(&mut self, v: &mut Var) {
            if v.slot.is_none() && v.local == Some(self.local) && v.name != self.name {
                *self.olds.entry(std::mem::take(&mut v.name)).or_default() += 1;
                v.name = self.name.to_string();
            }
        }
    }
    impl MutVisitor for R<'_> {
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
    let mut r = R { local, name, olds };
    for s in stmts.iter_mut() {
        r.visit_statement(s);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn var(name: &str, slot: Option<SlotRef>) -> Expression {
        Expression::Value(Value::Binding(Binding::Variable(Var::with_slot(
            name, slot,
        ))))
    }

    fn ctx() -> ClosureContext {
        // 1 holds the slot, 2 reads it, 3 is 2's sibling.
        let mut ctx = ClosureContext::default();
        ctx.parent_function.insert(2, 1);
        ctx.parent_function.insert(3, 1);
        ctx
    }

    #[test]
    fn a_slot_is_renamed_in_every_body_and_a_local_of_its_old_name_stays() {
        let s = SlotRef { owner: 1, slot: 0 };
        let mut all_ir = BTreeMap::new();
        all_ir.insert(1, vec![Statement::Expr(var("closure_0", Some(s)))]);
        let local = Expression::Value(Value::Binding(Binding::Variable(Var::with_local(
            "closure_0",
            crate::ir::LocalRef {
                function: 2,
                reg: 4,
            },
        ))));
        all_ir.insert(
            2,
            vec![
                Statement::Expr(var("closure_0", Some(s))),
                Statement::Expr(local.clone()),
            ],
        );
        let mut ctx = ctx();
        let done = rename_slots(
            &mut all_ir,
            &mut ctx,
            &[(s, "items".into())],
            &BTreeMap::new(),
        );
        assert_eq!(done.slots, vec![s]);
        assert_eq!(done.refs, 2);
        assert_eq!(all_ir[&1], vec![Statement::Expr(var("items", Some(s)))]);
        assert_eq!(all_ir[&2][1], Statement::Expr(local));
    }

    #[test]
    fn a_name_another_variable_holds_where_the_slot_is_seen_is_refused() {
        let s = SlotRef { owner: 1, slot: 0 };
        let t = SlotRef { owner: 1, slot: 1 };
        let mut all_ir = BTreeMap::new();
        all_ir.insert(1, vec![Statement::Expr(var("closure_0", Some(s)))]);
        all_ir.insert(
            2,
            vec![
                Statement::Expr(var("closure_0", Some(s))),
                Statement::Expr(var("items", Some(t))),
            ],
        );
        let mut ctx = ctx();
        let done = rename_slots(
            &mut all_ir,
            &mut ctx,
            &[(s, "items".into())],
            &BTreeMap::new(),
        );
        assert_eq!(done.refused, vec![(s, 2)]);
        assert_eq!(all_ir[&1], vec![Statement::Expr(var("closure_0", Some(s)))]);
        // A parameter of a reader holds it too.
        let params = BTreeMap::from([(2, vec![Some("value".to_string())])]);
        let done = rename_slots(&mut all_ir, &mut ctx, &[(s, "value".into())], &params);
        assert_eq!(done.refused, vec![(s, 2)]);
    }

    // The owner's parameter of the name is an alias only when the slot copies it.
    #[test]
    fn the_owners_parameter_is_an_alias_only_when_the_slot_copies_it() {
        let s = SlotRef { owner: 1, slot: 0 };
        let store = |value: Expression| Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(Var::with_slot("closure_0", Some(s)))),
            value,
        };
        let params = BTreeMap::from([(1, vec![Some("load".to_string())])]);
        let member = Expression::member(Expression::Value(Value::Parameter(0)), "load");
        let mut all_ir = BTreeMap::from([(1, vec![store(member)])]);
        let mut ctx = ctx();
        ctx.params_settled = true;
        let done = rename_slots(&mut all_ir, &mut ctx, &[(s, "load".into())], &params);
        assert_eq!(done.refused, vec![(s, 1)]);
        let mut all_ir = BTreeMap::from([(1, vec![store(Expression::Value(Value::Parameter(0)))])]);
        let done = rename_slots(&mut all_ir, &mut ctx, &[(s, "load".into())], &params);
        assert_eq!(done.slots, vec![s]);
    }

    // So is the owner's local: `closure_0 = arg0` beside a local
    // `instrumentPageLoad = arg0.instrumentPageLoad` cannot take its name.
    #[test]
    fn the_owners_local_is_an_alias_only_when_the_slot_copies_it() {
        let s = SlotRef { owner: 1, slot: 0 };
        let l = crate::ir::LocalRef {
            function: 1,
            reg: 3,
        };
        let local = || {
            Expression::Value(Value::Binding(Binding::Variable(Var::with_local(
                "load", l,
            ))))
        };
        let store = |value: Expression| Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(Var::with_slot("closure_0", Some(s)))),
            value,
        };
        let body = |value: Expression| vec![store(value), Statement::Expr(local())];
        let mut ctx = ctx();
        let mut all_ir = BTreeMap::from([(1, body(Expression::Value(Value::Parameter(0))))]);
        let done = rename_slots(
            &mut all_ir,
            &mut ctx,
            &[(s, "load".into())],
            &BTreeMap::new(),
        );
        assert_eq!(done.refused, vec![(s, 1)]);
        let mut all_ir = BTreeMap::from([(1, body(local()))]);
        let done = rename_slots(
            &mut all_ir,
            &mut ctx,
            &[(s, "load".into())],
            &BTreeMap::new(),
        );
        assert_eq!(done.slots, vec![s]);
    }

    // A copy only under an `if` leaves the slot undefined where the local is
    // not (Reanimated's `withSequence`), and a local written again parts from
    // the copy: neither prints as one variable with the slot.
    #[test]
    fn a_conditional_or_stale_copy_is_no_alias() {
        let s = SlotRef { owner: 1, slot: 0 };
        let l = crate::ir::LocalRef {
            function: 1,
            reg: 3,
        };
        let local = || {
            Expression::Value(Value::Binding(Binding::Variable(Var::with_local(
                "load", l,
            ))))
        };
        let store = || Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(Var::with_slot("closure_0", Some(s)))),
            value: local(),
        };
        let write_local = || Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(Var::with_local("load", l))),
            value: Expression::Value(Value::Parameter(0)),
        };
        let mut ctx = ctx();
        let conditional = vec![
            Statement::If {
                condition: Expression::Value(Value::Parameter(1)),
                then_body: vec![store()],
                else_body: vec![],
            },
            Statement::Expr(local()),
        ];
        let stale = vec![
            write_local(),
            store(),
            write_local(),
            Statement::Expr(local()),
        ];
        for body in [conditional, stale] {
            let mut all_ir = BTreeMap::from([(1, body)]);
            let done = rename_slots(
                &mut all_ir,
                &mut ctx,
                &[(s, "load".into())],
                &BTreeMap::new(),
            );
            assert_eq!(done.refused, vec![(s, 1)]);
        }
    }

    #[test]
    fn a_name_that_would_shadow_an_enclosing_slot_is_refused() {
        // 0 holds `t`, which 2 (under 1) reads as `items`; 1's slot cannot take it.
        let s = SlotRef { owner: 1, slot: 0 };
        let t = SlotRef { owner: 0, slot: 0 };
        let mut all_ir = BTreeMap::new();
        all_ir.insert(0, vec![Statement::Expr(var("items", Some(t)))]);
        all_ir.insert(1, vec![Statement::Expr(var("closure_0", Some(s)))]);
        all_ir.insert(3, vec![Statement::Expr(var("items", Some(t)))]);
        let mut ctx = ctx();
        ctx.parent_function.insert(1, 0);
        let done = rename_slots(
            &mut all_ir,
            &mut ctx,
            &[(s, "items".into())],
            &BTreeMap::new(),
        );
        assert_eq!(done.refused, vec![(s, 3)]);
    }
}
