// The variable names each function's nested functions read or write.
//
// After closure resolution a captured slot is a plain name in every body that
// touches it, so a pass looking at one body alone sees a store nobody reads
// and drops it. The map answers, for a function, which names its descendants
// still need bound.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use rayon::prelude::*;

use crate::ir::{AssignTarget, Binding, Expression, SlotRef, Statement, Value, Visitor};

pub fn names_used_by_descendants(
    all_ir: &BTreeMap<u32, Vec<Statement>>,
    parent_of: &BTreeMap<u32, u32>,
) -> BTreeMap<u32, HashSet<String>> {
    let mut out: BTreeMap<u32, HashSet<String>> = BTreeMap::new();
    let refs_of = |stmts: &[Statement]| {
        let mut refs: HashSet<String> = HashSet::new();
        let mut r = Refs(&mut refs);
        for s in stmts {
            r.visit_statement(s);
        }
        refs
    };
    let refs: Vec<(u32, HashSet<String>)> = all_ir
        .par_iter()
        .map(|(&fid, stmts)| (fid, refs_of(stmts)))
        .collect();
    for (fid, refs) in refs {
        if refs.is_empty() {
            continue;
        }
        let mut cur = fid;
        let mut hops = 0;
        while let Some(&parent) = parent_of.get(&cur) {
            if parent == cur || hops > 64 {
                break;
            }
            out.entry(parent).or_default().extend(refs.iter().cloned());
            cur = parent;
            hops += 1;
        }
    }
    keep_shared_creation_slots(all_ir, parent_of, &mut out);
    out
}

// One compiled function created on several environments of its creator:
// hermesc inlined a factory more than once, and each inlined copy built its
// own scope (`_interopRequireWildcard`'s `forEach` callback, once per import).
// The body was named against one of those scopes, so it reads that scope's
// slot names only, and the other copies' stores into the same slot of their
// own scope looked unread: dropped, the copy the render makes for each scope
// (`shared_bodies`) read a slot nothing wrote (`obj192_2`). A slot of the
// creator with the index of one such read stays bound, whichever scope owns it.
fn keep_shared_creation_slots(
    all_ir: &BTreeMap<u32, Vec<Statement>>,
    parent_of: &BTreeMap<u32, u32>,
    out: &mut BTreeMap<u32, HashSet<String>>,
) {
    use crate::ir::SlotRef;
    use std::collections::BTreeSet;
    let mut children: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for (&c, &p) in parent_of {
        if c != p {
            children.entry(p).or_default().push(c);
        }
    }
    let keep_of = |stmts: &[Statement]| -> Vec<String> {
        let mut created: BTreeMap<u32, usize> = BTreeMap::new();
        {
            struct Ids<'m>(&'m mut BTreeMap<u32, usize>);
            impl<'a> Visitor<'a> for Ids<'_> {
                fn visit_expression(&mut self, e: &'a Expression) {
                    if let Expression::Function { id, .. } = e {
                        *self.0.entry(id.0).or_default() += 1;
                    }
                    self.walk_expression(e);
                }
            }
            let mut ids = Ids(&mut created);
            for s in stmts {
                ids.visit_statement(s);
            }
        }
        let shared: Vec<u32> = created
            .into_iter()
            .filter(|&(_, n)| n > 1)
            .map(|(f, _)| f)
            .collect();
        if shared.is_empty() {
            return Vec::new();
        }
        // The creator's own stamped names, by slot index.
        let mut mine: BTreeMap<u32, BTreeSet<(u32, String)>> = BTreeMap::new();
        for (name, slot) in crate::analysis::closure::stamps::var_refs(stmts) {
            if let Some(SlotRef { owner, slot }) = slot {
                mine.entry(slot)
                    .or_default()
                    .insert((owner, name.to_string()));
            }
        }
        let owners: HashSet<u32> = mine.values().flatten().map(|(o, _)| *o).collect();
        let mut keep = Vec::new();
        for f in shared {
            let mut stack = vec![f];
            let mut seen = HashSet::new();
            while let Some(g) = stack.pop() {
                if !seen.insert(g) {
                    continue;
                }
                if let Some(body) = all_ir.get(&g) {
                    for (_, slot) in crate::analysis::closure::stamps::var_refs(body) {
                        let Some(SlotRef { owner, slot }) = slot else {
                            continue;
                        };
                        if !owners.contains(&owner) {
                            continue;
                        }
                        if let Some(names) = mine.get(&slot) {
                            keep.extend(names.iter().map(|(_, n)| n.clone()));
                        }
                    }
                }
                stack.extend(children.get(&g).into_iter().flatten().copied());
            }
        }
        keep
    };
    let kept: Vec<(u32, Vec<String>)> = all_ir
        .par_iter()
        .map(|(&creator, stmts)| (creator, keep_of(stmts)))
        .collect();
    for (creator, keep) in kept {
        if !keep.is_empty() {
            out.entry(creator).or_default().extend(keep);
        }
    }
}

