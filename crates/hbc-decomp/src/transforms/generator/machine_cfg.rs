// A v98 generator machine read off the step function's CFG, before structure
// recovery (GENERATOR_LIFT_PLAN.md G1). There a loop around a suspend is still a
// graph: a suspend is an edge from its block to the resume entry of the label it
// stores. `read` and the census change nothing; `rewrite` (G2) makes each such
// edge a `yield`.
//
// `hermesc` lowers the step to: a guard on the status slot (2 running, 3 done);
// `status = 2`; a chain of tests on the label slot, the last label being the
// chain's default; at each label the resume protocol on parameter 0 (1 throw, 2
// return, otherwise run); and each suspend `label = N; status = 1; return
// { value, done: false }`. Constants and copies are propagated by this point, so
// a register read is resolved through its single definition.

use crate::ir::{
    AssignTarget, BinaryOp, Binding, BlockId, Constant, Expression, MutVisitor, ObjectProperty,
    PropertyKey, Statement, Terminator, UnaryOp, Value, Visitor, CFG,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Mutex;

const ACTION: u32 = 0;
// The label of a machine with one state, which has none: a slot no code names.
const NO_LABEL: Slot = Slot {
    level: u32::MAX,
    slot: u32::MAX,
};
const RESUME: u32 = 1;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Slot {
    level: u32,
    slot: u32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Src {
    Slot(Slot),
    Param(u32),
    Int(i32),
}

#[derive(Debug, Clone)]
pub struct Suspend {
    // The block holding the `return { value, done: false }`.
    pub returns: BlockId,
    // The block storing the label: `returns`, or a block jumping to it.
    pub stores: BlockId,
    pub label: i32,
    pub value: Expression,
}

#[derive(Debug)]
pub struct Machine {
    pub status: Slot,
    pub label: Slot,
    // The source's `try`s (G3): the try-state slot, the one catch block, and
    // (state, catch label). Empty without a `try`.
    pub try_slot: Option<Slot>,
    pub catch_block: Option<BlockId>,
    pub catches: Vec<(i32, i32)>,
    // Label -> the block its resume protocol runs on to; a catch label's entry.
    pub resumes: BTreeMap<i32, BlockId>,
    pub suspends: Vec<Suspend>,
    // Blocks returning `{ value, done: true }` from the body.
    pub completes: Vec<BlockId>,
    // What the `.return` sides run on their way out: a `finally`'s copies.
    pub finally_copies: Vec<Vec<Statement>>,
    // The `.return` sides with no such plain copy, a finally that suspends or
    // holds a `try`: the label each belongs to (None for the default arm's)
    // and where it starts. `side_copy` reads them.
    pub sides: Vec<Side>,
    // Every label's `.return` side, for `finally_match`.
    pub all_sides: Vec<Side>,
    // `resumes`, with the labels only such a side comes to.
    pub all_resumes: BTreeMap<i32, BlockId>,
    // The blocks reached from the resume entries.
    pub body: BTreeSet<BlockId>,
    // Registers a label's protocol copies the resume value into, by the block
    // it runs on to: hermesc hoists `r = sent` above the `.return` test when
    // both ways read it. One defined elsewhere too (`dev = opts.dev ?? await
    // f()`) is assigned after the `yield`; dropped with the protocol, the
    // awaited value was lost.
    pub resume_copies: BTreeMap<BlockId, Vec<u32>>,
    // Label -> what runs between its dispatch and its own code, in order: code
    // hermesc hoisted above the `.return` test because both ways run it
    // (`slot = sent`), and constants it put in the dispatch. A suspend's
    // statements run after its `yield`.
    pub fronts: BTreeMap<i32, Vec<Statement>>,
    // Read past something that is not the plain protocol: code hoisted in
    // front of a test, a constant only the way here gives a register, a label
    // nothing enters. Such a body is taken only whole (`generate_ir`).
    pub inferred: bool,
}

// A label, or none for the dispatch's default arm, and a block.
pub type Side = (Option<i32>, BlockId);

// Registers with one definition, a constant other than an integer (those are
// `aliases`): the strings and the like hermesc hoists into the dispatch, which
// the body reads where a `delete` or a call kept them from propagation.
fn hoisted_constants(cfg: &CFG) -> HashMap<u32, Expression> {
    let mut out = HashMap::new();
    let mut seen = HashSet::new();
    for b in cfg.blocks() {
        for s in &b.statements {
            let r = match s {
                Statement::Assign {
                    target: AssignTarget::Binding(Binding::Register(r)),
                    ..
                } => *r,
                Statement::Delete {
                    result: Some(r), ..
                } => *r,
                _ => continue,
            };
            if !seen.insert(r) {
                out.remove(&r);
                continue;
            }
            if let Statement::Assign { value, .. } = s {
                let kept = match value {
                    Expression::Value(Value::Constant(c)) => !matches!(c, Constant::Integer(_)),
                    // `-4n`: a BigInt literal has no sign.
                    Expression::Unary {
                        op: UnaryOp::Neg,
                        operand,
                    } => matches!(
                        **operand,
                        Expression::Value(Value::Constant(Constant::BigInt(_)))
                    ),
                    e => is_engine_builtin(e),
                };
                if kept {
                    out.insert(r, value.clone());
                }
            }
        }
    }
    out
}

// Registers with one definition, outside `body`: a test of the resume value against
// constants (`(yield x) === "true"`), which hermesc computes once, in front of the
// dispatch. Every step computes it again, so each read of one is a read of the
// value sent in. The tests are those that run no code of the program's.
fn tested_early(
    cfg: &CFG,
    alias: &HashMap<u32, Src>,
    constants: &HashMap<u32, Expression>,
    body: &BTreeSet<BlockId>,
) -> HashMap<u32, Expression> {
    let known = |e: &Expression, out: &HashMap<u32, Expression>| -> Option<Expression> {
        let sent = || Expression::Value(Value::Parameter(RESUME));
        match e {
            Expression::Value(Value::Constant(_)) => Some(e.clone()),
            Expression::Value(Value::Parameter(RESUME)) => Some(sent()),
            Expression::Value(Value::Binding(Binding::Register(r))) => match alias.get(r) {
                Some(Src::Param(RESUME)) => Some(sent()),
                Some(Src::Int(n)) => Some(Expression::constant(Constant::Integer(*n))),
                Some(_) => None,
                None => constants.get(r).or_else(|| out.get(r)).cloned(),
            },
            _ => None,
        }
    };
    let nullish = |e: &Expression| {
        matches!(
            e,
            Expression::Value(Value::Constant(Constant::Null | Constant::Undefined))
        )
    };
    let mut written: HashMap<u32, usize> = HashMap::new();
    let mut tests = Vec::new();
    for b in cfg.blocks() {
        for s in &b.statements {
            let mut one = Regs::default();
            one.visit_statement(s);
            for r in one.defined {
                *written.entry(r).or_default() += 1;
            }
            if let Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(r)),
                value: value @ (Expression::Binary { .. } | Expression::Unary { .. }),
            } = s
            {
                if !body.contains(&b.id) {
                    tests.push((*r, value));
                }
            }
        }
    }
    let mut out = HashMap::new();
    for (r, value) in tests {
        if written.get(&r) != Some(&1) {
            continue;
        }
        let read = match value {
            Expression::Binary { op, left, right } => {
                let (Some(l), Some(r)) = (known(left, &out), known(right, &out)) else {
                    continue;
                };
                let plain = match op {
                    BinaryOp::StrictEq | BinaryOp::StrictNeq => true,
                    BinaryOp::Eq | BinaryOp::Neq => nullish(&l) || nullish(&r),
                    _ => false,
                };
                plain.then(|| Expression::Binary {
                    op: *op,
                    left: Box::new(l),
                    right: Box::new(r),
                })
            }
            Expression::Unary {
                op: op @ (UnaryOp::Not | UnaryOp::TypeOf),
                operand,
            } => known(operand, &out).map(|e| Expression::unary(*op, e)),
            _ => None,
        };
        if let Some(e) = read {
            out.insert(r, e);
        }
    }
    out
}

// `HermesBuiltin.makeAsyncIterator`: a function of the engine's, the same each time.
fn is_engine_builtin(e: &Expression) -> bool {
    let Expression::Member { object, .. } = e else {
        return false;
    };
    match object.as_ref() {
        Expression::Value(Value::Binding(Binding::Variable(v))) => v.name == "HermesBuiltin",
        Expression::Member {
            object,
            property: PropertyKey::Ident(p),
            ..
        } => p == "HermesBuiltin" && matches!(object.as_ref(), Expression::Value(Value::Global)),
        _ => false,
    }
}

// A `.return` side's copy of a finally as the rewrite leaves the rest: the
// constants it reads from the dispatch in place.
fn hoisted_in(cfg: &CFG, mut copy: Vec<Statement>) -> Vec<Statement> {
    struct Put<'c> {
        constants: &'c HashMap<u32, Expression>,
        defined: BTreeSet<u32>,
    }
    impl MutVisitor for Put<'_> {
        fn visit_expression(&mut self, e: &mut Expression) {
            if let Expression::Value(Value::Binding(Binding::Register(r))) = e {
                if !self.defined.contains(r) {
                    if let Some(c) = self.constants.get(r) {
                        *e = c.clone();
                        return;
                    }
                }
            }
            self.walk_expression(e);
        }
    }
    let constants = hoisted_constants(cfg);
    let mut regs = Regs::default();
    for s in &copy {
        regs.visit_statement(s);
    }
    let mut put = Put {
        constants: &constants,
        defined: regs.defined,
    };
    for s in &mut copy {
        put.visit_statement(s);
    }
    copy
}

// Registers with one definition, from a slot, a parameter or an integer.
fn aliases(cfg: &CFG) -> HashMap<u32, Src> {
    let mut out = HashMap::new();
    let mut seen = HashSet::new();
    for b in cfg.blocks() {
        for s in &b.statements {
            let Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(r)),
                value,
            } = s
            else {
                continue;
            };
            if !seen.insert(*r) {
                out.remove(r);
                continue;
            }
            if let Some(src) = direct(value) {
                out.insert(*r, src);
            }
        }
    }
    // A register defined again after its removal stays out: a third definition
    // finds it in `seen` as well.
    out
}

fn direct(e: &Expression) -> Option<Src> {
    match e {
        Expression::Value(Value::Binding(Binding::ClosureVar { level, slot, .. })) => {
            Some(Src::Slot(Slot {
                level: *level,
                slot: *slot,
            }))
        }
        Expression::Value(Value::Parameter(n)) => Some(Src::Param(*n)),
        Expression::Value(Value::Constant(Constant::Integer(n))) => Some(Src::Int(*n)),
        _ => None,
    }
}

// The try-state slot, its tested (state, catch label) arms, and the default arm's label.
type CatchChain = (Slot, Vec<(i32, i32)>, i32);

struct Reader<'a> {
    cfg: &'a CFG,
    alias: HashMap<u32, Src>,
    // What the rewrite puts in place of a register itself (`hoisted_constants`).
    constants: HashMap<u32, Expression>,
    // The slot holding which `try` the machine is in, 0 for none (G3).
    try_slot: Option<Slot>,
    // What each `.return` side runs before it returns: a `finally`'s copy.
    finally_copies: std::cell::RefCell<Vec<Vec<Statement>>>,
    // `.return` sides `finally_side` cannot read.
    late_sides: std::cell::RefCell<Vec<BlockId>>,
    all_sides: std::cell::RefCell<Vec<BlockId>>,
    resume_copies: std::cell::RefCell<BTreeMap<BlockId, Vec<u32>>>,
    // Constants registers with several definitions hold on the way from the
    // entry to the label being read, and past it to the end of its protocol.
    held: std::cell::RefCell<HashMap<u32, Src>>,
    // `Machine::inferred`.
    inferred: std::cell::Cell<bool>,
    // Only `next` and `throw` ever step the machine (`Machine::read`).
    awaited: bool,
}

impl<'a> Reader<'a> {
    fn new(cfg: &'a CFG, awaited: bool) -> Self {
        Reader {
            cfg,
            alias: aliases(cfg),
            constants: hoisted_constants(cfg),
            try_slot: None,
            finally_copies: Default::default(),
            late_sides: Default::default(),
            all_sides: Default::default(),
            resume_copies: Default::default(),
            held: Default::default(),
            inferred: Default::default(),
            awaited,
        }
    }

    fn src(&self, e: &Expression) -> Option<Src> {
        if let Expression::Value(Value::Binding(Binding::Register(r))) = e {
            return self.alias.get(r).copied().or_else(|| {
                let held = self.held.borrow().get(r).copied();
                if held.is_some() {
                    self.inferred.set(true);
                }
                held
            });
        }
        direct(e)
    }

    // A statement in front of the `.return` test that both ways run: a store
    // of a plain value into a register or a slot that is not the machine's.
    fn hoisted(&self, s: &Statement, status: Slot, label: Slot) -> bool {
        let own = |b: &Binding| match b {
            Binding::ClosureVar { level, slot, .. } => {
                let sl = Slot {
                    level: *level,
                    slot: *slot,
                };
                sl == status || sl == label || Some(sl) == self.try_slot
            }
            _ => false,
        };
        let Statement::Assign {
            target: AssignTarget::Binding(to),
            value: Expression::Value(v),
        } = s
        else {
            return false;
        };
        if own(to) {
            return false;
        }
        match v {
            Value::Constant(_) => true,
            Value::Parameter(n) => *n == RESUME,
            Value::Binding(b @ Binding::Register(r)) => {
                !own(b) && matches!(self.alias.get(r), Some(Src::Int(_) | Src::Param(RESUME)))
            }
            Value::Binding(b) => !own(b),
            _ => false,
        }
    }

    // What `stmts`, on the way to a label's code, leave in registers with
    // several definitions: those the rewrite does not read through, so a
    // definition dropped with the dispatch is lost.
    fn note_held(&self, stmts: &[&Statement], front: &mut Vec<Statement>) {
        for s in stmts {
            let Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(r)),
                value,
            } = s
            else {
                continue;
            };
            if self.alias.contains_key(r) || self.constants.contains_key(r) {
                continue;
            }
            let src = self.src(value);
            let mut held = self.held.borrow_mut();
            match src {
                Some(src @ Src::Int(_)) => {
                    held.insert(*r, src);
                }
                _ => {
                    held.remove(r);
                }
            }
            if matches!(value, Expression::Value(Value::Constant(_))) {
                front.push((*s).clone());
            }
        }
    }

    // `src ===/!== k`: the source, k, and the targets when equal and when not.
    fn test(&self, id: BlockId) -> Option<(Src, i32, BlockId, BlockId)> {
        let Terminator::Branch {
            condition:
                Expression::Binary {
                    op: op @ (BinaryOp::StrictEq | BinaryOp::StrictNeq),
                    left,
                    right,
                },
            true_target,
            false_target,
        } = &self.cfg.get(id)?.terminator
        else {
            return None;
        };
        let (src, k) = match (self.src(left)?, self.src(right)?) {
            (Src::Int(_), Src::Int(_)) => return None,
            (Src::Int(k), s) | (s, Src::Int(k)) => (s, k),
            _ => return None,
        };
        Some(if matches!(op, BinaryOp::StrictEq) {
            (src, k, *true_target, *false_target)
        } else {
            (src, k, *false_target, *true_target)
        })
    }

    // A statement with no effect of its own on the machine's path: a register
    // copy of a constant, a parameter or a slot, or an integer store to the status.
    fn trivial(&self, s: &Statement, status: Slot) -> bool {
        match s {
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(_)),
                value,
            } => self.src(value).is_some(),
            Statement::Comment(_) => true,
            _ => {
                matches!(self.slot_of(s), Some((sl, Some(Src::Int(_))))
                    if sl == status || Some(sl) == self.try_slot)
            }
        }
    }

    fn stores_try(&self, id: BlockId) -> bool {
        self.cfg.get(id).is_some_and(|b| {
            b.statements
                .iter()
                .any(|s| matches!(self.slot_of(s), Some((sl, _)) if Some(sl) == self.try_slot))
        })
    }

    // A jump through trivial blocks, stopping at a store of the try state: that
    // store is the program's, where the protocol's sides only mark it finished.
    fn skip_to_protocol(&self, mut id: BlockId, status: Slot) -> BlockId {
        for _ in 0..8 {
            let Some(b) = self.cfg.get(id) else { return id };
            match &b.terminator {
                Terminator::Jump(t)
                    if !self.stores_try(id)
                        && b.statements.iter().all(|s| self.trivial(s, status)) =>
                {
                    id = *t
                }
                _ => return id,
            }
        }
        id
    }

    fn skip(&self, mut id: BlockId, status: Slot) -> BlockId {
        for _ in 0..8 {
            let Some(b) = self.cfg.get(id) else { return id };
            match &b.terminator {
                Terminator::Jump(t) if b.statements.iter().all(|s| self.trivial(s, status)) => {
                    id = *t
                }
                _ => return id,
            }
        }
        id
    }

    // `{ value: v, done: d }` as `e` holds it at the end of block `id`.
    fn result(&self, id: BlockId, e: &Expression) -> Option<(Expression, bool)> {
        let stmts = &self.cfg.get(id)?.statements;
        let object = match e {
            Expression::Object { .. } => e,
            Expression::Value(Value::Binding(Binding::Register(r))) => {
                stmts.iter().rev().find_map(|s| match s {
                    Statement::Assign {
                        target: AssignTarget::Binding(Binding::Register(t)),
                        value,
                    } if t == r => Some(value),
                    _ => None,
                })?
            }
            _ => return None,
        };
        let Expression::Object { properties } = object else {
            return None;
        };
        if properties.len() != 2 {
            return None;
        }
        let prop = |name: &str| {
            properties
                .iter()
                .find(|p| matches!(&p.key, PropertyKey::Ident(k) if k.as_str() == name))
                .map(|p| &p.value)
        };
        let Expression::Value(Value::Constant(Constant::Bool(done))) = prop("done")? else {
            return None;
        };
        let mut value = prop("value")?.clone();
        // The value filled in by slot, once the object exists.
        if let Expression::Value(Value::Binding(Binding::Register(r))) = e {
            for s in stmts {
                if let Statement::Assign {
                    target: AssignTarget::Index { object, key },
                    value: v,
                } = s
                {
                    let same = matches!(
                        object,
                        Expression::Value(Value::Binding(Binding::Register(o))) if *o == *r
                    );
                    let first = matches!(
                        key,
                        Expression::Value(Value::Constant(Constant::Integer(0)))
                    );
                    if same && first {
                        value = v.clone();
                    }
                }
            }
        }
        Some((value, *done))
    }

    fn throw_side(&self, id: BlockId, status: Slot) -> bool {
        let id = self.skip(id, status);
        let Some(b) = self.cfg.get(id) else {
            return false;
        };
        b.statements.iter().all(|s| self.trivial(s, status))
            && matches!(&b.terminator, Terminator::Throw(e) if self.src(e) == Some(Src::Param(RESUME)))
    }

    fn return_side(&self, id: BlockId, status: Slot) -> bool {
        let id = self.skip(id, status);
        let Some(b) = self.cfg.get(id) else {
            return false;
        };
        let Terminator::Return(Some(e)) = &b.terminator else {
            return false;
        };
        matches!(self.result(id, e), Some((v, true)) if self.src(&v) == Some(Src::Param(RESUME)))
    }

    // A `.return` inside a `try`/`finally`: leave the try state, run the finally,
    // return the value. What it runs, or None if that is not all it does. A finally
    // with a branch or a `yield` of its own has no such straight line.
    fn finally_side(&self, id: BlockId, status: Slot) -> Option<Vec<Statement>> {
        self.straight_finally_side(id, status)
            .or_else(|| self.branching_finally_side(id, status))
    }

    fn straight_finally_side(&self, id: BlockId, status: Slot) -> Option<Vec<Statement>> {
        self.try_slot?;
        let mut out = Vec::new();
        let mut left_try = false;
        let mut at = id;
        for _ in 0..32 {
            let b = self.cfg.get(at)?;
            let object = match &b.terminator {
                Terminator::Return(Some(Expression::Value(Value::Binding(Binding::Register(
                    r,
                ))))) => Some(*r),
                _ => None,
            };
            for s in &b.statements {
                if let Some((sl, _)) = self.slot_of(s) {
                    if sl == status {
                        continue;
                    }
                    if Some(sl) == self.try_slot {
                        left_try = true;
                        continue;
                    }
                }
                if let Some(o) = object {
                    let of_result = match s {
                        Statement::Assign {
                            target: AssignTarget::Binding(Binding::Register(t)),
                            ..
                        } => *t == o,
                        Statement::Assign {
                            target: AssignTarget::Index { object: t, .. },
                            ..
                        } => {
                            matches!(t, Expression::Value(Value::Binding(Binding::Register(r))) if *r == o)
                        }
                        _ => false,
                    };
                    if of_result {
                        continue;
                    }
                }
                out.push(s.clone());
            }
            match &b.terminator {
                Terminator::Jump(t) => at = *t,
                Terminator::Return(Some(e)) => {
                    let (v, done) = self.result(at, e)?;
                    return (done && left_try && self.src(&v) == Some(Src::Param(RESUME)))
                        .then_some(out);
                }
                _ => return None,
            }
        }
        None
    }

    // A `.return` side whose finally branches (`finally { if (c) f() }`): every
    // way through it leaves the try and returns the resume value, with no
    // suspend and no way back into the machine. What it runs comes out
    // structured, the region alone, the same way the copies after the `try` and
    // in its catch do, so `fold_finally` can compare them.
    fn branching_finally_side(&self, id: BlockId, status: Slot) -> Option<Vec<Statement>> {
        let try_slot = self.try_slot?;
        let mut region = self.cfg.clone();
        region.entry = id;
        region.exception_handlers.clear();
        region.retain_reachable();
        if region.block_count() > 64 {
            return None;
        }
        let mut left_try = false;
        let ids: Vec<BlockId> = region.block_ids().collect();
        for b in ids {
            let block = region.get(b)?;
            let mut own = None;
            let object = match &block.terminator {
                Terminator::Jump(_) | Terminator::Branch { .. } => None,
                Terminator::Return(Some(e)) => {
                    let (v, done) = self.result(b, e)?;
                    if !done {
                        return None;
                    }
                    // `finally { return x }`: the value sent in is dropped. A slot may hold
                    // that value, which `side_copy` tells.
                    match self.src(&v) {
                        Some(Src::Param(RESUME)) => {}
                        Some(Src::Slot(_)) => return None,
                        _ => own = Some(v),
                    }
                    match e {
                        Expression::Value(Value::Binding(Binding::Register(r))) => Some(*r),
                        _ => None,
                    }
                }
                // `finally { if (c) throw e }`: thrown from the finally, on
                // this side as on the others.
                Terminator::Throw(_) => None,
                _ => return None,
            };
            let returns = object.is_some() || matches!(block.terminator, Terminator::Return(_));
            let mut kept = Vec::new();
            for s in &block.statements {
                match self.slot_of(s) {
                    Some((sl, _)) if sl == status => continue,
                    Some((sl, _)) if sl == try_slot => {
                        left_try = true;
                        continue;
                    }
                    _ => {}
                }
                let of_result = object.is_some_and(|o| match s {
                    Statement::Assign {
                        target: AssignTarget::Binding(Binding::Register(t)),
                        ..
                    } => *t == o,
                    Statement::Assign {
                        target: AssignTarget::Index { object: t, .. },
                        ..
                    } => matches!(t, Expression::Value(Value::Binding(Binding::Register(r))) if *r == o),
                    _ => false,
                });
                if !of_result {
                    kept.push(s.clone());
                }
            }
            let block = region.get_mut(b)?;
            block.statements = kept;
            if returns {
                block.terminator = Terminator::Return(own);
            }
        }
        if !left_try {
            return None;
        }
        let mut out = throws_first(crate::analysis::structure::probe(|| {
            crate::analysis::StructureAnalysis::analyze(&region)
                .root
                .to_statements(&region)
        }));
        // The region's one way out, last; anything else is not a finally's shape.
        if !end_of_side(&mut out) {
            return None;
        }
        struct Exits(bool);
        impl<'b> Visitor<'b> for Exits {
            fn visit_statement(&mut self, s: &'b Statement) {
                self.0 |= matches!(
                    s,
                    Statement::Return(None) | Statement::Break(_) | Statement::Continue(_)
                );
                self.walk_statement(s);
            }
        }
        let mut exits = Exits(false);
        for s in &out {
            exits.visit_statement(s);
        }
        (!exits.0).then_some(out)
    }

    // Whether the first test reached from `entry`, through straight-line
    // blocks, is a test of the action: a resume protocol, maybe with code in
    // front of it.
    fn tests_action_ahead(&self, entry: BlockId) -> bool {
        let mut n = entry;
        for _ in 0..16 {
            let Some(b) = self.cfg.get(n) else {
                return false;
            };
            match &b.terminator {
                Terminator::Jump(t) => n = *t,
                Terminator::Branch { .. } => {
                    return matches!(self.test(n), Some((Src::Param(ACTION), ..)));
                }
                _ => return false,
            }
        }
        false
    }

    // The block a label's resume protocol runs on to.
    fn protocol(
        &self,
        entry: BlockId,
        status: Slot,
        label: Slot,
        front: &mut Vec<Statement>,
    ) -> Result<BlockId, &'static str> {
        let mut copies = Vec::new();
        let mut note = |from: BlockId, to: BlockId| {
            let mut at = from;
            for _ in 0..16 {
                let Some(b) = self.cfg.get(at) else { return };
                for s in &b.statements {
                    if let Statement::Assign {
                        target: AssignTarget::Binding(Binding::Register(r)),
                        value,
                    } = s
                    {
                        if self.src(value) == Some(Src::Param(RESUME))
                            && self.alias.get(r) != Some(&Src::Param(RESUME))
                            && !copies.contains(r)
                        {
                            copies.push(*r);
                        }
                    }
                }
                match &b.terminator {
                    Terminator::Jump(t) if at != to => at = *t,
                    _ => return,
                }
            }
        };
        let mut n = self.skip_to_protocol(entry, status);
        note(entry, n);
        self.note_held(&between(self.cfg, entry, n), front);
        let (mut threw, mut returned) = (false, false);
        while !(threw && returned) {
            let b = self.cfg.get(n).ok_or("protocol: no block")?;
            // Past the `.throw` test, code both the `.return` side and the
            // label's own run (`Reader::hoisted`) is the front of each.
            let in_front = |s: &Statement| threw && self.hoisted(s, status, label);
            if self.stores_try(n)
                || !b
                    .statements
                    .iter()
                    .all(|s| self.trivial(s, status) || in_front(s))
            {
                if log::log_enabled!(target: "genlift_front", log::Level::Trace) {
                    let first = b
                        .statements
                        .iter()
                        .find(|s| !self.trivial(s, status) && !in_front(s));
                    log::trace!(target: "genlift_front", "try {} first {}", self.stores_try(n),
                        first.map(|s| crate::pipeline::stage_dump::render(std::slice::from_ref(s))).unwrap_or_default().trim());
                }
                return Err("protocol: code in front");
            }
            for s in &b.statements {
                if self.trivial(s, status) {
                    self.note_held(&[s], front);
                } else {
                    self.inferred.set(true);
                    front.push(s.clone());
                }
            }
            let Some((Src::Param(ACTION), k, on, off)) = self.test(n) else {
                return Err("protocol: not a test of the action");
            };
            if k == 2 && !returned {
                self.all_sides.borrow_mut().push(on);
            }
            match k {
                1 if !threw && self.throw_side(on, status) => threw = true,
                2 if !returned && self.return_side(on, status) => returned = true,
                // Nothing calls `.return`, so the side never runs.
                2 if !returned && self.awaited => returned = true,
                2 if !returned => {
                    match self.finally_side(on, status) {
                        Some(copy) => self
                            .finally_copies
                            .borrow_mut()
                            .push(hoisted_in(self.cfg, copy)),
                        None if self.try_slot.is_some() => {
                            self.late_sides.borrow_mut().push(on);
                        }
                        None => return Err("protocol: unexpected branch"),
                    }
                    returned = true;
                }
                _ => return Err("protocol: unexpected branch"),
            }
            n = if threw && returned {
                off
            } else {
                let next = self.skip_to_protocol(off, status);
                note(off, next);
                self.note_held(&between(self.cfg, off, next), front);
                next
            };
        }
        if !copies.is_empty() {
            self.resume_copies
                .borrow_mut()
                .entry(n)
                .or_default()
                .extend(copies);
        }
        Ok(n)
    }

    // Whether everything reached from `entry` is a prologue that ends in
    // suspends of `undefined`: no way back to the dispatch or into another
    // label's code, and no completion. The label stores beside the suspends
    // and the reads of the action are checked with the rest of the body.
    fn prologue_only(
        &self,
        entry: BlockId,
        dispatch: BlockId,
        entries: &BTreeMap<i32, BlockId>,
    ) -> bool {
        let mut seen = BTreeSet::new();
        let mut stack = vec![entry];
        let mut suspends = 0;
        while let Some(id) = stack.pop() {
            if !seen.insert(id) {
                continue;
            }
            if id == dispatch || (id != entry && entries.values().any(|&e| e == id)) {
                return false;
            }
            let Some(b) = self.cfg.get(id) else {
                return false;
            };
            match &b.terminator {
                Terminator::Return(Some(e)) => {
                    let undefined = matches!(
                        self.result(id, e),
                        Some((
                            Expression::Value(Value::Constant(Constant::Undefined)),
                            false
                        ))
                    );
                    if !undefined {
                        return false;
                    }
                    suspends += 1;
                }
                Terminator::Return(None) => return false,
                Terminator::Throw(_) => {}
                _ => stack.extend(b.successors()),
            }
        }
        suspends > 0
    }

    // The block a catch's arm stores a label in and rejoins the dispatch from.
    fn catch_arm(&self, id: BlockId, label: Slot, dispatch: BlockId) -> Option<i32> {
        let b = self.cfg.get(id)?;
        matches!(b.terminator, Terminator::Jump(t) if t == dispatch)
            .then(|| self.label_store(id, label))
            .flatten()
    }

    // The source's `try`s, all through one catch: it keeps the exception in a
    // slot, then tests the try state: 0 rethrows, k stores k's catch label and
    // rejoins the dispatch. The last arm is the chain's default, its state known
    // only from the stores in the body.
    fn read_catch(
        &self,
        catch: BlockId,
        status: Slot,
        label: Slot,
        dispatch: BlockId,
    ) -> Result<CatchChain, &'static str> {
        const NOT: &str = "a try in the source: not one catch chain";
        let Some((Src::Slot(slot), 0, on, mut n)) = self.test(catch) else {
            return Err(NOT);
        };
        if slot == status || slot == label || !self.own_catch(on, status) {
            return Err(NOT);
        }
        // Through jumps: a `yield*` lifted out of the machine (L4) leaves the
        // test of its try state a jump to the next.
        n = self.skip(n, status);
        let mut arms = Vec::new();
        while let Some((Src::Slot(s), k, on, off)) = self.test(n) {
            if s != slot {
                return Err(NOT);
            }
            arms.push((k, self.catch_arm(on, label, dispatch).ok_or(NOT)?));
            n = self.skip(off, status);
        }
        let default = self.catch_arm(n, label, dispatch).ok_or(NOT)?;
        Ok((slot, arms, default))
    }

    fn slot_of(&self, s: &Statement) -> Option<(Slot, Option<Src>)> {
        match s {
            Statement::Assign {
                target: AssignTarget::Binding(Binding::ClosureVar { level, slot, .. }),
                value,
            } => Some((
                Slot {
                    level: *level,
                    slot: *slot,
                },
                self.src(value),
            )),
            _ => None,
        }
    }

    fn label_store(&self, id: BlockId, label: Slot) -> Option<i32> {
        self.cfg
            .get(id)?
            .statements
            .iter()
            .rev()
            .find_map(|s| match self.slot_of(s) {
                Some((sl, Some(Src::Int(k)))) if sl == label => Some(k),
                _ => None,
            })
    }

    // A catch that only marks the machine done and rethrows: the machine's own. One
    // whose `try`s hermesc folded away still keeps the error in their slot, which
    // nothing reads once the machine is done.
    fn own_catch(&self, id: BlockId, status: Slot) -> bool {
        let id = self.skip(id, status);
        let Some(b) = self.cfg.get(id) else {
            return false;
        };
        let Terminator::Throw(thrown) = &b.terminator else {
            return false;
        };
        b.statements.iter().all(|s| {
            self.trivial(s, status)
                || matches!(s, Statement::Assign {
                        target: AssignTarget::Binding(Binding::ClosureVar { .. }),
                        value,
                    } if value == thrown)
                || matches!(
                    s,
                    Statement::Assign {
                        target: AssignTarget::Binding(Binding::Register(_)),
                        ..
                    }
                )
        })
    }
}

