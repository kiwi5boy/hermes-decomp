// L4 (LATER_FIXES_PLAN.md): `yield* x` in a generator hermesc compiled to a
// resumable function (v96), put back from the loop hermesc lowers it to.
//
// ESTreeIRGen's `genYieldStarExpr` emits, for `r = yield* obj`:
//
//     iter = obj[Symbol.iterator](); ensureObject(iter, ...); next = iter.next;
//     received = undefined;
//   H: res = next.call(iter, received); ensureObject(res, "iterator.next() ...");
//      if (res.done) goto E;
//      generatorSetDelegated(); yield res            (resumes at D)
//   catch (e): m = getMethod(iter, "throw"); ... the same with .throw(e) ...
//   D: received = resume(); if (!returning) goto H;
//      m = getMethod(iter, "return"); ... the same with .return(received) ...
//   E: r = res.value
//
// Every yield of the loop resumes at D and is preceded by
// `generatorSetDelegated()`, which nothing else emits. The match is on the
// region's edges, not on each statement: the blocks from H and D (and the
// catch blocks guarding them) up to E are reached from nothing but the setup
// block S, leave for nothing but E (or return, or throw), hold the `throw`
// and `return` arms (`getMethod` of each), and write nothing read past E.
// Then S's tail from the `Symbol.iterator` lookup becomes `r = yield* obj`,
// E loses its `r = r.value`, and the region goes. Any check failing keeps the
// lowered loop.

use crate::ir::{
    AssignTarget, Binding, BlockId, Constant, Expression, PropertyKey, Statement, Terminator,
    Value, Visitor, CFG,
};
use std::collections::{BTreeMap, BTreeSet, HashSet};

// The name of a `HermesBuiltin.name(...)` call.
fn builtin(e: &Expression) -> Option<&str> {
    let Expression::Call { callee, .. } = e else {
        return None;
    };
    let Expression::Member {
        object,
        property: PropertyKey::Ident(name),
        ..
    } = callee.as_ref()
    else {
        return None;
    };
    match object.as_ref() {
        Expression::Member {
            object,
            property: PropertyKey::Ident(h),
            ..
        } if h == "HermesBuiltin"
            && matches!(object.as_ref(), Expression::Value(Value::Global)) =>
        {
            Some(name)
        }
        _ => None,
    }
}

fn reg(e: &Expression) -> Option<u32> {
    match e {
        Expression::Value(Value::Binding(Binding::Register(r))) => Some(*r),
        _ => None,
    }
}

fn assigned_reg(s: &Statement) -> Option<(u32, &Expression)> {
    match s {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(r)),
            value,
        } => Some((*r, value)),
        _ => None,
    }
}

fn yield_point(s: &Statement) -> Option<u32> {
    match s {
        Statement::Comment(c) => c.strip_prefix("__yield_point__:")?.parse().ok(),
        _ => None,
    }
}

// The resume offset of a delegated yield: `generatorSetDelegated();` then the
// yield point, then `return res`.
fn delegated_yield(block: &crate::ir::BasicBlock) -> Option<u32> {
    let n = block.statements.len();
    if n < 2 || !matches!(block.terminator, Terminator::Return(Some(_))) {
        return None;
    }
    let at = yield_point(&block.statements[n - 1])?;
    let (_, v) = assigned_reg(&block.statements[n - 2])?;
    (builtin(v) == Some("generatorSetDelegated")).then_some(at)
}

#[derive(Default)]
struct Regs {
    read: HashSet<u32>,
    written: HashSet<u32>,
}
impl<'a> Visitor<'a> for Regs {
    fn visit_expression(&mut self, e: &'a Expression) {
        if let Some(r) = reg(e) {
            self.read.insert(r);
        }
        self.walk_expression(e);
    }
    fn visit_assign_target(&mut self, t: &'a AssignTarget) {
        if let AssignTarget::Binding(Binding::Register(r)) = t {
            self.written.insert(*r);
            return;
        }
        self.walk_assign_target(t);
    }
}

fn terminator_reads(t: &Terminator, regs: &mut Regs) {
    match t {
        Terminator::Branch { condition: e, .. }
        | Terminator::Throw(e)
        | Terminator::Return(Some(e))
        | Terminator::Switch { value: e, .. } => regs.visit_expression(e),
        _ => {}
    }
}

// Whether `r` may be read on a path from the start of `from` before it is
// written (normal edges only).
fn live_at(cfg: &CFG, from: BlockId, r: u32) -> bool {
    let mut seen = HashSet::new();
    let mut stack = vec![from];
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(b) = cfg.get(id) else { continue };
        let mut killed = false;
        for s in &b.statements {
            let mut regs = Regs::default();
            // `x = flag.resume()` is ResumeGenerator, which writes `flag`.
            if let Some((x, Expression::Call { callee, .. })) = assigned_reg(s) {
                if let Expression::Member {
                    object,
                    property: PropertyKey::Ident(m),
                    ..
                } = callee.as_ref()
                {
                    if m == "resume" && reg(object).is_some() {
                        if x == r || reg(object) == Some(r) {
                            killed = true;
                            break;
                        }
                        continue;
                    }
                }
            }
            regs.visit_statement(s);
            if regs.read.contains(&r) {
                return true;
            }
            if regs.written.contains(&r) {
                killed = true;
                break;
            }
        }
        if killed {
            continue;
        }
        let mut regs = Regs::default();
        terminator_reads(&b.terminator, &mut regs);
        if regs.read.contains(&r) {
            return true;
        }
        stack.extend(b.successors());
        // A yield goes on at its resume block; a throw at the catch guarding it.
        if let Some(at) = b.statements.last().and_then(yield_point) {
            stack.extend(cfg.offset_to_block.get(&at));
        }
        stack.extend(
            cfg.exception_handlers
                .iter()
                .filter(|x| x.try_blocks.contains(&id))
                .map(|x| x.catch_block),
        );
    }
    false
}

