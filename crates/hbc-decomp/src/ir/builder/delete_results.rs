// `delete` writes whether it succeeded to a register. Most code drops that, and
// the builder's `Statement::Delete` prints the plain statement. No pass takes
// its `result` for a definition, so a read of it found the register's older
// value: lodash's `return hasItem && delete data[key]` returned `hasItem`.
// Where something reads the result, the `delete` becomes the assignment it is.

use crate::ir::{
    AssignTarget, Binding, BlockId, Expression, Statement, Terminator, UnaryOp, Value, Visitor, CFG,
};
use std::collections::HashSet;

pub(super) fn keep_read_results(cfg: &mut CFG) {
    let mut read: Vec<(BlockId, usize)> = Vec::new();
    for (id, block) in cfg.blocks_with_ids() {
        for (i, stmt) in block.statements.iter().enumerate() {
            if let Statement::Delete {
                result: Some(r), ..
            } = stmt
            {
                if read_after(cfg, id, i + 1, *r) {
                    read.push((id, i));
                }
            }
        }
    }
    for (id, i) in read {
        let Some(stmt) = cfg.get_mut(id).and_then(|b| b.statements.get_mut(i)) else {
            continue;
        };
        if let Statement::Delete {
            target,
            result: Some(r),
        } = stmt
        {
            *stmt = Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(*r)),
                value: Expression::unary(UnaryOp::Delete, target.clone()),
            };
        }
    }
}

enum Next {
    Read,
    Written,
    Neither,
}

// Whether some path from statement `from` of `block` reads `reg` before writing it.
fn read_after(cfg: &CFG, block: BlockId, from: usize, reg: u32) -> bool {
    // A block entered at its top is visited once; the first, entered midway, may
    // be reached again through a loop.
    let mut seen: HashSet<BlockId> = HashSet::new();
    let mut work = vec![(block, from)];
    while let Some((id, from)) = work.pop() {
        let Some(b) = cfg.get(id) else { continue };
        // An exception leaves a protected block for its catch from any point.
        for h in &cfg.exception_handlers {
            if h.try_blocks.contains(&id) && seen.insert(h.catch_block) {
                work.push((h.catch_block, 0));
            }
        }
        let mut next = Next::Neither;
        for stmt in b.statements.iter().skip(from) {
            next = step(stmt, reg);
            if !matches!(next, Next::Neither) {
                break;
            }
        }
        match next {
            Next::Read => return true,
            Next::Written => continue,
            Next::Neither => {}
        }
        if terminator_reads(&b.terminator, reg) {
            return true;
        }
        for succ in b.successors() {
            if seen.insert(succ) {
                work.push((succ, 0));
            }
        }
    }
    false
}

struct Reads {
    reg: u32,
    found: bool,
}

impl<'a> Visitor<'a> for Reads {
    fn visit_expression(&mut self, e: &'a Expression) {
        if matches!(e, Expression::Value(Value::Binding(Binding::Register(r))) if *r == self.reg) {
            self.found = true;
        }
        self.walk_expression(e);
    }
}

fn step(stmt: &Statement, reg: u32) -> Next {
    let mut reads = Reads { reg, found: false };
    reads.visit_statement(stmt);
    if reads.found {
        return Next::Read;
    }
    match stmt {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(r)),
            ..
        }
        | Statement::Delete {
            result: Some(r), ..
        } if *r == reg => Next::Written,
        _ => Next::Neither,
    }
}

fn terminator_reads(term: &Terminator, reg: u32) -> bool {
    let mut reads = Reads { reg, found: false };
    match term {
        Terminator::Return(Some(e)) | Terminator::Throw(e) => reads.visit_expression(e),
        Terminator::Branch { condition, .. } => reads.visit_expression(condition),
        Terminator::Switch { value, .. } => reads.visit_expression(value),
        _ => {}
    }
    reads.found
}