// The statements of the blocks from `from` up to `to`, which only jump.
fn between(cfg: &CFG, from: BlockId, to: BlockId) -> Vec<&Statement> {
    let mut out = Vec::new();
    let mut at = from;
    for _ in 0..16 {
        if at == to {
            break;
        }
        let Some(b) = cfg.get(at) else { break };
        out.extend(&b.statements);
        match &b.terminator {
            Terminator::Jump(t) => at = *t,
            _ => break,
        }
    }
    out
}

// Registers read from `from` on before anything on the way writes them.
fn live_at(cfg: &CFG, from: BlockId) -> BTreeSet<u32> {
    let mut region = Vec::new();
    let mut seen = BTreeSet::new();
    let mut stack = vec![from];
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        if let Some(b) = cfg.get(id) {
            region.push(id);
            stack.extend(b.successors());
        }
    }
    let mut live: BTreeMap<BlockId, BTreeSet<u32>> = BTreeMap::new();
    loop {
        let mut changed = false;
        for &id in region.iter().rev() {
            let Some(b) = cfg.get(id) else { continue };
            let mut now: BTreeSet<u32> = b
                .successors()
                .iter()
                .filter_map(|t| live.get(t))
                .flatten()
                .copied()
                .collect();
            let mut end = Regs::default();
            for e in terminator_expressions(&mut b.terminator.clone()) {
                end.visit_expression(e);
            }
            now.extend(end.read);
            for s in b.statements.iter().rev() {
                let mut one = Regs::default();
                one.visit_statement(s);
                now.retain(|r| !one.defined.contains(r));
                now.extend(one.read);
            }
            if live.get(&id) != Some(&now) {
                live.insert(id, now);
                changed = true;
            }
        }
        if !changed {
            return live.remove(&from).unwrap_or_default();
        }
    }
}

// `front` without the registers the code at `to` never reads.
fn live_front(cfg: &CFG, to: BlockId, front: Vec<Statement>) -> Vec<Statement> {
    if front.is_empty() {
        return front;
    }
    let mut live = live_at(cfg, to);
    let mut out = Vec::new();
    for s in front.into_iter().rev() {
        if let Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(r)),
            ..
        } = &s
        {
            if !live.remove(r) {
                continue;
            }
        }
        let mut one = Regs::default();
        one.visit_statement(&s);
        live.extend(one.read);
        out.push(s);
    }
    out.reverse();
    out
}

// A copy of the machine whose catch tests the try state one by one: from ten states
// on, hermesc makes a jump table of the tests. None if it has no such table.
pub fn chain_catch_table(cfg: &CFG) -> Option<CFG> {
    let r = Reader::new(cfg, false);
    let mut out: Option<CFG> = None;
    let catches: BTreeSet<BlockId> = (cfg.exception_handlers.iter())
        .map(|h| h.catch_block)
        .collect();
    for catch in catches {
        let Some(Terminator::Switch {
            value,
            cases,
            default,
        }) = cfg.get(catch).map(|b| &b.terminator)
        else {
            continue;
        };
        if !matches!(r.src(value), Some(Src::Slot(_))) {
            continue;
        }
        // State 0 rethrows; every other stores its label and rejoins the dispatch.
        let mut rethrow = None;
        let mut joins = BTreeSet::new();
        let mut arm = |to: BlockId| {
            let b = cfg.get(to)?;
            let Terminator::Jump(dispatch) = b.terminator else {
                return None;
            };
            let stored = b.statements.iter().rev().find_map(|s| match r.slot_of(s) {
                Some((slot, Some(Src::Int(_)))) => Some(slot),
                _ => None,
            })?;
            joins.insert((dispatch, stored.level, stored.slot));
            Some(())
        };
        let mut tests = Vec::new();
        let mut read = arm(*default).is_some();
        for (k, to) in cases {
            if matches!(r.src(k), Some(Src::Int(0))) {
                rethrow = Some((k.clone(), *to));
            } else {
                read &= matches!(r.src(k), Some(Src::Int(_))) && arm(*to).is_some();
                tests.push((k.clone(), *to));
            }
        }
        let Some(rethrow) = rethrow.filter(|&(_, to)| {
            read && matches!(
                cfg.get(to).map(|b| &b.terminator),
                Some(Terminator::Throw(_))
            )
        }) else {
            continue;
        };
        if joins.len() != 1 {
            continue;
        }
        tests.insert(0, rethrow);
        let out = out.get_or_insert_with(|| cfg.clone());
        let mut at = catch;
        for (i, (k, to)) in tests.iter().enumerate() {
            let next = if i + 1 < tests.len() {
                out.create_block()
            } else {
                *default
            };
            if let Some(b) = out.get_mut(at) {
                b.set_terminator(Terminator::Branch {
                    condition: Expression::Binary {
                        op: BinaryOp::StrictEq,
                        left: Box::new(value.clone()),
                        right: Box::new(k.clone()),
                    },
                    true_target: *to,
                    false_target: next,
                });
            }
            at = next;
        }
    }
    out
}

// A copy of the machine whose dead ends are ends: a label's code never runs
// into another label's protocol, which only the dispatch reaches, so where a
// call is all that stands in front of one, hermesc found the call never comes
// back (a function that always throws) and left its block to run on into
// whatever was laid out next. None if there is no such block.
pub fn cut_dead_ends(cfg: &CFG) -> Option<CFG> {
    let r = Reader::new(cfg, false);
    let calls = |s: &Statement| {
        matches!(
            s,
            Statement::Expr(Expression::Call { .. })
                | Statement::Assign {
                    target: AssignTarget::Binding(Binding::Register(_)),
                    value: Expression::Call { .. },
                }
        )
    };
    let ends: Vec<BlockId> = cfg
        .blocks_with_ids()
        .filter(|(_, b)| {
            matches!(b.terminator, Terminator::Jump(t)
                if matches!(r.test(t), Some((Src::Param(ACTION), ..))))
                && b.statements
                    .iter()
                    .rfind(|s| !matches!(s, Statement::Comment(_)))
                    .is_some_and(calls)
        })
        .map(|(id, _)| id)
        .collect();
    if ends.is_empty() {
        return None;
    }
    let done = Expression::Object {
        properties: vec![
            ObjectProperty {
                key: PropertyKey::Ident("value".into()),
                value: Expression::constant(Constant::Undefined),
            },
            ObjectProperty {
                key: PropertyKey::Ident("done".into()),
                value: Expression::constant(Constant::Bool(true)),
            },
        ],
    };
    let mut cut = cfg.clone();
    for id in ends {
        if let Some(b) = cut.get_mut(id) {
            b.terminator = Terminator::Return(Some(done.clone()));
        }
    }
    Some(cut)
}

// Reads of the action or of the machine's own slots, and stores into the slots.
struct Scan<'r> {
    reader: &'r Reader<'r>,
    status: Slot,
    label: Slot,
    try_slot: Option<Slot>,
    action: bool,
    slots_read: bool,
    label_stores: usize,
    bad_status: bool,
    // A machine with one state and no protocol resumes at the dispatch
    // itself, where the status is set running.
    running_in_body: bool,
    // Whether the block scanned runs only on the first entry (`first_run`).
    first: bool,
}

// The blocks that run only on the first entry, label 0, before any suspend:
// there the label is 0 (the dispatch tested it) and the status its initial 0
// (label 0 is entered once, by the first `next()`). hermesc reads a register
// still holding either there, to fill a slot of the outer environment.
fn first_run(
    cfg: &CFG,
    resumes: &BTreeMap<i32, BlockId>,
    stores: &BTreeSet<BlockId>,
) -> BTreeSet<BlockId> {
    let reach = |starts: Vec<BlockId>| {
        let mut seen = BTreeSet::new();
        let mut stack = starts;
        while let Some(id) = stack.pop() {
            if !seen.insert(id) || stores.contains(&id) {
                continue;
            }
            if let Some(b) = cfg.get(id) {
                stack.extend(b.successors());
            }
        }
        seen
    };
    let Some(&zero) = resumes.get(&0) else {
        return BTreeSet::new();
    };
    let first = reach(vec![zero]);
    let others = reach(
        resumes
            .iter()
            .filter(|(k, _)| **k != 0)
            .map(|(_, b)| *b)
            .collect(),
    );
    first.difference(&others).copied().collect()
}

impl<'a> Visitor<'a> for Scan<'_> {
    fn visit_statement(&mut self, s: &'a Statement) {
        if let Some((sl, v)) = self.reader.slot_of(s) {
            if sl == self.label {
                self.label_stores += 1;
                return;
            }
            if sl == self.status {
                let running = self.running_in_body && v == Some(Src::Int(2));
                self.bad_status |= !running && !matches!(v, Some(Src::Int(1 | 3)));
                return;
            }
            if Some(sl) == self.try_slot {
                self.bad_status |= !matches!(v, Some(Src::Int(_)));
                return;
            }
        }
        // A register's copy of the machine's values is no read until it is used.
        if let Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(_)),
            value,
        } = s
        {
            if self.reader.src(value).is_some() {
                return;
            }
        }
        self.walk_statement(s);
    }
    fn visit_expression(&mut self, e: &'a Expression) {
        let through_register = matches!(e, Expression::Value(Value::Binding(Binding::Register(_))));
        match self.reader.src(e) {
            Some(Src::Param(ACTION)) => self.action = true,
            // A register holding the label or the status, read on the first
            // entry: 0, put in by the rewrite.
            Some(Src::Slot(s))
                if self.first && through_register && (s == self.status || s == self.label) => {}
            Some(Src::Slot(s))
                if s == self.status || s == self.label || Some(s) == self.try_slot =>
            {
                self.slots_read = true
            }
            _ => {}
        }
        self.walk_expression(e);
    }
}

// `awaited`: the machine is an async function's, which only `next` and `throw`
// ever step (`asyncToGenerator`, `spawnAsync`). What its `.return` sides run is
// then dead, and whatever they hold is no reason to leave it raw.
pub fn read(cfg: &CFG, awaited: bool) -> Result<Machine, &'static str> {
    read_from(cfg, awaited, None)
}

// `read`, or with `from` the same machine entered at one `.return` side: label 0
// starts there, and what only the rest reaches falls away.
fn read_from(cfg: &CFG, awaited: bool, from: Option<Side>) -> Result<Machine, &'static str> {
    let mut r = Reader::new(cfg, awaited);
    // Every statement on the way to a label's test, the entry's first.
    let mut way: Vec<&Statement> = Vec::new();
    let all_of = |id: BlockId| cfg.get(id).into_iter().flat_map(|b| &b.statements);
    // The status guard.
    let mut n = cfg.entry;
    let mut status = None;
    while let Some((Src::Slot(s), 2 | 3, _, off)) = r.test(n) {
        if status.is_some_and(|st| st != s) {
            break;
        }
        status = Some(s);
        way.extend(all_of(n));
        n = off;
    }
    let status = status.ok_or("not a machine: no status guard")?;
    // `status = 2`, then the chain of label tests.
    let guard_off = n;
    n = r.skip(n, status);
    let stores_in = |at: BlockId, k: i32| {
        cfg.get(at).is_some_and(|b| {
            b.statements.iter().any(
                |s| matches!(r.slot_of(s), Some((sl, Some(Src::Int(v)))) if sl == status && v == k),
            )
        })
    };
    let stores = |k: i32| stores_in(n, k);
    // The blocks `skip` stepped through to here, this one last.
    let mut path = vec![guard_off];
    while let Some(&last) = path.last() {
        match cfg.get(last).map(|b| &b.terminator) {
            Some(Terminator::Jump(t)) if last != n && path.len() < 9 => path.push(*t),
            _ => break,
        }
    }
    // A body that completes at once (`async () => false`) cannot be entered
    // again while it runs: hermesc stores no running status, only done, and
    // returns. A machine with one state, its body this block.
    let at_once = !stores(2)
        && path.iter().any(|&b| stores_in(b, 3))
        && matches!(
            cfg.get(n).map(|b| &b.terminator),
            Some(Terminator::Return(Some(_)))
        );
    // The running store can sit in a block `skip` stepped through: a machine
    // whose `yield*` loops were lifted (L4) keeps only label 0, and its label
    // test became a jump.
    let running = stores(2) || path.iter().any(|&b| stores_in(b, 2));
    if !running && !at_once {
        return Err("no running store after the guard");
    }
    let dispatch = n;
    way.extend(between(cfg, guard_off, dispatch));
    let mut entries: BTreeMap<i32, BlockId> = BTreeMap::new();
    let mut ways: BTreeMap<i32, usize> = BTreeMap::new();
    let mut label = None;
    while let Some((Src::Slot(s), k, on, off)) = r.test(n) {
        if s == status || label.is_some_and(|l| l != s) {
            break;
        }
        label = Some(s);
        entries.insert(k, on);
        way.extend(all_of(n));
        ways.insert(k, way.len());
        n = r.skip(off, status);
        way.extend(between(cfg, off, n));
    }
    // Many labels: one jump table on the label slot, the chain's default its
    // default (`UIntSwitchImm`).
    if label.is_none() {
        if let Some(Terminator::Switch {
            value,
            cases,
            default,
        }) = cfg.get(n).map(|b| &b.terminator)
        {
            if let Some(Src::Slot(s)) = r.src(value) {
                if s != status {
                    for (c, t) in cases {
                        let Some(Src::Int(k)) = r.src(c) else {
                            return Err("a label switch case that is no integer");
                        };
                        if entries.insert(k, *t).is_some() {
                            return Err("a label switch with a label twice");
                        }
                    }
                    label = Some(s);
                    way.extend(all_of(n));
                    ways.extend(entries.keys().map(|&k| (k, way.len())));
                    n = r.skip(*default, status);
                    way.extend(between(cfg, *default, n));
                }
            }
        }
    }
    // No label test: a machine with one state, a body that never suspends
    // (`function* () {}`, an `async` function with no `await`). The label slot
    // is never stored, and the default arm is label 0.
    let single = label.is_none();
    let label = label.unwrap_or(NO_LABEL);
    // A `try` in the source: its catch stores a label and rejoins the dispatch,
    // and that label has no resume protocol. The machine's own catch only marks
    // it done and rethrows.
    let mut catch_blocks: BTreeSet<BlockId> = BTreeSet::new();
    for h in &cfg.exception_handlers {
        if !r.own_catch(h.catch_block, status) {
            catch_blocks.insert(h.catch_block);
        }
    }
    if catch_blocks.len() > 1 {
        return Err("a try in the source: several catch blocks");
    }
    let catch_block = catch_blocks.into_iter().next();
    let mut arms = Vec::new();
    let mut default_arm = None;
    if let Some(c) = catch_block {
        let (slot, a, d) = r.read_catch(c, status, label, dispatch)?;
        r.try_slot = Some(slot);
        arms = a;
        default_arm = Some(d);
    }
    let catch_labels: BTreeSet<i32> = arms.iter().map(|&(_, k)| k).chain(default_arm).collect();
    let mut resumes = BTreeMap::new();
    let mut sides: Vec<Side> = Vec::new();
    let mut all_sides: Vec<Side> = Vec::new();
    let mut fronts: BTreeMap<i32, Vec<Statement>> = BTreeMap::new();
    // The constants the way to a label leaves in registers.
    let from_dispatch = |r: &Reader, way: &[&Statement]| {
        let mut front = Vec::new();
        r.held.borrow_mut().clear();
        r.note_held(way, &mut front);
        front
    };
    let stored: BTreeSet<i32> = cfg
        .blocks()
        .flat_map(|b| &b.statements)
        .filter_map(|s| match r.slot_of(s) {
            Some((sl, Some(Src::Int(k)))) if sl == label => Some(k),
            _ => None,
        })
        .collect();
    for (&k, &e) in &entries {
        // A label nothing stores: a folded `try`'s catch label.
        if k != 0 && !stored.contains(&k) {
            r.inferred.set(true);
            continue;
        }
        let mut front = from_dispatch(&r, &way[..ways[&k]]);
        if catch_labels.contains(&k) {
            resumes.insert(k, e);
            fronts.insert(k, live_front(cfg, e, front));
            continue;
        }
        let bare = front.clone();
        let entered = r.protocol(e, status, label, &mut front);
        sides.extend(r.late_sides.take().into_iter().map(|b| (Some(k), b)));
        all_sides.extend(r.all_sides.take().into_iter().map(|b| (Some(k), b)));
        fronts.insert(
            k,
            match entered {
                Ok(b) => live_front(cfg, b, front),
                Err(_) => live_front(cfg, e, bare),
            },
        );
        match entered {
            Ok(b) => {
                resumes.insert(k, b);
            }
            // HBC 99, an async arrow with non-simple parameters: the entry
            // label runs the parameters' prologue and suspends once, with no
            // resume protocol in front (the outer function steps it with one
            // `.next()` before anyone can call `.return`). hermesc
            // ESTreeIRGen-func.cpp, `genCapturingFunction`, GeneratorInnerArrow.
            Err(_) if k == 0 && r.prologue_only(e, dispatch, &entries) => {
                resumes.insert(k, e);
            }
            // HBC 99, an async function with simple parameters: its inner
            // generator starts at the body, with no resume protocol at all
            // (only `spawnAsync`'s first `.next()` ever enters it). hermesc
            // ESTreeIRGen-func.cpp, `genCapturingFunction`'s `else` branch.
            Err(_) if k == 0 && !r.tests_action_ahead(e) => {
                resumes.insert(k, e);
            }
            Err(why) => return Err(why),
        }
    }
    // A catch label the chain does not test is its default.
    let mut default_used = false;
    for &k in &catch_labels {
        if !entries.contains_key(&k) {
            if default_used {
                return Err("several labels the chain does not test");
            }
            default_used = true;
            resumes.insert(k, n);
            fronts.insert(k, live_front(cfg, n, from_dispatch(&r, &way)));
        }
    }
    let mut default_front = from_dispatch(&r, &way);
    // The body, from the resume entries.
    let default_resume = if default_used {
        Err("the default label is a catch's")
    } else if single && !r.tests_action_ahead(n) {
        // The one state of an `async` function with no `await` and no
        // protocol (see label 0 above).
        Ok(n)
    } else {
        r.protocol(n, status, label, &mut default_front)
    };
    if let Ok(d) = default_resume {
        default_front = live_front(cfg, d, default_front);
    }
    sides.extend(r.late_sides.take().into_iter().map(|b| (None, b)));
    all_sides.extend(r.all_sides.take().into_iter().map(|b| (None, b)));
    let all_resumes = resumes.clone();
    if let Some((k, start)) = from {
        let to = k.and_then(|k| ways.get(&k).copied()).unwrap_or(way.len());
        let front = from_dispatch(&r, &way[..to]);
        resumes.insert(0, start);
        fronts.insert(0, live_front(cfg, start, front));
        sides.clear();
    }
    r.held.borrow_mut().clear();
    let mut body = BTreeSet::new();
    let mut stack: Vec<BlockId> = resumes.values().copied().collect();
    stack.extend(default_resume.iter().copied());
    while let Some(id) = stack.pop() {
        if body.insert(id) {
            if let Some(b) = cfg.get(id) {
                stack.extend(b.successors());
            }
        }
    }
    let mut suspends = Vec::new();
    let mut completes = Vec::new();
    for &id in &body {
        let Some(b) = cfg.get(id) else { continue };
        let Terminator::Return(ret) = &b.terminator else {
            continue;
        };
        let (value, done) = ret
            .as_ref()
            .and_then(|e| r.result(id, e))
            .ok_or("a return that is no result object")?;
        if done {
            completes.push(id);
            continue;
        }
        if let Some(k) = r.label_store(id, label) {
            suspends.push(Suspend {
                returns: id,
                stores: id,
                label: k,
                value,
            });
            continue;
        }
        let preds = cfg.predecessors(id);
        if preds.is_empty() {
            return Err("a suspend with no way in");
        }
        for p in preds {
            let jumps = cfg
                .get(p)
                .is_some_and(|b| matches!(b.terminator, Terminator::Jump(t) if t == id));
            let k = r
                .label_store(p, label)
                .filter(|_| jumps)
                .ok_or("no label store beside a suspend")?;
            suspends.push(Suspend {
                returns: id,
                stores: p,
                label: k,
                value: value.clone(),
            });
        }
    }
    // A stored label the chain does not test is its default.
    let missing: BTreeSet<i32> = suspends
        .iter()
        .map(|s| s.label)
        .filter(|k| !resumes.contains_key(k))
        .collect();
    match (missing.iter().next(), missing.len(), default_resume) {
        (None, _, _) => {}
        (Some(&k), 1, Ok(d)) => {
            resumes.insert(k, d);
            fronts.insert(k, default_front.clone());
        }
        (Some(_), 1, Err(why)) => return Err(why),
        _ => return Err("several labels the chain does not test"),
    }
    if single {
        if !suspends.is_empty() || catch_block.is_some() {
            return Err("no label test");
        }
        if from.is_none() {
            resumes.insert(0, default_resume?);
            fronts.insert(0, default_front);
        }
    }
    if !resumes.contains_key(&0) {
        return Err("no entry label");
    }
    // The states the body stores: the one no arm tests is the default arm's.
    let mut catches = arms;
    if let (Some(slot), Some(d)) = (r.try_slot, default_arm) {
        let mut states = BTreeSet::new();
        for &id in &body {
            let Some(b) = cfg.get(id) else { continue };
            for s in &b.statements {
                if let Some((sl, Some(Src::Int(k)))) = r.slot_of(s) {
                    if sl == slot && k != 0 {
                        states.insert(k);
                    }
                }
            }
        }
        let mut untested = states
            .into_iter()
            .filter(|k| !catches.iter().any(|&(s, _)| s == *k));
        if let Some(k) = untested.next() {
            if untested.next().is_some() {
                return Err("a try in the source: several states no arm tests");
            }
            catches.push((k, d));
        }
    }
    // A label no reachable code stores is never entered, nor a catch whose
    // state none does: hermesc folds a condition after it has laid the labels
    // out, and leaves the states past it in the dispatch.
    let mut entered = BTreeSet::from([0]);
    let mut reached = BTreeSet::new();
    let mut work = vec![0];
    while let Some(k) = work.pop() {
        let mut stack: Vec<BlockId> = resumes.get(&k).copied().into_iter().collect();
        while let Some(id) = stack.pop() {
            if !reached.insert(id) {
                continue;
            }
            let Some(b) = cfg.get(id) else { continue };
            stack.extend(b.successors());
            let states = b.statements.iter().filter_map(|s| match r.slot_of(s) {
                Some((sl, Some(Src::Int(k)))) if Some(sl) == r.try_slot => Some(k),
                _ => None,
            });
            let caught = states.filter_map(|st| {
                let &(_, l) = catches.iter().find(|&&(s, _)| s == st)?;
                Some(l)
            });
            let resumed = suspends.iter().filter(|s| s.stores == id).map(|s| s.label);
            for l in caught.chain(resumed) {
                if entered.insert(l) {
                    work.push(l);
                }
            }
        }
    }
    // From one side, that can be the default arm's too, which no label names then.
    if from.is_some() || resumes.keys().any(|k| !entered.contains(k)) {
        r.inferred.set(true);
        resumes.retain(|k, _| entered.contains(k));
        catches.retain(|(_, k)| entered.contains(k));
        suspends.retain(|s| reached.contains(&s.stores));
        completes.retain(|b| reached.contains(b));
        body = reached;
    }
    // A side of a label only another side enters counts too: it is what a
    // second `.return` runs while the first one's finally is suspended.
    if !sides.is_empty() {
        r.inferred.set(true);
    }
    fronts.retain(|k, f| resumes.contains_key(k) && !f.is_empty());
    let mut scan = Scan {
        reader: &r,
        status,
        label,
        try_slot: r.try_slot,
        action: false,
        slots_read: false,
        label_stores: 0,
        bad_status: false,
        running_in_body: single && resumes.get(&0) == Some(&dispatch),
        first: false,
    };
    let suspend_stores: BTreeSet<BlockId> = suspends.iter().map(|s| s.stores).collect();
    let first = first_run(cfg, &resumes, &suspend_stores);
    for &id in &body {
        scan.first = first.contains(&id);
        let Some(b) = cfg.get(id) else { continue };
        for s in &b.statements {
            scan.visit_statement(s);
        }
        match &b.terminator {
            Terminator::Branch { condition, .. } => scan.visit_expression(condition),
            Terminator::Throw(e) | Terminator::Return(Some(e)) => scan.visit_expression(e),
            Terminator::Switch { value, .. } => scan.visit_expression(value),
            _ => {}
        }
    }
    if scan.action {
        return Err("the body reads the action");
    }
    if scan.slots_read {
        return Err("the body reads the status or label");
    }
    if scan.bad_status {
        return Err("an unexpected status store");
    }
    let stores: BTreeSet<BlockId> = suspends.iter().map(|s| s.stores).collect();
    if scan.label_stores != stores.len() {
        return Err("a label store away from a suspend");
    }
    let try_slot = r.try_slot;
    Ok(Machine {
        status,
        label,
        try_slot,
        catch_block,
        catches,
        resumes,
        suspends,
        completes,
        finally_copies: r.finally_copies.take(),
        sides,
        all_sides,
        all_resumes,
        resume_copies: r.resume_copies.take(),
        fronts,
        body,
        inferred: r.inferred.get(),
    })
}

