// Labelled blocks for the jumps nothing else prints.
//
// An ending two paths reach prints once and is copied to the other path. A long
// one is not copied, nor one outside the `try` the jump leaves, and the jump
// printed as nothing. Where the first reading of a function loses one, it is read
// again with the ending held for after a labelled block, which starts at the block
// that dominates it, and each jump to it is a `break`:
//
//     label0: { if (a) { if (b) break label0; return c; } }
//     ending();
//
// In the IR the block is a loop that runs once, `do { ... } while (!"label0")` with the
// label of a loop, so every pass treats its `break`s and its label as it does a
// loop's; codegen prints the block. It takes a place on the loop stack, which gives
// a `break` or `continue` of a loop around it a label too.

use super::recovery::{reaches, recover_structure};
use super::{LostWay, RecoveryCtx, Structure};
use crate::analysis::loops::LoopInfo;
use crate::ir::{
    expr_uses_register, AssignTarget, Binding, BlockId, CfgExceptionHandler, Constant, Expression,
    Statement, Terminator, UnaryOp, Value, CFG,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

// The jump to `b`, if a labelled block is open for it.
pub(super) fn jump(ctx: &RecoveryCtx<'_>, b: BlockId, falls: bool) -> Option<Structure> {
    let &(_, at) = ctx.labels.iter().rev().find(|(x, _)| *x == b)?;
    Some(if falls {
        Structure::Block(b, vec![])
    } else {
        Structure::Break(Some(format!("label{at}")))
    })
}

// The next ending to open a labelled block for at `at`.
pub(super) fn next(
    ctx: &RecoveryCtx<'_>,
    at: BlockId,
    loop_stack: &[&LoopInfo],
) -> Option<BlockId> {
    ctx.label_at.get(&at)?.iter().copied().find(|b| {
        !ctx.visited.contains(b)
            && !loop_stack.iter().any(|l| l.header == *b || l.exit == Some(*b))
            // Inside a `try` that starts here and holds the ending, once that is open.
            && !ctx.try_starts.get(&at).is_some_and(|hs| {
                hs.iter().any(|h| {
                    !ctx.open_tries.contains(&h.catch_block)
                        && ctx.cfg.exception_edge_sources(h.catch_block).contains(b)
                })
            })
    })
}

pub(super) fn wrap(
    ctx: &mut RecoveryCtx<'_>,
    at: BlockId,
    ending: BlockId,
    loop_stack: &[&LoopInfo],
) -> Structure {
    let frame = LoopInfo {
        header: BlockId(u32::MAX),
        body: BTreeSet::new(),
        exit: None,
        back_edges: Vec::new(),
        is_do_while: false,
    };
    let place = loop_stack.len();
    let mut stack = loop_stack.to_vec();
    stack.push(&frame);
    ctx.visited.insert(ending);
    ctx.labels.push((ending, place));
    ctx.falls_to.push(Some(ending));
    let body = recover_structure(ctx, at, &stack);
    ctx.falls_to.pop();
    ctx.labels.pop();
    ctx.visited.remove(&ending);
    let mut body = body;
    drop_unreached(&mut body, &mut ctx.unreached);
    let label = format!("label{place}");
    // What the block does before it branches needs no label around it. What the test
    // reads stays by the test, and so do a for-in's keys, where the passes that fold
    // them look.
    let keys = matches!(
        ctx.cfg.get(at).map(|b| &b.terminator),
        Some(Terminator::Branch { condition, .. }) if super::loops::tests_undefined(condition)
    );
    let (before, mut body) = match body {
        Structure::Sequence(mut parts)
            if !keys && matches!(parts.first(), Some(Structure::Block(id, _)) if *id == at) =>
        {
            let mut before = parts.remove(0);
            if let Structure::Block(_, statements) = &mut before {
                let fed = feeds_the_test(ctx.cfg, at, statements);
                if fed < statements.len() {
                    parts.insert(0, Structure::Block(at, statements.split_off(fed)));
                }
            }
            (Some(before), Structure::Sequence(parts))
        }
        body => (None, body),
    };
    let block = if jumps_to(&body, &label) {
        Structure::Label(
            label.clone(),
            Box::new(Structure::DoWhile {
                body: Box::new(body),
                condition: runs_once(&label),
            }),
        )
    } else {
        // Holding the ending back was enough: every way falls into it. The jumps
        // of the loop around need no label then.
        if loop_stack.last().is_some_and(|l| !l.body.is_empty()) {
            unlabel(&mut body, &format!("label{}", place - 1), true);
        }
        body
    };
    let after = recover_structure(ctx, ending, loop_stack);
    Structure::Sequence(before.into_iter().chain([block, after]).collect())
}

// Where the run of register assignments the block's test reads starts, at the end of
// `statements`.
fn feeds_the_test(cfg: &CFG, at: BlockId, statements: &[Statement]) -> usize {
    let Some(Terminator::Branch { condition, .. }) = cfg.get(at).map(|b| &b.terminator) else {
        return statements.len();
    };
    let mut read = vec![condition];
    let mut from = statements.len();
    for (i, s) in statements.iter().enumerate().rev() {
        let Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(r)),
            value,
        } = s
        else {
            break;
        };
        if !read.iter().any(|e| expr_uses_register(e, *r)) {
            break;
        }
        read.push(value);
        from = i;
    }
    from
}

