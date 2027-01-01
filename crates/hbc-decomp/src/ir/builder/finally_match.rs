// Which `catch`es are lowered `finally`s, told from the blocks.
//
// hermesc lowers `try { … } finally { F }` to a `catch` that runs F and throws on, and for each
// way out of the `try` walks up the `try`s it leaves and writes F of each in turn
// (ESTreeIRGen-except.cpp, genFinallyBeforeControlChange). So at each way out the handler table
// says which F's must follow, and in what order. Each is held to its own catch here, one effect
// after the other, a register read as what it holds at that way out.
//
// `fits` says whether a v98 or v99 generator was lifted with the right `try`s around its
// `yield`s. The `finally`s printed are `machine_cfg::fold_finally`'s, which compares whole
// statements later, and with any `finally` there. `RUST_LOG=finally_match=info` prints a line
// for each such catch.

use crate::ir::{
    AssignTarget, Binding, BlockId, Constant, Expression, FinallySides, MutVisitor, PropertyKey,
    Statement, Terminator, UnaryOp, Value, CFG,
};
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};

// Registers for the results of effects, the same on both sides, and for values known only by
// where they are made.
const RESULT: u32 = 1 << 24;
const MADE: u32 = 1 << 26;
// Registers of a machine put beside the body lifted from it (`machine_cfg::with_sides`).
pub(crate) const BESIDE: u32 = 1 << 30;

type Env = BTreeMap<Binding, Expression>;

thread_local! {
    // The closures of the functions being read, each as a hash of its bytecode: every copy of
    // a `finally` that creates one has its own.
    static BODIES: std::cell::RefCell<BTreeMap<u32, u32>> = const { std::cell::RefCell::new(BTreeMap::new()) };
}

pub(crate) fn reports() -> bool {
    log::log_enabled!(target: "finally_match", log::Level::Info)
}

pub(crate) fn note_bodies(cfg: &CFG, file: &crate::BytecodeFile) {
    struct Made(Vec<u32>);
    impl<'a> crate::ir::Visitor<'a> for Made {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Function { id, .. } = e {
                self.0.push(id.0);
            }
            self.walk_expression(e);
        }
    }
    let mut made = Made(Vec::new());
    for s in cfg.blocks().flat_map(|b| &b.statements) {
        crate::ir::Visitor::visit_statement(&mut made, s);
    }
    BODIES.with(|b| {
        for id in made.0 {
            if let Some(h) = crate::pipeline::ir_gen::body_print(file, id) {
                b.borrow_mut().insert(id, h as u32);
            }
        }
    });
}

#[derive(Clone, Copy, PartialEq)]
struct Pos {
    block: BlockId,
    at: usize,
}

enum Event {
    Do(Statement, Option<Binding>),
    If(Expression, BlockId, BlockId),
    Throw(Expression),
    Return(Option<Expression>),
    Unread,
}

fn start(block: BlockId) -> Pos {
    Pos { block, at: 0 }
}

fn is_exception(e: &Expression) -> bool {
    matches!(e, Expression::Value(Value::Binding(Binding::Variable(v))) if v.name() == "__exception")
}

// Whether making it does nothing anyone sees.
fn quiet(e: &Expression) -> bool {
    match e {
        Expression::Value(_) | Expression::Function { .. } | Expression::RegExp { .. } => true,
        Expression::Unary { op, operand } => {
            matches!(op, UnaryOp::Not | UnaryOp::TypeOf) && quiet(operand)
        }
        Expression::Binary { op, left, right } => {
            use crate::ir::BinaryOp::{Eq, Neq, StrictEq, StrictNeq};
            matches!(op, Eq | Neq | StrictEq | StrictNeq) && quiet(left) && quiet(right)
        }
        _ => false,
    }
}

struct Put<'p>(&'p dyn Fn(&Binding) -> Option<Expression>);

impl MutVisitor for Put<'_> {
    fn visit_expression(&mut self, e: &mut Expression) {
        if let Expression::Value(Value::Binding(b)) = e {
            if let Some(v) = (self.0)(b) {
                *e = v;
            }
            return;
        }
        if let Expression::Function { id, env, .. } = e {
            *env = None;
            if let Some(h) = BODIES.with(|b| b.borrow().get(&id.0).copied()) {
                id.0 = h;
            }
        }
        self.walk_expression(e);
    }
}

