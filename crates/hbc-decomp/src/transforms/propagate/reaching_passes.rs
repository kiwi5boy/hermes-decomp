use super::substitute::{substitute_stmt, substitute_terminator};
use crate::analysis::reaching::{BlockReach, DefSite, ReachingDefs};
use crate::ir::{AssignTarget, Binding, BlockId, Expression, Statement, Terminator, Value, CFG};
use crate::transforms::ssa::{collect_reg_reads, stmt_reads, terminator_reads};
use std::collections::{BTreeMap, HashMap, HashSet};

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
    let global_copies = |reaching: &BTreeMap<u32, &[DefSite]>| -> BTreeMap<u32, Expression> {
        reaching
            .iter()
            .filter(|(_, defs)| !defs.is_empty() && defs.iter().all(|d| global_defs.contains(d)))
            .map(|(r, _)| (*r, Expression::Value(Value::Global)))
            .collect()
    };

    for block_id in cfg.block_ids().collect::<Vec<_>>() {
        // Reaching defs grouped per register at block entry.
        let reaching: BTreeMap<u32, &[DefSite]> = rd.at_entry(block_id).collect();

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
    // `a` -> source register `b`.
    let mut copies: HashMap<u32, u32> = HashMap::new();
    for block in cfg.blocks() {
        for stmt in &block.statements {
            if let Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(a)),
                value: Expression::Value(Value::Binding(Binding::Register(b))),
            } = stmt
            {
                if a != b && def_count.get(a).copied().unwrap_or(0) == 1 {
                    copies.insert(*a, *b);
                }
            }
        }
    }
    if copies.is_empty() {
        return;
    }

    crate::pipeline::timing::stage_mark("F3/ copies: reaching");
    let sources = SourceDefs::new(cfg, copies.values().copied().collect());

    crate::pipeline::timing::stage_mark("F3/ copies: pass 1");
    // Pass 1, record each copy's source-register reaching set at the copy point.
    let mut signatures: HashMap<u32, Vec<DefSite>> = HashMap::new();
    for block in cfg.blocks() {
        let mut here = sources.at_entry(block.id);
        for (i, stmt) in block.statements.iter().enumerate() {
            let Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(r)),
                ..
            } = stmt
            else {
                continue;
            };
            // A register in `copies` has this one definition.
            if let Some(b) = copies.get(r) {
                signatures.insert(*r, here.reaching(*b));
            }
            here.define(*r, i);
        }
    }

    crate::pipeline::timing::stage_mark("F3/ copies: pass 2");
    // Pass 2, substitute uses. A copy `a` (of `b`) applies at a program point
    // only where its source's reaching set still matches the signature recorded
    // at the copy. It is asked of the registers a statement reads: a table of
    // every copy that applies, kept through each block, took 19 s of a function
    // with 4,000 constants.
    let applying = |reads: HashSet<u32>, here: &PointDefs| -> BTreeMap<u32, Expression> {
        reads
            .into_iter()
            .filter_map(|a| {
                let b = *copies.get(&a)?;
                let applies = signatures.get(&a)? == &here.reaching(b);
                applies.then_some((a, Expression::Value(Value::Binding(Binding::Register(b)))))
            })
            .collect()
    };
    for block_id in cfg.block_ids().collect::<Vec<_>>() {
        let mut here = sources.at_entry(block_id);
        let Some(block) = cfg.get_mut(block_id) else {
            continue;
        };
        for (i, stmt) in block.statements.iter_mut().enumerate() {
            let active = applying(stmt_reads(stmt), &here);
            if !active.is_empty() {
                *stmt = substitute_stmt(stmt, &active);
            }
            if let Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(r)),
                ..
            } = stmt
            {
                here.define(*r, i);
            }
        }
        let mut reads = terminator_reads(&block.terminator);
        if let Terminator::Switch { cases, .. } = &block.terminator {
            for (value, _) in cases {
                collect_reg_reads(value, &mut reads);
            }
        }
        let active = applying(reads, &here);
        if !active.is_empty() {
            block.terminator = substitute_terminator(&block.terminator, &active);
        }
    }
}

// The reaching definitions of the registers copies are made from. Most have one
// definition, which reaches every block its own runs before; the full analysis,
// whose sets grow with blocks times registers, is left for the others.
struct SourceDefs {
    single: HashMap<u32, DefSite>,
    reach: BlockReach,
    several: HashSet<u32>,
    rd: ReachingDefs,
}

impl SourceDefs {
    fn new(cfg: &CFG, sources: HashSet<u32>) -> Self {
        let mut single: HashMap<u32, DefSite> = HashMap::new();
        let mut several: HashSet<u32> = HashSet::new();
        for block in cfg.blocks() {
            for (i, stmt) in block.statements.iter().enumerate() {
                let Statement::Assign {
                    target: AssignTarget::Binding(Binding::Register(r)),
                    ..
                } = stmt
                else {
                    continue;
                };
                if !sources.contains(r) {
                    continue;
                }
                let site = DefSite {
                    block: block.id,
                    stmt_index: i,
                    register: *r,
                };
                if single.insert(*r, site).is_some() {
                    several.insert(*r);
                }
            }
        }
        single.retain(|r, _| !several.contains(r));
        SourceDefs {
            single,
            reach: BlockReach::new(cfg),
            rd: ReachingDefs::analyze_only(cfg, &several),
            several,
        }
    }

    fn at_entry(&self, block: BlockId) -> PointDefs<'_> {
        PointDefs {
            of: self,
            block,
            several: HashMap::new(),
            made: HashSet::new(),
        }
    }
}

// The source registers' reaching definitions at a point of a block.
struct PointDefs<'a> {
    of: &'a SourceDefs,
    block: BlockId,
    // The definition of a register with several that the block has made by here.
    several: HashMap<u32, DefSite>,
    // The registers with one definition whose definition the point is past.
    made: HashSet<u32>,
}

impl PointDefs<'_> {
    fn define(&mut self, register: u32, stmt_index: usize) {
        if self.of.several.contains(&register) {
            let site = DefSite {
                block: self.block,
                stmt_index,
                register,
            };
            self.several.insert(register, site);
        } else if self.of.single.contains_key(&register) {
            self.made.insert(register);
        }
    }

    // In order, so that two sets compare.
    fn reaching(&self, register: u32) -> Vec<DefSite> {
        match self.of.single.get(&register) {
            Some(site) => {
                let reaches = self.made.contains(&register)
                    || self.of.reach.runs_before(site.block, self.block);
                reaches.then_some(*site).into_iter().collect()
            }
            None => match self.several.get(&register) {
                Some(site) => vec![*site],
                None => self.of.rd.defs_for(self.block, register).to_vec(),
            },
        }
    }
}