// Each name `body` uses, with the slot it stands for there: `None` when some
// reference is a register's or two references are two slots'.
pub fn one_slot_names(body: &[Statement]) -> HashMap<String, Option<SlotRef>> {
    let mut out: HashMap<String, Option<SlotRef>> = HashMap::new();
    for (name, slot) in crate::analysis::closure::stamps::var_refs(body) {
        out.entry(name.to_string())
            .and_modify(|s| {
                if *s != slot {
                    *s = None;
                }
            })
            .or_insert(slot);
    }
    out
}

// The names `body` uses for one slot and for a local it stores into that slot, with the
// slot; none that also stands for another slot.
fn stored_under_own_name(body: &[Statement]) -> HashMap<String, Option<SlotRef>> {
    struct Stores(HashMap<String, Option<SlotRef>>);
    impl<'a> Visitor<'a> for Stores {
        fn visit_statement(&mut self, s: &'a Statement) {
            if let Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(t)),
                value: Expression::Value(Value::Binding(Binding::Variable(v))),
            } = s
            {
                if t.name == v.name && t.slot.is_some() && v.slot.is_none() {
                    self.0.insert(t.name.clone(), t.slot);
                }
            }
            self.walk_statement(s);
        }
    }
    let mut stores = Stores(HashMap::new());
    for s in body {
        stores.visit_statement(s);
    }
    let mut out = stores.0;
    if !out.is_empty() {
        for (name, slot) in crate::analysis::closure::stamps::var_refs(body) {
            if slot.is_some() && out.get(name).is_some_and(|s| *s != slot) {
                out.remove(name);
            }
        }
    }
    out
}