// The same, and `a['b']` as `a.b`, as it is read where the key was known.
struct Named<'p>(&'p dyn Fn(&Binding) -> Option<Expression>);

impl MutVisitor for Named<'_> {
    fn visit_expression(&mut self, e: &mut Expression) {
        Put(self.0).visit_expression(e);
        struct Keys;
        impl MutVisitor for Keys {
            fn visit_expression(&mut self, e: &mut Expression) {
                self.walk_expression(e);
                if let Expression::Member { property, .. } = e {
                    let PropertyKey::Computed(key) = property else {
                        return;
                    };
                    if let Expression::Value(Value::Constant(Constant::String(s))) = key.as_ref() {
                        *property = PropertyKey::Ident(s.to_string());
                    }
                }
            }
        }
        Keys.visit_expression(e);
    }
}

// Past the `!`s in front, a `!=` as a `==`, and whether that turns it round.
fn upright(mut e: Expression) -> (Expression, bool) {
    use crate::ir::BinaryOp::{Eq, Neq, StrictEq, StrictNeq};
    let mut turned = false;
    while let Expression::Unary {
        op: UnaryOp::Not,
        operand,
    } = e
    {
        e = *operand;
        turned = !turned;
    }
    if let Expression::Binary { op, .. } = &mut e {
        let other = match op {
            Neq => Some(Eq),
            StrictNeq => Some(StrictEq),
            _ => None,
        };
        if let Some(other) = other {
            *op = other;
            turned = !turned;
        }
    }
    (e, turned)
}

fn truth(e: &Expression) -> Option<bool> {
    match e {
        Expression::Value(Value::Constant(c)) => match c {
            Constant::Undefined | Constant::Null => Some(false),
            Constant::Bool(b) => Some(*b),
            Constant::Integer(n) => Some(*n != 0),
            _ => None,
        },
        Expression::Binary {
            op: crate::ir::BinaryOp::StrictEq,
            left,
            right,
        } => match (left.as_ref(), right.as_ref()) {
            (Expression::Value(Value::Constant(a)), Expression::Value(Value::Constant(b))) => {
                let plain = |c: &Constant| {
                    use Constant::{Bool, Integer, Null, Undefined};
                    matches!(c, Bool(_) | Integer(_) | Null | Undefined)
                };
                (plain(a) && plain(b)).then(|| a == b)
            }
            _ => None,
        },
        _ => None,
    }
}

// The `IteratorClose` of a loop left on the way: the loop prints with it.
fn closes(s: &Statement) -> bool {
    matches!(s, Statement::Expr(Expression::Call { callee, arguments }) if arguments.is_empty()
        && matches!(callee.as_ref(), Expression::Member { property: PropertyKey::Ident(p), .. } if p.as_str() == "return"))
}

struct Matcher<'c> {
    cfg: &'c CFG,
    // `.return` sides of v96 generators, each with the `yield` it is of.
    sides: &'c [(BlockId, BlockId)],
    tries: Vec<(BlockId, BTreeSet<BlockId>)>,
    // Slots stored once here, from a slot nothing here stores or with something made here:
    // the one is the other.
    slots: BTreeMap<Binding, Expression>,
    left: Cell<u32>,
}