// Before a `yield` while `rewrite` runs, the suspend it is of: blocks are split at the ends
// of their `try`s. `take_marks` has them out again.
const SUSPEND: &str = "suspend of block ";

fn take_marks(lifted: &mut CFG) -> BTreeMap<BlockId, BlockId> {
    let mut at = BTreeMap::new();
    for b in lifted.blocks_mut() {
        let id = b.id;
        b.statements.retain(|s| {
            let Statement::Comment(c) = s else {
                return true;
            };
            let of = c.strip_prefix(SUSPEND).and_then(|n| n.parse().ok());
            at.extend(of.map(|n| (BlockId(n), id)));
            of.is_none()
        });
    }
    at
}

// The blocks of each copy taken from before a `return` put beside the body: where each
// begins, and its `return`.
pub fn with_taken(both: &mut CFG, taken: &[(CFG, BlockId)]) -> Vec<(BlockId, BlockId)> {
    let mut at = Vec::new();
    for (copy, ret) in taken {
        let to: BTreeMap<BlockId, BlockId> = (copy.block_ids())
            .map(|id| (id, both.create_block()))
            .collect();
        for (id, b) in copy.blocks_with_ids() {
            let mut b = b.clone();
            match &mut b.terminator {
                Terminator::Jump(t) => *t = to[t],
                Terminator::Branch {
                    true_target,
                    false_target,
                    ..
                } => {
                    *true_target = to[true_target];
                    *false_target = to[false_target];
                }
                _ => {}
            }
            if let Some(own) = both.get_mut(to[&id]) {
                own.statements = b.statements;
                own.terminator = b.terminator;
            }
        }
        at.push((to[&copy.entry], *ret));
    }
    at
}

// The lifted body with the machine beside it, its blocks and registers numbered past the
// body's and its own stores gone, and each `.return` side there with the `yield` it is of:
// what `finally_match` reads.
pub fn with_sides(
    lifted: &CFG,
    raw: &CFG,
    m: &Machine,
    marks: &BTreeMap<BlockId, BlockId>,
) -> (CFG, Vec<(BlockId, BlockId)>) {
    use crate::ir::finally_match::BESIDE;
    // What the machine was last resumed with.
    const SENT: u32 = 2 * BESIDE;
    struct Past(BTreeSet<u32>);
    impl MutVisitor for Past {
        fn visit_expression(&mut self, e: &mut Expression) {
            match e {
                Expression::Value(Value::Binding(Binding::Register(r))) => {
                    *r = if self.0.contains(r) {
                        SENT
                    } else {
                        *r + BESIDE
                    };
                }
                Expression::Value(Value::Parameter(RESUME)) => *e = Expression::register(SENT),
                _ => self.walk_expression(e),
            }
        }
        fn visit_assign_target(&mut self, t: &mut AssignTarget) {
            if let AssignTarget::Binding(Binding::Register(r)) = t {
                *r += BESIDE;
            }
            self.walk_assign_target(t);
        }
    }
    let mut both = lifted.clone();
    let to: BTreeMap<BlockId, BlockId> = (raw.block_ids())
        .map(|id| (id, both.create_block()))
        .collect();
    let own = [Some(m.status), Some(m.label), m.try_slot];
    let reader = Reader::new(raw, false);
    let held = (reader.alias.iter()).filter(|(_, &a)| a == Src::Param(RESUME));
    let mut past = Past(held.map(|(&r, _)| r).collect());
    for (id, b) in raw.blocks_with_ids() {
        let mut statements: Vec<Statement> = (b.statements.iter())
            .filter(|s| {
                !reader
                    .slot_of(s)
                    .is_some_and(|(at, _)| own.contains(&Some(at)))
            })
            .cloned()
            .collect();
        for s in &mut statements {
            if let Statement::Delete {
                result: Some(r), ..
            } = s
            {
                *r += BESIDE;
            }
            past.visit_statement(s);
        }
        let mut terminator = b.terminator.clone();
        // A `finally` that suspends: on past the `yield`, as in the body.
        if let Terminator::Return(Some(e)) = &b.terminator {
            let label = || {
                reader.label_store(id, m.label).or_else(|| {
                    let from = raw.predecessors(id);
                    from.iter().find_map(|&p| reader.label_store(p, m.label))
                })
            };
            if let Some((mut v, false)) = reader.result(id, e) {
                if let Some((k, next)) = label().and_then(|k| m.all_resumes.get_key_value(&k)) {
                    let made = |s: &Statement| {
                        matches!(
                            s,
                            Statement::Assign {
                                value: Expression::Object { .. },
                                ..
                            } | Statement::Assign {
                                target: AssignTarget::Index { .. },
                                ..
                            }
                        )
                    };
                    statements.retain(|s| !made(s));
                    past.visit_expression(&mut v);
                    statements.push(Statement::Assign {
                        target: AssignTarget::Binding(Binding::Register(SENT)),
                        value: Expression::Yield {
                            value: Box::new(v),
                            delegate: false,
                        },
                    });
                    for mut s in m.fronts.get(k).cloned().unwrap_or_default() {
                        past.visit_statement(&mut s);
                        statements.push(s);
                    }
                    terminator = Terminator::Jump(*next);
                }
            }
        }
        for e in terminator_expressions(&mut terminator) {
            past.visit_expression(e);
        }
        match &mut terminator {
            Terminator::Jump(t) => *t = to[t],
            Terminator::Branch {
                true_target,
                false_target,
                ..
            } => {
                *true_target = to[true_target];
                *false_target = to[false_target];
            }
            Terminator::Switch { cases, default, .. } => {
                for (_, t) in cases {
                    *t = to[t];
                }
                *default = to[default];
            }
            _ => {}
        }
        if let Some(b) = both.get_mut(to[&id]) {
            b.statements = statements;
            b.set_terminator(terminator);
        }
    }
    let named: BTreeSet<i32> = m.all_sides.iter().filter_map(|(k, _)| *k).collect();
    let mut sides = Vec::new();
    for (label, side) in &m.all_sides {
        for s in &m.suspends {
            if label.map_or(!named.contains(&s.label), |k| k == s.label) {
                sides.push((to[side], *marks.get(&s.stores).unwrap_or(&s.stores)));
            }
        }
    }
    (both, sides)
}

// What a `.return` side runs (`Machine::sides`), as statements: the machine read
// from there, lifted like any other, its `try`s folded. Every way out of it
// must be the end, returning the value `.return` was given; the caller holds the
// result to the finallys around the suspend (`fold_finally`). `structure` prints
// a CFG and says how many ways through it that lost.
pub fn side_copy(
    cfg: &CFG,
    side: Side,
    body: BodyPrint,
    structure: &dyn Fn(&CFG) -> (Vec<Statement>, usize),
) -> Result<Vec<Statement>, &'static str> {
    const OTHER: &str = "a finally: a `.return` side has no plain reading";
    let cut = without_leaving_catches(cfg, &read_from(cfg, false, Some(side))?);
    let cfg = cut.as_ref().unwrap_or(cfg);
    let m = read_from(cfg, false, Some(side))?;
    let mut r = Reader::new(cfg, false);
    r.try_slot = m.try_slot;
    // The slots that hold what `.return` was given, each stored in one place.
    let mut stores: BTreeMap<(u32, u32), Vec<bool>> = BTreeMap::new();
    for s in cfg.blocks().flat_map(|b| &b.statements) {
        if let Some((sl, held)) = r.slot_of(s) {
            let sent = held == Some(Src::Param(RESUME));
            stores.entry((sl.level, sl.slot)).or_default().push(sent);
        }
    }
    let sent = |v: &Expression| match r.src(v) {
        Some(Src::Param(RESUME)) => true,
        Some(Src::Slot(s)) => stores.get(&(s.level, s.slot)).is_some_and(|x| x == &[true]),
        _ => false,
    };
    let mut own = BTreeSet::new();
    for &id in &m.completes {
        let Some(Terminator::Return(Some(e))) = cfg.get(id).map(|b| &b.terminator) else {
            return Err(OTHER);
        };
        match r.result(id, e) {
            Some((v, true)) if sent(&v) => {}
            // `finally { return x }`: a value of its own.
            Some((_, true)) => {
                own.insert(id);
            }
            _ => return Err(OTHER),
        }
    }
    let mut why = OTHER;
    for (in_catch, joined) in [(0, true), (u32::MAX, true)] {
        let mut lifted = cfg.clone();
        if let Err(e) = rewrite(&mut lifted, &m, Shape { in_catch, joined }) {
            why = e;
            continue;
        }
        // Every `return` left is a completion, checked above.
        for b in lifted.block_ids().collect::<Vec<_>>() {
            if own.contains(&b) {
                continue;
            }
            if let Some(b) = lifted.get_mut(b) {
                if matches!(b.terminator, Terminator::Return(_)) {
                    b.terminator = Terminator::Return(None);
                }
            }
        }
        let (tree, lost) = structure(&lifted);
        let tree = throws_first(errors_kept_once(tree));
        let scratch = Scratch::of(&tree, &[]);
        let tree = fold_in(
            scratch.as_registers(tree),
            &mut Vec::new(),
            &mut Vec::new(),
            body,
            true,
        );
        let mut tree = scratch.as_slots(tree);
        if cut.is_some() {
            tree = drop_cut_catches(tree);
        }
        drop_end(&mut tree);
        if !own.is_empty() {
            tree = returns_first(tree);
            if matches!(tree.last(), Some(Statement::Return(None))) {
                tree.pop();
            }
        }
        if log::log_enabled!(target: "genlift_finally", log::Level::Trace) {
            log::trace!(target: "genlift_finally", "side {side:?}, {lost} lost:\n{}", crate::pipeline::stage_dump::render(&tree));
        }
        if lost == 0 && !returns_sent(&tree) {
            return Ok(tree);
        }
    }
    Err(why)
}

// What a catch `without_leaving_catches` cut throws.
const CUT: &str = "a catch of the source";

// The machine with every catch that can leave otherwise than by a `throw` cut down to one.
// A `.return` side that throws inside such a `try` (closing the iterator of a `for...of`)
// goes to the block the body's own `catch` prints, and from there on the way the body does,
// so it says nothing about what `.return` runs. None when there is no such catch.
fn without_leaving_catches(cfg: &CFG, m: &Machine) -> Option<CFG> {
    let leaves = |from: BlockId| {
        let mut seen = BTreeSet::new();
        let mut stack = vec![from];
        while let Some(id) = stack.pop() {
            if !seen.insert(id) {
                continue;
            }
            let Some(b) = cfg.get(id) else { return true };
            if matches!(b.terminator, Terminator::Return(_)) {
                return true;
            }
            stack.extend(b.successors());
        }
        false
    };
    let entries: BTreeSet<BlockId> = m
        .catches
        .iter()
        .filter_map(|(_, label)| m.resumes.get(label).copied())
        .filter(|&e| leaves(e))
        .collect();
    if entries.is_empty() {
        return None;
    }
    let mut out = cfg.clone();
    for e in entries {
        let b = out.get_mut(e)?;
        // It leaves its `try` first: the first store, of the state around it, stays.
        let mut first = true;
        b.statements.retain(|s| {
            let state = matches!(s, Statement::Assign {
                target: AssignTarget::Binding(Binding::ClosureVar { level, slot, .. }),
                value: Expression::Value(Value::Constant(Constant::Integer(_))),
            } if m.try_slot.is_some_and(|t| (t.level, t.slot) == (*level, *slot)));
            state && std::mem::take(&mut first)
        });
        b.terminator = Terminator::Throw(cut_mark());
    }
    Some(out)
}

fn cut_mark() -> Expression {
    Expression::Value(Value::Constant(Constant::String(CUT.into())))
}

// `try { X } catch { <cut> }` is X.
fn drop_cut_catches(list: Vec<Statement>) -> Vec<Statement> {
    let mark = cut_mark();
    // Over the error's own copies.
    let cut = |list: &[Statement]| {
        list.split_last().is_some_and(|(last, copies)| {
            matches!(last, Statement::Throw(e) if *e == mark)
                && copies.iter().all(|s| {
                    matches!(
                        s,
                        Statement::Assign {
                            target: AssignTarget::Binding(_),
                            value: Expression::Value(_),
                        } | Statement::Comment(_)
                    )
                })
        })
    };
    let mut out = Vec::new();
    for mut s in list {
        crate::ir::map_nested_bodies_mut(&mut s, drop_cut_catches);
        match s {
            Statement::TryCatch {
                try_body,
                catch_body,
                finally_body,
                ..
            } if finally_body.is_empty() && cut(&catch_body) => {
                out.extend(try_body);
            }
            s => out.push(s),
        }
    }
    out
}

// Takes the `return;` a list ends in off each way to its end.
fn drop_end(list: &mut Vec<Statement>) {
    while matches!(list.last(), Some(Statement::Return(None))) {
        list.pop();
    }
    match list.last_mut() {
        Some(Statement::If {
            then_body,
            else_body,
            ..
        }) => {
            drop_end(then_body);
            drop_end(else_body);
        }
        Some(Statement::TryCatch {
            try_body,
            catch_body,
            finally_body,
            ..
        }) if catch_body.is_empty() && !finally_body.is_empty() => drop_end(try_body),
        _ => {}
    }
}

// --- the rewrite (G2) ---

// Reads of the resume value, and registers read against those defined.
#[derive(Default)]
struct Regs {
    read: BTreeSet<u32>,
    defined: BTreeSet<u32>,
    resume_read: bool,
    max: u32,
}

impl<'a> Visitor<'a> for Regs {
    fn visit_statement(&mut self, s: &'a Statement) {
        if let Statement::Delete {
            result: Some(r), ..
        } = s
        {
            self.defined.insert(*r);
            self.max = self.max.max(*r);
        }
        self.walk_statement(s);
    }
    fn visit_expression(&mut self, e: &'a Expression) {
        match e {
            Expression::Value(Value::Binding(Binding::Register(r))) => {
                self.read.insert(*r);
                self.max = self.max.max(*r);
            }
            Expression::Value(Value::Parameter(RESUME)) => self.resume_read = true,
            _ => {}
        }
        self.walk_expression(e);
    }
    fn visit_assign_target(&mut self, t: &'a AssignTarget) {
        if let AssignTarget::Binding(Binding::Register(r)) = t {
            self.defined.insert(*r);
            self.max = self.max.max(*r);
        }
        self.walk_assign_target(t);
    }
}

// A register from the dropped dispatch becomes what it held, one the function
// never writes `undefined` (the frame starts so), and the resume value becomes
// the register each `yield` assigns.
struct Subst<'s> {
    alias: &'s HashMap<u32, Src>,
    defined: &'s BTreeSet<u32>,
    never: &'s BTreeSet<u32>,
    zeros: &'s BTreeSet<u32>,
    constants: &'s HashMap<u32, Expression>,
    resume: u32,
}

impl MutVisitor for Subst<'_> {
    fn visit_expression(&mut self, e: &mut Expression) {
        let held = match e {
            Expression::Value(Value::Binding(Binding::Register(r)))
                if !self.defined.contains(r) =>
            {
                self.alias.get(r).copied()
            }
            Expression::Value(Value::Parameter(RESUME)) => Some(Src::Param(RESUME)),
            _ => None,
        };
        if let Expression::Value(Value::Binding(Binding::Register(r))) = e {
            if self.never.contains(r) {
                *e = Expression::constant(Constant::Undefined);
                return;
            }
            if self.zeros.contains(r) {
                *e = Expression::constant(Constant::Integer(0));
                return;
            }
            if !self.defined.contains(r) {
                if let Some(c) = self.constants.get(r) {
                    *e = c.clone();
                    // A test of the resume value reads it (`tested_early`).
                    self.walk_expression(e);
                    return;
                }
            }
        }
        match held {
            Some(Src::Int(k)) => *e = Expression::constant(Constant::Integer(k)),
            Some(Src::Param(RESUME)) => {
                *e = Expression::Value(Value::Binding(Binding::Register(self.resume)))
            }
            _ => self.walk_expression(e),
        }
    }
}

fn terminator_expressions(t: &mut Terminator) -> Vec<&mut Expression> {
    match t {
        Terminator::Branch { condition, .. } => vec![condition],
        Terminator::Throw(e) | Terminator::Return(Some(e)) => vec![e],
        Terminator::Switch { value, cases, .. } => {
            let mut out = vec![value];
            out.extend(cases.iter_mut().map(|(c, _)| c));
            out
        }
        _ => vec![],
    }
}

// How `recover_tries` reads the states where the bytecode allows two readings,
// the same to run.
#[derive(Clone, Copy, Default, Debug)]
pub struct Shape {
    // A `try` entered only from the catch of another sits in that catch, not
    // around both (`try { B } catch (e) { try { C } catch {} D }`). A bit for each
    // such `try` (`Rewritten::in_catch` counts them): one may be either.
    pub in_catch: u32,
    // Leave every way out of a `try` where it is (`join_exits`), rather than
    // read one as a `return` through the `finally`.
    pub joined: bool,
}

impl Shape {
    // For `finally_match`'s report.
    pub fn name(self) -> String {
        match (self.in_catch, self.joined) {
            (0, false) => "plain".into(),
            (u32::MAX, false) => "catch".into(),
            (0, true) => "joined".into(),
            (u32::MAX, true) => "both".into(),
            (some, false) => format!("catch{some:b}"),
            (some, true) => format!("both{some:b}"),
        }
    }
}

#[derive(Default)]
pub struct Rewritten {
    // The copies of a `finally` that the `return`s inside its `try` ran on
    // their way out, now `return`s in it again, for `fold_finally` to check
    // against the finally they fold to.
    pub copies: Vec<Vec<Statement>>,
    // Some `try` had several ways out (`join_exits`).
    pub joined: bool,
    // How many `try`s `Shape::in_catch` has a say in.
    pub in_catch: u32,
    // Where each suspend's `yield` is, by the block that stores its label.
    pub yields: BTreeMap<BlockId, BlockId>,
    // The blocks of each of `copies`, and the `return` left in its place.
    pub taken: Vec<(CFG, BlockId)>,
}

// Turn a machine read by `read` into an ordinary function's CFG: each suspend a
// `yield` and a jump to the resume entry of the label it stores, each completion
// a plain return, the dispatch and the protocols gone (`.throw` and `.return` are
// what `yield` itself does). The structurer then runs on it as on any function.
pub fn rewrite(cfg: &mut CFG, m: &Machine, shape: Shape) -> Result<Rewritten, &'static str> {
    // A machine with no suspend at all lifts only as a single state: one with
    // labels and none stored is something else.
    // A `try` adds catch labels, which no suspend stores.
    let only_catches = m
        .resumes
        .keys()
        .all(|k| *k == 0 || m.catches.iter().any(|&(_, c)| c == *k));
    if m.suspends.is_empty() && !(m.label == NO_LABEL || only_catches) {
        return Err("no suspend");
    }
    if m.body.contains(&cfg.entry) {
        return Err("the entry is in the body");
    }
    let alias = aliases(cfg);
    // The fresh register is past every register of the function.
    let mut all = Regs::default();
    for b in cfg.blocks() {
        for s in &b.statements {
            all.visit_statement(s);
        }
    }
    let mut regs = Regs {
        max: all.max,
        ..Regs::default()
    };
    for &id in &m.body {
        let Some(b) = cfg.get(id) else { continue };
        for s in &b.statements {
            regs.visit_statement(s);
        }
        match &b.terminator {
            Terminator::Branch { condition: e, .. }
            | Terminator::Throw(e)
            | Terminator::Return(Some(e))
            | Terminator::Switch { value: e, .. } => regs.visit_expression(e),
            _ => {}
        }
    }
    for s in m.fronts.values().flatten() {
        regs.visit_statement(s);
    }
    // The catch block's statements move into each catch's head.
    if let Some(b) = m.catch_block.and_then(|c| cfg.get(c)) {
        let mut head = Regs::default();
        for s in &b.statements {
            head.visit_statement(s);
        }
        regs.defined.extend(head.defined);
    }
    // Read in the body and written nowhere in the function: hermesc reads such
    // a register at the first label (the slots the body keeps `this` in, say).
    let never: BTreeSet<u32> = regs.read.difference(&all.defined).copied().collect();
    let mut constants = hoisted_constants(cfg);
    let tested = tested_early(cfg, &alias, &constants, &m.body);
    constants.extend(tested.iter().map(|(&r, e)| (r, e.clone())));
    // A register holding the label or the status, read only on the first
    // entry: 0 there (`first_run`).
    let suspend_stores: BTreeSet<BlockId> = m.suspends.iter().map(|s| s.stores).collect();
    let first = first_run(cfg, &m.resumes, &suspend_stores);
    let read_outside_first = |r: u32| {
        m.body.iter().filter(|b| !first.contains(b)).any(|&id| {
            let Some(b) = cfg.get(id) else { return false };
            let mut one = Regs::default();
            for s in &b.statements {
                one.visit_statement(s);
            }
            if let Some(e) = terminator_expressions(&mut b.terminator.clone()).first() {
                one.visit_expression(e);
            }
            one.read.contains(&r)
        })
    };
    let mut zeros: BTreeSet<u32> = BTreeSet::new();
    for &r in regs.read.difference(&regs.defined) {
        if matches!(alias.get(&r), Some(Src::Slot(s)) if *s == m.status || *s == m.label)
            && !never.contains(&r)
            && !read_outside_first(r)
        {
            zeros.insert(r);
        }
    }
    for &r in regs.read.difference(&regs.defined) {
        match alias.get(&r) {
            _ if never.contains(&r) || constants.contains_key(&r) || zeros.contains(&r) => {}
            Some(Src::Int(_)) | Some(Src::Param(RESUME)) => {}
            held => {
                log::trace!(target: "genlift", "register {r} from the dispatch, held {held:?}");
                return Err("a register from the dispatch reaches the body");
            }
        }
    }
    let defined = regs.defined.clone();
    // Each resume entry has a register for its resume value, read in the blocks
    // it reaches before the next suspend. One register for the whole machine
    // would be declared in the first branch that assigned it, out of scope of
    // the rest. Entries a block reads the value of either share one: `(await a) ||
    // (await b)` tests the value after the join. No value outlives the next suspend,
    // so a shared register never holds one that is still wanted.
    let holds_sent = |r: &u32| alias.get(r) == Some(&Src::Param(RESUME)) || tested.contains_key(r);
    let reads_resume = |id: BlockId| {
        let mut one = Regs::default();
        if let Some(b) = cfg.get(id) {
            for s in &b.statements {
                one.visit_statement(s);
            }
            match &b.terminator {
                Terminator::Branch { condition: e, .. }
                | Terminator::Throw(e)
                | Terminator::Return(Some(e))
                | Terminator::Switch { value: e, .. } => one.visit_expression(e),
                _ => {}
            }
        }
        one.resume_read
            || one
                .read
                .iter()
                .any(|r| !defined.contains(r) && holds_sent(r))
    };
    let stores: BTreeSet<BlockId> = m.suspends.iter().map(|s| s.stores).collect();
    let returns_of: BTreeMap<BlockId, BlockId> =
        m.suspends.iter().map(|s| (s.stores, s.returns)).collect();
    let entries: BTreeSet<BlockId> = m.resumes.values().copied().collect();
    let mut owner: BTreeMap<BlockId, BlockId> = BTreeMap::new();
    let mut resume_of: BTreeMap<BlockId, u32> = BTreeMap::new();
    let mut next_reg = regs.max + 1;
    let catch_entries: BTreeSet<BlockId> = m
        .catches
        .iter()
        .filter_map(|(_, k)| m.resumes.get(k).copied())
        .collect();
    let mut read_from: BTreeMap<BlockId, BTreeSet<BlockId>> = BTreeMap::new();
    for &entry in &entries {
        let mut seen = BTreeSet::new();
        let mut stack = vec![entry];
        while let Some(id) = stack.pop() {
            if !seen.insert(id) {
                continue;
            }
            if reads_resume(id) {
                read_from.entry(id).or_default().insert(entry);
            }
            if stores.contains(&id) {
                // The suspend's own block, if apart, is folded into this one.
                if let Some(&r) = returns_of.get(&id).filter(|&&r| r != id) {
                    if reads_resume(r) {
                        read_from.entry(r).or_default().insert(entry);
                    }
                }
                continue;
            }
            if let Some(b) = cfg.get(id) {
                stack.extend(b.successors());
            }
        }
    }
    for (&id, from) in &read_from {
        let had: BTreeSet<u32> = from
            .iter()
            .filter_map(|e| resume_of.get(e))
            .copied()
            .collect();
        let reg = had.first().copied().unwrap_or_else(|| {
            next_reg += 1;
            next_reg - 1
        });
        for r in resume_of.values_mut().filter(|r| had.contains(r)) {
            *r = reg;
        }
        resume_of.extend(from.iter().map(|&e| (e, reg)));
        owner.extend(from.first().map(|&e| (id, e)));
    }
    // A label whose protocol copies the resume value into a register needs a
    // register for the value even where nothing else reads it.
    for (to, copies) in &m.resume_copies {
        if !copies.is_empty() {
            resume_of.entry(*to).or_insert_with(|| {
                next_reg += 1;
                next_reg - 1
            });
        }
    }
    let reads_sent = |f: &[Statement]| {
        let mut one = Regs::default();
        for s in f {
            one.visit_statement(s);
        }
        one.resume_read
            || one
                .read
                .iter()
                .any(|r| !defined.contains(r) && holds_sent(r))
    };
    for (k, f) in &m.fronts {
        if let Some(&to) = m.resumes.get(k).filter(|_| reads_sent(f)) {
            resume_of.entry(to).or_insert_with(|| {
                next_reg += 1;
                next_reg - 1
            });
        }
    }
    // A label's front, its resume value read from the register of the block
    // the label runs on to.
    let front_of = |k: i32| -> Vec<Statement> {
        let mut front = m.fronts.get(&k).cloned().unwrap_or_default();
        let to = m.resumes.get(&k);
        let mut subst = Subst {
            alias: &alias,
            defined: &defined,
            never: &never,
            zeros: &zeros,
            constants: &constants,
            resume: to
                .and_then(|t| resume_of.get(t))
                .copied()
                .unwrap_or(next_reg),
        };
        for s in &mut front {
            subst.visit_statement(s);
        }
        front
    };
    let new_blocks = {
        let mut reader = Reader::new(cfg, false);
        reader.try_slot = m.try_slot;
        let is_machine_store = |s: &Statement| matches!(reader.slot_of(s), Some((sl, _)) if sl == m.status || sl == m.label);
        // What a block holds once the machine's stores and, where it returns a
        // result, the result object are gone.
        let kept = |id: BlockId| -> Vec<Statement> {
            let Some(b) = cfg.get(id) else { return vec![] };
            let object = match &b.terminator {
                Terminator::Return(Some(Expression::Value(Value::Binding(Binding::Register(
                    r,
                )))))
                    if m.completes.contains(&id) || m.suspends.iter().any(|s| s.returns == id) =>
                {
                    Some(*r)
                }
                _ => None,
            };
            b.statements
                .iter()
                .filter(|s| !is_machine_store(s))
                .filter(|s| match (s, object) {
                    (
                        Statement::Assign {
                            target: AssignTarget::Binding(Binding::Register(t)),
                            ..
                        },
                        Some(o),
                    ) => *t != o,
                    (
                        Statement::Assign {
                            target: AssignTarget::Index { object: t, .. },
                            ..
                        },
                        Some(o),
                    ) => {
                        !matches!(t, Expression::Value(Value::Binding(Binding::Register(r))) if *r == o)
                    }
                    _ => true,
                })
                .cloned()
                .collect()
        };
        let mut new_blocks: Vec<(BlockId, Vec<Statement>, Terminator)> = Vec::new();
        let suspending: BTreeSet<BlockId> = m.suspends.iter().map(|s| s.stores).collect();
        for s in &m.suspends {
            let mut stmts = kept(s.stores);
            if s.returns != s.stores {
                stmts.extend(kept(s.returns));
            }
            let suspend = Expression::Yield {
                value: Box::new(s.value.clone()),
                delegate: false,
            };
            let to = *m.resumes.get(&s.label).ok_or("a suspend to no label")?;
            stmts.push(Statement::Comment(format!("{SUSPEND}{}", s.stores.0)));
            stmts.push(match resume_of.get(&to) {
                Some(&reg) => Statement::Assign {
                    target: AssignTarget::Binding(Binding::Register(reg)),
                    value: suspend,
                },
                None => Statement::Expr(suspend),
            });
            if let (Some(&reg), Some(copies)) = (resume_of.get(&to), m.resume_copies.get(&to)) {
                for &c in copies {
                    stmts.push(Statement::Assign {
                        target: AssignTarget::Binding(Binding::Register(c)),
                        value: Expression::Value(Value::Binding(Binding::Register(reg))),
                    });
                }
            }
            stmts.extend(front_of(s.label));
            new_blocks.push((s.stores, stmts, Terminator::Jump(to)));
        }
        for &id in &m.body {
            if suspending.contains(&id) {
                continue;
            }
            let Some(b) = cfg.get(id) else { continue };
            let terminator = if m.completes.contains(&id) {
                let Terminator::Return(Some(e)) = &b.terminator else {
                    return Err("a completion that does not return");
                };
                let (v, _) = reader.result(id, e).ok_or("a completion with no result")?;
                let undefined =
                    matches!(v, Expression::Value(Value::Constant(Constant::Undefined)));
                Terminator::Return((!undefined).then_some(v))
            } else {
                b.terminator.clone()
            };
            new_blocks.push((id, kept(id), terminator));
        }
        new_blocks
    };
    if catch_entries.iter().any(|e| resume_of.contains_key(e)) {
        return Err("a catch reads the resume value");
    }
    let entry_to = *m.resumes.get(&0).ok_or("no entry label")?;
    let catch_head: Vec<Statement> = m
        .catch_block
        .and_then(|c| cfg.get(c))
        .map(|b| {
            let mut reader = Reader::new(cfg, false);
            reader.try_slot = m.try_slot;
            b.statements
                .iter()
                .filter(|s| {
                    !matches!(
                        s,
                        Statement::Assign {
                            target: AssignTarget::Binding(Binding::Register(_)),
                            value,
                        } if matches!(reader.src(value), Some(Src::Slot(sl)) if Some(sl) == m.try_slot)
                    )
                })
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    // Past here a refusal leaves `cfg` half rewritten: the caller drops it.
    for (id, mut stmts, mut terminator) in new_blocks {
        // The block's entry; a block reading no resume value never needs it. A
        // suspend's folded block reads through the block storing the label.
        let folded = returns_of.get(&id).and_then(|r| owner.get(r));
        let resume = owner
            .get(&id)
            .or(folded)
            .and_then(|e| resume_of.get(e))
            .copied()
            .unwrap_or(next_reg);
        let mut subst = Subst {
            alias: &alias,
            defined: &defined,
            never: &never,
            zeros: &zeros,
            constants: &constants,
            resume,
        };
        for s in &mut stmts {
            subst.visit_statement(s);
        }
        for e in terminator_expressions(&mut terminator) {
            subst.visit_expression(e);
        }
        if let Some(b) = cfg.get_mut(id) {
            b.statements = stmts;
            b.terminator = terminator;
        }
    }
    let entry = cfg.entry;
    let first_resume = resume_of.get(&entry_to).copied();
    let first_front = front_of(0);
    let catch_fronts: BTreeMap<i32, Vec<Statement>> =
        m.catches.iter().map(|&(_, k)| (k, front_of(k))).collect();
    if let Some(b) = cfg.get_mut(entry) {
        // Before the first suspend the resume value is what `next()` was given,
        // which a generator cannot see.
        b.statements = first_resume
            .map(|reg| Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(reg)),
                value: Expression::constant(Constant::Undefined),
            })
            .into_iter()
            .chain(first_front)
            .collect();
        b.terminator = Terminator::Jump(entry_to);
    }
    cfg.exception_handlers.clear();
    let mut out = Rewritten::default();
    if let Some(slot) = m.try_slot {
        out = recover_tries(
            cfg,
            m,
            slot,
            &alias,
            entry_to,
            &CatchStart {
                head: catch_head,
                fronts: catch_fronts,
            },
            shape,
        )?;
    }
    cfg.retain_reachable();
    out.yields = take_marks(cfg);
    if log::log_enabled!(target: "genlift_try", log::Level::Trace) {
        for b in cfg.blocks() {
            log::trace!(target: "genlift_try", "B{} -> {:?}\n{}", b.id.0, b.successors().iter().map(|s| s.0).collect::<Vec<_>>(), crate::pipeline::stage_dump::render(&b.statements));
        }
    }
    Ok(out)
}

