// Strip meaningless Hermes `this` arguments from calls.
//
// In Hermes bytecode, ALL function calls pass `this` as arguments[0].
// For non-method calls, this is meaningless (register reuse artifact).
// This pass strips it at the IR level so that dead assignment elimination
// can catch variables that were only used as `this` arguments.

use crate::ir::{AssignTarget, Expression, PropertyKey, Statement, Value};

// `HermesInternal.concat(a, b, c, ...)` (emitted for template literals / string
// concatenation) takes real operands, NOT a `this` receiver. Its first argument
// must never be stripped.
fn is_hermes_internal_concat(callee: &Expression) -> bool {
    if let Expression::Member {
        object, property, ..
    } = callee
    {
        let is_concat =
            matches!(property, PropertyKey::Ident(p) | PropertyKey::String(p) if p == "concat");
        if is_concat {
            return mentions_hermes_internal(object);
        }
    }
    false
}

// `Object.create`, `<...>.Object.create` or `Object.create`, regardless of how
// the global `Object` is rendered (bare variable, member on globalThis, etc.).
pub(crate) fn is_object_create(callee: &Expression) -> bool {
    if let Expression::Member {
        object, property, ..
    } = callee
    {
        let is_create =
            matches!(property, PropertyKey::Ident(p) | PropertyKey::String(p) if p == "create");
        if is_create {
            return match object.as_ref() {
                Expression::Value(Value::Binding(crate::ir::Binding::Variable(v))) => v == "Object",
                Expression::Member { property, .. } => {
                    matches!(property, PropertyKey::Ident(p) | PropertyKey::String(p) if p == "Object")
                }
                _ => false,
            };
        }
    }
    false
}

// `[...arguments].slice(N)`, which `spread_rest` builds from
// `HermesBuiltin.copyRestArgs(N)` with no receiver argument: N is the rest
// parameter's index, and stripping it as a receiver made every rest parameter
// start at 0.
fn is_rest_args_slice(callee: &Expression) -> bool {
    let Expression::Member {
        object, property, ..
    } = callee
    else {
        return false;
    };
    if !matches!(property, PropertyKey::Ident(p) if p == "slice") {
        return false;
    }
    let Expression::Array { elements } = object.as_ref() else {
        return false;
    };
    matches!(
        elements.as_slice(),
        [Some(Expression::Spread(inner))]
            if matches!(inner.as_ref(), Expression::Value(Value::Arguments))
                || matches!(inner.as_ref(), Expression::Value(Value::Binding(crate::ir::Binding::Variable(v))) if v == "arguments")
    )
}

// `HermesBuiltin.getMethod`, the callee of a call that still passes its
// receiver slot first (`getMethod(undefined, object, key)`).
fn is_get_method(callee: &Expression) -> bool {
    let Expression::Member {
        object,
        property: PropertyKey::Ident(p),
        ..
    } = callee
    else {
        return false;
    };
    p == "getMethod"
        && match object.as_ref() {
            Expression::Value(Value::Binding(crate::ir::Binding::Variable(v))) => {
                v == "HermesBuiltin"
            }
            Expression::Member {
                object,
                property: PropertyKey::Ident(h),
                ..
            } => {
                h == "HermesBuiltin" && matches!(object.as_ref(), Expression::Value(Value::Global))
            }
            _ => false,
        }
}

fn mentions_hermes_internal(e: &Expression) -> bool {
    match e {
        Expression::Value(Value::Binding(crate::ir::Binding::Variable(v))) => v == "HermesInternal",
        Expression::Member {
            object, property, ..
        } => {
            matches!(property, PropertyKey::Ident(p) | PropertyKey::String(p) if p == "HermesInternal")
                || mentions_hermes_internal(object)
        }
        _ => false,
    }
}

