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
    AssignTarget, Binding, BlockId, Expression, OpenCopy, PropertyKey, Statement, Terminator, CFG,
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
    drop_offsets_in_machinery(cfg);

    // `yield*`, lowered to a loop of delegated yields, first.
    let super::yield_star::Lifted {
        count: delegations,
        mut sides,
        dead,
    } = super::yield_star::lift_yield_star(cfg);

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

    // A generator whose only yields were `yield*`, or with none at all (an `async`
    // function that never awaits), still has its entry's resume check to drop.
    // One with a suspension that matched nothing above keeps its machine whole.
    let suspends = cfg.blocks().any(|b| {
        b.statements
            .iter()
            .any(|s| matches!(s, Statement::Comment(c) if c.starts_with("__yield_point__:")))
    });
    if yield_blocks.is_empty() && delegations == 0 && suspends {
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
                if !dead.contains(&block_id) {
                    sides.extend(returned.map(|r| (r, block_id)));
                }
            }
        }
    }
    // The loops of the `yield*`s are dead but not gone: no way into what follows.
    let mut live = cfg.clone();
    for &id in &dead {
        if let Some(b) = live.get_mut(id) {
            b.statements.clear();
            b.set_terminator(Terminator::Return(None));
        }
    }
    // Those that go on with the function and never return: read here, so no copy.
    let jumping = mark_jumping_finallys(cfg, &live, &sides);
    sides.retain(|s| !jumping.contains(s));
    cfg.finally_sides = super::finally_match::v96_sides(&live, &sides);
    let held = finally_copies(&live, &sides, true);
    cfg.finally_copies = held.into_iter().map(|c| c.code).collect();
    cfg.finally_copies_open = finally_copies(&live, &sides, false);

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

// `graphviz` puts a comment before every instruction. The blocks a generator is
// read from are told by what comes first or last in them, so there they go.
fn drop_offsets_in_machinery(cfg: &mut CFG) {
    let machinery = |s: &Statement| match s {
        Statement::Comment(c) => c == "StartGenerator" || c.starts_with("__yield_point__:"),
        Statement::Assign { value, .. } => is_resume_call(value),
        _ => false,
    };
    let ids: Vec<BlockId> = cfg.block_ids().collect();
    for id in ids {
        if let Some(b) = cfg.get_mut(id) {
            if b.statements.iter().any(machinery) {
                b.statements
                    .retain(|s| !matches!(s, Statement::Comment(c) if c.starts_with('@')));
            }
        }
    }
}

// First in the catch of a `finally` that leaves by a jump, for `fold_jumping`.
pub(crate) const JUMPING_FINALLY: &str = "a finally that jumps";

// `try { … yield … } finally { …; break }` drops what the `try` was left with, an error or
// a `.return()`: hermesc's catch rethrows nothing, and each `.return` side does what the
// catch does and goes on with the function. Marks those catches; the sides are given back.
// A catch of the source's differs: a `.return` side returns past it.
fn mark_jumping_finallys(
    cfg: &mut CFG,
    live: &CFG,
    sides: &[(BlockId, BlockId)],
) -> Vec<(BlockId, BlockId)> {
    let mut catches: Vec<BlockId> = live
        .exception_handlers
        .iter()
        .map(|h| h.catch_block)
        .collect();
    catches.sort_unstable();
    catches.dedup();
    let mut jumping = Vec::new();
    for catch in catches {
        let tried = live.exception_edge_sources(catch);
        let own: Vec<_> = sides.iter().filter(|(_, y)| tried.contains(y)).collect();
        if own.is_empty()
            || !own
                .iter()
                .all(|(side, _)| *side != catch && same_way(live, *side, catch, true, 16))
        {
            continue;
        }
        jumping.extend(own.into_iter().copied());
        if let Some(b) = cfg.get_mut(catch) {
            b.statements
                .insert(0, Statement::Comment(JUMPING_FINALLY.to_string()));
        }
    }
    jumping
}

