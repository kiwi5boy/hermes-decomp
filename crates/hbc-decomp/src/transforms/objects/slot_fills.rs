use super::is_reg_used;
use crate::ir::{
    stmt_has_side_effects, AssignTarget, Binding, Expression, ObjectProperty, Statement, Value,
};
use crate::transforms::inline::eval_order::{passes_later, Changing, Crossed};
use std::collections::HashMap;

// Fold `obj = { k0:v0, k1:<placeholder>, ... }; obj[N] = val` (a slot-index
// fill from PutOwnBySlotIdx) into the literal's Nth property. Only replaces a
// placeholder value (null/undefined/empty), which is what the shape-table form
// leaves for non-serializable property values, so a genuine numeric-key write
// is never absorbed. Matches both still-register objects and named
// Variable/Let objects (after register naming).
//
// The FOLD does NOT recurse into if/switch/try/loop: hoisting a value into the
// literal changes when it is evaluated, and nested folding rewrote the v98
// generator result object (`obj = {value, done}; obj[0] = V; return obj`)
// into a shape the reconstructor used to miss. Nested fills therefore stay as
// separate statements, but they are still renamed to their key by
// `rewrite_slot_index_names`, which does recurse.
pub fn fold_slot_index_fills(statements: &mut Vec<Statement>, changing: Changing<'_>) {
    fold_slot_index_fills_here(statements, changing);
}

// The same fold in every nested body too. Only for after generator
// reconstruction (W16i): before it, a machine's result object folded inside a
// branch hid the machine from its matcher (see above).
//
// The renaming of the fills left over (`rewrite_slot_index_names`) recurses on
// its own, so it runs once, over the whole tree, after every level has folded.
// Run per level it walked each body again from every enclosing level, which on
// a deeply nested body was quadratic in the depth. Once is the same: a level's
// fold reads only its own list (a nested statement stops its scan), and the
// outermost renaming sees every shape an inner one would, with the same keys.
pub fn fold_slot_index_fills_nested(statements: &mut Vec<Statement>, changing: Changing<'_>) {
    fold_slot_index_fills_nested_unnamed(statements, changing);
    rewrite_slot_index_names(statements);
}

fn fold_slot_index_fills_nested_unnamed(statements: &mut Vec<Statement>, changing: Changing<'_>) {
    for stmt in statements.iter_mut() {
        crate::ir::map_nested_bodies_mut(stmt, |mut body| {
            fold_slot_index_fills_nested_unnamed(&mut body, changing);
            body
        });
    }
    fold_slot_index_fills_unnamed(statements, changing);
}

pub(super) fn fold_slot_index_fills_here(statements: &mut Vec<Statement>, changing: Changing<'_>) {
    fold_slot_index_fills_unnamed(statements, changing);
    // Fills we could not hoist (forward-ref values, or an `if` between slots)
    // still use a slot index. Rewrite `obj[N] = val` to `obj.key = val` from
    // the literal's Nth property name so the output matches the shape instead
    // of a numeric index. Evaluation order is unchanged.
    rewrite_slot_index_names(statements);
}