// Strip meaningless `this` from Call expressions at the IR level.
// - For method calls (callee is Member, object == args[0]): strip args[0]
// - For variable callees (not Member): strip args[0] if non-trivial
// - For explicit .call (callee is Member with prop "call"): strip args[0] (function self-ref)
// - Keep args[0] only when it's needed (already undefined/global -> keep as-is for consistency)
// Give a call through an environment slot that holds a private method
// (`function #m`, as the closure context recorded the slot's value) the
// method's name, so `strip_hermes_this` keeps its receiver: a body built before
// slot naming calls it through a placeholder (`closure_1_27(self)`).
pub fn name_private_method_callees(
    stmts: &mut [Statement],
    closure_ctx: Option<&crate::analysis::ClosureContext>,
    function: u32,
) {
    use crate::analysis::closure::ClosureSlotValue;
    use crate::ir::MutVisitor;
    let Some(ctx) = closure_ctx else { return };
    struct N<'c>(&'c crate::analysis::ClosureContext, u32);
    impl N<'_> {
        fn method(&self, v: &crate::ir::Var) -> Option<String> {
            // The stamp where there is one; else what the bake recorded
            // for the placeholder, or its spelling (`closure_1_27`).
            let at = v.slot.map(|s| (s.owner, s.slot)).or_else(|| {
                self.0.resolve_baked(self.1, &v.name).or_else(|| {
                    let p = crate::ir::placeholder::parse(&v.name)?;
                    if p.variant.is_some() {
                        return None;
                    }
                    Some((self.0.slot_owner(self.1, p.level)?, p.slot))
                })
            });
            let held = at.and_then(|at| {
                self.0.private_methods.get(&at).cloned().or_else(|| {
                    match self
                        .0
                        .function_closures
                        .get(&at.0)
                        .and_then(|info| info.slots.get(&at.1))
                    {
                        Some(ClosureSlotValue::Function { name: Some(n), .. })
                            if n.starts_with('#') =>
                        {
                            Some(n.clone())
                        }
                        _ => None,
                    }
                })
            });
            held
        }
    }
    impl MutVisitor for N<'_> {
        fn visit_expression(&mut self, e: &mut Expression) {
            if let Expression::Call { callee, .. } = e {
                if let Expression::Value(Value::Binding(crate::ir::Binding::Variable(v))) =
                    callee.as_mut()
                {
                    if let Some(n) = self.method(v) {
                        if !v.name.starts_with('#') {
                            v.name = n;
                        }
                    }
                }
            }
            self.walk_expression(e);
        }
    }
    let mut n = N(ctx, function);
    put_private_names_back(stmts, &|v| n.method(v).is_some());
    for s in stmts.iter_mut() {
        n.visit_statement(s);
    }
}

// `tmp = #f; o[tmp]`: one register held the private name, or the slot of a private
// method, for several uses. Neither is a value a local can hold in the source, and
// neither changes: the name goes to every use, the method's slot to every call.
fn put_private_names_back(stmts: &mut [Statement], is_method: &dyn Fn(&crate::ir::Var) -> bool) {
    use crate::ir::{Binding, MutVisitor, Visitor};
    use std::collections::HashMap;

    #[derive(Default)]
    struct Defs(HashMap<Binding, Vec<Option<Expression>>>);
    impl<'a> Visitor<'a> for Defs {
        fn visit_statement(&mut self, s: &'a Statement) {
            match s {
                Statement::Assign {
                    target: AssignTarget::Binding(b),
                    value,
                } => self
                    .0
                    .entry(b.clone())
                    .or_default()
                    .push(Some(value.clone())),
                Statement::Let { name, value, .. } => self
                    .0
                    .entry(Binding::Variable(name.clone()))
                    .or_default()
                    .push(Some(value.clone())),
                _ => {}
            }
            self.walk_statement(s);
        }
    }
    let mut defs = Defs::default();
    for s in stmts.iter() {
        defs.visit_statement(s);
    }
    let mut names = HashMap::new();
    let mut methods = HashMap::new();
    for (b, values) in defs.0 {
        // Loaded again in another arm, it is the same name.
        let [Some(value), rest @ ..] = values.as_slice() else {
            continue;
        };
        if rest.iter().any(|v| v.as_ref() != Some(value)) {
            continue;
        }
        // A slot's own store stays: other bodies read the slot.
        if matches!(&b, Binding::Variable(v) if v.slot.is_some()) {
            continue;
        }
        let Expression::Value(Value::Binding(Binding::Variable(v))) = value else {
            continue;
        };
        if crate::ir::expr::display::private_field_name(value).is_some() {
            names.insert(b, value.clone());
        } else if is_method(v) {
            methods.insert(b, value.clone());
        }
    }
    if names.is_empty() && methods.is_empty() {
        return;
    }
    struct Put(HashMap<Binding, Expression>, HashMap<Binding, Expression>);
    impl MutVisitor for Put {
        fn visit_expression(&mut self, e: &mut Expression) {
            if let Expression::Call { callee, .. } = e {
                if let Expression::Value(Value::Binding(b)) = callee.as_ref() {
                    if let Some(method) = self.1.get(b) {
                        **callee = method.clone();
                    }
                }
            }
            if let Expression::Value(Value::Binding(b)) = e {
                if let Some(name) = self.0.get(b) {
                    *e = name.clone();
                    return;
                }
            }
            self.walk_expression(e);
        }
    }
    let mut put = Put(names, methods);
    for s in stmts.iter_mut() {
        put.visit_statement(s);
    }
}