// `names_used_by_descendants` over the context's tree, plus the slots a shared
// function's family reads in each of its creators (`keep_shared_family_slots`).
pub fn names_used_by_descendants_in(
    all_ir: &BTreeMap<u32, Vec<Statement>>,
    ctx: Option<&crate::analysis::ClosureContext>,
) -> BTreeMap<u32, HashSet<String>> {
    let empty = BTreeMap::new();
    let mut out =
        names_used_by_descendants(all_ir, ctx.map(|c| &c.parent_function).unwrap_or(&empty));
    if let Some(ctx) = ctx {
        // A block environment can hang off a scope above the function that
        // builds it (a generator body's own scope, made on the scope its
        // wrapper was created in), and the walk up the parents then passes
        // that function by. It writes those slots all the same: a slot of the
        // block another body reads stays bound in its builder. Not where the
        // builder spells another variable the same: a name can't say which of
        // the two is read, and a dead store of the other one would then print
        // over the slot (React DOM's `str3 = "selector.role"`). A local the builder
        // stores into the slot under its own name (`x = x`, a parameter's default
        // computed and then captured) is no other variable: the two print as one.
        let mut spelled: HashMap<u32, HashMap<String, Option<SlotRef>>> = HashMap::new();
        // Each body's references to a block's slots, built by another function.
        let in_blocks: Vec<Vec<(u32, &str, Option<SlotRef>)>> = all_ir
            .par_iter()
            .map(|(&fid, body)| {
                crate::analysis::closure::stamps::var_refs(body)
                    .into_iter()
                    .filter_map(|(name, slot)| {
                        let owner = slot?.owner;
                        let builder = ctx.scope_function(owner);
                        (builder != owner && builder != fid).then_some((builder, name, slot))
                    })
                    .collect()
            })
            .collect();
        for (builder, name, slot) in in_blocks.into_iter().flatten() {
            let one = spelled.entry(builder).or_insert_with(|| {
                all_ir.get(&builder).map_or_else(HashMap::new, |b| {
                    let mut one = one_slot_names(b);
                    one.extend(stored_under_own_name(b));
                    one
                })
            });
            if one.get(name).is_none_or(|s| *s == slot) {
                out.entry(builder).or_default().insert(name.to_string());
            }
        }
        keep_shared_family_slots(all_ir, ctx, &mut out);
        // An enclosing function's variable is read by others: a function that
        // sets it once and reads it too (`if (n < 0) n = now()`) had the store
        // dropped as a temporary folded into its reads.
        let outer: Vec<(u32, Vec<String>)> = all_ir
            .par_iter()
            .map(|(&fid, body)| {
                let names = one_slot_names(body)
                    .into_iter()
                    .filter(|(_, slot)| {
                        slot.is_some_and(|slot| {
                            let home = ctx.scope_function(slot.owner);
                            home != fid && all_ir.contains_key(&home)
                        })
                    })
                    .map(|(name, _)| name)
                    .collect();
                (fid, names)
            })
            .collect();
        for (fid, names) in outer {
            if !names.is_empty() {
                out.entry(fid).or_default().extend(names);
            }
        }
    }
    out
}

// One compiled function created by several creators, each on its own scope
// (S3.3): the family (the function and what it creates) reads a slot index
// of "its creation scope", stamped with whichever creation scope the naming
// reached from that member. A creator whose scope no member's stamp names
// still fills the slot for its copy (`shared_bodies`), so its store looked
// unread and was dropped: the stall timer's `obj2 = obj` in `start` (the
// timer stamped with the retry arrow's copy of `start`), and the copy then
// cancelled an undeclared `obj2`. Each creator keeps its names for the slot
// indices the family reads in any creation scope.
fn keep_shared_family_slots(
    all_ir: &BTreeMap<u32, Vec<Statement>>,
    ctx: &crate::analysis::ClosureContext,
    out: &mut BTreeMap<u32, HashSet<String>>,
) {
    use crate::ir::SlotRef;
    use std::collections::BTreeSet;
    for &f in ctx.shared_creations.keys() {
        // The scopes a copy reads by the function that names them: a creator,
        // or for a scope further out the function it belongs to as well.
        let mut by_creator: BTreeMap<u32, BTreeMap<u32, u32>> = BTreeMap::new();
        let mut scopes: BTreeMap<u32, u32> = BTreeMap::new();
        for (g, tiers) in ctx.shared_tiers(f) {
            for (tier, id) in tiers {
                scopes.insert(id, tier);
                by_creator.entry(g).or_default().insert(id, tier);
                if tier > 0 {
                    let around = ctx.scope_function(id);
                    by_creator.entry(around).or_default().insert(id, tier);
                }
            }
        }
        if scopes.is_empty() {
            continue;
        }
        let mut read: BTreeSet<(u32, u32)> = BTreeSet::new();
        // Those read in a scope the reader does not make itself.
        let mut captured: BTreeSet<(u32, u32)> = BTreeSet::new();
        let mut stack = vec![f];
        let mut seen: HashSet<u32> = HashSet::new();
        while let Some(m) = stack.pop() {
            if !seen.insert(m) {
                continue;
            }
            let Some(body) = all_ir.get(&m) else {
                continue;
            };
            for (_, slot) in crate::analysis::closure::stamps::var_refs(body) {
                if let Some(SlotRef { owner, slot }) = slot {
                    if let Some(&tier) = scopes.get(&owner) {
                        read.insert((tier, slot));
                        if ctx.scope_function(owner) != m {
                            captured.insert((tier, slot));
                        }
                    }
                }
            }
            struct Ids<'m>(&'m mut Vec<u32>);
            impl<'a> Visitor<'a> for Ids<'_> {
                fn visit_expression(&mut self, e: &'a Expression) {
                    if let Expression::Function { id, .. } = e {
                        self.0.push(id.0);
                    }
                    self.walk_expression(e);
                }
            }
            let mut ids = Ids(&mut stack);
            for s in body {
                ids.visit_statement(s);
            }
        }
        if read.is_empty() {
            continue;
        }
        for (g, owners) in by_creator {
            // A creator in the family (a function that creates itself) reads
            // its own scope's slots in its own body: no evidence that a copy
            // needs them. A block it builds for the copy it creates is filled
            // for that copy (ts-pattern's `optional`, from the inlined
            // `arrayChainable(obj)`), where the family reads the slot captured.
            let family = seen.contains(&g);
            let filled = |id: u32| !family || ctx.is_block_scope(id) && ctx.scope_function(id) == g;
            let read = if family { &captured } else { &read };
            let Some(body) = all_ir.get(&g) else {
                continue;
            };
            let keep: Vec<String> = crate::analysis::closure::stamps::var_refs(body)
                .into_iter()
                .filter_map(|(name, slot)| {
                    let s = slot?;
                    let tier = *owners.get(&s.owner).filter(|_| filled(s.owner))?;
                    read.contains(&(tier, s.slot)).then(|| name.to_string())
                })
                .collect();
            if !keep.is_empty() {
                log::trace!(target: "slots", "shared F{f}: F{g} keeps {keep:?} (slots {read:?})");
                out.entry(g).or_default().extend(keep);
            }
        }
    }
}

