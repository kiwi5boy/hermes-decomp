use crate::ir::{
    expr_uses_register, stmt_has_side_effects, AssignTarget, Binding, Expression, ObjectProperty,
    PropertyKey, Statement, Value, Var,
};
use crate::transforms::inline::eval_order::{Changing, Crossed};
use std::collections::HashSet;

mod inline_literals;
mod inner;
mod sink;
mod slot_fills;

use inline_literals::inline_single_use_literals;
pub use inner::put_literals_in_fills;
pub use sink::sink_literals_to_fills;
pub use slot_fills::{fold_slot_index_fills, fold_slot_index_fills_nested};

#[cfg(test)]
mod tests;

// Whether two variables of one spelling are known to be two: another slot,
// another register, or a slot of another function's scope beside a local.
fn are_apart(a: &Var, b: &Var) -> bool {
    let outer = |x: &Var, y: &Var| match (x.slot, x.local, y.slot, y.local) {
        (None, Some(l), Some(s), None) => {
            s.owner != l.function && s.owner < crate::transforms::creation_factory::FIRST_FACTORY_ID
        }
        _ => false,
    };
    (a.slot.is_some() && b.slot.is_some() && a.slot != b.slot)
        || (a.local.is_some() && b.local.is_some() && a.local != b.local)
        || outer(a, b)
        || outer(b, a)
}

fn literal_variable(def: &Statement) -> Option<&Var> {
    match def {
        Statement::Let { name, .. } => Some(name),
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(name)),
            ..
        } => Some(name),
        _ => None,
    }
}

// Whether a store into `target` is into another variable than the one `def`
// binds, spelled the same so far (`hook.memoizedState = ref`, both `obj`).
pub(super) fn stores_elsewhere(def: &Statement, target: &AssignTarget) -> bool {
    let (AssignTarget::Member { object, .. } | AssignTarget::Index { object, .. }) = target else {
        return false;
    };
    match (literal_variable(def), object) {
        (Some(o), Expression::Value(Value::Binding(Binding::Variable(v)))) => are_apart(o, v),
        _ => false,
    }
}

// Whether `value`, stored into the literal `def` binds, reads that object
// itself (`context.Provider = context`): in the literal it would be what the
// variable held before. Two variables of one spelling are told apart by their
// slot or their register.
pub(super) fn reads_own_object(def: &Statement, value: &Expression) -> bool {
    use crate::ir::Visitor;
    enum Object<'a> {
        Register(u32),
        Variable(&'a Var),
    }
    struct R<'a>(Object<'a>, bool);
    impl<'a> Visitor<'a> for R<'_> {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(b)) = e {
                self.1 |= match (&self.0, b) {
                    (Object::Register(r), Binding::Register(x)) => r == x,
                    (Object::Variable(o), Binding::Variable(v)) => {
                        o.name == v.name && !are_apart(o, v)
                    }
                    _ => false,
                };
            }
            self.walk_expression(e);
        }
    }
    let object = match (def, literal_variable(def)) {
        (_, Some(name)) => Object::Variable(name),
        (
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(r)),
                ..
            },
            _,
        ) => Object::Register(*r),
        _ => return false,
    };
    let mut r = R(object, false);
    r.visit_expression(value);
    r.1
}