pub fn strip_hermes_this(stmts: &mut [Statement]) {
    keep_method_receivers(stmts);
    strip_list(stmts);
}

fn strip_list(stmts: &mut [Statement]) {
    for stmt in stmts.iter_mut() {
        strip_this_in_stmt(stmt);
    }
}

// A call through a variable that holds a method read off an object, passing
// that object as its receiver: `push = items.push; push(items, x)`. The read
// is kept apart from the call when an argument is evaluated in between (or the
// read is used twice), and its receiver is real, not the `undefined` a plain
// call passes. Stripped like one, it printed `push(x)`, a call with no `this`.
// It becomes `push.call(push, items, x)`, which the `.call` rule below brings
// to `push.call(items, x)`. The receiver may be a copy of the object, assigned
// once (`tmp = items; forEach = items.forEach; forEach(tmp, cb)`: the read was
// hoisted above a branch whose arms both call it).
fn keep_method_receivers(stmts: &mut [Statement]) {
    use crate::ir::{Binding, MutVisitor, Visitor};
    use std::collections::HashMap;

    // Each binding with the number of its assignments and the value of the
    // first: the binding a copy reads, and the value itself.
    // And the bindings assigned more than one value.
    #[allow(clippy::type_complexity)]
    struct Defs(
        HashMap<Binding, (usize, Option<Binding>, Expression)>,
        std::collections::HashSet<Binding>,
        // The object of every member read assigned to a binding.
        HashMap<Binding, Vec<Expression>>,
    );
    impl<'a> Visitor<'a> for Defs {
        fn visit_statement(&mut self, s: &'a Statement) {
            match s {
                Statement::Assign {
                    target: AssignTarget::Binding(b),
                    value,
                } => self.note(b.clone(), value),
                Statement::Let { name, value, .. } => {
                    self.note(Binding::Variable(name.clone()), value)
                }
                _ => {}
            }
            self.walk_statement(s);
        }
    }
    impl Defs {
        fn note(&mut self, b: Binding, value: &Expression) {
            let object = match value {
                Expression::Member { object, .. } => Some(object.as_ref().clone()),
                // `HermesBuiltin.getMethod(object, key)`, `object[key]` (spec
                // GetMethod): an iterator's `return`, called on the iterator
                // when a loop exits early (`method.call(iter)`).
                Expression::Call { callee, arguments } if is_get_method(callee) => {
                    arguments.get(1).cloned()
                }
                _ => None,
            };
            let copy = match value {
                Expression::Value(Value::Binding(c)) => Some(c.clone()),
                _ => None,
            };
            if let Some(o) = &object {
                // `create = create.create`: named alike, the receiver is another.
                if *o != Expression::Value(Value::Binding(b.clone())) {
                    self.2.entry(b.clone()).or_default().push(o.clone());
                }
            }
            let e = self.0.entry(b.clone()).or_insert((0, copy, value.clone()));
            e.0 += 1;
            // Assigned the same read every time: it holds what that read
            // does (`out = globalThis.out` in two arms of a generator's step).
            if e.2 != *value {
                self.1.insert(b);
            }
        }
    }
    let mut defs = Defs(HashMap::new(), Default::default(), HashMap::new());
    for s in stmts.iter() {
        defs.visit_statement(s);
    }
    // A binding assigned a member read, the same one each time: `log = globalThis.log` holds what
    // `globalThis.log` does where `push = globalThis.log.push` read it (one
    // register in the bytecode, printed twice).
    let reads: HashMap<Binding, Expression> = defs
        .0
        .iter()
        .filter(|(b, (_, _, v))| !defs.1.contains(*b) && is_read(v))
        .map(|(b, (_, _, v))| (b.clone(), v.clone()))
        .collect();
    // Those assigned in one place, the only ones whose read may stand for them:
    // a step function assigns `out` in one resume and calls on it in the next,
    // where `globalThis.out` can hold something else by then.
    let once: std::collections::HashSet<Binding> = defs
        .0
        .iter()
        .filter(|(_, (n, _, _))| *n == 1)
        .map(|(b, _)| b.clone())
        .collect();
    let copies: HashMap<Binding, Binding> = defs
        .0
        .iter()
        .filter_map(|(b, (n, copy, _))| {
            (*n == 1)
                .then_some(())
                .and(copy.clone().map(|c| (b.clone(), c)))
        })
        .collect();
    // One assigned in several places has the receiver of any of them: a method read
    // in a `try` and again in its `finally` shares a variable.
    let methods = defs.2;
    // Bindings holding `HermesInternal.concat`, itself or through one holding
    // `HermesInternal`. Its first argument is the template's first part, never a
    // receiver to match: loaded once for two branches, `concat("Unfollow ", name)`
    // printed as `${name}`.
    let concats: std::collections::HashSet<Binding> = reads
        .iter()
        .filter(|(_, v)| {
            is_hermes_internal_concat(v)
                || matches!(v, Expression::Member { object, property: PropertyKey::Ident(p), .. }
                    if p == "concat"
                        && matches!(object.as_ref(), Expression::Value(Value::Binding(b))
                            if reads.get(b).is_some_and(mentions_hermes_internal)))
        })
        .map(|(b, _)| b.clone())
        .collect();
    if methods.is_empty() && concats.is_empty() {
        return;
    }
    // A chain of property reads off a binding or a global: read twice, the
    // same value where nothing runs between.
    fn is_read(e: &Expression) -> bool {
        match e {
            Expression::Member {
                object,
                property: PropertyKey::Ident(_),
                optional: false,
            } => matches!(object.as_ref(), Expression::Value(_)) || is_read(object),
            _ => false,
        }
    }
    // The same value: equal, bindings that copy one binding, or a binding
    // holding the very read the other is.
    fn same(
        copies: &HashMap<Binding, Binding>,
        reads: &HashMap<Binding, Expression>,
        a: &Expression,
        b: &Expression,
    ) -> bool {
        let read = |e: &Expression| match e {
            Expression::Value(Value::Binding(x)) => reads.get(x).cloned(),
            _ => None,
        };
        if read(a).is_some_and(|r| &r == b) || read(b).is_some_and(|r| &r == a) {
            return true;
        }
        fn root<'c>(
            copies: &'c HashMap<Binding, Binding>,
            e: &'c Expression,
        ) -> Option<&'c Binding> {
            let Expression::Value(Value::Binding(b)) = e else {
                return None;
            };
            let mut b = b;
            for _ in 0..8 {
                match copies.get(b) {
                    Some(next) => b = next,
                    None => break,
                }
            }
            Some(b)
        }
        a == b || root(copies, a).is_some_and(|r| root(copies, b) == Some(r))
    }
    struct Keep<'m>(
        &'m HashMap<Binding, Vec<Expression>>,
        &'m HashMap<Binding, Binding>,
        &'m HashMap<Binding, Expression>,
        &'m std::collections::HashSet<Binding>,
        &'m std::collections::HashSet<Binding>,
    );
    impl MutVisitor for Keep<'_> {
        fn visit_expression(&mut self, e: &mut Expression) {
            self.walk_expression(e);
            let Expression::Call { callee, arguments } = e else {
                return;
            };
            let Expression::Value(Value::Binding(b)) = callee.as_ref() else {
                return;
            };
            if self.4.contains(b) && !arguments.is_empty() {
                let function = callee.as_ref().clone();
                **callee = Expression::member(function.clone(), "call");
                arguments.insert(0, function);
            } else if arguments.first().is_some_and(|first| {
                self.0
                    .get(b)
                    .is_some_and(|o| o.iter().any(|o| same(self.1, self.2, o, first)))
            }) {
                // A receiver that only holds the read is the read itself: the
                // binding, used nowhere else, is dropped as dead later.
                if let Expression::Value(Value::Binding(x)) = &arguments[0] {
                    if let (Some(r), Some(o)) = (self.2.get(x), self.0.get(b)) {
                        if o.contains(r) && self.3.contains(x) {
                            arguments[0] = r.clone();
                        }
                    }
                }
                let function = callee.as_ref().clone();
                **callee = Expression::member(function.clone(), "call");
                arguments.insert(0, function);
            }
        }
    }
    let mut keep = Keep(&methods, &copies, &reads, &once, &concats);
    for s in stmts.iter_mut() {
        keep.visit_statement(s);
    }
}

