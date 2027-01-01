// Reconstruct array destructuring from the Hermes iterator protocol.
//
// `var [a, b, c] = src` (and holes like `[p, , q]`) compile to:
//   iter = src[Symbol.iterator]()        (IteratorBegin)
//   v0 = iter.next()                      (IteratorNext)
//   done = iter === undefined
//   a = undefined; if (done) {} else { a = v0 }
//   ... per element, the next/assign nested under the done guard ...
//   if (!done) { iter.return() }          (IteratorClose)
//
// We match the whole block and emit `[a, b, c] = src`. Each element's value is
// threaded through registers (often a single shared "current value" register);
// the destructuring target is whichever register holds that value AND is read
// AFTER the block (the real binding). An element whose value never reaches such a
// register is a hole (`,`).

use crate::ir::{AssignTarget, Binding, Expression, PropertyKey, Statement, Value, Visitor};
use std::collections::{HashMap, HashSet};

use super::paths::Reads;

pub fn detect_iterator_destructuring(stmts: Vec<Statement>) -> Vec<Statement> {
    let mut reads = Reads::of(&stmts);
    detect_in(stmts, &mut reads)
}

// The patterns of the opcodes' protocol, the last first: one inside another begins after
// it, and is one statement of it by the time the outer one is read.
fn detect_paths(stmts: &mut Vec<Statement>, reads: &mut Reads) {
    for i in (0..stmts.len()).rev() {
        let Some((iter_reg, src)) = iterator_begin(&stmts[i]) else {
            continue;
        };
        match super::paths::read(&stmts[i..], iter_reg, &src, reads) {
            Ok((taken, pattern)) => {
                reads.replaced(&stmts[i..i + taken], &pattern);
                stmts.splice(i..i + taken, pattern);
            }
            Err(why) => log::trace!(target: "array_pattern", "r{iter_reg}: {why}"),
        }
    }
}

fn detect_in(stmts: Vec<Statement>, reads: &mut Reads) -> Vec<Statement> {
    let mut stmts = recurse(stmts, reads);
    detect_paths(&mut stmts, reads);

    // Register -> defining expression for this level (used to resolve the legacy
    // `iter = src[Symbol.iterator].call(src)` / `next = iter.next` chains).
    let mut defs: HashMap<u32, &Expression> = HashMap::new();
    for s in &stmts {
        if let Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(r)),
            value,
        } = s
        {
            defs.insert(*r, value);
        }
    }
    // Legacy protocol (HBC < 74): `.call` forms with {value,done} results.
    // The legacy protocol only: this reader follows no paths, and lost a default.
    let begins: Vec<(usize, (u32, Expression, u32))> = (stmts.iter().enumerate())
        .filter(|(_, s)| iterator_begin(s).is_none())
        .filter_map(|(i, s)| Some((i, legacy_iterator_begin(s, &defs)?)))
        .collect();
    if begins.is_empty() {
        return stmts;
    }
    let mut begins: HashMap<usize, (u32, Expression, u32)> = begins.into_iter().collect();

    let mut result: Vec<Statement> = Vec::new();
    let mut i = 0;
    while i < stmts.len() {
        if let Some((iter_reg, src, next_reg)) = begins.remove(&i) {
            let next_reg = Some(next_reg);
            if let Some(close) = find_close(&stmts, i + 1, iter_reg) {
                let used_after = registers_used_in(&stmts[close + 1..]);
                let (elements, stores_after) =
                    collect_elements(&stmts[i + 1..=close], iter_reg, next_reg, &used_after)
                        .unwrap_or_default();
                // Reconstruct only when every element is bound to a distinct
                // target (holes excluded). Otherwise leave the iterator form.
                let bound: Vec<String> = elements
                    .iter()
                    .flatten()
                    .map(|t| format!("{t:?}"))
                    .collect();
                let unique: HashSet<&String> = bound.iter().collect();
                let all_resolved = !elements.is_empty()
                    && unique.len() == bound.len()
                    && elements.iter().any(|e| e.is_some());
                if all_resolved {
                    // Legacy begin is preceded by the `Symbol.iterator` access
                    // chain (`c = Symbol; c = Symbol.iterator; c = src[c]`) on the
                    // (reused) callee register. Those defs are now dead but survive
                    // dead-elim because the register is reused later, so drop the
                    // trailing access-chain assignments here.
                    if next_reg.is_some() {
                        if let Some(c) = begin_callee_reg(&stmts[i]) {
                            while matches!(
                                result.last(),
                                Some(Statement::Assign {
                                    target: AssignTarget::Binding(Binding::Register(r)),
                                    value: Expression::Member { .. },
                                }) if *r == c
                            ) {
                                result.pop();
                            }
                        }
                    }
                    let targets: Vec<Option<(AssignTarget, Option<Expression>)>> =
                        elements.into_iter().map(|e| e.map(|t| (t, None))).collect();
                    result.push(Statement::Assign {
                        target: AssignTarget::DestructuringArray(targets),
                        value: src,
                    });
                    result.extend(stores_after);
                    i = close + 1;
                    continue;
                }
            }
        }
        result.push(stmts[i].clone());
        i += 1;
    }
    result
}