// The folds of `fold_slot_index_fills_here`, without the renaming.
fn fold_slot_index_fills_unnamed(statements: &mut Vec<Statement>, changing: Changing<'_>) {
    // Mark consumed fills and drop them all in one pass. Removing each fill inside
    // the loop shifts the tail on every fill, which is O(n^2) on a large function.
    let mut consumed = vec![false; statements.len()];
    // Literals moved down: the fill each one replaces -> the literal.
    let mut sinks: HashMap<usize, usize> = HashMap::new();
    let mut i = 0;
    while i < statements.len() {
        let Some((obj, prop_count)) = object_literal_def(&statements[i]) else {
            i += 1;
            continue;
        };
        // Only a placeholder slot takes a fill, each at most once: with none
        // left the scan below can fold nothing more. Without this cut it ran on
        // through every side-effect free statement after every literal, which
        // in a module of thousands of literals is quadratic.
        let mut open = placeholder_count(&statements[i]);
        if open == 0 {
            i += 1;
            continue;
        }

        // Registers/variables defined AFTER the object literal while scanning
        // forward. A fill value that references one of these was produced later, so
        // hoisting it into the literal (which evaluates at the object's construction
        // point) would read it before it exists and changes behaviour. Such a
        // forward-referencing fill is left in place instead of folded.
        let mut defined_after_regs: Vec<u32> = Vec::new();
        let mut defined_after_vars: Vec<String> = Vec::new();
        // A closure folded past a store to an environment slot prints above the
        // variable it captures (`obj = { a: () => tag }; let tag = "A"`). That is
        // correct, a closure reads its slot when called, but it reads backwards,
        // so such a literal moves down to its last fill instead when nothing in
        // between keeps it from moving (`sinkable`). A value that also calls
        // something may call the closure at once (`xs.reduce((a, x) => a + f(x))`
        // after `f = ...`): that one folds only into a literal that moves.
        let mut env_write_seen = false;
        let mut skipped_fill = false;
        let mut sink_to: Option<usize> = None;
        // What stays below the literal, which a value folded into it moves above:
        // `{ amenities: xs.map(f), popular: ys.some(g) }` ran `g` first, its
        // `xs = item.amenities` having kept only the first of the two below.
        let mut crossed: Option<Crossed> = None;

        let mut j = i + 1;
        while j < statements.len() {
            if let Some((slot, val)) = slot_index_fill(&statements[j], &obj, prop_count)
                .filter(|_| !elsewhere(&statements[i], &statements[j]))
            {
                count_other_identity(&statements[i], &statements[j]);
                if val_refs_forward(&val, &defined_after_regs, &defined_after_vars)
                    || super::reads_own_object(&statements[i], &val)
                {
                    // Forward reference: leave this one fill in place (it assigns the
                    // slot after its value exists) but keep folding the object's other
                    // slots, whose clean literal values can still be hoisted safely.
                    skipped_fill = true;
                    crossed
                        .get_or_insert_with(|| Crossed::from(statements, i, changing))
                        .past(&statements[j]);
                    j += 1;
                    continue;
                }
                // A literal that moves down leaves the value where it is.
                let past = crossed.as_ref().is_some_and(|c| !c.lets(&val));
                if env_write_seen
                    && has_closure(&val)
                    && !skipped_fill
                    && goes_down(&statements[i], crossed.as_ref())
                    && sinkable(
                        &statements[i],
                        &val,
                        &statements[i + 1..j],
                        &consumed[i + 1..j],
                    )
                {
                    sink_to = Some(j);
                } else if past || (env_write_seen && calls_with_closure(&val)) {
                    break;
                }
                if let Some(properties) = object_properties_mut(&mut statements[i]) {
                    if is_placeholder(&properties[slot].value)
                        && passes_later(properties, slot, &val, changing)
                    {
                        properties[slot].value = val;
                        consumed[j] = true;
                        record_defs(
                            &statements[j],
                            &mut defined_after_regs,
                            &mut defined_after_vars,
                        );
                        j += 1;
                        open -= 1;
                        if open == 0 {
                            break;
                        }
                        continue;
                    }
                }
                break;
            } else if obj_reassigned(&statements[j], &obj)
                || obj_used(&statements[j], &obj)
                || stmt_has_side_effects(&statements[j])
            {
                break;
            }
            env_write_seen |= writes_env_slot(&statements[j]);
            crossed
                .get_or_insert_with(|| Crossed::from(statements, i, changing))
                .past(&statements[j]);
            record_defs(
                &statements[j],
                &mut defined_after_regs,
                &mut defined_after_vars,
            );
            j += 1;
        }
        if let Some(k) = sink_to.filter(|&k| consumed[k]) {
            sinks.insert(k, i);
        }
        i += 1;
    }
    drop_consumed(statements, consumed, sinks);
    fold_named_placeholder_fills_here(statements, changing);
}

// Whether the values the literal has so far may move below what `crossed` holds.
fn goes_down(lit: &Statement, crossed: Option<&Crossed>) -> bool {
    crossed.is_none_or(|c| {
        object_properties(lit).is_some_and(|ps| ps.iter().all(|p| c.lets_down(&p.value)))
    })
}