// What a `catch` runs before its own code: `head` in all of them, and what the
// machine hoisted in front of the block at each label.
struct CatchStart {
    head: Vec<Statement>,
    fronts: BTreeMap<i32, Vec<Statement>>,
}

// Hand the structurer the source's `try`s as ordinary handlers (G3). The try state
// says which `try` each statement is in, so a block is split at each store of it,
// the store goes, and each state's blocks are that `try`'s protected range, with
// the ranges of the `try`s entered from inside it.
fn recover_tries(
    cfg: &mut CFG,
    m: &Machine,
    slot: Slot,
    alias: &HashMap<u32, Src>,
    entry_to: BlockId,
    catch_start: &CatchStart,
    shape: Shape,
) -> Result<Rewritten, &'static str> {
    const NESTING: &str = "a try in the source: regions do not nest";
    let mut out = Rewritten::default();
    let state_of = |s: &Statement| -> Option<i32> {
        let Statement::Assign {
            target: AssignTarget::Binding(Binding::ClosureVar { level, slot: n, .. }),
            value,
        } = s
        else {
            return None;
        };
        if *level != slot.level || *n != slot.slot {
            return None;
        }
        let held = match value {
            Expression::Value(Value::Binding(Binding::Register(r))) => alias.get(r).copied(),
            e => direct(e),
        };
        match held {
            Some(Src::Int(k)) => Some(k),
            _ => None,
        }
    };
    // Split at each store; `forced` is the state a split block starts in.
    let mut forced: BTreeMap<BlockId, i32> = BTreeMap::new();
    let ids: Vec<BlockId> = cfg.block_ids().collect();
    for id in ids {
        let Some(b) = cfg.get_mut(id) else { continue };
        if !b.statements.iter().any(|s| state_of(s).is_some()) {
            continue;
        }
        let stmts = std::mem::take(&mut b.statements);
        let terminator = std::mem::replace(&mut b.terminator, Terminator::None);
        let mut cur = id;
        let mut seg: Vec<Statement> = Vec::new();
        for s in stmts {
            if let Some(k) = state_of(&s) {
                let next = cfg.create_block();
                if let Some(b) = cfg.get_mut(cur) {
                    b.statements = std::mem::take(&mut seg);
                    b.terminator = Terminator::Jump(next);
                }
                forced.insert(next, k);
                cur = next;
            } else {
                seg.push(s);
            }
        }
        if let Some(b) = cfg.get_mut(cur) {
            b.statements = seg;
            b.terminator = terminator;
        }
    }
    // Each catch: a head holding the exception, then its label's entry, in the
    // state the entry restores first.
    let mut head_of: BTreeMap<i32, BlockId> = BTreeMap::new();
    for &(state, label) in &m.catches {
        let entry = *m.resumes.get(&label).ok_or(NESTING)?;
        let mut restored = None;
        let mut n = entry;
        for _ in 0..4 {
            if let Some(&k) = forced.get(&n) {
                restored = Some(k);
                break;
            }
            match cfg.get(n).map(|b| &b.terminator) {
                Some(Terminator::Jump(t)) => n = *t,
                _ => break,
            }
        }
        let restored = restored.ok_or("a try in the source: a catch keeps its state")?;
        let head = cfg.create_block();
        if let Some(b) = cfg.get_mut(head) {
            b.statements = catch_start.head.clone();
            b.statements
                .extend(catch_start.fronts.get(&label).cloned().unwrap_or_default());
            b.terminator = Terminator::Jump(entry);
        }
        forced.insert(head, restored);
        head_of.insert(state, head);
    }
    // The state of every block, from the entry and the catch heads.
    let states = |cfg: &CFG, forced: &BTreeMap<BlockId, i32>| {
        let mut state: BTreeMap<BlockId, i32> = BTreeMap::new();
        let mut stack: Vec<(BlockId, i32)> = vec![(cfg.entry, 0), (entry_to, 0)];
        stack.extend(head_of.values().map(|h| (*h, forced[h])));
        while let Some((id, inherited)) = stack.pop() {
            let st = forced.get(&id).copied().unwrap_or(inherited);
            if let Some(&was) = state.get(&id) {
                if was != st {
                    return Err("a try in the source: a block in two states");
                }
                continue;
            }
            state.insert(id, st);
            if let Some(b) = cfg.get(id) {
                stack.extend(b.successors().into_iter().map(|t| (t, st)));
            }
        }
        Ok(state)
    };
    let mut state = states(cfg, &forced)?;
    // A catch that restores a state nothing else enters starts with that
    // state's `try`, its own store dropped before the `try`'s: the catch
    // itself runs where the `try` in it does.
    {
        let into: BTreeSet<i32> = state
            .iter()
            .flat_map(|(&b, &st)| {
                let next = cfg.get(b).map(|x| x.successors()).unwrap_or_default();
                let state = &state;
                next.into_iter()
                    .filter_map(move |t| state.get(&t).copied().filter(|&to| to != st))
            })
            .collect();
        let moved: Vec<(BlockId, i32)> = head_of
            .iter()
            .filter_map(|(&k, h)| {
                let r = forced[h];
                let around = forced[head_of.get(&r)?];
                (r != k && around != k && !into.contains(&r)).then_some((*h, around))
            })
            .collect();
        out.in_catch = moved.len() as u32;
        let moved: Vec<(BlockId, i32)> = (moved.into_iter().enumerate())
            .filter(|(i, _)| shape.in_catch.checked_shr(*i as u32).unwrap_or(0) & 1 == 1)
            .map(|(_, m)| m)
            .collect();
        if !moved.is_empty() {
            forced.extend(moved);
            state = states(cfg, &forced)?;
        }
    }
    // A split leaves empty blocks between a store and what follows. Jump past
    // those in one state, so a `try` and its catch rejoin at the same block, which
    // is what fences the code after the `try` out of it.
    let empty: BTreeMap<BlockId, BlockId> = state
        .keys()
        .filter_map(|&id| {
            let b = cfg.get(id)?;
            match &b.terminator {
                Terminator::Jump(t) if b.statements.is_empty() && *t != id => Some((id, *t)),
                _ => None,
            }
        })
        .filter(|(id, t)| state.get(id) == state.get(t))
        .collect();
    let past = |mut id: BlockId| {
        for _ in 0..16 {
            match empty.get(&id) {
                Some(&t) => id = t,
                None => break,
            }
        }
        id
    };
    let live: Vec<BlockId> = state.keys().copied().collect();
    for id in live {
        if let Some(b) = cfg.get_mut(id) {
            match &mut b.terminator {
                Terminator::Jump(t) => *t = past(*t),
                Terminator::Branch {
                    true_target,
                    false_target,
                    ..
                } => {
                    *true_target = past(*true_target);
                    *false_target = past(*false_target);
                }
                _ => {}
            }
        }
    }
    // Nesting. A catch runs in the state its head restores, the `try` around
    // the one it catches for: `try { try { B } catch { C } } catch { F }`, a
    // `finally` lowered, restores the outer state for C. That holds even where
    // hermesc dropped the store entering the outer `try` because the inner
    // one's follows at once, and B's end then enters the outer state from the
    // inner. A catch that restores 0 has no `try` around, whatever state its own
    // was entered from: a `try` in a `finally` follows the one it closes, and
    // nested in that one its throw would run the `finally` again.
    // Elsewhere a state's parent is the state it is first entered from.
    let mut parent: BTreeMap<i32, i32> = BTreeMap::new();
    for (&k, h) in &head_of {
        let r = forced[h];
        if r != k {
            parent.insert(k, r);
        }
    }
    let mut entered: BTreeMap<i32, i32> = BTreeMap::new();
    let mut order = vec![0];
    let mut i = 0;
    loop {
        while i < order.len() {
            let from = order[i];
            i += 1;
            for (&id, &st) in &state {
                if st != from {
                    continue;
                }
                for t in cfg.get(id).map(|b| b.successors()).unwrap_or_default() {
                    let to = state.get(&t).copied().unwrap_or(st);
                    if to != 0 && !order.contains(&to) {
                        entered.insert(to, from);
                        order.push(to);
                    }
                }
            }
        }
        // A state no store enters, reached only from the catch of a state
        // inside it: the outer `try` of a lowered `finally` whose store
        // hermesc dropped, B starting in the inner state at once. It was
        // entered where that inner state was. More states may follow from it:
        // the `try`s its own blocks hold.
        let dropped = head_of.keys().find_map(|&k| {
            if order.contains(&k) {
                return None;
            }
            parent
                .iter()
                .filter(|(_, &p)| p == k)
                .find_map(|(c, _)| entered.get(c))
                .map(|&from| (k, from))
        });
        let Some((k, from)) = dropped else { break };
        entered.insert(k, from);
        order.push(k);
    }
    // A catch that goes straight out of the `try` around it (`catch { continue }`)
    // restores only the state it lands in, the stores on the way being dead. Its
    // `try` ending inside the one it was entered from, past that one's start, says
    // it is in there; its head, which only keeps the exception, runs there too.
    for (&k, &p) in &entered {
        let Some(h) = head_of.get(&k) else { continue };
        let r = forced[h];
        if p == 0 || p == r || parent.get(&k) != Some(&r) || !head_of.contains_key(&p) {
            continue;
        }
        let of = |b: &BlockId| state.get(b).copied();
        let back = state.iter().any(|(b, &st)| {
            st == k
                && cfg.get(*b).is_some_and(|x| {
                    x.successors().iter().any(|t| {
                        of(t) == Some(p)
                            && cfg
                                .predecessors(*t)
                                .iter()
                                .all(|f| of(f).is_none_or(|f| f == p || f == k))
                    })
                })
        });
        let around = std::iter::successors(Some(p), |s| parent.get(s).copied())
            .take(order.len() + 1)
            .any(|s| s == r);
        if back && (around || r == 0) {
            parent.insert(k, p);
            state.insert(*h, p);
        }
    }
    // A state first entered from inside itself (from the inner state, whose
    // catch says so) was entered, with its store dropped, where that inner
    // state was.
    let above = |parent: &BTreeMap<i32, i32>, mut s: i32, k: i32| -> Option<i32> {
        for _ in 0..=order.len() {
            match parent.get(&s) {
                Some(&p) if p == k => return Some(s),
                Some(&p) => s = p,
                None => return None,
            }
        }
        None
    };
    for &k in order.iter().skip(1) {
        if parent.contains_key(&k) {
            continue;
        }
        let mut from = entered[&k];
        for _ in 0..=order.len() {
            match above(&parent, from, k) {
                Some(c) => from = entered.get(&c).copied().unwrap_or(0),
                None => break,
            }
        }
        parent.insert(k, from);
    }
    let within = |mut s: i32, k: i32| {
        while s != k {
            match parent.get(&s) {
                Some(&p) => s = p,
                None => return false,
            }
        }
        true
    };
    // Outermost first.
    let depth = |mut s: i32| {
        let mut d = 0;
        while let Some(&p) = parent.get(&s) {
            s = p;
            d += 1;
            if d > order.len() {
                return None;
            }
        }
        (s == 0).then_some(d)
    };
    let (mut fresh, read) = {
        let mut regs = Regs::default();
        for b in cfg.blocks() {
            for s in &b.statements {
                regs.visit_statement(s);
            }
            for e in terminator_expressions(&mut b.terminator.clone()) {
                regs.visit_expression(e);
            }
        }
        (regs.max + 1, regs.read)
    };
    // From here on, the notes `join_exits` makes, which the code after a `try` reads.
    let notes = fresh;
    let mut by_depth = Vec::new();
    for &k in order.iter().skip(1) {
        by_depth.push((depth(k).ok_or(NESTING)?, k));
    }
    by_depth.sort();
    for &(_, k) in &by_depth {
        let head = *head_of
            .get(&k)
            .ok_or("a try in the source: a state with no arm")?;
        let mut try_blocks: Vec<BlockId> = state
            .iter()
            .filter(|(_, &s)| within(s, k))
            .map(|(&b, _)| b)
            .collect();
        // A `return` of a value already computed cannot throw: it may print
        // inside, and then it is no way out. The stores before it are the state
        // machine's own, and its block may be shared with other paths.
        let quiet: BTreeSet<BlockId> = try_blocks
            .iter()
            .flat_map(|b| cfg.get(*b).map(|x| x.successors()).unwrap_or_default())
            .filter(|t| !try_blocks.contains(t) && *t != head)
            .filter_map(|t| quiet_return(cfg, t))
            .flatten()
            .collect();
        try_blocks.extend(quiet.iter().copied());
        try_blocks.sort();
        try_blocks.dedup();
        let inside: BTreeSet<BlockId> = try_blocks.iter().copied().collect();
        // Dropped blocks (a protocol, the dispatch) still jump to resume entries,
        // and have no state.
        let mut starts = try_blocks
            .iter()
            .copied()
            .filter(|b| !quiet.contains(b))
            .filter(|&b| {
                cfg.predecessors(b)
                    .iter()
                    .any(|p| state.contains_key(p) && !inside.contains(p))
            });
        let start = starts.next().ok_or(NESTING)?;
        if starts.next().is_some() {
            return Err("a try in the source: a region with two ways in");
        }
        // One way out at most, or the code after the `try` cannot be told from
        // it and would print inside, where its throws would be caught.
        let mut exits = BTreeSet::new();
        for &b in &try_blocks {
            for t in cfg.get(b).map(|x| x.successors()).unwrap_or_default() {
                if !inside.contains(&t) && t != head {
                    exits.insert(t);
                }
            }
        }
        // Ways out that meet with nothing on the way are one.
        if exits.len() > 1 {
            // A load nothing reads (the exception, at a catch that ignores it) is nothing.
            let idle = |s: &Statement| match s {
                Statement::Comment(_) => true,
                Statement::Assign {
                    target: AssignTarget::Binding(Binding::Register(r)),
                    value: Expression::Value(_),
                } => *r < notes && !read.contains(r),
                _ => false,
            };
            let is_note = |s: &Statement| {
                matches!(s, Statement::Assign {
                    target: AssignTarget::Binding(Binding::Register(r)),
                    value: Expression::Value(Value::Constant(_)),
                } if *r >= notes)
            };
            // Where a way out comes to, and what it notes on the way.
            let lands_noting = |mut id: BlockId| {
                let mut noted: Vec<Statement> = Vec::new();
                for _ in 0..16 {
                    match cfg.get(id) {
                        Some(b) if b.statements.iter().all(|s| idle(s) || is_note(s)) => {
                            match b.terminator {
                                Terminator::Jump(t) if !inside.contains(&t) => {
                                    noted.extend(
                                        b.statements.iter().filter(|s| is_note(s)).cloned(),
                                    );
                                    id = t;
                                }
                                _ => break,
                            }
                        }
                        _ => break,
                    }
                }
                (id, noted)
            };
            let ways: BTreeMap<BlockId, (BlockId, Vec<Statement>)> =
                exits.iter().map(|&t| (t, lands_noting(t))).collect();
            let lands = |id: BlockId| ways[&id].0;
            let mut first: BTreeMap<BlockId, BlockId> = BTreeMap::new();
            // The one furthest from where they meet: it keeps the state around alive.
            let mut by_way: Vec<BlockId> = exits.iter().copied().collect();
            by_way.sort_by_key(|&t| lands(t) == t);
            let mut to: BTreeMap<BlockId, BlockId> = BTreeMap::new();
            // Where a way notes something before they meet, all of them go straight there,
            // each making its note inside: one that is dropped sends a `return` on into
            // the code after the `try`.
            let mut met: BTreeMap<BlockId, usize> = BTreeMap::new();
            for (at, _) in ways.values() {
                *met.entry(*at).or_default() += 1;
            }
            let noting: BTreeSet<BlockId> = ways
                .values()
                .filter(|(at, noted)| met[at] > 1 && !noted.is_empty())
                .map(|(at, _)| *at)
                .collect();
            let mut made: Vec<(BlockId, BlockId, Vec<Statement>)> = Vec::new();
            for t in by_way {
                let (at, noted) = &ways[&t];
                if noting.contains(at) {
                    if !noted.is_empty() {
                        made.push((t, *at, noted.clone()));
                    } else if t != *at {
                        to.insert(t, *at);
                    }
                    continue;
                }
                let kept = *first.entry(*at).or_insert(t);
                if kept != t {
                    to.insert(t, kept);
                }
            }
            let mut inner: Vec<BlockId> = Vec::new();
            for (t, at, noted) in made {
                let note = cfg.create_block();
                if let Some(b) = cfg.get_mut(note) {
                    b.statements = noted;
                    b.terminator = Terminator::Jump(at);
                }
                state.insert(note, k);
                to.insert(t, note);
                inner.push(note);
            }
            for &b in &try_blocks {
                match cfg.get_mut(b).map(|b| &mut b.terminator) {
                    Some(Terminator::Jump(t)) => *t = *to.get(t).unwrap_or(t),
                    Some(Terminator::Branch {
                        true_target,
                        false_target,
                        ..
                    }) => {
                        *true_target = *to.get(true_target).unwrap_or(true_target);
                        *false_target = *to.get(false_target).unwrap_or(false_target);
                    }
                    _ => {}
                }
            }
            exits.retain(|t| !to.contains_key(t));
            exits.extend(noting);
            // Inside every `try` already placed around this one, too.
            for h in &mut cfg.exception_handlers {
                if h.try_blocks.iter().any(|b| inside.contains(b)) {
                    h.try_blocks.extend(&inner);
                }
            }
            try_blocks.extend(inner);
        }
        // A `return` inside a `try`/`finally` leaves it through a copy of the
        // finally and then returns: one way out more for each. All but one
        // become that `return` inside the `try` again, its copy left to
        // `fold_finally` to match against the finally. The one kept is the one
        // that does something else, the code after the `try`, or else the last.
        if exits.len() > 1 {
            let through: BTreeMap<BlockId, (Vec<Statement>, Option<Expression>, CFG)> = exits
                .iter()
                .filter(|_| !shape.joined)
                .filter_map(|&t| exit_through_finally(cfg, t, &state).map(|x| (t, x)))
                .collect();
            let others: Vec<BlockId> = exits
                .iter()
                .copied()
                .filter(|t| !through.contains_key(t))
                .collect();
            let keep = match others.as_slice() {
                [] => *exits.iter().next_back().expect("several"),
                [one] => *one,
                _ => {
                    out.joined = true;
                    join_exits(
                        cfg,
                        &others,
                        &mut try_blocks,
                        &mut state,
                        (k, parent.get(&k).copied().unwrap_or(0)),
                        &mut fresh,
                    )
                }
            };
            for (t, (copy, value, region)) in through {
                if t == keep {
                    continue;
                }
                let ret = cfg.create_block();
                if let Some(b) = cfg.get_mut(ret) {
                    b.terminator = Terminator::Return(value);
                }
                state.insert(ret, k);
                for &b in &try_blocks {
                    let Some(block) = cfg.get_mut(b) else {
                        continue;
                    };
                    match &mut block.terminator {
                        Terminator::Jump(x) if *x == t => *x = ret,
                        Terminator::Branch {
                            true_target,
                            false_target,
                            ..
                        } => {
                            if *true_target == t {
                                *true_target = ret;
                            }
                            if *false_target == t {
                                *false_target = ret;
                            }
                        }
                        _ => {}
                    }
                }
                // Inside every `try` already placed around this one, too.
                for h in &mut cfg.exception_handlers {
                    if h.try_blocks.iter().any(|b| inside.contains(b)) {
                        h.try_blocks.push(ret);
                    }
                }
                try_blocks.push(ret);
                if !essential(&copy).is_empty() {
                    out.taken.push((region, ret));
                    out.copies.push(copy);
                }
            }
            exits.retain(|&t| t == keep);
        }
        log::trace!(target: "genlift_try", "state {k} parent {:?} start {} head {} exits {:?} blocks {:?}", parent.get(&k), start.0, head.0, exits, try_blocks.iter().map(|b| b.0).collect::<Vec<_>>());
        cfg.exception_handlers.push(crate::ir::CfgExceptionHandler {
            try_block_start: start,
            catch_block: head,
            try_blocks,
            exact_range: true,
        });
    }
    Ok(out)
}

// One way out for a `try` with several: each notes which it is in a register,
// and one block after the `try` reads it. The code past each way out stays
// outside, where its throws are not caught. `(k, around)`: the state of the
// `try` and of what is around it.
fn join_exits(
    cfg: &mut CFG,
    exits: &[BlockId],
    try_blocks: &mut Vec<BlockId>,
    state: &mut BTreeMap<BlockId, i32>,
    (k, around): (i32, i32),
    fresh: &mut u32,
) -> BlockId {
    let which = *fresh;
    *fresh += 1;
    let inside = try_blocks.clone();
    // The tests, the last way out being the one left.
    let mut join = exits[exits.len() - 1];
    let mut tests = Vec::new();
    for (i, &t) in exits.iter().enumerate().rev().skip(1) {
        let test = cfg.create_block();
        if let Some(b) = cfg.get_mut(test) {
            b.terminator = Terminator::Branch {
                condition: Expression::binary(
                    BinaryOp::StrictEq,
                    Expression::register(which),
                    Expression::constant(Constant::Integer(i as i32)),
                ),
                true_target: t,
                false_target: join,
            };
        }
        tests.push(test);
        join = test;
    }
    let mut notes = Vec::new();
    for (i, &t) in exits.iter().enumerate() {
        // A note belongs to the innermost `try` it is reached from, one for each:
        // after an inner `try`, its catch would run on through the note of the
        // normal way out and write over its own (`finally { try { await f() }
        // finally { g() } }` lost the error).
        let mut from: BTreeMap<i32, Vec<BlockId>> = BTreeMap::new();
        for &b in &inside {
            if cfg.get(b).is_some_and(|x| x.successors().contains(&t)) {
                let at = state.get(&b).copied().unwrap_or(k);
                from.entry(at).or_default().push(b);
            }
        }
        for (at, blocks) in from {
            let note = cfg.create_block();
            if let Some(b) = cfg.get_mut(note) {
                b.statements = vec![Statement::Assign {
                    target: AssignTarget::Binding(Binding::Register(which)),
                    value: Expression::constant(Constant::Integer(i as i32)),
                }];
                b.terminator = Terminator::Jump(join);
            }
            notes.push(note);
            state.insert(note, at);
            let to = |x: &mut BlockId| {
                if *x == t {
                    *x = note;
                }
            };
            for b in blocks {
                match cfg.get_mut(b).map(|b| &mut b.terminator) {
                    Some(Terminator::Jump(x)) => to(x),
                    Some(Terminator::Branch {
                        true_target,
                        false_target,
                        ..
                    }) => {
                        to(true_target);
                        to(false_target);
                    }
                    Some(Terminator::Switch { cases, default, .. }) => {
                        cases.iter_mut().for_each(|(_, x)| to(x));
                        to(default);
                    }
                    _ => {}
                }
            }
        }
    }
    for h in &mut cfg.exception_handlers {
        if h.try_blocks.iter().any(|b| inside.contains(b)) {
            h.try_blocks.extend(notes.iter().chain(&tests));
        }
    }
    state.extend(tests.iter().map(|&b| (b, around)));
    try_blocks.extend(notes);
    join
}

