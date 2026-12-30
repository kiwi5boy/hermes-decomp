// Whether a register is still read past a point of the graph, asked once per write
// moved or dropped while tests are joined (`collapse_tests`).

use super::recovery::BlockRegs;
use crate::ir::{AssignTarget, Binding, BlockId, Expression, Statement, Value, Visitor, CFG};
use crate::transforms::patterns::loops::for_in::{is_index_into, is_object_keys_call};
use std::cell::{OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

// What a block does with each register, by the index of its statements: each
// block is read once however often it is asked about.
struct BlockFacts {
    // The first read; the second leaves out a `for…in` fetch (`is_name_fetch`).
    first_read: HashMap<u32, usize>,
    first_read_but_fetch: HashMap<u32, usize>,
    first_write: HashMap<u32, usize>,
    // The first statement that may throw.
    first_throw: Option<usize>,
    read_at_end: HashSet<u32>,
}

impl BlockFacts {
    fn new(block: &crate::ir::BasicBlock, name_lists: &HashSet<u32>) -> Self {
        let mut facts = BlockFacts {
            first_read: HashMap::new(),
            first_read_but_fetch: HashMap::new(),
            first_write: HashMap::new(),
            first_throw: None,
            read_at_end: HashSet::new(),
        };
        for (i, stmt) in block.statements.iter().enumerate() {
            let mut regs = BlockRegs::default();
            regs.visit_statement(stmt);
            let fetch = !regs.read.is_empty() && is_name_fetch(name_lists, stmt);
            for r in regs.read {
                facts.first_read.entry(r).or_insert(i);
                if !fetch {
                    facts.first_read_but_fetch.entry(r).or_insert(i);
                }
            }
            for r in regs.assigned {
                facts.first_write.entry(r).or_insert(i);
            }
            // `r = f()` leaves `r` as it was when `f` throws.
            let plain = matches!(
                stmt,
                Statement::Assign {
                    target: AssignTarget::Binding(_),
                    value: Expression::Value(_)
                }
            );
            if !plain && facts.first_throw.is_none() {
                facts.first_throw = Some(i);
            }
        }
        let mut end = BlockRegs::default();
        end.visit_end(&block.terminator);
        facts.read_at_end = end.read;
        facts
    }
}

// The `for…in` fetch `keys[r]`: `GetPNameList` wrote `r`, which its lowering doesn't
// say, so what `r` held before is not read.
fn is_name_fetch(name_lists: &HashSet<u32>, stmt: &Statement) -> bool {
    let Statement::Assign {
        value: fetch @ Expression::Member { object, .. },
        ..
    } = stmt
    else {
        return false;
    };
    let Expression::Value(Value::Binding(Binding::Register(keys))) = object.as_ref() else {
        return false;
    };
    is_index_into(fetch, *keys) && name_lists.contains(keys)
}

// The registers holding a `for…in`'s key list.
fn name_lists(cfg: &CFG) -> HashSet<u32> {
    cfg.blocks()
        .flat_map(|b| &b.statements)
        .filter_map(|s| match s {
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(k)),
                value,
            } if is_object_keys_call(value).is_some() => Some(*k),
            _ => None,
        })
        .collect()
}

// The facts of the blocks asked about so far. Whoever changes a block's statements
// or test says so with `forget`.
#[derive(Default)]
pub(super) struct Live {
    blocks: RefCell<HashMap<BlockId, Rc<BlockFacts>>>,
    name_lists: OnceCell<HashSet<u32>>,
}

impl Live {
    pub(super) fn forget(&self, id: BlockId) {
        self.blocks.borrow_mut().remove(&id);
    }

    fn facts(&self, cfg: &CFG, id: BlockId) -> Option<Rc<BlockFacts>> {
        if let Some(facts) = self.blocks.borrow().get(&id) {
            return Some(Rc::clone(facts));
        }
        let lists = self.name_lists.get_or_init(|| name_lists(cfg));
        let facts = Rc::new(BlockFacts::new(cfg.get(id)?, lists));
        self.blocks.borrow_mut().insert(id, Rc::clone(&facts));
        Some(facts)
    }

    // Whether `r` may be read on some path from `from` before it is written. With
    // `handlers`, a block in a `try` goes on to its handler too, which no terminator
    // says.
    pub(super) fn from(&self, cfg: &CFG, from: Vec<BlockId>, r: u32, handlers: bool) -> bool {
        let mut seen = HashSet::new();
        let mut stack = from;
        while let Some(id) = stack.pop() {
            if !seen.insert(id) {
                continue;
            }
            let (Some(block), Some(facts)) = (cfg.get(id), self.facts(cfg, id)) else {
                continue;
            };
            let write = facts.first_write.get(&r).copied();
            // A statement that writes `r` reads and may throw first.
            let by_write = |i: usize| write.is_none_or(|w| i <= w);
            let reads = if handlers {
                &facts.first_read_but_fetch
            } else {
                &facts.first_read
            };
            if reads.get(&r).copied().is_some_and(by_write) {
                return true;
            }
            if handlers && (write.is_none() || facts.first_throw.is_some_and(by_write)) {
                let around = cfg.exception_handlers.iter();
                let around = around.filter(|h| h.try_blocks.contains(&id));
                stack.extend(around.map(|h| h.catch_block));
            }
            if write.is_some() {
                continue;
            }
            if facts.read_at_end.contains(&r) {
                return true;
            }
            stack.extend(block.successors());
        }
        false
    }
}
