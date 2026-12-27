// Flatten the "is it still a function" guard HBC 99 puts in front of an inlined call.
//
// When hermesc (the HBC 99 toolchain) inlines a small helper into its caller, it
// keeps the call's one observable failure: calling a non-function throws. So the
// inlined body is preceded by
//
//   JmpTypeOfIs L, f, <function>
//   LoadConstString r, "Trying to call a non-function"
//   CallBuiltin throwTypeError, r
// L:  ...the helper's body, then the rest of the caller...
//
// Structure recovery reads that as `if (typeof f === "function") { rest } else {
// throw ... }`, so every inlined call nests the whole rest of the function one
// level deeper (CoachRX's DayRenderer: three calls, three levels, and the real
// two-way branch at the bottom). The source had a call there and no nesting.
//
// The throw arm never completes, so `if (typeof f !== "function") { throw ... }`
// followed by the other arm's statements at the same level is the same program.
// Only this exact guard is reshaped: a `typeof x === "function"` test whose other
// arm is nothing but the "Trying to call a non-function" TypeError. A general
// "invert an if whose else exits" rewrite would reshape every bundle's control
// flow; this one only touches code no compiler before HBC 99 emits.

use crate::ir::{
    map_nested_bodies, AssignTarget, BinaryOp, Binding, Constant, Expression, PropertyKey,
    Statement, UnaryOp, Value,
};

use crate::transforms::helper_census::nested_lists;

const MESSAGE: &str = "Trying to call a non-function";

pub fn flatten_call_guards(stmts: Vec<Statement>) -> Vec<Statement> {
    let mut out = Vec::with_capacity(stmts.len());
    for stmt in stmts {
        let Statement::If {
            condition,
            then_body,
            else_body,
        } = stmt
        else {
            out.push(map_nested_bodies(stmt, flatten_call_guards));
            continue;
        };
        let then_body = flatten_call_guards(then_body);
        let else_body = flatten_call_guards(else_body);
        match function_test(&condition) {
            // `typeof f === "function"`: the else arm is the throw.
            Some(true) if is_non_function_throw(&else_body) && !then_body.is_empty() => {
                out.push(Statement::If {
                    condition: negate_typeof_test(condition),
                    then_body: else_body,
                    else_body: Vec::new(),
                });
                out.extend(then_body);
            }
            // `typeof f !== "function"`: the then arm is the throw.
            Some(false) if is_non_function_throw(&then_body) && !else_body.is_empty() => {
                out.push(Statement::If {
                    condition,
                    then_body,
                    else_body: Vec::new(),
                });
                out.extend(else_body);
            }
            _ => out.push(Statement::If {
                condition,
                then_body,
                else_body,
            }),
        }
    }
    out
}

// Past this many levels a function's throwing arms all become guard clauses.
const DEEP: usize = 200;

// A long table of inlined constructors nests as inlined calls do: a class of
// Babel's checks `this instanceof C` or throws, and every entry of Discord's
// stemmer tables (module 17450) put the rest of the function one level deeper,
// 590 in all, more than hermesc takes. Only in a function nested past `DEEP`:
// elsewhere the arms stay as the source most likely had them.
pub fn flatten_deep_throws(stmts: Vec<Statement>) -> Vec<Statement> {
    if !deeper_than(&stmts, DEEP) {
        return stmts;
    }
    flatten_throws(stmts)
}

fn deeper_than(stmts: &[Statement], levels: usize) -> bool {
    stmts.iter().any(|s| {
        let bodies = nested_lists(s);
        !bodies.is_empty()
            && (levels == 0 || bodies.into_iter().any(|b| deeper_than(b, levels - 1)))
    })
}