// The condition of a labelled block's loop: false, and the label with it, for the
// passes that move statements about and leave the label's comment behind.
pub(crate) fn runs_once(label: &str) -> Expression {
    Expression::unary(
        UnaryOp::Not,
        Expression::Value(Value::Constant(Constant::String(label.into()))),
    )
}

// The label and the body of a labelled block.
pub(crate) fn labelled_block(stmt: &Statement) -> Option<(&str, &[Statement])> {
    let Statement::DoWhile { body, condition } = stmt else {
        return None;
    };
    let Expression::Unary {
        op: UnaryOp::Not,
        operand,
    } = condition
    else {
        return None;
    };
    match operand.as_ref() {
        Expression::Value(Value::Constant(Constant::String(label))) => Some((label, body)),
        _ => None,
    }
}

// Drops what follows a jump and so never runs, noting the blocks dropped. Answers
// whether the end of `tree` can be reached.
pub(super) fn drop_unreached(tree: &mut Structure, dropped: &mut HashSet<BlockId>) -> bool {
    match tree {
        Structure::Break(_) | Structure::Continue(_) | Structure::Return(_) => false,
        Structure::Block(_, stmts) => !matches!(
            stmts.last(),
            Some(
                Statement::Return(_)
                    | Statement::Throw(_)
                    | Statement::Break(_)
                    | Statement::Continue(_)
            )
        ),
        Structure::Sequence(items) => {
            let end = items.iter_mut().position(|i| !drop_unreached(i, dropped));
            if let Some(end) = end {
                items.drain(end + 1..).for_each(|i| i.blocks(dropped));
            }
            end.is_none()
        }
        Structure::If { then_, else_, .. } => {
            let then_ = drop_unreached(then_, dropped);
            drop_unreached(else_, dropped) || then_
        }
        Structure::Label(label, inner) => {
            let once = match inner.as_mut() {
                Structure::DoWhile { body, condition } if *condition == runs_once(label) => {
                    Some(drop_unreached(body, dropped) || jumps_to(body, label))
                }
                _ => None,
            };
            once.unwrap_or_else(|| drop_unreached(inner, dropped))
        }
        Structure::While { body, .. }
        | Structure::DoWhile { body, .. }
        | Structure::For { body, .. } => {
            drop_unreached(body, dropped);
            true
        }
        Structure::Switch { cases, default, .. } => {
            for (_, c) in cases.iter_mut() {
                drop_unreached(c, dropped);
            }
            drop_unreached(default, dropped);
            true
        }
        Structure::TryCatch {
            try_body,
            catch_body,
            ..
        } => {
            let try_ = drop_unreached(try_body, dropped);
            drop_unreached(catch_body, dropped) || try_
        }
    }
}

