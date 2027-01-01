use crate::ir::{BlockId, Terminator, CFG};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

// Information about a detected loop.
#[derive(Debug, Clone)]
pub struct LoopInfo {
    pub header: BlockId,
    pub body: BTreeSet<BlockId>,
    pub exit: Option<BlockId>,
    pub back_edges: Vec<(BlockId, BlockId)>,
    pub is_do_while: bool,
}

// Detect all loops in the CFG using back-edge analysis.
//
// Strategy:
// 1. Compute Dominators for the CFG.
// 2. Find Back-Edges: edges `A -> B` where `B` dominates `A`. `B` is the loop header.
// 3. Construct Loop Body: Start from `A` and walk predecessors backwards until reaching `B`.
// 4. Find Loop Exit: Successors of body nodes that are outside the body.
pub fn detect_loops(cfg: &CFG) -> Vec<LoopInfo> {
    let from = entered_from(cfg);
    let dominators = compute_dominators(cfg, &from);
    let mut loops = Vec::new();
    let mut back_edges = Vec::new();

    // Find back edges (edge to a dominator). Every block dominates one nothing reaches,
    // so each jump out of such a block looked like one: a generator's `.return` side,
    // cut off once its suspend is a `yield`, made a loop header of the block after the
    // real loop, which then printed without its `return`.
    let live: HashSet<BlockId> = cfg.reverse_postorder().into_iter().collect();
    for block in cfg.blocks().filter(|b| live.contains(&b.id)) {
        for succ in block.successors() {
            if dominators.dominates(succ, block.id) {
                back_edges.push((block.id, succ));
            }
        }
    }

    let mut headers: BTreeMap<BlockId, Vec<(BlockId, BlockId)>> = BTreeMap::new();
    for edge in back_edges {
        headers.entry(edge.1).or_default().push(edge);
    }

    for (header, edges) in headers {
        let mut body = BTreeSet::new();
        body.insert(header);

        for (latch, _) in &edges {
            collect_loop_body(&from, &live, *latch, header, &mut body);
        }

        // Find loop exit (successor of header not in body, or branch target out of body)
        let exit = find_loop_exit(cfg, header, &body, &edges);

        // Determine if this is a do-while (condition at end)
        let is_do_while = edges.iter().any(|(from, to)| {
            *to == header
                && cfg
                    .get(*from)
                    .map(|b| matches!(b.terminator, Terminator::Branch { .. }))
                    .unwrap_or(false)
        });

        loops.push(LoopInfo {
            header,
            body,
            exit,
            back_edges: edges,
            is_do_while,
        });
    }

    loops
}

fn collect_loop_body(
    from: &BTreeMap<BlockId, Vec<BlockId>>,
    live: &HashSet<BlockId>,
    node: BlockId,
    header: BlockId,
    body: &mut BTreeSet<BlockId>,
) {
    if !body.insert(node) {
        return;
    }
    for &pred in from.get(&node).into_iter().flatten() {
        if pred != header && live.contains(&pred) {
            collect_loop_body(from, live, pred, header, body);
        }
    }
}

fn find_loop_exit(
    cfg: &CFG,
    header: BlockId,
    body: &BTreeSet<BlockId>,
    back_edges: &[(BlockId, BlockId)],
) -> Option<BlockId> {
    // A header that dispatches on a switch leaves the loop only through the
    // cases that end the function (a `throw` for an unknown token); the loop's
    // own test sits at the back edge, so its way out is the exit.
    if matches!(
        cfg.get(header).map(|b| &b.terminator),
        Some(Terminator::Switch { .. })
    ) {
        for (from, _) in back_edges {
            if let Some(block) = cfg.get(*from) {
                if let Some(succ) = block.successors().into_iter().find(|s| !body.contains(s)) {
                    return Some(succ);
                }
            }
        }
    }
    if let Some(block) = cfg.get(header) {
        for succ in block.successors() {
            if !body.contains(&succ) {
                return Some(succ);
            }
        }
    }

    // The test at the back edge decides the loop. Another way out of the body is a
    // `return` or a `break` inside it, and taken for the exit, `break` went there.
    for (from, _) in back_edges {
        if let Some(block) = cfg.get(*from) {
            if let Some(succ) = block.successors().into_iter().find(|s| !body.contains(s)) {
                return Some(succ);
            }
        }
    }

    for &block_id in body {
        if let Some(block) = cfg.get(block_id) {
            for succ in block.successors() {
                if !body.contains(&succ) {
                    return Some(succ);
                }
            }
        }
    }

    None
}

struct Dominators {
    at: HashMap<BlockId, usize>,
    // By block index, one bit per block that dominates it.
    of: Vec<Vec<u64>>,
}

