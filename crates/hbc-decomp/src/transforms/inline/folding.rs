// Object/Array literal folding passes.

use crate::ir::{
    map_nested_bodies_mut, AssignTarget, Binding, Expression, ObjectProperty, PropertyKey,
    Statement, Value, VarKind,
};

use super::eval_order::{passes_later, passes_later_elements, Changing};

// === Object literal folding pass ===
// Folds `obj = {}; obj.a = 1; obj.b = 2;` -> `obj = { a: 1, b: 2 }`

// Fold sequential property assignments into the preceding object literal initialization.
// Works on both `let obj = {}; obj.a = 1;` and `obj = {}; obj.a = 1;` patterns.
pub fn fold_object_literals(stmts: Vec<Statement>, changing: Changing<'_>) -> Vec<Statement> {
    let mut result: Vec<Statement> = Vec::with_capacity(stmts.len());
    let mut iter = stmts.into_iter().peekable();

    while let Some(stmt) = iter.next() {
        // Try to detect an object initialization statement
        let (obj_name, mut properties, is_let, var_kind) = match &stmt {
            Statement::Let {
                name,
                value: Expression::Object { properties },
                kind,
            } => (name.clone(), properties.clone(), true, Some(*kind)),
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(name)),
                value: Expression::Object { properties },
            } => (name.clone(), properties.clone(), false, None),
            _ => {
                let mut s = stmt;
                fold_object_literals_recurse(&mut s, changing);
                result.push(s);
                continue;
            }
        };

        // Collect consecutive property assignments to this object
        let mut folded_count = 0;
        while let Some(next) = iter.peek() {
            match next {
                Statement::Assign {
                    target:
                        AssignTarget::Member {
                            object, property, ..
                        },
                    value,
                } => {
                    // Check object is Variable(obj_name)
                    if !matches!(object, Expression::Value(Value::Binding(Binding::Variable(n))) if n == &obj_name)
                    {
                        break;
                    }
                    // Don't fold if value references the object itself (e.g. obj.constructor = obj)
                    if expr_references_var(value, &obj_name) {
                        break;
                    }
                    // Check if property already exists -- if so, replace its value
                    let key = PropertyKey::Ident(property.clone());
                    if let Some(at) = properties.iter().position(|p| p.key.is_named(property)) {
                        // A computed key after it may be the same property.
                        if properties[at..].iter().any(|p| p.key.computed().is_some()) {
                            break;
                        }
                        // The overwritten value ran, and the new one runs after
                        // the values that follow it.
                        if properties[at].value.has_side_effects()
                            || !passes_later(&properties, at, value, changing)
                        {
                            break;
                        }
                        properties[at].value = value.clone();
                    } else {
                        properties.push(ObjectProperty {
                            key,
                            value: value.clone(),
                        });
                    }
                    folded_count += 1;
                    iter.next(); // consume
                }
                // `obj[k] = v`, `{ [k]: v }` in the source. A constant key is a slot
                // number or an array index, for the slot folds.
                Statement::Assign {
                    target: AssignTarget::Index { object, key },
                    value,
                } => {
                    if !matches!(object, Expression::Value(Value::Binding(Binding::Variable(n))) if n == &obj_name)
                        || matches!(key, Expression::Value(Value::Constant(_)))
                        || crate::ir::expr::display::private_field_name(key).is_some()
                        || expr_references_var(key, &obj_name)
                        || expr_references_var(value, &obj_name)
                    {
                        break;
                    }
                    properties.push(ObjectProperty {
                        key: PropertyKey::Computed(Box::new(key.clone())),
                        value: value.clone(),
                    });
                    folded_count += 1;
                    iter.next();
                }
                // Stop at any non-property-assignment statement
                _ => break,
            }
        }

        if folded_count > 0 {
            // Reconstruct with the folded properties
            let obj_expr = Expression::Object { properties };
            let mut s = if is_let {
                Statement::Let {
                    name: obj_name,
                    value: obj_expr,
                    kind: var_kind.unwrap_or(VarKind::Let),
                }
            } else {
                Statement::Assign {
                    target: AssignTarget::Binding(Binding::Variable(obj_name)),
                    value: obj_expr,
                }
            };
            fold_object_literals_recurse(&mut s, changing);
            result.push(s);
        } else {
            let mut s = stmt;
            fold_object_literals_recurse(&mut s, changing);
            result.push(s);
        }
    }

    result
}