pub fn transform_object_literals(statements: &mut Vec<Statement>, changing: Changing<'_>) {
    // HBC ≥97 emits a shape-table object literal with placeholder values for
    // non-serializable properties (`{a:1, b:null}`), then fills them via
    // `PutOwnBySlotIdx obj, val, slot`, which lowers to `obj[slot] = val`. Fold
    // those slot fills back into the literal's Nth property before the rest of
    // the object-literal handling runs. Nested if/switch bodies are left
    // alone (see fold_slot_index_fills): folding them broke v98 generators.
    fold_slot_index_fills(statements, changing);

    // A register assigned more than once in the whole body is a genuine
    // re-assignment: referencing it as a property value is unsafe because its
    // value may differ at the fold point. A register defined exactly once (the
    // common case for nested object construction, `r1 = {}; r1.c = 42` then
    // `r0.b = r1`) is safe to reference; it will be inlined later. (The previous
    // forward-tracking wrongly counted an inner object's own definition as a
    // reassignment, blocking nested `{a:{b:{c:42}}}` reconstruction.)
    let multi_assigned = registers_assigned_multiple_times(statements);
    // Registers a folded literal now reads above their definition.
    let mut read_early: HashSet<u32> = HashSet::new();

    let mut i = 0;
    while i < statements.len() {
        // Look for: let obj_reg = NewObject(parent);
        if let Some((obj_reg, _)) = is_new_object(&statements[i]) {
            // Collect properties
            let mut properties = Vec::new();
            let mut j = i + 1;
            let mut consumed_indices = Vec::new();
            // Registers given a value between the object and a store into it. A
            // store reading one cannot move up into the literal, above its value:
            // `o = {}; t = +n; n = t + 1; o.done = t > 1` read `t` before it was set.
            // A literal, constant, parameter or global is exempt: it reads nothing that
            // changes, and is moved to its use afterwards. Blocking those unfolded
            // nested literals (`{ mechanism: { data: { function: "x" } } }`).
            // The object itself is one: `o.self = o`.
            let mut set_between: Vec<u32> = vec![obj_reg];
            let mut exempt_between: Vec<u32> = Vec::new();
            let mut crossed: Option<Crossed> = None;
            // The literals made in between, with what fills them. A value that reads one
            // takes this literal below it (`move_below_definitions`): then the values
            // before that one move down past them, and later ones pass nothing.
            let mut made: Option<Crossed> = None;
            let mut below = false;

            while j < statements.len() {
                let stmt = &statements[j];

                if is_put_prop(stmt, obj_reg, &mut properties) {
                    let prop = match properties.last() {
                        Some(p) => p,
                        None => break,
                    };
                    // `o[k] = v` reads its key as well as its value.
                    let reads = |r: u32| {
                        expr_uses_register(&prop.value, r)
                            || prop
                                .key
                                .computed()
                                .is_some_and(|k| expr_uses_register(k, r))
                    };
                    let goes_below = exempt_between.iter().any(|r| reads(*r));
                    let passes = |c: &Crossed, p: &ObjectProperty| {
                        c.lets(&p.value) && p.key.computed().is_none_or(|k| c.lets(k))
                    };
                    let before = &properties[..properties.len() - 1];
                    if value_uses_any_reg(&prop.value, &multi_assigned)
                        || prop
                            .key
                            .computed()
                            .is_some_and(|k| value_uses_any_reg(k, &multi_assigned))
                        || set_between.iter().any(|r| reads(*r))
                        || crossed.as_ref().is_some_and(|c| !passes(c, prop))
                        || made.as_ref().is_some_and(|c| {
                            if goes_below {
                                !below && !before.iter().all(|p| passes(c, p))
                            } else {
                                !below && !passes(c, prop)
                            }
                        })
                    {
                        // Value references a re-assigned register: unsafe to fold.
                        properties.pop();
                        break;
                    }
                    below |= goes_below;
                    read_early.extend(exempt_between.iter().filter(|r| reads(**r)));
                    consumed_indices.push(j);
                } else if is_reg_used(stmt, obj_reg) || is_reg_assigned(stmt, obj_reg) {
                    // Block boundary
                    break;
                } else if stmt_has_side_effects(stmt) {
                    // Stop on any statement with side effects for safety
                    break;
                } else if let Statement::Assign { target, value } = stmt {
                    match target {
                        AssignTarget::Binding(Binding::Register(r)) => {
                            if !matches!(
                                value,
                                Expression::Object { .. }
                                    | Expression::Array { .. }
                                    | Expression::Value(
                                        Value::Constant(_) | Value::Parameter(_) | Value::Global
                                    )
                            ) && is_new_object(stmt).is_none()
                            {
                                set_between.push(*r);
                            } else {
                                exempt_between.push(*r);
                            }
                        }
                        // A variable written here may be what a later store reads. A
                        // store into another object being built is not one of those.
                        AssignTarget::Binding(_) => break,
                        _ => {}
                    }
                }
                if consumed_indices.last() != Some(&j) {
                    let of = match &statements[j] {
                        Statement::Assign {
                            target:
                                AssignTarget::Binding(Binding::Register(r))
                                | AssignTarget::Member {
                                    object: Expression::Value(Value::Binding(Binding::Register(r))),
                                    ..
                                }
                                | AssignTarget::Index {
                                    object: Expression::Value(Value::Binding(Binding::Register(r))),
                                    ..
                                },
                            ..
                        } => Some(*r),
                        _ => None,
                    };
                    let part = if of.is_some_and(|r| exempt_between.contains(&r)) {
                        below = false;
                        &mut made
                    } else {
                        &mut crossed
                    };
                    part.get_or_insert_with(|| Crossed::from(statements, i, changing))
                        .past(&statements[j]);
                }
                j += 1;
            }

            if !properties.is_empty() {
                // Replace the NewObject call
                if let Statement::Assign { target, .. } = &mut statements[i] {
                    *target = AssignTarget::Binding(Binding::Register(obj_reg));
                    statements[i] = Statement::Assign {
                        target: AssignTarget::Binding(Binding::Register(obj_reg)),
                        value: Expression::Object { properties },
                    };

                    for &idx in consumed_indices.iter().rev() {
                        statements.remove(idx);
                    }

                    i += 1;
                    continue;
                }
            }
        }
        i += 1;
    }

    // Hermes constructs nested objects outer-first (`r4={}; r0={}; r1={}; ...`)
    // then populates them inner-first, so after folding the literals reference
    // registers defined *later* (`r4 = {a:r0}` before `r0 = {b:r1}`). Inline
    // single-use, single-def pure object/array literals into their use site so
    // `{a:{b:{c:42}}}` is reconstructed (order-independent, these values are pure).
    inline_single_use_literals(statements);
    move_below_definitions(statements, &read_early);
}