fn recurse(stmts: Vec<Statement>, reads: &mut Reads) -> Vec<Statement> {
    stmts
        .into_iter()
        .map(|stmt| match stmt {
            Statement::If {
                condition,
                then_body,
                else_body,
            } => Statement::If {
                condition,
                then_body: detect_in(then_body, reads),
                else_body: detect_in(else_body, reads),
            },
            Statement::While { condition, body } => Statement::While {
                condition,
                body: detect_in(body, reads),
            },
            Statement::DoWhile { body, condition } => Statement::DoWhile {
                body: detect_in(body, reads),
                condition,
            },
            Statement::For {
                init,
                condition,
                update,
                body,
            } => Statement::For {
                init,
                condition,
                update,
                body: detect_in(body, reads),
            },
            Statement::ForOf {
                variable,
                iterable,
                body,
            } => Statement::ForOf {
                variable,
                iterable,
                body: detect_in(body, reads),
            },
            Statement::ForIn {
                variable,
                object,
                body,
            } => Statement::ForIn {
                variable,
                object,
                body: detect_in(body, reads),
            },
            Statement::Block(inner) => Statement::Block(detect_in(inner, reads)),
            Statement::TryCatch {
                try_body,
                catch_param,
                catch_body,
                finally_body,
            } => Statement::TryCatch {
                try_body: detect_in(try_body, reads),
                catch_param,
                catch_body: detect_in(catch_body, reads),
                finally_body: detect_in(finally_body, reads),
            },
            other => other,
        })
        .collect()
}

// `iter = src[Symbol.iterator]()` -> (iter_reg, src).
fn iterator_begin(stmt: &Statement) -> Option<(u32, Expression)> {
    if let Statement::Assign {
        target: AssignTarget::Binding(Binding::Register(r)),
        value,
    } = stmt
    {
        if let Expression::Call { callee, arguments } = value {
            if arguments.is_empty() {
                if let Expression::Member {
                    object,
                    property: PropertyKey::Computed(c),
                    ..
                } = callee.as_ref()
                {
                    if let Expression::Member {
                        object: sym,
                        property: PropertyKey::Ident(p),
                        ..
                    } = c.as_ref()
                    {
                        if p == "iterator"
                            && matches!(sym.as_ref(), Expression::Value(Value::Binding(Binding::Variable(s))) if s == "Symbol")
                        {
                            return Some((*r, (**object).clone()));
                        }
                    }
                }
            }
        }
    }
    None
}

// Legacy iterator begin. Hermes (HBC < 74) lowers `[a,b] = src` to
// `iter = src[Symbol.iterator].call(src)`, in IR a `Call` of the iterator
// method with `src` as the sole (this) argument. The iterator register is fresh
// (never reused), so we read `src` directly from the call argument and resolve
// `next = iter.next` from the def map. We deliberately do NOT verify the
// `Symbol.iterator` access here: the access register is heavily reused, so the
// def map can't reconstruct it. The presence of `iter.next`, `result.done`,
// `result.value`, and `iter.return` (checked by the caller) is what confirms
// this is really the iterator protocol.
fn legacy_iterator_begin(
    stmt: &Statement,
    defs: &HashMap<u32, &Expression>,
) -> Option<(u32, Expression, u32)> {
    let (iter_reg, src) = match stmt {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(r)),
            value: Expression::Call { callee, arguments },
        } if arguments.len() == 1 && reg_of(callee).is_some() => (*r, arguments[0].clone()),
        _ => return None,
    };
    // Require `next = iter.next` to exist (the protocol's per-element advance).
    let next_reg = defs.iter().find_map(|(&r, v)| match v {
        Expression::Member {
            object,
            property: PropertyKey::Ident(p),
            ..
        } if p == "next" && reg_of(object) == Some(iter_reg) => Some(r),
        _ => None,
    })?;
    Some((iter_reg, src, next_reg))
}