impl Dominators {
    fn dominates(&self, by: BlockId, block: BlockId) -> bool {
        let (Some(&by), Some(&block)) = (self.at.get(&by), self.at.get(&block)) else {
            return false;
        };
        self.of[block][by / 64] >> (by % 64) & 1 == 1
    }
}

// Where each block is entered from. Gathered once: `CFG::predecessors` reads every
// block for each one asked about, which in a module of 3,000 blocks is most of the work.
fn entered_from(cfg: &CFG) -> BTreeMap<BlockId, Vec<BlockId>> {
    let mut out: BTreeMap<BlockId, Vec<BlockId>> = BTreeMap::new();
    for block in cfg.blocks() {
        for succ in block.successors() {
            let from = out.entry(succ).or_default();
            if from.last() != Some(&block.id) {
                from.push(block.id);
            }
        }
    }
    // Exception catch blocks are entered from outside normal control flow (the
    // exception edge is not a CFG successor), so they have no normal predecessors.
    // They are entered from the blocks of their protected range, which is where
    // their dominators come from. As roots of their own, the block a catch rejoins
    // was dominated by nothing above the `try`: in `for (...) { try { } catch { } }`
    // the header did not dominate the latch, the back edge went unseen, and the loop
    // was lost. Likewise in `while (true) { try { return f(); } catch { } }` the catch
    // is the only way back to the header, and the `try` was no part of its loop.
    let catches: BTreeSet<BlockId> = cfg
        .exception_handlers
        .iter()
        .map(|h| h.catch_block)
        .collect();
    for catch in catches {
        out.entry(catch)
            .or_default()
            .extend(cfg.exception_edge_sources(catch));
    }
    out
}

fn compute_dominators(cfg: &CFG, from: &BTreeMap<BlockId, Vec<BlockId>>) -> Dominators {
    let ids: Vec<BlockId> = cfg.block_ids().collect();
    let at: HashMap<BlockId, usize> = ids.iter().enumerate().map(|(i, id)| (*id, i)).collect();
    // Left with the degenerate "all blocks" set, a catch's outgoing edge
    // (`catch -> return`) would look like a back edge. One with no range is a root.
    let catches: BTreeSet<BlockId> = cfg
        .exception_handlers
        .iter()
        .map(|h| h.catch_block)
        .collect();
    let is_root = |id: &BlockId| {
        *id == cfg.entry || catches.contains(id) && cfg.exception_edge_sources(*id).is_empty()
    };
    let words = ids.len().div_ceil(64);
    let only = |i: usize| {
        let mut set = vec![0u64; words];
        set[i / 64] |= 1 << (i % 64);
        set
    };
    let mut of: Vec<Vec<u64>> = (ids.iter().enumerate())
        .map(|(i, id)| {
            if is_root(id) {
                only(i)
            } else {
                vec![!0; words]
            }
        })
        .collect();

    // Fixed-point iteration
    let order = cfg.reverse_postorder();
    let reached: HashSet<BlockId> = order.iter().copied().collect();
    let rest = catches.iter().filter(|id| !reached.contains(id));
    let order: Vec<(usize, Vec<usize>)> = (order.iter().chain(rest))
        .filter(|id| !is_root(id))
        .filter_map(|id| {
            let from = from.get(id)?.iter().filter_map(|p| at.get(p).copied());
            Some((*at.get(id)?, from.collect::<Vec<_>>()))
        })
        .filter(|(_, from)| !from.is_empty())
        .collect();
    let mut changed = true;
    while changed {
        changed = false;
        for (block, from) in &order {
            let mut new = of[from[0]].clone();
            for pred in &from[1..] {
                new.iter_mut().zip(&of[*pred]).for_each(|(a, b)| *a &= b);
            }
            new[block / 64] |= 1 << (block % 64);
            if new != of[*block] {
                changed = true;
                of[*block] = new;
            }
        }
    }
    Dominators { at, of }
}

#[cfg(test)]
mod tests {
    use super::*;

    // `entry -> body <-> body -> tail`, and a block nothing reaches that jumps to `tail`:
    // one loop, and `tail` is not its header.
    #[test]
    fn a_jump_out_of_an_unreachable_block_is_no_back_edge() {
        let mut cfg = CFG::new();
        let body = cfg.create_block();
        let tail = cfg.create_block();
        let dead = cfg.create_block();
        let entry = cfg.entry;
        let mut end = |b: BlockId, t: Terminator| cfg.get_mut(b).unwrap().set_terminator(t);
        end(entry, Terminator::Jump(body));
        end(
            body,
            Terminator::Branch {
                condition: crate::ir::Expression::constant(crate::ir::Constant::Bool(true)),
                true_target: body,
                false_target: tail,
            },
        );
        end(tail, Terminator::Return(None));
        end(dead, Terminator::Jump(tail));
        let headers: Vec<BlockId> = detect_loops(&cfg).iter().map(|l| l.header).collect();
        assert_eq!(headers, vec![body]);
    }
}
