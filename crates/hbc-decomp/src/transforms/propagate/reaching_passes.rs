use super::substitute::{substitute_stmt, substitute_terminator};
use crate::ir::{AssignTarget, Binding, BlockId, Expression, Statement, Value, CFG};
use std::collections::BTreeMap;

// Take out the `globalThis.x = globalThis.x` of a script's `var x`
// (`handle_declare_global`) where the script sets `x` itself: the store makes
// the property. One that only other functions set keeps its line.
pub fn drop_set_globals(cfg: &mut CFG) {
    fn global_store(s: &Statement) -> Option<(&str, bool)> {
        let Statement::Assign {
            target:
                AssignTarget::Member {
                    object: Expression::Value(Value::Global),
                    property,
                    ..
                },
            value,
        } = s
        else {
            return None;
        };
        Some((
            property.as_str(),
            *value == Expression::member(Expression::Value(Value::Global), property.as_str()),
        ))
    }
    let all = || cfg.blocks().flat_map(|b| b.statements.iter());
    if !all().any(|s| global_store(s).is_some_and(|(_, declares)| declares)) {
        return;
    }
    let set: std::collections::HashSet<String> = all()
        .filter_map(global_store)
        .filter(|(_, declares)| !declares)
        .map(|(name, _)| name.to_string())
        .collect();
    for block in cfg.blocks_mut() {
        block.statements.retain(|s| {
            !global_store(s).is_some_and(|(name, declares)| declares && set.contains(name))
        });
    }
}

// Replace every register read whose reaching definitions are ALL `globalThis`
// with `globalThis` itself. `globalThis` (GetGlobalObject) is an invariant,
// freely re-materialized value, so this substitution is always
// semantics-preserving.
//
// Motivation: the HBC >=97 register allocator aggressively reuses the register
// that held `globalThis` for unrelated later values (e.g. nested-ternary string
// results). The merge-freeze in `transform_to_ssa` then keeps that register
// under a single name, collapsing the two independent live ranges, producing
// corrupt output like `g = globalThis; ...; g = "pos"; g.print(...)`. Resolving
// the `globalThis` reads up front frees the register so only the later values
// occupy it, and the freeze stays correct. Must run BEFORE `transform_to_ssa`.
pub fn resolve_global_reads(cfg: &mut CFG) {
    use crate::analysis::reaching::{DefSite, ReachingDefs};
    use std::collections::HashSet;

    // Definition sites that assign `globalThis`.
    let mut global_defs: HashSet<DefSite> = HashSet::new();
    for block in cfg.blocks() {
        for (i, stmt) in block.statements.iter().enumerate() {
            if let Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(r)),
                value: Expression::Value(Value::Global),
            } = stmt
            {
                global_defs.insert(DefSite {
                    block: block.id,
                    stmt_index: i,
                    register: *r,
                });
            }
        }
    }
    if global_defs.is_empty() {
        return;
    }

    // Only a register some `globalThis` definition writes can qualify, and
    // each register's reaching definitions don't depend on the others'.
    let global_regs: HashSet<u32> = global_defs.iter().map(|d| d.register).collect();
    let rd = ReachingDefs::analyze_only(cfg, &global_regs);

    // Copies map for the registers whose current reaching defs are all `globalThis`.
    let global_copies = |reaching: &BTreeMap<u32, Vec<DefSite>>| -> BTreeMap<u32, Expression> {
        reaching
            .iter()
            .filter(|(_, defs)| !defs.is_empty() && defs.iter().all(|d| global_defs.contains(d)))
            .map(|(r, _)| (*r, Expression::Value(Value::Global)))
            .collect()
    };

    for block_id in cfg.block_ids().collect::<Vec<_>>() {
        // Reaching defs grouped per register at block entry.
        let mut reaching: BTreeMap<u32, Vec<DefSite>> = BTreeMap::new();
        if let Some(in_set) = rd.reaching_in.get(&block_id) {
            for d in in_set {
                reaching.entry(d.register).or_default().push(*d);
            }
        }

        let block = match cfg.get_mut(block_id) {
            Some(b) => b,
            None => continue,
        };
        let stmts = std::mem::take(&mut block.statements);
        let mut new_stmts = Vec::with_capacity(stmts.len());

        // Built at block entry, then kept up to date at each definition.
        let mut copies = global_copies(&reaching);
        for (i, stmt) in stmts.into_iter().enumerate() {
            let new_stmt = if copies.is_empty() {
                stmt
            } else {
                substitute_stmt(&stmt, &copies)
            };
            // A def at this position becomes the sole reaching def for `r`.
            if let Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(r)),
                ..
            } = &new_stmt
            {
                let site = DefSite {
                    block: block_id,
                    stmt_index: i,
                    register: *r,
                };
                if global_defs.contains(&site) {
                    copies.insert(*r, Expression::Value(Value::Global));
                } else {
                    copies.remove(r);
                }
                reaching.insert(*r, vec![site]);
            }
            new_stmts.push(new_stmt);
        }

        // Terminator reads see the post-last-statement reaching set.
        if let Some(block) = cfg.get_mut(block_id) {
            block.statements = new_stmts;
            if !copies.is_empty() {
                block.terminator = substitute_terminator(&block.terminator, &copies);
            }
        }
    }
}