impl Matcher<'_> {
    // The next thing done from `pos`, its registers read as what `env` has for them.
    fn next(&self, pos: &mut Pos, env: &mut Env) -> Event {
        for _ in 0..4096 {
            if self.left.get() == 0 {
                return Event::Unread;
            }
            self.left.set(self.left.get() - 1);
            let Some(b) = self.cfg.get(pos.block) else {
                return Event::Unread;
            };
            let read = |env: &Env, e: &Expression| {
                let mut e = e.clone();
                Put(&|b| env.get(b).cloned()).visit_expression(&mut e);
                e
            };
            if let Some(s) = b.statements.get(pos.at) {
                pos.at += 1;
                match s {
                    Statement::Comment(_) => continue,
                    Statement::Assign {
                        target: AssignTarget::Binding(to),
                        value,
                    } => {
                        let value = read(env, value);
                        // A slot is seen from outside, but for the one a machine keeps an error in.
                        let own = matches!(to, Binding::Register(_)) || is_exception(&value);
                        if own && quiet(&value) {
                            env.insert(to.clone(), value);
                            continue;
                        }
                        if own {
                            return Event::Do(Statement::Expr(value), Some(to.clone()));
                        }
                        env.remove(to);
                        let target = AssignTarget::Binding(to.clone());
                        return Event::Do(Statement::Assign { target, value }, None);
                    }
                    other => {
                        let mut s = other.clone();
                        Put(&|b| env.get(b).cloned()).visit_statement(&mut s);
                        let result = match &mut s {
                            Statement::Delete { result, .. } => {
                                result.take().map(Binding::Register)
                            }
                            _ => None,
                        };
                        return Event::Do(s, result);
                    }
                }
            }
            match &b.terminator {
                Terminator::Jump(to) => *pos = start(*to),
                Terminator::Branch {
                    condition,
                    true_target,
                    false_target,
                } => return Event::If(read(env, condition), *true_target, *false_target),
                Terminator::Throw(e) => return Event::Throw(read(env, e)),
                Terminator::Return(e) => return Event::Return(e.as_ref().map(|e| read(env, e))),
                _ => return Event::Unread,
            }
        }
        Event::Unread
    }

    // The same past the branches on what is known there.
    fn next_open(
        &self,
        pos: &mut Pos,
        env: &mut Env,
        known: &dyn Fn(&Binding) -> Option<Expression>,
    ) -> Event {
        loop {
            match self.next(pos, env) {
                Event::If(mut e, t, f) => {
                    Put(known).visit_expression(&mut e);
                    let (e, turned) = upright(e);
                    let (t, f) = if turned { (f, t) } else { (t, f) };
                    match truth(&e) {
                        Some(is) => *pos = start(if is { t } else { f }),
                        None => return Event::If(e, t, f),
                    }
                }
                other => return other,
            }
        }
    }

    // What a register holds on the way into `block`, or past its statement `upto`: a constant or
    // the like, or the place it is made. Err where the ways in differ; Ok(None) round a loop.
    fn held(
        &self,
        mut r: u32,
        block: BlockId,
        upto: usize,
        seen: &mut BTreeSet<(u32, BlockId)>,
    ) -> Result<Option<Expression>, ()> {
        if upto > 0 && !seen.insert((r, block)) {
            return Ok(None);
        }
        let b = self.cfg.get(block).ok_or(())?;
        for (i, s) in b.statements.iter().enumerate().take(upto).rev() {
            match s {
                Statement::Assign {
                    target: AssignTarget::Binding(Binding::Register(t)),
                    value,
                } if *t == r => match value {
                    Expression::Value(Value::Binding(Binding::Register(from))) => r = *from,
                    Expression::Value(_) if !is_exception(value) => return Ok(Some(value.clone())),
                    _ => return Ok(Some(Expression::register(MADE + block.0 * 4096 + i as u32))),
                },
                Statement::Delete {
                    result: Some(t), ..
                } if *t == r => return Err(()),
                _ => {}
            }
        }
        let mut from = self.cfg.predecessors(block);
        from.extend(
            self.sides
                .iter()
                .filter(|(s, _)| *s == block)
                .map(|&(_, y)| y),
        );
        if from.is_empty() {
            from = self.cfg.exception_edge_sources(block);
        }
        let mut found = None;
        for p in from {
            let all = self.cfg.get(p).map_or(0, |b| b.statements.len().max(1));
            if let Some(v) = self.held(r, p, all, seen)? {
                if found.as_ref().is_some_and(|f| *f != v) {
                    return Err(());
                }
                found = Some(v);
            }
        }
        Ok(found)
    }

    // What a slot was last given on every way to the end of `at`. hermesc reads that straight
    // into the copy of a `finally` there, where the catch has to load the slot.
    fn given(
        &self,
        slot: &Binding,
        at: BlockId,
        seen: &mut BTreeSet<BlockId>,
    ) -> Result<Option<Expression>, ()> {
        if !seen.insert(at) {
            return Ok(None);
        }
        let b = self.cfg.get(at).ok_or(())?;
        let stores = b.statements.iter().enumerate().rev();
        for (i, s) in stores {
            let Statement::Assign {
                target: AssignTarget::Binding(to),
                value,
            } = s
            else {
                continue;
            };
            if to != slot {
                continue;
            }
            return match value {
                Expression::Value(Value::Binding(Binding::Register(r))) => {
                    self.held(*r, at, i, &mut BTreeSet::new())
                }
                Expression::Value(Value::Constant(_)) => Ok(Some(value.clone())),
                _ => Err(()),
            };
        }
        let from = self.cfg.predecessors(at);
        if from.is_empty() {
            return Err(());
        }
        let mut found = None;
        for p in from {
            if let Some(v) = self.given(slot, p, seen)? {
                if found.as_ref().is_some_and(|f| *f != v) {
                    return Err(());
                }
                found = Some(v);
            }
        }
        Ok(found)
    }

    // The registers from before the end of `at`, read as what they hold there.
    fn known_at<'s>(
        &'s self,
        at: BlockId,
        side: BlockId,
        memo: &'s std::cell::RefCell<BTreeMap<u32, Option<Expression>>>,
    ) -> impl Fn(&Binding) -> Option<Expression> + 's {
        let slot = |e: Expression| match &e {
            Expression::Value(Value::Binding(b)) => self.slots.get(b).cloned().unwrap_or(e),
            _ => e,
        };
        move |b| match b {
            Binding::Register(r) if *r < RESULT || *r >= BESIDE => memo
                .borrow_mut()
                .entry(*r)
                .or_insert_with(|| {
                    // Beside the body, from the side on.
                    let (at, upto) = if *r >= BESIDE {
                        (side, 0)
                    } else {
                        (at, usize::MAX)
                    };
                    (self.held(*r, at, upto, &mut BTreeSet::new()).ok().flatten()).map(slot)
                })
                .clone(),
            Binding::ClosureVar { .. } => self.slots.get(b).cloned(),
            _ => None,
        }
    }

    // Whether from `c` the code does what the catch does from `h`. The places it has come to
    // where the catch throws on, or the first difference.
    #[allow(clippy::too_many_arguments)]
    fn follows(
        &self,
        mut h: Pos,
        mut he: Env,
        mut c: Pos,
        mut ce: Env,
        mut results: u32,
        way: &mut Vec<(BlockId, BlockId)>,
        known: &dyn Fn(&Binding) -> Option<Expression>,
        given: &dyn Fn(&Binding) -> Option<Expression>,
    ) -> Result<Vec<(Pos, Env)>, String> {
        let settle = |mut e: Expression| {
            Put(known).visit_expression(&mut e);
            e
        };
        loop {
            let (c0, ce0) = (c, ce.clone());
            match self.next_open(&mut h, &mut he, known) {
                Event::Throw(e) if is_exception(&e) => return Ok(vec![(c0, ce0)]),
                Event::Throw(e) => match self.next_open(&mut c, &mut ce, known) {
                    Event::Throw(f) if settle(e.clone()) == settle(f.clone()) => {
                        return Ok(Vec::new())
                    }
                    _ => return Err("the catch throws, this does not".into()),
                },
                Event::Return(e) => match self.next_open(&mut c, &mut ce, known) {
                    Event::Return(f) if e.clone().map(settle) == f.clone().map(settle) => {
                        return Ok(Vec::new())
                    }
                    _ => return Err("the catch returns, this does not".into()),
                },
                Event::Unread => return Err("catch not read".into()),
                Event::If(e, t, f) => {
                    let mut as_given = e.clone();
                    Put(given).visit_expression(&mut as_given);
                    let (u, g) = match self.next_open(&mut c, &mut ce, known) {
                        Event::If(d, u, g) if d == e || d == as_given => (u, g),
                        other => {
                            // Decided where the copy was made, and no test there.
                            if let Some(is) = truth(&as_given) {
                                h = start(if is { t } else { f });
                                (c, ce) = (c0, ce0);
                                continue;
                            }
                            return Err(match other {
                                Event::If(d, ..) => format!("branch on {d:?}, the catch on {e:?}"),
                                _ => format!("no branch here: {e:?}"),
                            });
                        }
                    };
                    let mut ends = Vec::new();
                    for (a, b) in [(t, u), (f, g)] {
                        if way.contains(&(a, b)) {
                            continue;
                        }
                        way.push((a, b));
                        let (a, b) = (start(a), start(b));
                        ends.extend(self.follows(
                            a,
                            he.clone(),
                            b,
                            ce.clone(),
                            results,
                            way,
                            known,
                            given,
                        )?);
                        way.pop();
                    }
                    return Ok(ends);
                }
                Event::Do(mut s, to) => {
                    Put(known).visit_statement(&mut s);
                    let mut as_given = s.clone();
                    Named(given).visit_statement(&mut as_given);
                    let (mut d, from) = loop {
                        match self.next_open(&mut c, &mut ce, known) {
                            Event::Do(mut d, from) => {
                                Put(known).visit_statement(&mut d);
                                if d != s && closes(&d) {
                                    continue;
                                }
                                break (d, from);
                            }
                            Event::If(..) => return Err(format!("a branch, not {s:?}")),
                            Event::Throw(_) => return Err(format!("a throw, not {s:?}")),
                            Event::Return(_) => return Err(format!("a return, not {s:?}")),
                            Event::Unread => return Err("not read".into()),
                        }
                    };
                    let as_named = |d: &Statement| {
                        let mut d = d.clone();
                        Named(&|_| None).visit_statement(&mut d);
                        d
                    };
                    if s != d && as_given != as_named(&d) {
                        return Err(format!(
                            "{:?}, the catch {s:?}",
                            std::mem::replace(&mut d, Statement::Debugger)
                        ));
                    }
                    let result = Expression::register(RESULT + results);
                    results += 1;
                    // What the catch stores itself is no longer what the slot was given.
                    if let Statement::Assign {
                        target: AssignTarget::Binding(to @ Binding::ClosureVar { .. }),
                        value,
                    } = &d
                    {
                        let value = if quiet(value) { value } else { &result };
                        he.insert(to.clone(), value.clone());
                        ce.insert(to.clone(), value.clone());
                    }
                    for (to, env) in [(to, &mut he), (from, &mut ce)] {
                        if let Some(to) = to {
                            env.insert(to, result.clone());
                        }
                    }
                }
            }
        }
    }

    // Whether the catch does something and throws on, and comes to nothing else.
    fn is_lowered(&self, catch: BlockId) -> bool {
        let mut work = vec![(start(catch), Env::new(), false)];
        let mut seen = BTreeSet::new();
        let (mut on, mut does) = (false, false);
        while let Some((mut pos, mut env, mut did)) = work.pop() {
            loop {
                match self.next(&mut pos, &mut env) {
                    Event::Do(_, to) => {
                        did = true;
                        if let Some(to) = to {
                            env.remove(&to);
                        }
                    }
                    Event::If(_, t, f) => {
                        // `finally { if (failed) throw error }` does no more.
                        did = true;
                        for to in [t, f] {
                            if seen.insert(to) {
                                work.push((start(to), env.clone(), did));
                            }
                        }
                        break;
                    }
                    Event::Throw(e) => {
                        on |= is_exception(&e);
                        does |= did;
                        break;
                    }
                    other => {
                        log::debug!(target: "finally_match", "F{:?} B{} no finally: {} at B{}", crate::ir::current_function(), catch.0,
                            match other { Event::Return(_) => "returns", _ => "unread" }, pos.block.0);
                        return false;
                    }
                }
            }
        }
        on && does
    }

    // Runs the `finally`s of `chain`, the innermost first, from `at`, come to from `left`.
    // Whether a side does something else after them.
    fn run(
        &self,
        (left, at): (BlockId, BlockId),
        chain: &[usize],
        lowered: &[bool],
        found: &mut [Found],
        side: bool,
    ) -> bool {
        let memo = Default::default();
        let known = self.known_at(left, at, &memo);
        let slots = std::cell::RefCell::new(BTreeMap::new());
        let given = |b: &Binding| match b {
            Binding::ClosureVar { .. } => (slots.borrow_mut().entry(b.clone()))
                .or_insert_with(|| self.given(b, left, &mut BTreeSet::new()).ok().flatten())
                .clone(),
            _ => None,
        };
        let mut from = vec![(start(at), Env::new())];
        let mut last = None;
        for &t in chain.iter().filter(|&&t| lowered[t]) {
            self.left.set(60_000);
            let mut ends = Vec::new();
            let mut why = None;
            for (pos, env) in &from {
                let catch = start(self.tries[t].0);
                match self.follows(
                    catch,
                    Env::new(),
                    *pos,
                    env.clone(),
                    0,
                    &mut Vec::new(),
                    &known,
                    &given,
                ) {
                    Ok(e) => ends.extend(e),
                    Err(e) => why = why.or(Some(e)),
                }
            }
            let count = if side {
                &mut found[t].sides
            } else {
                &mut found[t].ways
            };
            count.1 += 1;
            match why {
                None => {
                    count.0 += 1;
                    from = ends;
                    last = Some(t);
                }
                Some(why) => {
                    found[t].why.get_or_insert(format!("B{}: {why}", at.0));
                }
            }
        }
        let mut stray = false;
        for (mut pos, mut env) in from.into_iter().filter(|_| side) {
            if let Some(why) = more(self, &mut pos, &mut env, &known) {
                stray = true;
                if let Some(t) = last {
                    found[t].why.get_or_insert(format!("B{}: {why}", at.0));
                }
            }
        }
        stray
    }
}

