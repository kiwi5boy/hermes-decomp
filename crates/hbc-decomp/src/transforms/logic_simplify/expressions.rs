use super::utils::{
    exprs_equal, is_boolean_expr, is_falsy, is_truthy, negate_expr, negate_value, truth_of,
};
use crate::ir::{BinaryOp, Constant, Expression, UnaryOp, Value};

// `expr` where only its truth is asked: a condition or the operand of `!`. There
// `x || null`, `x && true` and `!!x` are all `x`.
pub fn simplify_condition(expr: Expression) -> Expression {
    let mut expr = match expr {
        Expression::Binary {
            op: op @ (BinaryOp::And | BinaryOp::Or),
            left,
            right,
        } => simplify_truth(op, simplify_condition(*left), simplify_condition(*right)),
        Expression::Conditional {
            condition,
            then_expr,
            else_expr,
        } => {
            let (condition, then_expr, else_expr) = (
                simplify_condition(*condition),
                simplify_condition(*then_expr),
                simplify_condition(*else_expr),
            );
            if is_truthy(&then_expr) && is_falsy(&else_expr) {
                condition
            } else if is_falsy(&then_expr) && is_truthy(&else_expr) {
                negate_expr(condition)
            } else {
                simplify_conditional(condition, then_expr, else_expr)
            }
        }
        Expression::Unary {
            op: UnaryOp::Not,
            operand,
        } => simplify_not(simplify_condition(*operand), negate_expr),
        other => simplify_expr(other),
    };
    truth_of(&mut expr);
    expr
}

// `expr` where its value is used.
pub fn simplify_expr(expr: Expression) -> Expression {
    match expr {
        Expression::Unary {
            op: UnaryOp::Not,
            operand,
        } => simplify_not(simplify_condition(*operand), negate_value),

        Expression::Binary { op, left, right } => {
            simplify_binary(op, simplify_expr(*left), simplify_expr(*right))
        }

        Expression::Conditional {
            condition,
            then_expr,
            else_expr,
        } => simplify_conditional(
            simplify_condition(*condition),
            simplify_expr(*then_expr),
            simplify_expr(*else_expr),
        ),

        // Recursively simplify sub-expressions
        Expression::Call { callee, arguments } => Expression::Call {
            callee: Box::new(simplify_expr(*callee)),
            arguments: arguments.into_iter().map(simplify_expr).collect(),
        },
        Expression::New { callee, arguments } => Expression::New {
            callee: Box::new(simplify_expr(*callee)),
            arguments: arguments.into_iter().map(simplify_expr).collect(),
        },
        Expression::Member {
            object,
            property,
            optional,
        } => Expression::Member {
            object: Box::new(simplify_expr(*object)),
            property: property.map_computed(simplify_expr),
            optional,
        },
        Expression::Array { elements } => Expression::Array {
            elements: elements.into_iter().map(|e| e.map(simplify_expr)).collect(),
        },
        Expression::Object { properties } => Expression::Object {
            properties: properties
                .into_iter()
                .map(|p| crate::ir::ObjectProperty {
                    key: p.key.map_computed(simplify_expr),
                    value: simplify_expr(p.value),
                })
                .collect(),
        },
        Expression::Assignment { target, value } => Expression::Assignment {
            target: Box::new(crate::ir::map_target_expressions(
                *target,
                &mut simplify_expr,
            )),
            value: Box::new(simplify_expr(*value)),
        },
        Expression::Spread(inner) => Expression::Spread(Box::new(simplify_expr(*inner))),
        Expression::Await(inner) => Expression::Await(Box::new(simplify_expr(*inner))),
        Expression::Yield { value, delegate } => Expression::Yield {
            value: Box::new(simplify_expr(*value)),
            delegate,
        },
        other => other,
    }
}

// Simplify `!operand`: double negation, De Morgan's laws, constant folding.
// `negate` is `negate_value` where the result's value is used, `negate_expr` where
// only its truth is.
fn simplify_not(operand: Expression, negate: fn(Expression) -> Expression) -> Expression {
    // !!x → x
    if matches!(
        &operand,
        Expression::Unary {
            op: UnaryOp::Not,
            ..
        }
    ) {
        return negate(operand);
    }

    // De Morgan's Law: !(a || b) → !a && !b
    if let Expression::Binary {
        op: BinaryOp::Or,
        left,
        right,
    } = &operand
    {
        return Expression::Binary {
            op: BinaryOp::And,
            left: Box::new(negate(*left.clone())),
            right: Box::new(negate(*right.clone())),
        };
    }

    // De Morgan's Law: !(a && b) → !a || !b
    if let Expression::Binary {
        op: BinaryOp::And,
        left,
        right,
    } = &operand
    {
        return Expression::Binary {
            op: BinaryOp::Or,
            left: Box::new(negate(*left.clone())),
            right: Box::new(negate(*right.clone())),
        };
    }

    // !true → false, !false → true
    if let Expression::Value(Value::Constant(Constant::Bool(b))) = &operand {
        return Expression::Value(Value::Constant(Constant::Bool(!b)));
    }

    Expression::Unary {
        op: UnaryOp::Not,
        operand: Box::new(operand),
    }
}

