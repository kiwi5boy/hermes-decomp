use super::arrays::try_array_destructuring;
use super::lists::Lists;
use super::paths::Reads;
use super::utils::{exprs_equal, extract_property_access, get_index};
use crate::ir::{AssignTarget, Binding, Expression, PropertyKey, Statement};

// Main in-place destructuring transform. `reads` counts those of the whole function, and
// `lists` are its registers that hold one.
pub fn transform_destructuring(stmts: &mut Vec<Statement>, reads: &Reads, lists: &Lists) {
    let mut i = 0;
    while i < stmts.len() {
        // Look for start of a sequence
        if let Some((obj_expr, prop, target)) = extract_property_access(&stmts[i]) {
            if fills_placeholder(&stmts[..i], &target) {
                i += 1;
                continue;
            }
            // Check if obj_expr is simple (register/variable) to avoid side effects
            if !obj_expr.is_simple() {
                i += 1;
                continue;
            }

            // Never destructure the global object: `r = globalThis.x` reads are
            // independent global accesses, not a binding. Merging them produced
            // nonsensical/invalid output like `const { print, a, b } = globalThis;`.
            if is_global_object(&obj_expr) {
                i += 1;
                continue;
            }

            let mut properties = Vec::new();
            properties.push((prop, target.clone(), None)); // (PropertyKey, AssignTarget, Option<Expression>)

            // Constants loaded on the way (the `undefined` a default is tested against), which
            // go above the pattern.
            let mut constants: Vec<usize> = Vec::new();
            let mut end = i + 1;
            let mut j = i + 1;
            while j < stmts.len() {
                // Skip comments
                if let Statement::Comment(_) = &stmts[j] {
                    j += 1;
                    continue;
                }

                // Check for default assignment for the LAST property
                if let Some(last_prop) = properties.last_mut() {
                    if last_prop.2.is_none() {
                        if let Some(default_val) =
                            extract_default_assignment(&stmts[j], &last_prop.1)
                        {
                            last_prop.2 = Some(default_val);
                            j += 1;
                            end = j;
                            continue;
                        }
                    } else if let Some(slot) = stored_on(&stmts[j], &last_prop.1, reads) {
                        // A captured variable: the register was only on the way to it.
                        last_prop.1 = slot;
                        j += 1;
                        end = j;
                        continue;
                    }
                }
                if constant_load(&stmts[j]).is_some_and(|b| !names(&obj_expr, &properties, b)) {
                    constants.push(j);
                    j += 1;
                    continue;
                }

                if let Some((next_obj, next_prop, next_target)) = extract_property_access(&stmts[j])
                {
                    if exprs_equal(&obj_expr, &next_obj)
                        && !fills_placeholder(&stmts[..j], &next_target)
                    {
                        // Read into a constant's place: that one stays between.
                        let taken = |c: &usize| matches!(&next_target, AssignTarget::Binding(b) if constant_load(&stmts[*c]) == Some(b));
                        // Stores into members (`items[3] = o.id`) read better one by one than as a
                        // pattern put together across what stood between them.
                        let variable = |t: &AssignTarget| matches!(t, AssignTarget::Binding(_));
                        let apart = !constants.is_empty()
                            && !(variable(&next_target)
                                && properties.iter().all(|(_, t, _)| variable(t)));
                        if apart || constants.iter().any(taken) {
                            break;
                        }
                        properties.push((next_prop, next_target, None));
                        j += 1;
                        end = j;
                        continue;
                    }
                }
                break;
            }
            let j = end;
            constants.retain(|c| *c < j);
            let constants: Vec<Statement> = constants.iter().map(|c| stmts[*c].clone()).collect();

            let defaults = properties.iter().any(|(_, _, d)| d.is_some());
            if properties.len() > 1 || defaults {
                // Detect Array vs Object based on property types
                let all_indices = properties
                    .iter()
                    .all(|(k, _, _)| matches!(k, PropertyKey::Index(_) | PropertyKey::Computed(_)));
                let all_members = properties
                    .iter()
                    .all(|(k, _, _)| matches!(k, PropertyKey::String(_) | PropertyKey::Ident(_)));

                if all_indices
                    && try_array_destructuring(&properties)
                    && lists.holds(&obj_expr, properties.len())
                {
                    // Array Destructuring
                    let mut indexed_props: Vec<(i64, AssignTarget, Option<Expression>)> =
                        properties
                            .iter()
                            .filter_map(|(k, t, def)| {
                                get_index(k).map(|idx| (idx, t.clone(), def.clone()))
                            })
                            .collect();

                    if indexed_props.is_empty() {
                        i += 1;
                        continue;
                    }

                    indexed_props.sort_by_key(|(idx, _, _)| *idx);
                    let max_idx = indexed_props.last().map(|(idx, _, _)| *idx).unwrap_or(0);

                    // Only create array destructuring if indices are consecutive from 0
                    let expected_count = (max_idx + 1) as usize;
                    if indexed_props.len() == expected_count && indexed_props[0].0 == 0 {
                        let mut targets: Vec<Option<(AssignTarget, Option<Expression>)>> =
                            vec![None; expected_count];
                        for (idx, t, def) in indexed_props {
                            if idx >= 0 && (idx as usize) < targets.len() {
                                targets[idx as usize] = Some((t, def));
                            }
                        }

                        stmts[i] = Statement::Assign {
                            target: AssignTarget::DestructuringArray(targets),
                            value: obj_expr,
                        };

                        // Remove merged statements, keeping comments
                        let mut to_remove = Vec::new();
                        for (offset, stmt) in stmts[(i + 1)..j].iter().enumerate() {
                            if !matches!(stmt, Statement::Comment(_)) {
                                to_remove.push(i + 1 + offset);
                            }
                        }
                        for idx in to_remove.into_iter().rev() {
                            stmts.remove(idx);
                        }
                        i += constants.len();
                        stmts.splice(i - constants.len()..i - constants.len(), constants);
                        i += 1;
                        continue;
                    }
                } else if all_members {
                    // Object Destructuring
                    let props: Vec<(String, AssignTarget, Option<Expression>)> = properties
                        .into_iter()
                        .map(|(k, t, def)| {
                            let key = match k {
                                PropertyKey::String(s) => s,
                                PropertyKey::Ident(s) => s,
                                _ => String::new(),
                            };
                            (key, t, def)
                        })
                        .filter(|(k, _, _)| !k.is_empty())
                        .collect();

                    if props.len() > 1 || defaults {
                        stmts[i] = Statement::Assign {
                            target: AssignTarget::DestructuringObject(props),
                            value: obj_expr,
                        };

                        // Remove merged statements, keeping comments
                        let mut to_remove = Vec::new();
                        for (offset, stmt) in stmts[(i + 1)..j].iter().enumerate() {
                            if !matches!(stmt, Statement::Comment(_)) {
                                to_remove.push(i + 1 + offset);
                            }
                        }
                        for idx in to_remove.into_iter().rev() {
                            stmts.remove(idx);
                        }
                        i += constants.len();
                        stmts.splice(i - constants.len()..i - constants.len(), constants);
                        i += 1;
                        continue;
                    }
                }
            }
        }
        i += 1;
    }
}

