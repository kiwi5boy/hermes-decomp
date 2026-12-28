// Ancestor inherit and capture sync by identity (IDENTITY_PLAN.md A3 step 5a,
// K4.5.3 and K4.5.4).
//
// Both passes matched a capture to its slot through the bake record
// (`baked_captures`) and renamed it by spelling, body by body: the reader took
// the ancestor's name, then the owner was made to follow, then the readers
// were synced to the owner. Each step could reach some bodies and not others.
// With every reference stamped, a slot's references are known outright, so
// both are one decision per slot, applied by `rename_slots` in every body at
// once:
//
// - inherit: a slot that every body still calls by a placeholder takes the
//   name the context has for it, when that is a real name;
// - sync: a slot called by more than one name takes the owner's real name,
//   else the real name most of its references use, else the owner's
//   placeholder (a reader's `closure_1_40` is the owner's `closure_40`).
//
// A name another variable holds where the slot is seen is refused, and the
// slot keeps its names.

use crate::analysis::closure::rename::rename_slots;
use crate::analysis::ClosureContext;
use crate::ir::{Identity, SlotRef, Statement};
use std::collections::{BTreeMap, HashMap};

// A name that says nothing about the slot: a placeholder, or the type or
// constant fallback a naming pass gives an unnamed slot.
fn is_placeholder(name: &str) -> bool {
    crate::ir::placeholder::is_slot_placeholder(name)
        || crate::ir::placeholder::has_prefix(name)
        || matches!(
            name.trim_end_matches(|c: char| c.is_ascii_digit()),
            "_null" | "_undefined" | "_true" | "_false"
        )
}

// Each slot's spellings: across all bodies, and in the body that holds it.
struct Spellings {
    all: BTreeMap<SlotRef, BTreeMap<String, u32>>,
    home: HashMap<SlotRef, BTreeMap<String, u32>>,
    read_elsewhere: HashMap<SlotRef, bool>,
    // The bodies that name it.
    bodies: HashMap<SlotRef, std::collections::BTreeSet<u32>>,
}

fn spellings(all_ir: &BTreeMap<u32, Vec<Statement>>, ctx: &ClosureContext) -> Spellings {
    let mut out = Spellings {
        all: BTreeMap::new(),
        home: HashMap::new(),
        read_elsewhere: HashMap::new(),
        bodies: HashMap::new(),
    };
    use rayon::prelude::*;
    // How often each body gives each slot each name.
    type Counts<'a> = HashMap<(SlotRef, &'a str), u32>;
    let counts: Vec<(u32, Counts)> = all_ir
        .par_iter()
        .map(|(&fid, stmts)| {
            let mut n = HashMap::new();
            for (name, slot) in crate::analysis::closure::stamps::var_refs(stmts) {
                if let Some(slot) = slot {
                    *n.entry((slot, name)).or_default() += 1;
                }
            }
            (fid, n)
        })
        .collect();
    for (fid, counts) in counts {
        for ((s, n), count) in counts {
            out.bodies.entry(s).or_default().insert(fid);
            *out.all
                .entry(s)
                .or_default()
                .entry(n.to_string())
                .or_default() += count;
            if ctx.scope_function(s.owner) == fid {
                *out.home
                    .entry(s)
                    .or_default()
                    .entry(n.to_string())
                    .or_default() += count;
            } else {
                out.read_elsewhere.insert(s, true);
            }
        }
    }
    out
}

// The names used in the bodies that say `slot`, and in every function between
// them and its owner.
fn names_on_the_way(
    all_ir: &BTreeMap<u32, Vec<Statement>>,
    ctx: &ClosureContext,
    sp: &Spellings,
    slot: SlotRef,
) -> std::collections::HashSet<String> {
    let home = ctx.scope_function(slot.owner);
    let mut on_the_way = std::collections::BTreeSet::from([home]);
    for &body in sp.bodies.get(&slot).into_iter().flatten() {
        let mut at = Some(body);
        while let Some(f) = at.filter(|f| on_the_way.insert(*f)) {
            at = ctx.parent_function.get(&f).copied();
        }
    }
    crate::analysis::closure::rename::names_in_bodies(all_ir, on_the_way.iter())
}