fn fold_object_literals_recurse(stmt: &mut Statement, changing: Changing<'_>) {
    map_nested_bodies_mut(stmt, |b| fold_object_literals(b, changing));
}

// Check if an expression references a specific variable name.
fn expr_references_var(expr: &Expression, var_name: &str) -> bool {
    match expr {
        Expression::Value(Value::Binding(Binding::Variable(name))) => name == var_name,
        Expression::Binary { left, right, .. } => {
            expr_references_var(left, var_name) || expr_references_var(right, var_name)
        }
        Expression::Unary { operand, .. } => expr_references_var(operand, var_name),
        Expression::Call { callee, arguments } => {
            expr_references_var(callee, var_name)
                || arguments.iter().any(|a| expr_references_var(a, var_name))
        }
        Expression::New { callee, arguments } => {
            expr_references_var(callee, var_name)
                || arguments.iter().any(|a| expr_references_var(a, var_name))
        }
        Expression::Member {
            object, property, ..
        } => {
            expr_references_var(object, var_name)
                || property
                    .computed()
                    .is_some_and(|k| expr_references_var(k, var_name))
        }
        Expression::Conditional {
            condition,
            then_expr,
            else_expr,
        } => {
            expr_references_var(condition, var_name)
                || expr_references_var(then_expr, var_name)
                || expr_references_var(else_expr, var_name)
        }
        Expression::Array { elements } => elements
            .iter()
            .flatten()
            .any(|e| expr_references_var(e, var_name)),
        Expression::Object { properties } => properties.iter().any(|p| {
            p.key
                .computed()
                .is_some_and(|k| expr_references_var(k, var_name))
                || expr_references_var(&p.value, var_name)
        }),
        Expression::Assignment { target, value } => {
            let mut hit = false;
            crate::ir::for_each_target_expression(target, &mut |e| {
                hit |= expr_references_var(e, var_name)
            });
            hit || expr_references_var(value, var_name)
        }
        Expression::Spread(inner) => expr_references_var(inner, var_name),
        _ => false,
    }
}

// === Array literal folding pass ===
// Folds `items = []; items[0] = x; items[1] = y;` -> `items = [x, y]`
// Also handles sparse arrays: `items = [, ]; items[0] = x; items[1] = y;` -> `items = [x, y]`

