use super::utils::{exprs_equal, is_null, is_undefined};
use crate::ir::{BinaryOp, Constant, Expression, Statement, Value};

// Detect string concatenation patterns and convert to template literals.
// Pattern: "prefix" + x + "suffix" → `prefix${x}suffix`
//
// Hermes often optimizes template literals into simple string concatenations.
// We try to reverse this by looking for chains of `BinaryOp::Add`.
// If we find a chain mixing string constants and expressions, we assume it was a template literal.
pub fn detect_string_concat(stmts: Vec<Statement>) -> Vec<Statement> {
    stmts
        .into_iter()
        .map(|stmt| match stmt {
            Statement::Assign { target, value } => Statement::Assign {
                target,
                value: transform_string_concat(value),
            },
            Statement::If {
                condition,
                then_body,
                else_body,
            } => Statement::If {
                condition: transform_string_concat(condition),
                then_body: detect_string_concat(then_body),
                else_body: detect_string_concat(else_body),
            },
            Statement::While { condition, body } => Statement::While {
                condition: transform_string_concat(condition),
                body: detect_string_concat(body),
            },
            Statement::Block(inner) => Statement::Block(detect_string_concat(inner)),
            other => other,
        })
        .collect()
}

// Not into the arguments of a `new`, or a list: what is added there with `+` was written so as
// often as not, and both read the same.
fn transform_string_concat(expr: Expression) -> Expression {
    // Only check top-level Add operations for template literal conversion
    if let Expression::Binary {
        op: BinaryOp::Add, ..
    } = &expr
    {
        if let Some((quasis, exprs)) = try_extract_template_literal(&expr) {
            // Only convert if there's at least one string literal AND at least one expression
            let has_string = quasis.iter().any(|s| !s.is_empty());
            if has_string && !exprs.is_empty() {
                return Expression::TemplateLiteral {
                    quasis,
                    expressions: exprs,
                };
            }
        }
    }

    // Recursively transform sub-expressions
    match expr {
        Expression::Binary { op, left, right } => Expression::Binary {
            op,
            left: Box::new(transform_string_concat(*left)),
            right: Box::new(transform_string_concat(*right)),
        },
        Expression::Call { callee, arguments } => Expression::Call {
            callee: Box::new(transform_string_concat(*callee)),
            arguments: arguments.into_iter().map(transform_string_concat).collect(),
        },
        Expression::Member {
            object,
            property,
            optional,
        } => Expression::Member {
            object: Box::new(transform_string_concat(*object)),
            property,
            optional,
        },
        other => other,
    }
}

// The parts of a string concatenation, left to right; None when nothing says `expr`
// is one. `n + 1` and the group in `s + (n + 1)` add, and stay one part.
fn concat_parts(expr: &Expression) -> Option<Vec<&Expression>> {
    match expr {
        Expression::Value(Value::Constant(Constant::String(_)))
        | Expression::TemplateLiteral { .. } => Some(vec![expr]),
        Expression::Binary {
            op: BinaryOp::Add,
            left,
            right,
        } => {
            let (l, r) = (concat_parts(left), concat_parts(right));
            if l.is_none() && r.is_none() {
                return None;
            }
            let mut parts = l.unwrap_or_else(|| vec![left]);
            parts.extend(r.unwrap_or_else(|| vec![right]));
            Some(parts)
        }
        _ => None,
    }
}

// The quasis and expressions of the template literal a concatenation is.
fn try_extract_template_literal(expr: &Expression) -> Option<(Vec<String>, Vec<Expression>)> {
    let mut quasis = Vec::new();
    let mut expressions = Vec::new();
    let mut current = String::new();
    for part in concat_parts(expr)? {
        if let Expression::Value(Value::Constant(Constant::String(s))) = part {
            current.push_str(s);
        } else {
            quasis.push(std::mem::take(&mut current));
            expressions.push(part.clone());
        }
    }
    quasis.push(current);
    Some((quasis, expressions))
}

