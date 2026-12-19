use crate::ir::{BinaryOp, Constant, Expression, MutVisitor, Statement, UnaryOp, Value};
use std::mem;

pub fn simplify_expr(mut expr: Expression) -> Expression {
    let mut simplifier = Simplifier;
    simplifier.visit_expression(&mut expr);
    expr
}

pub fn simplify_statements(stmts: &mut Vec<Statement>) {
    let mut simplifier = Simplifier;
    simplifier.visit_statement_list(stmts);
}

pub fn simplify_stmt(mut stmt: Statement) -> Statement {
    let mut simplifier = Simplifier;
    simplifier.visit_statement(&mut stmt);
    stmt
}

struct Simplifier;

impl MutVisitor for Simplifier {
    fn visit_expression(&mut self, expr: &mut Expression) {
        // Post-order: simplify children first
        self.walk_expression(expr);

        let new_expr = match expr {
            Expression::Binary { op, left, right } => {
                let left = mem::replace(&mut **left, Expression::constant(Constant::Undefined));
                let right = mem::replace(&mut **right, Expression::constant(Constant::Undefined));
                Some(simplify_binary(*op, left, right))
            }
            Expression::Unary { op, operand } => {
                let operand =
                    mem::replace(&mut **operand, Expression::constant(Constant::Undefined));
                Some(simplify_unary(*op, operand))
            }
            Expression::Conditional {
                condition,
                then_expr,
                else_expr,
            } => match &**condition {
                Expression::Value(Value::Constant(Constant::Bool(true))) => Some(mem::replace(
                    &mut **then_expr,
                    Expression::constant(Constant::Undefined),
                )),
                Expression::Value(Value::Constant(Constant::Bool(false))) => Some(mem::replace(
                    &mut **else_expr,
                    Expression::constant(Constant::Undefined),
                )),
                _ => None,
            },
            _ => None,
        };

        if let Some(new_e) = new_expr {
            *expr = new_e;
        }
    }
}

fn simplify_binary(op: BinaryOp, left: Expression, right: Expression) -> Expression {
    // Constant folding for integers
    if let (
        Expression::Value(Value::Constant(Constant::Integer(l))),
        Expression::Value(Value::Constant(Constant::Integer(r))),
    ) = (&left, &right)
    {
        if let Some(result) = fold_int_binary(op, *l, *r) {
            return Expression::constant(Constant::Integer(result));
        }
    }

    // No identities (`x + 0`, `x * 1`, ...): without knowing `x` is a number none
    // holds. `"s" + 0` is "s0" (hermesc inlining `"s" + flags` with `flags` 0 printed
    // "s"), `x - 0` and `x * 1` convert to a number, `NaN * 0` is NaN.
    Expression::binary(op, left, right)
}

fn simplify_unary(op: UnaryOp, operand: Expression) -> Expression {
    // Double negation
    if op == UnaryOp::Not {
        if let Expression::Unary {
            op: UnaryOp::Not,
            operand: inner,
        } = operand
        {
            return *inner;
        }
    }

    // Constant folding
    if let Expression::Value(Value::Constant(c)) = &operand {
        match (op, c) {
            (UnaryOp::Not, Constant::Bool(b)) => {
                return Expression::constant(Constant::Bool(!b));
            }
            (UnaryOp::Neg, Constant::Integer(i)) => {
                return Expression::constant(Constant::Integer(-i));
            }
            _ => {}
        }
    }

    Expression::unary(op, operand)
}

fn fold_int_binary(op: BinaryOp, l: i32, r: i32) -> Option<i32> {
    match op {
        BinaryOp::Add => l.checked_add(r),
        BinaryOp::Sub => l.checked_sub(r),
        // A zero from a negative operand is -0 in JS, which an integer cannot hold.
        BinaryOp::Mul => l.checked_mul(r).filter(|&v| v != 0 || (l >= 0 && r >= 0)),
        // Only an exact quotient: `7 / 2` is 3.5.
        BinaryOp::Div if r != 0 && l.checked_rem(r) == Some(0) => {
            l.checked_div(r).filter(|&v| v != 0 || r > 0)
        }
        BinaryOp::Mod if r != 0 => l.checked_rem(r).filter(|&v| v != 0 || l >= 0),
        BinaryOp::BitAnd => Some(l & r),
        BinaryOp::BitOr => Some(l | r),
        BinaryOp::BitXor => Some(l ^ r),
        BinaryOp::Shl => Some(l << (r & 31)),
        BinaryOp::Shr => Some(l >> (r & 31)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_constant_folding() {
        let expr = Expression::binary(
            BinaryOp::Add,
            Expression::constant(Constant::Integer(2)),
            Expression::constant(Constant::Integer(3)),
        );
        let result = simplify_expr(expr);
        assert_eq!(result, Expression::constant(Constant::Integer(5)));
    }

    #[test]
    fn no_identity_without_a_known_number() {
        // `r0` may be a string: `"s" + 0` is "s0".
        let expr = Expression::binary(
            BinaryOp::Add,
            Expression::register(0),
            Expression::constant(Constant::Integer(0)),
        );
        assert_eq!(simplify_expr(expr.clone()), expr);
    }

    #[test]
    fn folds_only_what_an_integer_holds() {
        let fold = |op, l, r| {
            simplify_expr(Expression::binary(
                op,
                Expression::constant(Constant::Integer(l)),
                Expression::constant(Constant::Integer(r)),
            ))
        };
        assert_eq!(
            fold(BinaryOp::Div, 8, 2),
            Expression::constant(Constant::Integer(4))
        );
        // 3.5, -0, -0, -0: left as written.
        for (op, l, r) in [
            (BinaryOp::Div, 7, 2),
            (BinaryOp::Div, 0, -3),
            (BinaryOp::Mul, 0, -3),
            (BinaryOp::Mod, -4, 2),
        ] {
            assert!(
                matches!(fold(op, l, r), Expression::Binary { .. }),
                "{op:?} {l} {r}"
            );
        }
    }
}