// Drop the fills folded away, and put each sunk literal in the place of its last
// one.
fn drop_consumed(
    statements: &mut Vec<Statement>,
    mut consumed: Vec<bool>,
    sinks: HashMap<usize, usize>,
) {
    if !sinks.is_empty() {
        // A sunk literal takes the place of its last fill, which is consumed.
        let mut moved: HashMap<usize, Statement> = HashMap::new();
        for (&k, &lit) in &sinks {
            let s = std::mem::replace(&mut statements[lit], Statement::Comment(String::new()));
            moved.insert(k, s);
            consumed[lit] = true;
        }
        let old = std::mem::take(statements);
        for (idx, stmt) in old.into_iter().enumerate() {
            if let Some(lit) = moved.remove(&idx) {
                statements.push(lit);
            } else if !consumed[idx] {
                statements.push(stmt);
            }
        }
    } else if consumed.iter().any(|&c| c) {
        let mut idx = 0;
        statements.retain(|_| {
            let keep = !consumed[idx];
            idx += 1;
            keep
        });
    }
}

// `obj = { url: null, body: null }; obj.body = val` after slot-index fills have
// already become named members. Fold the placeholder property into the literal.
fn fold_named_placeholder_fills_here(statements: &mut Vec<Statement>, changing: Changing<'_>) {
    let mut consumed = vec![false; statements.len()];
    let mut sinks: HashMap<usize, usize> = HashMap::new();
    let mut i = 0;
    while i < statements.len() {
        let Some((obj, _)) = object_literal_def(&statements[i]) else {
            i += 1;
            continue;
        };
        // As above: nothing to fold once no placeholder is left.
        let mut open = placeholder_count(&statements[i]);
        if open == 0 {
            i += 1;
            continue;
        }
        let mut defined_after_vars: Vec<String> = Vec::new();
        let mut defined_after_regs: Vec<u32> = Vec::new();
        let mut env_write_seen = false;
        let mut sink_to: Option<usize> = None;
        // What stays below the literal, which a value folded into it moves above:
        // `{ amenities: xs.map(f), popular: ys.some(g) }` ran `g` first, its
        // `xs = item.amenities` having kept only the first of the two below.
        let mut crossed: Option<Crossed> = None;
        let mut j = i + 1;
        while j < statements.len() {
            if let Some((prop, val)) = named_member_fill(&statements[j], &obj)
                .filter(|_| !elsewhere(&statements[i], &statements[j]))
            {
                count_other_identity(&statements[i], &statements[j]);
                if val_refs_forward(&val, &defined_after_regs, &defined_after_vars)
                    || super::reads_own_object(&statements[i], &val)
                {
                    crossed
                        .get_or_insert_with(|| Crossed::from(statements, i, changing))
                        .past(&statements[j]);
                    j += 1;
                    continue;
                }
                let past = crossed.as_ref().is_some_and(|c| !c.lets(&val));
                if env_write_seen && calls_with_closure(&val) {
                    if !goes_down(&statements[i], crossed.as_ref())
                        || !sinkable(
                            &statements[i],
                            &val,
                            &statements[i + 1..j],
                            &consumed[i + 1..j],
                        )
                    {
                        break;
                    }
                    sink_to = Some(j);
                } else if past {
                    break;
                }
                if let Some(properties) = object_properties_mut(&mut statements[i]) {
                    if let Some(slot) = properties.iter().position(|p| p.key.is_named(&prop)) {
                        if is_placeholder(&properties[slot].value)
                            && passes_later(properties, slot, &val, changing)
                        {
                            properties[slot].value = val;
                            consumed[j] = true;
                            record_defs(
                                &statements[j],
                                &mut defined_after_regs,
                                &mut defined_after_vars,
                            );
                            j += 1;
                            open -= 1;
                            if open == 0 {
                                break;
                            }
                            continue;
                        }
                    }
                }
                break;
            } else if obj_reassigned(&statements[j], &obj)
                || obj_used(&statements[j], &obj)
                || stmt_has_side_effects(&statements[j])
            {
                break;
            }
            env_write_seen |= writes_env_slot(&statements[j]);
            crossed
                .get_or_insert_with(|| Crossed::from(statements, i, changing))
                .past(&statements[j]);
            record_defs(
                &statements[j],
                &mut defined_after_regs,
                &mut defined_after_vars,
            );
            j += 1;
        }
        if let Some(k) = sink_to.filter(|&k| consumed[k]) {
            sinks.insert(k, i);
        }
        i += 1;
    }
    drop_consumed(statements, consumed, sinks);
}