// Detect nullish coalescing: `x == null ? default : x` → `x ?? default`
//
// This pattern is common in transpiled code (Babel/TypeScript).
// We look for a ternary operator where the condition checks if a value is null/undefined,
// and the branches correspond to the value itself or a default.
// Note: In strict nullish coalescing `??`, only null/undefined trigger the default.
pub fn detect_nullish_coalescing(stmts: Vec<Statement>) -> Vec<Statement> {
    stmts
        .into_iter()
        .map(|stmt| match stmt {
            Statement::Assign { target, value } => Statement::Assign {
                target,
                value: transform_nullish(value),
            },
            Statement::If {
                condition,
                then_body,
                else_body,
            } => Statement::If {
                condition: transform_nullish(condition),
                then_body: detect_nullish_coalescing(then_body),
                else_body: detect_nullish_coalescing(else_body),
            },
            Statement::While { condition, body } => Statement::While {
                condition: transform_nullish(condition),
                body: detect_nullish_coalescing(body),
            },
            Statement::Block(inner) => Statement::Block(detect_nullish_coalescing(inner)),
            other => other,
        })
        .collect()
}

fn transform_nullish(expr: Expression) -> Expression {
    match expr {
        // x == null ? default : x  →  x ?? default
        Expression::Conditional {
            condition,
            then_expr,
            else_expr,
        } => {
            if let Expression::Binary {
                op: BinaryOp::Eq,
                left,
                right,
            } = condition.as_ref()
            {
                if is_null(right) && exprs_equal(left, &else_expr) {
                    return Expression::Binary {
                        op: BinaryOp::NullishCoalesce,
                        left: Box::new(transform_nullish(*else_expr)),
                        right: Box::new(transform_nullish(*then_expr)),
                    };
                }
                if is_null(left) && exprs_equal(right, &else_expr) {
                    return Expression::Binary {
                        op: BinaryOp::NullishCoalesce,
                        left: Box::new(transform_nullish(*else_expr)),
                        right: Box::new(transform_nullish(*then_expr)),
                    };
                }
            }
            Expression::Conditional {
                condition: Box::new(transform_nullish(*condition)),
                then_expr: Box::new(transform_nullish(*then_expr)),
                else_expr: Box::new(transform_nullish(*else_expr)),
            }
        }
        Expression::Binary { op, left, right } => Expression::Binary {
            op,
            left: Box::new(transform_nullish(*left)),
            right: Box::new(transform_nullish(*right)),
        },
        Expression::Unary { op, operand } => Expression::Unary {
            op,
            operand: Box::new(transform_nullish(*operand)),
        },
        Expression::Call { callee, arguments } => Expression::Call {
            callee: Box::new(transform_nullish(*callee)),
            arguments: arguments.into_iter().map(transform_nullish).collect(),
        },
        Expression::Member {
            object,
            property,
            optional,
        } => Expression::Member {
            object: Box::new(transform_nullish(*object)),
            property,
            optional,
        },
        other => other,
    }
}

// Detect optional chaining patterns: `x == null ? undefined : x.y` → `x?.y`
//
// Optional chaining (`?.`) guards property access against null/undefined.
// Transpilers generate a check before access. We recover the syntax by detecting:
// - A null check on the object.
// - Returning `undefined` if null.
// - Accessing the property if not null.
pub fn detect_optional_chaining(stmts: Vec<Statement>) -> Vec<Statement> {
    stmts
        .into_iter()
        .map(|stmt| match stmt {
            Statement::Assign { target, value } => Statement::Assign {
                target,
                value: transform_optional_chain(value),
            },
            Statement::If {
                condition,
                then_body,
                else_body,
            } => Statement::If {
                condition: transform_optional_chain(condition),
                then_body: detect_optional_chaining(then_body),
                else_body: detect_optional_chaining(else_body),
            },
            Statement::While { condition, body } => Statement::While {
                condition: transform_optional_chain(condition),
                body: detect_optional_chaining(body),
            },
            Statement::Block(inner) => Statement::Block(detect_optional_chaining(inner)),
            other => other,
        })
        .collect()
}