fn flatten_throws(stmts: Vec<Statement>) -> Vec<Statement> {
    let only_throws = |body: &[Statement]| {
        matches!(body.last(), Some(Statement::Throw(_)))
            && body.iter().all(|s| nested_lists(s).is_empty())
    };
    let mut out = Vec::with_capacity(stmts.len());
    for stmt in stmts {
        match map_nested_bodies(stmt, flatten_throws) {
            Statement::If {
                condition,
                then_body,
                else_body,
            } if !then_body.is_empty() && only_throws(&else_body) => {
                out.push(Statement::If {
                    condition: negate_typeof_test(condition),
                    then_body: else_body,
                    else_body: Vec::new(),
                });
                out.extend(then_body);
            }
            Statement::If {
                condition,
                then_body,
                else_body,
            } if !else_body.is_empty() && only_throws(&then_body) => {
                out.push(Statement::If {
                    condition,
                    then_body,
                    else_body: Vec::new(),
                });
                out.extend(else_body);
            }
            other => out.push(other),
        }
    }
    out
}

// The closure an inlined call's guard tests: `x` of
// `if (typeof x !== "function") { throw new TypeError(...) }`, as
// `flatten_call_guards` leaves it.
pub(crate) fn non_function_guard(stmt: &Statement) -> Option<&Expression> {
    let Statement::If {
        condition,
        then_body,
        else_body,
    } = stmt
    else {
        return None;
    };
    if !else_body.is_empty()
        || function_test(condition) != Some(false)
        || !is_non_function_throw(then_body)
    {
        return None;
    }
    fn operand(e: &Expression) -> Option<&Expression> {
        match e {
            Expression::Unary {
                op: UnaryOp::Not,
                operand: o,
            } => operand(o),
            Expression::Binary { left, .. } => match left.as_ref() {
                Expression::Unary {
                    op: UnaryOp::TypeOf,
                    operand,
                } => Some(operand),
                _ => None,
            },
            _ => None,
        }
    }
    operand(condition)
}

// `Some(true)` for `typeof x === "function"`, `Some(false)` for its negation
// (`!==`, or `!(...)` around the positive form), `None` for anything else.
fn function_test(condition: &Expression) -> Option<bool> {
    match condition {
        Expression::Unary {
            op: UnaryOp::Not,
            operand,
        } => function_test(operand).map(|p| !p),
        Expression::Binary { op, left, right } => {
            let typeof_function = matches!(
                left.as_ref(),
                Expression::Unary {
                    op: UnaryOp::TypeOf,
                    ..
                }
            ) && is_string(right, "function");
            if !typeof_function {
                return None;
            }
            match op {
                BinaryOp::StrictEq => Some(true),
                BinaryOp::StrictNeq => Some(false),
                _ => None,
            }
        }
        _ => None,
    }
}

fn negate_typeof_test(condition: Expression) -> Expression {
    match condition {
        Expression::Binary {
            op: BinaryOp::StrictEq,
            left,
            right,
        } => Expression::Binary {
            op: BinaryOp::StrictNeq,
            left,
            right,
        },
        Expression::Unary {
            op: UnaryOp::Not,
            operand,
        } => *operand,
        other => Expression::unary(UnaryOp::Not, other),
    }
}

fn is_string(expr: &Expression, text: &str) -> bool {
    matches!(expr, Expression::Value(Value::Constant(Constant::String(s))) if s == text)
}

