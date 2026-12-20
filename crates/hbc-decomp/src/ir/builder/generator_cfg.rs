// Generator CFG transform: converts SaveGenerator+Ret patterns into yield/await
// at the CFG level, before structure recovery distorts the state machine.
//
// In Hermes generator functions:
// - SaveGenerator writes __yield_point__:N as a comment
// - Ret yields the value (the generator suspends)
// - At offset N, ResumeGenerator reads the resumed value
//
// This pass converts:
//   Block B: [...stmts, Comment("__yield_point__:N")] + Return(val)
// Into:
//   Block B: [...stmts, Assign(result_reg, Yield(val))] + Jump(resume_block)
//
// This makes the yield visible to structure recovery as a regular statement,
// not a return that breaks the control flow.

use crate::ir::{
    AssignTarget, Binding, BlockId, Expression, PropertyKey, Statement, Terminator, CFG,
};
use std::collections::BTreeMap;

pub fn transform_generator_cfg(cfg: &mut CFG) {
    // Check if this function has any generator patterns
    let has_start_gen = cfg.blocks().any(|b| {
        b.statements
            .iter()
            .any(|s| matches!(s, Statement::Comment(c) if c == "StartGenerator"))
    });
    if !has_start_gen {
        return;
    }

    // `yield*`, lowered to a loop of delegated yields, first.
    let delegations = super::yield_star::lift_yield_star(cfg);

    // Build offset → BlockId map for resume targets
    let offset_to_block = cfg.offset_to_block.clone();

    // Collect yield point info: (block_id, yield_value, resume_offset)
    let mut yield_blocks: Vec<(BlockId, Option<Expression>, u32)> = Vec::new();

    for (block_id, block) in cfg.blocks_with_ids() {
        // Check if last statement is __yield_point__:N
        if let Some(Statement::Comment(c)) = block.statements.last() {
            if let Some(addr_str) = c.strip_prefix("__yield_point__:") {
                if let Ok(resume_offset) = addr_str.parse::<u32>() {
                    // Check if terminator is Return(Some(value))
                    if let Terminator::Return(Some(val)) = &block.terminator {
                        yield_blocks.push((block_id, Some(val.clone()), resume_offset));
                    } else if let Terminator::Return(None) = &block.terminator {
                        yield_blocks.push((block_id, None, resume_offset));
                    }
                }
            }
        }
    }

    // A generator whose only yields were `yield*` still has its entry's
    // resume check to drop.
    if yield_blocks.is_empty() && delegations == 0 {
        return;
    }

    // For each resume block, find the ResumeGenerator statement and its result register
    let mut resume_registers: BTreeMap<u32, u32> = BTreeMap::new(); // resume_offset → result_register
    for (&offset, &block_id) in &offset_to_block {
        if let Some(block) = cfg.get(block_id) {
            if let Some(first_stmt) = block.statements.first() {
                if let Statement::Assign {
                    target: AssignTarget::Binding(Binding::Register(reg)),
                    value,
                } = first_stmt
                {
                    if is_resume_call(value) {
                        resume_registers.insert(offset, *reg);
                    }
                }
            }
        }
    }

    // Transform each yield block
    let mut sides: Vec<(BlockId, BlockId)> = Vec::new();
    for (block_id, yield_value, resume_offset) in yield_blocks {
        let resume_block = match offset_to_block.get(&resume_offset) {
            Some(&bid) => bid,
            None => continue,
        };

        let block = match cfg.get_mut(block_id) {
            Some(b) => b,
            None => continue,
        };

        // Remove the __yield_point__ comment
        block.statements.pop();

        // Create the yield expression
        let yield_expr = Expression::Yield {
            value: Box::new(
                yield_value.unwrap_or(Expression::constant(crate::ir::Constant::Undefined)),
            ),
            delegate: false,
        };

        // If there's a resume register, assign the yield result to it
        if let Some(&result_reg) = resume_registers.get(&resume_offset) {
            block.statements.push(Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(result_reg)),
                value: yield_expr,
            });
        } else {
            // No resume result, just emit as expression statement
            block.statements.push(Statement::Expr(yield_expr));
        }

        // Change terminator from Return to Jump to the resume block
        block.set_terminator(Terminator::Jump(resume_block));

        // Remove the ResumeGenerator statement from the resume block
        // and also remove the "is resumed?" branch that follows it
        if let Some(resume_block_data) = cfg.get_mut(resume_block) {
            // The resume block typically starts with:
            //   r_result = gen.resume()  ← already consumed by yield assignment
            //   if (gen) goto completed else goto continue
            // We need to keep just the "continue" path

            // Remove the resume call statement
            if !resume_block_data.statements.is_empty() {
                if let Some(Statement::Assign { value, .. }) = resume_block_data.statements.first()
                {
                    if is_resume_call(value) {
                        resume_block_data.statements.remove(0);
                    }
                }
            }

            // If the terminator is a Branch checking the "is completed" flag,
            // redirect to just the "not completed" (continue) path
            if let Some(next) = not_returned(&resume_block_data.terminator) {
                let returned = resume_block_data
                    .successors()
                    .into_iter()
                    .find(|&b| b != next);
                resume_block_data.set_terminator(Terminator::Jump(next));
                sides.extend(returned.map(|r| (r, block_id)));
            }
        }
    }
    cfg.finally_copies = finally_copies(cfg, &sides);

    // Clean up the StartGenerator comment and initial resume check
    // The entry block typically has: StartGenerator, arg setup, ResumeGenerator, Branch
    // We want to keep the arg setup but remove the generator boilerplate
    let entry_id = cfg.entry;
    if let Some(entry) = cfg.get_mut(entry_id) {
        // Remove StartGenerator comment
        entry
            .statements
            .retain(|s| !matches!(s, Statement::Comment(c) if c == "StartGenerator"));

        // Remove the initial ResumeGenerator (it's the "is being resumed" check)
        let mut resume_idx = None;
        for (i, stmt) in entry.statements.iter().enumerate() {
            if let Statement::Assign { value, .. } = stmt {
                if is_resume_call(value) {
                    resume_idx = Some(i);
                    break;
                }
            }
        }
        if let Some(idx) = resume_idx {
            entry.statements.remove(idx);

            // If the terminator branches on the resume check, skip to the "not resumed" branch
            if let Some(next) = not_returned(&entry.terminator) {
                entry.set_terminator(Terminator::Jump(next));
            }
        }
    }

    // Also remove CompleteGenerator blocks (they just have Return terminators, already handled)

    if delegations > 0 {
        super::yield_star::prune(cfg);
        // Every block is reached by now (the yields are jumps), so what the
        // lifted loops alone read can go.
        super::yield_star::drop_unread_loads(cfg);
    }
}