fn most_used_real(names: &BTreeMap<String, u32>) -> Option<&String> {
    names
        .iter()
        .filter(|(n, _)| !is_placeholder(n))
        .max_by(|a, b| a.1.cmp(b.1).then_with(|| b.0.cmp(a.0)))
        .map(|(n, _)| n)
}

fn most_used(names: &BTreeMap<String, u32>) -> Option<&String> {
    names
        .iter()
        .max_by(|a, b| a.1.cmp(b.1).then_with(|| b.0.cmp(a.0)))
        .map(|(n, _)| n)
}

// A slot every body calls by a placeholder, read from a body other than its
// owner's, takes the context's name for it when that is a real name.
pub fn inherit_slot_names(
    all_ir: &mut BTreeMap<u32, Vec<Statement>>,
    ctx: &mut ClosureContext,
    params: &BTreeMap<u32, Vec<Option<String>>>,
) -> usize {
    let sp = spellings(all_ir, ctx);
    let mut renames: Vec<(SlotRef, String)> = Vec::new();
    for (slot, names) in &sp.all {
        if !sp.read_elsewhere.contains_key(slot) || !names.keys().all(|n| is_placeholder(n)) {
            continue;
        }
        let name = ctx.own_slot_name(slot.owner, slot.slot);
        if super::ancestor_inherit::is_inheritable(&name)
            && !is_placeholder(&name)
            && !names.contains_key(&name)
        {
            renames.push((*slot, name));
        }
    }
    let done = rename_slots(all_ir, ctx, &renames, params);
    log::debug!(
        target: "slots",
        "inherit by identity: {} slots ({} references), refused {}",
        done.slots.len(),
        done.refs,
        done.refused.len()
    );
    done.refs
}