// Whether the blocks from `a` and from `b` do the same and come to the same block. With
// `caught`, `b` is a catch, whose first statement takes the error. A `return` or a `throw`
// of its own on the way is no such place.
fn same_way(cfg: &CFG, a: BlockId, b: BlockId, caught: bool, left: usize) -> bool {
    // Past blocks that only jump.
    let settle = |mut id: BlockId| {
        for _ in 0..8 {
            match cfg.get(id) {
                Some(b)
                    if b.statements
                        .iter()
                        .all(|s| matches!(s, Statement::Comment(_))) =>
                {
                    match b.terminator {
                        Terminator::Jump(next) => id = next,
                        _ => break,
                    }
                }
                _ => break,
            }
        }
        id
    };
    let (a, b) = (settle(a), if caught { b } else { settle(b) });
    if a == b {
        return true;
    }
    let (Some(x), Some(y)) = (cfg.get(a), cfg.get(b)) else {
        return false;
    };
    let does = |s: &&Statement| !matches!(s, Statement::Comment(_));
    if left == 0
        || !x.statements.iter().filter(does).eq(y
            .statements
            .iter()
            .filter(does)
            .skip(usize::from(caught)))
    {
        return false;
    }
    let same = |a: BlockId, b: BlockId| same_way(cfg, a, b, false, left - 1);
    match (&x.terminator, &y.terminator) {
        (Terminator::Jump(a), Terminator::Jump(b)) => same(*a, *b),
        (
            Terminator::Branch {
                condition: c,
                true_target: at,
                false_target: af,
            },
            Terminator::Branch {
                condition: d,
                true_target: bt,
                false_target: bf,
            },
        ) => c == d && same(*at, *bt) && same(*af, *bf),
        _ => false,
    }
}

// What each `.return` side runs before it returns the value sent in: the
// copies of the `finally`s around that `yield`, for `fold_finally`. Nothing for
// a side that only returns. hermesc hoists constants and parameter copies to
// the entry, so a register every write of which loads the same one reads as
// that (and `globalThis` likewise). A side `side_region` cannot read gives a
// copy no `finally` matches, so the function keeps its catch-and-rethrow rather
// than fold half its sides.
// Where the registers of a `.return` side's copy are numbered from: past any
// the body uses.
const FRESH: u32 = 1 << 24;

