mod inlining;
mod usage;

use crate::ir::{map_nested_bodies, AssignTarget, Binding, Expression, Statement};
use crate::transforms::inline::called_apart::methods_called_apart;
use crate::transforms::inline::eval_order::{is_store, mark_written_out, Key, Place};
use inlining::inline_chains_in_stmt;
use std::collections::BTreeMap;
use std::collections::HashSet;
pub(crate) use usage::{count_register_defs, count_register_uses};
use usage::{is_chain_candidate, read_after_their_body};

pub fn optimize_chain_access(stmts: Vec<Statement>) -> Vec<Statement> {
    let mut stay = read_after_their_body(&stmts);
    stay.extend(
        methods_called_apart(&stmts, true)
            .into_iter()
            .filter_map(|b| match b {
                Binding::Register(r) => Some(r),
                _ => None,
            }),
    );
    optimize_body(stmts, &stay)
}

// `stay` comes from the whole function: a value set in a nested body and read after it has
// a use the body does not show, and a method called without its object keeps its variable.
fn optimize_body(stmts: Vec<Statement>, stay: &HashSet<u32>) -> Vec<Statement> {
    let mut use_count: BTreeMap<u32, usize> = BTreeMap::new();
    let mut def_map: BTreeMap<u32, (usize, Expression)> = BTreeMap::new();
    // Count ALL register definitions, INCLUDING those nested inside branch/loop
    // bodies. A register defined once at the top level but reassigned inside an
    // `if` (e.g. a merge-carried value: `r = a; if (c) { r = b }; use(r)`) is
    // multi-def; inlining its top-level definition would drop the conditional
    // reassignment. `count_register_uses` already recurses, so the def count must
    // too, otherwise a flat count reports 1 def and the value is wrongly inlined.
    let mut def_count: BTreeMap<u32, usize> = BTreeMap::new();

    for (idx, stmt) in stmts.iter().enumerate() {
        count_register_uses(stmt, &mut use_count);
        count_register_defs(stmt, &mut def_count);

        if let Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(r)),
            value,
        } = stmt
        {
            if is_chain_candidate(value) {
                def_map.insert(*r, (idx, value.clone()));
            }
        }
    }

    let mut to_inline: BTreeMap<u32, Expression> = BTreeMap::new();

    for (reg, (idx, expr)) in &def_map {
        if use_count.get(reg).copied().unwrap_or(0) == 1
            && !stay.contains(reg)
            && def_count.get(reg).copied().unwrap_or(0) == 1
            && use_follows_without_interference(&stmts, *idx, *reg, expr)
        {
            to_inline.insert(*reg, expr.clone());
        }
    }

    let mut result: Vec<Statement> = Vec::with_capacity(stmts.len());
    let mut to_remove: HashSet<usize> = HashSet::new();

    for (reg, (idx, _)) in &def_map {
        if to_inline.contains_key(reg) {
            to_remove.insert(*idx);
        }
    }

    for (idx, stmt) in stmts.into_iter().enumerate() {
        if to_remove.contains(&idx) {
            continue;
        }

        let new_stmt = inline_chains_in_stmt(stmt, &to_inline);
        result.push(new_stmt);
    }

    result
        .into_iter()
        .map(|stmt| map_nested_bodies(stmt, |body| optimize_body(body, stay)))
        .collect()
}