fn reg_of(e: &Expression) -> Option<u32> {
    match e {
        Expression::Value(Value::Binding(Binding::Register(r))) => Some(*r),
        _ => None,
    }
}

// The callee register of a legacy iterator-begin call statement.
fn begin_callee_reg(stmt: &Statement) -> Option<u32> {
    if let Statement::Assign {
        value: Expression::Call { callee, .. },
        ..
    } = stmt
    {
        return reg_of(callee);
    }
    None
}

// Legacy `result = next.call(iter)`, opens an element, binding `result`.
fn is_legacy_next(value: &Expression, next_reg: u32, iter_reg: u32) -> bool {
    if let Expression::Call { callee, arguments } = value {
        return reg_of(callee) == Some(next_reg)
            && arguments.len() == 1
            && reg_of(&arguments[0]) == Some(iter_reg);
    }
    false
}

// Legacy `elem = result.value`, returns the result register.
fn legacy_value_source(value: &Expression) -> Option<u32> {
    if let Expression::Member {
        object,
        property: PropertyKey::Ident(p),
        ..
    } = value
    {
        if p == "value" {
            return reg_of(object);
        }
    }
    None
}

fn is_iter_next(value: &Expression, iter_reg: u32) -> bool {
    if let Expression::Call { callee, arguments } = value {
        if arguments.is_empty() {
            if let Expression::Member {
                object,
                property: PropertyKey::Ident(p),
                ..
            } = callee.as_ref()
            {
                return p == "next"
                    && matches!(object.as_ref(), Expression::Value(Value::Binding(Binding::Register(r))) if *r == iter_reg);
            }
        }
    }
    false
}

fn is_iter_return(stmt: &Statement, iter_reg: u32) -> bool {
    let expr = match stmt {
        Statement::Expr(e) | Statement::Assign { value: e, .. } => e,
        _ => return false,
    };
    // Modern: `iter.return()`. Legacy: `tmp = iter.return` (the method is then
    // called under an `if (tmp !== undefined)` guard).
    match expr {
        Expression::Call { callee, arguments } if arguments.is_empty() => {
            matches!(
                callee.as_ref(),
                Expression::Member { object, property: PropertyKey::Ident(p), .. }
                    if p == "return"
                        && matches!(object.as_ref(), Expression::Value(Value::Binding(Binding::Register(r))) if *r == iter_reg)
            )
        }
        Expression::Member {
            object,
            property: PropertyKey::Ident(p),
            ..
        } => {
            p == "return"
                && matches!(object.as_ref(), Expression::Value(Value::Binding(Binding::Register(r))) if *r == iter_reg)
        }
        _ => false,
    }
}

fn find_close(stmts: &[Statement], start: usize, iter_reg: u32) -> Option<usize> {
    for (off, stmt) in stmts[start..].iter().enumerate() {
        if stmt_contains_iter_return(stmt, iter_reg) {
            return Some(start + off);
        }
    }
    None
}

fn stmt_contains_iter_return(stmt: &Statement, iter_reg: u32) -> bool {
    if is_iter_return(stmt, iter_reg) {
        return true;
    }
    match stmt {
        Statement::If {
            then_body,
            else_body,
            ..
        } => {
            then_body
                .iter()
                .any(|s| stmt_contains_iter_return(s, iter_reg))
                || else_body
                    .iter()
                    .any(|s| stmt_contains_iter_return(s, iter_reg))
        }
        Statement::Block(inner) => inner.iter().any(|s| stmt_contains_iter_return(s, iter_reg)),
        _ => false,
    }
}

// Registers referenced (read) anywhere in `stmts`.
fn registers_used_in(stmts: &[Statement]) -> HashSet<u32> {
    struct C(HashSet<u32>);
    impl<'b> Visitor<'b> for C {
        fn visit_expression(&mut self, e: &'b Expression) {
            if let Expression::Value(Value::Binding(Binding::Register(r))) = e {
                self.0.insert(*r);
            }
            self.walk_expression(e);
        }
    }
    let mut c = C(HashSet::new());
    for s in stmts {
        c.visit_statement(s);
    }
    c.0
}

