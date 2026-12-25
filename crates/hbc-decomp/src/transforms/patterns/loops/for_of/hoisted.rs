// An iterator loop the for-of recognisers did not take, put back in one piece.
//
// Structure recovery prints a loop whose header tests the iterator against
// `undefined` with the header's statements in front of it, `x = it.next();
// while (it !== undefined) { ... }`, because that is the form the for-of
// recognisers read. The header runs on every pass (`IteratorNext` steps the
// iterator, and sets it to `undefined` when it is done); hoisted, it runs once.
// A loop the recognisers then leave as it is printed the first value forever:
// Equinox had 26 such loops, Expensify 161, Discord 131. Here the step goes back
// into the loop, ahead of its test, which is what the CFG says. A `continue` in
// the body now reaches the step again, as the back edge did.
//
// The step is also spelled out. `IteratorNext` is printed `x = it.next()`, but
// per the VM's opcode list (BytecodeList.def, v96 through v99) it does more:
// `n = it.next()`; when `n.done`, `it = undefined` and `x = undefined`, else
// `x = n.value`. The test on `it` reads that hidden write, which the printed
// call never makes. So the loop tests the result object itself:
//
//     while (true) { x = it.next(); if (x.done) break; x = x.value; ... }
use crate::ir::{BinaryOp, Constant, Expression, PropertyKey, Statement, UnaryOp, Value};

// The most header statements looked through between the step and the loop: the
// step, the iterator's copies and constant loads.
const WINDOW: usize = 8;

pub fn restore_hoisted_iterator_steps(stmts: Vec<Statement>) -> Vec<Statement> {
    let mut out: Vec<Statement> = Vec::with_capacity(stmts.len());
    for stmt in stmts.into_iter().map(recurse) {
        if let Statement::While { condition, body } = &stmt {
            if let Some(start) = hoisted_header(&out, condition, body) {
                // The loop's label marker (`// labelN:`) stays in front of the loop:
                // it is what puts the label on the `while`, and moved inside, a
                // `continue labelN` in the body named no label.
                let (labels, mut inner): (Vec<Statement>, Vec<Statement>) = out
                    .drain(start..)
                    .partition(|s| matches!(s, Statement::Comment(_)));
                out.extend(labels);
                let (target, result) = inner
                    .iter()
                    .find_map(|s| match s {
                        Statement::Assign { target, .. } if step_of(s).is_some() => {
                            target_expr(target).map(|t| (target.clone(), t))
                        }
                        _ => None,
                    })
                    .expect("hoisted_header found a step whose target is a binding");
                inner.push(Statement::If {
                    condition: Expression::member(result.clone(), "done"),
                    then_body: vec![Statement::Break(None)],
                    else_body: vec![],
                });
                inner.push(Statement::Assign {
                    target,
                    value: Expression::member(result, "value"),
                });
                inner.extend(body.iter().cloned());
                out.push(Statement::While {
                    condition: Expression::Value(Value::Constant(Constant::Bool(true))),
                    body: inner,
                });
                continue;
            }
        }
        out.push(stmt);
    }
    out
}

fn recurse(stmt: Statement) -> Statement {
    match stmt {
        Statement::While { condition, body } => Statement::While {
            condition,
            body: restore_hoisted_iterator_steps(body),
        },
        Statement::DoWhile { body, condition } => Statement::DoWhile {
            body: restore_hoisted_iterator_steps(body),
            condition,
        },
        Statement::If {
            condition,
            then_body,
            else_body,
        } => Statement::If {
            condition,
            then_body: restore_hoisted_iterator_steps(then_body),
            else_body: restore_hoisted_iterator_steps(else_body),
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
            body: restore_hoisted_iterator_steps(body),
        },
        Statement::ForOf {
            variable,
            iterable,
            body,
        } => Statement::ForOf {
            variable,
            iterable,
            body: restore_hoisted_iterator_steps(body),
        },
        Statement::ForIn {
            variable,
            object,
            body,
        } => Statement::ForIn {
            variable,
            object,
            body: restore_hoisted_iterator_steps(body),
        },
        Statement::TryCatch {
            try_body,
            catch_param,
            catch_body,
            finally_body,
        } => Statement::TryCatch {
            try_body: restore_hoisted_iterator_steps(try_body),
            catch_param,
            catch_body: restore_hoisted_iterator_steps(catch_body),
            finally_body: restore_hoisted_iterator_steps(finally_body),
        },
        Statement::Switch {
            discriminant,
            cases,
            default,
        } => Statement::Switch {
            discriminant,
            cases: cases
                .into_iter()
                .map(|(test, body)| (test, restore_hoisted_iterator_steps(body)))
                .collect(),
            default: default.map(restore_hoisted_iterator_steps),
        },
        Statement::Block(body) => Statement::Block(restore_hoisted_iterator_steps(body)),
        other => other,
    }
}