fn transform_optional_chain(expr: Expression) -> Expression {
    match expr {
        // x == null ? undefined : x.y  →  x?.y
        Expression::Conditional {
            condition,
            then_expr,
            else_expr,
        } => {
            if is_undefined(&then_expr) {
                if let Expression::Binary {
                    op: BinaryOp::Eq,
                    left,
                    right,
                } = condition.as_ref()
                {
                    if is_null(right) || is_null(left) {
                        let check_var = if is_null(right) { left } else { right };
                        // Check if else_expr is accessing a property of check_var
                        if let Expression::Member {
                            object, property, ..
                        } = else_expr.as_ref()
                        {
                            if exprs_equal(check_var, object) {
                                return Expression::Member {
                                    object: Box::new(transform_optional_chain(*object.clone())),
                                    property: property.clone(),
                                    optional: true,
                                };
                            }
                        }
                    }
                }
            }
            Expression::Conditional {
                condition: Box::new(transform_optional_chain(*condition)),
                then_expr: Box::new(transform_optional_chain(*then_expr)),
                else_expr: Box::new(transform_optional_chain(*else_expr)),
            }
        }
        Expression::Binary { op, left, right } => Expression::Binary {
            op,
            left: Box::new(transform_optional_chain(*left)),
            right: Box::new(transform_optional_chain(*right)),
        },
        Expression::Member {
            object,
            property,
            optional,
        } => Expression::Member {
            object: Box::new(transform_optional_chain(*object)),
            property,
            optional,
        },
        Expression::Call { callee, arguments } => Expression::Call {
            callee: Box::new(transform_optional_chain(*callee)),
            arguments: arguments
                .into_iter()
                .map(transform_optional_chain)
                .collect(),
        },
        other => other,
    }
}

// Detect logical AND/OR patterns.
//
// In Bytecode/IR, logical operators (`&&`, `||`) are often represented as conditional jumps or ternary expressions.
// - `x || y` is `x ? x : y`
// - `x && y` is `x ? y : x`
// We detect these structural patterns to restore the original operators.
pub fn detect_logical_patterns(stmts: Vec<Statement>) -> Vec<Statement> {
    stmts
        .into_iter()
        .map(|stmt| match stmt {
            Statement::Assign { target, value } => Statement::Assign {
                target,
                value: transform_logical(value),
            },
            Statement::If {
                condition,
                then_body,
                else_body,
            } => Statement::If {
                condition: transform_logical(condition),
                then_body: detect_logical_patterns(then_body),
                else_body: detect_logical_patterns(else_body),
            },
            Statement::While { condition, body } => Statement::While {
                condition: transform_logical(condition),
                body: detect_logical_patterns(body),
            },
            other => other,
        })
        .collect()
}

fn transform_logical(expr: Expression) -> Expression {
    match expr {
        // x ? x : y  →  x || y
        Expression::Conditional {
            condition,
            then_expr,
            else_expr,
        } => {
            if exprs_equal(&condition, &then_expr) {
                return Expression::Binary {
                    op: BinaryOp::LogicalOr,
                    left: Box::new(transform_logical(*condition)),
                    right: Box::new(transform_logical(*else_expr)),
                };
            }
            // x ? y : x  →  x && y
            if exprs_equal(&condition, &else_expr) {
                return Expression::Binary {
                    op: BinaryOp::LogicalAnd,
                    left: Box::new(transform_logical(*condition)),
                    right: Box::new(transform_logical(*then_expr)),
                };
            }
            Expression::Conditional {
                condition: Box::new(transform_logical(*condition)),
                then_expr: Box::new(transform_logical(*then_expr)),
                else_expr: Box::new(transform_logical(*else_expr)),
            }
        }
        Expression::Binary { op, left, right } => Expression::Binary {
            op,
            left: Box::new(transform_logical(*left)),
            right: Box::new(transform_logical(*right)),
        },
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_nullish_coalescing() {
        // x == null ? "default" : x  →  x ?? "default"
        let expr = Expression::Conditional {
            condition: Box::new(Expression::binary(
                BinaryOp::Eq,
                Expression::Value(Value::Binding(crate::ir::Binding::Register(0))),
                Expression::constant(Constant::Null),
            )),
            then_expr: Box::new(Expression::constant(Constant::String(
                "default".to_string(),
            ))),
            else_expr: Box::new(Expression::Value(Value::Binding(
                crate::ir::Binding::Register(0),
            ))),
        };

        let result = transform_nullish(expr);

        if let Expression::Binary {
            op: BinaryOp::NullishCoalesce,
            ..
        } = result
        {
            // Success
        } else {
            panic!("Expected nullish coalescing");
        }
    }
}