fn named_member_fill(stmt: &Statement, obj: &ObjRef) -> Option<(String, Expression)> {
    let Statement::Assign {
        target: AssignTarget::Member {
            object, property, ..
        },
        value,
    } = stmt
    else {
        return None;
    };
    let obj_now = match object {
        Expression::Value(Value::Binding(Binding::Register(r))) => ObjRef::Register(*r),
        Expression::Value(Value::Binding(Binding::Variable(n))) => ObjRef::Name(n.name.clone()),
        _ => return None,
    };
    if !obj_ref_eq(&obj_now, obj) {
        return None;
    }
    Some((property.clone(), value.clone()))
}

fn rewrite_slot_index_names(statements: &mut [Statement]) {
    let mut shapes: Vec<(ObjRef, Vec<String>)> = Vec::new();
    rewrite_slot_index_names_in(statements, &mut shapes);
}

// Unlike the folding above, this recurses into nested bodies. Renaming `obj[2]`
// to `obj.end` moves nothing and evaluates nothing, so it is safe inside a branch
// or a loop, and that is where most slot fills actually sit. Shapes from the
// enclosing scope stay visible inside a nested body, and any shape whose object is
// reassigned somewhere in that body is dropped afterwards so a later fill cannot
// be renamed against a stale key list.
fn rewrite_slot_index_names_in(
    statements: &mut [Statement],
    shapes: &mut Vec<(ObjRef, Vec<String>)>,
) {
    for stmt in statements.iter_mut() {
        if let Some((obj, keys)) = object_ident_keys(stmt) {
            shapes.retain(|(o, _)| !obj_ref_eq(o, &obj));
            shapes.push((obj, keys));
            continue;
        }
        let rewritten = (|| {
            let Statement::Assign {
                target: AssignTarget::Index { object, key },
                ..
            } = stmt
            else {
                return None;
            };
            let n = match key {
                Expression::Value(Value::Constant(crate::ir::Constant::Integer(n))) if *n >= 0 => {
                    *n as usize
                }
                _ => return None,
            };
            let obj_now = match object {
                Expression::Value(Value::Binding(Binding::Register(r))) => ObjRef::Register(*r),
                Expression::Value(Value::Binding(Binding::Variable(name))) => {
                    ObjRef::Name(name.name.clone())
                }
                _ => return None,
            };
            shapes
                .iter()
                .find(|(o, _)| obj_ref_eq(o, &obj_now))
                .and_then(|(_, keys)| {
                    keys.get(n).map(|name| AssignTarget::Member {
                        object: object.clone(),
                        property: name.clone(),
                        own: false,
                    })
                })
        })();
        if let Some(new_target) = rewritten {
            if let Statement::Assign { target, .. } = stmt {
                *target = new_target;
            }
            continue;
        }
        if let Some(obj) = reassigned_here(stmt) {
            shapes.retain(|(o, _)| !obj_ref_eq(o, &obj));
        }

        // The nested bodies share one copy of the shapes, taken when the first
        // of them is reached (a statement without one copies nothing).
        let mut inner: Option<Vec<(ObjRef, Vec<String>)>> = None;
        crate::ir::map_nested_bodies_mut(stmt, |mut body| {
            let inner = inner.get_or_insert_with(|| clone_shapes(shapes));
            rewrite_slot_index_names_in(&mut body, inner);
            body
        });
        let deep = Reassigned::of(stmt);
        if !deep.is_empty() {
            shapes.retain(|(o, _)| !deep.contains(o));
        }
    }
}

// The object `obj_reassigned(stmt, _)` is true for, if any: at most one.
fn reassigned_here(stmt: &Statement) -> Option<ObjRef> {
    match stmt {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(r)),
            ..
        } => Some(ObjRef::Register(*r)),
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(v)),
            ..
        } => Some(ObjRef::Name(v.name.clone())),
        Statement::Let { name, .. } => Some(ObjRef::Name(name.name.clone())),
        _ => None,
    }
}