// Undoes the outer-first order for the values `inline_single_use_literals` leaves
// where they are. `o = {}; i = {}; i.enter = function; o.a = i` folds to
// `o = { a: i }; i = { enter: function }`, and an inner literal holding a function is
// not inlined: `o` read `i` before it was set, and a later pass dropped `i` as
// never read (graphql's visitors lost their `enter` and `leave`). The literal goes
// just below the last such definition and the stores that fill it. The fold already found nothing between the
// two that reads or writes it; that is checked again, since folds move statements.
fn move_below_definitions(statements: &mut [Statement], read_early: &HashSet<u32>) {
    if read_early.is_empty() {
        return;
    }
    // From the end, so a literal moves below one that has already moved.
    for i in (0..statements.len()).rev() {
        let Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(object)),
            value: value @ Expression::Object { .. },
        } = &statements[i]
        else {
            continue;
        };
        let object = *object;
        let owed: Vec<u32> = read_early
            .iter()
            .copied()
            .filter(|r| expr_uses_register(value, *r))
            .collect();
        let mut to = i;
        for (j, stmt) in statements.iter().enumerate().skip(i + 1) {
            let Statement::Assign { target, value } = stmt else {
                break;
            };
            if owed.is_empty() || is_reg_used(stmt, object) || is_reg_assigned(stmt, object) {
                break;
            }
            // Past the stores that finish it too: `items = [, ]; items[0] = a` folds
            // only while nothing has read `items`.
            let fills = match target {
                AssignTarget::Member { object, .. } | AssignTarget::Index { object, .. } => {
                    matches!(object, Expression::Value(Value::Binding(Binding::Register(r))) if owed.contains(r))
                }
                _ => false,
            };
            if owed.iter().any(|r| is_reg_assigned(stmt, *r)) {
                to = j;
            } else if value.has_side_effects() {
                break;
            } else if fills && to > i {
                to = j;
            }
        }
        statements[i..=to].rotate_left(1);
    }
}

fn is_new_object(stmt: &Statement) -> Option<(u32, usize)> {
    if let Statement::Assign {
        target: AssignTarget::Binding(Binding::Register(r)),
        value: Expression::Object { properties },
    } = stmt
    {
        if properties.is_empty() {
            return Some((*r, 0));
        }
    }
    if let Statement::Assign {
        target: AssignTarget::Binding(Binding::Register(r)),
        value: Expression::Unknown { opcode, .. },
    } = stmt
    {
        if opcode == "NewObject" || opcode == "NewObjectWithBuffer" {
            return Some((*r, 0));
        }
    }

    None
}

