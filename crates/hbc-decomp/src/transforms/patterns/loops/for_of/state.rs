//! A `for...of` of a generator keeps its iterator in an environment slot (v98, v99).
//!
//!   X = src; it = src[Symbol.iterator](); X = src; S = it    // before the loop
//!   x = X; a = S; v = S.next(); S = a                        // its header
//!   while (!(a === undefined)) {
//!     try { <body> } catch (e) { ...; S.return(); throw e }
//!   }
//!
//! The slots are the compiler's own. With the iterator back in its register the loop is
//! the one `detect_for_of_loops` knows. Left as it is, the printed loop would close
//! the iterator on a throw and never on a `.return()`, which runs no `catch`.

use super::super::for_in_state::{copy, park, slot_of, Slot};
use super::is_iterator_call;
use crate::ir::{
    AssignTarget, Binding, Expression, MutVisitor, PropertyKey, Statement, Value, Visitor,
};
use std::collections::HashMap;

pub fn unpark_for_of_state(mut stmts: Vec<Statement>) -> Vec<Statement> {
    let mut all = Mentions::default();
    for s in &stmts {
        all.visit_statement(s);
    }
    if all.0.is_empty() {
        return stmts;
    }
    // A slot goes only where every mention of it is some such loop's own: two loops,
    // one after the other, share one.
    let mut own = Loops(HashMap::new());
    own.visit_statement_list(&mut stmts);
    own.0.retain(|slot, n| all.0.get(slot) == Some(n));
    if own.0.is_empty() {
        return stmts;
    }
    struct Unpark<'m>(&'m HashMap<Slot, usize>);
    impl MutVisitor for Unpark<'_> {
        fn visit_statement_list(&mut self, stmts: &mut Vec<Statement>) {
            for at in (0..stmts.len()).rev() {
                let Some(found) =
                    find(stmts, at).filter(|f| f.slots().all(|s| self.0.contains_key(&s)))
                else {
                    continue;
                };
                let part = stmts.drain(found.start..=found.end).collect();
                stmts.splice(found.start..found.start, unparked(part, &found));
            }
            self.walk_statement_list(stmts);
        }
    }
    Unpark(&own.0).visit_statement_list(&mut stmts);
    stmts
}

// How often each slot is read or written.
#[derive(Default)]
struct Mentions(HashMap<Slot, usize>);
impl<'a> Visitor<'a> for Mentions {
    fn visit_expression(&mut self, e: &'a Expression) {
        if let Expression::Value(Value::Binding(b)) = e {
            if let Some(slot) = slot_of(b) {
                *self.0.entry(slot).or_default() += 1;
            }
        }
        self.walk_expression(e);
    }
    fn visit_assign_target(&mut self, t: &'a AssignTarget) {
        if let AssignTarget::Binding(b) = t {
            if let Some(slot) = slot_of(b) {
                *self.0.entry(slot).or_default() += 1;
            }
        }
        self.walk_assign_target(t);
    }
}

// The mentions of each iterator slot inside the loops that keep one there. Takes the
// lists as they come and leaves them alone.
struct Loops(HashMap<Slot, usize>);
impl MutVisitor for Loops {
    fn visit_expression(&mut self, _: &mut Expression) {}
    fn visit_statement_list(&mut self, stmts: &mut Vec<Statement>) {
        for at in 0..stmts.len() {
            let Some(found) = find(stmts, at) else {
                continue;
            };
            let mut inside = Mentions::default();
            for s in &stmts[found.start..=found.end] {
                inside.visit_statement(s);
            }
            for slot in found.slots() {
                *self.0.entry(slot).or_default() += inside.0[&slot];
            }
        }
        self.walk_statement_list(stmts);
    }
}

struct Found {
    iterator: u32,
    slot: Slot,
    // The slot of what the loop goes over, and that.
    source: Option<(Slot, Expression)>,
    start: usize,
    // The loop's own index in the list.
    end: usize,
}

impl Found {
    fn slots(&self) -> impl Iterator<Item = Slot> + '_ {
        std::iter::once(self.slot).chain(self.source.iter().map(|(s, _)| *s))
    }
}

// `slot = <value>`, a register, a constant or another slot.
fn store(s: &Statement) -> Option<(Slot, &Expression)> {
    match s {
        Statement::Assign {
            target: AssignTarget::Binding(b),
            value: value @ Expression::Value(_),
        } => Some((slot_of(b)?, value)),
        _ => None,
    }
}