// The way out of a `try` at `t` when it is a `return` run through a copy of
// the finally: blocks all in `t`'s try state, with no `yield`, ending in one
// `return` of a value computed before them. The copy, structured as the rest
// is, the value, and the copy's blocks.
fn exit_through_finally(
    cfg: &CFG,
    t: BlockId,
    state: &BTreeMap<BlockId, i32>,
) -> Option<(Vec<Statement>, Option<Expression>, CFG)> {
    let st = *state.get(&t)?;
    let mut region = cfg.clone();
    region.entry = t;
    region.exception_handlers.clear();
    region.retain_reachable();
    if region.block_count() > 64 {
        return None;
    }
    let mut value = None;
    let mut returns = 0;
    let mut defined = Regs::default();
    let ids: Vec<BlockId> = region.block_ids().collect();
    for b in ids {
        if state.get(&b).is_some_and(|&s| s != st) {
            return None;
        }
        let block = region.get_mut(b)?;
        if count_yields(&block.statements) > 0 {
            return None;
        }
        for s in &block.statements {
            defined.visit_statement(s);
        }
        match &block.terminator {
            Terminator::Jump(_) | Terminator::Branch { .. } => {}
            Terminator::Return(e) => {
                returns += 1;
                value = e.clone();
                block.terminator = Terminator::Return(None);
            }
            _ => return None,
        }
    }
    if returns != 1 {
        return None;
    }
    if let Some(v) = &value {
        let mut read = Regs::default();
        read.visit_expression(v);
        if !read.read.is_disjoint(&defined.defined) {
            return None;
        }
    }
    let mut out = crate::analysis::structure::probe(|| {
        crate::analysis::StructureAnalysis::analyze(&region)
            .root
            .to_statements(&region)
    });
    if !matches!(out.pop(), Some(Statement::Return(None))) || leaves(&out) {
        return None;
    }
    Some((out, value, region))
}

// `if (c) { ...; throw e } else { B }` as `if (c) { ...; throw e } B`, at any
// depth: the copies of one finally that throws come out of the structurer both
// ways, by what follows each. And `try { B } catch (e) { throw e }`, what is
// left of a `try` whose finally compiled to nothing, as `B`.
pub(crate) fn throws_first(list: Vec<Statement>) -> Vec<Statement> {
    let mut out = Vec::new();
    for mut s in list {
        crate::ir::map_nested_bodies_mut(&mut s, throws_first);
        let throws = |b: &[Statement]| matches!(b.last(), Some(Statement::Throw(_)));
        match s {
            Statement::If {
                condition,
                then_body,
                else_body,
            } if throws(&then_body) && !else_body.is_empty() => {
                out.push(Statement::If {
                    condition,
                    then_body,
                    else_body: Vec::new(),
                });
                out.extend(else_body);
            }
            Statement::If {
                condition,
                then_body,
                else_body,
            } if throws(&else_body) => {
                out.push(Statement::If {
                    condition: Expression::unary(crate::ir::UnaryOp::Not, condition),
                    then_body: else_body,
                    else_body: Vec::new(),
                });
                out.extend(then_body);
            }
            Statement::TryCatch {
                try_body,
                catch_param: Some(p),
                catch_body,
                finally_body,
            } if finally_body.is_empty()
                && rethrown(&p, &catch_body).is_some_and(|c| essential(&c).is_empty()) =>
            {
                out.extend(try_body);
            }
            s => out.push(s),
        }
    }
    out
}

// A catch keeps its exception in the machine's slot, which the next exception
// writes over, so one whose finally suspends keeps it in a second slot first
// (`saved = kept; yield 2; throw saved`). Reads that slot as the exception, where
// nothing outside the catch reads it and it is written nowhere else.
fn errors_kept_once(mut stmts: Vec<Statement>) -> Vec<Statement> {
    type At = (u32, u32);
    fn slot_at(b: &Binding) -> Option<At> {
        match b {
            Binding::ClosureVar { level, slot, .. } => Some((*level, *slot)),
            _ => None,
        }
    }
    // Slot -> its reads and writes; with `catches`, not those in a nested catch,
    // where the exception's name is another's.
    #[derive(Default)]
    struct Uses {
        reads: HashMap<At, usize>,
        writes: HashMap<At, usize>,
        skip_catches: bool,
    }
    impl<'b> Visitor<'b> for Uses {
        fn visit_statement(&mut self, s: &'b Statement) {
            match s {
                Statement::TryCatch {
                    try_body,
                    finally_body,
                    ..
                } if self.skip_catches => {
                    for s in try_body.iter().chain(finally_body) {
                        self.visit_statement(s);
                    }
                }
                _ => self.walk_statement(s),
            }
        }
        fn visit_expression(&mut self, e: &'b Expression) {
            if let Expression::Value(Value::Binding(b)) = e {
                if let Some(at) = slot_at(b) {
                    *self.reads.entry(at).or_default() += 1;
                }
            }
            self.walk_expression(e);
        }
        fn visit_assign_target(&mut self, t: &'b AssignTarget) {
            if let AssignTarget::Binding(b) = t {
                if let Some(at) = slot_at(b) {
                    *self.writes.entry(at).or_default() += 1;
                }
            }
            self.walk_assign_target(t);
        }
    }
    struct Read(At, u32);
    impl MutVisitor for Read {
        fn visit_expression(&mut self, e: &mut Expression) {
            if matches!(e, Expression::Value(Value::Binding(b)) if slot_at(b) == Some(self.0)) {
                *e = Expression::register(self.1);
            }
            self.walk_expression(e);
        }
    }
    fn each(list: Vec<Statement>, all: &Uses) -> Vec<Statement> {
        list.into_iter()
            .map(|mut s| {
                crate::ir::map_nested_bodies_mut(&mut s, |b| each(b, all));
                if let Statement::TryCatch {
                    catch_param: Some(p),
                    catch_body,
                    ..
                } = &mut s
                {
                    if let Some(param) = p.strip_prefix('r').and_then(|n| n.parse().ok()) {
                        in_catch(catch_body, param, all);
                    }
                }
                s
            })
            .collect()
    }
    fn in_catch(body: &mut Vec<Statement>, param: u32, all: &Uses) {
        let mut regs = BTreeSet::from([param]);
        let mut slots: Vec<At> = Vec::new();
        let mut second = Vec::new();
        for (i, s) in body.iter().enumerate() {
            let Statement::Assign {
                target: AssignTarget::Binding(target),
                value: Expression::Value(Value::Binding(value)),
            } = s
            else {
                break;
            };
            let holds = match value {
                Binding::Register(r) => regs.contains(r),
                b => slot_at(b).is_some_and(|at| slots.contains(&at)),
            };
            if !holds {
                // A load of something else, between the two.
                let Binding::Register(r) = target else { break };
                regs.remove(r);
                continue;
            }
            match target {
                Binding::Register(r) => {
                    regs.insert(*r);
                }
                b => {
                    let Some(at) = slot_at(b) else { break };
                    if !slots.is_empty() {
                        second.push((i, at));
                    }
                    slots.push(at);
                }
            }
        }
        for (i, at) in second.into_iter().rev() {
            let mut here = Uses {
                skip_catches: true,
                ..Uses::default()
            };
            for s in body.iter() {
                here.visit_statement(s);
            }
            if all.writes.get(&at) == Some(&1) && all.reads.get(&at) == here.reads.get(&at) {
                body.remove(i);
                let mut read = Read(at, param);
                for s in body.iter_mut() {
                    read.visit_statement(s);
                }
            }
        }
    }
    let mut all = Uses::default();
    for s in &stmts {
        all.visit_statement(s);
    }
    stmts = each(stmts, &all);
    stmts
}

// Slots of the machine's own environment that a statement list writes before it
// reads and nothing around or inside it touches: where hermesc keeps a value
// between two steps of one expression (the index `[...a, ...b]` has got to). Each
// copy of a finally has its own, so for the comparison they are registers.
struct Scratch {
    level: u32,
    slots: BTreeMap<u32, Binding>,
}

impl Scratch {
    // Past every register of a function.
    const BASE: u32 = 1 << 30;

    fn of(stmts: &[Statement], copies: &[Vec<Statement>]) -> Scratch {
        let mut level = None;
        exception_level(stmts, &mut level);
        let mut out = Scratch {
            level: level.unwrap_or(0),
            slots: BTreeMap::new(),
        };
        if level.is_none() {
            return out;
        }
        // Slot -> the lists that touch it, each by the lists around it and
        // itself, and whether the list starts by writing it.
        let mut uses: BTreeMap<u32, Vec<(Vec<usize>, bool)>> = BTreeMap::new();
        let mut lists = 0;
        for list in std::iter::once(stmts).chain(copies.iter().map(Vec::as_slice)) {
            out.uses(list, &mut Vec::new(), &mut lists, &mut uses);
        }
        out.slots.retain(|slot, _| {
            uses.get(slot).is_some_and(|lists| {
                lists.iter().all(|(at, first)| {
                    let own = at.last();
                    *first
                        && !lists
                            .iter()
                            .any(|(other, _)| other != at && other.iter().any(|l| Some(l) == own))
                })
            })
        });
        out
    }

    fn uses(
        &mut self,
        list: &[Statement],
        around: &mut Vec<usize>,
        lists: &mut usize,
        uses: &mut BTreeMap<u32, Vec<(Vec<usize>, bool)>>,
    ) {
        struct Touched<'s>(&'s mut Scratch, Vec<u32>);
        impl Touched<'_> {
            fn of(&mut self, b: &Binding) {
                if let Binding::ClosureVar { level, slot, .. } = b {
                    if *level == self.0.level {
                        self.0.slots.entry(*slot).or_insert_with(|| b.clone());
                        self.1.push(*slot);
                    }
                }
            }
        }
        impl<'b> Visitor<'b> for Touched<'_> {
            fn visit_expression(&mut self, e: &'b Expression) {
                if let Expression::Value(Value::Binding(b)) = e {
                    self.of(b);
                }
                self.walk_expression(e);
            }
            fn visit_assign_target(&mut self, t: &'b AssignTarget) {
                if let AssignTarget::Binding(b) = t {
                    self.of(b);
                }
                self.walk_assign_target(t);
            }
        }
        *lists += 1;
        around.push(*lists);
        for s in list {
            let mut own = s.clone();
            let mut nested = Vec::new();
            crate::ir::map_nested_bodies_mut(&mut own, |b| {
                nested.push(b);
                Vec::new()
            });
            let written = match &own {
                Statement::Assign {
                    target: AssignTarget::Binding(Binding::ClosureVar { slot, .. }),
                    ..
                } => Some(*slot),
                _ => None,
            };
            let mut touched = Touched(self, Vec::new());
            touched.visit_statement(&own);
            let touched = touched.1;
            for &slot in &touched {
                let seen = uses.entry(slot).or_default();
                if !seen.iter().any(|(at, _)| at == around) {
                    let once = touched.iter().filter(|&&t| t == slot).count() == 1;
                    seen.push((around.clone(), written == Some(slot) && once));
                }
            }
            for b in &nested {
                self.uses(b, around, lists, uses);
            }
        }
        around.pop();
    }

    fn as_registers(&self, stmts: Vec<Statement>) -> Vec<Statement> {
        self.put(stmts, &|b| match b {
            Binding::ClosureVar { level, slot, .. }
                if *level == self.level && self.slots.contains_key(slot) =>
            {
                Some(Binding::Register(Self::BASE + slot))
            }
            _ => None,
        })
    }

    fn as_slots(&self, stmts: Vec<Statement>) -> Vec<Statement> {
        self.put(stmts, &|b| match b {
            Binding::Register(r) => r
                .checked_sub(Self::BASE)
                .and_then(|slot| self.slots.get(&slot).cloned()),
            _ => None,
        })
    }

    fn put(
        &self,
        mut stmts: Vec<Statement>,
        with: &dyn Fn(&Binding) -> Option<Binding>,
    ) -> Vec<Statement> {
        struct Put<'p>(&'p dyn Fn(&Binding) -> Option<Binding>);
        impl MutVisitor for Put<'_> {
            fn visit_expression(&mut self, e: &mut Expression) {
                if let Expression::Value(Value::Binding(b)) = e {
                    if let Some(new) = (self.0)(b) {
                        *b = new;
                    }
                }
                self.walk_expression(e);
            }
            fn visit_assign_target(&mut self, t: &mut AssignTarget) {
                if let AssignTarget::Binding(b) = t {
                    if let Some(new) = (self.0)(b) {
                        *b = new;
                    }
                }
                self.walk_assign_target(t);
            }
        }
        if !self.slots.is_empty() {
            let mut put = Put(with);
            for s in &mut stmts {
                put.visit_statement(s);
            }
        }
        stmts
    }
}

// The environment the machine keeps its state in: where a catch first puts its
// exception.
fn exception_level(list: &[Statement], level: &mut Option<u32>) {
    for s in list {
        if level.is_some() {
            return;
        }
        if let Statement::TryCatch {
            catch_param: Some(p),
            catch_body,
            ..
        } = s
        {
            for s in catch_body {
                match s {
                    Statement::Assign {
                        target,
                        value: Expression::Value(Value::Binding(Binding::Register(r))),
                    } if format!("r{r}") == *p => {
                        if let AssignTarget::Binding(Binding::ClosureVar { level: l, .. }) = target
                        {
                            *level = Some(*l);
                            return;
                        }
                    }
                    _ => break,
                }
            }
        }
        crate::ir::map_nested_bodies_mut(&mut s.clone(), |b| {
            exception_level(&b, level);
            b
        });
    }
}

// A condition with its negations pushed down to what has no other form, so
// `!(a && b != null)` and `!a || b == null` compare equal.
fn settled(e: Expression, negate: bool) -> Expression {
    use crate::ir::UnaryOp;
    match e {
        Expression::Unary {
            op: UnaryOp::Not,
            operand,
        } => settled(*operand, !negate),
        Expression::Binary { op, left, right } => {
            let other = match op {
                BinaryOp::LogicalAnd => BinaryOp::LogicalOr,
                BinaryOp::LogicalOr => BinaryOp::LogicalAnd,
                BinaryOp::Eq => BinaryOp::Neq,
                BinaryOp::Neq => BinaryOp::Eq,
                BinaryOp::StrictEq => BinaryOp::StrictNeq,
                BinaryOp::StrictNeq => BinaryOp::StrictEq,
                _ => {
                    let e = Expression::Binary { op, left, right };
                    return if negate {
                        Expression::unary(UnaryOp::Not, e)
                    } else {
                        e
                    };
                }
            };
            let both = matches!(op, BinaryOp::LogicalAnd | BinaryOp::LogicalOr);
            let op = if negate { other } else { op };
            if both {
                Expression::binary(op, settled(*left, negate), settled(*right, negate))
            } else {
                Expression::Binary { op, left, right }
            }
        }
        e if negate => Expression::unary(UnaryOp::Not, e),
        e => e,
    }
}

// Whether a throw or a `yield` is anywhere in the list.
fn throws_or_yields(stmts: &[Statement]) -> bool {
    struct Throws(bool);
    impl<'b> Visitor<'b> for Throws {
        fn visit_statement(&mut self, s: &'b Statement) {
            self.0 |= matches!(s, Statement::Throw(_));
            self.walk_statement(s);
        }
        fn visit_expression(&mut self, e: &'b Expression) {
            self.0 |= matches!(e, Expression::Yield { .. });
            self.walk_expression(e);
        }
    }
    let mut found = Throws(false);
    stmts.iter().for_each(|s| found.visit_statement(s));
    found.0
}

// Whether a statement list has a way out of its own.
fn leaves(stmts: &[Statement]) -> bool {
    struct Exits(bool);
    impl<'b> Visitor<'b> for Exits {
        fn visit_statement(&mut self, s: &'b Statement) {
            self.0 |= matches!(
                s,
                Statement::Return(_)
                    | Statement::Throw(_)
                    | Statement::Break(_)
                    | Statement::Continue(_)
            );
            self.walk_statement(s);
        }
    }
    let mut exits = Exits(false);
    for s in stmts {
        exits.visit_statement(s);
    }
    exits.0
}

// A value whose making cannot throw: one already there, or a literal of such.
fn quiet_value(e: &Expression) -> bool {
    match e {
        Expression::Value(_) => true,
        Expression::Object { properties } => properties
            .iter()
            .all(|p| !matches!(p.key, PropertyKey::Computed(_)) && quiet_value(&p.value)),
        Expression::Array { elements } => elements.iter().flatten().all(quiet_value),
        _ => false,
    }
}

// The blocks from `from` to a `return`, if nothing on the way can throw.
fn quiet_return(cfg: &CFG, from: BlockId) -> Option<Vec<BlockId>> {
    let mut chain = Vec::new();
    let mut at = from;
    for _ in 0..8 {
        let block = cfg.get(at)?;
        let plain = block.statements.iter().all(|s| {
            matches!(
                s,
                Statement::Assign {
                    target: AssignTarget::Binding(Binding::Register(_)),
                    value,
                } if quiet_value(value)
            )
        });
        if !plain {
            return None;
        }
        chain.push(at);
        match &block.terminator {
            Terminator::Return(None) => return Some(chain),
            Terminator::Return(Some(e)) if quiet_value(e) => return Some(chain),
            Terminator::Jump(next) => at = *next,
            _ => return None,
        }
    }
    None
}

// --- `finally` (G3b) ---

// A statement list without its copies of what nothing in the list reads, at
// any depth: one copy of a finally that branches loads a slot inside the
// branch that another loads before it, or not at all.
fn essential(stmts: &[Statement]) -> Vec<Statement> {
    fn drop_unread(
        list: Vec<Statement>,
        read: &BTreeSet<u32>,
        dropped: &mut bool,
    ) -> Vec<Statement> {
        let mut out = Vec::with_capacity(list.len());
        for mut s in list {
            let keep = match &s {
                Statement::Comment(_) => false,
                Statement::Assign {
                    target: AssignTarget::Binding(Binding::Register(r)),
                    value: Expression::Value(_),
                } => read.contains(r),
                _ => true,
            };
            if keep {
                crate::ir::map_nested_bodies_mut(&mut s, |b| drop_unread(b, read, dropped));
                out.push(s);
            } else {
                *dropped = true;
            }
        }
        out
    }
    let mut out = forward_copies(stmts);
    loop {
        let mut regs = Regs::default();
        for s in &out {
            regs.visit_statement(s);
        }
        // Told by what it drops: a list with a `NaN` in it never equals itself.
        let mut dropped = false;
        out = drop_unread(out, &regs.read, &mut dropped);
        if !dropped {
            return out;
        }
    }
}

// A straight run's register copies of a constant, a binding or a parameter read where they
// are used: one copy of a finally loads `r4 = closure_2_0` and calls `r4.push`,
// another, already propagated, calls `closure_2_0.push`. A copy holds until its
// register, or the binding it copies, is written. Nested bodies are left alone.
fn forward_copies(stmts: &[Statement]) -> Vec<Statement> {
    forward_copies_from(stmts, HashMap::new())
}

// The same, starting from the copies `map` holds. An `if` reads them in its
// test and in each branch, which starts where the `if` is; a loop's body does
// not (its next round starts past the writes of the last).
fn forward_copies_from(stmts: &[Statement], mut map: HashMap<u32, Expression>) -> Vec<Statement> {
    use crate::ir::MutVisitor;
    struct Subst<'m>(&'m HashMap<u32, Expression>);
    impl MutVisitor for Subst<'_> {
        fn visit_expression(&mut self, e: &mut Expression) {
            if let Expression::Value(Value::Binding(Binding::Register(r))) = e {
                if let Some(v) = self.0.get(r) {
                    *e = v.clone();
                    return;
                }
            }
            self.walk_expression(e);
            uncall(e);
        }
    }
    let mut out = Vec::with_capacity(stmts.len());
    for s in stmts {
        let mut s = s.clone();
        match &mut s {
            Statement::If {
                condition,
                then_body,
                else_body,
            } => {
                Subst(&map).visit_expression(condition);
                *then_body = forward_copies_from(then_body, map.clone());
                *else_body = forward_copies_from(else_body, map.clone());
                keep_past_branch(&mut map, &s);
            }
            Statement::Assign { target, value } => {
                Subst(&map).visit_expression(value);
                if !matches!(target, AssignTarget::Binding(_)) {
                    Subst(&map).walk_assign_target(target);
                }
                match target {
                    AssignTarget::Binding(Binding::Register(r)) => {
                        let r = *r;
                        map.remove(&r);
                        map.retain(|_, v| {
                            !matches!(v, Expression::Value(Value::Binding(Binding::Register(x))) if *x == r)
                        });
                        if matches!(
                            value,
                            Expression::Value(
                                Value::Constant(_) | Value::Binding(_) | Value::Parameter(_)
                            )
                        ) {
                            map.insert(r, value.clone());
                        }
                    }
                    AssignTarget::Binding(b) => {
                        let b = b.clone();
                        map.retain(
                            |_, v| !matches!(v, Expression::Value(Value::Binding(x)) if *x == b),
                        );
                    }
                    _ => {}
                }
            }
            Statement::Expr(e) | Statement::Throw(e) | Statement::Return(Some(e)) => {
                Subst(&map).visit_expression(e);
            }
            _ => map.clear(),
        }
        out.push(s);
    }
    out
}

// What of `map` an `if` leaves alone: constants and `globalThis`, in registers it does not set.
fn keep_past_branch(map: &mut HashMap<u32, Expression>, branch: &Statement) {
    let mut set = Regs::default();
    set.visit_statement(branch);
    map.retain(|r, v| {
        matches!(v, Expression::Value(Value::Constant(_) | Value::Global))
            && !set.defined.contains(r)
    });
}

// `f.call(t, ..)` is the call `f(..)` with `this` t, as a later pass prints it.
fn uncall(e: &mut Expression) {
    if let Expression::Call { callee, arguments } = e {
        if let Expression::Member {
            object,
            property: crate::ir::PropertyKey::Ident(p),
            optional: false,
        } = callee.as_ref()
        {
            if p == "call" && arguments.len() >= 2 && arguments[0] == **object {
                let f = object.as_ref().clone();
                arguments.remove(0);
                **callee = f;
            }
        }
    }
}

// For comparing two copies only: a register holding a read with no effect of
// its own (a value, or a property read of one) read where it is used, and the
// load then dropped. The body's passes inline `globalThis.log` where a
// `.return` side's copy kept it in registers. Never for code that prints: a
// property can change between the load and the use.
fn read_through(stmts: &[Statement]) -> Vec<Statement> {
    struct Subst<'m>(&'m HashMap<u32, Expression>);
    impl MutVisitor for Subst<'_> {
        fn visit_expression(&mut self, e: &mut Expression) {
            if let Expression::Value(Value::Binding(Binding::Register(r))) = e {
                if let Some(v) = self.0.get(r) {
                    *e = v.clone();
                    return;
                }
            }
            self.walk_expression(e);
            uncall(e);
        }
    }
    let mut map: HashMap<u32, Expression> = HashMap::new();
    let mut out = Vec::with_capacity(stmts.len());
    for (i, s) in stmts.iter().enumerate() {
        let mut s = s.clone();
        let mut held = None;
        match &mut s {
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(r)),
                value,
            } => {
                Subst(&map).visit_expression(value);
                let r = *r;
                map.retain(|k, v| {
                    let mut reads = Regs::default();
                    reads.visit_expression(v);
                    *k != r && !reads.read.contains(&r)
                });
                if plain_read(value) {
                    held = Some((r, value.clone()));
                }
            }
            other => {
                Subst(&map).visit_statement(other);
                match other {
                    Statement::Assign { .. } | Statement::Expr(_) => {}
                    Statement::If { .. } => keep_past_branch(&mut map, other),
                    _ => map.clear(),
                }
                // A branch loads what it calls for itself, and so does each body of a `try`. Not
                // where what it loads is read after it.
                if matches!(other, Statement::If { .. } | Statement::TryCatch { .. }) {
                    let mut later = Regs::default();
                    for s in &stmts[i + 1..] {
                        later.visit_statement(s);
                    }
                    let mut apart: Vec<BTreeSet<u32>> = Vec::new();
                    if matches!(other, Statement::TryCatch { .. }) {
                        crate::ir::map_nested_bodies_mut(&mut other.clone(), |b| {
                            let mut reads = Regs::default();
                            b.iter().for_each(|s| reads.visit_statement(s));
                            apart.push(reads.read);
                            b
                        });
                    }
                    let mut at = 0;
                    crate::ir::map_nested_bodies_mut(other, |b| {
                        let mut set = Regs::default();
                        for s in &b {
                            set.visit_statement(s);
                        }
                        let others = apart.iter().enumerate().filter(|(n, _)| *n != at);
                        let own = others.fold(true, |own, (_, reads)| {
                            own && set.defined.is_disjoint(reads)
                        });
                        at += 1;
                        if own && set.defined.is_disjoint(&later.read) {
                            read_through(&b)
                        } else {
                            b
                        }
                    });
                }
            }
        }
        if let Some((r, v)) = held {
            map.insert(r, v);
        } else {
            out.push(s);
        }
    }
    out
}

// What a closure's compiled body is, to tell two copies of one function from
// two functions: the same value only for the same bytecode. None where it is
// not known, and then no two closures are the same.
pub type BodyPrint<'a> = &'a dyn Fn(u32) -> Option<u64>;

// Two copies of a finally differ in their registers, numbered here as first met,
// and in the closures they create: hermesc compiles each copy of the finally on
// its own, a function of its own for every function in it, created on the
// environment that copy runs in. Those stand for their bytecode, so two copies
// agree only where each closure of one has the same body as the other's, and
// their environments are left out. So is a slot's `ScopeTag`, which one copy may have
// and another not.
fn canon(stmts: &[Statement], body: BodyPrint) -> String {
    struct Number<'b>(HashMap<u32, u32>, BodyPrint<'b>);
    impl Number<'_> {
        fn of(&mut self, r: &mut u32) {
            let n = self.0.len() as u32;
            *r = *self.0.entry(*r).or_insert(n);
        }
    }
    impl MutVisitor for Number<'_> {
        // A `delete`'s result register sits on the statement, not in a binding.
        fn visit_statement(&mut self, s: &mut Statement) {
            if let Statement::Delete {
                result: Some(r), ..
            } = s
            {
                self.of(r);
            }
            if let Statement::If {
                condition,
                then_body,
                else_body,
            } = s
            {
                let empty = then_body.is_empty();
                if empty {
                    std::mem::swap(then_body, else_body);
                }
                let c = std::mem::replace(condition, Expression::constant(Constant::Undefined));
                *condition = settled(c, empty);
            }
            self.walk_statement(s);
        }
        fn visit_expression(&mut self, e: &mut Expression) {
            match e {
                Expression::Value(Value::Binding(Binding::Register(r))) => self.of(r),
                Expression::Value(Value::Binding(Binding::ClosureVar { scope, .. })) => {
                    *scope = Default::default()
                }
                // `a[7]`, however its index is kept.
                Expression::Member {
                    property: key @ crate::ir::PropertyKey::Index(_),
                    ..
                } => {
                    if let crate::ir::PropertyKey::Index(n) = *key {
                        if let Ok(n) = n.try_into() {
                            *key = crate::ir::PropertyKey::Computed(Box::new(
                                Expression::constant(Constant::Integer(n)),
                            ));
                        }
                    }
                }
                // A global by its name, which one copy may still read off `globalThis`.
                Expression::Value(Value::Binding(Binding::Variable(name))) => {
                    *e = Expression::Member {
                        object: Box::new(Expression::Value(Value::Global)),
                        property: crate::ir::PropertyKey::Ident(name.to_string()),
                        optional: false,
                    };
                    return;
                }
                Expression::Function { id, env, name, .. } => {
                    // The body's print stands for the function, across lists;
                    // an unknown body only for itself.
                    let key = match (self.1)(id.0) {
                        Some(print) => format!("body {print:016x}"),
                        None => format!("function {}", id.0),
                    };
                    id.0 = 0;
                    *name = Some(format!("{} {key}", name.take().unwrap_or_default()));
                    *env = None;
                }
                _ => {}
            }
            self.walk_expression(e);
        }
        fn visit_assign_target(&mut self, t: &mut AssignTarget) {
            match t {
                AssignTarget::Binding(Binding::Register(r)) => self.of(r),
                AssignTarget::Binding(Binding::ClosureVar { scope, .. }) => {
                    *scope = Default::default()
                }
                _ => {}
            }
            self.walk_assign_target(t);
        }
    }
    let mut number = Number(HashMap::new(), body);
    let mut copy = read_through(stmts);
    for s in &mut copy {
        number.visit_statement(s);
    }
    format!("{} {copy:?}", copy.len())
}