//
// A register written more than once can also be a variable of the function's,
// which the `finally` reads as one (`finally { if (failed) throw error }`, where
// nothing has failed on the way to this `yield`): with `held` off, one that
// holds a constant there stays the register it is.
fn finally_copies(cfg: &CFG, sides: &[(BlockId, BlockId)], held: bool) -> Vec<OpenCopy> {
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
    // A register copied from another (`Mov r3, r0`) reads through to that
    // one's load, at the copy. Where paths join, every way in must agree.
    // Ok(None): only ways already walked, round a loop.
    fn before(
        cfg: &CFG,
        sides: &[(BlockId, BlockId)],
        r: u32,
        at: BlockId,
        seen: &mut std::collections::HashSet<(u32, BlockId)>,
    ) -> Result<Option<Expression>, ()> {
        if !seen.insert((r, at)) {
            return Ok(None);
        }
        let b = cfg.get(at).ok_or(())?;
        let mut r = r;
        for s in b.statements.iter().rev() {
            if let Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(t)),
                value,
            } = s
            {
                if *t != r {
                    continue;
                }
                match value {
                    Expression::Value(Value::Constant(_) | Value::Parameter(_) | Value::Global) => {
                        return Ok(Some(value.clone()))
                    }
                    Expression::Value(Value::Binding(Binding::Register(src))) => r = *src,
                    _ => return Err(()),
                }
            }
        }
        let mut preds = cfg.predecessors(at);
        // A side, for a `yield` in it: from the `yield` it is the side of, the
        // branch to it being cut by now.
        preds.extend(sides.iter().filter(|(s, _)| *s == at).map(|&(_, y)| y));
        if preds.is_empty() {
            // A catch: from anywhere in what it protects, so where nothing in
            // there writes `r`, from the ways in.
            let protected = cfg.exception_edge_sources(at);
            for &p in &protected {
                let writes = |s: &Statement| {
                    matches!(s, Statement::Assign {
                        target: AssignTarget::Binding(Binding::Register(t)), ..
                    } if *t == r)
                };
                if cfg.get(p).ok_or(())?.statements.iter().any(writes) {
                    return Err(());
                }
                let ins = cfg.predecessors(p);
                preds.extend(ins.into_iter().filter(|b| !protected.contains(b)));
            }
            preds.sort_unstable();
            preds.dedup();
        }
        if preds.is_empty() {
            return Err(());
        }
        let mut found: Option<Expression> = None;
        for p in preds {
            let Some(v) = before(cfg, sides, r, p, seen)? else {
                continue;
            };
            if found.as_ref().is_some_and(|f| *f != v) {
                return Err(());
            }
            found = Some(v);
        }
        Ok(found)
    }
    let found = |r: u32, from: BlockId| {
        before(cfg, sides, r, from, &mut Default::default())
            .ok()
            .flatten()
    };
    let before = |r: u32, from: BlockId| {
        found(r, from).filter(|v| held || !matches!(v, Expression::Value(Value::Constant(_))))
    };
    struct Subst<'m> {
        loads: &'m BTreeMap<u32, Option<Expression>>,
        // Registers written on the side, each write numbered afresh as the
        // SSA'd body has it: two copies differ in reuse, not in what they do.
        defined: &'m BTreeMap<u32, u32>,
        // Of those, the plain copies of this block: read as what they copy, as
        // the body's are by now.
        copied: &'m BTreeMap<u32, Expression>,
        before: &'m dyn Fn(u32) -> Option<Expression>,
        found: &'m dyn Fn(u32) -> Option<Expression>,
    }
    impl MutVisitor for Subst<'_> {
        fn visit_expression(&mut self, e: &mut Expression) {
            // The `this` of a plain call is `undefined` in some register, and what `x == null` or
            // `n > 0` compares with is in one: not a variable's.
            use crate::ir::{BinaryOp, Constant};
            let held = match e {
                Expression::Call { arguments, .. } => {
                    arguments.first_mut().map(|this| (this, true))
                }
                Expression::Binary {
                    op:
                        BinaryOp::Eq
                        | BinaryOp::Neq
                        | BinaryOp::StrictEq
                        | BinaryOp::StrictNeq
                        | BinaryOp::Lt
                        | BinaryOp::Le
                        | BinaryOp::Gt
                        | BinaryOp::Ge,
                    right,
                    ..
                } => Some((right.as_mut(), false)),
                _ => None,
            };
            if let Some((at, this)) = held {
                if let Expression::Value(Value::Binding(Binding::Register(r))) = at {
                    let own = |v: &Expression| match v {
                        Expression::Value(Value::Constant(Constant::Undefined)) => this,
                        Expression::Value(Value::Constant(
                            Constant::Null | Constant::Integer(_) | Constant::Number(_),
                        )) => !this,
                        _ => false,
                    };
                    if !self.defined.contains_key(r) {
                        if let Some(v) = (self.found)(*r).filter(own) {
                            *at = v;
                        }
                    }
                }
            }
            if let Expression::Value(Value::Binding(Binding::Register(r))) = e {
                if let Some(&n) = self.defined.get(r) {
                    *r = n;
                    if let Some(v) = self.copied.get(&n) {
                        *e = v.clone();
                    }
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
    for &(side, yielded) in sides {
        let known = std::cell::RefCell::new(BTreeMap::new());
        let back = |r: u32| {
            let v = before(r, yielded);
            if v.is_none() {
                if let Some(v) = found(r, yielded) {
                    known.borrow_mut().insert(r, v);
                }
            }
            v
        };
        let found = |r: u32| found(r, yielded);
        let copy = side_region(cfg, side).map(|mut region| {
            drop_iterator_closes(&mut region);
            // Each write numbered afresh, in block order, reads after it
            // renamed to match.
            let mut defined: BTreeMap<u32, u32> = BTreeMap::new();
            let mut n = 0;
            // What the side loads once and reads in later blocks: past a `yield`
            // of a `finally`, or in the next `finally` out.
            let mut writes: BTreeMap<u32, usize> = BTreeMap::new();
            for s in region.blocks().flat_map(|b| &b.statements) {
                if let Statement::Assign {
                    target: AssignTarget::Binding(Binding::Register(r)),
                    ..
                } = s
                {
                    *writes.entry(*r).or_default() += 1;
                }
            }
            let mut steady: BTreeMap<u32, Expression> = BTreeMap::new();
            let ids: Vec<BlockId> = region.block_ids().collect();
            for id in ids {
                let Some(b) = region.get_mut(id) else {
                    continue;
                };
                let mut copied = steady.clone();
                for s in b.statements.iter_mut() {
                    let mut subst = Subst {
                        loads: &loads,
                        defined: &defined,
                        copied: &copied,
                        before: &back,
                        found: &found,
                    };
                    match s {
                        Statement::Assign {
                            target: AssignTarget::Binding(Binding::Register(r)),
                            value,
                        } => {
                            subst.visit_expression(value);
                            if matches!(
                                value,
                                Expression::Value(
                                    Value::Parameter(_)
                                        | Value::Global
                                        | Value::Binding(Binding::Register(_))
                                )
                            ) {
                                copied.insert(FRESH + n, value.clone());
                                if writes.get(r) == Some(&1)
                                    && !matches!(value, Expression::Value(Value::Binding(_)))
                                {
                                    steady.insert(FRESH + n, value.clone());
                                }
                            }
                            defined.insert(*r, FRESH + n);
                            *r = FRESH + n;
                            n += 1;
                        }
                        other => subst.visit_statement(other),
                    }
                }
                if let Terminator::Branch { condition, .. }
                | Terminator::Throw(condition)
                | Terminator::Return(Some(condition)) = &mut b.terminator
                {
                    Subst {
                        loads: &loads,
                        defined: &defined,
                        copied: &copied,
                        before: &back,
                        found: &found,
                    }
                    .visit_expression(condition);
                }
            }
            region
        });
        let copy = copy.and_then(|region| {
            let mut out = crate::analysis::structure::probe(|| {
                crate::analysis::StructureAnalysis::analyze(&region)
                    .root
                    .to_statements(&region)
            });
            out = crate::transforms::generator::machine_cfg::throws_first(out);
            crate::transforms::generator::machine_cfg::end_of_side(&mut out).then_some(out)
        });
        let code = match copy {
            Some(out) if out.iter().all(|s| matches!(s, Statement::Comment(_))) => continue,
            Some(out) => out,
            None => unreadable(),
        };
        let known = known.into_inner();
        copies.push(OpenCopy { code, known });
    }
    copies
}

// The `IteratorClose`s of a `.return` side: what leaving a `for...of` or an array
// pattern does, not a `finally` of the source, and the loop prints with it. Only
// that opcode is a bare `rN.return()` here (a call of the source's writes its
// result), and only one opened before the `yield` closes what the body steps.
fn drop_iterator_closes(region: &mut CFG) {
    let written: std::collections::HashSet<u32> = region
        .blocks()
        .flat_map(|b| &b.statements)
        .filter_map(|s| match s {
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(r)),
                ..
            } => Some(*r),
            _ => None,
        })
        .collect();
    let closes = |s: &Statement| {
        let Statement::Expr(Expression::Call { callee, arguments }) = s else {
            return false;
        };
        let Expression::Member {
            object,
            property: PropertyKey::Ident(name),
            ..
        } = callee.as_ref()
        else {
            return false;
        };
        arguments.is_empty()
            && name == "return"
            && matches!(object.as_ref(), Expression::Value(crate::ir::Value::Binding(Binding::Register(r))) if !written.contains(r))
    };
    let ids: Vec<BlockId> = region.block_ids().collect();
    for id in ids {
        if let Some(b) = region.get_mut(id) {
            b.statements.retain(|s| !closes(s));
        }
    }
}