// The next thing done from `pos` that a `.return` side past its `finally`s has no reason to do.
// A test `known` decides is none: the last `finally`'s own, which its catch had to ask.
fn more(
    m: &Matcher<'_>,
    pos: &mut Pos,
    env: &mut Env,
    known: &dyn Fn(&Binding) -> Option<Expression>,
) -> Option<String> {
    for _ in 0..32 {
        m.left.set(4_096);
        match m.next_open(pos, env, known) {
            // The result's object.
            Event::Do(Statement::Expr(Expression::Object { .. } | Expression::Array { .. }), _) => {
            }
            Event::Do(
                Statement::Assign {
                    target: AssignTarget::Index { .. },
                    ..
                },
                _,
            ) => {}
            Event::Do(s, _) => return Some(format!("then {s:?}")),
            Event::If(..) => return Some("then a branch".into()),
            _ => return None,
        }
    }
    None
}

// How many of the ways out, and of the `.return` sides, run it.
#[derive(Default, Clone)]
struct Found {
    ways: (usize, usize),
    sides: (usize, usize),
    why: Option<String>,
}

pub(crate) fn report(cfg: &CFG, sides: &[(BlockId, BlockId)], kind: &str) {
    if reports() {
        fits(cfg, sides, &[], kind);
    }
}