// Whether `run` is a copy of the finally whose canonical form is `want`. A body is searched
// for one from each of its statements, so most are told apart without that form: `essential`
// and `read_through` drop comments and plain loads only.
fn is_copy(run: &[Statement], want: &str, body: BodyPrint) -> bool {
    may_be_copy(run, want) && canon(&essential(run), body) == want
}

// Whether `run` can have as many statements in its canonical form as `want`. A load by a
// computed key may stay or not: `with_constants` makes `a.b` of `a['b']`.
fn may_be_copy(run: &[Statement], want: &str) -> bool {
    let count: Option<usize> = want.split(' ').next().and_then(|n| n.parse().ok());
    let Some(count) = count else { return true };
    let (mut stay, mut unsure) = (0, 0);
    for s in run {
        match s {
            Statement::Comment(_) => {}
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(_)),
                value,
            } if plain_read(value) => {}
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(_)),
                value: Expression::Member { .. },
            } => unsure += 1,
            _ => stay += 1,
        }
        if stay > count {
            return false;
        }
    }
    stay + unsure >= count
}

// A value, or a property read of one.
fn plain_read(e: &Expression) -> bool {
    match e {
        Expression::Value(_) => true,
        Expression::Member {
            object,
            property: crate::ir::PropertyKey::Ident(_),
            ..
        } => plain_read(object),
        _ => false,
    }
}

// A catch that keeps the exception, runs some code and throws it again: that code.
fn rethrown(param: &str, catch: &[Statement]) -> Option<Vec<Statement>> {
    let is_reg = |e: &Expression, name: &str| matches!(e, Expression::Value(Value::Binding(Binding::Register(r))) if format!("r{r}") == name);
    let mut body: Vec<Statement> = catch
        .iter()
        .filter(|s| !matches!(s, Statement::Comment(_)))
        .cloned()
        .collect();
    // Where the exception is kept.
    let mut kept_reg = BTreeSet::new();
    let mut kept_slot = BTreeSet::new();
    while let Some(Statement::Assign { target, value }) = body.first() {
        if !is_reg(value, param) {
            break;
        }
        match target {
            AssignTarget::Binding(Binding::Register(r)) => kept_reg.insert(*r),
            AssignTarget::Binding(Binding::ClosureVar { level, slot, .. }) => {
                kept_slot.insert((*level, *slot))
            }
            _ => return None,
        };
        body.remove(0);
    }
    let holds = |e: &Expression, kept_reg: &BTreeSet<u32>| match e {
        Expression::Value(Value::Binding(Binding::Register(r))) => {
            kept_reg.contains(r) || format!("r{r}") == param
        }
        Expression::Value(Value::Binding(Binding::ClosureVar { level, slot, .. })) => {
            kept_slot.contains(&(*level, *slot))
        }
        _ => false,
    };
    let Some(Statement::Throw(thrown)) = body.pop() else {
        return None;
    };
    if holds(&thrown, &kept_reg) {
        return Some(body);
    }
    // Read back from the slot just before the throw.
    let Expression::Value(Value::Binding(Binding::Register(t))) = thrown else {
        return None;
    };
    let at = body.iter().rposition(|s| {
        matches!(s, Statement::Assign { target: AssignTarget::Binding(Binding::Register(r)), .. } if *r == t)
    })?;
    let Statement::Assign { value, .. } = &body[at] else {
        return None;
    };
    if !holds(value, &kept_reg) {
        return None;
    }
    body.remove(at);
    Some(body)
}

// What holds a constant past `list`, where that runs on past its end. hermesc reads such a
// constant straight into the copy of a `finally` there, which the other copies read the
// variable for.
fn constants_past(list: &[Statement]) -> Option<BTreeMap<Binding, Constant>> {
    struct Stored<'k>(&'k mut BTreeMap<Binding, Constant>);
    impl<'a> Visitor<'a> for Stored<'_> {
        fn visit_statement(&mut self, s: &'a Statement) {
            if let Statement::Delete {
                result: Some(r), ..
            } = s
            {
                self.0.remove(&Binding::Register(*r));
            }
            self.walk_statement(s);
        }
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if let AssignTarget::Binding(b) = t {
                self.0.remove(b);
            }
            self.walk_assign_target(t);
        }
    }
    fn forget(known: &mut BTreeMap<Binding, Constant>, list: &[Statement]) {
        let mut stored = Stored(known);
        list.iter().for_each(|s| stored.visit_statement(s));
    }
    // Both ways on, or the one there is.
    fn either(
        a: Option<BTreeMap<Binding, Constant>>,
        b: Option<BTreeMap<Binding, Constant>>,
    ) -> Option<BTreeMap<Binding, Constant>> {
        match (a, b) {
            (Some(mut a), Some(b)) => {
                a.retain(|k, v| b.get(k) == Some(v));
                Some(a)
            }
            (a, b) => a.or(b),
        }
    }
    fn past(
        mut known: BTreeMap<Binding, Constant>,
        list: &[Statement],
    ) -> Option<BTreeMap<Binding, Constant>> {
        for s in list {
            match s {
                Statement::Assign {
                    target: AssignTarget::Binding(to),
                    value: Expression::Value(v),
                } => {
                    let held = match v {
                        Value::Constant(c) => Some(c.clone()),
                        Value::Binding(from) => known.get(from).cloned(),
                        _ => None,
                    };
                    match held {
                        Some(c) => known.insert(to.clone(), c),
                        None => known.remove(to),
                    };
                }
                Statement::If {
                    then_body,
                    else_body,
                    ..
                } => known = either(past(known.clone(), then_body), past(known, else_body))?,
                Statement::TryCatch {
                    try_body,
                    catch_body,
                    finally_body,
                    ..
                } => {
                    let mut thrown = known.clone();
                    forget(&mut thrown, try_body);
                    known = either(past(known, try_body), past(thrown, catch_body))?;
                    forget(&mut known, finally_body);
                }
                Statement::Return(_)
                | Statement::Throw(_)
                | Statement::Break(_)
                | Statement::Continue(_) => return None,
                other => forget(&mut known, std::slice::from_ref(other)),
            }
        }
        Some(known)
    }
    past(BTreeMap::new(), list)
}

// `stmts` with what is `known` in place of the variables that hold it, and `a['b']` as `a.b`.
fn with_constants(
    mut stmts: Vec<Statement>,
    known: &BTreeMap<Binding, Constant>,
) -> Vec<Statement> {
    use crate::ir::PropertyKey;
    struct Put<'k>(&'k BTreeMap<Binding, Constant>);
    impl MutVisitor for Put<'_> {
        fn visit_expression(&mut self, e: &mut Expression) {
            if let Expression::Value(Value::Binding(b)) = e {
                if let Some(c) = self.0.get(b) {
                    *e = Expression::constant(c.clone());
                }
                return;
            }
            self.walk_expression(e);
            if let Expression::Member { property, .. } = e {
                let name = match property {
                    PropertyKey::String(s) => Some(s.clone()),
                    PropertyKey::Computed(k) => match k.as_ref() {
                        Expression::Value(Value::Constant(Constant::String(s))) => {
                            Some(s.to_string())
                        }
                        _ => None,
                    },
                    _ => None,
                };
                if let Some(name) = name {
                    *property = PropertyKey::Ident(name);
                }
            }
        }
    }
    let mut put = Put(known);
    stmts.iter_mut().for_each(|s| put.visit_statement(s));
    stmts
}

// Registers stored into a slot before a `try` that leaves the slot alone: the
// copy of a finally after the `try` may read the register where the others,
// in the catch and on the `.return` sides, load the slot.
fn kept_in_slots(before: &[Statement], tried: &Statement) -> HashMap<u32, Binding> {
    let mut kept: HashMap<u32, Binding> = HashMap::new();
    let mut defs: HashMap<u32, usize> = HashMap::new();
    let same = |a: &Binding, b: &Binding| match (a, b) {
        (
            Binding::ClosureVar { level, slot, .. },
            Binding::ClosureVar {
                level: l2,
                slot: s2,
                ..
            },
        ) => level == l2 && slot == s2,
        _ => false,
    };
    // Registers loaded from a slot, still holding what it holds.
    let mut loaded: Vec<(u32, Binding)> = Vec::new();
    for s in before {
        let mut regs = Regs::default();
        regs.visit_statement(s);
        for r in regs.defined {
            *defs.entry(r).or_default() += 1;
        }
        match s {
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(r)),
                value: Expression::Value(Value::Binding(b @ Binding::ClosureVar { .. })),
            } => loaded.push((*r, b.clone())),
            Statement::Assign {
                target: AssignTarget::Binding(b @ Binding::ClosureVar { .. }),
                value,
            } => {
                kept.retain(|_, k| !same(k, b));
                loaded.retain(|(_, k)| !same(k, b));
                match value {
                    Expression::Value(Value::Binding(Binding::Register(r))) => {
                        kept.insert(*r, b.clone());
                    }
                    // `r = v; s = v`: r holds what s does.
                    Expression::Value(Value::Binding(v @ Binding::ClosureVar { .. })) => {
                        for (r, _) in loaded.iter().filter(|(_, k)| same(k, v)) {
                            kept.insert(*r, b.clone());
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    struct Writes<'w>(&'w HashMap<u32, Binding>, Vec<u32>, BTreeSet<u32>);
    impl<'a> Visitor<'a> for Writes<'_> {
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            match t {
                AssignTarget::Binding(Binding::ClosureVar { level, slot, .. }) => {
                    for (r, k) in self.0 {
                        if matches!(k, Binding::ClosureVar { level: l, slot: s, .. } if l == level && s == slot)
                        {
                            self.1.push(*r);
                        }
                    }
                }
                AssignTarget::Binding(Binding::Register(r)) => {
                    self.2.insert(*r);
                }
                _ => {}
            }
            self.walk_assign_target(t);
        }
    }
    let mut writes = Writes(&kept, Vec::new(), BTreeSet::new());
    writes.visit_statement(tried);
    let (hit, redefined) = (writes.1, writes.2);
    kept.retain(|r, _| {
        !hit.contains(r) && !redefined.contains(r) && defs.get(r).is_some_and(|&n| n == 1)
    });
    kept
}

fn read_from_slots(mut stmts: Vec<Statement>, kept: &HashMap<u32, Binding>) -> Vec<Statement> {
    struct Put<'k>(&'k HashMap<u32, Binding>);
    impl MutVisitor for Put<'_> {
        fn visit_expression(&mut self, e: &mut Expression) {
            if let Expression::Value(Value::Binding(Binding::Register(r))) = e {
                if let Some(b) = self.0.get(r) {
                    *e = Expression::Value(Value::Binding(b.clone()));
                    return;
                }
            }
            self.walk_expression(e);
        }
    }
    if !kept.is_empty() {
        let mut put = Put(kept);
        for s in &mut stmts {
            put.visit_statement(s);
        }
    }
    stmts
}

// `if (r === 0) { F; A } else { F; B }` after a `try` with several ways out, each
// running its own copy of the finally: `F; if (r === 0) { A } else { B }`. The
// tests read registers F leaves alone, so they come out the same after it.
fn one_copy_first(
    after: &[Statement],
    matches: &dyn Fn(&[Statement]) -> bool,
) -> Option<Vec<Statement>> {
    fn plain(e: &Expression) -> bool {
        match e {
            Expression::Value(Value::Constant(_) | Value::Binding(Binding::Register(_))) => true,
            Expression::Binary { left, right, .. } => plain(left) && plain(right),
            Expression::Unary { operand, .. } => plain(operand),
            _ => false,
        }
    }
    // Cuts the copy each way through `list` starts with; false where one has none.
    fn cut(
        list: &mut Vec<Statement>,
        matches: &dyn Fn(&[Statement]) -> bool,
        copies: &mut Vec<Vec<Statement>>,
    ) -> bool {
        if let Some(n) = (1..=list.len()).find(|&n| matches(&list[..n])) {
            copies.push(list.drain(..n).collect());
            return true;
        }
        let Some(Statement::If {
            condition,
            then_body,
            else_body,
        }) = list.first_mut()
        else {
            return false;
        };
        if !plain(condition) || !cut(then_body, matches, copies) || !cut(else_body, matches, copies)
        {
            return false;
        }
        if then_body.is_empty() && else_body.is_empty() {
            list.remove(0);
        }
        true
    }
    if !matches!(after.first(), Some(Statement::If { .. })) {
        return None;
    }
    let mut rest = after.to_vec();
    let mut copies = Vec::new();
    if !cut(&mut rest, matches, &mut copies) {
        return None;
    }
    let (mut defined, mut later) = (Regs::default(), Regs::default());
    for s in copies.iter().flatten() {
        defined.visit_statement(s);
    }
    for s in &rest {
        later.visit_statement(s);
    }
    if !defined.defined.is_disjoint(&later.read) {
        return None;
    }
    let mut out = copies.swap_remove(0);
    out.extend(rest);
    Some(out)
}

// `l: { try { …; break l; … } catch (e) { F; throw e } } F`: a `catch` in there leaves past
// the code behind its own `try`, and lands on F as the end of the block does. `l`'s block
// with F in the `finally`, and how many statements F was; None for any other shape.
fn labelled_finally(
    labelled: &Statement,
    after: &[Statement],
    folded: &mut Vec<String>,
    kepts: &mut Vec<HashMap<u32, Binding>>,
    body: BodyPrint,
    checked: bool,
) -> Option<(Statement, usize)> {
    let (_, inner) = crate::analysis::structure::labels::labelled_block(labelled)?;
    let [Statement::TryCatch {
        catch_param: Some(p),
        catch_body,
        finally_body,
        ..
    }] = inner
    else {
        return None;
    };
    let want = canon(&essential(&rethrown(p, catch_body)?), body);
    let run = (1..=after.len()).find(|&n| is_copy(&after[..n], &want, body))?;
    if !finally_body.is_empty() {
        return None;
    }
    let mut list = inner.to_vec();
    list.extend_from_slice(&after[..run]);
    let (mut names, mut slots) = (Vec::new(), Vec::new());
    let mut list = fold_in(list, &mut names, &mut slots, body, checked);
    let defined = |stmts: &[Statement]| {
        let mut regs = Regs::default();
        stmts.iter().for_each(|s| regs.visit_statement(s));
        regs
    };
    let done = matches!(list.as_slice(), [Statement::TryCatch { finally_body, .. }] if !finally_body.is_empty());
    let read_on = defined(&after[run..]).read;
    if !done || !defined(&after[..run]).defined.is_disjoint(&read_on) {
        return None;
    }
    let mut out = labelled.clone();
    if let Statement::DoWhile { body, .. } = &mut out {
        body.clear();
        body.append(&mut list);
    }
    folded.append(&mut names);
    kepts.append(&mut slots);
    Some((out, run))
}

// `kept` gathers, for each `try` folded with the copy after it, the registers
// that copy read for slots: the `.return` sides and the `return`s inside the
// `try` the lifter took copies off may read them the same way.
fn fold_in(
    mut list: Vec<Statement>,
    folded: &mut Vec<String>,
    kepts: &mut Vec<HashMap<u32, Binding>>,
    body: BodyPrint,
    checked: bool,
) -> Vec<Statement> {
    for s in &mut list {
        crate::ir::map_nested_bodies_mut(s, |b| fold_in(b, folded, kepts, body, checked));
    }
    // From the end: the copy after a `try` may hold a `try` of its own, which
    // compares equal to the one in the catch only once both are folded.
    for i in (0..list.len()).rev() {
        let after = &list[i + 1..];
        if let Some((s, run)) = labelled_finally(&list[i], after, folded, kepts, body, checked) {
            list[i] = s;
            list.drain(i + 1..i + 1 + run);
            continue;
        }
        if fold_at(&mut list, i, folded, kepts, body, checked) || !checked {
            continue;
        }
        // `if (a) { F; …; return x } F; …` after the `try`: what follows the `if` is its
        // other way, which `one_copy_first` reads where it is an `else`.
        let apart = matches!(list.get(i + 1), Some(Statement::If { then_body, else_body, .. })
            if else_body.is_empty() && never_ends(then_body));
        if apart && list.len() > i + 2 {
            let mut other = list.clone();
            let rest = other.split_off(i + 2);
            if let Some(Statement::If { else_body, .. }) = other.last_mut() {
                *else_body = rest;
            }
            if fold_at(&mut other, i, folded, kepts, body, checked) {
                list = other;
            }
        }
    }
    list
}

// Whether a `try` whose `catch` throws on what it got, a lowered `finally`, is in another.
fn rethrows_nested(list: &[Statement], within: bool) -> bool {
    list.iter().any(|s| {
        let lowered = matches!(s, Statement::TryCatch { catch_param: Some(p), catch_body, finally_body, .. }
            if finally_body.is_empty() && rethrown(p, catch_body).is_some());
        if lowered && within {
            return true;
        }
        let Statement::TryCatch {
            try_body,
            catch_body,
            finally_body,
            ..
        } = s
        else {
            let mut found = false;
            crate::ir::for_each_nested_body(s, &mut |b| found |= rethrows_nested(b, within));
            return found;
        };
        rethrows_nested(try_body, within || lowered)
            || rethrows_nested(catch_body, within)
            || rethrows_nested(finally_body, within)
    })
}

// The same from the outside in: each `try` before those inside it.
fn fold_out(
    mut list: Vec<Statement>,
    folded: &mut Vec<String>,
    kepts: &mut Vec<HashMap<u32, Binding>>,
    body: BodyPrint,
) -> Vec<Statement> {
    for i in (0..list.len()).rev() {
        if !fold_at(&mut list, i, folded, kepts, body, true) {
            fold_past_ends(&mut list, i, folded, body);
        }
    }
    for s in &mut list {
        crate::ir::map_nested_bodies_mut(s, |b| fold_out(b, folded, kepts, body));
    }
    list
}

// `fold_in` for the `try` at `i`, what is inside it done. Whether it folded.
fn fold_at(
    list: &mut Vec<Statement>,
    i: usize,
    folded: &mut Vec<String>,
    kepts: &mut Vec<HashMap<u32, Binding>>,
    body: BodyPrint,
    checked: bool,
) -> bool {
    let code = match &list[i] {
        Statement::TryCatch {
            catch_param: Some(p),
            catch_body,
            finally_body,
            ..
        } if finally_body.is_empty() => rethrown(p, catch_body),
        _ => None,
    };
    if let Some(code) = code
        .map(|c| essential(&c))
        .filter(|c| !read_through(c).is_empty())
    {
        let want = canon(&code, body);
        if !checked {
            let Statement::TryCatch { try_body, .. } = &list[i] else {
                unreachable!("the statement matched above");
            };
            if leaves(&code) || skips(try_body, &want, body) {
                return false;
            }
        }
        let kept = kept_in_slots(&list[..i], &list[i]);
        // The copy on the way out of the `try`, right after it.
        // The same read with what the compiler knew there.
        let settled = constants_past(&list[..=i])
            .filter(|known| !known.is_empty())
            .map(|known| canon(&with_constants(read_through(&code), &known), body));
        let matches = |run: &[Statement]| {
            may_be_copy(run, &want) && canon(&read_from_slots(essential(run), &kept), body) == want
                || settled.as_ref().is_some_and(|settled| {
                    let none = BTreeMap::new();
                    may_be_copy(run, settled)
                        && canon(&with_constants(read_through(&essential(run)), &none), body)
                            == *settled
                })
        };
        let copy_after =
            |list: &[Statement]| (1..list.len() - i).find(|&n| matches(&list[i + 1..i + 1 + n]));
        let mut len = copy_after(list);
        if len.is_none() {
            if let Some(rest) = one_copy_first(&list[i + 1..], &matches) {
                list.truncate(i + 1);
                list.extend(rest);
                len = copy_after(list);
            }
        }
        if let Some(n) = len {
            let mut defined = Regs::default();
            let mut later = Regs::default();
            for s in &list[i + 1..i + 1 + n] {
                defined.visit_statement(s);
            }
            for s in &list[i + 1 + n..] {
                later.visit_statement(s);
            }
            if defined.defined.is_disjoint(&later.read) {
                list.drain(i + 1..i + 1 + n);
                if let Statement::TryCatch {
                    try_body,
                    catch_param,
                    catch_body,
                    finally_body,
                } = &mut list[i]
                {
                    strip_returns(try_body, &want, body);
                    *catch_param = None;
                    catch_body.clear();
                    *finally_body = code;
                }
                folded.push(want);
                if !kept.is_empty() {
                    kepts.push(kept);
                }
                return true;
            }
        } else if let Statement::TryCatch {
            try_body,
            catch_param,
            catch_body,
            finally_body,
        } = &mut list[i]
        {
            // What follows a copy in there would come after the `try`, where these land.
            if jumps_past(try_body) {
                return false;
            }
            // The copy on the way out inside the `try` itself (v96: the
            // structurer runs the `try` on past it), or at the end of a
            // `catch` the `try` ends in. What follows the copy is past the
            // `try`.
            if let Some(after) =
                cut_inner(try_body, &want, body).or_else(|| cut_branches(try_body, &want, body))
            {
                strip_returns(try_body, &want, body);
                *catch_param = None;
                catch_body.clear();
                *finally_body = code;
                let at = i + 1;
                list.splice(at..at, after);
                folded.push(want);
                return true;
            } else if never_ends(try_body) && !skips_any(try_body, &want, body, true) {
                // No way out but `return`s and jumps, each with its copy.
                strip_outs(try_body, &want, body, true);
                *catch_param = None;
                catch_body.clear();
                *finally_body = code;
                folded.push(want);
                return true;
            }
        }
    }
    false
}

// The `finally` copy (its canonical form `want`) inside a `try` body, the way out of it: its last
// run there (the source's own statements in the `try` come before it), with
// nothing it defines read after it; or else, where the body ends in a `try`
// whose own body cannot run on past it, the same at the end of that `catch`.
// Cuts the copy and what follows it out of the body, and returns what followed:
// it is past the `try`. A `return` alone stays where it was, inside: it runs
// the `finally` first all the same.
fn cut_inner(list: &mut Vec<Statement>, want: &str, body: BodyPrint) -> Option<Vec<Statement>> {
    let len = list.len();
    for k in (0..len).rev() {
        let Some(n) = (1..=len - k).find(|&n| is_copy(&list[k..k + n], want, body)) else {
            continue;
        };
        let mut defined = Regs::default();
        for s in &list[k..k + n] {
            defined.visit_statement(s);
        }
        let mut later = Regs::default();
        for s in &list[k + n..] {
            later.visit_statement(s);
        }
        if !defined.defined.is_disjoint(&later.read) {
            return None;
        }
        let mut after = list.split_off(k + n);
        list.truncate(k);
        if matches!(
            after.as_slice(),
            [Statement::Return(_) | Statement::Throw(_)]
        ) {
            list.append(&mut after);
        }
        return Some(after);
    }
    match list.last_mut() {
        Some(Statement::TryCatch {
            try_body,
            catch_param: Some(_),
            catch_body,
            finally_body,
        }) if finally_body.is_empty()
            && matches!(
                try_body.last(),
                Some(Statement::Return(_) | Statement::Throw(_))
            ) =>
        {
            cut_inner(catch_body, want, body)
        }
        _ => None,
    }
}

// The same where the copy is in the `else` of an `if` that leaves: `if (c) { …; F; return x }
// else { …; F; … }`. Every way out in there must run a copy too.
fn cut_past_ends(list: &mut Vec<Statement>, want: &str, body: BodyPrint) -> Option<Vec<Statement>> {
    let mut flat = list.clone();
    while let Some(Statement::If {
        then_body,
        else_body,
        ..
    }) = flat.last_mut()
    {
        if else_body.is_empty() || !never_ends(then_body) {
            break;
        }
        let rest = std::mem::take(else_body);
        flat.extend(rest);
    }
    if flat.len() == list.len() {
        return None;
    }
    let after = cut_inner(&mut flat, want, body)?;
    if skips_any(&flat, want, body, true) {
        return None;
    }
    *list = flat;
    Some(after)
}

// `fold_at` for a `try` whose copy is there.
fn fold_past_ends(list: &mut Vec<Statement>, i: usize, folded: &mut Vec<String>, body: BodyPrint) {
    let Statement::TryCatch {
        try_body,
        catch_param,
        catch_body,
        finally_body,
    } = &mut list[i]
    else {
        return;
    };
    let code = match catch_param {
        Some(p) if finally_body.is_empty() => rethrown(p, catch_body),
        _ => None,
    };
    let Some(code) = code.map(|c| essential(&c)) else {
        return;
    };
    if read_through(&code).is_empty() || jumps_past(try_body) {
        return;
    }
    let want = canon(&code, body);
    if let Some(after) = cut_past_ends(try_body, &want, body) {
        strip_returns(try_body, &want, body);
        *catch_param = None;
        catch_body.clear();
        *finally_body = code;
        list.splice(i + 1..i + 1, after);
        folded.push(want);
    }
}

// The same where the ways out of the `try` part before its end, in a loop above all
// (`try { if (c) continue; B } finally { F }`): an `if` each way through ends in its own
// copy, and what follows the `if` is past the `try`. Every other way out must run a copy
// too.
fn cut_branches(list: &mut Vec<Statement>, want: &str, body: BodyPrint) -> Option<Vec<Statement>> {
    // Cuts the copy each way that runs on past `list` ends in; false where one has none.
    fn cut(
        list: &mut Vec<Statement>,
        want: &str,
        body: BodyPrint,
        defined: &mut BTreeSet<u32>,
    ) -> bool {
        match list.last_mut() {
            Some(Statement::Return(_) | Statement::Throw(_)) => return true,
            Some(Statement::If {
                then_body,
                else_body,
                ..
            }) if !then_body.is_empty() && !else_body.is_empty() => {
                let mut ways = (then_body.clone(), else_body.clone());
                let mut found = defined.clone();
                if cut(&mut ways.0, want, body, &mut found)
                    && cut(&mut ways.1, want, body, &mut found)
                {
                    (*then_body, *else_body) = ways;
                    *defined = found;
                    return true;
                }
            }
            _ => {}
        }
        let Some(k) = (0..list.len())
            .rev()
            .find(|&k| is_copy(&list[k..], want, body))
        else {
            return false;
        };
        let mut regs = Regs::default();
        for s in &list[k..] {
            regs.visit_statement(s);
        }
        defined.extend(regs.defined);
        list.truncate(k);
        true
    }
    for k in (0..list.len()).rev() {
        if !matches!(list[k], Statement::If { .. }) {
            continue;
        }
        let mut inside = list[..=k].to_vec();
        let mut defined = BTreeSet::new();
        if !cut(&mut inside, want, body, &mut defined)
            || defined.is_empty()
            || skips(&inside, want, body)
        {
            continue;
        }
        let mut later = Regs::default();
        for s in &list[k + 1..] {
            later.visit_statement(s);
        }
        if !defined.is_disjoint(&later.read) {
            continue;
        }
        let after = list.split_off(k + 1);
        *list = inside;
        return Some(after);
    }
    None
}