// Where the hoisted header starts in `before`, the statements ahead of a loop
// testing `condition`: the last `x = it.next()` there, followed only by copies
// of the iterator, constant loads and comments, where `it` (or a copy of it) is what the
// test compares with `undefined` and the body never steps it.
fn hoisted_header(
    before: &[Statement],
    condition: &Expression,
    body: &[Statement],
) -> Option<usize> {
    let tested = tested_against_undefined(condition)?;
    let low = before.len().saturating_sub(WINDOW);
    for start in (low..before.len()).rev() {
        let Some(stepped) = step_of(&before[start]) else {
            continue;
        };
        let Statement::Assign { target, .. } = &before[start] else {
            continue;
        };
        target_expr(target)?;
        // The step's iterator and its copies after it.
        let mut iterators = vec![stepped.clone()];
        // An iterator kept in an environment slot is loaded into a register,
        // stepped there and stored back: `t = it; x = it.next(); it = t`, with
        // the loop testing `t`. That load is the header's first statement. Only
        // a copy *of* the stepped iterator: the store that made it (`it = src`)
        // runs once, before the loop.
        let mut first = start;
        if let Some(Statement::Assign { target, value }) = start.checked_sub(1).map(|i| &before[i])
        {
            if value == stepped {
                iterators.push(target_expr(target)?);
                first = start - 1;
            }
        }
        for s in &before[start + 1..] {
            match s {
                Statement::Assign { target, value } if iterators.contains(value) => {
                    iterators.push(target_expr(target)?);
                }
                Statement::Assign {
                    value: Expression::Value(Value::Constant(_)),
                    ..
                } => {}
                // A register holding what another does (`sum = done`, the
                // value a loop counter has this time round).
                Statement::Assign {
                    target: crate::ir::AssignTarget::Binding(crate::ir::Binding::Register(_)),
                    value: Expression::Value(Value::Binding(crate::ir::Binding::Register(_))),
                } => {}
                // The loop's label, printed between its header and the `while`.
                Statement::Comment(_) => {}
                _ => return None,
            }
        }
        if !iterators.contains(tested) {
            return None;
        }
        if iterators.iter().any(|it| steps_inside(body, it)) {
            return None;
        }
        return Some(first);
    }
    None
}

// `it !== undefined`, `undefined !== it` or `!(it === undefined)`: `it`.
fn tested_against_undefined(condition: &Expression) -> Option<&Expression> {
    let undefined =
        |e: &Expression| matches!(e, Expression::Value(Value::Constant(Constant::Undefined)));
    match condition {
        Expression::Binary {
            op: BinaryOp::StrictNeq,
            left,
            right,
        } => {
            if undefined(right) {
                Some(left)
            } else if undefined(left) {
                Some(right)
            } else {
                None
            }
        }
        Expression::Unary {
            op: UnaryOp::Not,
            operand,
        } => match operand.as_ref() {
            Expression::Binary {
                op: BinaryOp::StrictEq,
                left,
                right,
            } if undefined(right) => Some(left),
            Expression::Binary {
                op: BinaryOp::StrictEq,
                left,
                right,
            } if undefined(left) => Some(right),
            _ => None,
        },
        _ => None,
    }
}

// `x = it.next()` (how `IteratorNext` reads): `it`.
fn step_of(stmt: &Statement) -> Option<&Expression> {
    let Statement::Assign {
        value: Expression::Call { callee, arguments },
        ..
    } = stmt
    else {
        return None;
    };
    if !arguments.is_empty() {
        return None;
    }
    match callee.as_ref() {
        Expression::Member {
            object,
            property: PropertyKey::Ident(p),
            optional: false,
        } if p.as_str() == "next" => Some(object),
        _ => None,
    }
}

fn target_expr(target: &crate::ir::AssignTarget) -> Option<Expression> {
    match target {
        crate::ir::AssignTarget::Binding(b) => Some(Expression::Value(Value::Binding(b.clone()))),
        _ => None,
    }
}