// The blocks a `.return` side runs, on their own, comments gone: one `return` of the
// value sent in, made `return;`, or those of a `finally` that returns. None otherwise. A `yield` in it (a `finally` that suspends)
// runs on to what follows it, as in the body: the side of its own that a
// `.return()` there takes is one more of `finally_copies`. A `try` in it is the
// side's own where all it protects is: a `try` around the `yield` protects the
// body too, and its catch is not this side's to run.
fn side_region(cfg: &CFG, side: BlockId) -> Option<CFG> {
    let mut region = cfg.clone();
    region.entry = side;
    region.exception_handlers.clear();
    // A catch can hold a `try` of its own: until nothing is added.
    loop {
        let live: std::collections::HashSet<BlockId> =
            region.reverse_postorder().into_iter().collect();
        let known = region.exception_handlers.len();
        let own = |catch: BlockId| {
            let from = cfg.exception_edge_sources(catch);
            !from.is_empty() && from.iter().all(|b| live.contains(b))
        };
        region.exception_handlers = cfg
            .exception_handlers
            .iter()
            .filter(|h| own(h.catch_block))
            .cloned()
            .collect();
        if region.exception_handlers.len() == known {
            break;
        }
    }
    region.retain_reachable();
    if region.block_count() > 32 {
        return None;
    }
    let (mut returns, mut own) = (0, 0);
    let ids: Vec<BlockId> = region.block_ids().collect();
    for id in ids {
        let sent = match &region.get(id)?.terminator {
            Terminator::Return(Some(v)) => sent_in(&region, id, v),
            _ => false,
        };
        let b = region.get_mut(id)?;
        b.statements.retain(|s| !matches!(s, Statement::Comment(_)));
        match &b.terminator {
            // Thrown from the `finally`, on this side as on the others.
            Terminator::Jump(_) | Terminator::Branch { .. } | Terminator::Throw(_) => {}
            Terminator::Return(_) if sent => {
                returns += 1;
                b.set_terminator(Terminator::Return(None));
            }
            // A `return` of the `finally`'s own, which drops the value sent in.
            Terminator::Return(Some(_)) => own += 1,
            _ => return None,
        }
    }
    (returns == 1 || returns == 0 && own > 0).then_some(region)
}

