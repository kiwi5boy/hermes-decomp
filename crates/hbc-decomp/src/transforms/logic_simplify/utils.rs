use crate::ir::{BinaryOp, Constant, Expression, UnaryOp, Value};

pub fn negate_expr(expr: Expression) -> Expression {
    // Avoid double negation
    if let Expression::Unary {
        op: UnaryOp::Not,
        operand,
    } = expr
    {
        return *operand;
    }

    // Negate equalities. Not `<` and its kin: `!(a > b)` is not `a <= b` when
    // either is NaN or converts to it (`undefined`).
    if let Expression::Binary { op, left, right } = &expr {
        let negated_op = match op {
            BinaryOp::Eq => Some(BinaryOp::Neq),
            BinaryOp::Neq => Some(BinaryOp::Eq),
            BinaryOp::StrictEq => Some(BinaryOp::StrictNeq),
            BinaryOp::StrictNeq => Some(BinaryOp::StrictEq),
            _ => None,
        };

        if let Some(new_op) = negated_op {
            return Expression::Binary {
                op: new_op,
                left: left.clone(),
                right: right.clone(),
            };
        }
    }

    // Negate boolean constants
    if let Expression::Value(Value::Constant(Constant::Bool(b))) = expr {
        return Expression::Value(Value::Constant(Constant::Bool(!b)));
    }

    // Default: wrap in !
    Expression::Unary {
        op: UnaryOp::Not,
        operand: Box::new(expr),
    }
}

// `!expr` where its value is used: `!!x` is `x` only when `x` is a boolean.
pub fn negate_value(expr: Expression) -> Expression {
    match &expr {
        Expression::Unary {
            op: UnaryOp::Not,
            operand,
        } if !is_boolean_expr(operand) => Expression::unary(UnaryOp::Not, expr),
        _ => negate_expr(expr),
    }
}

// `expr` where only its truth is asked (a condition, the operand of `!`): `!!x`
// is `x` there, whatever `x` is.
pub fn truth_of(expr: &mut Expression) {
    loop {
        let inner = match expr {
            Expression::Unary {
                op: UnaryOp::Not,
                operand,
            } => match &mut **operand {
                Expression::Unary {
                    op: UnaryOp::Not,
                    operand: inner,
                } => std::mem::replace(&mut **inner, Expression::constant(Constant::Undefined)),
                _ => return,
            },
            Expression::Binary {
                op: BinaryOp::And | BinaryOp::Or | BinaryOp::LogicalAnd | BinaryOp::LogicalOr,
                left,
                right,
            } => {
                truth_of(left);
                truth_of(right);
                return;
            }
            _ => return,
        };
        *expr = inner;
    }
}

pub fn is_truthy(expr: &Expression) -> bool {
    matches!(
        expr,
        Expression::Value(Value::Constant(Constant::Bool(true)))
    )
}

pub fn is_falsy(expr: &Expression) -> bool {
    matches!(
        expr,
        Expression::Value(Value::Constant(Constant::Bool(false)))
            | Expression::Value(Value::Constant(Constant::Null))
            | Expression::Value(Value::Constant(Constant::Undefined))
            | Expression::Value(Value::Constant(Constant::Integer(0)))
    )
}

pub fn is_boolean_expr(expr: &Expression) -> bool {
    match expr {
        Expression::Value(Value::Constant(Constant::Bool(_))) => true,
        Expression::Unary {
            op: UnaryOp::Not, ..
        } => true,
        // `a && b` is one of its operands, a boolean only when both are.
        Expression::Binary { op, left, right } => {
            matches!(
                op,
                BinaryOp::Eq
                    | BinaryOp::Neq
                    | BinaryOp::StrictEq
                    | BinaryOp::StrictNeq
                    | BinaryOp::Lt
                    | BinaryOp::Le
                    | BinaryOp::Gt
                    | BinaryOp::Ge
                    | BinaryOp::In
                    | BinaryOp::InstanceOf
            ) || matches!(
                op,
                BinaryOp::And | BinaryOp::Or | BinaryOp::LogicalAnd | BinaryOp::LogicalOr
            ) && is_boolean_expr(left)
                && is_boolean_expr(right)
        }
        _ => false,
    }
}

pub use crate::ir::is_simple_value;

// Re-export from centralized location
pub use crate::ir::exprs_equal;