// The names each function's nested functions use for a variable of an
// enclosing scope, the subset of `names_used_by_descendants` a declaration
// must not shadow: a name stamped with a slot owned above the function, or an
// unstamped name with no identity the nested function reads but never assigns.
// A reference carrying a register, parameter or made identity is a local of
// the body holding it, never a capture (IDENTITY_PLAN.md A3 step 2b): a
// capture is always an environment slot. A name a nested
// function assigns unstamped is its own local (`const self = this` in a
// callback), and counting it kept superagent's `Request` constructor from
// declaring its own `self`, which then wrote the module's `root` slot.
pub fn outer_names_used_by_descendants(
    all_ir: &BTreeMap<u32, Vec<Statement>>,
    parent_of: &BTreeMap<u32, u32>,
    scope_function: impl Fn(u32) -> u32,
    where_made: bool,
) -> BTreeMap<u32, HashSet<String>> {
    let mut out: BTreeMap<u32, HashSet<String>> = BTreeMap::new();
    // With `where_made`: a function prints where it is created, which can be deeper than the scope
    // it closes over (hermesc hangs one that needs nothing nearer on an outer
    // environment): what is around it there can hide a name from it too.
    let mut made_in: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for (&fid, stmts) in all_ir.iter().filter(|_| where_made) {
        let mut made = Made(&mut made_in, fid);
        for s in stmts {
            made.visit_statement(s);
        }
    }
    for (fid, uses) in uses_of_all(all_ir) {
        // (name, the function owning the slot it is stamped with)
        let stamped: Vec<(String, u32)> = uses
            .stamped
            .into_iter()
            .map(|(n, owner)| (n, scope_function(owner)))
            .collect();
        let free: Vec<String> = uses
            .unstamped_reads
            .iter()
            .filter(|n| !uses.unstamped_writes.contains(*n))
            .cloned()
            .collect();
        if stamped.is_empty() && free.is_empty() {
            continue;
        }
        // A closure created on a block's environment has the block as its
        // parent, and the walk stopped there.
        let around = |f: u32| {
            let parent = parent_of.get(&f).map(|&p| scope_function(p));
            let made = made_in.get(&f).into_iter().flatten().copied();
            parent.into_iter().chain(made)
        };
        let mut seen = BTreeSet::from([fid]);
        let mut work: Vec<u32> = around(fid).collect();
        while let Some(parent) = work.pop() {
            if !seen.insert(parent) {
                continue;
            }
            let set = out.entry(parent).or_default();
            set.extend(free.iter().cloned());
            // A slot of `parent` itself, or of a function below it, is not an
            // enclosing variable for `parent`.
            set.extend(
                stamped
                    .iter()
                    .filter(|(_, owner)| *owner != parent && !is_below(*owner, parent, parent_of))
                    .map(|(n, _)| n.clone()),
            );
            work.extend(around(parent));
        }
    }
    out
}