// Whether `value`, returned from block `at` of a side, is what the side was entered
// with: no write in it reaches the return, but for copies of what it was entered with.
fn sent_in(region: &CFG, at: BlockId, value: &Expression) -> bool {
    use crate::ir::Value;
    let Expression::Value(Value::Binding(Binding::Register(r))) = value else {
        return false;
    };
    let mut seen = std::collections::HashSet::new();
    let mut work = vec![(at, *r)];
    while let Some((id, mut r)) = work.pop() {
        if !seen.insert((id, r)) {
            continue;
        }
        let Some(b) = region.get(id) else {
            return false;
        };
        for s in b.statements.iter().rev() {
            match s {
                Statement::Assign {
                    target: AssignTarget::Binding(Binding::Register(t)),
                    value,
                } if *t == r => match value {
                    Expression::Value(Value::Binding(Binding::Register(from))) => r = *from,
                    _ => return false,
                },
                _ => {}
            }
        }
        work.extend(region.predecessors(id).into_iter().map(|p| (p, r)));
    }
    true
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{Constant, Value};

    // `if (gen.resume() returned) return it; else return 1`, with `extra`
    // in the body.
    fn machine(extra: Option<Statement>) -> CFG {
        let mut b = crate::ir::builder::CFGBuilder::new();
        let returned = b.create_block();
        let body = b.create_block();
        let reg = |r| Expression::Value(Value::Binding(Binding::Register(r)));
        b.emit(Statement::Comment("StartGenerator".into()));
        b.emit(Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(0)),
            value: Expression::Call {
                callee: Box::new(Expression::member(reg(1), "resume")),
                arguments: vec![],
            },
        });
        b.emit_branch(reg(1), returned, body);
        b.set_current_block(returned);
        b.emit_return(Some(reg(0)));
        b.set_current_block(body);
        if let Some(extra) = extra {
            b.emit(extra);
        }
        b.emit_return(Some(Expression::constant(Constant::Integer(1))));
        b.finish()
    }

    // An `async` function that never awaits printed `obj.resume()` with an
    // undeclared `obj`.
    #[test]
    fn a_generator_that_never_suspends_drops_its_resume_check() {
        let mut cfg = machine(None);
        transform_generator_cfg(&mut cfg);
        let entry = cfg.entry_block();
        assert!(entry.statements.is_empty(), "{:?}", entry.statements);
        assert!(matches!(entry.terminator, Terminator::Jump(_)));
    }

    // `graphviz`: a comment before each instruction, the marker's `Ret` too.
    #[test]
    fn offset_comments_do_not_hide_a_yield() {
        let mut b = crate::ir::builder::CFGBuilder::new();
        let resumed = b.create_block();
        let reg = |r| Expression::Value(Value::Binding(Binding::Register(r)));
        for c in [
            "@0000",
            "StartGenerator",
            "@0010",
            "__yield_point__:18",
            "@0016",
        ] {
            b.emit(Statement::Comment(c.into()));
        }
        b.emit_return(Some(reg(1)));
        b.set_current_block(resumed);
        b.emit_return(None);
        let mut cfg = b.finish();
        cfg.offset_to_block.insert(18, resumed);
        transform_generator_cfg(&mut cfg);
        let entry = cfg.entry_block();
        assert!(matches!(
            entry.statements[..],
            [Statement::Expr(Expression::Yield { .. })]
        ));
        assert!(matches!(entry.terminator, Terminator::Jump(to) if to == resumed));
    }

    // A suspension nothing converted: the machine stays whole.
    #[test]
    fn an_unmatched_suspension_keeps_the_resume_check() {
        let mark = Statement::Comment("__yield_point__:9".into());
        let mut cfg = machine(Some(mark));
        // Not the last statement, so it is not taken for a yield.
        let ids: Vec<BlockId> = cfg.blocks_with_ids().map(|(id, _)| id).collect();
        for id in ids {
            let block = cfg.get_mut(id).unwrap();
            if block.statements.len() == 1 {
                block.statements.push(Statement::Comment("after".into()));
            }
        }
        transform_generator_cfg(&mut cfg);
        assert_eq!(cfg.entry_block().statements.len(), 2);
    }
}