// Whether the log asks for the generators whose `finally`s are not seen to come out right.
pub(crate) fn lists_unfit() -> bool {
    log::log_enabled!(target: "unfit_machine", log::Level::Debug)
}

// For a v96 generator, before its resume tests go: `pipeline::ir_gen` holds what prints to it.
pub(crate) fn v96_sides(cfg: &CFG, sides: &[(BlockId, BlockId)]) -> Option<FinallySides> {
    if cfg.exception_handlers.is_empty() || !(reports() || lists_unfit()) {
        return None;
    }
    let fit = fits(cfg, sides, &[], "v96");
    Some(FinallySides {
        fits: fit.sides,
        run: fit.run,
    })
}

const TAG: &str = "finally_match B";

// `cfg` with each catch tagged, for the report alone: `fold_finally` drops the tag of one it
// makes a `finally`.
pub(crate) fn tagged(cfg: &CFG) -> CFG {
    let mut cfg = cfg.clone();
    let catches: BTreeSet<BlockId> = (cfg.exception_handlers.iter())
        .map(|h| h.catch_block)
        .collect();
    for catch in catches {
        if let Some(b) = cfg.get_mut(catch) {
            // Past the stores of the exception, which the fold reads from the front.
            let tag = Statement::Comment(format!("{TAG}{}", catch.0));
            b.statements.push(tag);
        }
    }
    cfg
}