// The names each function's nested functions read for a variable that may be its
// own: a slot's, whoever owns it, or one with no identity the nested function
// never assigns. Reads only, unlike `names_used_by_descendants`, and none a
// register, parameter or made identity marks as the nested function's local.
pub fn outer_names_read_below(
    all_ir: &BTreeMap<u32, Vec<Statement>>,
    parent_of: &BTreeMap<u32, u32>,
    scope_function: impl Fn(u32) -> u32,
) -> BTreeMap<u32, HashSet<String>> {
    let mut out: BTreeMap<u32, HashSet<String>> = BTreeMap::new();
    for (fid, uses) in uses_of_all(all_ir) {
        let mut names = uses.stamped_reads;
        names.extend(
            (uses.unstamped_reads.into_iter()).filter(|n| !uses.unstamped_writes.contains(n)),
        );
        if names.is_empty() {
            continue;
        }
        let mut cur = fid;
        let mut hops = 0;
        // A closure created on a block's environment has the block as its parent.
        while let Some(parent) = parent_of.get(&cur).map(|&p| scope_function(p)) {
            if parent == cur || hops > 64 {
                break;
            }
            out.entry(parent).or_default().extend(names.iter().cloned());
            cur = parent;
            hops += 1;
        }
    }
    out
}

// `f` is nested, at any depth, inside `ancestor`.
fn is_below(f: u32, ancestor: u32, parent_of: &BTreeMap<u32, u32>) -> bool {
    let mut cur = f;
    let mut hops = 0;
    while let Some(&p) = parent_of.get(&cur) {
        if p == ancestor {
            return true;
        }
        if p == cur || hops > 64 {
            return false;
        }
        cur = p;
        hops += 1;
    }
    false
}

// Function -> the functions whose bodies create it.
struct Made<'a>(&'a mut BTreeMap<u32, Vec<u32>>, u32);

impl<'b> Visitor<'b> for Made<'_> {
    fn visit_expression(&mut self, e: &'b Expression) {
        if let Expression::Function { id, .. } = e {
            self.0.entry(id.0).or_default().push(self.1);
        }
        self.walk_expression(e);
    }
}

#[derive(Default)]
struct Uses {
    stamped: HashSet<(String, u32)>,
    stamped_reads: HashSet<String>,
    unstamped_reads: HashSet<String>,
    unstamped_writes: HashSet<String>,
}

// Each function's uses, in the order of the functions.
fn uses_of_all(all_ir: &BTreeMap<u32, Vec<Statement>>) -> Vec<(u32, Uses)> {
    all_ir
        .par_iter()
        .map(|(&fid, stmts)| {
            let mut uses = Uses::default();
            for s in stmts {
                uses.visit_statement(s);
            }
            (fid, uses)
        })
        .collect()
}

impl Uses {
    fn note(&mut self, v: &crate::ir::Var, write: bool) {
        match v.slot {
            Some(s) => {
                self.stamped.insert((v.name.clone(), s.owner));
                if !write {
                    self.stamped_reads.insert(v.name.clone());
                }
            }
            None if write => {
                self.unstamped_writes.insert(v.name.clone());
            }
            None if v.local.is_some() => {}
            None => {
                self.unstamped_reads.insert(v.name.clone());
            }
        }
    }
}