// Where a resume block goes when the generator is not being returned from.
fn continue_target(t: &Terminator) -> Option<BlockId> {
    let Terminator::Branch {
        condition,
        true_target,
        false_target,
    } = t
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

// The start, in S, of `k = Symbol; k = k.iterator; m = obj[k]; iter = m(obj)`
// ending at the call that writes `iter`, and `obj`.
fn iterator_setup(s: &[Statement], iter: u32) -> Option<(usize, Expression)> {
    let call = s
        .iter()
        .rposition(|st| assigned_reg(st).is_some_and(|(r, _)| r == iter))?;
    let (_, Expression::Call { callee, arguments }) = assigned_reg(&s[call])? else {
        return None;
    };
    let m = reg(callee)?;
    let [obj] = arguments.as_slice() else {
        return None;
    };
    // `m = obj[k]` right before, `k = ...Symbol.iterator` before that.
    let (mr, mv) = assigned_reg(s.get(call.checked_sub(1)?)?)?;
    let Expression::Member {
        object,
        property: PropertyKey::Computed(index),
        ..
    } = mv
    else {
        return None;
    };
    if mr != m || object.as_ref() != obj {
        return None;
    }
    let k = reg(index)?;
    let mut obj = obj.clone();
    let mut start = call - 1;
    // Back over the writes of `k` that build `Symbol.iterator`, and a constant
    // operand loaded among them (`yield* "ab"`).
    while start > 0 {
        match assigned_reg(&s[start - 1]) {
            Some((r, v @ Expression::Value(Value::Constant(_)))) if Some(r) == reg(&obj) => {
                obj = v.clone();
                start -= 1;
            }
            Some((r, v)) if r == k => {
                let names_symbol = matches!(v, Expression::Value(Value::Global))
                    || matches!(v,
                        Expression::Member { property: PropertyKey::Ident(p), .. }
                            if p == "iterator" || p == "Symbol");
                if !names_symbol {
                    return None;
                }
                start -= 1;
            }
            _ => break,
        }
    }
    if start == call - 1 {
        return None;
    }
    Some((start, obj))
}

// Where a `.return()` during a `yield*` goes on in the generator, with the block that
// now holds the `yield*`: what `finally_copies` reads for a `yield`.
type Sides = Vec<(BlockId, BlockId)>;

// What `lift_yield_star` did.
#[derive(Default)]
pub struct Lifted {
    pub count: usize,
    pub sides: Sides,
    // The blocks of the loops, dead now.
    pub dead: BTreeSet<BlockId>,
}

// Lifts every `yield*` of the function. The loops' blocks
// are left unreachable: resume blocks are reached only through yields until
// those are rewritten, so the caller prunes (`prune`) after that.
pub fn lift_yield_star(cfg: &mut CFG) -> Lifted {
    let mut lifted = Lifted::default();
    // Resume offset -> the delegated yields resuming there.
    let mut by_resume: BTreeMap<u32, Vec<BlockId>> = BTreeMap::new();
    for (id, b) in cfg.blocks_with_ids() {
        if let Some(at) = delegated_yield(b) {
            by_resume.entry(at).or_default().push(id);
        }
    }
    for (at, yields) in by_resume {
        match lift_one(cfg, at, &yields) {
            Ok((sides, dead)) => {
                lifted.count += 1;
                lifted.sides.extend(sides);
                lifted.dead.extend(dead);
            }
            Err(why) => log::trace!(target: "yield_star", "yield* at {at}: kept, {why}"),
        }
    }
    lifted
}

// `v` is a builtin call `name(..., msg)`.
fn builtin_with_message(v: &Expression, name: &str, msg: &str) -> bool {
    builtin(v) == Some(name)
        && matches!(v, Expression::Call { arguments, .. }
            if arguments.iter().any(|a| matches!(a,
                Expression::Value(Value::Constant(Constant::String(m))) if m == msg)))
}

// Where the `return` arm hands over to the generator's own `return`: past
// `getMethod(iter, "return")` when there is none (return what was sent), and
// past `iter.return(v)` when it is done (return its value). hermesc copies the
// generator's return path there, with any `finally` around the `yield*` and
// the `yield`s in it: it belongs to the code around the loop, not the loop.
// Empty unless both are found.
fn return_exits(cfg: &CFG, d: BlockId, h: BlockId) -> BTreeSet<BlockId> {
    let mut exits = BTreeSet::new();
    let Some(db) = cfg.get(d) else {
        return exits;
    };
    let mut seen = BTreeSet::new();
    let mut queue: std::collections::VecDeque<(BlockId, u32)> = std::iter::once(d)
        .chain(db.successors())
        .filter(|&b| b != h)
        .map(|b| (b, u32::from(b != d)))
        .collect();
    while let Some((b, depth)) = queue.pop_front() {
        if depth > 4 || b == h || !seen.insert(b) {
            continue;
        }
        let Some(blk) = cfg.get(b) else {
            continue;
        };
        // The message is a constant, or (v96) a register the block just set.
        const MSG: &str = "iterator.return() did not return an object";
        let mut strings: BTreeMap<u32, &str> = BTreeMap::new();
        let mut checks_return = false;
        for s in &blk.statements {
            let Some((r, v)) = assigned_reg(s) else {
                continue;
            };
            if let Expression::Call { arguments, .. } = v {
                if builtin_with_message(v, "ensureObject", MSG)
                    || (builtin(v) == Some("ensureObject")
                        && arguments
                            .iter()
                            .any(|a| reg(a).and_then(|r| strings.get(&r)) == Some(&MSG)))
                {
                    checks_return = true;
                }
            }
            match v {
                Expression::Value(Value::Constant(Constant::String(m))) => {
                    strings.insert(r, m.as_str());
                }
                _ => {
                    strings.remove(&r);
                }
            }
        }
        if !checks_return {
            queue.extend(blk.successors().into_iter().map(|s| (s, depth + 1)));
            continue;
        }
        let Terminator::Branch {
            true_target,
            false_target,
            ..
        } = &blk.terminator
        else {
            return BTreeSet::new();
        };
        let done: Vec<BlockId> = [*true_target, *false_target]
            .into_iter()
            .filter(|&t| {
                cfg.get(t).is_some_and(|x| {
                    delegated_yield(x).is_none()
                        && matches!(x.statements.first().and_then(assigned_reg),
                            Some((_, Expression::Member { property: PropertyKey::Ident(p), .. })) if p == "value")
                })
            })
            .collect();
        let none: Vec<BlockId> = cfg
            .predecessors(b)
            .into_iter()
            .filter_map(|p| cfg.get(p).map(|pb| (p, pb)))
            .filter(|(_, pb)| {
                matches!(pb.terminator, Terminator::Branch { .. })
                    && pb.statements.iter().any(|s| {
                        assigned_reg(s).is_some_and(|(_, v)| builtin(v) == Some("getMethod"))
                    })
            })
            .flat_map(|(_, pb)| pb.successors())
            .filter(|&t| t != b)
            .collect();
        if done.len() == 1 && none.len() == 1 {
            exits.extend(done);
            exits.extend(none);
        }
        break;
    }
    exits
}

fn lift_one(
    cfg: &mut CFG,
    at: u32,
    yields: &[BlockId],
) -> Result<(Sides, BTreeSet<BlockId>), &'static str> {
    let d = *cfg.offset_to_block.get(&at).ok_or("no resume block")?;
    let h = continue_target(&cfg.get(d).ok_or("no resume block")?.terminator)
        .ok_or("resume does not branch")?;

    // H: `res = next.call(iter, received)`, ..., `if (res.done) goto E`.
    let hb = cfg.get(h).ok_or("no header")?;
    let Terminator::Branch {
        condition,
        true_target: e,
        ..
    } = &hb.terminator
    else {
        return Err("header does not branch");
    };
    let e = *e;
    let done = reg(condition).ok_or("header tests no register")?;
    let (res, iter) = hb
        .statements
        .iter()
        .find_map(|s| match assigned_reg(s)? {
            (r, Expression::Call { arguments, .. }) if arguments.len() == 2 => {
                Some((r, reg(&arguments[0])?))
            }
            _ => None,
        })
        .ok_or("header calls no next")?;
    let tests_done = hb.statements.iter().any(|s| {
        matches!(assigned_reg(s), Some((r, Expression::Member { object, property: PropertyKey::Ident(p), .. }))
            if r == done && p == "done" && reg(object) == Some(res))
    });
    if !tests_done {
        return Err("header does not test res.done");
    }

    // The region: from H and D, and the catch blocks guarding it, up to E.
    let exits = return_exits(cfg, d, h);
    let mut region: BTreeSet<BlockId> = BTreeSet::new();
    let mut stack = vec![h, d];
    loop {
        while let Some(b) = stack.pop() {
            if b == e || exits.contains(&b) || !region.insert(b) {
                continue;
            }
            stack.extend(cfg.get(b).ok_or("missing block")?.successors());
        }
        let catches: Vec<BlockId> = cfg
            .exception_handlers
            .iter()
            .filter(|x| x.try_blocks.iter().any(|b| region.contains(b)))
            .map(|x| x.catch_block)
            .filter(|c| !region.contains(c))
            .collect();
        if catches.is_empty() {
            break;
        }
        // A catch the region's yields lead to is the loop's own only if its
        // whole range is in the region, and it starts the `throw` arm. An
        // outer `try` wraps more, though one piece of its range can lie inside
        // the loop (the table splits it around the inner `try`).
        for c in catches {
            let throw_arm = cfg.get(c).is_some_and(|b| {
                b.statements
                    .iter()
                    .any(|s| assigned_reg(s).is_some_and(|(_, v)| builtin(v) == Some("getMethod")))
            });
            let own = throw_arm
                && cfg
                    .exception_handlers
                    .iter()
                    .filter(|x| x.catch_block == c)
                    .all(|x| x.try_blocks.iter().all(|b| region.contains(b) || *b == e));
            if own {
                stack.push(c);
            }
        }
        if stack.is_empty() {
            break;
        }
    }
    if !yields.iter().all(|y| region.contains(y)) {
        return Err("a delegated yield is outside the region");
    }

    // Edges: in from S (to H) only; out to E, return or throw only; no other
    // yield in it.
    let mut s_block = None;
    let mut arms = BTreeSet::new();
    let mut written: HashSet<u32> = HashSet::new();
    for &b in &region {
        let blk = cfg.get(b).ok_or("missing block")?;
        let mut strings: BTreeMap<u32, String> = BTreeMap::new();
        for s in &blk.statements {
            if let Some(p) = yield_point(s) {
                if p != at {
                    return Err("another yield inside");
                }
            }
            // `getMethod(iter, m)`, `m` a string or a register just set to one.
            if let Some((_, v)) = assigned_reg(s) {
                if builtin(v) == Some("getMethod") {
                    if let Expression::Call { arguments, .. } = v {
                        let name = match arguments.last() {
                            Some(Expression::Value(Value::Constant(Constant::String(m)))) => {
                                Some(m.clone())
                            }
                            Some(a) => reg(a).and_then(|r| strings.get(&r).cloned()),
                            None => None,
                        };
                        // The catch block's lookup is the `throw` arm, its name
                        // often in a register set before the loop.
                        let name = name.or_else(|| {
                            cfg.exception_handlers
                                .iter()
                                .any(|x| x.catch_block == b)
                                .then(|| "throw".to_string())
                        });
                        arms.extend(name);
                    }
                }
            }
            if let Some((r, v)) = assigned_reg(s) {
                match v {
                    Expression::Value(Value::Constant(Constant::String(m))) => {
                        strings.insert(r, m.clone());
                    }
                    _ => {
                        strings.remove(&r);
                    }
                }
            }
            let mut regs = Regs::default();
            regs.visit_statement(s);
            written.extend(regs.written);
        }
        for succ in blk.successors() {
            if succ != e && !region.contains(&succ) && !exits.contains(&succ) {
                return Err("leaves the region");
            }
        }
        for p in cfg.predecessors(b) {
            if region.contains(&p) {
                continue;
            }
            if b != h || s_block.is_some_and(|x| x != p) {
                return Err("entered from outside");
            }
            s_block = Some(p);
        }
    }
    if !arms.contains("throw") || !arms.contains("return") {
        return Err("no throw or return arm");
    }
    for x in &cfg.exception_handlers {
        if region.contains(&x.catch_block) && !x.try_blocks.iter().all(|b| region.contains(b)) {
            return Err("a catch of the region guards more");
        }
    }
    let s_block = s_block.ok_or("no setup block")?;
    if !matches!(cfg.get(s_block).map(|b| &b.terminator), Some(Terminator::Jump(t)) if *t == h) {
        return Err("setup does not jump to the header");
    }

    // E: entered from the region only, starting `r = r.value`.
    if cfg.predecessors(e).iter().any(|p| !region.contains(p)) {
        return Err("result block entered from outside");
    }
    let eb = cfg.get(e).ok_or("no result block")?;
    // `r = last.value`, `last` the loop's copy of its final result (read
    // nowhere else past the loop: it is checked with the loop's writes).
    let result = match eb.statements.first().and_then(assigned_reg) {
        Some((
            r,
            Expression::Member {
                object,
                property: PropertyKey::Ident(p),
                ..
            },
        )) if p == "value" && reg(object).is_some() => r,
        _ => return Err("result block does not read .value"),
    };

    // S's tail, from the iterator lookup.
    let sb = cfg.get(s_block).ok_or("no setup block")?;
    let (start, obj) = iterator_setup(&sb.statements, iter).ok_or("no iterator setup")?;
    // Constants the tail loads for later (hermesc hoists `undefined` and
    // message strings into registers other code reads too): the last write of
    // its register in the tail, and the region does not write it.
    let region_writes = written.clone();
    let mut constants: BTreeMap<u32, Statement> = BTreeMap::new();
    let mut tail_writes: BTreeSet<u32> = BTreeSet::new();
    for s in &sb.statements[start..] {
        let mut regs = Regs::default();
        regs.visit_statement(s);
        // A write ends a kept load of that register, or a copy from it.
        constants.retain(|r, load| {
            !regs.written.contains(r)
                && !matches!(assigned_reg(load), Some((_, Expression::Value(
                    Value::Binding(Binding::Register(src))))) if regs.written.contains(src))
        });
        // A constant, or a copy of a register the loop leaves alone (hermesc
        // parks a loop counter's copy here), holds the same past the loop.
        match assigned_reg(s) {
            Some((r, Expression::Value(Value::Constant(_)))) if !region_writes.contains(&r) => {
                constants.insert(r, s.clone());
            }
            Some((r, Expression::Value(Value::Binding(Binding::Register(src)))))
                if !region_writes.contains(&r)
                    && !region_writes.contains(src)
                    && !tail_writes.contains(src)
                    && *src != result
                    && *src != r =>
            {
                constants.insert(r, s.clone());
            }
            _ => {}
        }
        tail_writes.extend(regs.written.iter().copied());
        written.extend(regs.written);
    }
    written.remove(&result);

    // Rewrite on a copy; keep it if nothing written in the loop is read past it.
    let mut out = cfg.clone();
    {
        let sb = out.get_mut(s_block).ok_or("no setup block")?;
        sb.statements.truncate(start);
        sb.statements.push(Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(result)),
            value: Expression::Yield {
                value: Box::new(obj),
                delegate: true,
            },
        });
        sb.set_terminator(Terminator::Jump(e));
    }
    out.get_mut(e)
        .ok_or("no result block")?
        .statements
        .remove(0);
    out.exception_handlers
        .retain(|x| !region.contains(&x.catch_block));
    for x in &mut out.exception_handlers {
        x.try_blocks.retain(|b| !region.contains(b));
    }
    let mut keep = Vec::new();
    for r in written.iter().copied().collect::<BTreeSet<u32>>() {
        if !live_at(&out, e, r) {
            continue;
        }
        match constants.get(&r) {
            Some(load) => keep.push(load.clone()),
            None => {
                log::trace!(target: "yield_star", "r{r} is read past the loop");
                return Err("a register of the loop is read past it");
            }
        }
    }
    // After the `yield*`: one may reuse the operand's register (`r2 = [1, 2,
    // 3]` then `r2 = undefined`), and the loop writes none of them.
    out.get_mut(s_block)
        .ok_or("no setup block")?
        .statements
        .extend(keep);
    // `r = res.value` of the inner `return()`: the value the generator returns then.
    for &x in &exits {
        if !cfg.predecessors(x).iter().all(|p| region.contains(p)) {
            continue;
        }
        let Some(b) = out.get_mut(x) else { continue };
        let takes_value = matches!(b.statements.first().and_then(assigned_reg),
            Some((_, Expression::Member { object, property: PropertyKey::Ident(p), .. }))
                if p == "value" && reg(object).is_some_and(|r| written.contains(&r)));
        if takes_value {
            b.statements.remove(0);
        }
    }
    *cfg = out;
    let sides = exits.into_iter().map(|x| (x, s_block)).collect();
    Ok((sides, region))
}