// A slot called by more than one name takes one: the owner's real name, else
// the real name most of its references use.
pub fn sync_slot_names(
    all_ir: &mut BTreeMap<u32, Vec<Statement>>,
    ctx: &mut ClosureContext,
    params: &BTreeMap<u32, Vec<Option<String>>>,
) -> usize {
    use crate::pipeline::timing;
    let tt = timing::start("W11c/ spellings");
    let sp = spellings(all_ir, ctx);
    tt.end();
    let mut renames: Vec<(SlotRef, String)> = Vec::new();
    for (slot, names) in &sp.all {
        if names.len() < 2 {
            continue;
        }
        let home = sp.home.get(slot);
        let chosen = home
            .and_then(most_used_real)
            .or_else(|| most_used_real(names))
            .or_else(|| home.and_then(most_used))
            .cloned()
            .or_else(|| {
                // The owner never says it, and each body has the placeholder
                // of its own depth: a store to `closure_1_0`, and a read three
                // functions further in of `closure_4_0`, which nothing sets
                // (tslib's `__generator` in Equinox 1985).
                let mut taken = names_on_the_way(all_ir, ctx, &sp, *slot);
                let base = format!("closure_{}", slot.slot);
                Some(super::closure_definitions::make_unique_name(
                    &base, &mut taken,
                ))
            });
        if let Some(n) = chosen {
            renames.push((*slot, n));
        }
    }
    let tt = timing::start("W11c/ rename slots");
    crate::analysis::closure::rename::take_times();
    let mut done = rename_slots(all_ir, ctx, &renames, params);
    tt.end();
    let [build, taken, walk, other, declared, shadow] =
        crate::analysis::closure::rename::take_times();
    timing::record("W11c/ rename slots: index", build);
    timing::record("W11c/ rename slots: taken_at", taken);
    timing::record("W11c/ rename slots: body walks", walk);
    timing::record("W11c/ rename slots: taken_at other/param", other);
    timing::record("W11c/ rename slots: taken_at declared", declared);
    timing::record("W11c/ rename slots: taken_at shadow", shadow);
    let tt = timing::start("W11c/ move the reader's own variables");
    let mut fresh_walks = 0usize;
    // Refused where the reader's own variable holds the name, and that name is
    // a placeholder: the variable is the one to move, to a fresh name, and the
    // slot takes the name after all. Kept apart, the capture stayed
    // `closure_2_2`, which nothing declares, beside a catch variable that took
    // the owner's placeholder (`setErr` captured, `[err, closure_2] =
    // useState(null)` in the owner).
    let wanted: HashMap<SlotRef, String> = renames.into_iter().collect();
    let mut moved = 0;
    let mut retried = 0;
    let mut kept = 0;
    let mut again = crate::analysis::closure::rename::Renamed::default();
    let mut refused = std::mem::take(&mut done.refused);
    let mut freed: std::collections::BTreeSet<SlotRef> = Default::default();
    // A refusal names one body. The name may be held in several (two callbacks
    // of one hook, each with a catch variable of the setter's name), and each
    // is found only once the one before it is out of the way.
    while !refused.is_empty() {
        let mut retry: Vec<(SlotRef, String)> = Vec::new();
        let mut renamer: Option<crate::analysis::closure::rename::Renamer> = None;
        for (slot, body) in refused {
            let Some(name) = wanted.get(&slot) else {
                continue;
            };
            if !is_placeholder(name) {
                kept += 1;
                continue;
            }
            let others = crate::analysis::closure::rename::others_named(
                all_ir,
                body,
                name,
                Identity::Slot(slot),
            );
            // In the slot's own function, only for a slot of another scope the
            // function builds (an inlined helper's first variable, `closure_0`
            // like the function's own): a local of the name there can be the
            // slot itself.
            let at_home = ctx.scope_function(slot.owner) == body;
            let movable = |o: &Option<Identity>| match o {
                Some(Identity::Slot(t)) => {
                    !at_home || t.owner != slot.owner && ctx.scope_function(t.owner) == body
                }
                Some(Identity::Local(_)) => !at_home,
                None => false,
            };
            // No variable has the name any more: the one that did was itself
            // renamed after this slot was refused. Asked for once more only, as
            // a parameter or a function of the name would refuse it again.
            if others.is_empty() && freed.insert(slot) {
                retry.push((slot, name.clone()));
                continue;
            }
            if others.is_empty() || !others.iter().all(movable) {
                kept += 1;
                continue;
            }
            let mut taken = crate::analysis::closure::rename::names_in_bodies(all_ir, [&body]);
            let mut fresh = super::closure_definitions::make_unique_name(name, &mut taken);
            let r = renamer.get_or_insert_with(|| {
                fresh_walks += 1;
                crate::analysis::closure::rename::Renamer::new(all_ir)
            });
            let before = moved;
            for other in others.into_iter().flatten() {
                match other {
                    Identity::Local(l) => {
                        moved += r.rename_local(all_ir, l, &fresh);
                    }
                    Identity::Slot(t) => {
                        // A function further in can have the fresh name too.
                        for _ in 0..8 {
                            let refs = r
                                .rename_slots(all_ir, ctx, &[(t, fresh.clone())], params)
                                .refs;
                            moved += refs;
                            if refs > 0 {
                                break;
                            }
                            fresh = super::closure_definitions::make_unique_name(name, &mut taken);
                        }
                    }
                }
            }
            // Nothing moved: asking again would be refused the same way.
            if moved == before {
                kept += 1;
                continue;
            }
            retry.push((slot, name.clone()));
        }
        retried += retry.len();
        let round = rename_slots(all_ir, ctx, &retry, params);
        again.refs += round.refs;
        again.slots.extend(round.slots);
        refused = round.refused;
    }
    tt.end();
    log::debug!(
        target: "timing",
        "[timing] W11c: {} renames, {retried} retried, {kept} kept, {fresh_walks} whole-program walks moving the reader's own",
        wanted.len(),
    );
    log::debug!(
        target: "slots",
        "capture sync by identity: {} slots ({} references), refused {}; {} after moving {} references of the reader's own",
        done.slots.len(),
        done.refs,
        kept,
        again.slots.len(),
        moved
    );
    done.refs + again.refs + moved
}