fn jumps_to(tree: &Structure, label: &str) -> bool {
    match tree {
        Structure::Break(Some(l)) => l == label,
        Structure::Sequence(items) => items.iter().any(|i| jumps_to(i, label)),
        Structure::If { then_, else_, .. } => jumps_to(then_, label) || jumps_to(else_, label),
        Structure::While { body, .. }
        | Structure::DoWhile { body, .. }
        | Structure::For { body, .. }
        | Structure::Label(_, body) => jumps_to(body, label),
        Structure::Switch { cases, default, .. } => {
            cases.iter().any(|(_, c)| jumps_to(c, label)) || jumps_to(default, label)
        }
        Structure::TryCatch {
            try_body,
            catch_body,
            ..
        } => jumps_to(try_body, label) || jumps_to(catch_body, label),
        _ => false,
    }
}

// Takes `label` off the jumps for which it names the innermost loop. A `break`
// in a `switch` keeps it (`breaks`), and all do in a loop further in.
fn unlabel(tree: &mut Structure, label: &str, breaks: bool) {
    let ours = |l: &Option<String>| l.as_deref() == Some(label);
    match tree {
        Structure::Continue(l) if ours(l) => *l = None,
        Structure::Break(l) if breaks && ours(l) => *l = None,
        Structure::Block(_, stmts) => match stmts.last_mut() {
            Some(Statement::Continue(l)) if ours(l) => *l = None,
            Some(Statement::Break(l)) if breaks && ours(l) => *l = None,
            _ => {}
        },
        Structure::Sequence(items) => items.iter_mut().for_each(|i| unlabel(i, label, breaks)),
        Structure::If { then_, else_, .. } => {
            unlabel(then_, label, breaks);
            unlabel(else_, label, breaks);
        }
        Structure::Switch { cases, default, .. } => {
            cases.iter_mut().for_each(|(_, c)| unlabel(c, label, false));
            unlabel(default, label, false);
        }
        Structure::TryCatch {
            try_body,
            catch_body,
            ..
        } => {
            unlabel(try_body, label, breaks);
            unlabel(catch_body, label, breaks);
        }
        _ => {}
    }
}

// One reading of a function.
pub(super) struct Reading {
    pub root: Structure,
    pub lost: Vec<LostWay>,
    // The endings held for later that were copied to a jump and had better not be.
    pub copies: Vec<BlockId>,
}

impl Reading {
    fn cost(&self) -> (usize, usize) {
        (self.lost.len(), self.copies.len())
    }
}

// Whether a held ending is copied at a price: a long one, or one that stores
// variables a closure reads. A second store of those leaves a module's exports and
// its declarations with two places.
pub(super) fn dear(cfg: &CFG, copied: &HashSet<BlockId>) -> bool {
    let mut count = 0;
    copied.iter().filter_map(|b| cfg.get(*b)).any(|b| {
        count += b.statements.len();
        count > 24 || stores_captured(&b.statements)
    })
}

// Whether a copy of these stores anywhere but in registers.
pub(super) fn stores(stmts: &[Statement]) -> bool {
    stmts.iter().any(|s| {
        matches!(s, Statement::Assign { target, .. }
            if !matches!(target, AssignTarget::Binding(Binding::Register(_))))
    })
}

fn stores_captured(stmts: &[Statement]) -> bool {
    stmts.iter().any(|s| {
        matches!(
            s,
            Statement::Assign {
                target: AssignTarget::Binding(Binding::ClosureVar { .. }),
                ..
            }
        )
    })
}