// Drops the blocks a lift left unreachable, and every reference to them.
pub fn prune(cfg: &mut CFG) {
    let before: BTreeSet<BlockId> = cfg.block_ids().collect();
    cfg.retain_reachable();
    let after: BTreeSet<BlockId> = cfg.block_ids().collect();
    cfg.offset_to_block.retain(|_, b| after.contains(b));
    let gone: BTreeSet<BlockId> = before.difference(&after).copied().collect();
    for h in &mut cfg.exception_handlers {
        h.try_blocks.retain(|b| !gone.contains(b));
    }
}

// --- the generator machine (v98, v99) ---
//
// LowerGeneratorFunction turns the same loop into states of the step
// function: the iterator, `next`, the received value and the last result live
// in slots; each delegated suspend stores label `k` and returns the inner
// result as is; label `k`'s resume protocol enters a `try` (try state `d`),
// so a `.throw` lands in the catch, which stores the catch label `c` and
// rejoins the dispatch, where label `c` runs the `throw` arm. The region is
// the blocks from the header and the entries of `k` and `c`, up to E.
//
// Rewritten, the delegation is one statement `r = yield* obj` in its setup
// block, the dispatch no longer tests `k` or `c`, and the catch, whose try
// state only the region set, is the machine's own again (it rethrows). The
// machine reader then sees an ordinary machine with a `yield*` in its body.

