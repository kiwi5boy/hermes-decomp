use crate::ir::{AssignTarget, Binding, BlockId, Statement, CFG};
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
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
//
// Kept as one number per block and register, naming a set. Most registers hold one
// value across most blocks, so few sets differ: sets of their own for every block took
// 22 s and 2 GB on a function of 7,000 registers and 4,000 blocks.
#[derive(Debug)]
pub struct ReachingDefs {
    rows: HashMap<BlockId, usize>,
    columns: HashMap<u32, usize>,
    // At each block's entry, by row and then by column.
    at_entry: Vec<Vec<u32>>,
    sets: DefSets,
}

// The distinct sets, each in order; number 0 is the empty one.
#[derive(Debug)]
struct DefSets {
    sets: Vec<Vec<DefSite>>,
    numbers: HashMap<Vec<DefSite>, u32>,
    unions: HashMap<(u32, u32), u32>,
}

impl DefSets {
    fn new() -> Self {
        DefSets {
            sets: vec![Vec::new()],
            numbers: HashMap::from([(Vec::new(), 0)]),
            unions: HashMap::new(),
        }
    }

    fn number(&mut self, set: Vec<DefSite>) -> u32 {
        if let Some(&n) = self.numbers.get(&set) {
            return n;
        }
        let n = self.sets.len() as u32;
        self.sets.push(set.clone());
        self.numbers.insert(set, n);
        n
    }

    fn union(&mut self, a: u32, b: u32) -> u32 {
        if a == b || b == 0 {
            return a;
        }
        if a == 0 {
            return b;
        }
        let key = (a.min(b), a.max(b));
        if let Some(&n) = self.unions.get(&key) {
            return n;
        }
        let mut set = self.sets[a as usize].clone();
        set.extend_from_slice(&self.sets[b as usize]);
        set.sort_unstable();
        set.dedup();
        let n = self.number(set);
        self.unions.insert(key, n);
        n
    }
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
        let rows: HashMap<BlockId, usize> =
            cfg.block_ids().enumerate().map(|(i, id)| (id, i)).collect();
        let mut columns: HashMap<u32, usize> = HashMap::new();
        let mut sets = DefSets::new();
        // The last definition of each register in a block, the one that leaves it,
        // whatever reached the block's entry.
        let mut leaving: Vec<Vec<(usize, u32)>> = Vec::with_capacity(rows.len());
        for block in cfg.blocks() {
            let mut last: BTreeMap<u32, usize> = BTreeMap::new();
            for (i, stmt) in block.statements.iter().enumerate() {
                if let Statement::Assign {
                    target: AssignTarget::Binding(Binding::Register(r)),
                    ..
                } = stmt
                {
                    if only.is_none_or(|only| only.contains(r)) {
                        last.insert(*r, i);
                    }
                }
            }
            let made = last.into_iter().map(|(register, stmt_index)| {
                let next = columns.len();
                let column = *columns.entry(register).or_insert(next);
                let site = DefSite {
                    block: block.id,
                    stmt_index,
                    register,
                };
                (column, sets.number(vec![site]))
            });
            leaving.push(made.collect());
        }
        let mut at_entry = vec![vec![0u32; columns.len()]; rows.len()];
        if columns.is_empty() {
            return ReachingDefs {
                rows,
                columns,
                at_entry,
                sets,
            };
        }

        // Fixed-point iteration using Reverse Postorder (RPO).
        // IN[B] = U(OUT[P]) for P in predecessors(B)
        // OUT[B] = B's own last definition of a register it defines, else IN[B]
        // Forward analysis (unlike liveness which is backward).
        let edges = edges_into(cfg);
        let rpo = cfg.reverse_postorder();
        let mut out = vec![0u32; columns.len()];
        let mut changed = true;
        while changed {
            changed = false;
            for block_id in &rpo {
                let row = rows[block_id];
                let mut entry = vec![0u32; columns.len()];
                let mut join = |from: &[u32]| {
                    for (to, from) in entry.iter_mut().zip(from) {
                        if to != from {
                            *to = sets.union(*to, *from);
                        }
                    }
                };
                let into = &edges[block_id];
                // A catch block is entered from any point of its protected
                // range, before or after each definition made there. Every
                // definition live on entry to a protected block, or made by
                // it, may therefore reach the catch.
                for source in &into.exception {
                    if let Some(&source) = rows.get(source) {
                        join(&at_entry[source]);
                    }
                }
                for source in into.normal.iter().chain(&into.exception) {
                    let Some(&source) = rows.get(source) else {
                        continue;
                    };
                    out.copy_from_slice(&at_entry[source]);
                    for &(column, set) in &leaving[source] {
                        out[column] = set;
                    }
                    join(&out);
                }
                if entry != at_entry[row] {
                    changed = true;
                    at_entry[row] = entry;
                }
            }
        }