// `a && b` and `a || b` where only the truth of the result is asked.
fn simplify_truth(op: BinaryOp, left: Expression, right: Expression) -> Expression {
    let quiet = !left.has_side_effects();
    match op {
        // x || false → x, false || x → x, x || true → true, x || x → x
        BinaryOp::Or => {
            if is_falsy(&right) {
                return left;
            }
            if is_falsy(&left) {
                return right;
            }
            if is_truthy(&left) || (is_truthy(&right) && quiet) {
                return Expression::Value(Value::Constant(Constant::Bool(true)));
            }
        }
        // x && true → x, true && x → x, x && false → false, x && x → x
        _ => {
            if is_truthy(&right) {
                return left;
            }
            if is_truthy(&left) {
                return right;
            }
            if is_falsy(&left) || (is_falsy(&right) && quiet) {
                return Expression::Value(Value::Constant(Constant::Bool(false)));
            }
        }
    }
    if exprs_equal(&left, &right) && quiet {
        return left;
    }
    Expression::binary(op, left, right)
}

fn is_false(e: &Expression) -> bool {
    matches!(e, Expression::Value(Value::Constant(Constant::Bool(false))))
}

// Simplify binary operations where the value is used. `x || null` is not `x`: it
// is `null` for any other falsy `x`.
fn simplify_binary(op: BinaryOp, left: Expression, right: Expression) -> Expression {
    match op {
        BinaryOp::Or => {
            if is_falsy(&left) {
                return right;
            }
            if is_truthy(&left) || (is_false(&right) && is_boolean_expr(&left)) {
                return left;
            }
            if exprs_equal(&left, &right) && !left.has_side_effects() {
                return left;
            }
        }
        BinaryOp::And => {
            if is_truthy(&left) {
                return right;
            }
            if is_falsy(&left) || (is_truthy(&right) && is_boolean_expr(&left)) {
                return left;
            }
            if exprs_equal(&left, &right) && !left.has_side_effects() {
                return left;
            }
        }
        // `x !== x` is how code tests for NaN, so only a value that equals itself folds.
        BinaryOp::StrictEq | BinaryOp::StrictNeq
            if equals_itself(&left) && exprs_equal(&left, &right) =>
        {
            return Expression::Value(Value::Constant(Constant::Bool(op == BinaryOp::StrictEq)));
        }
        _ => {}
    }

    Expression::Binary {
        op,
        left: Box::new(left),
        right: Box::new(right),
    }
}

fn equals_itself(e: &Expression) -> bool {
    match e {
        Expression::Value(Value::Constant(Constant::Number(n))) => !n.is_nan(),
        Expression::Value(v) => matches!(v, Value::Constant(_) | Value::Global),
        _ => false,
    }
}