type SlotId = (u32, u32);

#[derive(Clone, Copy, PartialEq, Debug)]
enum Src {
    Slot(SlotId),
    Int(i32),
    Other,
}

struct Machine<'c> {
    cfg: &'c CFG,
    // Registers with one definition, by what they hold.
    defs: std::collections::HashMap<u32, &'c Expression>,
}

impl<'c> Machine<'c> {
    fn new(cfg: &'c CFG) -> Self {
        let mut defs = std::collections::HashMap::new();
        let mut twice = HashSet::new();
        for b in cfg.blocks() {
            for s in &b.statements {
                if let Some((r, v)) = assigned_reg(s) {
                    if defs.insert(r, v).is_some() {
                        twice.insert(r);
                    }
                }
            }
        }
        for r in twice {
            defs.remove(&r);
        }
        Machine { cfg, defs }
    }

    fn src(&self, e: &Expression) -> Src {
        match e {
            Expression::Value(Value::Binding(Binding::ClosureVar { level, slot, .. })) => {
                Src::Slot((*level, *slot))
            }
            Expression::Value(Value::Constant(Constant::Integer(k))) => Src::Int(*k),
            Expression::Value(Value::Constant(Constant::Number(k)))
                if k.fract() == 0.0 && k.abs() < 1e9 =>
            {
                Src::Int(*k as i32)
            }
            Expression::Value(Value::Binding(Binding::Register(r))) => match self.defs.get(r) {
                Some(d) if reg(d) != Some(*r) => self.src(d),
                _ => Src::Other,
            },
            _ => Src::Other,
        }
    }

    // `e` is the string `want`, or a register holding only it.
    fn string_is(&self, e: &Expression, want: &str) -> bool {
        match e {
            Expression::Value(Value::Constant(Constant::String(s))) => s == want,
            Expression::Value(Value::Binding(Binding::Register(r))) => matches!(
                self.defs.get(r),
                Some(Expression::Value(Value::Constant(Constant::String(s)))) if s == want
            ),
            _ => false,
        }
    }

    // `a === b` on a slot and an integer: (slot, k, target if equal, if not).
    fn test(&self, id: BlockId) -> Option<(SlotId, i32, BlockId, BlockId)> {
        let Terminator::Branch {
            condition:
                Expression::Binary {
                    op: op @ (crate::ir::BinaryOp::StrictEq | crate::ir::BinaryOp::StrictNeq),
                    left,
                    right,
                },
            true_target,
            false_target,
        } = &self.cfg.get(id)?.terminator
        else {
            return None;
        };
        let (s, k) = match (self.src(left), self.src(right)) {
            (Src::Slot(s), Src::Int(k)) | (Src::Int(k), Src::Slot(s)) => (s, k),
            _ => return None,
        };
        Some(if matches!(op, crate::ir::BinaryOp::StrictEq) {
            (s, k, *true_target, *false_target)
        } else {
            (s, k, *false_target, *true_target)
        })
    }

    fn slot_store(&self, s: &Statement) -> Option<(SlotId, Src)> {
        match s {
            Statement::Assign {
                target: AssignTarget::Binding(Binding::ClosureVar { level, slot, .. }),
                value,
            } => Some(((*level, *slot), self.src(value))),
            _ => None,
        }
    }

    // The slots a statement reads.
    fn slots_read(s: &Statement) -> BTreeSet<SlotId> {
        struct R(BTreeSet<SlotId>);
        impl<'a> Visitor<'a> for R {
            fn visit_expression(&mut self, e: &'a Expression) {
                if let Expression::Value(Value::Binding(Binding::ClosureVar {
                    level, slot, ..
                })) = e
                {
                    self.0.insert((*level, *slot));
                }
                self.walk_expression(e);
            }
            fn visit_assign_target(&mut self, t: &'a AssignTarget) {
                if let AssignTarget::Binding(Binding::ClosureVar { .. }) = t {
                    return;
                }
                self.walk_assign_target(t);
            }
        }
        let mut r = R(BTreeSet::new());
        r.visit_statement(s);
        r.0
    }

    // Follows jumps through blocks of only register copies, to at most 8.
    fn through(&self, mut id: BlockId) -> Vec<BlockId> {
        let mut out = vec![id];
        for _ in 0..8 {
            match self.cfg.get(id).map(|b| &b.terminator) {
                Some(Terminator::Jump(t)) if !out.contains(t) => {
                    id = *t;
                    out.push(id);
                }
                _ => break,
            }
        }
        out
    }
}

// A block that calls `ensureObject(res, "iterator.next() ...")` and branches
// on `res.done`: a delegation's header.
fn machine_header(m: &Machine, id: BlockId) -> bool {
    m.cfg.get(id).is_some_and(|b| {
        matches!(b.terminator, Terminator::Branch { .. })
            && b.statements.iter().any(|s| {
                assigned_reg(s).is_some_and(|(_, v)| {
                    builtin(v) == Some("ensureObject")
                        && matches!(v, Expression::Call { arguments, .. }
                            if arguments.last().is_some_and(|a|
                                m.string_is(a, "iterator.next() did not return an object")))
                })
            })
    })
}

// What `lift_machine` made of a step function.
pub struct Delegating {
    pub cfg: CFG,
    // What a `.return()` during a `yield*` goes on to run, one way each: the machine
    // with the `yield*` left for that way, and the block it starts at
    // (`machine_cfg::side_copy` reads it). Or why one could not be told.
    pub sides: Result<Vec<(CFG, BlockId)>, &'static str>,
}

