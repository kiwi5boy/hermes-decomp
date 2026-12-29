use crate::ir::{
    map_nested_bodies_mut, AssignTarget, Binding, Expression, ObjectProperty, PropertyKey,
    Statement, Value,
};
use std::collections::{BTreeMap, HashMap};

// Fold a straight-line run of `obj.prop = value` into the object `obj` holds,
// so `jsx(Tag, obj)` sees a literal. A key written twice has the later value.
//
// The store's value moves up to the literal, so nothing between the two may
// change what it reads: a statement in between that writes a variable the
// value reads, or one with an effect when the value has one too or reads a
// property, ends the run for that object (W16i moves the literal down instead). A raw generator step built its result as `obj5 = { value:
// null }; _Promise = globalThis.Promise; obj5.value = _Promise.resolve(…)`, and
// the fold read `_Promise` before it was assigned (then the dead store went).
//
// Nor may anything in between see the object, when anything in between has an
// effect: a statement that reads it (`slot = obj`, `f(obj)`) or creates a
// function (which may capture it) lets the effect observe the property early.
// `_interopRequireWildcard` builds `n = {}`, copies the module's keys onto it
// in a `forEach`, then sets `n.default`: folded, `default` came first in
// `Object.keys(n)`.
//
// Nor may anything in between read that property: `walk = obj.walk; obj.walk =
// null` folded made `walk` null. And a value with an effect is not overwritten.
//
// The store is matched by spelling, so one into another variable of that name
// is left alone (React's `hook.memoizedState = ref`, both `obj` so far).
//
// Nor may the value read the object itself (`context.Provider = context`): in
// the literal it is what the variable held before.
pub(super) fn fold_prop_assignments(stmts: Vec<Statement>) -> Vec<Statement> {
    // An object literal in progress: the index in `out` of the statement that
    // holds it, and the step that wrote it. What ran since is read off `seen`.
    struct Open {
        at: usize,
        step: usize,
    }
    // What each statement that ran did, by step (1, 2, ...): the last step that
    // wrote, or read, each variable, and the last step with an effect or that
    // created a function. An object sees the steps after its own.
    #[derive(Default)]
    struct Seen {
        written: HashMap<String, usize>,
        read: HashMap<String, usize>,
        effect: usize,
        // The last store into an object something else may read.
        store: usize,
        function: usize,
        // The last step that read each property, of any object, and the last
        // that read one by a computed key or copied an object's properties.
        property: HashMap<String, usize>,
        any_property: usize,
    }
    let mut objects: BTreeMap<String, Open> = BTreeMap::new();
    let mut seen = Seen::default();
    let mut step = 0usize;
    let mut fresh = crate::transforms::inline::FreshLiterals::default();
    let mut out: Vec<Statement> = Vec::with_capacity(stmts.len());
    for stmt in stmts {
        // Whether `stmt` folded into a literal (it then runs nowhere else).
        let mut folded = false;
        if let Statement::Assign { target, value } = &stmt {
            if let (Some(obj_name), Some(key)) = (member_var_target(target), ident_key(target)) {
                let own =
                    |o: &&Open| !crate::transforms::objects::stores_elsewhere(&out[o.at], target);
                if let Some(o) = objects.get(&obj_name).filter(own) {
                    let since = o.step;
                    let reads = variables_read(value);
                    let effects = seen.effect > since;
                    let read = seen.read.get(&obj_name).is_some_and(|&s| s > since);
                    let escaped = seen.function > since || read;
                    let property_read = read
                        && (seen.any_property > since
                            || property_name(&key)
                                .and_then(|k| seen.property.get(k))
                                .is_some_and(|&s| s > since));
                    let overwrites_effect = matches!(
                        binding_value_mut(&mut out[o.at]),
                        Some(Expression::Object { properties }) if properties
                            .iter()
                            .any(|p| prop_key_eq(&p.key, &key) && p.value.has_side_effects())
                    );
                    let blocked = crate::transforms::objects::reads_own_object(&out[o.at], value)
                        || reads
                            .iter()
                            .any(|r| seen.written.get(r).is_some_and(|&s| s > since))
                        || (effects
                            && (value.has_side_effects() || reads_property(value) || escaped))
                        || (seen.store > since
                            && (value.has_side_effects() || reads_property(value)))
                        || property_read
                        || overwrites_effect;
                    if blocked {
                        objects.remove(&obj_name);
                    } else if let Some(Expression::Object { properties }) =
                        binding_value_mut(&mut out[o.at])
                    {
                        if let Some(existing) =
                            properties.iter_mut().find(|p| prop_key_eq(&p.key, &key))
                        {
                            existing.value = value.clone();
                        } else {
                            properties.push(ObjectProperty {
                                key,
                                value: value.clone(),
                            });
                        }
                        folded = true;
                    }
                }
            }
        }
        if folded {
            continue;
        }
        // `obj[k] = v` adds its key now: a later store folded into the literal
        // would add its own before it.
        if let Statement::Assign {
            target: AssignTarget::Index { object, key },
            ..
        } = &stmt
        {
            if let Expression::Value(Value::Binding(Binding::Variable(name))) = object {
                if !matches!(key, Expression::Value(Value::Constant(_))) {
                    objects.remove(&name.name);
                }
            }
        }
        step += 1;
        // What this statement does, for every literal still open. A literal
        // opened later only looks at later steps, so with none open there is
        // nothing to record.
        if !objects.is_empty() {
            for w in variables_written(&stmt) {
                seen.written.insert(w, step);
            }
            if crate::ir::stmt_has_side_effects(&stmt) {
                seen.effect = step;
            }
            if fresh.stores_to_shared(&stmt) {
                seen.store = step;
            }
            let reads = statement_reads(&stmt);
            if reads.function {
                seen.function = step;
            }
            for r in reads.variables {
                seen.read.insert(r, step);
            }
            for p in reads.properties {
                seen.property.insert(p, step);
            }
            if reads.any_property {
                seen.any_property = step;
            }
        }
        fresh.step(&stmt);
        let open = |at: usize| Open { at, step };
        match stmt {
            Statement::Let { name, value, kind } => {
                if matches!(value, Expression::Object { .. }) {
                    objects.insert(name.name.clone(), open(out.len()));
                } else {
                    objects.remove(name.as_str());
                }
                out.push(Statement::Let { name, value, kind });
            }
            Statement::Assign { target, value } => {
                if let AssignTarget::Binding(Binding::Variable(name)) = &target {
                    if matches!(value, Expression::Object { .. }) {
                        objects.insert(name.name.clone(), open(out.len()));
                    } else {
                        objects.remove(name.as_str());
                    }
                }
                out.push(Statement::Assign { target, value });
            }
            other => {
                let mut s = other;
                map_nested_bodies_mut(&mut s, fold_prop_assignments);
                out.push(s);
            }
        }
    }
    out
}