// Cross-block copy propagation for register-to-register copies (`a = b`).
//
// The intra-block `propagate` pass cannot see a copy whose source and use live
// in different basic blocks. The classic example is a loop latch: Hermes emits
//
//     L_header:
//       ...
//       Mov  r0, r5          ; r0 = i   (a saved copy of the counter)
//       ...                  ; (branches -> separate blocks)
//     L_latch:
//       Inc  r5, r0          ; i = r0 + 1
//       JLess L_header, r5, len
//
// After SSA the copy becomes `tmp = i` in the header block and the increment
// `i = tmp + 1` in the latch block. Because they are in different blocks the
// intra-block pass never propagates `tmp := i`, and once the now-dead copy is
// removed the increment reads an undefined `tmp`. This pass propagates such
// copies globally, so the increment renders as `i = i + 1`.
//
// Correctness: a use of `a` may be replaced by `b` only when
//   1. `a` is defined exactly once (this copy), every use is reached solely by
//      it; and
//   2. `b` has not been redefined on any path from the copy to the use, checked
//      by requiring `b`'s reaching-definition set at the use to equal its set at
//      the copy. If `b` were reassigned in between, the two sets differ and the
//      copy is left in place (a still-valid, if redundant, statement).
//
// Must run AFTER `transform_to_ssa` (which gives the copy target its own single
// definition) and is idempotent, so it is safe within the propagation loop.
pub fn propagate_copies(cfg: &mut CFG) {
    use crate::analysis::reaching::{DefSite, ReachingDefs};
    use std::collections::{HashMap, HashSet};

    // Count register definitions to identify single-def copy targets.
    let mut def_count: HashMap<u32, usize> = HashMap::new();
    for block in cfg.blocks() {
        for stmt in &block.statements {
            if let Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(r)),
                ..
            } = stmt
            {
                *def_count.entry(*r).or_insert(0) += 1;
            }
        }
    }

    // Register-to-register copies `a = b` where `a` is defined exactly once.
    // `a` -> source register `b`, plus the copy's definition site.
    let mut copies: HashMap<u32, u32> = HashMap::new();
    let mut copy_sites: HashMap<u32, DefSite> = HashMap::new();
    for block in cfg.blocks() {
        for (i, stmt) in block.statements.iter().enumerate() {
            if let Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(a)),
                value: Expression::Value(Value::Binding(Binding::Register(b))),
            } = stmt
            {
                if a != b && def_count.get(a).copied().unwrap_or(0) == 1 {
                    copies.insert(*a, *b);
                    copy_sites.insert(
                        *a,
                        DefSite {
                            block: block.id,
                            stmt_index: i,
                            register: *a,
                        },
                    );
                }
            }
        }
    }
    if copies.is_empty() {
        return;
    }

    crate::pipeline::timing::stage_mark("F3/ copies: reaching");
    // Only the copies' source registers' reaching sets are read below.
    let sources: HashSet<u32> = copies.values().copied().collect();
    let rd = ReachingDefs::analyze_only(cfg, &sources);

    // Reaching-definition set of every register on entry to `block`.
    let per_reg_reaching = |block: BlockId| -> HashMap<u32, HashSet<DefSite>> {
        let mut cur: HashMap<u32, HashSet<DefSite>> = HashMap::new();
        if let Some(in_set) = rd.reaching_in.get(&block) {
            for d in in_set {
                cur.entry(d.register).or_default().insert(*d);
            }
        }
        cur
    };

    // The copies made at each statement, so a statement looks up its own
    // instead of every copy in the function.
    let mut copies_at: HashMap<(BlockId, usize), Vec<u32>> = HashMap::new();
    for (a, site) in &copy_sites {
        copies_at
            .entry((site.block, site.stmt_index))
            .or_default()
            .push(*a);
    }

    crate::pipeline::timing::stage_mark("F3/ copies: pass 1");
    // Pass 1, record each copy's source-register reaching set at the copy point.
    let mut signatures: HashMap<u32, HashSet<DefSite>> = HashMap::new();
    for block in cfg.blocks() {
        let mut cur = per_reg_reaching(block.id);
        for (i, stmt) in block.statements.iter().enumerate() {
            for a in copies_at.get(&(block.id, i)).into_iter().flatten() {
                let b = &copies[a];
                signatures.insert(*a, cur.get(b).cloned().unwrap_or_default());
            }
            if let Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(r)),
                ..
            } = stmt
            {
                let mut set = HashSet::new();
                set.insert(DefSite {
                    block: block.id,
                    stmt_index: i,
                    register: *r,
                });
                cur.insert(*r, set);
            }
        }
    }

    // Whether copy `a` (of `b`) applies at a program point whose reaching sets
    // are `cur`: only where its source's reaching set still matches the
    // signature recorded at the copy.
    let applies = |a: u32, b: u32, cur: &HashMap<u32, HashSet<DefSite>>| -> bool {
        signatures
            .get(&a)
            .is_some_and(|sig| cur.get(&b).map_or(sig.is_empty(), |now| now == sig))
    };
    let substitution = |b: u32| Expression::Value(Value::Binding(Binding::Register(b)));
    // The copies of each source register: a definition of `b` changes whether
    // those copies apply, and no other.
    let mut copies_of: HashMap<u32, Vec<u32>> = HashMap::new();
    for (a, b) in &copies {
        copies_of.entry(*b).or_default().push(*a);
    }

    crate::pipeline::timing::stage_mark("F3/ copies: pass 2");
    // Pass 2, substitute uses. The active map (`a` -> `b`) is built once per
    // block, then kept up to date at each register definition.
    for block_id in cfg.block_ids().collect::<Vec<_>>() {
        let mut cur = per_reg_reaching(block_id);
        let stmts = match cfg.get_mut(block_id) {
            Some(b) => std::mem::take(&mut b.statements),
            None => continue,
        };
        let mut active: BTreeMap<u32, Expression> = copies
            .iter()
            .filter(|(a, b)| applies(**a, **b, &cur))
            .map(|(a, b)| (*a, substitution(*b)))
            .collect();
        let mut new_stmts = Vec::with_capacity(stmts.len());
        for (i, stmt) in stmts.into_iter().enumerate() {
            let new_stmt = if active.is_empty() {
                stmt
            } else {
                substitute_stmt(&stmt, &active)
            };
            if let Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(r)),
                ..
            } = &new_stmt
            {
                let mut set = HashSet::new();
                set.insert(DefSite {
                    block: block_id,
                    stmt_index: i,
                    register: *r,
                });
                cur.insert(*r, set);
                for a in copies_of.get(r).into_iter().flatten() {
                    if applies(*a, *r, &cur) {
                        active.insert(*a, substitution(*r));
                    } else {
                        active.remove(a);
                    }
                }
            }
            new_stmts.push(new_stmt);
        }
        if let Some(block) = cfg.get_mut(block_id) {
            block.statements = new_stmts;
            if !active.is_empty() {
                block.terminator = substitute_terminator(&block.terminator, &active);
            }
        }
    }
}