// Walk the block in program order (recursing into guards) tracking, for each
// register, which destructuring element's value it currently holds. Each
// `iter.next()` opens a new element; a register read after the block that holds
// an element's value is that element's target. Returns one entry per element
// (`Some(reg)` bound, `None` hole).
// What the range binds: each element's target in order (None for a hole),
// and the stores into variables of elements that also stay in a register,
// which follow the pattern. None when the range holds code the pattern would
// not keep.
type Elements = (Vec<Option<AssignTarget>>, Vec<Statement>);

fn collect_elements(
    stmts: &[Statement],
    iter_reg: u32,
    next_reg: Option<u32>,
    used_after: &HashSet<u32>,
) -> Option<Elements> {
    let mut st = WalkState {
        iter_reg,
        next_reg,
        used_after,
        elements: Vec::new(),
        reg_to_elem: HashMap::new(),
        result_to_elem: HashMap::new(),
        stored: HashMap::new(),
        foreign: false,
    };
    st.walk(stmts);
    if st.foreign {
        return None;
    }
    // The register used after the pattern is the element's target, and a
    // store into a variable follows it; with no such register, the variable is
    // the target.
    let mut after = Vec::new();
    // hermesc can keep an element in two registers and read both later
    // (`tok + "*"` from one, `tok + "+"` from the other): the pattern binds one,
    // the other is a copy of it.
    let mut held: Vec<(u32, usize)> = st.reg_to_elem.iter().map(|(&r, &i)| (r, i)).collect();
    held.sort_unstable();
    for (r, i) in held {
        match st.elements[i] {
            Some(bound) if bound != r && used_after.contains(&r) => {
                after.push(Statement::Assign {
                    target: AssignTarget::Binding(Binding::Register(r)),
                    value: Expression::Value(Value::Binding(Binding::Register(bound))),
                });
            }
            _ => {}
        }
    }
    let targets = st
        .elements
        .into_iter()
        .enumerate()
        .map(|(i, r)| match (r, st.stored.remove(&i)) {
            (Some(r), Some(var)) => {
                after.push(Statement::Assign {
                    target: var,
                    value: Expression::Value(Value::Binding(Binding::Register(r))),
                });
                Some(AssignTarget::Binding(Binding::Register(r)))
            }
            (Some(r), None) => Some(AssignTarget::Binding(Binding::Register(r))),
            (None, var) => var,
        })
        .collect();
    Some((targets, after))
}

// Whether evaluating `e` calls something or suspends.
fn acts(e: &Expression) -> bool {
    use crate::ir::Visitor;
    struct Acts(bool);
    impl<'b> Visitor<'b> for Acts {
        fn visit_expression(&mut self, e: &'b Expression) {
            self.0 |= matches!(
                e,
                Expression::Call { .. }
                    | Expression::New { .. }
                    | Expression::Yield { .. }
                    | Expression::Await(_)
            );
            self.walk_expression(e);
        }
    }
    let mut acts = Acts(false);
    acts.visit_expression(e);
    acts.0
}

struct WalkState<'a> {
    iter_reg: u32,
    // `Some(next)` selects the legacy {value,done} protocol; `None` modern.
    next_reg: Option<u32>,
    used_after: &'a HashSet<u32>,
    elements: Vec<Option<u32>>,
    // register holding an element's VALUE -> element index
    reg_to_elem: HashMap<u32, usize>,
    // (legacy) register holding a `.next()` RESULT object -> element index
    result_to_elem: HashMap<u32, usize>,
    // An element stored into a variable (a captured slot, say): the pattern
    // writes it there. Before, the store was dropped with the protocol.
    stored: HashMap<usize, AssignTarget>,
    // A statement the pattern would drop that is no part of the protocol.
    foreign: bool,
}