impl<'b> Visitor<'b> for Uses {
    fn visit_assign_target(&mut self, t: &'b AssignTarget) {
        if let AssignTarget::Binding(Binding::Variable(n)) = t {
            self.note(n, true);
        }
        self.walk_assign_target(t);
    }
    fn visit_expression(&mut self, e: &'b Expression) {
        if let Expression::Value(Value::Binding(Binding::Variable(n))) = e {
            self.note(n, false);
        }
        self.walk_expression(e);
    }
    fn visit_statement(&mut self, s: &'b Statement) {
        if let Statement::Let { name, .. } = s {
            self.note(name, true);
        }
        self.walk_statement(s);
    }
}

struct Refs<'a>(&'a mut HashSet<String>);

impl<'b> Visitor<'b> for Refs<'_> {
    fn visit_assign_target(&mut self, t: &'b AssignTarget) {
        if let AssignTarget::Binding(Binding::Variable(n)) = t {
            self.0.insert(n.name.clone());
        }
        self.walk_assign_target(t);
    }
    fn visit_expression(&mut self, e: &'b Expression) {
        if let Expression::Value(Value::Binding(Binding::Variable(n))) = e {
            self.0.insert(n.name.clone());
        }
        self.walk_expression(e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_nested_functions_own_local_is_not_an_outer_name() {
        let var = |n: &str, slot: Option<(u32, u32)>| crate::ir::Var {
            name: n.into(),
            slot: slot.map(|(owner, slot)| crate::ir::SlotRef { owner, slot }),
            local: None,
        };
        let read = |v: crate::ir::Var| {
            Statement::Expr(Expression::Value(Value::Binding(Binding::Variable(v))))
        };
        let mut all_ir = BTreeMap::new();
        all_ir.insert(1, vec![]);
        all_ir.insert(2, vec![]);
        all_ir.insert(
            3,
            vec![
                // its own `self = this`
                Statement::Assign {
                    target: AssignTarget::Binding(Binding::Variable(var("self", None))),
                    value: Expression::Value(Value::This),
                },
                read(var("self", None)),
                // a slot of the module, function 1
                read(var("root", Some((1, 3)))),
                // a slot of its parent, function 2
                read(var("req", Some((2, 0)))),
                // a free read of something above
                read(var("config", None)),
            ],
        );
        let mut parent_of = BTreeMap::new();
        parent_of.insert(2, 1);
        parent_of.insert(3, 2);
        let outer = outer_names_used_by_descendants(&all_ir, &parent_of, |s| s, false);
        let two = &outer[&2];
        assert!(!two.contains("self"));
        assert!(two.contains("root"));
        assert!(
            !two.contains("req"),
            "function 2's own slot is not outer to it"
        );
        assert!(two.contains("config"));
        assert!(!outer[&1].contains("root"), "function 1's own slot");
    }

    // Function 2 sets function 1's `num2`: the store outlives 2's own reads.
    #[test]
    fn an_outer_variable_a_function_sets_stays() {
        let set = |owner| {
            vec![Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(crate::ir::Var {
                    name: "num2".into(),
                    slot: Some(crate::ir::SlotRef { owner, slot: 3 }),
                    local: None,
                })),
                value: Expression::Value(Value::This),
            }]
        };
        let mut all_ir = BTreeMap::new();
        all_ir.insert(1, vec![]);
        all_ir.insert(2, set(1));
        all_ir.insert(4, set(4));
        let ctx = crate::analysis::ClosureContext::default();
        let keep = names_used_by_descendants_in(&all_ir, Some(&ctx));
        assert!(keep[&2].contains("num2"));
        assert!(keep.get(&4).is_none_or(|k| !k.contains("num2")), "its own");
    }

    #[test]
    fn a_name_read_by_a_grandchild_reaches_both_ancestors() {
        let mut all_ir = BTreeMap::new();
        all_ir.insert(1, vec![]);
        all_ir.insert(2, vec![]);
        all_ir.insert(
            3,
            vec![Statement::Expr(Expression::Value(Value::Binding(
                Binding::Variable("set".into()),
            )))],
        );
        let mut parent_of = BTreeMap::new();
        parent_of.insert(2, 1);
        parent_of.insert(3, 2);
        let used = names_used_by_descendants(&all_ir, &parent_of);
        assert!(used[&1].contains("set"));
        assert!(used[&2].contains("set"));
        assert!(!used.contains_key(&3));
    }
}