// The catches of a tagged CFG that are still one in its statements.
pub(crate) fn still_caught(stmts: &[Statement]) -> BTreeSet<u32> {
    struct Tags(BTreeSet<u32>);
    impl<'a> crate::ir::Visitor<'a> for Tags {
        fn visit_statement(&mut self, s: &'a Statement) {
            if let Statement::Comment(c) = s {
                (self.0).extend(c.strip_prefix(TAG).and_then(|n| n.parse::<u32>().ok()));
            }
            self.walk_statement(s);
        }
    }
    let mut tags = Tags(BTreeSet::new());
    for s in stmts {
        crate::ir::Visitor::visit_statement(&mut tags, s);
    }
    tags.0
}

// Whether what the lifter took out of a body comes back with the `finally`s printed there.
pub(crate) struct Fit {
    // Each `.return` side runs the `finally`s around its `yield`, and nothing else.
    pub sides: bool,
    // So does each copy taken from before a `return`, for those around the `return`.
    pub returns: bool,
    // One of those has no `finally` around its `return` at all: what it does would be lost.
    pub lost: bool,
    // The catches whose `finally` a side runs, on every side and way out of it.
    pub run: BTreeSet<u32>,
}

// `taken`: where each such copy began, and the `return` left in its place.
pub(crate) fn fits(
    cfg: &CFG,
    sides: &[(BlockId, BlockId)],
    taken: &[(BlockId, BlockId)],
    kind: &str,
) -> Fit {
    let none = Fit {
        sides: true,
        returns: taken.is_empty(),
        lost: !taken.is_empty(),
        run: BTreeSet::new(),
    };
    if cfg.exception_handlers.is_empty() {
        return none;
    }
    let function = crate::ir::current_function().unwrap_or(u32::MAX);
    let mut tries: BTreeMap<BlockId, BTreeSet<BlockId>> = BTreeMap::new();
    for h in &cfg.exception_handlers {
        let own = tries.entry(h.catch_block).or_default();
        own.extend(h.try_blocks.iter().copied());
    }
    let mut m = Matcher {
        cfg,
        // Beside the body, what comes before a side is there too.
        sides: if kind == "v96" { sides } else { &[] },
        tries: tries.into_iter().collect(),
        slots: BTreeMap::new(),
        left: Cell::new(0),
    };
    let reached: BTreeSet<BlockId> = cfg.reverse_postorder().into_iter().collect();
    let mut stores: BTreeMap<Binding, Vec<(BlockId, usize, Expression)>> = BTreeMap::new();
    for (id, b) in cfg.blocks_with_ids().filter(|(id, _)| reached.contains(id)) {
        for (i, s) in b.statements.iter().enumerate() {
            if let Statement::Assign {
                target: AssignTarget::Binding(to @ Binding::ClosureVar { .. }),
                value,
            } = s
            {
                let all = stores.entry(to.clone()).or_default();
                all.push((id, i, value.clone()));
            }
        }
    }
    for (to, all) in &stores {
        let [(id, i, value)] = all.as_slice() else {
            continue;
        };
        let from = match value {
            Expression::Value(Value::Binding(Binding::Register(r))) => {
                m.held(*r, *id, *i, &mut BTreeSet::new()).ok().flatten()
            }
            other => Some(other.clone()),
        };
        match from {
            Some(Expression::Value(Value::Binding(b @ Binding::ClosureVar { .. })))
                if !stores.contains_key(&b) =>
            {
                m.slots
                    .insert(to.clone(), Expression::Value(Value::Binding(b)));
            }
            Some(e @ Expression::Value(Value::Binding(Binding::Register(r)))) if r >= MADE => {
                m.slots.insert(to.clone(), e);
            }
            _ => {}
        }
    }
    m.tries.sort_by_key(|(_, t)| t.len());
    let mut lowered: Vec<bool> = (m.tries.iter())
        .map(|(catch, _)| {
            m.left.set(60_000);
            m.is_lowered(*catch)
        })
        .collect();
    if !lowered.contains(&true) {
        return none;
    }
    // Past blocks that only jump: a `try` is several ranges where nothing in between can throw.
    let back_in = |mut b: BlockId, of: &BTreeSet<BlockId>| {
        for _ in 0..8 {
            if of.contains(&b) {
                return true;
            }
            match cfg.get(b).map(|b| (&b.terminator, &b.statements)) {
                Some((Terminator::Jump(to), s))
                    if s.iter().all(|s| {
                        matches!(s, Statement::Comment(_))
                            || matches!(s, Statement::Assign { target: AssignTarget::Binding(Binding::Register(_)), value } if quiet(value))
                    }) =>
                {
                    b = *to;
                }
                _ => return false,
            }
        }
        false
    };
    log::debug!(target: "finally_match", "F{function} {kind} sides {:?} tries {:?}",
        sides.iter().map(|(a, b)| (a.0, b.0)).collect::<Vec<_>>(),
        m.tries.iter().map(|(c, t)| (c.0, t.iter().map(|b| b.0).collect::<Vec<_>>())).collect::<Vec<_>>());
    let mut outs = BTreeMap::new();
    for (id, b) in cfg.blocks_with_ids().filter(|(id, _)| reached.contains(id)) {
        for to in b.successors() {
            let left: Vec<usize> = (0..m.tries.len())
                .filter(|&t| m.tries[t].1.contains(&id) && !back_in(to, &m.tries[t].1))
                .collect();
            if !left.is_empty() {
                outs.insert((id, to), left);
            }
        }
    }
    let check = |lowered: &[bool]| {
        let mut found = vec![Found::default(); m.tries.len()];
        let mut stray = false;
        for (out, left) in &outs {
            m.run(*out, left, lowered, &mut found, false);
        }
        for &(side, of) in sides {
            let around: Vec<usize> = (0..m.tries.len())
                .filter(|&t| m.tries[t].1.contains(&of))
                .collect();
            stray |= m.run((of, side), &around, lowered, &mut found, true);
        }
        (found, stray)
    };
    let (mut found, mut stray) = check(&lowered);
    // A `catch (e) { F; throw e }` of the source in a `try` whose `finally` is F too: the copies
    // are the `finally`'s, and were taken for the inner one's. Without it they all still match.
    let ran = |found: &[Found]| -> usize { found.iter().map(|f| f.ways.0 + f.sides.0).sum() };
    let whole = |f: &Found| f.ways.0 == f.ways.1 && f.sides.0 == f.sides.1;
    for inner in 0..m.tries.len() {
        let around = |t: usize| t != inner && m.tries[inner].1.is_subset(&m.tries[t].1);
        let missed: Vec<usize> = (0..m.tries.len())
            .filter(|&t| lowered[t] && around(t) && !whole(&found[t]))
            .collect();
        if !lowered[inner] || found[inner].ways.0 + found[inner].sides.0 == 0 || missed.is_empty() {
            continue;
        }
        let mut without = lowered.clone();
        without[inner] = false;
        let (again, strays) = check(&without);
        let found_now = missed.iter().any(|&t| whole(&again[t]));
        if found_now && (stray || !strays) && ran(&again) >= ran(&found) {
            (found, stray, lowered) = (again, strays, without);
        }
    }
    // One nothing runs is a `catch (e) { …; throw e }` of the source.
    let run: Vec<bool> = (found.iter().zip(&lowered))
        .map(|(f, lowered)| *lowered && f.ways.0 + f.sides.0 > 0)
        .collect();
    let (mut returns, mut lost) = (true, false);
    for &(copy, ret) in taken {
        let around: Vec<usize> = (0..m.tries.len())
            .filter(|&t| m.tries[t].1.contains(&ret))
            .collect();
        let differs = |lowered: &[bool]| {
            let mut own = vec![Found::default(); m.tries.len()];
            let stray = m.run((ret, copy), &around, lowered, &mut own, true);
            let why = || own.iter().find_map(|f| f.why.clone()).unwrap_or_default();
            (stray || own.iter().any(|f| f.sides.0 != f.sides.1)).then(why)
        };
        if let Some(why) = differs(&lowered).and_then(|why| differs(&run).map(|_| why)) {
            returns = false;
            lost |= !around.iter().any(|&t| lowered[t]);
            log::info!(target: "finally_match", "F{function} {kind} return B{} not covered: {}", copy.0,
                why.chars().take(600).collect::<String>());
        }
    }
    for (t, f) in found.iter().enumerate().filter(|(t, _)| lowered[*t]) {
        let why: String = f.why.as_deref().unwrap_or("").chars().take(900).collect();
        log::info!(target: "finally_match", "F{function} {kind} B{} ways {}/{} sides {}/{} {why}",
            m.tries[t].0 .0, f.ways.0, f.ways.1, f.sides.0, f.sides.1);
    }
    let all = (found.iter()).all(|f| f.sides.0 == f.sides.1 || f.ways.0 == 0 && f.sides.0 == 0);
    Fit {
        sides: !stray && all,
        returns,
        lost,
        run: (found.iter().zip(&m.tries))
            .filter(|(f, _)| whole(f) && f.sides.0 > 0)
            .map(|(_, (catch, _))| catch.0)
            .collect(),
    }
}