// What each `.return` side runs before it returns the value sent in: the
// copies of the `finally`s around that `yield`, for `fold_finally`. Nothing for
// a side that only returns. hermesc hoists constants and parameter copies to
// the entry, so a register every write of which loads the same one reads as
// that (and `globalThis` likewise). A side that is not one straight run to a `return` (a branch in the
// `finally`, a `yield` in it) gives a copy no `finally` matches, so the
// function keeps its catch-and-rethrow rather than fold half its sides.
// Where the registers of a `.return` side's copy are numbered from: past any
// the body uses.
const FRESH: u32 = 1 << 24;

fn finally_copies(cfg: &CFG, sides: &[(BlockId, BlockId)]) -> Vec<Vec<Statement>> {
    use crate::ir::{MutVisitor, Value};
    let mut loads: BTreeMap<u32, Option<Expression>> = BTreeMap::new();
    for b in cfg.blocks() {
        for s in &b.statements {
            if let Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(r)),
                value,
            } = s
            {
                let v = matches!(
                    value,
                    Expression::Value(Value::Constant(_) | Value::Parameter(_) | Value::Global)
                )
                .then(|| value.clone());
                let e = loads.entry(*r).or_insert_with(|| v.clone());
                if *e != v {
                    *e = None;
                }
            }
        }
    }
    // The last load of `r` on the way to the `yield` the side resumes, through
    // blocks with one way in: a constant or a parameter, or nothing known.
    let before = |r: u32, from: BlockId| -> Option<Expression> {
        let mut at = from;
        for _ in 0..16 {
            let b = cfg.get(at)?;
            for s in b.statements.iter().rev() {
                if let Statement::Assign {
                    target: AssignTarget::Binding(Binding::Register(t)),
                    value,
                } = s
                {
                    if *t == r {
                        return matches!(
                            value,
                            Expression::Value(
                                Value::Constant(_) | Value::Parameter(_) | Value::Global
                            )
                        )
                        .then(|| value.clone());
                    }
                }
            }
            match cfg.predecessors(at).as_slice() {
                [p] => at = *p,
                _ => return None,
            }
        }
        None
    };
    struct Subst<'m> {
        loads: &'m BTreeMap<u32, Option<Expression>>,
        // Registers written on the side, each write numbered afresh as the
        // SSA'd body has it: two copies differ in reuse, not in what they do.
        defined: &'m BTreeMap<u32, u32>,
        before: &'m dyn Fn(u32) -> Option<Expression>,
    }
    impl MutVisitor for Subst<'_> {
        fn visit_expression(&mut self, e: &mut Expression) {
            if let Expression::Value(Value::Binding(Binding::Register(r))) = e {
                if let Some(&n) = self.defined.get(r) {
                    *r = n;
                    return;
                } else {
                    if let Some(v) = self
                        .loads
                        .get(r)
                        .cloned()
                        .flatten()
                        .or_else(|| (self.before)(*r))
                    {
                        *e = v;
                        return;
                    }
                }
            }
            self.walk_expression(e);
        }
    }
    let unreadable = || vec![Statement::Comment(".return side not read".into())];
    let mut copies = Vec::new();
    'sides: for &(side, yielded) in sides {
        let mut out: Vec<Statement> = Vec::new();
        let mut defined: BTreeMap<u32, u32> = BTreeMap::new();
        let mut at = side;
        for _ in 0..32 {
            let Some(b) = cfg.get(at) else {
                break;
            };
            for s in &b.statements {
                if matches!(s, Statement::Comment(_)) {
                    continue;
                }
                let mut s = s.clone();
                let back = |r: u32| before(r, yielded);
                let mut subst = Subst {
                    loads: &loads,
                    defined: &defined,
                    before: &back,
                };
                match &mut s {
                    Statement::Assign {
                        target: AssignTarget::Binding(Binding::Register(r)),
                        value,
                    } => {
                        subst.visit_expression(value);
                        let n = FRESH + out.len() as u32;
                        defined.insert(*r, n);
                        *r = n;
                    }
                    other => subst.visit_statement(other),
                }
                out.push(s);
            }
            match &b.terminator {
                Terminator::Jump(t) => at = *t,
                Terminator::Return(_) => {
                    if !out.is_empty() {
                        copies.push(out);
                    }
                    continue 'sides;
                }
                _ => break,
            }
        }
        copies.push(unreadable());
    }
    copies
}

// Where a test of ResumeGenerator's "return requested" flag goes when it is
// false. `JmpTrue` jumps away to return and falls through to continue; `JmpFalse`
// tests `!flag`, so there the jump is the one that continues, and taking the other
// side printed `return yield 2` and lost the code after it.
fn not_returned(terminator: &Terminator) -> Option<BlockId> {
    let Terminator::Branch {
        condition,
        true_target,
        false_target,
    } = terminator
    else {
        return None;
    };
    Some(match condition {
        Expression::Unary {
            op: crate::ir::UnaryOp::Not,
            ..
        } => *true_target,
        _ => *false_target,
    })
}

fn is_resume_call(expr: &Expression) -> bool {
    if let Expression::Call { callee, .. } = expr {
        if let Expression::Member {
            property: PropertyKey::Ident(name),
            ..
        } = callee.as_ref()
        {
            return name == "resume";
        }
    }
    false
}