// Lifts every `yield*` of a machine's step function, or none: None when the
// function has none, or when one does not match (the machine stays raw).
pub fn lift_machine(cfg: &CFG, function: u32) -> Option<Delegating> {
    // Cheap first: the message only a `yield*` loop checks results with.
    let mentions = cfg.blocks().any(|b| {
        b.statements.iter().any(|s| {
            assigned_reg(s).is_some_and(|(_, v)| {
                builtin(v) == Some("ensureObject")
                    && matches!(v, Expression::Call { arguments, .. }
                        if arguments.iter().any(|a| matches!(a,
                            Expression::Value(Value::Constant(Constant::String(m)))
                                if m == "iterator.next() did not return an object")))
            })
        })
    });
    if !mentions {
        return None;
    }
    let lifted = lift_loops(cfg, function, None)?;
    let mut sides = Ok(Vec::new());
    for h in headers(cfg) {
        match (&mut sides, ways_out(cfg, h, function)) {
            (Ok(found), Ok(more)) => found.extend(more),
            (Ok(_), Err(why)) => {
                log::trace!(target: "yield_star", "F{function} machine yield* at B{}: .return() unread, {why}", h.0);
                sides = Err(why);
            }
            (Err(_), _) => break,
        }
    }
    Some(Delegating { cfg: lifted, sides })
}

// The header of every `yield*` loop.
fn headers(cfg: &CFG) -> Vec<BlockId> {
    let m = Machine::new(cfg);
    let mut found = cfg.reverse_postorder();
    found.retain(|&b| machine_header(&m, b));
    found
}

// The machine as each way out of a `.return()` during the `yield*` at `h` finds it,
// the other loops lifted.
fn ways_out(cfg: &CFG, h: BlockId, function: u32) -> Result<Vec<(CFG, BlockId)>, &'static str> {
    let rest = lift_loops(cfg, function, Some(h)).ok_or("another yield* is kept")?;
    let m = Machine::new(&rest);
    let (_, exits) = machine_one(&m, h, None)?;
    if exits.is_empty() {
        return Err("no way out of the return arm found");
    }
    let mut ways = Vec::new();
    for x in exits {
        let (mut way, _) = machine_one(&m, h, Some(x))?;
        prune(&mut way);
        ways.push((way, x));
    }
    Ok(ways)
}

// None when a loop other than the one at `but` is kept.
fn lift_loops(cfg: &CFG, function: u32, but: Option<BlockId>) -> Option<CFG> {
    let mut out = cfg.clone();
    let mut lifted = 0;
    loop {
        let m = Machine::new(&out);
        let Some(h) = out
            .reverse_postorder()
            .into_iter()
            .find(|&b| Some(b) != but && machine_header(&m, b))
        else {
            break;
        };
        match machine_one(&m, h, None) {
            Ok((next, _)) => {
                out = next;
                prune(&mut out);
                lifted += 1;
            }
            Err(why) => {
                log::trace!(target: "yield_star", "F{function} machine yield* at B{}: kept, {why}", h.0);
                return None;
            }
        }
        if lifted > 16 {
            return None;
        }
    }
    (lifted > 0 || but.is_some()).then_some(out)
}