// Reads the function again with the lost endings labelled, until nothing is lost
// or labelling more does not help. None where no reading loses less than the first.
// `met` gets every way a labelled reading lost: labelling one ending can leave its
// merge as the next, which only a loop header of its own gives a place
// (`headers_apart`).
pub(super) fn print_the_rest(
    cfg: &CFG,
    loops: &[LoopInfo],
    first: &Reading,
    ways_out: &BTreeMap<BlockId, Vec<BlockId>>,
    attempt: impl Fn(BTreeMap<BlockId, Vec<BlockId>>) -> Reading,
    met: &mut Vec<LostWay>,
) -> Option<Reading> {
    let order = Order::new(cfg);
    let mut endings: BTreeSet<BlockId> = BTreeSet::new();
    // Those lost with a block of their own too: it starts further out.
    let mut past_loops: BTreeSet<BlockId> = BTreeSet::new();
    let mut best: Option<Reading> = None;
    let mut ways = first.lost.clone();
    let mut copies = first.copies.clone();
    for _ in 0..6 {
        let known = endings.len() + past_loops.len();
        past_loops.extend(ways.iter().map(|w| w.block).filter(|b| endings.contains(b)));
        endings.extend(ways.iter().map(|w| w.block));
        endings.extend(copies.iter().copied());
        if endings.len() + past_loops.len() == known {
            break;
        }
        let mut label_at: BTreeMap<BlockId, Vec<BlockId>> = BTreeMap::new();
        for &b in &endings {
            if let Some(at) = order.place(cfg, loops, b, past_loops.contains(&b)) {
                label_at.entry(at).or_default().push(b);
            }
        }
        for (at, ways) in ways_out {
            let held = label_at.entry(*at).or_default();
            held.extend(ways.iter().filter(|b| !endings.contains(b)));
        }
        outermost_last_run(&order, &mut label_at);
        let read = attempt(label_at);
        ways = read.lost.clone();
        copies = read.copies.clone();
        met.extend(ways.iter().cloned());
        log::trace!(
            target: "structure_label",
            "{}: labelled {endings:?}: lost {:?}, copied {copies:?}",
            super::traced_function(),
            ways.iter().map(|w| (w.block, &w.why)).collect::<Vec<_>>()
        );
        if read.cost() < best.as_ref().unwrap_or(first).cost() {
            best = Some(read);
        }
        if ways.is_empty() && copies.is_empty() {
            break;
        }
    }
    if log::log_enabled!(target: "structure_label", log::Level::Trace) {
        for w in &best.as_ref().unwrap_or(first).lost {
            log::trace!(
                target: "structure_label",
                "{}: {} idom {:?} place {:?} header {} [{}]",
                super::traced_function(),
                w.block,
                order.idom.get(&w.block),
                order.place(cfg, loops, w.block, past_loops.contains(&w.block)),
                loops.iter().any(|l| l.header == w.block),
                w.why
            );
        }
    }
    best
}

// Where the code after a `try` starts, for one with several ways out.
#[derive(Default)]
pub(super) struct WaysOut {
    // Catch block -> the way out that prints straight after its `try`.
    pub after: BTreeMap<BlockId, BlockId>,
    // The other ways out, each after a labelled block around the `try`.
    pub label_at: BTreeMap<BlockId, Vec<BlockId>>,
}