// Every object reassigned anywhere inside a statement, at any depth (the
// statement itself included), collected in one walk.
#[derive(Default)]
pub(super) struct Reassigned {
    regs: std::collections::HashSet<u32>,
    names: std::collections::HashSet<String>,
}

impl Reassigned {
    pub(super) fn of(stmt: &Statement) -> Reassigned {
        use crate::ir::Visitor;
        let mut r = Reassigned::default();
        r.visit_statement(stmt);
        r
    }

    fn is_empty(&self) -> bool {
        self.regs.is_empty() && self.names.is_empty()
    }

    pub(super) fn contains(&self, obj: &ObjRef) -> bool {
        match obj {
            ObjRef::Register(r) => self.regs.contains(r),
            ObjRef::Name(n) => self.names.contains(n),
        }
    }
}

impl<'b> crate::ir::Visitor<'b> for Reassigned {
    fn visit_statement(&mut self, s: &'b Statement) {
        match reassigned_here(s) {
            Some(ObjRef::Register(r)) => {
                self.regs.insert(r);
            }
            Some(ObjRef::Name(n)) => {
                self.names.insert(n);
            }
            None => {}
        }
        self.walk_statement(s);
    }
}

fn clone_shapes(shapes: &[(ObjRef, Vec<String>)]) -> Vec<(ObjRef, Vec<String>)> {
    shapes
        .iter()
        .map(|(o, k)| {
            let o = match o {
                ObjRef::Register(r) => ObjRef::Register(*r),
                ObjRef::Name(n) => ObjRef::Name(n.clone()),
            };
            (o, k.clone())
        })
        .collect()
}

fn object_ident_keys(stmt: &Statement) -> Option<(ObjRef, Vec<String>)> {
    let (obj, props) = match stmt {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(r)),
            value: Expression::Object { properties },
        } if !properties.is_empty() => (ObjRef::Register(*r), properties),
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(name)),
            value: Expression::Object { properties },
        } if !properties.is_empty() => (ObjRef::Name(name.name.clone()), properties),
        Statement::Let {
            name,
            value: Expression::Object { properties },
            ..
        } if !properties.is_empty() => (ObjRef::Name(name.name.clone()), properties),
        _ => return None,
    };
    let mut keys = Vec::with_capacity(props.len());
    for p in props {
        match &p.key {
            crate::ir::PropertyKey::Ident(s) => keys.push(s.clone()),
            _ => return None,
        }
    }
    Some((obj, keys))
}

fn obj_ref_eq(a: &ObjRef, b: &ObjRef) -> bool {
    match (a, b) {
        (ObjRef::Register(x), ObjRef::Register(y)) => x == y,
        (ObjRef::Name(x), ObjRef::Name(y)) => x == y,
        _ => false,
    }
}

// A fill matched to its literal by name whose object carries another identity
// than the literal's variable (IDENTITY_PLAN.md A3 step 3b): counted, with no
// output change, to decide whether matching by identity is worth doing.
fn count_other_identity(def: &Statement, fill: &Statement) {
    let def_var = match def {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(v)),
            ..
        }
        | Statement::Let { name: v, .. } => v,
        _ => return,
    };
    let object = match fill {
        Statement::Assign {
            target: AssignTarget::Index { object, .. } | AssignTarget::Member { object, .. },
            ..
        } => object,
        _ => return,
    };
    if let Expression::Value(Value::Binding(Binding::Variable(v))) = object {
        if let (Some(a), Some(b)) = (def_var.identity(), v.identity()) {
            if a != b {
                crate::ir::identity_guard::OTHER_IDENTITY_FILLS
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                log::trace!(target: "slots", "slot fill into another identity: `{}` {a:?} vs {b:?}", v.name);
            }
        }
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) enum ObjRef {
    Register(u32),
    Name(String),
}