// The machine without the loop at `h`, and where its `return` arm leaves it. With
// `way` one of those, the setup goes on there in place of the `yield*`, the value the
// inner `return()` gave being what the outer one was sent.
fn machine_one(
    m: &Machine,
    h: BlockId,
    way: Option<BlockId>,
) -> Result<(CFG, BTreeSet<BlockId>), &'static str> {
    let cfg = m.cfg;
    // The status slot: the entry's guard tests it against 2 or 3.
    let status = match m.test(cfg.entry) {
        Some((s, 2 | 3, _, _)) => s,
        _ => return Err("no status guard"),
    };

    // H: `res = next.call(iter, received)`; `if (res.done) goto E`.
    let hb = cfg.get(h).ok_or("no header")?;
    let Terminator::Branch {
        condition,
        true_target: e,
        false_target: not_done,
    } = &hb.terminator
    else {
        return Err("header does not branch");
    };
    let (e, not_done) = (*e, *not_done);
    let done = reg(condition).ok_or("header tests no register")?;
    let res = match m.defs.get(&done) {
        Some(Expression::Member {
            object,
            property: PropertyKey::Ident(p),
            ..
        }) if p == "done" => reg(object).ok_or("done of no register")?,
        _ => return Err("header does not test res.done"),
    };
    if !matches!(m.defs.get(&res), Some(Expression::Call { arguments, .. }) if arguments.len() == 2)
    {
        return Err("header calls no next");
    }

    // The delegated suspend: label `k` stored on the way to `return res`.
    let mut label = None;
    for b in m.through(not_done) {
        for s in &cfg.get(b).ok_or("missing block")?.statements {
            if let Some((sl, Src::Int(k))) = m.slot_store(s) {
                if sl != status {
                    label = Some((sl, k));
                }
            }
        }
    }
    let (label, k) = label.ok_or("no label store at the suspend")?;

    // The dispatch's tests of the label: where each label enters.
    let mut tests: Vec<(BlockId, i32, BlockId, BlockId)> = Vec::new();
    let mut switches: Vec<BlockId> = Vec::new();
    for id in cfg.block_ids() {
        if let Some((sl, kk, on, off)) = m.test(id) {
            if sl == label {
                tests.push((id, kk, on, off));
            }
        }
        if let Some(Terminator::Switch { value, .. }) = cfg.get(id).map(|b| &b.terminator) {
            if m.src(value) == Src::Slot(label) {
                switches.push(id);
            }
        }
    }
    let entry_of = |want: i32| -> Option<BlockId> {
        if let Some(&(_, _, on, _)) = tests.iter().find(|t| t.1 == want) {
            return Some(on);
        }
        for &sw in &switches {
            if let Some(Terminator::Switch { cases, .. }) = cfg.get(sw).map(|b| &b.terminator) {
                if let Some((_, t)) = cases.iter().find(|(c, _)| m.src(c) == Src::Int(want)) {
                    return Some(*t);
                }
            }
        }
        None
    };
    // The chain's default: the off side of the last test, or the switch's.
    let default = {
        let offs: BTreeSet<BlockId> = tests.iter().map(|t| t.3).collect();
        let ons: BTreeSet<BlockId> = tests.iter().map(|t| t.0).collect();
        let mut d: Vec<BlockId> = offs
            .iter()
            .filter(|b| !ons.contains(b) && !tests.iter().any(|t| m.through(**b).contains(&t.0)))
            .copied()
            .collect();
        for &sw in &switches {
            if let Some(Terminator::Switch { default, .. }) = cfg.get(sw).map(|b| &b.terminator) {
                d.push(*default);
            }
        }
        d
    };
    let entry_k = entry_of(k)
        .or_else(|| (default.len() == 1).then(|| default[0]))
        .ok_or("no entry for the delegated label")?;

    // Label k's protocol enters a try: try state `d` stored there.
    let mut try_slot = None;
    for b in m.through(entry_k) {
        for s in &cfg.get(b).ok_or("missing block")?.statements {
            if let Some((sl, Src::Int(d))) = m.slot_store(s) {
                if sl != status && sl != label && d != 0 {
                    try_slot = Some((sl, d));
                }
            }
        }
        if try_slot.is_some() {
            break;
        }
    }
    let (try_slot, d) = try_slot.ok_or("no try state at the delegated resume")?;

    // The catch: `if (0 === T) rethrow;` then a chain of `T === v` tests,
    // each arm storing a catch label and rejoining the dispatch; the last
    // test's other side is the arm of the one state it does not test.
    let catch = cfg
        .exception_handlers
        .iter()
        .map(|x| x.catch_block)
        .find(|&c| matches!(m.test(c), Some((sl, 0, _, _)) if sl == try_slot))
        .ok_or("no catch testing the try state")?;
    let (_, _, rethrow, mut rest) = m.test(catch).ok_or("no catch test")?;
    // (test block, state, arm)
    let mut chain: Vec<(BlockId, i32, BlockId)> = Vec::new();
    let mut last_test = catch;
    // Through jumps: a test of a loop lifted before this one is a jump to the next.
    // An arm is a jump too, but stores its label.
    let past = |mut b: BlockId| {
        for _ in 0..16 {
            match cfg.get(b) {
                Some(x) if !x.statements.iter().any(|s| m.slot_store(s).is_some()) => {
                    match x.terminator {
                        Terminator::Jump(t) => b = t,
                        _ => break,
                    }
                }
                _ => break,
            }
        }
        b
    };
    rest = past(rest);
    while let Some((sl, v, on, off)) = m.test(rest) {
        if sl != try_slot || chain.len() > 64 {
            break;
        }
        chain.push((rest, v, on));
        last_test = rest;
        rest = past(off);
    }
    let default_arm = rest;
    let (arm, tested) = match chain.iter().find(|t| t.1 == d) {
        Some(&(blk, _, on)) => (on, Some(blk)),
        None => (default_arm, None),
    };
    let mut catch_label = None;
    for b in m.through(arm) {
        for s in &cfg.get(b).ok_or("missing block")?.statements {
            if let Some((sl, Src::Int(c))) = m.slot_store(s) {
                if sl == label {
                    catch_label = Some(c);
                }
            }
        }
    }
    let c = catch_label.ok_or("the catch stores no label")?;
    let entry_c = entry_of(c)
        .or_else(|| (default.len() == 1).then(|| default[0]))
        .ok_or("no entry for the catch label")?;
    if entry_c == entry_k {
        return Err("one entry for both labels");
    }

    // The region.
    let exits = return_exits(cfg, entry_k, h);
    let mut region: BTreeSet<BlockId> = BTreeSet::new();
    let mut stack = vec![h, entry_k, entry_c];
    while let Some(b) = stack.pop() {
        if b == e || exits.contains(&b) || !region.insert(b) {
            continue;
        }
        stack.extend(cfg.get(b).ok_or("missing block")?.successors());
    }
    if region.contains(&catch) || region.contains(&cfg.entry) {
        return Err("the region reaches the dispatch");
    }

    // Edges in and out; the arms; what the region writes.
    let label_tests: BTreeSet<BlockId> = tests
        .iter()
        .map(|t| t.0)
        .chain(switches.iter().copied())
        .collect();
    let mut setup = None;
    let mut arms: BTreeSet<&str> = BTreeSet::new();
    let mut regs_written: HashSet<u32> = HashSet::new();
    let mut slots_written: BTreeSet<SlotId> = BTreeSet::new();
    for &b in &region {
        let blk = cfg.get(b).ok_or("missing block")?;
        for s in &blk.statements {
            if let Some((_, v)) = assigned_reg(s) {
                if builtin(v) == Some("getMethod") {
                    if let Expression::Call { arguments, .. } = v {
                        for want in ["throw", "return"] {
                            if arguments.last().is_some_and(|a| m.string_is(a, want)) {
                                arms.insert(want);
                            }
                        }
                    }
                }
            }
            let mut regs = Regs::default();
            regs.visit_statement(s);
            regs_written.extend(regs.written);
            if let Some((sl, _)) = m.slot_store(s) {
                slots_written.insert(sl);
            }
        }
        for succ in blk.successors() {
            if succ != e && !region.contains(&succ) && !exits.contains(&succ) {
                return Err("leaves the region");
            }
        }
        for p in cfg.predecessors(b) {
            if region.contains(&p) {
                continue;
            }
            // The dispatch enters at the entries of k and c only.
            if label_tests.contains(&p) {
                if b != entry_k && b != entry_c {
                    return Err("the dispatch enters the region elsewhere");
                }
                continue;
            }
            if b != h || setup.is_some_and(|x| x != p) {
                return Err("entered from outside");
            }
            setup = Some(p);
        }
    }
    if arms.len() != 2 {
        return Err("no throw or return arm");
    }
    let setup = setup.ok_or("no setup block")?;
    if !matches!(cfg.get(setup).map(|b| &b.terminator), Some(Terminator::Jump(t)) if *t == h) {
        return Err("setup does not jump to the header");
    }
    if cfg.predecessors(e).iter().any(|p| !region.contains(p)) {
        return Err("result block entered from outside");
    }
    // No try state but the region's, and no store of k or c outside it.
    for (id, b) in cfg.blocks_with_ids() {
        if region.contains(&id) {
            continue;
        }
        for s in &b.statements {
            match m.slot_store(s) {
                Some((sl, Src::Int(x))) if sl == try_slot && x == d => {
                    return Err("the try state is stored elsewhere")
                }
                Some((sl, Src::Int(x)))
                    if sl == label && (x == k || x == c) && !m.through(arm).contains(&id) =>
                {
                    return Err("the labels are stored elsewhere")
                }
                _ => {}
            }
        }
    }

    // E: `rv = last.value`, after register copies.
    let eb = cfg.get(e).ok_or("no result block")?;
    let j = eb
        .statements
        .iter()
        .position(|s| {
            matches!(assigned_reg(s), Some((_, Expression::Member { property: PropertyKey::Ident(p), .. })) if p == "value")
        })
        .ok_or("result block does not read .value")?;
    let (rv, last) = match assigned_reg(&eb.statements[j]) {
        Some((rv, Expression::Member { object, .. })) => (rv, object.as_ref()),
        _ => return Err("result block does not read .value"),
    };
    let from_region = match last {
        Expression::Value(Value::Binding(Binding::ClosureVar { level, slot, .. })) => {
            slots_written.contains(&(*level, *slot))
        }
        Expression::Value(Value::Binding(Binding::Register(r))) => regs_written.contains(r),
        _ => false,
    };
    if !from_region {
        return Err("the result is not the loop's");
    }
    // Before it, copies; one reading the loop's state goes if nothing reads it.
    let mut drop_in_e: Vec<usize> = vec![j];
    for (i, s) in eb.statements[..j].iter().enumerate() {
        let Some((r, _)) = assigned_reg(s) else {
            return Err("result block does more before .value");
        };
        let mut regs = Regs::default();
        regs.visit_statement(s);
        let reads_loop = regs.read.iter().any(|x| regs_written.contains(x))
            || Machine::slots_read(s)
                .iter()
                .any(|x| slots_written.contains(x));
        if reads_loop {
            let read_elsewhere = cfg.blocks().any(|b| {
                b.statements.iter().any(|t| {
                    let mut rr = Regs::default();
                    rr.visit_statement(t);
                    rr.read.contains(&r)
                }) || {
                    let mut rr = Regs::default();
                    terminator_reads(&b.terminator, &mut rr);
                    rr.read.contains(&r)
                }
            });
            if read_elsewhere {
                return Err("a copy of the loop's state is read");
            }
            drop_in_e.push(i);
        }
    }

    // S: from the `Symbol.iterator` lookup.
    let sb = cfg.get(setup).ok_or("no setup block")?;
    let (start, obj) = machine_iterator_setup(m, &sb.statements).ok_or("no iterator setup")?;
    for s in &sb.statements[start..] {
        let mut regs = Regs::default();
        regs.visit_statement(s);
        regs_written.extend(regs.written);
        if let Some((sl, _)) = m.slot_store(s) {
            slots_written.insert(sl);
        }
    }
    regs_written.remove(&rv);
    for sl in [status, label, try_slot] {
        slots_written.remove(&sl);
    }

    // The slots the loop stores only the sent value in, with one such store.
    let mut sent_slots: Vec<(SlotId, Statement)> = Vec::new();
    let mut others_stored: BTreeSet<SlotId> = BTreeSet::new();
    for s in region
        .iter()
        .filter_map(|b| cfg.get(*b))
        .flat_map(|b| &b.statements)
    {
        let Some((sl, _)) = m.slot_store(s) else {
            continue;
        };
        if matches!(
            s,
            Statement::Assign {
                value: Expression::Value(Value::Parameter(1)),
                ..
            }
        ) {
            sent_slots.push((sl, s.clone()));
        } else {
            others_stored.insert(sl);
        }
    }
    sent_slots.retain(|(sl, _)| !others_stored.contains(sl));

    // The rewrite.
    let after = way.unwrap_or(e);
    let mut out = cfg.clone();
    {
        let sb = out.get_mut(setup).ok_or("no setup block")?;
        sb.statements.truncate(start);
        if way.is_none() {
            sb.statements.push(Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(rv)),
                value: Expression::Yield {
                    value: Box::new(obj),
                    delegate: true,
                },
            });
        }
        sb.set_terminator(Terminator::Jump(after));
    }
    if let Some(x) = way {
        if !cfg.predecessors(x).iter().all(|p| region.contains(p)) {
            return Err("a way out of the return arm entered from outside");
        }
        // `r = res.value`, `res` what the inner `return()` gave.
        let first = out.get_mut(x).and_then(|b| b.statements.first_mut());
        if let Some(Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(_)),
            value,
        }) = first
        {
            let of_result = matches!(value, Expression::Member { object, property: PropertyKey::Ident(p), .. }
                if p == "value" && reg(object).is_some_and(|r| regs_written.contains(&r)));
            if of_result {
                *value = Expression::Value(Value::Parameter(1));
            }
        }
    }
    {
        let eb = out.get_mut(e).ok_or("no result block")?;
        let mut i = 0;
        eb.statements.retain(|_| {
            let keep = !drop_in_e.contains(&i);
            i += 1;
            keep
        });
    }
    // The dispatch stops testing k and c. A test whose both sides go is
    // gone too, and the test before it then keeps its other side.
    let mut gone: BTreeSet<BlockId> = [entry_k, entry_c].into_iter().collect();
    // A way out keeps the labels its own suspends store.
    let others: BTreeSet<BlockId> = exits.iter().copied().filter(|&x| Some(x) != way).collect();
    gone.extend(orphan_entries(
        m,
        &region,
        &others,
        label,
        after,
        &[k, c],
        &entry_of,
    ));
    let mut extra_tests: BTreeSet<BlockId> = BTreeSet::new();
    loop {
        let before = gone.len();
        let tests_now: Vec<BlockId> = label_tests.iter().chain(&extra_tests).copied().collect();
        for &id in &tests_now {
            if gone.contains(&id) {
                continue;
            }
            let Some(b) = out.get_mut(id) else { continue };
            match &mut b.terminator {
                Terminator::Branch {
                    true_target,
                    false_target,
                    ..
                } => {
                    let (t, f) = (*true_target, *false_target);
                    match (gone.contains(&t), gone.contains(&f)) {
                        (true, true) => {
                            gone.insert(id);
                        }
                        (true, false) => b.set_terminator(Terminator::Jump(f)),
                        (false, true) => b.set_terminator(Terminator::Jump(t)),
                        _ => {}
                    }
                }
                Terminator::Switch { cases, default, .. } => {
                    cases.retain(|(_, t)| !gone.contains(t));
                    if gone.contains(default) {
                        let (_, t) = cases.pop().ok_or("a switch of only these labels")?;
                        *default = t;
                    }
                }
                _ => {}
            }
        }
        // A pad into a gone test (a test an earlier lift made a jump, or
        // register copies on the way) goes with it.
        let pads: Vec<BlockId> = out
            .blocks_with_ids()
            .filter(|(id, b)| {
                !gone.contains(id)
                    && !region.contains(id)
                    && matches!(b.terminator, Terminator::Jump(t) if gone.contains(&t))
                    && b.statements.iter().all(|s| {
                        matches!(
                            assigned_reg(s),
                            Some((
                                _,
                                Expression::Value(
                                    Value::Constant(_)
                                        | Value::Binding(
                                            Binding::Register(_) | Binding::ClosureVar { .. }
                                        )
                                )
                            ))
                        )
                    })
            })
            .map(|(id, _)| id)
            .collect();
        gone.extend(pads);
        // A test whose side is a gone pad is handled like a label test.
        for (id, b) in out.blocks_with_ids() {
            if !gone.contains(&id)
                && matches!(b.terminator, Terminator::Branch { .. })
                && b.successors().iter().any(|t| gone.contains(t))
                && m.test(id).is_some_and(|t| t.0 == label)
            {
                extra_tests.insert(id);
            }
        }
        if gone.len() == before {
            break;
        }
    }
    // Every way into a gone test is a test too.
    for (id, b) in out.blocks_with_ids() {
        if gone.contains(&id) || region.contains(&id) {
            continue;
        }
        if b.successors().iter().any(|t| gone.contains(t)) {
            return Err("a gone test entered from elsewhere");
        }
    }
    // The catch loses this delegation's arm. With none left it rethrows: its
    // own statements but the stores of the loop's slots, then the rethrow
    // side's.
    if chain.is_empty() {
        let tail = out.get(rethrow).ok_or("no rethrow")?.clone();
        if !matches!(tail.terminator, Terminator::Throw(_)) {
            return Err("the rethrow side does not throw");
        }
        let cb = out.get_mut(catch).ok_or("no catch")?;
        let mut stores = Vec::new();
        cb.statements.retain(|s| match m.slot_store(s) {
            Some((sl, _)) if sl != status => {
                stores.push(sl);
                false
            }
            _ => true,
        });
        cb.statements.extend(tail.statements);
        cb.set_terminator(tail.terminator);
        // A slot the catch stored is the loop's (the caught value its throw
        // arm reads); nothing else may read it.
        for sl in stores {
            if region_free_reads(&out, &region, sl) {
                return Err("the catch's slot is read past the loop");
            }
        }
    } else {
        match tested {
            // `T === d ? arm : rest` becomes `rest`.
            Some(blk) => {
                let (_, _, _, off) = m.test(blk).ok_or("no catch test")?;
                out.get_mut(blk)
                    .ok_or("no catch test")?
                    .set_terminator(Terminator::Jump(off));
            }
            // The last test's state becomes the default.
            None => {
                let (_, _, on, _) = m.test(last_test).ok_or("no catch test")?;
                out.get_mut(last_test)
                    .ok_or("no catch test")?
                    .set_terminator(Terminator::Jump(on));
            }
        }
    }
    out.exception_handlers
        .retain(|x| !region.contains(&x.catch_block));
    for x in &mut out.exception_handlers {
        x.try_blocks.retain(|b| !region.contains(b));
    }
    drop_unread_loads(&mut out);
    // Nothing the loop wrote is read past it.
    for r in &regs_written {
        if live_at(&out, after, *r) {
            log::trace!(target: "yield_star", "machine: r{r} is read past the loop");
            return Err("a register of the loop is read past it");
        }
    }
    for sl in &slots_written {
        if region_free_reads(&out, &region, *sl) {
            // What `.return` was given, kept across the loop's own suspends.
            let sent = sent_slots.iter().find(|(s, _)| s == sl);
            if let (Some(_), Some((_, store))) = (way, sent) {
                if let Some(b) = out.get_mut(setup) {
                    b.statements.push(store.clone());
                    continue;
                }
            }
            log::trace!(target: "yield_star", "machine: slot {sl:?} is read past the loop");
            return Err("a slot of the loop is read past it");
        }
    }
    Ok((out, exits))
}