// A slot whose name is no identifier as printed (`react-native`, `default`)
// takes its printable form in every body before codegen (IDENTITY_PLAN.md A3
// step 5a2). Codegen's per-body `make_sanitized_names_distinct` gave it that
// form body by body: the owner, which also held the import `react_native`,
// called it `react_native2`, while its readers, holding nothing else of the
// name, printed `react_native`: the import, not the slot. The form is
// numbered past every printable name the slot's bodies already use.
pub fn sanitize_slot_names(
    all_ir: &mut BTreeMap<u32, Vec<Statement>>,
    ctx: &mut ClosureContext,
    params: &BTreeMap<u32, Vec<Option<String>>>,
) -> usize {
    use crate::analysis::closure::rename::names_in_bodies;
    use crate::pipeline::timing;
    use crate::util::sanitize_identifier;
    use std::collections::{BTreeSet, HashSet};
    let tt = timing::start("sanitize/ wanted");
    let mut wanted: BTreeMap<SlotRef, (String, BTreeSet<u32>)> = BTreeMap::new();
    let found: Vec<(u32, Vec<(SlotRef, String)>)> = {
        use rayon::prelude::*;
        all_ir
            .par_iter()
            .map(|(&fid, stmts)| {
                let refs = crate::analysis::closure::stamps::var_refs(stmts);
                // A private name (`#secret`) prints as itself in its class.
                let odd = refs
                    .into_iter()
                    .filter_map(|(n, s)| Some((s?, n)))
                    .filter(|(_, n)| !n.starts_with('#') && sanitize_identifier(n) != *n)
                    .map(|(s, n)| (s, n.to_string()))
                    .collect();
                (fid, odd)
            })
            .collect()
    };
    for (fid, odd) in found {
        for (s, n) in odd {
            let e = wanted.entry(s).or_insert_with(|| (n, BTreeSet::new()));
            e.1.insert(fid);
        }
    }
    tt.end();
    let tt = timing::start("sanitize/ taken");
    // Each slot's candidates, in order: the printable form, then numbered.
    let mut pending: Vec<(SlotRef, String, HashSet<String>, u32)> = wanted
        .into_iter()
        .map(|(slot, (name, bodies))| {
            let taken: HashSet<String> = names_in_bodies(all_ir, bodies.iter())
                .into_iter()
                .filter(|n| *n != name)
                .map(|n| sanitize_identifier(&n))
                .collect();
            (slot, sanitize_identifier(&name), taken, 1)
        })
        .collect();
    tt.end();
    log::debug!(target: "timing", "sanitize: {} slots wanted", pending.len());
    let mut done = 0;
    let tt = timing::start("sanitize/ rename slots");
    crate::analysis::closure::rename::take_times();
    // One index across the rounds, kept up to date by the renames themselves,
    // where `rename_slots` would build it afresh for each round.
    let mut renamer = crate::analysis::closure::rename::SlotRenamer::default();
    for _ in 0..8 {
        if pending.is_empty() {
            break;
        }
        let renames: Vec<(SlotRef, String)> = pending
            .iter_mut()
            .map(|(slot, base, taken, i)| {
                loop {
                    // Numbered from the stem: `react_native2` taken gives
                    // `react_native3`, not `react_native22`.
                    let cand = if *i == 1 {
                        base.clone()
                    } else {
                        let stem = base.trim_end_matches(|c: char| c.is_ascii_digit());
                        let stem = if stem.is_empty() { base.as_str() } else { stem };
                        format!("{stem}{i}")
                    };
                    if !taken.contains(&cand) {
                        taken.insert(cand.clone());
                        break (*slot, cand);
                    }
                    *i += 1;
                }
            })
            .collect();
        let out = renamer.rename_slots(all_ir, ctx, &renames, params);
        done += out.slots.len();
        let refused: BTreeSet<SlotRef> = out.refused.iter().map(|(s, _)| *s).collect();
        pending.retain(|(s, ..)| refused.contains(s));
    }
    tt.end();
    let [build, taken, walk, other, declared, shadow] =
        crate::analysis::closure::rename::take_times();
    timing::record("sanitize/ rename slots: index", build);
    timing::record("sanitize/ rename slots: taken_at", taken);
    timing::record("sanitize/ rename slots: body walks", walk);
    timing::record("sanitize/ rename slots: taken_at other/param", other);
    timing::record("sanitize/ rename slots: taken_at declared", declared);
    timing::record("sanitize/ rename slots: taken_at shadow", shadow);
    log::debug!(
        target: "slots",
        "slot names made printable: {done}, left {}",
        pending.len()
    );
    done
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{AssignTarget, Binding, Expression, Value, Var};

    fn slot_var(name: &str) -> Var {
        Var::with_slot(name, Some(SlotRef { owner: 1, slot: 0 }))
    }

    // Function 1 stores its parameter in slot 0; function 2 reads the slot
    // by the parameter's name. `local` is a further statement for the owner.
    fn owner_and_reader(local: Option<Statement>) -> BTreeMap<u32, Vec<Statement>> {
        let mut owner = vec![Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(slot_var("closure_0"))),
            value: Expression::Value(Value::Parameter(0)),
        }];
        owner.extend(local);
        let reader = vec![Statement::Expr(Expression::Value(Value::Binding(
            Binding::Variable(slot_var("filterBy")),
        )))];
        BTreeMap::from([(1, owner), (2, reader)])
    }

    fn sync(all_ir: &mut BTreeMap<u32, Vec<Statement>>) -> usize {
        let mut ctx = ClosureContext::default();
        ctx.parent_function.insert(2, 1);
        let params = BTreeMap::from([(1, vec![Some("filterBy".to_string())])]);
        sync_slot_names(all_ir, &mut ctx, &params)
    }

    // The owner's placeholder follows its readers' name; the parameter the
    // slot holds is an alias, and its store prints as `filterBy = filterBy`.
    #[test]
    fn the_owner_takes_the_name_its_readers_use() {
        let mut all_ir = owner_and_reader(None);
        assert_eq!(sync(&mut all_ir), 1);
        assert_eq!(all_ir[&1][0].to_string(), "filterBy = arg0;");
    }

    // Another variable of the name in the owner's body: the slot keeps both.
    #[test]
    fn the_owner_keeps_its_binding_when_the_name_is_taken() {
        let local = Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(Var::new("filterBy"))),
            value: Expression::Value(Value::Constant(crate::ir::Constant::Null)),
        };
        let mut all_ir = owner_and_reader(Some(local));
        assert_eq!(sync(&mut all_ir), 0);
        assert_eq!(all_ir[&1][0].to_string(), "closure_0 = arg0;");
    }

    // A block the owner builds (an inlined helper's scope) has a slot of the
    // same placeholder: the block's moves aside, and the reader finds its slot.
    // An enclosing function's slot of the name stays where it is.
    #[test]
    fn a_blocks_slot_of_the_owners_name_moves_aside() {
        let read =
            |v: Var| Statement::Expr(Expression::Value(Value::Binding(Binding::Variable(v))));
        let run = |other: u32| {
            let held = Var::with_slot(
                "closure_0",
                Some(SlotRef {
                    owner: other,
                    slot: 0,
                }),
            );
            let mut all_ir = BTreeMap::from([
                (1, vec![read(slot_var("closure_0")), read(held)]),
                (2, vec![read(slot_var("closure_1_0"))]),
            ]);
            let mut ctx = ClosureContext::default();
            ctx.parent_function.insert(2, 1);
            ctx.parent_function.insert(1, 7);
            ctx.block_function.insert(9, 1);
            sync_slot_names(&mut all_ir, &mut ctx, &BTreeMap::new());
            let text = |f: u32, i: usize| all_ir[&f][i].to_string();
            (text(1, 0), text(1, 1), text(2, 0))
        };
        let (own, block, reader) = run(9);
        assert_eq!(own, reader);
        assert_ne!(own, block);
        let (own, outer, reader) = run(7);
        assert_eq!((own.as_str(), outer.as_str()), ("closure_0;", "closure_0;"));
        assert_eq!(reader, "closure_1_0;");
    }

    // Function 3 stores slot 0 of function 1, function 5 reads it, each by the
    // placeholder of its depth, and function 1 never says it: one name for
    // both, and not one a function between them has.
    #[test]
    fn a_slot_its_owner_never_says_has_one_name() {
        let read =
            |v: Var| Statement::Expr(Expression::Value(Value::Binding(Binding::Variable(v))));
        let own = Var::with_slot("closure_0", Some(SlotRef { owner: 4, slot: 0 }));
        let mut all_ir = BTreeMap::from([
            (1, vec![]),
            (3, vec![read(slot_var("closure_1_0"))]),
            (4, vec![read(own)]),
            (5, vec![read(slot_var("closure_3_0"))]),
        ]);
        let mut ctx = ClosureContext::default();
        for (child, parent) in [(3, 1), (4, 3), (5, 4)] {
            ctx.parent_function.insert(child, parent);
        }
        sync_slot_names(&mut all_ir, &mut ctx, &BTreeMap::new());
        let text = |f: u32| all_ir[&f][0].to_string();
        assert_eq!(text(3), text(5));
        assert_ne!(text(3), text(4));
    }

    // Function 1 calls its slots 0 and 1 `closure_0` both. Slot 0 is refused the
    // name while slot 1 has it, and slot 1 then takes its reader's: slot 0 asks
    // again, or its reader keeps `closure_1_0`, which nothing sets.
    #[test]
    fn a_name_freed_after_the_refusal_is_asked_for_again() {
        let read =
            |v: Var| Statement::Expr(Expression::Value(Value::Binding(Binding::Variable(v))));
        let second = |name: &str| Var::with_slot(name, Some(SlotRef { owner: 1, slot: 1 }));
        let mut all_ir = BTreeMap::from([
            (
                1,
                vec![read(slot_var("closure_0")), read(second("closure_0"))],
            ),
            (
                2,
                vec![read(slot_var("closure_1_0")), read(second("width"))],
            ),
        ]);
        let mut ctx = ClosureContext::default();
        ctx.parent_function.insert(2, 1);
        sync_slot_names(&mut all_ir, &mut ctx, &BTreeMap::new());
        let text = |f: u32| (all_ir[&f][0].to_string(), all_ir[&f][1].to_string());
        assert_eq!(text(1), ("closure_0;".to_string(), "width;".to_string()));
        assert_eq!(text(2), text(1));
    }

    // Two callbacks of one hook each hold a variable of the owner's name for
    // the slot: both move aside, not only the first one found.
    #[test]
    fn the_slot_takes_its_name_in_every_reader_that_held_it() {
        let read =
            |v: Var| Statement::Expr(Expression::Value(Value::Binding(Binding::Variable(v))));
        let reader = |function: u32| {
            let own = Var::with_local("closure_0", crate::ir::LocalRef { function, reg: 3 });
            vec![read(slot_var("closure_1_0")), read(own)]
        };
        let mut all_ir = BTreeMap::from([
            (1, vec![read(slot_var("closure_0"))]),
            (2, reader(2)),
            (3, reader(3)),
        ]);
        let mut ctx = ClosureContext::default();
        ctx.parent_function.insert(2, 1);
        ctx.parent_function.insert(3, 1);
        sync_slot_names(&mut all_ir, &mut ctx, &BTreeMap::new());
        for b in [2, 3] {
            assert_eq!(all_ir[&b][0].to_string(), "closure_0;");
            assert_ne!(all_ir[&b][1].to_string(), "closure_0;");
        }
    }

    // The owner also holds the import `react_native`: the slot takes the next
    // printable form in the owner and its reader alike.
    #[test]
    fn a_slot_takes_one_printable_name_in_every_body() {
        let local = Var::with_local(
            "react_native",
            crate::ir::LocalRef {
                function: 1,
                reg: 3,
            },
        );
        let read =
            |v: Var| Statement::Expr(Expression::Value(Value::Binding(Binding::Variable(v))));
        let mut all_ir = BTreeMap::from([
            (1, vec![read(slot_var("react-native")), read(local)]),
            (2, vec![read(slot_var("react-native"))]),
        ]);
        let mut ctx = ClosureContext::default();
        ctx.parent_function.insert(2, 1);
        assert_eq!(
            sanitize_slot_names(&mut all_ir, &mut ctx, &BTreeMap::new()),
            1
        );
        assert_eq!(all_ir[&1][0].to_string(), "react_native2;");
        assert_eq!(all_ir[&1][1].to_string(), "react_native;");
        assert_eq!(all_ir[&2][0].to_string(), "react_native2;");
    }
}