// What a statement reads anywhere in it, and whether it creates a function.
#[derive(Default)]
struct Reads {
    variables: std::collections::HashSet<String>,
    properties: std::collections::HashSet<String>,
    any_property: bool,
    function: bool,
}

impl<'a> crate::ir::Visitor<'a> for Reads {
    fn visit_expression(&mut self, e: &'a Expression) {
        match e {
            Expression::Value(Value::Binding(Binding::Variable(v))) => {
                self.variables.insert(v.name.clone());
            }
            Expression::Member { property, .. } => match property_name(property) {
                Some(name) => {
                    self.properties.insert(name.to_string());
                }
                None => self.any_property = true,
            },
            Expression::Spread(_) => self.any_property = true,
            Expression::Function { .. } => self.function = true,
            _ => {}
        }
        self.walk_expression(e);
    }
}

fn statement_reads(s: &Statement) -> Reads {
    let mut r = Reads::default();
    crate::ir::Visitor::visit_statement(&mut r, s);
    r
}

fn reads_property(e: &Expression) -> bool {
    let mut r = Reads::default();
    crate::ir::Visitor::visit_expression(&mut r, e);
    r.any_property || !r.properties.is_empty()
}

fn property_name(key: &PropertyKey) -> Option<&str> {
    match key {
        PropertyKey::Ident(name) | PropertyKey::String(name) => Some(name),
        _ => None,
    }
}

fn variables_read(e: &Expression) -> std::collections::HashSet<String> {
    use crate::ir::Visitor;
    struct R(std::collections::HashSet<String>);
    impl<'a> Visitor<'a> for R {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                self.0.insert(v.name.clone());
            }
            self.walk_expression(e);
        }
    }
    let mut r = R(std::collections::HashSet::new());
    r.visit_expression(e);
    r.0
}

// Every variable the statement assigns or declares, nested bodies included.
fn variables_written(s: &Statement) -> std::collections::HashSet<String> {
    use crate::ir::Visitor;
    struct W(std::collections::HashSet<String>);
    impl<'a> Visitor<'a> for W {
        fn visit_statement(&mut self, s: &'a Statement) {
            if let Statement::Let { name, .. } = s {
                self.0.insert(name.name.clone());
            }
            self.walk_statement(s);
        }
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                self.0.insert(v.name.clone());
            }
            self.walk_assign_target(t);
        }
    }
    let mut w = W(std::collections::HashSet::new());
    w.visit_statement(s);
    w.0
}

fn member_var_target(target: &AssignTarget) -> Option<String> {
    if let AssignTarget::Member { object, .. } = target {
        if let Expression::Value(Value::Binding(Binding::Variable(name))) = object {
            return Some(name.name.clone());
        }
    }
    None
}

fn ident_key(target: &AssignTarget) -> Option<PropertyKey> {
    if let AssignTarget::Member { property, .. } = target {
        return Some(PropertyKey::Ident(property.clone()));
    }
    None
}

fn prop_key_eq(a: &PropertyKey, b: &PropertyKey) -> bool {
    match b {
        PropertyKey::Ident(name) | PropertyKey::String(name) => a.is_named(name),
        _ => false,
    }
}

// The value a `let name = v` or `name = v` statement holds.
fn binding_value_mut(stmt: &mut Statement) -> Option<&mut Expression> {
    match stmt {
        Statement::Let { value, .. }
        | Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(_)),
            value,
        } => Some(value),
        _ => None,
    }
}
