use crate::ir::{AssignTarget, Binding, BlockId, Statement, CFG};
use std::collections::{BTreeMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DefSite {
    pub block: BlockId,
    pub stmt_index: usize,
    pub register: u32,
}

// Reaching Definitions analysis determines which assignments (definitions) might reach a given point.
// A definition `d` reaches point `p` if there is a path from `d` to `p` where `d` is not "killed" (overwritten).
//
// Use case: Constant Propagation, Copy Propagation.
// If only one definition reaches a use, and that definition is a constant, we can inline it.
#[derive(Debug)]
pub struct ReachingDefs {
    pub reaching_in: BTreeMap<BlockId, HashSet<DefSite>>,
    pub reaching_out: BTreeMap<BlockId, HashSet<DefSite>>,
}

impl ReachingDefs {
    pub fn analyze(cfg: &CFG) -> Self {
        Self::analyze_registers(cfg, None)
    }

    // The same analysis, for the definitions of `only`'s registers alone. Each
    // register's definitions flow and are killed independently of the others',
    // so the sets are `analyze`'s, less every other register's definitions.
    pub fn analyze_only(cfg: &CFG, only: &HashSet<u32>) -> Self {
        Self::analyze_registers(cfg, Some(only))
    }

    fn analyze_registers(cfg: &CFG, only: Option<&HashSet<u32>>) -> Self {
        let mut reaching_in: BTreeMap<BlockId, HashSet<DefSite>> = BTreeMap::new();
        let mut reaching_out: BTreeMap<BlockId, HashSet<DefSite>> = BTreeMap::new();

        // GEN and the registers each block defines don't change between
        // iterations: work them out once.
        let mut gens: BTreeMap<BlockId, HashSet<DefSite>> = BTreeMap::new();
        let mut defined: BTreeMap<BlockId, HashSet<u32>> = BTreeMap::new();
        for id in cfg.block_ids() {
            let mut gen = compute_gen(cfg, id);
            let mut regs = defined_registers(cfg, id);
            if let Some(only) = only {
                gen.retain(|d| only.contains(&d.register));
                regs.retain(|r| only.contains(r));
            }
            reaching_in.insert(id, HashSet::new());
            reaching_out.insert(id, gen.clone());
            gens.insert(id, gen);
            defined.insert(id, regs);
        }
        let no_defs = HashSet::new();

        // Fixed-point iteration using Reverse Postorder (RPO).
        // IN[B] = U(OUT[P]) for P in predecessors(B)
        // OUT[B] = GEN[B] U (IN[B] - KILL[B])
        // Forward analysis (unlike liveness which is backward).
        let rpo = cfg.reverse_postorder();
        let mut changed = true;

        while changed {
            changed = false;

            for &block_id in &rpo {
                let mut new_in: HashSet<DefSite> = HashSet::new();
                for pred in cfg.predecessors(block_id) {
                    if let Some(pred_out) = reaching_out.get(&pred) {
                        new_in.extend(pred_out);
                    }
                }
                // A catch block is entered from any point of its protected
                // range, before or after each definition made there. Every
                // definition live on entry to a protected block, or made by
                // it, may therefore reach the catch.
                for src in cfg.exception_edge_sources(block_id) {
                    if let Some(src_in) = reaching_in.get(&src) {
                        new_in.extend(src_in);
                    }
                    if let Some(src_out) = reaching_out.get(&src) {
                        new_in.extend(src_out);
                    }
                }

                // reaching_out = gen(block) ∪ (reaching_in - kill(block))
                let gen = gens.get(&block_id).unwrap_or(&no_defs);
                let kill = compute_kill(
                    block_id,
                    defined.get(&block_id).unwrap_or(&HashSet::new()),
                    &new_in,
                );
                let mut new_out = new_in.clone();
                for k in &kill {
                    new_out.remove(k);
                }
                new_out.extend(gen);

                if new_in != *reaching_in.get(&block_id).unwrap_or(&HashSet::new()) {
                    changed = true;
                    reaching_in.insert(block_id, new_in);
                }
                if new_out != *reaching_out.get(&block_id).unwrap_or(&HashSet::new()) {
                    changed = true;
                    reaching_out.insert(block_id, new_out);
                }
            }
        }

        ReachingDefs {
            reaching_in,
            reaching_out,
        }
    }

    pub fn defs_for(&self, block: BlockId, reg: u32) -> Vec<DefSite> {
        self.reaching_in
            .get(&block)
            .map(|s| s.iter().filter(|d| d.register == reg).copied().collect())
            .unwrap_or_default()
    }
}

fn compute_gen(cfg: &CFG, block_id: BlockId) -> HashSet<DefSite> {
    // The last definition of each register in the block.
    let mut last: std::collections::HashMap<u32, DefSite> = std::collections::HashMap::new();
    if let Some(block) = cfg.get(block_id) {
        for (i, stmt) in block.statements.iter().enumerate() {
            if let Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(r)),
                ..
            } = stmt
            {
                last.insert(
                    *r,
                    DefSite {
                        block: block_id,
                        stmt_index: i,
                        register: *r,
                    },
                );
            }
        }
    }
    last.into_values().collect()
}

// The registers the block assigns.
fn defined_registers(cfg: &CFG, block_id: BlockId) -> HashSet<u32> {
    let mut regs = HashSet::new();
    if let Some(block) = cfg.get(block_id) {
        for stmt in &block.statements {
            if let Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(r)),
                ..
            } = stmt
            {
                regs.insert(*r);
            }
        }
    }
    regs
}

// The reaching definitions from other blocks of a register the block assigns.
fn compute_kill(
    block_id: BlockId,
    defined: &HashSet<u32>,
    reaching: &HashSet<DefSite>,
) -> HashSet<DefSite> {
    reaching
        .iter()
        .filter(|def| def.block != block_id && defined.contains(&def.register))
        .copied()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{CFGBuilder, Constant, Expression, Value};

    #[test]
    fn test_reaching_defs() {
        let mut builder = CFGBuilder::new();
        builder.emit(Statement::assign_reg(
            0,
            Expression::constant(Constant::Integer(1)),
        ));
        builder.emit_return(Some(Expression::Value(Value::Binding(Binding::Register(
            0,
        )))));

        let cfg = builder.finish();
        let reaching = ReachingDefs::analyze(&cfg);

        // At entry, no definitions should reach
        assert!(reaching.defs_for(cfg.entry, 0).is_empty());
    }
}