// The object a literal is given to, empty ones too.
pub(super) fn obj_of_literal(stmt: &Statement) -> Option<ObjRef> {
    match stmt {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(r)),
            value: Expression::Object { .. },
        } => Some(ObjRef::Register(*r)),
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(name)),
            value: Expression::Object { .. },
        }
        | Statement::Let {
            name,
            value: Expression::Object { .. },
            ..
        } => Some(ObjRef::Name(name.name.clone())),
        _ => None,
    }
}

fn object_literal_def(stmt: &Statement) -> Option<(ObjRef, usize)> {
    match stmt {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(r)),
            value: Expression::Object { properties },
        } if !properties.is_empty() => Some((ObjRef::Register(*r), properties.len())),
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(name)),
            value: Expression::Object { properties },
        } if !properties.is_empty() => Some((ObjRef::Name(name.name.clone()), properties.len())),
        Statement::Let {
            name,
            value: Expression::Object { properties },
            ..
        } if !properties.is_empty() => Some((ObjRef::Name(name.name.clone()), properties.len())),
        _ => None,
    }
}

pub(super) fn object_properties_mut(stmt: &mut Statement) -> Option<&mut Vec<ObjectProperty>> {
    match stmt {
        Statement::Assign {
            value: Expression::Object { properties },
            ..
        }
        | Statement::Let {
            value: Expression::Object { properties },
            ..
        } => Some(properties),
        _ => None,
    }
}

// `obj[N] = val` with a constant N < prop_count → (N, val).
fn slot_index_fill(
    stmt: &Statement,
    obj: &ObjRef,
    prop_count: usize,
) -> Option<(usize, Expression)> {
    let Statement::Assign {
        target: AssignTarget::Index { object, key },
        value,
    } = stmt
    else {
        return None;
    };
    let matches_obj = match (obj, object) {
        (ObjRef::Register(r), Expression::Value(Value::Binding(Binding::Register(r2)))) => r == r2,
        (ObjRef::Name(n), Expression::Value(Value::Binding(Binding::Variable(n2)))) => n == n2,
        _ => false,
    };
    if !matches_obj {
        return None;
    }
    let n = match key {
        Expression::Value(Value::Constant(crate::ir::Constant::Integer(n))) if *n >= 0 => {
            *n as usize
        }
        _ => return None,
    };
    if n < prop_count {
        Some((n, value.clone()))
    } else {
        None
    }
}

// Whether `fill` stores into another variable of the literal's spelling.
fn elsewhere(def: &Statement, fill: &Statement) -> bool {
    matches!(fill, Statement::Assign { target, .. } if super::stores_elsewhere(def, target))
}

// Whether `e` creates a closure.
fn has_closure(e: &Expression) -> bool {
    use crate::ir::Visitor;
    struct C(bool);
    impl Visitor<'_> for C {
        fn visit_expression(&mut self, e: &Expression) {
            if matches!(e, Expression::Function { .. }) {
                self.0 = true;
            } else if !self.0 {
                self.walk_expression(e);
            }
        }
    }
    let mut c = C(false);
    c.visit_expression(e);
    c.0
}

// Whether `e` creates a closure and calls something, which may be the closure.
fn calls_with_closure(e: &Expression) -> bool {
    use crate::ir::Visitor;
    struct C(bool);
    impl Visitor<'_> for C {
        fn visit_expression(&mut self, e: &Expression) {
            self.0 |= matches!(e, Expression::Call { .. } | Expression::New { .. });
            if !self.0 {
                self.walk_expression(e);
            }
        }
    }
    let mut c = C(false);
    c.visit_expression(e);
    c.0 && has_closure(e)
}

// Whether `stmt` stores to an environment slot: a closure variable, or a name
// stamped with its slot.
fn writes_env_slot(stmt: &Statement) -> bool {
    match stmt {
        Statement::Assign {
            target: AssignTarget::Binding(b),
            ..
        } => match b {
            Binding::ClosureVar { .. } => true,
            Binding::Variable(v) => v.slot.is_some(),
            Binding::Register(_) => false,
        },
        Statement::Let { name, .. } => name.slot.is_some(),
        _ => false,
    }
}