impl WalkState<'_> {
    fn walk(&mut self, stmts: &[Statement]) {
        for stmt in stmts {
            match stmt {
                Statement::Assign {
                    target: AssignTarget::Binding(Binding::Register(dst)),
                    value,
                } => {
                    if let Some(next_reg) = self.next_reg {
                        // Legacy: `result = next.call(iter)` opens an element;
                        // `elem = result.value` binds it.
                        if is_legacy_next(value, next_reg, self.iter_reg) {
                            let idx = self.elements.len();
                            self.elements.push(None);
                            self.result_to_elem.insert(*dst, idx);
                            continue;
                        }
                        if let Some(res) = legacy_value_source(value) {
                            if let Some(&idx) = self.result_to_elem.get(&res) {
                                self.reg_to_elem.insert(*dst, idx);
                                if self.used_after.contains(dst) {
                                    self.elements[idx] = Some(*dst);
                                }
                                continue;
                            }
                        }
                    } else if is_iter_next(value, self.iter_reg) {
                        // Modern: the next() result register holds the value.
                        let idx = self.elements.len();
                        self.elements.push(None);
                        self.reg_to_elem.insert(*dst, idx);
                        continue;
                    }

                    if let Expression::Value(Value::Binding(Binding::Register(src))) = value {
                        // Copy: dst inherits src's element (if any).
                        if let Some(&idx) = self.reg_to_elem.get(src) {
                            self.reg_to_elem.insert(*dst, idx);
                            if self.used_after.contains(dst) {
                                self.elements[idx] = Some(*dst);
                            }
                        } else {
                            self.reg_to_elem.remove(dst);
                        }
                    } else {
                        // dst overwritten with something unrelated. The
                        // protocol only resets an element register to
                        // `undefined` (and computes its done flags, which
                        // nothing after the pattern reads). Any other value
                        // in a register read after the pattern is code the
                        // pattern would drop: an element's default
                        // (`[a, b = "y2"] = src`), whose `if (b === undefined)`
                        // test hermesc folds into the protocol's branches.
                        let undefined = matches!(
                            value,
                            Expression::Value(Value::Constant(crate::ir::Constant::Undefined))
                        );
                        if !undefined && self.used_after.contains(dst) {
                            self.foreign = true;
                        }
                        // One that does something is kept whoever reads it: the
                        // default of an element nothing reads
                        // (`[a = yield 1, b] = src`).
                        if acts(value) && !is_iter_return(stmt, self.iter_reg) {
                            self.foreign = true;
                        }
                        self.reg_to_elem.remove(dst);
                    }
                }
                Statement::If {
                    then_body,
                    else_body,
                    ..
                } => {
                    self.walk(then_body);
                    self.walk(else_body);
                }
                Statement::Block(inner) => self.walk(inner),
                Statement::Assign {
                    target:
                        target
                        @ AssignTarget::Binding(Binding::ClosureVar { .. } | Binding::Variable(_)),
                    value: Expression::Value(Value::Binding(Binding::Register(src))),
                } if self.reg_to_elem.contains_key(src)
                    && !self.stored.contains_key(&self.reg_to_elem[src]) =>
                {
                    self.stored.insert(self.reg_to_elem[src], target.clone());
                }
                Statement::Comment(_) => {}
                s if is_iter_return(s, self.iter_reg) => {}
                Statement::Expr(e) if is_iter_next(e, self.iter_reg) => {
                    // A hole.
                    self.elements.push(None);
                }
                _ => self.foreign = true,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reg(r: u32) -> Expression {
        Expression::Value(Value::Binding(Binding::Register(r)))
    }
    fn set(r: u32, v: Expression) -> Statement {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(r)),
            value: v,
        }
    }
    fn slot(n: u32) -> AssignTarget {
        AssignTarget::Binding(Binding::ClosureVar {
            level: 0,
            slot: n,
            scope: Default::default(),
        })
    }
    fn method(r: u32, m: &str) -> Expression {
        Expression::Call {
            callee: Box::new(Expression::Member {
                object: Box::new(reg(r)),
                property: PropertyKey::Ident(m.into()),
                optional: false,
            }),
            arguments: vec![],
        }
    }
    fn guarded(then_else: Vec<Statement>) -> Statement {
        Statement::If {
            condition: reg(12),
            then_body: vec![],
            else_body: then_else,
        }
    }

    // `const [a, setA] = src`, `setA` captured: hermesc stores the second
    // element into its slot after the advance, ahead of the close.
    fn lowered(first_to_slot: bool) -> Vec<Statement> {
        let begin = Expression::Call {
            callee: Box::new(Expression::Member {
                object: Box::new(reg(5)),
                property: PropertyKey::Computed(Box::new(Expression::member(
                    Expression::Value(Value::Binding(Binding::Variable("Symbol".into()))),
                    "iterator",
                ))),
                optional: false,
            }),
            arguments: vec![],
        };
        let undefined = || Expression::Value(Value::Constant(crate::ir::Constant::Undefined));
        let done = || {
            set(
                12,
                Expression::Binary {
                    op: crate::ir::BinaryOp::StrictEq,
                    left: Box::new(reg(7)),
                    right: Box::new(undefined()),
                },
            )
        };
        let mut v = vec![
            set(7, begin),
            set(9, method(7, "next")),
            done(),
            set(13, undefined()),
            set(14, undefined()),
            guarded(vec![set(13, reg(9))]),
        ];
        if first_to_slot {
            v.push(Statement::Assign {
                target: slot(0),
                value: reg(13),
            });
        }
        v.extend([
            guarded(vec![
                set(15, method(7, "next")),
                done(),
                guarded(vec![set(14, reg(15))]),
            ]),
            Statement::Assign {
                target: slot(1),
                value: reg(14),
            },
            guarded(vec![Statement::Expr(method(7, "return"))]),
            Statement::Expr(Expression::call(reg(20), vec![reg(13)])),
        ]);
        v
    }

    #[test]
    fn an_element_stored_into_a_slot_is_bound_there() {
        let out = detect_iterator_destructuring(lowered(false));
        let Statement::Assign {
            target: AssignTarget::DestructuringArray(t),
            ..
        } = &out[0]
        else {
            panic!("{out:?}")
        };
        assert_eq!(t.len(), 2);
        assert_eq!(t[1].as_ref().map(|(t, _)| t.clone()), Some(slot(1)));
    }

    // Read after the pattern and captured too: both get it.
    #[test]
    fn an_element_in_a_register_and_a_slot_is_stored_after() {
        let out = detect_iterator_destructuring(lowered(true));
        let Statement::Assign {
            target: AssignTarget::DestructuringArray(t),
            ..
        } = &out[0]
        else {
            panic!("{out:?}")
        };
        assert!(matches!(
            &t[0],
            Some((AssignTarget::Binding(Binding::Register(13)), _))
        ));
        assert!(
            matches!(&out[1], Statement::Assign { target, value } if *target == slot(0) && *value == reg(13)),
            "{out:?}"
        );
    }

    // One element in two registers, both read after: neither is lost.
    #[test]
    fn an_element_in_two_registers_reaches_both() {
        let mut stmts = lowered(false);
        stmts.insert(6, set(16, reg(13)));
        stmts.push(Statement::Expr(Expression::call(reg(20), vec![reg(16)])));
        let out = detect_iterator_destructuring(stmts);
        assert!(
            matches!(&out[0], Statement::Assign { target: AssignTarget::DestructuringArray(t), .. }
                if matches!(&t[0], Some((AssignTarget::Binding(Binding::Register(16)), _)))),
            "{out:?}"
        );
        assert!(out.contains(&set(13, reg(16))), "{out:?}");
    }

    // `[a, b = "y2"] = src`: the default lands in the element's register
    // inside the protocol; the pattern would drop it.
    #[test]
    fn an_element_default_keeps_the_protocol() {
        let mut stmts = lowered(false);
        stmts.insert(
            7,
            guarded(vec![set(
                14,
                Expression::Value(Value::Constant(crate::ir::Constant::String("y2".into()))),
            )]),
        );
        stmts.push(Statement::Expr(Expression::call(reg(20), vec![reg(14)])));
        let out = detect_iterator_destructuring(stmts.clone());
        assert_eq!(out.len(), stmts.len());
    }

    // The default of an element nothing reads still runs.
    #[test]
    fn a_default_that_suspends_keeps_the_protocol() {
        let mut stmts = lowered(false);
        let suspends = Expression::Yield {
            value: Box::new(reg(3)),
            delegate: false,
        };
        stmts.insert(6, guarded(vec![set(17, suspends)]));
        let out = detect_iterator_destructuring(stmts.clone());
        assert_eq!(out.len(), stmts.len());
    }

    // A call in the middle of the protocol would be lost with it.
    #[test]
    fn code_of_its_own_in_the_range_keeps_the_protocol() {
        let mut stmts = lowered(false);
        stmts.insert(6, Statement::Expr(Expression::call(reg(21), vec![])));
        let out = detect_iterator_destructuring(stmts.clone());
        assert_eq!(out.len(), stmts.len());
    }
}