// Fold sequential index assignments into the preceding array literal initialization.
pub fn fold_array_literals(stmts: Vec<Statement>, changing: Changing<'_>) -> Vec<Statement> {
    let mut result: Vec<Statement> = Vec::with_capacity(stmts.len());
    let mut iter = stmts.into_iter().peekable();

    while let Some(stmt) = iter.next() {
        // Try to detect an array initialization statement
        let (arr_name, mut elements, is_let, var_kind) = match &stmt {
            Statement::Let {
                name,
                value: Expression::Array { elements },
                kind,
            } => (name.clone(), elements.clone(), true, Some(*kind)),
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(name)),
                value: Expression::Array { elements },
            } => (name.clone(), elements.clone(), false, None),
            _ => {
                let mut s = stmt;
                fold_array_literals_recurse(&mut s, changing);
                result.push(s);
                continue;
            }
        };

        // Collect consecutive index assignments to this array
        let mut folded_count = 0;
        while let Some(next) = iter.peek() {
            match next {
                Statement::Assign {
                    target: AssignTarget::Index { object, key },
                    value,
                } => {
                    // Check object is Variable(arr_name)
                    if !matches!(object, Expression::Value(Value::Binding(Binding::Variable(n))) if n == &arr_name)
                    {
                        break;
                    }
                    // Check key is a constant integer index
                    let idx = match key {
                        Expression::Value(Value::Constant(crate::ir::Constant::Integer(i))) => {
                            *i as usize
                        }
                        _ => break,
                    };
                    // The array itself is read, or the overwritten value ran.
                    if expr_references_var(value, &arr_name)
                        || elements
                            .get(idx)
                            .and_then(Option::as_ref)
                            .is_some_and(Expression::has_side_effects)
                        || !passes_later_elements(&elements, idx, value, changing)
                    {
                        break;
                    }
                    // Extend elements array if needed
                    while elements.len() <= idx {
                        elements.push(None);
                    }
                    elements[idx] = Some(value.clone());
                    folded_count += 1;
                    iter.next(); // consume
                }
                _ => break,
            }
        }

        if folded_count > 0 {
            let arr_expr = Expression::Array { elements };
            let mut s = if is_let {
                Statement::Let {
                    name: arr_name,
                    value: arr_expr,
                    kind: var_kind.unwrap_or(VarKind::Let),
                }
            } else {
                Statement::Assign {
                    target: AssignTarget::Binding(Binding::Variable(arr_name)),
                    value: arr_expr,
                }
            };
            fold_array_literals_recurse(&mut s, changing);
            result.push(s);
        } else {
            let mut s = stmt;
            fold_array_literals_recurse(&mut s, changing);
            result.push(s);
        }
    }

    result
}

fn fold_array_literals_recurse(stmt: &mut Statement, changing: Changing<'_>) {
    map_nested_bodies_mut(stmt, |b| fold_array_literals(b, changing));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn var(name: &str) -> Expression {
        Expression::Value(Value::Binding(Binding::Variable(name.into())))
    }

    // `o = {}; o[k] = a; o.x = b; o[j] = c` keeps the order the keys were added in.
    #[test]
    fn computed_keys_fold_in_order() {
        let index = |key: &str, value: &str| Statement::Assign {
            target: AssignTarget::Index {
                object: var("o"),
                key: var(key),
            },
            value: var(value),
        };
        let named = |value: &str| Statement::Assign {
            target: AssignTarget::Member {
                object: var("o"),
                property: "x".into(),
                own: false,
            },
            value: var(value),
        };
        let new = Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable("o".into())),
            value: Expression::Object { properties: vec![] },
        };
        // The second `o.x` may overwrite what `o[j]` stored: it stays a store.
        let out = fold_object_literals(
            vec![
                new,
                index("k", "a"),
                named("b"),
                index("j", "c"),
                named("d"),
            ],
            &|_| true,
        );
        assert_eq!(out.len(), 2, "{out:?}");
        let Statement::Assign {
            value: Expression::Object { properties },
            ..
        } = &out[0]
        else {
            panic!("{out:?}");
        };
        let values: Vec<_> = properties.iter().map(|p| p.value.clone()).collect();
        assert_eq!(values, vec![var("a"), var("b"), var("c")]);
    }

    // `o = { 0: null }; o["0"] = a` is `{ 0: a }`, not the key twice.
    #[test]
    fn a_numeric_key_replaces_the_literals_own() {
        let out = fold_object_literals(
            vec![
                Statement::Assign {
                    target: AssignTarget::Binding(Binding::Variable("o".into())),
                    value: Expression::Object {
                        properties: vec![ObjectProperty {
                            key: PropertyKey::Index(0),
                            value: Expression::Value(Value::Constant(crate::ir::Constant::Null)),
                        }],
                    },
                },
                Statement::Assign {
                    target: AssignTarget::Member {
                        object: var("o"),
                        property: "0".into(),
                        own: false,
                    },
                    value: var("a"),
                },
            ],
            &|_| true,
        );
        let [Statement::Assign {
            value: Expression::Object { properties },
            ..
        }] = &out[..]
        else {
            panic!("{out:?}");
        };
        assert_eq!(properties.len(), 1);
        assert_eq!(properties[0].value, var("a"));
    }
}