// Whether the literal `lit`, with `value` folded in, can move below `between`, the statements up to its
// last fill (`consumed` marks those folded away). Its values are then evaluated
// later, so each statement left in between must only bind a name, and the
// values must read none of those names. What a closure captures is not read
// here: the closure reads it when called, after the stores, which is the point.
fn sinkable(lit: &Statement, value: &Expression, between: &[Statement], consumed: &[bool]) -> bool {
    use crate::ir::Visitor;
    let mut bound: Vec<&Binding> = Vec::new();
    let mut lets: Vec<&str> = Vec::new();
    for (s, &c) in between.iter().zip(consumed) {
        if c {
            continue;
        }
        match s {
            Statement::Assign {
                target: AssignTarget::Binding(b),
                ..
            } => bound.push(b),
            Statement::Let { name, .. } => lets.push(&name.name),
            Statement::Comment(_) => {}
            _ => return false,
        }
    }
    struct R<'a> {
        bound: &'a [&'a Binding],
        lets: &'a [&'a str],
        found: bool,
    }
    impl Visitor<'_> for R<'_> {
        fn visit_expression(&mut self, e: &Expression) {
            if let Expression::Value(Value::Binding(b)) = e {
                let hit = match b {
                    Binding::Register(r) => {
                        self.bound.iter().any(|x| matches!(x, Binding::Register(y) if y == r))
                    }
                    Binding::Variable(v) => {
                        self.lets.contains(&v.name.as_str())
                            || self
                                .bound
                                .iter()
                                .any(|x| matches!(x, Binding::Variable(y) if y.name == v.name))
                    }
                    Binding::ClosureVar { level, slot, .. } => self.bound.iter().any(|x| {
                        matches!(x, Binding::ClosureVar { level: l, slot: s, .. } if l == level && s == slot)
                    }),
                };
                self.found |= hit;
            }
            if !self.found {
                self.walk_expression(e);
            }
        }
    }
    let Some(properties) = object_properties(lit) else {
        return false;
    };
    let mut r = R {
        bound: &bound,
        lets: &lets,
        found: false,
    };
    for p in properties {
        r.visit_expression(&p.value);
    }
    r.visit_expression(value);
    !r.found
}

fn object_properties(stmt: &Statement) -> Option<&Vec<ObjectProperty>> {
    match stmt {
        Statement::Assign {
            value: Expression::Object { properties },
            ..
        }
        | Statement::Let {
            value: Expression::Object { properties },
            ..
        } => Some(properties),
        _ => None,
    }
}

// Record the register/variable a statement binds, so a later fill value can be
// tested for referencing it. Only simple register/variable/let targets create a
// name a fill value could read; member/index writes mutate an existing binding.
fn record_defs(stmt: &Statement, regs: &mut Vec<u32>, vars: &mut Vec<String>) {
    match stmt {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(r)),
            ..
        } => regs.push(*r),
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(n)),
            ..
        } => vars.push(n.name.clone()),
        Statement::Let { name, .. } => vars.push(name.name.clone()),
        // `({ a: obj.x, threads } = arg0)` binds `threads`: a later fill reading
        // it cannot move above it (Discord FORUM_UNREADS read `threads` before
        // the destructuring set it).
        Statement::Assign { target, .. } => destructured_bindings(target, regs, vars),
        _ => {}
    }
}

// The registers and variables a destructuring target binds.
fn destructured_bindings(target: &AssignTarget, regs: &mut Vec<u32>, vars: &mut Vec<String>) {
    let mut one = |t: &AssignTarget| match t {
        AssignTarget::Binding(Binding::Register(r)) => regs.push(*r),
        AssignTarget::Binding(Binding::Variable(n)) => vars.push(n.name.clone()),
        _ => destructured_bindings(t, regs, vars),
    };
    match target {
        AssignTarget::DestructuringArray(items) => {
            items.iter().flatten().for_each(|(slot, _)| one(slot))
        }
        AssignTarget::DestructuringArrayRest { elements, rest } => {
            elements.iter().flatten().for_each(|(slot, _)| one(slot));
            one(rest);
        }
        AssignTarget::DestructuringObject(props) => props.iter().for_each(|(_, slot, _)| one(slot)),
        AssignTarget::DestructuringObjectRest { properties, rest } => {
            properties.iter().for_each(|(_, slot, _)| one(slot));
            one(rest);
        }
        AssignTarget::Rest(inner) => one(inner),
        _ => {}
    }
}