// Labels stored only on the `return` arm's way out (the generator's own return
// path, a `finally` with suspends of its own): once the loop is gone nothing
// stores them, so their dispatch entries go too. The entries of labels still
// stored somewhere reachable stay, found by growing what the dispatch reaches.
fn orphan_entries(
    m: &Machine,
    region: &BTreeSet<BlockId>,
    exits: &BTreeSet<BlockId>,
    label: SlotId,
    e: BlockId,
    lifted: &[i32],
    entry_of: &dyn Fn(i32) -> Option<BlockId>,
) -> Vec<BlockId> {
    let cfg = m.cfg;
    if exits.is_empty() {
        return Vec::new();
    }
    let stores_in = |blocks: &BTreeSet<BlockId>| -> BTreeSet<i32> {
        blocks
            .iter()
            .filter_map(|b| cfg.get(*b))
            .flat_map(|b| b.statements.iter())
            .filter_map(|s| match m.slot_store(s) {
                Some((sl, Src::Int(v))) if sl == label => Some(v),
                _ => None,
            })
            .collect()
    };
    let mut from_exits = BTreeSet::new();
    let mut stack: Vec<BlockId> = exits.iter().copied().collect();
    while let Some(b) = stack.pop() {
        if region.contains(&b) || !from_exits.insert(b) {
            continue;
        }
        if let Some(x) = cfg.get(b) {
            stack.extend(x.successors());
        }
    }
    let mut blocked: BTreeMap<BlockId, i32> = stores_in(&from_exits)
        .into_iter()
        .filter(|v| !lifted.contains(v))
        .filter_map(|v| entry_of(v).map(|en| (en, v)))
        .collect();
    loop {
        // What runs once the loop is `S -> E`.
        let mut seen = BTreeSet::new();
        let mut stack = vec![cfg.entry];
        loop {
            while let Some(b) = stack.pop() {
                let b = if region.contains(&b) { e } else { b };
                if blocked.contains_key(&b) || !seen.insert(b) {
                    continue;
                }
                if let Some(x) = cfg.get(b) {
                    stack.extend(x.successors());
                }
            }
            stack.extend(
                cfg.exception_handlers
                    .iter()
                    .filter(|x| {
                        !region.contains(&x.catch_block)
                            && !seen.contains(&x.catch_block)
                            && x.try_blocks.iter().any(|t| seen.contains(t))
                    })
                    .map(|x| x.catch_block),
            );
            if stack.is_empty() {
                break;
            }
        }
        let live = stores_in(&seen);
        let before = blocked.len();
        blocked.retain(|_, v| !live.contains(v));
        if blocked.len() == before {
            break;
        }
    }
    blocked.into_keys().collect()
}