fn strip_this_in_stmt(stmt: &mut Statement) {
    match stmt {
        Statement::Assign { target, value } => {
            strip_this_in_target(target);
            strip_this_in_expr(value);
        }
        Statement::Let { value, .. } => strip_this_in_expr(value),
        Statement::Expr(e) | Statement::Delete { target: e, .. } => strip_this_in_expr(e),
        Statement::Return(Some(e)) | Statement::Throw(e) => strip_this_in_expr(e),
        Statement::If {
            condition,
            then_body,
            else_body,
        } => {
            strip_this_in_expr(condition);
            strip_list(then_body);
            strip_list(else_body);
        }
        Statement::While { condition, body } | Statement::DoWhile { condition, body } => {
            strip_this_in_expr(condition);
            strip_list(body);
        }
        Statement::For {
            init,
            condition,
            update,
            body,
        } => {
            if let Some(s) = init {
                strip_this_in_stmt(s);
            }
            if let Some(e) = condition {
                strip_this_in_expr(e);
            }
            if let Some(s) = update {
                strip_this_in_stmt(s);
            }
            strip_list(body);
        }
        Statement::ForIn { object, body, .. } => {
            strip_this_in_expr(object);
            strip_list(body);
        }
        Statement::ForOf { iterable, body, .. } => {
            strip_this_in_expr(iterable);
            strip_list(body);
        }
        Statement::Block(inner) => strip_list(inner),
        Statement::TryCatch {
            try_body,
            catch_body,
            finally_body,
            ..
        } => {
            strip_list(try_body);
            strip_list(catch_body);
            strip_list(finally_body);
        }
        Statement::Switch {
            discriminant,
            cases,
            default,
        } => {
            strip_this_in_expr(discriminant);
            for (e, body) in cases.iter_mut() {
                strip_this_in_expr(e);
                strip_list(body);
            }
            if let Some(d) = default {
                strip_list(d);
            }
        }
        _ => {}
    }
}