fn steps_inside(body: &[Statement], it: &Expression) -> bool {
    use crate::ir::Visitor;
    struct Find<'e> {
        it: &'e Expression,
        found: bool,
    }
    impl<'b> Visitor<'b> for Find<'_> {
        fn visit_expression(&mut self, e: &'b Expression) {
            if let Expression::Call { callee, .. } = e {
                if let Expression::Member {
                    object,
                    property: PropertyKey::Ident(p),
                    ..
                } = callee.as_ref()
                {
                    self.found |= p.as_str() == "next" && object.as_ref() == self.it;
                }
            }
            self.walk_expression(e);
        }
    }
    let mut find = Find { it, found: false };
    for s in body {
        find.visit_statement(s);
    }
    find.found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{AssignTarget, Binding};

    fn reg(r: u32) -> Expression {
        Expression::Value(Value::Binding(Binding::Register(r)))
    }

    fn assign(r: u32, value: Expression) -> Statement {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(r)),
            value,
        }
    }

    fn next(it: Expression) -> Expression {
        Expression::Call {
            callee: Box::new(Expression::member(it, "next")),
            arguments: vec![],
        }
    }

    fn undef() -> Expression {
        Expression::Value(Value::Constant(Constant::Undefined))
    }

    fn not_undefined(e: Expression) -> Expression {
        Expression::Binary {
            op: BinaryOp::StrictNeq,
            left: Box::new(e),
            right: Box::new(undef()),
        }
    }

    fn use_of(r: u32) -> Statement {
        Statement::Expr(Expression::Call {
            callee: Box::new(Expression::Value(Value::Binding(Binding::Variable(
                "f".into(),
            )))),
            arguments: vec![reg(r)],
        })
    }

    // `x = it.next(); while (it !== undefined) { f(x) }`: the step goes back in.
    #[test]
    fn a_hoisted_step_returns_to_its_loop() {
        let before = assign(9, Expression::Value(Value::Constant(Constant::Integer(0))));
        let stmts = vec![
            before.clone(),
            assign(2, next(reg(1))),
            Statement::While {
                condition: not_undefined(reg(1)),
                body: vec![use_of(2), Statement::Continue(None)],
            },
        ];
        let out = restore_hoisted_iterator_steps(stmts);
        assert_eq!(out.len(), 2, "{out:?}");
        assert_eq!(out[0], before);
        let Statement::While { condition, body } = &out[1] else {
            panic!("{out:?}")
        };
        assert_eq!(
            *condition,
            Expression::Value(Value::Constant(Constant::Bool(true)))
        );
        assert_eq!(body[0], assign(2, next(reg(1))));
        assert_eq!(
            body[1],
            Statement::If {
                condition: Expression::member(reg(2), "done"),
                then_body: vec![Statement::Break(None)],
                else_body: vec![],
            }
        );
        assert_eq!(body[2], assign(2, Expression::member(reg(2), "value")));
        assert_eq!(body[3], use_of(2));
    }

    // The test may read a copy of the iterator taken after the step.
    #[test]
    fn a_copy_of_the_iterator_counts() {
        let stmts = vec![
            assign(2, next(reg(1))),
            assign(3, reg(1)),
            Statement::While {
                condition: not_undefined(reg(3)),
                body: vec![use_of(2)],
            },
        ];
        let out = restore_hoisted_iterator_steps(stmts);
        let [Statement::While { body, .. }] = out.as_slice() else {
            panic!("{out:?}")
        };
        assert_eq!(body[0], assign(2, next(reg(1))));
        assert_eq!(body[1], assign(3, reg(1)));
    }

    // A slot-held iterator: loaded, stepped, stored back, the copy tested. The
    // load joins the loop; the store that made the iterator does not.
    #[test]
    fn a_slot_held_iterator_brings_its_load() {
        let made = assign(1, reg(5));
        let stmts = vec![
            made.clone(),
            assign(3, reg(1)),
            assign(2, next(reg(1))),
            assign(1, reg(3)),
            Statement::While {
                condition: not_undefined(reg(3)),
                body: vec![use_of(2)],
            },
        ];
        let out = restore_hoisted_iterator_steps(stmts);
        let [m, Statement::While { body, .. }] = out.as_slice() else {
            panic!("{out:?}")
        };
        assert_eq!(*m, made);
        assert_eq!(body[0], assign(3, reg(1)));
        assert_eq!(body[1], assign(2, next(reg(1))));
        assert_eq!(body[2], assign(1, reg(3)));
    }

    // The label marker in the header stays in front of the loop, where it puts
    // the label on the `while`.
    #[test]
    fn the_label_stays_in_front() {
        let label = Statement::Comment("label0:".into());
        let stmts = vec![
            assign(2, next(reg(1))),
            label.clone(),
            Statement::While {
                condition: not_undefined(reg(1)),
                body: vec![use_of(2)],
            },
        ];
        let out = restore_hoisted_iterator_steps(stmts);
        let [l, Statement::While { body, .. }] = out.as_slice() else {
            panic!("{out:?}")
        };
        assert_eq!(*l, label);
        assert!(!body.contains(&label));
    }

    // A loop that steps inside is already whole, and stays as it is.
    #[test]
    fn a_loop_that_steps_inside_is_left() {
        let stmts = vec![
            assign(2, next(reg(1))),
            Statement::While {
                condition: not_undefined(reg(1)),
                body: vec![use_of(2), assign(2, next(reg(1)))],
            },
        ];
        assert_eq!(restore_hoisted_iterator_steps(stmts.clone()), stmts);
    }

    // Other code between the step and the loop is not a header: left.
    #[test]
    fn other_code_in_between_is_left() {
        let stmts = vec![
            assign(2, next(reg(1))),
            use_of(2),
            Statement::While {
                condition: not_undefined(reg(1)),
                body: vec![use_of(2)],
            },
        ];
        assert_eq!(restore_hoisted_iterator_steps(stmts.clone()), stmts);
    }
}