// Whether a block outside the region (and reachable once it is gone) reads `sl`.
fn region_free_reads(out: &CFG, region: &BTreeSet<BlockId>, sl: SlotId) -> bool {
    let live: BTreeSet<BlockId> = out.reverse_postorder().into_iter().collect();
    out.blocks_with_ids().any(|(id, b)| {
        !region.contains(&id)
            && live.contains(&id)
            && (b
                .statements
                .iter()
                .any(|s| Machine::slots_read(s).contains(&sl))
                || {
                    let mut found = false;
                    if let Terminator::Branch { condition: x, .. }
                    | Terminator::Throw(x)
                    | Terminator::Return(Some(x))
                    | Terminator::Switch { value: x, .. } = &b.terminator
                    {
                        found = Machine::slots_read(&Statement::Expr(x.clone())).contains(&sl);
                    }
                    found
                })
    })
}

// In a machine's setup block: `k = <..>.iterator; m = obj[k]; it = m.call(obj)`,
// the start of it and `obj`.
fn machine_iterator_setup(m: &Machine, s: &[Statement]) -> Option<(usize, Expression)> {
    for i in 0..s.len() {
        let Some((
            mr,
            Expression::Member {
                object,
                property: PropertyKey::Computed(index),
                ..
            },
        )) = assigned_reg(&s[i])
        else {
            continue;
        };
        let Some(kr) = reg(index) else { continue };
        let iterator_key = matches!(m.defs.get(&kr),
            Some(Expression::Member { property: PropertyKey::Ident(p), .. }) if p == "iterator");
        if !iterator_key {
            continue;
        }
        // The call right after: `it = m.call(obj)`.
        let calls = s.get(i + 1).and_then(assigned_reg).is_some_and(|(_, v)| {
            matches!(v, Expression::Call { callee, arguments }
                if reg(callee) == Some(mr) && arguments.len() == 1 && arguments[0] == **object)
        });
        if !calls {
            continue;
        }
        let mut start = i;
        let mut obj = object.as_ref().clone();
        while start > 0 {
            match assigned_reg(&s[start - 1]) {
                Some((r, _)) if r == kr => start -= 1,
                Some((r, v @ Expression::Value(Value::Constant(_)))) if Some(r) == reg(&obj) => {
                    obj = v.clone();
                    start -= 1;
                }
                _ => break,
            }
        }
        return Some((start, obj));
    }
    None
}

// Drops loads nothing reads: a constant, `globalThis`, a copy of a register
// or slot, or `Symbol`. What the cut code and the dropped dispatch tests read stays
// behind otherwise: hermesc hoists `Symbol` between the status guards and
// copies the label into the first state, where the machine reader refuses
// them once the machine keeps one state.
pub fn drop_unread_loads(out: &mut CFG) {
    for _ in 0..4 {
        let live: BTreeSet<BlockId> = out.reverse_postorder().into_iter().collect();
        let mut read: HashSet<u32> = HashSet::new();
        for (id, b) in out.blocks_with_ids() {
            if !live.contains(&id) {
                continue;
            }
            let mut regs = Regs::default();
            for s in &b.statements {
                regs.visit_statement(s);
            }
            terminator_reads(&b.terminator, &mut regs);
            read.extend(regs.read);
        }
        let dead = |s: &Statement| match assigned_reg(s) {
            Some((r, v)) if !read.contains(&r) => {
                matches!(
                    v,
                    Expression::Value(
                        Value::Constant(_)
                            | Value::Global
                            | Value::Binding(Binding::Register(_) | Binding::ClosureVar { .. })
                    )
                ) || matches!(v, Expression::Member { object, property: PropertyKey::Ident(p), .. }
                    if p == "Symbol" && matches!(object.as_ref(), Expression::Value(Value::Global)))
            }
            _ => false,
        };
        let mut changed = false;
        for b in out.blocks_mut() {
            let n = b.statements.len();
            b.statements.retain(|s| !dead(s));
            changed |= b.statements.len() != n;
        }
        if !changed {
            break;
        }
    }
}