fn strip_this_in_target(target: &mut AssignTarget) {
    match target {
        AssignTarget::Member { object, .. } => strip_this_in_expr(object),
        AssignTarget::Index { object, key } => {
            strip_this_in_expr(object);
            strip_this_in_expr(key);
        }
        _ => {}
    }
}

// A computed key holds calls like any other expression: `items[Math.floor(x)]`
// printed as `items[Math.floor(Math, x)]`, a different index.
fn strip_this_in_key(key: &mut PropertyKey) {
    if let Some(e) = key.computed_mut() {
        strip_this_in_expr(e);
    }
}

fn strip_this_in_expr(expr: &mut Expression) {
    match expr {
        Expression::Call { callee, arguments } => {
            // First recurse into sub-expressions
            strip_this_in_expr(callee);
            for arg in arguments.iter_mut() {
                strip_this_in_expr(arg);
            }
            // Now strip `this` (arguments[0]) if appropriate.
            // In Hermes bytecode, ALL function calls pass `this` as arguments[0].
            if arguments.is_empty() {
                return;
            }
            // Builtins whose first argument is a real operand, not a receiver.
            if is_hermes_internal_concat(callee) {
                return;
            }
            // `Object.create(parent)` synthesized from the NewObjectWithParent
            // opcode carries a single genuine argument and no ABI `this`
            // receiver. A real source `Object.create(proto)` compiles to a Call
            // with two arguments (receiver + proto), so only the single-arg form
            // is the synthetic one whose argument must be preserved.
            if arguments.len() == 1 && is_object_create(callee) {
                return;
            }
            if arguments.len() == 1 && is_rest_args_slice(callee) {
                return;
            }
            // An unrecovered for-in's enumeration takes the object, no receiver.
            if matches!(callee.as_ref(), Expression::Value(Value::Binding(crate::ir::Binding::Variable(v)))
                if v == crate::transforms::UNRECOVERED_FOR_IN)
            {
                return;
            }
            // A reconstructed spread call (`f(...a)`) has a real first argument,
            // never a Hermes `this` receiver (which is a plain value).
            if matches!(arguments.first(), Some(Expression::Spread(_))) {
                return;
            }
            // A private method (`#m() {}`) is compiled to a closure called
            // with the instance as its receiver; dropped like a plain call's,
            // `this.#m()` printed as `#m()`, with no `this` inside. The
            // receiver is the object the method is read off.
            if let Expression::Value(Value::Binding(crate::ir::Binding::Variable(v))) =
                callee.as_ref()
            {
                if crate::ir::expr::display::private_field_name(callee).is_some() {
                    let name = v.clone();
                    let receiver = arguments.remove(0);
                    **callee = Expression::Member {
                        object: Box::new(receiver),
                        property: PropertyKey::Computed(Box::new(Expression::Value(
                            Value::Binding(crate::ir::Binding::Variable(name)),
                        ))),
                        optional: false,
                    };
                    return;
                }
            }
            let first = &arguments[0];
            let should_strip = if let Expression::Member {
                object, property, ..
            } = callee.as_ref()
            {
                if matches!(property, PropertyKey::Ident(p) if p == "call") {
                    // Explicit .call() from source: strip the function self-reference (first arg),
                    // keeping the user-supplied receiver as the new first arg.
                    true
                } else {
                    // Member callee (method call): strip if object matches first arg (receiver IS the object)
                    // For non-matching (e.g., globalThis.func(garbage_this, ...)), also strip.
                    let is_method_call = **object == *first;
                    if is_method_call {
                        true // Standard method call: obj.method(obj, args) -> obj.method(args)
                    } else {
                        // Member on global or unrelated receiver -- always strip (garbage this)
                        true
                    }
                }
            } else {
                // Variable callee or trivial this (undefined/global) -- always strip
                true
            };
            if should_strip {
                arguments.remove(0);
            }
        }
        Expression::Binary { left, right, .. } => {
            strip_this_in_expr(left);
            strip_this_in_expr(right);
        }
        Expression::Unary { operand, .. } => strip_this_in_expr(operand),
        Expression::New { callee, arguments } => {
            strip_this_in_expr(callee);
            for a in arguments.iter_mut() {
                strip_this_in_expr(a);
            }
        }
        Expression::Member {
            object, property, ..
        } => {
            strip_this_in_expr(object);
            strip_this_in_key(property);
        }
        Expression::Conditional {
            condition,
            then_expr,
            else_expr,
        } => {
            strip_this_in_expr(condition);
            strip_this_in_expr(then_expr);
            strip_this_in_expr(else_expr);
        }
        Expression::Array { elements } => {
            for e in elements.iter_mut().flatten() {
                strip_this_in_expr(e);
            }
        }
        Expression::Object { properties } => {
            for p in properties.iter_mut() {
                strip_this_in_key(&mut p.key);
                strip_this_in_expr(&mut p.value);
            }
        }
        Expression::Assignment { target, value } => {
            crate::ir::for_each_target_expression_mut(target, &mut strip_this_in_expr);
            strip_this_in_expr(value);
        }
        Expression::Spread(inner) => strip_this_in_expr(inner),
        Expression::TemplateLiteral { expressions, .. } => {
            for e in expressions.iter_mut() {
                strip_this_in_expr(e);
            }
        }
        Expression::Yield { value, .. } => strip_this_in_expr(value),
        Expression::Await(inner) => strip_this_in_expr(inner),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::Binding;

    fn var(n: &str) -> Expression {
        Expression::Value(Value::Binding(Binding::Variable(n.into())))
    }

    fn assign(n: &str, value: Expression) -> Statement {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(n.into())),
            value,
        }
    }

    fn call(callee: Expression, arguments: Vec<Expression>) -> Statement {
        Statement::Expr(Expression::Call {
            callee: Box::new(callee),
            arguments,
        })
    }

    // (callee, arguments) of the call statement `s`. `Display` reads the first
    // argument as the receiver still, so the stripped shape is checked as is.
    fn parts(s: &Statement) -> (Expression, Vec<Expression>) {
        match s {
            Statement::Expr(Expression::Call { callee, arguments }) => {
                (callee.as_ref().clone(), arguments.clone())
            }
            _ => panic!("not a call: {s}"),
        }
    }

    fn member(object: Expression, name: &str) -> Expression {
        Expression::member(object, name)
    }

    // `out` holds `globalThis.out` from either of two arms: the call keeps the
    // receiver it passes, `out` itself and not the global read again.
    #[test]
    fn a_receiver_read_the_same_way_twice_is_kept_as_held() {
        let read = || member(Expression::Value(Value::Global), "out");
        let mut stmts = vec![
            assign("out", read()),
            assign("push", member(read(), "push")),
            assign("out", read()),
            call(var("push"), vec![var("out"), var("x")]),
        ];
        strip_hermes_this(&mut stmts);
        let (callee, args) = parts(&stmts[3]);
        assert_eq!(callee, member(var("push"), "call"));
        assert_eq!(args, vec![var("out"), var("x")]);
    }

    // `items[Math.floor(x)]` and `{ [Math.floor(x)]: 1 }`: a call in a computed
    // key passes its receiver first too.
    #[test]
    fn a_call_in_a_computed_key_loses_its_receiver() {
        let floor = |arguments| Expression::Call {
            callee: Box::new(member(var("Math"), "floor")),
            arguments,
        };
        let shapes = |key: Expression| {
            let key = PropertyKey::Computed(Box::new(key));
            vec![
                Statement::Expr(Expression::Member {
                    object: Box::new(var("items")),
                    property: key.clone(),
                    optional: false,
                }),
                Statement::Expr(Expression::Object {
                    properties: vec![crate::ir::ObjectProperty {
                        key,
                        value: var("y"),
                    }],
                }),
            ]
        };
        let mut stmts = shapes(floor(vec![var("Math"), var("x")]));
        strip_hermes_this(&mut stmts);
        assert_eq!(stmts, shapes(floor(vec![var("x")])));
    }

    // `method = getMethod(undefined, iter, "return")` is called on `iter`.
    #[test]
    fn a_method_from_get_method_keeps_its_receiver() {
        let get = Expression::Call {
            callee: Box::new(member(var("HermesBuiltin"), "getMethod")),
            arguments: vec![
                Expression::Value(Value::Constant(crate::ir::Constant::Undefined)),
                var("iter"),
                Expression::Value(Value::Constant(crate::ir::Constant::String(
                    "return".into(),
                ))),
            ],
        };
        let mut stmts = vec![assign("m", get), call(var("m"), vec![var("iter")])];
        strip_hermes_this(&mut stmts);
        let (callee, args) = parts(&stmts[1]);
        assert_eq!(callee, member(var("m"), "call"));
        assert_eq!(args, vec![var("iter")]);
    }

    // `tmp = #retryer; self[tmp]; m = closure_1_15; m(self, a)`
    #[test]
    fn a_private_name_held_by_a_local_goes_to_its_uses() {
        let read = |k: Expression| Expression::Member {
            object: Box::new(var("self")),
            property: PropertyKey::Computed(Box::new(k)),
            optional: false,
        };
        let mut stmts = vec![
            assign("tmp", var("#retryer")),
            assign("a", read(var("tmp"))),
            assign("m", var("closure_1_15")),
            call(var("m"), vec![var("self"), var("a")]),
        ];
        put_private_names_back(&mut stmts, &|v| v.name == "closure_1_15");
        assert_eq!(stmts[1], assign("a", read(var("#retryer"))));
        assert_eq!(parts(&stmts[3]).0, var("closure_1_15"));

        // Loaded in two arms, it is one name; given two, neither.
        let arms = |second: &str| {
            let mut stmts = vec![
                Statement::If {
                    condition: var("c"),
                    then_body: vec![assign("tmp", var("#retryer"))],
                    else_body: vec![assign("tmp", var(second))],
                },
                assign("a", read(var("tmp"))),
            ];
            put_private_names_back(&mut stmts, &|_| false);
            stmts.pop()
        };
        assert_eq!(arms("#retryer"), Some(assign("a", read(var("#retryer")))));
        assert_eq!(arms("#other"), Some(assign("a", read(var("tmp")))));
    }

    // `#updateTimers(self, a)`: a private method's closure, called with the
    // instance as receiver, is `self.#updateTimers(a)`.
    #[test]
    fn a_private_method_keeps_its_receiver() {
        let mut stmts = vec![call(var("#updateTimers"), vec![var("self"), var("a")])];
        strip_hermes_this(&mut stmts);
        let (callee, args) = parts(&stmts[0]);
        assert_eq!(
            callee,
            Expression::Member {
                object: Box::new(var("self")),
                property: PropertyKey::Computed(Box::new(var("#updateTimers"))),
                optional: false,
            }
        );
        assert_eq!(args, vec![var("a")]);
    }

    #[test]
    fn a_method_read_apart_from_its_call_keeps_its_receiver() {
        let mut body = vec![
            assign("push", Expression::member(var("items"), "push")),
            call(var("push"), vec![var("items"), var("x")]),
        ];
        strip_hermes_this(&mut body);
        let (callee, args) = parts(&body[1]);
        assert_eq!(callee, Expression::member(var("push"), "call"));
        assert_eq!(args, vec![var("items"), var("x")]);
    }

    #[test]
    fn a_receiver_copied_from_the_object_is_kept() {
        let mut body = vec![
            assign("tmp", var("items")),
            assign("forEach", Expression::member(var("items"), "forEach")),
            call(var("forEach"), vec![var("tmp"), var("cb")]),
        ];
        strip_hermes_this(&mut body);
        let (callee, args) = parts(&body[2]);
        assert_eq!(callee, Expression::member(var("forEach"), "call"));
        assert_eq!(args, vec![var("tmp"), var("cb")]);
    }

    // `f = HermesInternal.concat; if (b) t = f("Unfollow ", n); else t = f("Follow ", n)`.
    #[test]
    fn a_shared_concat_keeps_its_first_part() {
        let internal = Expression::member(Expression::Value(Value::Global), "HermesInternal");
        let text = |s: &str| Expression::constant(crate::ir::Constant::String(s.into()));
        for object in [internal.clone(), var("h")] {
            let mut stmts = vec![
                assign("h", internal.clone()),
                assign("f", Expression::member(object, "concat")),
                call(var("f"), vec![text("Unfollow "), var("n")]),
                call(var("f"), vec![text("Follow "), var("n")]),
            ];
            strip_hermes_this(&mut stmts);
            let (callee, arguments) = parts(&stmts[2]);
            assert_eq!(callee, Expression::member(var("f"), "call"));
            assert_eq!(arguments, [text("Unfollow "), var("n")]);
            assert_eq!(parts(&stmts[3]).1, [text("Follow "), var("n")]);
        }
    }

    #[test]
    fn a_plain_call_still_loses_its_undefined_receiver() {
        let undef = Expression::Value(Value::Constant(crate::ir::Constant::Undefined));
        let mut body = vec![
            assign("f", Expression::member(var("lib"), "f")),
            call(var("f"), vec![undef, var("x")]),
            call(var("g"), vec![var("items"), var("x")]),
        ];
        strip_hermes_this(&mut body);
        assert_eq!(parts(&body[1]), (var("f"), vec![var("x")]));
        assert_eq!(parts(&body[2]), (var("g"), vec![var("x")]));
    }
}
