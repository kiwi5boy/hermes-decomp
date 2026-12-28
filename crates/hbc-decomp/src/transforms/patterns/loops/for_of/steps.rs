// An iterator step no recogniser took, written out as the VM runs it.
//
// `IteratorNext dst, iter, src` is printed `dst = iter.next()`. Per the opcode
// list (BytecodeList.def, v96 through v99) it also writes `iter`:
//
//     n = iter.next()
//     if n.done: iter = undefined, dst = undefined
//     else:      dst = n.value
//
// hermesc reads that second write: its done test is `iter === undefined`
// (`emitIteratorComplete`), for a for-of and for each element of an array
// pattern (`emitDestructuringArray`). The for-of and destructuring recognisers
// fold the whole protocol away and need none of it. A step they leave was
// printed wrong: the value was the result object, and the done test read an
// iterator nothing set, so it never fired. Worse, the inliner, not seeing the
// write, moved the call under that test: `done = iter === undefined; if (!done)
// v = iter.next()`. Written out, the write is an assignment like any other:
//
//     dst = iter.next(); if (dst.done) { iter = undefined; dst = undefined; } else { dst = dst.value; }
//
// `IteratorClose iter` is printed `iter.return()`, but the VM (Interpreter.cpp,
// `iteratorClose` in Operations.cpp) closes only an iterator still held, an
// object (done, the register is `undefined`), and calls `return` only if the
// iterator has one (spec GetMethod): an array's iterator has none, and the
// printed call threw. Written out:
//
//     if (iter?.return != null) { iter.return(); }
//
// which reads the `return` property twice where the VM reads it once; that
// differs only for a `return` getter with side effects.
//
// Runs right after the recognisers (F5a), on registers, before inlining. A
// `.next()` or `.return()` with no arguments there is always the opcode: a call
// in the source still carries its receiver as its first argument.
use crate::ir::{
    AssignTarget, BinaryOp, Binding, Constant, Expression, PropertyKey, Statement, Value,
};

pub fn expand_iterator_steps(stmts: Vec<Statement>) -> Vec<Statement> {
    let mut out: Vec<Statement> = Vec::with_capacity(stmts.len());
    let mut stmts = stmts.into_iter().peekable();
    while let Some(stmt) = stmts.next() {
        let stmt = crate::ir::map_nested_bodies(stmt, expand_iterator_steps);
        if let Some(iter) = close(&stmt) {
            let held = Expression::Member {
                object: Box::new(iter),
                property: PropertyKey::Ident("return".into()),
                optional: true,
            };
            out.push(Statement::If {
                condition: Expression::binary(
                    BinaryOp::Neq,
                    held,
                    Expression::Value(Value::Constant(Constant::Null)),
                ),
                then_body: vec![stmt],
                else_body: vec![],
            });
            continue;
        }
        let Some((dst, iter)) = step(&stmt, &out) else {
            out.push(stmt);
            continue;
        };
        // A loop step `restore_hoisted_iterator_steps` already wrote out: its
        // `if (dst.done) break;` follows, past copies of the iterator.
        let written_out = stmts
            .clone()
            .find(|next| breaks_when_done(next, dst) || mentions(next, dst))
            .is_some_and(|next| breaks_when_done(&next, dst));
        if written_out {
            out.push(stmt);
            continue;
        }
        let reg = |r: u32| Expression::Value(Value::Binding(Binding::Register(r)));
        let set = |r: u32, value: Expression| Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(r)),
            value,
        };
        let undefined = || Expression::Value(Value::Constant(Constant::Undefined));
        out.push(stmt);
        out.push(Statement::If {
            condition: Expression::member(reg(dst), "done"),
            then_body: vec![
                Statement::Assign {
                    target: AssignTarget::Binding(iter),
                    value: undefined(),
                },
                set(dst, undefined()),
            ],
            else_body: vec![set(dst, Expression::member(reg(dst), "value"))],
        });
    }
    out
}

// `dst = iter.next()`: dst, and what the step writes the iterator to. That is the
// register it is in; for one a generator keeps in a slot across a `yield`, printed
// `slot.next()`, the register `before` last loaded the slot into for the step.
fn step(stmt: &Statement, before: &[Statement]) -> Option<(u32, Binding)> {
    let Statement::Assign {
        target: AssignTarget::Binding(Binding::Register(dst)),
        value: Expression::Call { callee, arguments },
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
        } if p == "next" => match object.as_ref() {
            Expression::Value(Value::Binding(Binding::Register(iter))) if iter != dst => {
                Some((*dst, Binding::Register(*iter)))
            }
            Expression::Value(Value::Binding(slot @ Binding::ClosureVar { .. })) => {
                let loaded = before.iter().rev().find_map(|s| match s {
                    Statement::Assign {
                        target: AssignTarget::Binding(Binding::Register(r)),
                        value: Expression::Value(Value::Binding(b)),
                    } if b == slot => Some(Binding::Register(*r)),
                    _ => None,
                });
                Some((*dst, loaded.unwrap_or_else(|| slot.clone())))
            }
            _ => None,
        },
        _ => None,
    }
}