// `hermesc` lowers `try { B } finally { F }` in a generator to a catch that runs F
// and rethrows, F again on the way out, and F again on each `.return` side. Printed
// so, a `.return()` would skip F: the sides are gone, and `yield` has no way to know
// of them. So the catch and the copy after it fold back to a `finally`, and every
// side must have run that same F, or the machine stays raw.
pub fn fold_finally(
    stmts: Vec<Statement>,
    copies: &[Vec<Statement>],
    body: BodyPrint,
) -> Result<Vec<Statement>, &'static str> {
    fold_finally_known(stmts, copies, &[], body)
}

// The same for copies read with their variables. What one of those holds on a side is the
// value of a variable where the other copies read it, and a constant of the `finally` that
// sits in a register where they have that: either will do, and one copy can have both.
pub fn fold_finally_open(
    stmts: Vec<Statement>,
    copies: &[crate::ir::OpenCopy],
    body: BodyPrint,
) -> Result<Vec<Statement>, &'static str> {
    let code: Vec<_> = copies.iter().map(|c| c.code.clone()).collect();
    let known: Vec<_> = copies.iter().map(|c| &c.known).collect();
    fold_finally_known(stmts, &code, &known, body)
}

type Known = BTreeMap<u32, Expression>;

fn fold_finally_known(
    stmts: Vec<Statement>,
    copies: &[Vec<Statement>],
    known: &[&Known],
    body: BodyPrint,
) -> Result<Vec<Statement>, &'static str> {
    if copies.is_empty() {
        return Ok(stmts);
    }
    // A `return` out of several runs a copy of each, and the outermost one's is right before
    // it: where no inner one is found from the inside, they fold from the outside.
    let fold_tree = |stmts: Vec<Statement>| {
        if !rethrows_nested(&stmts, false) {
            return fold_tree(stmts, copies, known, body, false);
        }
        fold_tree(stmts.clone(), copies, known, body, false)
            .or_else(|why| fold_tree(stmts, copies, known, body, true).map_err(|_| why))
    };
    let fold = |stmts: Vec<Statement>| {
        let bare = without_label(&stmts);
        fold_tree(stmts).or_else(|why| {
            let (bare, block) = bare.ok_or(why)?;
            with_label(fold_tree(bare)?, block).ok_or(why)
        })
    };
    match one_name(&stmts) {
        Some(single) => fold(single).or_else(|_| fold(stmts)),
        None => fold(stmts),
    }
}

// The list with each value read under one name: after `a = {}; b = a`, one copy of a `finally`
// reads `a` where another reads `b`. Only where both are set once, one after the other and in
// no loop, so that they never differ. None where there is no such pair.
fn one_name(stmts: &[Statement]) -> Option<Vec<Statement>> {
    #[derive(Default)]
    struct Sets(HashMap<u32, usize>);
    impl<'a> Visitor<'a> for Sets {
        fn visit_statement(&mut self, s: &'a Statement) {
            let set = match s {
                Statement::Delete { result, .. } => *result,
                Statement::TryCatch {
                    catch_param: Some(p),
                    ..
                } => p.strip_prefix('r').and_then(|r| r.parse().ok()),
                _ => None,
            };
            if let Some(r) = set {
                *self.0.entry(r).or_default() += 1;
            }
            self.walk_statement(s);
        }
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Register(r)) = t {
                *self.0.entry(*r).or_default() += 1;
            }
            self.walk_assign_target(t);
        }
    }
    fn pairs(list: &[Statement], sets: &Sets, names: &mut HashMap<u32, u32>) {
        let once = |r: &u32| sets.0.get(r) == Some(&1);
        let mut set_here = BTreeSet::new();
        for s in list {
            match s {
                Statement::Assign {
                    target: AssignTarget::Binding(Binding::Register(to)),
                    value,
                } if once(to) => {
                    if let Expression::Value(Value::Binding(Binding::Register(from))) = value {
                        if set_here.contains(from) {
                            names.insert(*to, *names.get(from).unwrap_or(from));
                        }
                    }
                    set_here.insert(*to);
                }
                Statement::TryCatch { try_body, .. } => pairs(try_body, sets, names),
                _ => {
                    if let Some((_, inner)) = crate::analysis::structure::labels::labelled_block(s)
                    {
                        pairs(inner, sets, names);
                    }
                }
            }
        }
    }
    struct Read(HashMap<u32, u32>);
    impl MutVisitor for Read {
        fn visit_expression(&mut self, e: &mut Expression) {
            if let Expression::Value(Value::Binding(Binding::Register(r))) = e {
                *r = *self.0.get(r).unwrap_or(r);
            }
            self.walk_expression(e);
        }
    }
    let mut sets = Sets::default();
    stmts.iter().for_each(|s| sets.visit_statement(s));
    let mut names = HashMap::new();
    pairs(stmts, &sets, &mut names);
    if names.is_empty() {
        return None;
    }
    let mut out = stmts.to_vec();
    let mut read = Read(names);
    out.iter_mut().for_each(|s| read.visit_statement(s));
    Some(out)
}

// `try { B } finally { F }` whose F always leaves by a jump, in a generator: hermesc's catch
// is F and rethrows nothing, a `.return()` runs F too (`generator_cfg::mark_jumping_finallys`
// marked the catch where it does), and F follows the `try`. The marks go either way.
pub fn fold_jumping(mut list: Vec<Statement>, body: BodyPrint) -> Vec<Statement> {
    use crate::ir::generator_cfg::JUMPING_FINALLY;
    let mark = |s: &Statement| matches!(s, Statement::Comment(c) if c == JUMPING_FINALLY);
    // Read before the walk into the bodies takes the marks off.
    let marked: Vec<bool> = list
        .iter()
        .map(|s| matches!(s, Statement::TryCatch { catch_body, .. } if catch_body.iter().any(mark)))
        .collect();
    for s in &mut list {
        crate::ir::map_nested_bodies_mut(s, |b| fold_jumping(b, body));
    }
    let mut i = 0;
    while i < list.len() {
        let after = &list[i + 1..];
        let folded = match &list[i] {
            Statement::TryCatch {
                try_body,
                catch_param: Some(param),
                catch_body,
                finally_body,
            } if finally_body.is_empty() && marked[i] => {
                let mut read = Regs::default();
                catch_body.iter().for_each(|s| read.visit_statement(s));
                let error = param.strip_prefix('r').and_then(|r| r.parse().ok());
                never_ends(after)
                    && error.is_some_and(|r: u32| !read.read.contains(&r))
                    && ways_out(try_body, true) == (0, false)
                    && canon(&essential(&straight_tests(catch_body.clone())), body)
                        == canon(&essential(&straight_tests(after.to_vec())), body)
            }
            _ => false,
        };
        if folded {
            let after = list.split_off(i + 1);
            if let Statement::TryCatch {
                catch_param,
                catch_body,
                finally_body,
                ..
            } = &mut list[i]
            {
                *catch_param = None;
                catch_body.clear();
                *finally_body = after;
            }
        }
        i += 1;
    }
    list.retain(|s| !mark(s));
    list
}

// `if (!c) { a } else { b }` as `if (c) { b } else { a }`: two copies of a `finally` print
// either way.
fn straight_tests(mut list: Vec<Statement>) -> Vec<Statement> {
    for s in &mut list {
        crate::ir::map_nested_bodies_mut(s, straight_tests);
        if let Statement::If {
            condition,
            then_body,
            else_body,
        } = s
        {
            if let Expression::Unary {
                op: UnaryOp::Not,
                operand,
            } = condition
            {
                if !else_body.is_empty() {
                    *condition = (**operand).clone();
                    std::mem::swap(then_body, else_body);
                }
            }
        }
    }
    list
}

// What a jump to the end of a block `without_label` took away names instead.
const PAST: &str = "past the try";

// `l: { try { …; break l; … } … }` with the block taken away: `break l` lands where the end
// of the `try` does, so for folding a `finally` the two are one way out. The block too,
// emptied, for `with_label`. Only at the top, and only one.
fn without_label(stmts: &[Statement]) -> Option<(Vec<Statement>, Statement)> {
    struct Renamed<'l>(&'l str);
    impl MutVisitor for Renamed<'_> {
        fn visit_statement(&mut self, s: &mut Statement) {
            match s {
                Statement::Break(Some(l)) if l == self.0 => *l = PAST.to_string(),
                _ => self.walk_statement(s),
            }
        }
    }
    let at = stmts
        .iter()
        .position(|s| crate::analysis::structure::labels::labelled_block(s).is_some())?;
    let (label, inner) = crate::analysis::structure::labels::labelled_block(&stmts[at])?;
    let [tried @ Statement::TryCatch { .. }] = inner else {
        return None;
    };
    let mut tried = tried.clone();
    Renamed(label).visit_statement(&mut tried);
    let mut block = stmts[at].clone();
    if let Statement::DoWhile { body, .. } = &mut block {
        body.clear();
    }
    let mut out = stmts.to_vec();
    out[at] = tried;
    Some((out, block))
}

// The block put back around the `try` its jumps are in; None where they are in no one `try`.
fn with_label(mut stmts: Vec<Statement>, mut block: Statement) -> Option<Vec<Statement>> {
    struct Named<'l>(&'l str);
    impl MutVisitor for Named<'_> {
        fn visit_statement(&mut self, s: &mut Statement) {
            match s {
                Statement::Break(Some(l)) if l == PAST => *l = self.0.to_string(),
                _ => self.walk_statement(s),
            }
        }
    }
    let within: Vec<usize> = (0..stmts.len())
        .filter(|&i| jumps_past(&stmts[i..=i]))
        .collect();
    let [at] = within[..] else {
        return within.is_empty().then_some(stmts);
    };
    if !matches!(stmts[at], Statement::TryCatch { .. }) {
        return None;
    }
    let label = crate::analysis::structure::labels::labelled_block(&block)?
        .0
        .to_string();
    Named(&label).visit_statement(&mut stmts[at]);
    std::mem::swap(&mut stmts[at], &mut block);
    if let Statement::DoWhile { body, .. } = &mut stmts[at] {
        body.push(block);
    }
    Some(stmts)
}

// Whether a jump of the block `without_label` took away is in there: a way out that runs on
// past the `try` without coming to the end of it.
fn jumps_past(list: &[Statement]) -> bool {
    struct Past(bool);
    impl<'b> Visitor<'b> for Past {
        fn visit_statement(&mut self, s: &'b Statement) {
            self.0 |= matches!(s, Statement::Break(Some(l)) if l == PAST);
            self.walk_statement(s);
        }
    }
    let mut past = Past(false);
    list.iter().for_each(|s| past.visit_statement(s));
    past.0
}

// `l: { try { …; break l } … }`: a jump at the very end of its own block goes where the end
// does. Drops those, and the block once nothing jumps out of it. A copy of a `finally` in
// one compares unequal to the `finally`, and would be left to run beside it.
fn idle_labels_dropped(list: Vec<Statement>) -> Vec<Statement> {
    use crate::analysis::structure::labels::labelled_block;
    fn tails(list: &mut Vec<Statement>, label: &str) {
        if matches!(list.last(), Some(Statement::Break(Some(l))) if l == label) {
            list.pop();
        }
        match list.last_mut() {
            Some(Statement::If {
                then_body: a,
                else_body: b,
                ..
            })
            | Some(Statement::TryCatch {
                try_body: a,
                catch_body: b,
                ..
            }) => {
                tails(a, label);
                tails(b, label);
            }
            Some(s) if labelled_block(s).is_some() => {
                if let Statement::DoWhile { body, .. } = s {
                    tails(body, label);
                }
            }
            _ => {}
        }
    }
    struct Jumps<'l>(&'l str, bool);
    impl<'b> Visitor<'b> for Jumps<'_> {
        fn visit_statement(&mut self, s: &'b Statement) {
            self.1 |= matches!(s, Statement::Break(Some(l)) | Statement::Continue(Some(l)) if l == self.0);
            self.walk_statement(s);
        }
    }
    let mut out = Vec::new();
    for mut s in list {
        crate::ir::map_nested_bodies_mut(&mut s, idle_labels_dropped);
        let Some((label, inner)) = labelled_block(&s) else {
            out.push(s);
            continue;
        };
        let mut inner = inner.to_vec();
        tails(&mut inner, label);
        let mut jumps = Jumps(label, false);
        inner.iter().for_each(|s| jumps.visit_statement(s));
        // A plain `break` or `continue` belongs to the loop around either way.
        if jumps.1 {
            out.push(s);
        } else {
            out.extend(inner);
        }
    }
    out
}

fn fold_tree(
    stmts: Vec<Statement>,
    copies: &[Vec<Statement>],
    known: &[&Known],
    body: BodyPrint,
    outside_first: bool,
) -> Result<Vec<Statement>, &'static str> {
    let stmts = idle_labels_dropped(stmts);
    let stmts = if copies.iter().any(|c| throws_or_yields(c)) {
        throws_first(errors_kept_once(stmts))
    } else {
        stmts
    };
    let stmts = if copies.iter().any(|c| returns_own(c)) {
        returns_first(stmts)
    } else {
        stmts
    };
    let scratch = Scratch::of(&stmts, copies);
    let stmts = scratch.as_registers(stmts);
    let copies: Vec<Vec<Statement>> = copies
        .iter()
        // A `finally` inside the copy folds as the body's own does. What a
        // `.return()` in there runs is a copy of its own, checked below.
        .map(|c| {
            let c = scratch.as_registers(c.clone());
            fold_in(c, &mut Vec::new(), &mut Vec::new(), body, true)
        })
        .collect();
    let mut folded = Vec::new();
    if log::log_enabled!(target: "genlift_finally", log::Level::Trace) {
        log::trace!(target: "genlift_finally", "tree:\n{}", crate::pipeline::stage_dump::render(&stmts));
    }
    let mut kepts = Vec::new();
    let stmts = if outside_first {
        fold_out(stmts, &mut folded, &mut kepts, body)
    } else {
        stmts
    };
    let mut out = fold_in(stmts, &mut folded, &mut kepts, body, true);
    // The finallys that return, each the end of a side (inner ones may come before it).
    let ends = |c: &[Statement]| -> Vec<Vec<Statement>> {
        if !matches!(c.last(), Some(Statement::Return(Some(_)))) {
            return Vec::new();
        }
        (0..c.len()).map(|k| essential(&c[k..])).collect()
    };
    for code in copies.iter().flat_map(|c| ends(c)) {
        let want = canon(&code, body);
        let sides = copies
            .iter()
            .filter(|c| ends(c).iter().any(|e| canon(e, body) == want))
            .count();
        if !folded.contains(&want) && fold_returning(&mut out, &code, &want, sides, body) {
            folded.push(want);
        }
    }
    for copy in &copies {
        let copy = essential(copy);
        let want = canon(&copy, body);
        if !folded.contains(&want)
            && !read_through(&copy).is_empty()
            && fold_caught(&mut out, &copy, &want, body)
        {
            folded.push(want);
        }
    }
    let mut caught_in = BTreeSet::new();
    catches_in(&out, &mut |c| {
        caught_in.insert(canon(&essential(c), body));
    });
    for (n, copy) in copies.iter().enumerate() {
        // A side that only loads registers runs nothing. (One nobody could read is a
        // comment, and matches nothing.)
        let unread = copy.iter().any(|s| matches!(s, Statement::Comment(_)));
        let copy = essential(copy);
        if copy.is_empty() && !unread {
            continue;
        }
        // A side inside nested `try`/`finally`s runs each finally in turn,
        // innermost first: a run of folded finallys, one after the other.
        let one = |run: &[Statement]| {
            // Between them, the iterators of the `for...of`s it leaves.
            if closes_iterators(run, &out) {
                return true;
            }
            let run = essential(run);
            !run.is_empty()
                && (folded.contains(&canon(&run, body))
                    || kepts.iter().any(|k| {
                        let read = essential(&read_from_slots(run.clone(), k));
                        folded.contains(&canon(&read, body))
                    }))
        };
        // A throw on the way goes to a `catch` of the source.
        let caught = |run: &[Statement]| caught_in.contains(&canon(&essential(run), body));
        let matched = !copy.is_empty()
            && (runs_finallys(&copy, &one, &caught)
                || runs_finallys(&essential(&globals_read(&copy)), &one, &caught)
                || known.get(n).is_some_and(|known| {
                    readings(&copy, known)
                        .any(|copy| runs_finallys(&essential(&copy), &one, &caught))
                }));
        if !matched {
            if log::log_enabled!(target: "genlift_finally", log::Level::Trace) {
                log::trace!(target: "genlift_finally", "copy:\n{}\nfolded {}:\n{}", crate::pipeline::stage_dump::render(&copy),
                    folded.len(), folded.iter().map(|f| format!("{f:?}")).collect::<Vec<_>>().join("\n---\n"));
            }
            return Err("a finally: a `.return` side runs something else");
        }
    }
    strip_chains(&mut out, &mut Vec::new(), body);
    Ok(scratch.as_slots(out))
}

// A side with each choice of the registers it reads, of those `known`, read as what they hold;
// none where they are too many to try.
fn readings<'a>(
    copy: &'a [Statement],
    known: &'a Known,
) -> impl Iterator<Item = Vec<Statement>> + 'a {
    struct Put<'k>(&'k [(u32, &'k Expression)], u32);
    impl MutVisitor for Put<'_> {
        fn visit_expression(&mut self, e: &mut Expression) {
            if let Expression::Value(Value::Binding(Binding::Register(r))) = e {
                let at = self.0.iter().position(|(k, _)| k == r);
                if let Some(at) = at.filter(|at| self.1 >> at & 1 == 1) {
                    *e = self.0[at].1.clone();
                    return;
                }
            }
            self.walk_expression(e);
        }
    }
    let mut regs = Regs::default();
    copy.iter().for_each(|s| regs.visit_statement(s));
    let read: Vec<(u32, &Expression)> = known
        .iter()
        .filter(|(r, _)| regs.read.contains(r) && !regs.defined.contains(r))
        .map(|(r, v)| (*r, v))
        .collect();
    let choices = if read.len() > 6 { 0 } else { 1 << read.len() };
    (1..choices).map(move |choice| {
        let mut out = copy.to_vec();
        let mut put = Put(&read, choice);
        out.iter_mut().for_each(|s| put.visit_statement(s));
        out
    })
}

// A side with `globalThis` read where it is used: it is loaded once there for every `finally`
// the side runs, and each of those has a load of its own.
fn globals_read(copy: &[Statement]) -> Vec<Statement> {
    struct Loads(BTreeMap<u32, bool>);
    impl<'b> Visitor<'b> for Loads {
        fn visit_statement(&mut self, s: &'b Statement) {
            if let Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(r)),
                value,
            } = s
            {
                let global = matches!(value, Expression::Value(Value::Global));
                let only = self.0.entry(*r).or_insert(true);
                *only &= global;
            }
            self.walk_statement(s);
        }
    }
    struct Put<'l>(&'l BTreeMap<u32, bool>);
    impl MutVisitor for Put<'_> {
        fn visit_expression(&mut self, e: &mut Expression) {
            if let Expression::Value(Value::Binding(Binding::Register(r))) = e {
                if self.0.get(r) == Some(&true) {
                    *e = Expression::Value(Value::Global);
                    return;
                }
            }
            self.walk_expression(e);
        }
    }
    let mut loads = Loads(BTreeMap::new());
    copy.iter().for_each(|s| loads.visit_statement(s));
    let mut out = copy.to_vec();
    out.iter_mut()
        .for_each(|s| Put(&loads.0).visit_statement(s));
    out
}

fn catches_in(list: &[Statement], f: &mut dyn FnMut(&[Statement])) {
    struct Catches<'f>(&'f mut dyn FnMut(&[Statement]));
    impl<'b> Visitor<'b> for Catches<'_> {
        fn visit_statement(&mut self, s: &'b Statement) {
            if let Statement::TryCatch { catch_body, .. } = s {
                (self.0)(catch_body);
            }
            self.walk_statement(s);
        }
    }
    let mut c = Catches(f);
    for s in list {
        c.visit_statement(s);
    }
}

// Whether a `.return` side runs finallys and nothing else, each one `one` knows:
// one after the other, or the inner ones in a `try` whose `finally` is the next
// (they can throw, and the outer one runs then too).
fn runs_finallys(
    copy: &[Statement],
    one: &dyn Fn(&[Statement]) -> bool,
    caught: &dyn Fn(&[Statement]) -> bool,
) -> bool {
    let mut ends = vec![false; copy.len() + 1];
    ends[0] = true;
    for j in 1..=copy.len() {
        ends[j] = (0..j).any(|i| ends[i] && one(&copy[i..j]))
            || ends[j - 1]
                && matches!(
                    &copy[j - 1],
                    Statement::TryCatch { try_body, catch_body, finally_body, .. }
                        if !try_body.is_empty()
                            && if catch_body.is_empty() {
                                one(finally_body)
                            } else {
                                finally_body.is_empty() && caught(catch_body)
                            }
                            && runs_finallys(try_body, one, caught)
                );
    }
    ends[copy.len()]
}

// The same for an awaited machine, whose `.return` sides are dead and say
// nothing: a catch that runs F and rethrows, with F again on the way out, is a
// `finally` if no way out of the `try` misses F.
pub fn fold_awaited(stmts: Vec<Statement>, body: BodyPrint) -> Vec<Statement> {
    fold_in(stmts, &mut Vec::new(), &mut Vec::new(), body, false)
}

// Whether some way out of a `try` body other than its end runs no copy of the
// finally first, so a `finally` there would run one the bytecode does not.
fn skips(try_body: &[Statement], want: &str, body: BodyPrint) -> bool {
    skips_any(try_body, want, body, false)
}

// With `jumps`, a `break` or `continue` out of the body may have a copy too.
fn skips_any(try_body: &[Statement], want: &str, body: BodyPrint, jumps: bool) -> bool {
    let mut rest = try_body.to_vec();
    let cut = strip_outs(&mut rest, want, body, jumps);
    // The `return`s of the copies themselves went with them.
    ways_out(try_body, jumps).1 || ways_out(&rest, jumps).0 != cut
}

// The `return`s in a `try` body (and with `jumps`, a `break` or `continue` of the loop
// around it), and whether it has another jump out.
fn ways_out(list: &[Statement], jumps: bool) -> (usize, bool) {
    // The third is how many of its loops the walk is in: what breaks off or goes on with
    // one of those stays in the body.
    struct Outs(usize, bool, usize, bool);
    impl<'b> Visitor<'b> for Outs {
        fn visit_statement(&mut self, s: &'b Statement) {
            match s {
                Statement::Return(_) => self.0 += 1,
                Statement::Break(None) | Statement::Continue(None) if self.2 > 0 => {}
                Statement::Break(None) | Statement::Continue(None) if self.3 => self.0 += 1,
                Statement::Break(_) | Statement::Continue(_) => self.1 = true,
                _ => {}
            }
            let inside = is_loop(s);
            self.2 += usize::from(inside);
            self.walk_statement(s);
            self.2 -= usize::from(inside);
        }
    }
    let mut outs = Outs(0, false, 0, jumps);
    for s in list {
        outs.visit_statement(s);
    }
    (outs.0, outs.1)
}

// `try { B } catch (e) { C } finally { F }` whose catch cannot throw: hermesc
// gives it no catch-and-rethrow, only the copies of F, after the `try` and at
// the end of C (before the `return` C ends in, or after the `try` too where C
// runs on). F, one `.return` side's copy, folds to a `finally` there, where B
// has no `return` of its own (that would run its own copy of F first) and C
// none but its last. Whether it folded.
fn fold_caught(list: &mut Vec<Statement>, code: &[Statement], want: &str, body: BodyPrint) -> bool {
    for s in list.iter_mut() {
        let mut done = false;
        crate::ir::map_nested_bodies_mut(s, |mut b| {
            if !done {
                done = fold_caught(&mut b, code, want, body);
            }
            b
        });
        if done {
            return true;
        }
    }
    let matches = |run: &[Statement]| is_copy(run, want, body);
    let reads_after = |run: &[Statement], rest: &[Statement]| {
        let mut defined = Regs::default();
        for s in run {
            defined.visit_statement(s);
        }
        let mut later = Regs::default();
        for s in rest {
            later.visit_statement(s);
        }
        !defined.defined.is_disjoint(&later.read)
    };
    for i in 0..list.len() {
        let Statement::TryCatch {
            try_body,
            catch_param: Some(_),
            catch_body,
            finally_body,
        } = &list[i]
        else {
            continue;
        };
        // A catch that throws or suspends has its own copy to rethrow from; a
        // `finally` beside it would run F twice.
        if !finally_body.is_empty()
            || returns(try_body)
            || throws_or_yields(catch_body)
            || jumps_past(try_body)
        {
            continue;
        }
        let ends = matches!(catch_body.last(), Some(Statement::Return(_)));
        let tail = &catch_body[..catch_body.len() - usize::from(ends)];
        if returns(tail) {
            continue;
        }
        // The copy at the end of the catch, unless the catch runs on.
        let in_catch = if ends {
            match (0..tail.len()).rev().find(|&k| matches(&tail[k..])) {
                Some(k) if !reads_after(&tail[k..], &catch_body[tail.len()..]) => Some(k),
                _ => continue,
            }
        } else {
            None
        };
        // The copy after the `try`, unless neither B nor C runs on past it.
        let rest = &list[i + 1..];
        let falls = !matches!(try_body.last(), Some(Statement::Throw(_))) || !ends;
        let copy = |rest: &[Statement]| {
            (1..=rest.len())
                .find(|&n| matches(&rest[..n]))
                .filter(|&n| !reads_after(&rest[..n], &rest[n..]))
        };
        if falls {
            let past = match copy(rest) {
                Some(n) => rest[n..].to_vec(),
                // Several ways out of B, each with a copy of its own.
                None => match one_copy_first(rest, &matches) {
                    Some(one) => match copy(&one) {
                        Some(n) => one[n..].to_vec(),
                        None => continue,
                    },
                    None => continue,
                },
            };
            list.truncate(i + 1);
            list.extend(past);
        }
        if let Statement::TryCatch {
            catch_body,
            finally_body,
            ..
        } = &mut list[i]
        {
            if let Some(k) = in_catch {
                let end = catch_body.len() - 1;
                catch_body.drain(k..end);
            }
            *finally_body = code.to_vec();
        }
        return true;
    }
    false
}

// A `return`, or a `break` or `continue` out of it, inside a `try` with a `finally` runs it
// first: hermesc puts a copy of F before each one, which the `finally` now stands for. Cuts each such copy,
// nested bodies too, where the `return` reads nothing it defines.
// How many it cut.
fn strip_returns(list: &mut Vec<Statement>, want: &str, body: BodyPrint) -> usize {
    strip_outs(list, want, body, true)
}

// With `jumps`, those before a `break` or `continue` out of the list too.
fn strip_outs(list: &mut Vec<Statement>, want: &str, body: BodyPrint, jumps: bool) -> usize {
    let mut cut = 0;
    for s in list.iter_mut() {
        let jumps = jumps && !is_loop(s);
        crate::ir::map_nested_bodies_mut(s, |mut b| {
            cut += strip_outs(&mut b, want, body, jumps);
            b
        });
    }
    let mut j = list.len();
    while j > 0 {
        j -= 1;
        let out = match list[j] {
            Statement::Return(_) => true,
            Statement::Break(None) | Statement::Continue(None) => jumps,
            _ => false,
        };
        if !out {
            continue;
        }
        if let Some(at) = cut_before(list, j, want, body) {
            j = at;
            cut += 1;
        }
    }
    cut
}

// Cuts the copy right before the way out at `j`, where that reads nothing it defines: where
// the way out is then.
fn cut_before(list: &mut Vec<Statement>, j: usize, want: &str, body: BodyPrint) -> Option<usize> {
    // hermesc sinks the making of the value (`return []`) past the copy. A few statements
    // at most: each is another place the copy may end.
    let made = list[..j]
        .iter()
        .rev()
        .take(8)
        .take_while(|s| makes_literal(s))
        .count();
    let (k, end) = (j - made..=j).rev().find_map(|end| {
        let k = (0..end)
            .rev()
            .find(|&k| is_copy(&list[k..end], want, body))?;
        Some((k, end))
    })?;
    let mut defined = Regs::default();
    list[k..end].iter().for_each(|s| defined.visit_statement(s));
    let mut later = Regs::default();
    list[end..=j].iter().for_each(|s| later.visit_statement(s));
    if !defined.defined.is_disjoint(&later.read) {
        return None;
    }
    list.drain(k..end);
    Some(k + (j - end))
}