// Whether a fill value reads any register/variable defined after the object
// literal. Such a value cannot be hoisted into the literal without reading it
// before it is assigned.
fn val_refs_forward(val: &Expression, regs: &[u32], vars: &[String]) -> bool {
    use crate::ir::Visitor;
    struct C<'a> {
        regs: &'a [u32],
        vars: &'a [String],
        found: bool,
    }
    impl Visitor<'_> for C<'_> {
        fn visit_expression(&mut self, e: &Expression) {
            match e {
                Expression::Value(Value::Binding(Binding::Register(r)))
                    if self.regs.contains(r) =>
                {
                    self.found = true
                }
                Expression::Value(Value::Binding(Binding::Variable(n)))
                    if self.vars.iter().any(|v| v == n) =>
                {
                    self.found = true
                }
                _ => {}
            }
            if !self.found {
                self.walk_expression(e);
            }
        }
    }
    let mut c = C {
        regs,
        vars,
        found: false,
    };
    c.visit_expression(val);
    c.found
}

fn obj_reassigned(stmt: &Statement, obj: &ObjRef) -> bool {
    match (obj, stmt) {
        (
            ObjRef::Register(r),
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(r2)),
                ..
            },
        ) => r == r2,
        (
            ObjRef::Name(n),
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(n2)),
                ..
            },
        ) => n == n2,
        (ObjRef::Name(n), Statement::Let { name, .. }) => name == n,
        _ => false,
    }
}

fn obj_used(stmt: &Statement, obj: &ObjRef) -> bool {
    match obj {
        ObjRef::Register(r) => is_reg_used(stmt, *r),
        ObjRef::Name(n) => stmt_uses_var(stmt, n),
    }
}

fn stmt_uses_var(stmt: &Statement, name: &str) -> bool {
    match stmt {
        Statement::Assign { target, value } => {
            target_uses_var(target, name) || expr_uses_var(value, name)
        }
        Statement::Let { value, .. } => expr_uses_var(value, name),
        Statement::Expr(e) | Statement::Return(Some(e)) | Statement::Throw(e) => {
            expr_uses_var(e, name)
        }
        Statement::If { condition, .. }
        | Statement::While { condition, .. }
        | Statement::DoWhile { condition, .. } => expr_uses_var(condition, name),
        _ => false,
    }
}

fn target_uses_var(target: &AssignTarget, name: &str) -> bool {
    match target {
        AssignTarget::Member { object, .. } => expr_uses_var(object, name),
        AssignTarget::Index { object, key } => {
            expr_uses_var(object, name) || expr_uses_var(key, name)
        }
        // A destructuring slot can store into the object: `({ a: obj.x } = v)`.
        _ => {
            let mut hit = false;
            crate::ir::for_each_target_expression(target, &mut |e| hit |= expr_uses_var(e, name));
            hit
        }
    }
}

fn expr_uses_var(expr: &Expression, name: &str) -> bool {
    use crate::ir::Visitor;
    struct C<'a>(&'a str, bool);
    impl Visitor<'_> for C<'_> {
        fn visit_expression(&mut self, e: &Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(n))) = e {
                if n == self.0 {
                    self.1 = true;
                    return;
                }
            }
            if !self.1 {
                self.walk_expression(e);
            }
        }
    }
    let mut c = C(name, false);
    c.visit_expression(expr);
    c.1
}

// The literal's slots still waiting for a fill.
fn placeholder_count(stmt: &Statement) -> usize {
    match stmt {
        Statement::Assign {
            value: Expression::Object { properties },
            ..
        }
        | Statement::Let {
            value: Expression::Object { properties },
            ..
        } => properties
            .iter()
            .filter(|p| is_placeholder(&p.value))
            .count(),
        _ => 0,
    }
}

pub(super) fn is_placeholder(expr: &Expression) -> bool {
    matches!(
        expr,
        Expression::Value(Value::Constant(
            crate::ir::Constant::Null | crate::ir::Constant::Undefined
        ))
    )
}