fn is_slot(e: &Expression, slot: Slot) -> bool {
    matches!(e, Expression::Value(Value::Binding(b)) if slot_of(b) == Some(slot))
}

// `S.<name>()`, the opcode's form: a call of the source's still carries its receiver.
fn is_step(e: &Expression, slot: Slot, name: &str) -> bool {
    let Expression::Call { callee, arguments } = e else {
        return false;
    };
    arguments.is_empty()
        && matches!(callee.as_ref(), Expression::Member { object, property: PropertyKey::Ident(p), .. }
            if p == name && is_slot(object, slot))
}

// The loop whose `it = src[Symbol.iterator]()` is `stmts[at]`, its iterator in a slot.
fn find(stmts: &[Statement], at: usize) -> Option<Found> {
    let Statement::Assign {
        target: AssignTarget::Binding(Binding::Register(iterator)),
        value,
    } = &stmts[at]
    else {
        return None;
    };
    is_iterator_call(value)?;
    let mut slot = None;
    let mut source: Option<(Slot, Expression)> = None;
    let mut stepped = false;
    for (n, s) in stmts.iter().enumerate().skip(at + 1) {
        if let Some((to, from)) = store(s) {
            match slot {
                None if matches!(from, Expression::Value(Value::Binding(Binding::Register(r))) if r == iterator) => {
                    slot = Some(to)
                }
                // The header stores what it loaded.
                Some(slot) if slot == to && stepped => {}
                _ => match &source {
                    None if !stepped => source = Some((to, from.clone())),
                    Some((x, v)) if *x == to && v == from => {}
                    _ => return None,
                },
            }
            continue;
        }
        match (s, slot) {
            (Statement::Comment(_), _) => {}
            _ if copy(s).is_some() => {}
            (
                Statement::Assign {
                    target: AssignTarget::Binding(Binding::Register(_)),
                    value,
                },
                Some(slot),
            ) if !stepped && is_step(value, slot, "next") => stepped = true,
            (Statement::While { body, .. }, Some(slot)) if stepped => {
                if writes(body, slot) || source.as_ref().is_some_and(|(x, _)| writes(body, *x)) {
                    return None;
                }
                // An earlier store of the same slot, which nothing reads before the next.
                let own = |s: &Statement| {
                    store(s).is_some_and(|(to, _)| source.as_ref().is_some_and(|(x, _)| *x == to))
                };
                let plain = |s: &Statement| {
                    copy(s)
                        .is_some_and(|(_, v)| source.as_ref().is_none_or(|(x, _)| !is_slot(v, *x)))
                };
                let lead = |s: &&Statement| own(s) || plain(s);
                let start = at - stmts[..at].iter().rev().take_while(lead).count();
                return Some(Found {
                    iterator: *iterator,
                    slot,
                    source,
                    start,
                    end: n,
                });
            }
            _ => return None,
        }
    }
    None
}

fn writes(stmts: &[Statement], slot: Slot) -> bool {
    struct Writes(Slot, bool);
    impl<'a> Visitor<'a> for Writes {
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            self.1 |= matches!(t, AssignTarget::Binding(b) if slot_of(b) == Some(self.0));
            self.walk_assign_target(t);
        }
    }
    let mut w = Writes(slot, false);
    for s in stmts {
        w.visit_statement(s);
    }
    w.1
}

// The `catch` of the loop's own `try`: it closes the iterator and rethrows.
fn closes(s: &Statement, slot: Slot) -> bool {
    let Statement::TryCatch {
        catch_param: Some(_),
        catch_body,
        finally_body,
        ..
    } = s
    else {
        return false;
    };
    let Some((Statement::Throw(_), before)) = catch_body.split_last() else {
        return false;
    };
    let mut closed = 0;
    finally_body.is_empty()
        && before.iter().all(|s| match s {
            Statement::Expr(e) if is_step(e, slot, "return") => {
                closed += 1;
                true
            }
            Statement::Comment(_) => true,
            s => copy(s).is_some() || park(s).is_some(),
        })
        && closed == 1
}