// `iter.return();` with `iter` in a register, or in the slot a generator keeps
// it in across a `yield`: `iter`.
fn close(stmt: &Statement) -> Option<Expression> {
    let Statement::Expr(Expression::Call { callee, arguments }) = stmt else {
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
        } if p == "return" => match object.as_ref() {
            Expression::Value(Value::Binding(
                Binding::Register(_) | Binding::ClosureVar { .. },
            )) => Some(object.as_ref().clone()),
            _ => None,
        },
        _ => None,
    }
}

fn mentions(stmt: &Statement, r: u32) -> bool {
    crate::ir::stmt_uses_register(stmt, r)
        || matches!(stmt, Statement::Assign { target: AssignTarget::Binding(Binding::Register(t)), .. } if *t == r)
}

// `if (dst.done) break;`
fn breaks_when_done(stmt: &Statement, dst: u32) -> bool {
    let Statement::If {
        condition,
        then_body,
        else_body,
    } = stmt
    else {
        return false;
    };
    else_body.is_empty()
        && matches!(then_body.as_slice(), [Statement::Break(None)])
        && *condition
            == Expression::member(
                Expression::Value(Value::Binding(Binding::Register(dst))),
                "done",
            )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reg(r: u32) -> Expression {
        Expression::Value(Value::Binding(Binding::Register(r)))
    }

    fn assign(r: u32, value: Expression) -> Statement {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(r)),
            value,
        }
    }

    fn next(it: Expression, arguments: Vec<Expression>) -> Expression {
        Expression::Call {
            callee: Box::new(Expression::member(it, "next")),
            arguments,
        }
    }

    fn undef() -> Expression {
        Expression::Value(Value::Constant(Constant::Undefined))
    }

    #[test]
    fn a_step_writes_its_iterator() {
        let out = expand_iterator_steps(vec![assign(2, next(reg(1), vec![]))]);
        assert_eq!(
            out,
            vec![
                assign(2, next(reg(1), vec![])),
                Statement::If {
                    condition: Expression::member(reg(2), "done"),
                    then_body: vec![assign(1, undef()), assign(2, undef())],
                    else_body: vec![assign(2, Expression::member(reg(2), "value"))],
                },
            ]
        );
    }

    // In a generator the iterator is loaded from its slot, and stored back after.
    #[test]
    fn a_step_of_a_slot_writes_the_register_it_was_loaded_into() {
        let slot = Binding::ClosureVar {
            level: 1,
            slot: 0,
            scope: Default::default(),
        };
        let held = Expression::Value(Value::Binding(slot.clone()));
        let step = assign(2, next(held.clone(), vec![]));
        let done = |to: Binding| Statement::If {
            condition: Expression::member(reg(2), "done"),
            then_body: vec![
                Statement::Assign {
                    target: AssignTarget::Binding(to),
                    value: undef(),
                },
                assign(2, undef()),
            ],
            else_body: vec![assign(2, Expression::member(reg(2), "value"))],
        };
        let load = assign(1, held);
        assert_eq!(
            expand_iterator_steps(vec![load.clone(), step.clone()]),
            vec![load, step.clone(), done(Binding::Register(1))]
        );
        assert_eq!(
            expand_iterator_steps(vec![step.clone()]),
            vec![step, done(slot)]
        );
    }

    // A source `it.next()` still has its receiver argument here: left.
    #[test]
    fn a_source_call_is_left() {
        let stmts = vec![assign(2, next(reg(1), vec![reg(1)]))];
        assert_eq!(expand_iterator_steps(stmts.clone()), stmts);
    }

    #[test]
    fn a_close_checks_for_its_method() {
        let close = Statement::Expr(Expression::Call {
            callee: Box::new(Expression::member(reg(1), "return")),
            arguments: vec![],
        });
        let out = expand_iterator_steps(vec![close.clone()]);
        let [Statement::If {
            condition,
            then_body,
            else_body,
        }] = out.as_slice()
        else {
            panic!("{out:?}")
        };
        assert_eq!(condition.to_string(), "r1?.return != null");
        assert_eq!(then_body, &vec![close]);
        assert!(else_body.is_empty());
    }

    // Nested bodies are reached.
    #[test]
    fn a_nested_step_is_expanded() {
        let out = expand_iterator_steps(vec![Statement::If {
            condition: reg(5),
            then_body: vec![assign(2, next(reg(1), vec![]))],
            else_body: vec![],
        }]);
        let [Statement::If { then_body, .. }] = out.as_slice() else {
            panic!("{out:?}")
        };
        assert_eq!(then_body.len(), 2);
    }

    // Nor when the iterator's copies sit between the step and its test.
    #[test]
    fn a_written_out_step_past_copies_is_left() {
        let stmts = vec![
            assign(2, next(reg(1), vec![])),
            assign(1, reg(3)),
            Statement::If {
                condition: Expression::member(reg(2), "done"),
                then_body: vec![Statement::Break(None)],
                else_body: vec![],
            },
            assign(2, Expression::member(reg(2), "value")),
        ];
        assert_eq!(expand_iterator_steps(stmts.clone()), stmts);
    }

    // A step the loop repair already wrote out is not written out twice.
    #[test]
    fn a_written_out_loop_step_is_left() {
        let stmts = vec![
            assign(2, next(reg(1), vec![])),
            Statement::If {
                condition: Expression::member(reg(2), "done"),
                then_body: vec![Statement::Break(None)],
                else_body: vec![],
            },
            assign(2, Expression::member(reg(2), "value")),
        ];
        assert_eq!(expand_iterator_steps(stmts.clone()), stmts);
    }
}