// Simplify ternary: constant condition, equal branches, boolean identity/negation.
fn simplify_conditional(
    condition: Expression,
    then_expr: Expression,
    else_expr: Expression,
) -> Expression {
    if is_truthy(&condition) {
        return then_expr;
    }
    if is_falsy(&condition) {
        return else_expr;
    }

    // c ? x : x → x, unless `c` calls something (`enabled() ? false : false`) or reads a
    // property (`w > sizes.tablet ? s.flex : s.flex`), which may run a getter or throw.
    if exprs_equal(&then_expr, &else_expr)
        && !condition.has_side_effects()
        && !crate::transforms::optimize::reads_property(&condition)
    {
        return then_expr;
    }

    // c ? true : false → c (when c is boolean)
    if is_truthy(&then_expr) && is_false(&else_expr) && is_boolean_expr(&condition) {
        return condition;
    }

    // c ? false : true → !c
    if is_false(&then_expr) && is_truthy(&else_expr) {
        return negate_value(condition);
    }

    Expression::Conditional {
        condition: Box::new(condition),
        then_expr: Box::new(then_expr),
        else_expr: Box::new(else_expr),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_double_negation() {
        // !!true → true
        let expr = Expression::Unary {
            op: UnaryOp::Not,
            operand: Box::new(Expression::Unary {
                op: UnaryOp::Not,
                operand: Box::new(Expression::Value(Value::Constant(Constant::Bool(true)))),
            }),
        };

        let result = simplify_expr(expr);
        assert!(matches!(
            result,
            Expression::Value(Value::Constant(Constant::Bool(true)))
        ));
    }

    #[test]
    fn test_de_morgan_or() {
        // !(a || b) → !a && !b
        let a = Expression::Value(Value::Binding(crate::ir::Binding::Variable("a".into())));
        let b = Expression::Value(Value::Binding(crate::ir::Binding::Variable("b".into())));
        let expr = Expression::Unary {
            op: UnaryOp::Not,
            operand: Box::new(Expression::Binary {
                op: BinaryOp::Or,
                left: Box::new(a),
                right: Box::new(b),
            }),
        };

        let result = simplify_expr(expr);
        assert!(matches!(
            result,
            Expression::Binary {
                op: BinaryOp::And,
                ..
            }
        ));
    }

    #[test]
    fn test_de_morgan_and() {
        // !(a && b) → !a || !b
        let a = Expression::Value(Value::Binding(crate::ir::Binding::Variable("a".into())));
        let b = Expression::Value(Value::Binding(crate::ir::Binding::Variable("b".into())));
        let expr = Expression::Unary {
            op: UnaryOp::Not,
            operand: Box::new(Expression::Binary {
                op: BinaryOp::And,
                left: Box::new(a),
                right: Box::new(b),
            }),
        };

        let result = simplify_expr(expr);
        assert!(matches!(
            result,
            Expression::Binary {
                op: BinaryOp::Or,
                ..
            }
        ));
    }

    #[test]
    fn test_or_identity() {
        // x || false → x
        let x = Expression::Value(Value::Binding(crate::ir::Binding::Variable("x".into())));
        let expr = Expression::Binary {
            op: BinaryOp::Or,
            left: Box::new(x.clone()),
            right: Box::new(Expression::Value(Value::Constant(Constant::Bool(false)))),
        };

        let result = simplify_condition(expr);
        assert!(
            matches!(result, Expression::Value(Value::Binding(crate::ir::Binding::Variable(ref v))) if v == "x")
        );
    }

    #[test]
    fn test_and_identity() {
        // x && true → x
        let x = Expression::Value(Value::Binding(crate::ir::Binding::Variable("x".into())));
        let expr = Expression::Binary {
            op: BinaryOp::And,
            left: Box::new(x.clone()),
            right: Box::new(Expression::Value(Value::Constant(Constant::Bool(true)))),
        };

        let result = simplify_condition(expr);
        assert!(
            matches!(result, Expression::Value(Value::Binding(crate::ir::Binding::Variable(ref v))) if v == "x")
        );
    }

    #[test]
    fn test_ternary_constant_condition() {
        // true ? a : b → a
        let a = Expression::Value(Value::Binding(crate::ir::Binding::Variable("a".into())));
        let b = Expression::Value(Value::Binding(crate::ir::Binding::Variable("b".into())));
        let expr = Expression::Conditional {
            condition: Box::new(Expression::Value(Value::Constant(Constant::Bool(true)))),
            then_expr: Box::new(a),
            else_expr: Box::new(b),
        };

        let result = simplify_expr(expr);
        assert!(
            matches!(result, Expression::Value(Value::Binding(crate::ir::Binding::Variable(ref v))) if v == "a")
        );
    }

    // `!!x`, `x || null`, `x && true` are `x` in a condition only.
    #[test]
    fn a_used_value_keeps_its_conversion() {
        let x = || Expression::Value(Value::Binding(crate::ir::Binding::Variable("x".into())));
        let k = |c| Expression::Value(Value::Constant(c));
        let not = |e| Expression::unary(UnaryOp::Not, e);
        for e in [
            not(not(x())),
            Expression::binary(BinaryOp::Or, x(), k(Constant::Null)),
            Expression::binary(BinaryOp::Or, x(), k(Constant::Bool(false))),
            Expression::binary(BinaryOp::And, x(), k(Constant::Bool(true))),
        ] {
            assert_eq!(simplify_expr(e.clone()), e);
            assert_eq!(simplify_condition(e), x());
        }
        // A boolean needs no conversion.
        assert_eq!(simplify_expr(not(not(not(x())))), not(x()));
        let eq = Expression::binary(BinaryOp::StrictEq, x(), k(Constant::Null));
        assert_eq!(simplify_expr(not(not(eq.clone()))), eq);
    }

    #[test]
    fn a_call_is_not_simplified_away() {
        let f = || {
            Expression::call(
                Expression::Value(Value::Binding(crate::ir::Binding::Variable("f".into()))),
                vec![],
            )
        };
        let no = || Expression::Value(Value::Constant(Constant::Bool(false)));
        for e in [
            Expression::Conditional {
                condition: Box::new(f()),
                then_expr: Box::new(no()),
                else_expr: Box::new(no()),
            },
            Expression::binary(BinaryOp::And, f(), no()),
            Expression::binary(BinaryOp::And, f(), f()),
        ] {
            assert_eq!(simplify_expr(e.clone()), e);
        }
    }

    #[test]
    fn test_negate_comparison() {
        // !(x === y) → x !== y
        let x = Expression::Value(Value::Binding(crate::ir::Binding::Variable("x".into())));
        let y = Expression::Value(Value::Binding(crate::ir::Binding::Variable("y".into())));
        let inner = Expression::Binary {
            op: BinaryOp::StrictEq,
            left: Box::new(x),
            right: Box::new(y),
        };

        let result = negate_expr(inner);
        assert!(matches!(
            result,
            Expression::Binary {
                op: BinaryOp::StrictNeq,
                ..
            }
        ));
    }
}