fn is_put_prop(stmt: &Statement, obj_reg: u32, props: &mut Vec<ObjectProperty>) -> bool {
    // Correct struct pattern for Member variant (property is String)
    if let Statement::Assign {
        target:
            AssignTarget::Member {
                object: Expression::Value(Value::Binding(Binding::Register(r))),
                property,
            },
        value,
    } = stmt
    {
        if *r == obj_reg {
            props.push(ObjectProperty {
                key: PropertyKey::Ident(property.clone()),
                value: value.clone(),
            });
            return true;
        }
    }
    // Also check Index (computed)
    if let Statement::Assign {
        target:
            AssignTarget::Index {
                object: Expression::Value(Value::Binding(Binding::Register(r))),
                key,
            },
        value,
    } = stmt
    {
        if *r == obj_reg {
            props.push(ObjectProperty {
                key: PropertyKey::Computed(Box::new(key.clone())),
                value: value.clone(),
            });
            return true;
        }
    }

    // Check Unknown opcodes
    if let Statement::Expr(Expression::Unknown { opcode, .. }) = stmt {
        if opcode == "PutById" {
            // Ignored
        }
    }

    false
}

fn is_reg_assigned(stmt: &Statement, reg: u32) -> bool {
    match stmt {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(r)),
            ..
        } => *r == reg,
        _ => false,
    }
}

pub(super) fn is_reg_used(stmt: &Statement, reg: u32) -> bool {
    match stmt {
        Statement::Assign { target, value } => {
            let target_uses = match target {
                AssignTarget::Member { object, .. } => expr_uses_register(object, reg),
                AssignTarget::Index { object, key } => {
                    expr_uses_register(object, reg) || expr_uses_register(key, reg)
                }
                // A destructuring slot can store into the object.
                _ => {
                    let mut hit = false;
                    crate::ir::for_each_target_expression(target, &mut |e| {
                        hit |= expr_uses_register(e, reg)
                    });
                    hit
                }
            };
            target_uses || expr_uses_register(value, reg)
        }
        Statement::Expr(e) => expr_uses_register(e, reg),
        Statement::Return(Some(e)) | Statement::Throw(e) => expr_uses_register(e, reg),
        Statement::If { condition, .. } => expr_uses_register(condition, reg),
        Statement::While { condition, .. } => expr_uses_register(condition, reg),
        _ => false,
    }
}

// Check if an expression references any register from a set of reassigned registers.
fn value_uses_any_reg(expr: &Expression, regs: &HashSet<u32>) -> bool {
    if regs.is_empty() {
        return false;
    }
    match expr {
        Expression::Value(Value::Binding(Binding::Register(r))) => regs.contains(r),
        Expression::Binary { left, right, .. } => {
            value_uses_any_reg(left, regs) || value_uses_any_reg(right, regs)
        }
        Expression::Unary { operand, .. } => value_uses_any_reg(operand, regs),
        Expression::Member {
            object, property, ..
        } => {
            value_uses_any_reg(object, regs)
                || match property {
                    PropertyKey::Computed(k) => value_uses_any_reg(k, regs),
                    _ => false,
                }
        }
        Expression::Call { callee, arguments } | Expression::New { callee, arguments } => {
            value_uses_any_reg(callee, regs)
                || arguments.iter().any(|a| value_uses_any_reg(a, regs))
        }
        Expression::Object { properties } => properties.iter().any(|p| {
            p.key
                .computed()
                .is_some_and(|k| value_uses_any_reg(k, regs))
                || value_uses_any_reg(&p.value, regs)
        }),
        Expression::Array { elements } => elements
            .iter()
            .flatten()
            .any(|e| value_uses_any_reg(e, regs)),
        _ => false,
    }
}

// Registers that are the target of a register assignment more than once across
// the whole body (recursively). These are genuine re-assignments whose value is
// unsafe to capture into a folded object literal.
fn registers_assigned_multiple_times(stmts: &[Statement]) -> HashSet<u32> {
    let mut counts = std::collections::HashMap::new();
    count_register_assigns(stmts, &mut counts);
    counts
        .into_iter()
        .filter(|(_, c)| *c >= 2)
        .map(|(r, _)| r)
        .collect()
}

fn count_register_assigns(stmts: &[Statement], counts: &mut std::collections::HashMap<u32, usize>) {
    struct Assigns<'m>(&'m mut std::collections::HashMap<u32, usize>);
    impl<'a> crate::ir::Visitor<'a> for Assigns<'_> {
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Register(r)) = t {
                *self.0.entry(*r).or_insert(0) += 1;
            }
            self.walk_assign_target(t);
        }
    }
    let mut assigns = Assigns(counts);
    for s in stmts {
        crate::ir::Visitor::visit_statement(&mut assigns, s);
    }
}