#[cfg(test)]
mod identity_tests {
    use super::*;
    use crate::ir::{LocalRef, Var};

    // A nested function's read of its own register is not a read of an
    // enclosing variable, whatever its spelling (A3 step 2b); one with no
    // identity still is.
    #[test]
    fn a_nested_functions_register_is_not_an_outer_name() {
        let read =
            |v: Var| Statement::Expr(Expression::Value(Value::Binding(Binding::Variable(v))));
        let mut all_ir = BTreeMap::new();
        all_ir.insert(1, vec![]);
        all_ir.insert(
            2,
            vec![
                read(Var::with_local(
                    "x",
                    LocalRef {
                        function: 2,
                        reg: 0,
                    },
                )),
                read("y".into()),
            ],
        );
        let parent_of = BTreeMap::from([(2, 1)]);
        let out = outer_names_used_by_descendants(&all_ir, &parent_of, |f| f, false);
        let names = &out[&1];
        assert!(!names.contains("x"), "{names:?}");
        assert!(names.contains("y"), "{names:?}");
    }

    // F2 creates F3, which hangs on F1's environment: printed inside F2, it
    // still reads F1's `obj`, which a local of F2 must not hide.
    #[test]
    fn a_function_made_deeper_than_its_scope_counts_where_it_is_made() {
        let obj = Var {
            name: "obj".into(),
            slot: Some(SlotRef { owner: 1, slot: 3 }),
            local: None,
        };
        let expr = Statement::Expr;
        let all_ir = BTreeMap::from([
            (1, vec![]),
            (
                2,
                vec![expr(Expression::Function {
                    id: crate::ir::FunctionId(3),
                    name: None,
                    is_arrow: false,
                    is_async: false,
                    is_generator: false,
                    env: None,
                })],
            ),
            (
                3,
                vec![expr(Expression::Value(Value::Binding(Binding::Variable(
                    obj,
                ))))],
            ),
        ]);
        let parent_of = BTreeMap::from([(2, 1), (3, 1)]);
        let out = outer_names_used_by_descendants(&all_ir, &parent_of, |f| f, true);
        assert!(out[&2].contains("obj"), "{out:?}");
    }

    // F1 creates F2, which creates F3. What F3 reads for an outer variable may be
    // F1's or F2's; its own locals, and names it only writes, are neither's.
    #[test]
    fn names_read_below_leave_out_a_nested_functions_locals() {
        use crate::ir::{LocalRef, SlotRef, Var};
        let var = |n: &str, slot: Option<SlotRef>, local: Option<LocalRef>| Var {
            name: n.into(),
            slot,
            local,
        };
        let read =
            |v: Var| Statement::Expr(Expression::Value(Value::Binding(Binding::Variable(v))));
        let write = |v: Var| Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(v)),
            value: Expression::Value(Value::This),
        };
        let slot = Some(SlotRef { owner: 1, slot: 0 });
        let reg = Some(LocalRef {
            function: 3,
            reg: 4,
        });
        let all_ir = BTreeMap::from([(
            3,
            vec![
                read(var("captured", slot, None)),
                read(var("plain", None, None)),
                read(var("local", None, reg)),
                write(var("own", None, None)),
                read(var("own", None, None)),
                write(var("stored", slot, None)),
            ],
        )]);
        // F3 was created on a block (9) of F2.
        let parent_of = BTreeMap::from([(3, 9), (2, 1)]);
        let out = outer_names_read_below(&all_ir, &parent_of, |s| if s == 9 { 2 } else { s });
        let want: HashSet<String> = ["captured", "plain"].map(String::from).into();
        assert_eq!(out, BTreeMap::from([(1, want.clone()), (2, want)]));
    }
}