fn unparked(part: Vec<Statement>, found: &Found) -> Vec<Statement> {
    struct Held<'f>(&'f Found);
    impl MutVisitor for Held<'_> {
        fn visit_expression(&mut self, e: &mut Expression) {
            if is_slot(e, self.0.slot) {
                *e = Expression::Value(Value::Binding(Binding::Register(self.0.iterator)));
                return;
            }
            if let Some((x, v)) = &self.0.source {
                if is_slot(e, *x) {
                    *e = v.clone();
                    return;
                }
            }
            self.walk_expression(e);
        }
    }
    let mut out = Vec::with_capacity(part.len());
    for mut s in part {
        if store(&s).is_some_and(|(to, _)| found.slots().any(|s| s == to)) {
            continue;
        }
        if let Statement::While { body, .. } = &mut s {
            *body = std::mem::take(body)
                .into_iter()
                .flat_map(|s| match s {
                    s if !closes(&s, found.slot) => vec![s],
                    Statement::TryCatch { try_body, .. } => try_body,
                    s => vec![s],
                })
                .collect();
        }
        Held(found).visit_statement(&mut s);
        out.push(s);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{BinaryOp, Constant, UnaryOp};

    fn reg(r: u32) -> Expression {
        Expression::Value(Value::Binding(Binding::Register(r)))
    }
    fn slot(slot: u32) -> Binding {
        Binding::ClosureVar {
            level: 1,
            slot,
            scope: Default::default(),
        }
    }
    fn load(n: u32) -> Expression {
        Expression::Value(Value::Binding(slot(n)))
    }
    fn set(r: u32, value: Expression) -> Statement {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(r)),
            value,
        }
    }
    fn put(n: u32, value: Expression) -> Statement {
        Statement::Assign {
            target: AssignTarget::Binding(slot(n)),
            value,
        }
    }
    fn call(of: Expression, name: &str) -> Expression {
        Expression::Call {
            callee: Box::new(Expression::member(of, name)),
            arguments: vec![],
        }
    }

    // `for (const r3 of r0) <body>`, the iterator in slot 1.
    fn parked(body: Vec<Statement>) -> Vec<Statement> {
        let symbol = Expression::member(
            Expression::Value(Value::Binding(Binding::Variable("Symbol".into()))),
            "iterator",
        );
        vec![
            set(
                1,
                Expression::Call {
                    callee: Box::new(Expression::Member {
                        object: Box::new(reg(0)),
                        property: PropertyKey::Computed(Box::new(symbol)),
                        optional: false,
                    }),
                    arguments: vec![],
                },
            ),
            put(2, reg(0)),
            put(1, reg(1)),
            set(4, load(2)),
            set(2, load(1)),
            set(3, call(load(1), "next")),
            put(1, reg(2)),
            Statement::While {
                condition: Expression::Unary {
                    op: UnaryOp::Not,
                    operand: Box::new(Expression::binary(
                        BinaryOp::StrictEq,
                        reg(2),
                        Expression::Value(Value::Constant(Constant::Undefined)),
                    )),
                },
                body: vec![Statement::TryCatch {
                    try_body: body,
                    catch_param: Some("e".into()),
                    catch_body: vec![
                        Statement::Expr(call(load(1), "return")),
                        Statement::Throw(reg(9)),
                    ],
                    finally_body: vec![],
                }],
            },
        ]
    }

    fn read(stmts: Vec<Statement>) -> Vec<Statement> {
        super::super::detect_for_of_loops(unpark_for_of_state(stmts))
    }

    #[test]
    fn a_loop_whose_iterator_is_in_a_slot_is_a_for_of() {
        let out = read(parked(vec![Statement::Expr(reg(3))]));
        assert!(
            matches!(out.as_slice(), [.., Statement::ForOf { iterable, body, .. }]
                if *iterable == reg(0) && matches!(body.as_slice(), [Statement::Expr(_)])),
            "{out:?}"
        );
    }

    // The loop's own `try` goes; one of the source's, all there is in it, stays.
    #[test]
    fn a_try_that_is_the_whole_body_stays() {
        let mine = Statement::TryCatch {
            try_body: vec![Statement::Expr(reg(3))],
            catch_param: None,
            catch_body: vec![],
            finally_body: vec![Statement::Expr(reg(8))],
        };
        let out = read(parked(vec![mine]));
        assert!(
            matches!(out.as_slice(), [.., Statement::ForOf { body, .. }]
                if matches!(body.as_slice(), [Statement::TryCatch { finally_body, .. }]
                    if !finally_body.is_empty())),
            "{out:?}"
        );
    }

    #[test]
    fn a_slot_read_after_the_loop_keeps_it() {
        let mut stmts = parked(vec![Statement::Expr(reg(3))]);
        stmts.push(Statement::Expr(load(1)));
        assert_eq!(unpark_for_of_state(stmts.clone()), stmts);
    }
}