// Whether `target` is `obj.key` filling a placeholder of the literal `obj` was
// last given in `before`: `obj = { channelId: null, ... }; obj.channelId = v.x`.
// That store completes the literal, and the object fold takes it; made a
// destructuring slot (`({ channel_id: obj.channelId, threads } = v)`) it is
// lost to the fold, and the copy of an inlined helper no longer matches its
// original (Discord FORUM_UNREADS).
fn fills_placeholder(before: &[Statement], target: &AssignTarget) -> bool {
    let AssignTarget::Member {
        object, property, ..
    } = target
    else {
        return false;
    };
    let Expression::Value(crate::ir::Value::Binding(b)) = object else {
        return false;
    };
    for s in before.iter().rev() {
        let Statement::Assign {
            target: AssignTarget::Binding(w),
            value,
        } = s
        else {
            continue;
        };
        if w != b {
            continue;
        }
        let Expression::Object { properties } = value else {
            return false;
        };
        return properties.iter().any(|p| {
            matches!(&p.key, PropertyKey::Ident(k) | PropertyKey::String(k) if k == property)
                && matches!(
                    p.value,
                    Expression::Value(crate::ir::Value::Constant(
                        crate::ir::Constant::Null | crate::ir::Constant::Undefined
                    ))
                )
        });
    }
    false
}