// A `try` ends where its range does. With one way out, or one its `catch` reaches, that is
// where the code after it starts. With more, every one that can throw belongs behind the
// `try`: printed inside, its error ran the `catch`, and a `finally` ran twice. The first
// prints next, the others behind a label.
//
//     label0: { try { if (a()) break label0; b(); } catch { return; } c(); }
//     d();
pub(super) fn ways_out(
    cfg: &CFG,
    loops: &[LoopInfo],
    handlers: &[&CfgExceptionHandler],
) -> WaysOut {
    let mut out = WaysOut::default();
    // A generator's ranges and the copies of its `finally`s are read by the passes that lift it.
    if !cfg.finally_copies.is_empty() {
        return out;
    }
    let mut order: Option<Order> = None;
    for h in handlers.iter().filter(|h| !h.exact_range) {
        let region: HashSet<BlockId> = cfg
            .exception_edge_sources(h.catch_block)
            .into_iter()
            .collect();
        // A `break` or `continue` of a loop around the `try` prints as one.
        let around = |b: BlockId| {
            loops.iter().any(|l| {
                (l.header == b || l.exit == Some(b)) && l.body.contains(&h.try_block_start)
            })
        };
        let catches = |b: BlockId| cfg.exception_handlers.iter().any(|h| h.catch_block == b);
        let ways: BTreeSet<BlockId> = super::recovery::region_exits(cfg, &region, h.catch_block)
            .into_iter()
            .map(|b| super::recovery::past_quiet(cfg, b, &region, &around))
            .filter(|b| !around(*b) && !catches(*b))
            .filter(|b| super::recovery::can_throw_from(cfg, *b, &region))
            .collect();
        if ways.is_empty() {
            continue;
        }
        let order = order.get_or_insert_with(|| Order::new(cfg));
        let known = super::recovery::try_region_exit(cfg, &region, h.catch_block, false);
        let first = ways
            .iter()
            .copied()
            .filter(|b| order.number.contains_key(b))
            .min_by_key(|b| order.number[b]);
        let Some(after) = known.or(first) else {
            continue;
        };
        if known.is_some() && ways.iter().all(|b| *b == after) {
            continue;
        }
        out.after.insert(h.catch_block, after);
        for &way in ways.iter().filter(|b| **b != after) {
            if let Some(at) = order.place(cfg, loops, way, false) {
                let held = out.label_at.entry(at).or_default();
                if !held.contains(&way) {
                    held.push(way);
                }
            }
        }
    }
    if let Some(order) = &order {
        outermost_last_run(order, &mut out.label_at);
    }
    out
}

// The one that runs last goes outermost: the others can fall into it.
fn outermost_last_run(order: &Order, label_at: &mut BTreeMap<BlockId, Vec<BlockId>>) {
    for bs in label_at.values_mut() {
        bs.sort_by_key(|b| std::cmp::Reverse(order.number.get(b).copied()));
    }
}

// `cfg` with an empty header for each loop whose header dominates a lost ending in
// that loop: a labelled block there would go around the whole loop. Only a header
// that stays in the loop either way, or a `switch` on more than one block in it; one
// that tests for the loop's end dominates nothing in it that the block it leads to
// does not.
pub(super) fn headers_apart(cfg: &CFG, loops: &[LoopInfo], lost: &[LostWay]) -> Option<CFG> {
    if lost.is_empty() || super::recovery::is_raw_machine(cfg) {
        return None;
    }
    let order = Order::new(cfg);
    let headers: BTreeSet<BlockId> = lost
        .iter()
        .filter_map(|w| {
            let at = *order.idom.get(&w.block)?;
            let l = loops.iter().find(|l| l.header == at)?;
            let inside = match &cfg.get(at)?.terminator {
                Terminator::Branch {
                    true_target,
                    false_target,
                    ..
                } => l.body.contains(true_target) && l.body.contains(false_target),
                // Its cases can leave the loop as well, with a `return` or a `throw`.
                Terminator::Switch { .. } => {
                    let targets: BTreeSet<BlockId> =
                        cfg.get(at)?.successors().into_iter().collect();
                    targets.intersection(&l.body).count() > 1
                }
                _ => false,
            };
            (inside && w.block != at && l.body.contains(&w.block)).then_some(at)
        })
        .collect();
    if headers.is_empty() {
        return None;
    }
    let mut out = cfg.clone();
    for h in headers {
        let test = out.create_block();
        let header = out.get_mut(h)?;
        let statements = std::mem::take(&mut header.statements);
        let terminator = std::mem::replace(&mut header.terminator, Terminator::Jump(test));
        let block = out.get_mut(test)?;
        block.statements = statements;
        block.terminator = terminator;
        for x in &mut out.exception_handlers {
            if x.try_blocks.contains(&h) {
                x.try_blocks.push(test);
            }
        }
    }
    Some(out)
}

// Reverse postorder numbers and immediate dominators, a throw's way to the
// `catch` counted.
struct Order {
    number: HashMap<BlockId, usize>,
    idom: HashMap<BlockId, BlockId>,
}