// A property read moves to its use only if nothing between the two can
// change what it reads: no call, no store, no control flow, and no write to a
// register the read depends on. The use itself has to be at the top level or
// in a condition evaluated first, never inside a nested body that other
// statements precede. `a[k] = v` read before a `try` that stores into `a[k]`
// was being carried past the store, and came out as `a[k] = a[k]`.
fn use_follows_without_interference(
    stmts: &[Statement],
    def_idx: usize,
    reg: u32,
    expr: &Expression,
) -> bool {
    use crate::ir::{expr_uses_register, stmt_has_side_effects, stmt_uses_register, FreshObjects};
    // A literal defined just above is still fresh here.
    let mut fresh = FreshObjects::default();
    for stmt in &stmts[def_idx.saturating_sub(64)..=def_idx] {
        fresh.step(stmt);
    }
    for stmt in &stmts[def_idx + 1..] {
        if stmt_uses_register(stmt, reg) {
            // `s = o.x; return f(o) + s`: the statement's own call comes first.
            let mut out = [false];
            let place = Place {
                defers: false,
                fills_fresh: is_store(stmt) && !fresh.stores_to_shared(stmt),
            };
            let deferred = [(Key::Register(reg), expr)];
            mark_written_out(stmt, &deferred, place, &|_| true, &mut out);
            if out[0] {
                return false;
            }
            return match stmt {
                Statement::Assign { .. }
                | Statement::Let { .. }
                | Statement::Expr(_)
                | Statement::Return(_)
                | Statement::Throw(_) => true,
                // Not a loop's condition, which would read the property again
                // each time round.
                Statement::If { condition, .. } => expr_uses_register(condition, reg),
                Statement::Switch { discriminant, .. } => expr_uses_register(discriminant, reg),
                _ => false,
            };
        }
        if stmt_has_side_effects(stmt) || fresh.stores_to_shared(stmt) {
            return false;
        }
        fresh.step(stmt);
        if let Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(w)),
            ..
        } = stmt
        {
            if expr_uses_register(expr, *w) {
                return false;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{AssignTarget, Expression, PropertyKey, Statement, Value};

    #[test]
    fn test_chain_access_inline() {
        // r0 = obj.a; r1 = r0.b; return r1;
        let obj = Expression::Value(Value::Binding(Binding::Variable("obj".into())));
        let stmts = vec![
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(0)),
                value: Expression::Member {
                    object: Box::new(obj),
                    property: PropertyKey::Ident("a".to_string()),
                    optional: false,
                },
            },
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(1)),
                value: Expression::Member {
                    object: Box::new(Expression::Value(Value::Binding(Binding::Register(0)))),
                    property: PropertyKey::Ident("b".to_string()),
                    optional: false,
                },
            },
            Statement::Return(Some(Expression::Value(Value::Binding(Binding::Register(
                1,
            ))))),
        ];

        let result = optimize_chain_access(stmts);

        // Should be: return obj.a.b;
        assert_eq!(result.len(), 1);
        if let Statement::Return(Some(Expression::Member {
            object,
            property: PropertyKey::Ident(prop),
            ..
        })) = &result[0]
        {
            assert_eq!(prop, "b");
            if let Expression::Member {
                object: inner,
                property: PropertyKey::Ident(inner_prop),
                ..
            } = object.as_ref()
            {
                assert_eq!(inner_prop, "a");
                assert!(
                    matches!(inner.as_ref(), Expression::Value(Value::Binding(Binding::Variable(v))) if v == "obj")
                );
            } else {
                panic!("Expected nested member access");
            }
        } else {
            panic!("Expected return with member chain, got: {:?}", result[0]);
        }
    }

    #[test]
    fn a_value_read_in_a_template_is_inlined_there() {
        // r0 = obj.a; return `${r0}/`;
        let obj = Expression::Value(Value::Binding(Binding::Variable("obj".into())));
        let read = Expression::member(obj, "a");
        let text = |e: Expression| {
            Statement::Return(Some(Expression::TemplateLiteral {
                quasis: vec![String::new(), "/".into()],
                expressions: vec![e],
            }))
        };
        let result = optimize_chain_access(vec![
            Statement::assign_reg(0, read.clone()),
            text(Expression::Value(Value::Binding(Binding::Register(0)))),
        ]);
        assert_eq!(result, vec![text(read)]);
    }

    #[test]
    fn a_value_read_after_the_body_that_sets_it_is_kept() {
        // if (c) { r1 = obj.a; if (r1) {} } return r1;
        let var = |n: &str| Expression::Value(Value::Binding(Binding::Variable(n.into())));
        let r1 = || Expression::Value(Value::Binding(Binding::Register(1)));
        let inner = vec![
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(1)),
                value: Expression::Member {
                    object: Box::new(var("obj")),
                    property: PropertyKey::Ident("a".to_string()),
                    optional: false,
                },
            },
            Statement::If {
                condition: r1(),
                then_body: vec![],
                else_body: vec![],
            },
        ];
        let result = optimize_chain_access(vec![
            Statement::If {
                condition: var("c"),
                then_body: inner,
                else_body: vec![],
            },
            Statement::Return(Some(r1())),
        ]);
        let Statement::If { then_body, .. } = &result[0] else {
            panic!("{result:?}");
        };
        assert_eq!(then_body.len(), 2);
    }

    #[test]
    fn copies_that_each_read_their_own_value_are_inlined() {
        // if (c) { r1 = obj.a; if (r1) {} } else { r1 = obj.a; if (r1) {} }
        let var = |n: &str| Expression::Value(Value::Binding(Binding::Variable(n.into())));
        let copy = || {
            vec![
                Statement::Assign {
                    target: AssignTarget::Binding(Binding::Register(1)),
                    value: Expression::Member {
                        object: Box::new(var("obj")),
                        property: PropertyKey::Ident("a".to_string()),
                        optional: false,
                    },
                },
                Statement::If {
                    condition: Expression::Value(Value::Binding(Binding::Register(1))),
                    then_body: vec![],
                    else_body: vec![],
                },
            ]
        };
        let result = optimize_chain_access(vec![Statement::If {
            condition: var("c"),
            then_body: copy(),
            else_body: copy(),
        }]);
        let Statement::If {
            then_body,
            else_body,
            ..
        } = &result[0]
        else {
            panic!("{result:?}");
        };
        assert_eq!((then_body.len(), else_body.len()), (1, 1));
    }

    #[test]
    fn test_multi_use_not_inlined() {
        // r0 = obj.a; r1 = r0.b; r2 = r0.c; (r0 used twice)
        let obj = Expression::Value(Value::Binding(Binding::Variable("obj".into())));
        let stmts = vec![
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(0)),
                value: Expression::Member {
                    object: Box::new(obj),
                    property: PropertyKey::Ident("a".to_string()),
                    optional: false,
                },
            },
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(1)),
                value: Expression::Member {
                    object: Box::new(Expression::Value(Value::Binding(Binding::Register(0)))),
                    property: PropertyKey::Ident("b".to_string()),
                    optional: false,
                },
            },
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(2)),
                value: Expression::Member {
                    object: Box::new(Expression::Value(Value::Binding(Binding::Register(0)))),
                    property: PropertyKey::Ident("c".to_string()),
                    optional: false,
                },
            },
        ];

        let result = optimize_chain_access(stmts);

        // r0 should NOT be inlined because it's used twice
        // But r1 and r2 definitions should remain
        assert_eq!(result.len(), 3);
    }
}