// The global object, however it is spelled, should never be destructured.
fn is_global_object(e: &Expression) -> bool {
    // Nor are the reads of a text's own methods a destructuring (`"a_b".split`).
    if matches!(e, Expression::Value(crate::ir::Value::Constant(_))) {
        return true;
    }
    use crate::ir::Value;
    match e {
        Expression::Value(Value::Global) => true,
        Expression::Value(Value::Binding(Binding::Variable(v))) => {
            v == "globalThis" || v == "global"
        }
        _ => false,
    }
}

// `if (target === undefined) { target = value; }`, or its test written `!(target !== undefined)`,
// as the default `value` of `target`. One that reads the target is none: the pattern has not
// bound it yet.
fn extract_default_assignment(stmt: &Statement, target: &AssignTarget) -> Option<Expression> {
    use crate::ir::{BinaryOp, Constant, UnaryOp, Value};
    let Statement::If {
        condition,
        then_body,
        else_body,
    } = stmt
    else {
        return None;
    };
    let ([Statement::Assign { target: to, value }], [], AssignTarget::Binding(bound)) =
        (then_body.as_slice(), else_body.as_slice(), target)
    else {
        return None;
    };
    if to != target || matches!(bound, Binding::ClosureVar { .. }) {
        return None;
    }
    let (test, equal) = match condition {
        Expression::Unary {
            op: UnaryOp::Not,
            operand,
        } => (operand.as_ref(), BinaryOp::StrictNeq),
        e => (e, BinaryOp::StrictEq),
    };
    let Expression::Binary { op, left, right } = test else {
        return None;
    };
    let is_bound = |e: &Expression| matches!(e, Expression::Value(Value::Binding(b)) if b == bound);
    let is_undefined =
        |e: &Expression| matches!(e, Expression::Value(Value::Constant(Constant::Undefined)));
    let tests = *op == equal
        && ((is_bound(left) && is_undefined(right)) || (is_undefined(left) && is_bound(right)));
    (tests && !reads(value, bound)).then(|| value.clone())
}

// `slot = target;`, the only read of the register but for its default's test.
fn stored_on(s: &Statement, target: &AssignTarget, all: &Reads) -> Option<AssignTarget> {
    let Statement::Assign {
        target: slot @ AssignTarget::Binding(Binding::ClosureVar { .. }),
        value: value @ Expression::Value(crate::ir::Value::Binding(b @ Binding::Register(_))),
    } = s
    else {
        return None;
    };
    (*target == AssignTarget::Binding(b.clone()) && all.count(value) == 2).then(|| slot.clone())
}

fn constant_load(s: &Statement) -> Option<&Binding> {
    match s {
        Statement::Assign {
            target: AssignTarget::Binding(b @ Binding::Register(_)),
            value: Expression::Value(crate::ir::Value::Constant(_)),
        } => Some(b),
        _ => None,
    }
}

// Whether the pattern so far binds or reads `b`.
fn names(
    object: &Expression,
    properties: &[(PropertyKey, AssignTarget, Option<Expression>)],
    b: &Binding,
) -> bool {
    reads(object, b)
        || properties.iter().any(|(key, target, default)| {
            matches!(target, AssignTarget::Binding(t) if t == b)
                || matches!(target, AssignTarget::Member { object, .. } if reads(object, b))
                || matches!(target, AssignTarget::Index { object, key } if reads(object, b) || reads(key, b))
                || matches!(key, PropertyKey::Computed(k) if reads(k, b))
                || default.as_ref().is_some_and(|d| reads(d, b))
        })
}

fn reads(e: &Expression, b: &Binding) -> bool {
    use crate::ir::{Value, Visitor};
    struct Reads<'b>(&'b Binding, bool);
    impl<'a> Visitor<'a> for Reads<'_> {
        fn visit_expression(&mut self, e: &'a Expression) {
            self.1 |= matches!(e, Expression::Value(Value::Binding(b)) if b == self.0);
            self.walk_expression(e);
        }
    }
    let mut r = Reads(b, false);
    r.visit_expression(e);
    r.1
}