impl Order {
    fn new(cfg: &CFG) -> Self {
        let mut next: HashMap<BlockId, Vec<BlockId>> = cfg
            .blocks_with_ids()
            .map(|(id, b)| (id, b.successors()))
            .collect();
        for h in &cfg.exception_handlers {
            for t in &h.try_blocks {
                next.entry(*t).or_default().push(h.catch_block);
            }
        }
        let mut post = Vec::new();
        let mut seen = HashSet::from([cfg.entry]);
        let mut stack = vec![(cfg.entry, 0)];
        while let Some((b, i)) = stack.pop() {
            match next.get(&b).and_then(|n| n.get(i)) {
                Some(&n) => {
                    stack.push((b, i + 1));
                    if seen.insert(n) {
                        stack.push((n, 0));
                    }
                }
                None => post.push(b),
            }
        }
        post.reverse();
        let number: HashMap<BlockId, usize> =
            post.iter().enumerate().map(|(i, b)| (*b, i)).collect();
        let mut before: HashMap<BlockId, Vec<BlockId>> = HashMap::new();
        for b in &post {
            for n in next.get(b).into_iter().flatten() {
                before.entry(*n).or_default().push(*b);
            }
        }
        let mut idom: HashMap<BlockId, BlockId> = HashMap::from([(cfg.entry, cfg.entry)]);
        let meet = |idom: &HashMap<BlockId, BlockId>, mut a: BlockId, mut b: BlockId| {
            while a != b {
                while number[&a] > number[&b] {
                    a = idom[&a];
                }
                while number[&b] > number[&a] {
                    b = idom[&b];
                }
            }
            a
        };
        let mut changed = true;
        while changed {
            changed = false;
            for b in post.iter().skip(1) {
                let mut new = None;
                for p in before.get(b).into_iter().flatten() {
                    if idom.contains_key(p) {
                        new = Some(new.map_or(*p, |n| meet(&idom, n, *p)));
                    }
                }
                if let Some(new) = new {
                    changed |= idom.insert(*b, new) != Some(new);
                }
            }
        }
        Self { number, idom }
    }

    fn dominates(&self, a: BlockId, mut b: BlockId) -> bool {
        while self.number[&b] > self.number[&a] {
            b = self.idom[&b];
        }
        a == b
    }

    // Where the labelled block before `ending` starts: at its immediate dominator,
    // or at the outermost `try` around that which the ending is not in, or (`past_loops`) a
    // loop whose exit runs on to it: a search loop's `break` and its end can meet past the loop
    // with only a test in the loop above both (React's search for a Suspense boundary).
    fn place(
        &self,
        cfg: &CFG,
        loops: &[LoopInfo],
        ending: BlockId,
        past_loops: bool,
    ) -> Option<BlockId> {
        // A `catch` is where throws go, not jumps.
        if cfg
            .exception_handlers
            .iter()
            .any(|h| h.catch_block == ending)
        {
            return None;
        }
        let mut at = *self.idom.get(&ending)?;
        for _ in 0..=cfg.exception_handlers.len() + loops.len() {
            let around = loops.iter().find(|l| {
                past_loops
                    && l.header != at
                    && l.body.contains(&at)
                    && !l.body.contains(&ending)
                    && l.exit.is_some_and(|e| {
                        e != ending && reaches(cfg, e, ending, &HashSet::from([l.header]))
                    })
            });
            if let Some(l) = around {
                at = l.header;
                continue;
            }
            let out = cfg.exception_handlers.iter().find(|h| {
                let region = cfg.exception_edge_sources(h.catch_block);
                region.contains(&at)
                    && !region.contains(&ending)
                    && h.try_block_start != at
                    && self.number.contains_key(&h.try_block_start)
                    && self.dominates(h.try_block_start, at)
            });
            match out {
                Some(h) => at = h.try_block_start,
                None => break,
            }
        }
        // A block at a loop's header would go around the whole loop.
        let header = loops
            .iter()
            .any(|l| l.header == at && l.body.contains(&ending));
        (at != ending && !header).then_some(at)
    }
}