        ReachingDefs {
            rows,
            columns,
            at_entry,
            sets,
        }
    }

    // The definitions of `reg` that reach the entry of `block`, in order.
    pub fn defs_for(&self, block: BlockId, reg: u32) -> &[DefSite] {
        match (self.rows.get(&block), self.columns.get(&reg)) {
            (Some(&row), Some(&column)) => &self.sets.sets[self.at_entry[row][column] as usize],
            _ => &[],
        }
    }

    // The registers a definition of reaches the entry of `block`, with those.
    pub fn at_entry(&self, block: BlockId) -> impl Iterator<Item = (u32, &[DefSite])> {
        self.columns
            .keys()
            .map(move |&reg| (reg, self.defs_for(block, reg)))
            .filter(|(_, defs)| !defs.is_empty())
    }
}

// The blocks an edge into a block comes from.
#[derive(Default)]
struct EdgesInto {
    normal: Vec<BlockId>,
    // The protected blocks, for a catch block.
    exception: Vec<BlockId>,
}

// Every block's edges, gathered in one walk: `CFG::predecessors` searches the
// whole graph for one block.
fn edges_into(cfg: &CFG) -> BTreeMap<BlockId, EdgesInto> {
    let mut into: BTreeMap<BlockId, EdgesInto> = cfg
        .block_ids()
        .map(|id| {
            let edges = EdgesInto {
                normal: Vec::new(),
                exception: cfg.exception_edge_sources(id),
            };
            (id, edges)
        })
        .collect();
    for block in cfg.blocks() {
        for successor in block.successors() {
            if let Some(edges) = into.get_mut(&successor) {
                if edges.normal.last() != Some(&block.id) {
                    edges.normal.push(block.id);
                }
            }
        }
    }
    into
}

// Which blocks can run before which. For a register with one definition this is
// its whole reaching set: nothing kills the definition, so it reaches the entry
// of exactly the blocks its own block runs before.
pub struct BlockReach {
    position: HashMap<BlockId, usize>,
    // By position: a bit for each block with a path to this one's entry.
    before: Vec<Vec<u64>>,
}

impl BlockReach {
    pub fn new(cfg: &CFG) -> Self {
        let position: HashMap<BlockId, usize> =
            cfg.block_ids().enumerate().map(|(i, id)| (id, i)).collect();
        let words = position.len().div_ceil(64);
        let mut before = vec![vec![0u64; words]; position.len()];
        let edges = edges_into(cfg);
        // The same order, and so the same blocks left out, as `ReachingDefs`.
        let rpo = cfg.reverse_postorder();
        let mut changed = true;
        while changed {
            changed = false;
            for id in &rpo {
                let to = position[id];
                let mut set = std::mem::take(&mut before[to]);
                let into = &edges[id];
                for source in into.normal.iter().chain(&into.exception) {
                    let Some(&from) = position.get(source) else {
                        continue;
                    };
                    if from != to {
                        for (word, other) in set.iter_mut().zip(&before[from]) {
                            changed |= *other & !*word != 0;
                            *word |= other;
                        }
                    }
                    let bit = 1u64 << (from % 64);
                    changed |= set[from / 64] & bit == 0;
                    set[from / 64] |= bit;
                }
                before[to] = set;
            }
        }
        BlockReach { position, before }
    }

    // Whether a path leads from `from` to the entry of `to`.
    pub fn runs_before(&self, from: BlockId, to: BlockId) -> bool {
        let (Some(&from), Some(&to)) = (self.position.get(&from), self.position.get(&to)) else {
            return false;
        };
        self.before[to][from / 64] & (1 << (from % 64)) != 0
    }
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