// A `return` out of several `finally`s runs a copy of each, the innermost first. They fold from
// the inside, and then only the outermost one's copy is right before the `return`; here the
// others go, all of them or none. `around` has the `finally`s around the list, outermost first.
fn strip_chains(list: &mut Vec<Statement>, around: &mut Vec<String>, body: BodyPrint) {
    for s in list.iter_mut() {
        match s {
            Statement::TryCatch {
                try_body,
                catch_body,
                finally_body,
                ..
            } if !finally_body.is_empty() => {
                around.push(canon(&essential(finally_body), body));
                strip_chains(try_body, around, body);
                strip_chains(catch_body, around, body);
                around.pop();
                strip_chains(finally_body, around, body);
            }
            _ => crate::ir::map_nested_bodies_mut(s, |mut b| {
                strip_chains(&mut b, around, body);
                b
            }),
        }
    }
    // One like the outermost may have gone in its place.
    let Some((outermost, inner)) = around.split_first() else {
        return;
    };
    if inner.is_empty() || inner.contains(outermost) {
        return;
    }
    let mut j = list.len();
    while j > 0 {
        j -= 1;
        if !matches!(list[j], Statement::Return(_)) {
            continue;
        }
        let mut without = list.clone();
        let cut = inner
            .iter()
            .try_fold(j, |at, want| cut_before(&mut without, at, want, body));
        if let Some(at) = cut {
            *list = without;
            j = at;
        }
    }
}

// Whether a statement only makes a value out of constants and registers: the same before a
// `finally` as after it.
fn makes_literal(s: &Statement) -> bool {
    fn literal(e: &Expression) -> bool {
        match e {
            Expression::Value(v) => matches!(
                v,
                Value::Constant(_) | Value::Global | Value::Binding(Binding::Register(_))
            ),
            Expression::Object { properties } => properties
                .iter()
                .all(|p| !matches!(p.key, PropertyKey::Computed(_)) && literal(&p.value)),
            Expression::Array { elements } => elements.iter().flatten().all(literal),
            _ => false,
        }
    }
    matches!(s, Statement::Assign {
        target: AssignTarget::Binding(Binding::Register(_)),
        value,
    } if literal(value))
}

fn is_loop(s: &Statement) -> bool {
    matches!(
        s,
        Statement::While { .. }
            | Statement::DoWhile { .. }
            | Statement::For { .. }
            | Statement::ForOf { .. }
            | Statement::ForIn { .. }
    )
}

// Whether no way runs past the end of the list: each ends in a `return`, a `throw` or a jump.
fn never_ends(list: &[Statement]) -> bool {
    match list.last() {
        Some(
            Statement::Return(_)
            | Statement::Throw(_)
            | Statement::Break(None)
            | Statement::Continue(None),
        ) => true,
        Some(Statement::If {
            then_body,
            else_body,
            ..
        }) => never_ends(then_body) && never_ends(else_body),
        Some(Statement::TryCatch {
            try_body,
            catch_body,
            finally_body,
            ..
        }) => {
            never_ends(try_body)
                && (finally_body.is_empty() || catch_body.is_empty())
                && (catch_body.is_empty() || never_ends(catch_body))
        }
        _ => false,
    }
}

// Whether a `return` is anywhere in the list, nested bodies too.
fn returns(list: &[Statement]) -> bool {
    any_return(list, &|_| true)
}

// In a `.return` side's copy: whether some way in it ends the side with the value sent
// in (`return;`), or with one of the `finally`'s own.
fn returns_sent(list: &[Statement]) -> bool {
    any_return(list, &|v| v.is_none())
}

fn returns_own(list: &[Statement]) -> bool {
    any_return(list, &|v| v.is_some())
}

fn any_return(list: &[Statement], which: &dyn Fn(&Option<Expression>) -> bool) -> bool {
    list.iter().any(|s| {
        let mut found = matches!(s, Statement::Return(v) if which(v));
        let mut s = s.clone();
        crate::ir::map_nested_bodies_mut(&mut s, |b| {
            found |= any_return(&b, which);
            b
        });
        found
    })
}

// A side's end: the one `return;` of the value sent in, taken off, or a `return` of the
// finally's own, which stays. False for anything else.
pub(crate) fn end_of_side(out: &mut Vec<Statement>) -> bool {
    if returns_own(out) {
        *out = returns_first(std::mem::take(out));
    }
    match out.last() {
        Some(Statement::Return(None)) => {
            out.pop();
            true
        }
        Some(Statement::Return(Some(_))) => true,
        _ => false,
    }
}

// An `if` with a side that returns a value, and code on the other: the `return` first,
// the rest after it. The copies of a `finally` that returns print either way.
fn returns_first(list: Vec<Statement>) -> Vec<Statement> {
    let own = |b: &[Statement]| matches!(b.last(), Some(Statement::Return(Some(_))));
    let mut out = Vec::new();
    for mut s in list {
        crate::ir::map_nested_bodies_mut(&mut s, returns_first);
        match s {
            Statement::If {
                condition,
                then_body,
                else_body,
            } if own(&then_body) && !else_body.is_empty() => {
                out.push(Statement::If {
                    condition,
                    then_body,
                    else_body: Vec::new(),
                });
                out.extend(else_body);
            }
            Statement::If {
                condition,
                then_body,
                else_body,
            } if own(&else_body) => {
                out.push(Statement::If {
                    condition: Expression::unary(UnaryOp::Not, condition),
                    then_body: else_body,
                    else_body: Vec::new(),
                });
                out.extend(then_body);
            }
            s => out.push(s),
        }
    }
    out
}

// `try { B } finally { F; return x }`: hermesc gives it a catch that rethrows nothing, and
// `F; return x` there, on the way out of B, before each `return` in B (whose own value is
// dropped) and on each `.return` side. Folds the outermost `try` whose catch is that
// (`want`), where every way out of B runs it. `sides` is how many `.return` sides end in
// it: a `try` with more `yield`s than that has a catch of the source's which reads the same.
fn fold_returning(
    list: &mut Vec<Statement>,
    code: &[Statement],
    want: &str,
    sides: usize,
    body: BodyPrint,
) -> bool {
    let is_copy = |run: &[Statement]| is_copy(run, want, body);
    // Each `F; return x` in the list made a bare `return;`.
    fn bare(list: &mut Vec<Statement>, is_copy: &dyn Fn(&[Statement]) -> bool) {
        let mut j = list.len();
        while j > 0 {
            j -= 1;
            if !matches!(list[j], Statement::Return(Some(_))) {
                continue;
            }
            if let Some(k) = (0..=j).rev().find(|&k| is_copy(&list[k..=j])) {
                list.splice(k..=j, [Statement::Return(None)]);
                j = k;
            }
        }
        for s in list.iter_mut() {
            crate::ir::map_nested_bodies_mut(s, |mut b| {
                bare(&mut b, is_copy);
                b
            });
        }
    }
    for i in 0..list.len() {
        let mut folded = None;
        if let Statement::TryCatch {
            try_body,
            catch_param: Some(_),
            catch_body,
            finally_body,
        } = &list[i]
        {
            if finally_body.is_empty()
                && is_copy(catch_body)
                && count_yields(try_body) <= sides
                && !returns_sent(try_body)
            {
                let rest = &list[i + 1..];
                let after = (1..=rest.len()).find(|&n| is_copy(&rest[..n]));
                let mut tried = try_body.clone();
                bare(&mut tried, &is_copy);
                let left = never_ends(&tried);
                if (left || after.is_some()) && !returns_own(&tried) && !ways_out(&tried, false).1 {
                    drop_end(&mut tried);
                    folded = Some((tried, after.filter(|_| !left).unwrap_or(0)));
                }
            }
        }
        if let Some((tried, n)) = folded {
            list.drain(i + 1..i + 1 + n);
            list[i] = Statement::TryCatch {
                try_body: tried,
                catch_param: None,
                catch_body: Vec::new(),
                finally_body: code.to_vec(),
            };
            return true;
        }
        let mut done = false;
        crate::ir::map_nested_bodies_mut(&mut list[i], |mut b| {
            done = done || fold_returning(&mut b, code, want, sides, body);
            b
        });
        if done {
            return true;
        }
    }
    false
}

// A `.return` side inside a `for...of` closes the loop's iterator: hermesc's
// `for...of` lowering, not a `finally` of the source, so there is nothing to
// fold. The side is accounted for when all it runs is `it.return()` on
// iterators the body steps with `it.next()`; the loop the body prints closes
// them the same way once it reads as a `for...of`.
fn closes_iterators(copy: &[Statement], body: &[Statement]) -> bool {
    let closed: Option<Vec<&Expression>> = copy
        .iter()
        .map(|s| match s {
            Statement::Expr(Expression::Call { callee, arguments }) if arguments.is_empty() => {
                match callee.as_ref() {
                    Expression::Member {
                        object,
                        property: PropertyKey::Ident(p),
                        optional: false,
                    } if p.as_str() == "return" => Some(object.as_ref()),
                    _ => None,
                }
            }
            _ => None,
        })
        .collect();
    struct Steps<'e> {
        of: &'e Expression,
        found: bool,
    }
    impl<'b> Visitor<'b> for Steps<'_> {
        fn visit_expression(&mut self, e: &'b Expression) {
            if let Expression::Call { callee, .. } = e {
                if let Expression::Member {
                    object,
                    property: PropertyKey::Ident(p),
                    ..
                } = callee.as_ref()
                {
                    self.found |= p.as_str() == "next" && object.as_ref() == self.of;
                }
            }
            self.walk_expression(e);
        }
    }
    let stepped = |of: &Expression| {
        let mut steps = Steps { of, found: false };
        for s in body {
            steps.visit_statement(s);
        }
        steps.found
    };
    // The loop's header loads the iterator from its slot (v98, v99), and an early
    // `return` closes that copy.
    struct Loaded<'e>(&'e Expression, Vec<Expression>);
    impl<'b> Visitor<'b> for Loaded<'_> {
        fn visit_statement(&mut self, s: &'b Statement) {
            if let Statement::Assign {
                target: AssignTarget::Binding(b @ Binding::Register(_)),
                value: value @ Expression::Value(Value::Binding(_)),
            } = s
            {
                if matches!(self.0, Expression::Value(Value::Binding(of)) if of == b) {
                    self.1.push(value.clone());
                }
            }
            self.walk_statement(s);
        }
    }
    let loaded = |of: &Expression| {
        let mut loads = Loaded(of, Vec::new());
        for s in body {
            loads.visit_statement(s);
        }
        !loads.1.is_empty() && loads.1.iter().all(stepped)
    };
    closed.is_some_and(|closed| {
        !closed.is_empty() && closed.into_iter().all(|of| stepped(of) || loaded(of))
    })
}

// --- the census: this reading against the lifter's (G1's exit) ---

static VERDICTS: Mutex<BTreeMap<u32, String>> = Mutex::new(BTreeMap::new());

fn count_yields(stmts: &[Statement]) -> usize {
    struct Count(usize);
    impl<'b> Visitor<'b> for Count {
        fn visit_expression(&mut self, e: &'b Expression) {
            if matches!(e, Expression::Yield { .. }) {
                self.0 += 1;
            }
            self.walk_expression(e);
        }
    }
    let mut c = Count(0);
    for s in stmts {
        c.visit_statement(s);
    }
    c.0
}

// One machine's verdict, by function; `generate_ir` runs more than once per
// function, and the last reading stands.
pub fn record(function: u32, reading: &Result<Machine, &'static str>, stmts: &[Statement]) {
    if !super::is_generator_state_machine_v98(stmts) && reading.is_err() {
        return;
    }
    let lift = super::lift_generator_v98(stmts);
    let verdict = match (reading, &lift) {
        (Ok(m), Ok(l)) if count_yields(l) == m.suspends.len() => "agree".to_string(),
        (Ok(m), Ok(l)) => {
            log::trace!(
                target: "genlift",
                "F{function}: lifter {} yields, CFG {} suspends",
                count_yields(l),
                m.suspends.len()
            );
            "lifted, suspends differ".to_string()
        }
        (Ok(_), Err(_)) => "read, lifter refuses".to_string(),
        (Err(why), Ok(_)) => format!("lifted, unread: {why}"),
        (Err(why), Err(_)) => format!("neither: {why}"),
    };
    if let Ok(mut v) = VERDICTS.lock() {
        v.insert(function, verdict);
    }
}

pub fn report() {
    let Ok(v) = VERDICTS.lock() else { return };
    if v.is_empty() {
        return;
    }
    let mut counts: BTreeMap<&str, u32> = BTreeMap::new();
    for (f, s) in v.iter() {
        *counts.entry(s.as_str()).or_default() += 1;
        log::trace!(target: "genlift", "F{f}: CFG reading: {s}");
    }
    log::debug!(target: "genlift", "CFG reading: {counts:?}");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(name: &str) -> Statement {
        Statement::Expr(Expression::Call {
            callee: Box::new(Expression::Member {
                object: Box::new(Expression::Value(Value::Global)),
                property: PropertyKey::Ident(name.into()),
                optional: false,
            }),
            arguments: vec![],
        })
    }

    fn lowered(on_catch: &str, on_exit: &str) -> Vec<Statement> {
        vec![
            Statement::TryCatch {
                try_body: vec![call("body")],
                catch_param: Some("r7".into()),
                catch_body: vec![
                    call(on_catch),
                    Statement::Throw(Expression::Value(Value::Binding(Binding::Register(7)))),
                ],
                finally_body: vec![],
            },
            call(on_exit),
            call("after"),
        ]
    }

    #[test]
    fn a_catch_and_rethrow_folds_to_a_finally() {
        let out = fold_finally(lowered("f", "f"), &[vec![call("f")]], &|_| None).unwrap();
        assert_eq!(out.len(), 2);
        let Statement::TryCatch {
            catch_param,
            catch_body,
            finally_body,
            ..
        } = &out[0]
        else {
            panic!("no try");
        };
        assert!(catch_param.is_none() && catch_body.is_empty());
        assert_eq!(finally_body.len(), 1);
    }

    // Two ways out that each run the finally: one copy, before the test of which.
    #[test]
    fn a_copy_on_each_flagged_way_out_folds_to_one_finally() {
        let flagged = |second: &str| {
            let mut list = lowered("f", "f");
            list[1] = Statement::If {
                condition: Expression::Value(Value::Binding(Binding::Register(3))),
                then_body: vec![call("f"), call("a")],
                else_body: vec![call(second), call("b")],
            };
            list
        };
        let out = fold_finally(flagged("f"), &[vec![call("f")]], &|_| None).unwrap();
        assert_eq!(out.len(), 3, "{out:?}");
        assert!(
            matches!(&out[0], Statement::TryCatch { finally_body, .. } if finally_body.len() == 1)
        );
        let Statement::If {
            then_body,
            else_body,
            ..
        } = &out[1]
        else {
            panic!("{out:?}");
        };
        assert_eq!((then_body, else_body), (&vec![call("a")], &vec![call("b")]));
        assert!(fold_finally(flagged("g"), &[vec![call("f")]], &|_| None).is_err());
    }

    // The `.return` sides are gone once lifted. If one ran something the `finally`
    // does not, `.return()` would change meaning, so the machine stays raw.
    #[test]
    fn a_return_side_running_something_else_refuses() {
        assert!(fold_finally(lowered("f", "f"), &[vec![call("g")]], &|_| None).is_err());
    }

    // `if (c) throw` prints with what follows as its `else` in one copy and after
    // it in the other.
    #[test]
    fn copies_of_a_finally_that_throws_fold() {
        let reg = |r| Expression::Value(Value::Binding(Binding::Register(r)));
        let test = |rest: Vec<Statement>, negated: bool| {
            let throw = vec![Statement::Throw(reg(4))];
            let (condition, then_body, else_body) = if negated {
                (
                    Expression::unary(crate::ir::UnaryOp::Not, reg(3)),
                    rest,
                    throw,
                )
            } else {
                (reg(3), throw, rest)
            };
            Statement::If {
                condition,
                then_body,
                else_body,
            }
        };
        let mut list = lowered("f", "f");
        let Statement::TryCatch { catch_body, .. } = &mut list[0] else {
            panic!("no try");
        };
        *catch_body = vec![test(vec![Statement::Throw(reg(7))], false)];
        list.truncate(1);
        list.push(test(vec![call("after")], true));
        let out = fold_finally(list, &[vec![test(vec![], false)]], &|_| None).unwrap();
        assert_eq!(out.len(), 2, "{out:?}");
        assert!(
            matches!(&out[0], Statement::TryCatch { finally_body, .. } if finally_body == &vec![test(vec![], false)]),
            "{out:?}"
        );
        assert_eq!(out[1], call("after"));
    }

    // The slot a copy keeps a half-built array's length in is its own; one read
    // past the copy is a variable, and the copies differ.
    #[test]
    fn a_scratch_slot_differs_between_copies() {
        let slot = |n| Binding::ClosureVar {
            level: 1,
            slot: n,
            scope: Default::default(),
        };
        let of = |n| Expression::Value(Value::Binding(slot(n)));
        let store = |n, value| Statement::Assign {
            target: AssignTarget::Binding(slot(n)),
            value,
        };
        let copy = |n| {
            vec![
                store(
                    n,
                    Expression::Call {
                        callee: Box::new(Expression::Value(Value::Global)),
                        arguments: vec![],
                    },
                ),
                Statement::Expr(Expression::Call {
                    callee: Box::new(Expression::Value(Value::Global)),
                    arguments: vec![of(n)],
                }),
            ]
        };
        let tree = |after: Statement| {
            let reg = Expression::Value(Value::Binding(Binding::Register(7)));
            let mut catch_body = vec![store(9, reg.clone())];
            catch_body.extend(copy(2));
            catch_body.push(Statement::Throw(reg));
            let mut list = vec![Statement::TryCatch {
                try_body: vec![call("body")],
                catch_param: Some("r7".into()),
                catch_body,
                finally_body: vec![],
            }];
            list.extend(copy(3));
            list.push(after);
            list
        };
        let out = fold_finally(tree(call("after")), &[copy(4)], &|_| None).unwrap();
        assert_eq!(out.len(), 2, "{out:?}");
        assert!(
            matches!(&out[0], Statement::TryCatch { finally_body, .. } if finally_body == &copy(2)),
            "{out:?}"
        );
        let read = Statement::Return(Some(of(3)));
        assert!(fold_finally(tree(read), &[copy(4)], &|_| None).is_err());
    }

    #[test]
    fn a_different_copy_after_the_try_refuses() {
        assert!(fold_finally(lowered("f", "g"), &[vec![call("f")]], &|_| None).is_err());
    }

    fn makes(id: u32, env: u32) -> Vec<Statement> {
        vec![Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(7 + id)),
            value: Expression::Function {
                id: crate::ir::FunctionId(id),
                name: None,
                is_arrow: true,
                is_async: false,
                is_generator: false,
                env: Some(env),
            },
        }]
    }

    #[test]
    fn copies_of_a_finally_agree_on_closures_only_with_one_body() {
        let same = |_: u32| Some(42);
        assert_eq!(canon(&makes(1, 2), &same), canon(&makes(2, 130), &same));
        let own = |f: u32| Some(u64::from(f));
        assert_ne!(canon(&makes(1, 2), &own), canon(&makes(2, 2), &own));
        assert_ne!(
            canon(&makes(1, 2), &|_| None),
            canon(&makes(2, 2), &|_| None)
        );
    }

    fn slot(n: u32) -> Expression {
        Expression::Value(Value::Binding(Binding::ClosureVar {
            level: 1,
            slot: n,
            scope: Default::default(),
        }))
    }
    fn int(n: i32) -> Expression {
        Expression::constant(Constant::Integer(n))
    }
    fn param(n: u32) -> Expression {
        Expression::Value(Value::Parameter(n))
    }
    fn store(n: u32, k: i32) -> Statement {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::ClosureVar {
                level: 1,
                slot: n,
                scope: Default::default(),
            }),
            value: int(k),
        }
    }
    fn result(v: Expression, done: bool) -> Terminator {
        Terminator::Return(Some(Expression::Object {
            properties: vec![
                crate::ir::ObjectProperty {
                    key: PropertyKey::Ident("value".into()),
                    value: v,
                },
                crate::ir::ObjectProperty {
                    key: PropertyKey::Ident("done".into()),
                    value: Expression::constant(Constant::Bool(done)),
                },
            ],
        }))
    }
    fn branch(l: Expression, k: i32, t: BlockId, f: BlockId) -> Terminator {
        Terminator::Branch {
            condition: Expression::binary(BinaryOp::StrictEq, l, int(k)),
            true_target: t,
            false_target: f,
        }
    }

    // A protocol at a fresh block, running on to `run`.
    fn protocol(c: &mut CFG, run: BlockId) -> BlockId {
        let (a, b, th, re) = (
            c.create_block(),
            c.create_block(),
            c.create_block(),
            c.create_block(),
        );
        c.get_mut(th).unwrap().terminator = Terminator::Throw(param(RESUME));
        c.get_mut(re).unwrap().terminator = result(param(RESUME), true);
        c.get_mut(a).unwrap().terminator = branch(param(ACTION), 1, th, b);
        c.get_mut(b).unwrap().terminator = branch(param(ACTION), 2, re, run);
        a
    }

    // `function* () { if (slot 5) yield 1; else yield 2; return 3 }`, with label
    // 2 the chain's default.
    fn machine() -> (CFG, BlockId) {
        let mut c = CFG::new();
        let (run, test2) = (c.create_block(), c.create_block());
        let (start, y1, y2, finish) = (
            c.create_block(),
            c.create_block(),
            c.create_block(),
            c.create_block(),
        );
        let (guard3, done, busy) = (c.create_block(), c.create_block(), c.create_block());
        let (p0, p1, p2) = (
            protocol(&mut c, start),
            protocol(&mut c, finish),
            protocol(&mut c, finish),
        );
        let entry = c.entry;
        c.get_mut(entry).unwrap().terminator = branch(slot(1), 2, busy, guard3);
        c.get_mut(busy).unwrap().terminator = Terminator::Throw(int(0));
        c.get_mut(guard3).unwrap().terminator = branch(slot(1), 3, done, run);
        c.get_mut(done).unwrap().terminator = result(param(RESUME), true);
        let b = c.get_mut(run).unwrap();
        b.statements.push(store(1, 2));
        b.terminator = branch(slot(2), 0, p0, test2);
        c.get_mut(test2).unwrap().terminator = branch(slot(2), 1, p1, p2);
        c.get_mut(start).unwrap().terminator = Terminator::Branch {
            condition: slot(5),
            true_target: y1,
            false_target: y2,
        };
        for (y, k, v) in [(y1, 1, 1), (y2, 2, 2)] {
            let b = c.get_mut(y).unwrap();
            b.statements.push(store(2, k));
            b.statements.push(store(1, 1));
            b.terminator = result(int(v), false);
        }
        let b = c.get_mut(finish).unwrap();
        b.statements.push(store(1, 3));
        b.terminator = result(int(3), true);
        (c, finish)
    }

    #[test]
    fn reads_a_machine_with_suspends_under_a_branch() {
        let (c, _) = machine();
        let m = read(&c, false).unwrap();
        assert_eq!(m.suspends.len(), 2);
        assert_eq!(m.completes.len(), 1);
        assert_eq!(m.resumes.len(), 3, "the chain's default is label 2");
    }

    #[test]
    fn a_body_reading_the_action_is_refused() {
        let (mut c, finish) = machine();
        c.get_mut(finish)
            .unwrap()
            .statements
            .push(Statement::Expr(param(ACTION)));
        assert_eq!(read(&c, false).unwrap_err(), "the body reads the action");
    }

    #[test]
    fn a_rewritten_machine_has_yields_and_no_machine_left() {
        let (mut c, _) = machine();
        let m = read(&c, false).unwrap();
        rewrite(&mut c, &m, Shape::default()).unwrap();
        let text = format!("{:?}", c.blocks().collect::<Vec<_>>());
        assert_eq!(text.matches("Yield").count(), 2, "{text}");
        assert!(!text.contains("done"), "{text}");
        assert!(!text.contains("Parameter"), "{text}");
        assert!(!text.contains("slot: 1,"), "status left: {text}");
        assert!(!text.contains("slot: 2,"), "label left: {text}");
        assert!(text.contains("slot: 5,"), "{text}");
    }

    // `function* () { return 3 }` or `async () => 3`: one state, so no label
    // test. With `protocol`, the default arm runs the resume protocol first;
    // without (an `async` function's, from some hermesc builds), the body
    // starts at the dispatch.
    fn single(protocol_in_front: bool) -> CFG {
        let mut c = CFG::new();
        let (run, finish, guard3, done, busy) = (
            c.create_block(),
            c.create_block(),
            c.create_block(),
            c.create_block(),
            c.create_block(),
        );
        let entry = c.entry;
        c.get_mut(entry).unwrap().terminator = branch(slot(1), 2, busy, guard3);
        c.get_mut(busy).unwrap().terminator = Terminator::Throw(int(0));
        c.get_mut(guard3).unwrap().terminator = branch(slot(1), 3, done, run);
        c.get_mut(done).unwrap().terminator = result(param(RESUME), true);
        let b = c.get_mut(finish).unwrap();
        b.statements.push(call("work"));
        b.statements.push(store(1, 3));
        b.terminator = result(int(3), true);
        // The running store sits in the block of the first test after the
        // guard, as hermesc lays it out.
        let first = if protocol_in_front {
            protocol(&mut c, finish)
        } else {
            let b = c.get_mut(run).unwrap();
            b.statements.push(call("work"));
            b.statements.push(store(1, 3));
            b.terminator = result(int(3), true);
            run
        };
        c.get_mut(first).unwrap().statements.insert(0, store(1, 2));
        if protocol_in_front {
            c.get_mut(guard3).unwrap().terminator = branch(slot(1), 3, done, first);
        }
        c
    }

    #[test]
    fn a_machine_with_one_state_lifts() {
        for with_protocol in [true, false] {
            let mut c = single(with_protocol);
            let m = read(&c, false).unwrap_or_else(|e| panic!("protocol {with_protocol}: {e}"));
            assert!(m.suspends.is_empty());
            assert_eq!(m.resumes.len(), 1);
            rewrite(&mut c, &m, Shape::default()).unwrap();
            let text = format!("{:?}", c.blocks().collect::<Vec<_>>());
            assert!(text.contains("work"), "{text}");
            assert!(!text.contains("Parameter"), "{text}");
            assert!(!text.contains("slot: 1,"), "status left: {text}");
        }
    }

    // Label 0 with no protocol in front: the body starts at its entry.
    #[test]
    fn a_first_label_with_no_protocol_is_read() {
        let (mut c, _) = machine();
        // Label 0's entry: the protocol's first test, made to run on at once.
        let run = c
            .blocks()
            .find(|b| {
                b.statements
                    .iter()
                    .any(|s| matches!(s, Statement::Assign { value, .. } if *value == int(2)))
                    && matches!(b.terminator, Terminator::Branch { .. })
            })
            .unwrap()
            .id;
        let Terminator::Branch {
            true_target: p0, ..
        } = c.get(run).unwrap().terminator.clone()
        else {
            panic!()
        };
        let Terminator::Branch {
            false_target: b, ..
        } = c.get(p0).unwrap().terminator.clone()
        else {
            panic!()
        };
        let Terminator::Branch {
            false_target: start,
            ..
        } = c.get(b).unwrap().terminator.clone()
        else {
            panic!()
        };
        if let Terminator::Branch { true_target, .. } = &mut c.get_mut(run).unwrap().terminator {
            *true_target = start;
        }
        let m = read(&c, false).unwrap();
        assert_eq!(m.resumes.get(&0), Some(&start));
        assert_eq!(m.suspends.len(), 2);
    }

    #[test]
    fn an_ordinary_function_is_no_machine() {
        let mut c = CFG::new();
        let entry = c.entry;
        c.get_mut(entry).unwrap().terminator = Terminator::Return(None);
        assert!(read(&c, false).is_err());
    }
}