// The arm is `throw new TypeError("Trying to call a non-function")`, the message
// either inline or loaded into a register just before (as it still is at F5).
fn is_non_function_throw(body: &[Statement]) -> bool {
    let Some((Statement::Throw(thrown), before)) = body.split_last() else {
        return false;
    };
    let Expression::New { callee, arguments } = thrown else {
        return false;
    };
    let is_type_error = matches!(
        callee.as_ref(),
        Expression::Member { property: PropertyKey::Ident(p) | PropertyKey::String(p), .. }
            if p == "TypeError"
    ) || matches!(
        callee.as_ref(),
        Expression::Value(Value::Binding(Binding::Variable(v))) if v.as_str() == "TypeError"
    );
    if !is_type_error {
        return false;
    }
    let message_loads = |s: &Statement| {
        matches!(
            s,
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(_)),
                value,
            } if is_string(value, MESSAGE)
        )
    };
    let inline = arguments.iter().any(|a| is_string(a, MESSAGE));
    let loaded = before.iter().any(message_loads);
    (inline || loaded)
        && before
            .iter()
            .all(|s| message_loads(s) || matches!(s, Statement::Comment(_)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typeof_fn(op: BinaryOp) -> Expression {
        Expression::binary(
            op,
            Expression::unary(
                UnaryOp::TypeOf,
                Expression::Value(Value::Binding(Binding::Register(4))),
            ),
            Expression::Value(Value::Constant(Constant::String("function".into()))),
        )
    }

    fn guard_throw() -> Vec<Statement> {
        vec![
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(19)),
                value: Expression::Value(Value::Constant(Constant::String(MESSAGE.into()))),
            },
            Statement::Throw(Expression::New {
                callee: Box::new(Expression::member(
                    Expression::Value(Value::Global),
                    "TypeError",
                )),
                arguments: vec![Expression::Value(Value::Binding(Binding::Register(19)))],
            }),
        ]
    }

    fn work(n: i32) -> Statement {
        Statement::Return(Some(Expression::Value(Value::Constant(Constant::Integer(
            n,
        )))))
    }

    #[test]
    fn nested_guards_become_flat_guard_clauses() {
        // if (ok) { if (ok) { return 1 } else { throw } } else { throw }
        let inner = Statement::If {
            condition: typeof_fn(BinaryOp::StrictEq),
            then_body: vec![work(1)],
            else_body: guard_throw(),
        };
        let outer = Statement::If {
            condition: typeof_fn(BinaryOp::StrictEq),
            then_body: vec![inner],
            else_body: guard_throw(),
        };
        let out = flatten_call_guards(vec![outer]);
        assert_eq!(out.len(), 3, "{out:#?}");
        for guard in &out[..2] {
            let Statement::If {
                condition,
                then_body,
                else_body,
            } = guard
            else {
                panic!("{guard:?}")
            };
            assert_eq!(function_test(condition), Some(false));
            assert!(is_non_function_throw(then_body));
            assert!(else_body.is_empty());
        }
        assert!(matches!(out[2], Statement::Return(_)));
    }

    #[test]
    fn only_a_deep_function_has_its_throwing_arms_flattened() {
        let throw = || vec![Statement::Throw(Expression::Value(Value::This))];
        let nest = |levels: usize| {
            (0..levels).fold(vec![work(1)], |inner, _| {
                vec![Statement::If {
                    condition: Expression::Value(Value::This),
                    then_body: inner,
                    else_body: throw(),
                }]
            })
        };
        let shallow = nest(DEEP);
        assert_eq!(flatten_deep_throws(shallow.clone()), shallow);
        let flat = flatten_deep_throws(nest(DEEP + 1));
        assert_eq!(flat.len(), DEEP + 2);
        assert!(!deeper_than(&flat, 1));
        assert!(matches!(flat.last(), Some(Statement::Return(_))));
    }

    #[test]
    fn other_throws_and_tests_are_left_alone() {
        let mut other_throw = guard_throw();
        other_throw[0] = Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(19)),
            value: Expression::Value(Value::Constant(Constant::String("bad input".into()))),
        };
        let stmt = Statement::If {
            condition: typeof_fn(BinaryOp::StrictEq),
            then_body: vec![work(1)],
            else_body: other_throw,
        };
        let out = flatten_call_guards(vec![stmt]);
        assert!(matches!(&out[..], [Statement::If { else_body, .. }] if !else_body.is_empty()));

        let typeof_string = Expression::binary(
            BinaryOp::StrictEq,
            Expression::unary(
                UnaryOp::TypeOf,
                Expression::Value(Value::Binding(Binding::Register(4))),
            ),
            Expression::Value(Value::Constant(Constant::String("string".into()))),
        );
        let stmt = Statement::If {
            condition: typeof_string,
            then_body: vec![work(1)],
            else_body: guard_throw(),
        };
        let out = flatten_call_guards(vec![stmt]);
        assert!(matches!(&out[..], [Statement::If { else_body, .. }] if !else_body.is_empty()));
    }
}
