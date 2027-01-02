// The Hermes builtins left in the output, written as the JavaScript they stand for.
//
// `CallBuiltin` calls a function of the VM's own (lib/VM/JSLib/HermesBuiltin.cpp),
// which no other engine has: printed as `HermesBuiltin.x(...)`, each one is a
// ReferenceError outside Hermes. The register-level passes rebuild most of them
// into syntax (spread, rest, `super`, generators); these are the ones they leave,
// in a nested block or folded into an expression by inlining. Each is written
// from its definition in HermesBuiltin.cpp:
//
//   copyRestArgs(from)                 the arguments from `from` on, as an array:
//                                      `[...arguments]`, `[...arguments].slice(from)`
//   arraySpread(target, source, next)  copy the iterable into target from `next`,
//                                      return the next free index: `target.push(...source)`
//                                      (exact while `next` is target's length: not
//                                      after a hole, `[, ...a]`)
//   apply(fn, args, this?)             `fn.apply(this, args)`; with no `this`, `new fn(...args)`
//   applyWithNewTarget(fn, args, this, newTarget)
//                                      a construct call: `Reflect.construct(fn, args, newTarget)`
//   getTemplateObject(id, dup, raw..., cooked...)
//                                      a template literal's strings object; inside its
//                                      tag's call, the tagged template itself
//   ensureObject(value, message)       `if (Object(value) !== value) throw new TypeError(message)`
//   getMethod(object, key)             `object[key]`, with null read as undefined (spec GetMethod)
//
// Runs after W12 (`strip_hermes_this`), when a builtin's arguments are its real
// ones, and after W13's inlining, which puts a template object inside its call.
// Not the generator machines' builtins (`createGenerator`, `spawnAsync`,
// `throwTypeError`, `generatorSetDelegated`): those belong to the raw machines.

use std::collections::{HashMap, HashSet};

use crate::ir::{
    AssignTarget, BinaryOp, Binding, Constant, Expression, MutVisitor, ObjectProperty, PropertyKey,
    Statement, Value, TAGGED_TEMPLATE,
};

pub fn lower_hermes_builtins(stmts: &mut Vec<Statement>) {
    let (names, reads) = names_and_reads(stmts);
    Lower { names, reads }.visit_statement_list(stmts);
    lower_concat_locals(stmts);
}

// Every variable name the function's statements use, and how many times each
// binding (`binding_key`) is read.
fn names_and_reads(stmts: &[Statement]) -> (HashSet<String>, HashMap<String, usize>) {
    #[derive(Default)]
    struct N {
        names: HashSet<String>,
        reads: HashMap<String, usize>,
    }
    impl<'a> crate::ir::Visitor<'a> for N {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(b)) = e {
                if let Binding::Variable(v) = b {
                    self.names.insert(v.as_str().to_string());
                }
                *self.reads.entry(binding_key(b)).or_default() += 1;
            }
            self.walk_expression(e);
        }
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                self.names.insert(v.as_str().to_string());
            }
            self.walk_assign_target(t);
        }
    }
    let mut n = N::default();
    for s in stmts {
        crate::ir::Visitor::visit_statement(&mut n, s);
    }
    (n.names, n.reads)
}

// `HermesInternal.concat` is `String.prototype.concat`: hermesc compiles a
// template literal to a call of it with the first part as `this`
// (ESTreeIRGen genTemplateLiteral). Where one function builds several, the
// compiler loads it once, `const concat = HermesInternal.concat`, and calls the
// local, `concat(E, "_", a, s)`, the parts in order. Codegen writes only the
// direct call as a template; through the local, it was a call of a global no
// engine but Hermes has. Each call is the template literal (each part
// converted to a string, as `concat` does; a `+` chain would add two numbers),
// and the locals go once nothing reads them.
fn lower_concat_locals(stmts: &mut Vec<Statement>) {
    let mut defs: Vec<(String, Expression)> = Vec::new();
    collect_definitions(stmts, &mut defs);
    let is_internal = |e: &Expression, aliases: &HashSet<String>| match e {
        Expression::Value(Value::Binding(b)) => {
            matches!(b, Binding::Variable(v) if v.as_str() == "HermesInternal")
                || aliases.contains(&binding_key(b))
        }
        Expression::Member {
            object,
            property: PropertyKey::Ident(p),
            ..
        } => p == "HermesInternal" && matches!(object.as_ref(), Expression::Value(Value::Global)),
        _ => false,
    };
    // A local is one only if every definition of it is the same.
    let only = |pred: &dyn Fn(&Expression) -> bool| -> HashSet<String> {
        let mut ok: HashSet<String> = HashSet::new();
        let mut bad: HashSet<String> = HashSet::new();
        for (k, value) in &defs {
            if pred(value) {
                ok.insert(k.clone());
            } else {
                bad.insert(k.clone());
            }
        }
        ok.retain(|k| !bad.contains(k));
        ok
    };
    let none = HashSet::new();
    let aliases = only(&|e| is_internal(e, &none));
    let concat = only(&|e| {
        matches!(e, Expression::Member { object, property: PropertyKey::Ident(p), .. }
            if p == "concat" && is_internal(object, &aliases))
    });
    // `concat` as a callee: the local, or `HermesInternal.concat` itself
    // (through an alias too); either may be called with `.call(first, …)`.
    struct Calls<'a> {
        concat: &'a HashSet<String>,
        aliases: &'a HashSet<String>,
    }
    impl Calls<'_> {
        fn is_internal(&self, e: &Expression) -> bool {
            match e {
                Expression::Value(Value::Binding(b)) => {
                    matches!(b, Binding::Variable(v) if v.as_str() == "HermesInternal")
                        || self.aliases.contains(&binding_key(b))
                }
                Expression::Member {
                    object,
                    property: PropertyKey::Ident(p),
                    ..
                } => {
                    p == "HermesInternal"
                        && matches!(object.as_ref(), Expression::Value(Value::Global))
                }
                _ => false,
            }
        }
        fn is_concat(&self, e: &Expression) -> bool {
            match e {
                Expression::Value(Value::Binding(b)) => self.concat.contains(&binding_key(b)),
                Expression::Member {
                    object,
                    property: PropertyKey::Ident(p),
                    ..
                } => p == "concat" && self.is_internal(object),
                _ => false,
            }
        }
    }
    impl MutVisitor for Calls<'_> {
        fn visit_expression(&mut self, e: &mut Expression) {
            self.walk_expression(e);
            if let Expression::Call { callee, arguments } = e {
                let direct = self.is_concat(callee);
                let through_call = matches!(callee.as_ref(), Expression::Member {
                    object, property: PropertyKey::Ident(p), ..
                } if p == "call" && self.is_concat(object));
                // `.call(first, …)`: `first` is `this`, the template's first part.
                if (direct || through_call) && !arguments.is_empty() {
                    *e = template(std::mem::take(arguments));
                }
            }
        }
    }
    Calls {
        concat: &concat,
        aliases: &aliases,
    }
    .visit_statement_list(stmts);
    let mut dead: HashSet<String> = concat;
    dead.extend(aliases);
    // An alias goes after the locals reading it: twice, the second time with
    // the locals gone.
    for _ in 0..2 {
        let read = reads(stmts);
        let gone: HashSet<String> = dead
            .iter()
            .filter(|k| !read.contains(*k))
            .cloned()
            .collect();
        remove_definitions(stmts, &gone);
    }
}

fn binding_key(b: &Binding) -> String {
    match b {
        Binding::Register(r) => format!("R{r}"),
        Binding::Variable(v) if v.slot.is_none() => format!("V{}", v.as_str()),
        // A slot is shared with closures: never one of these locals.
        Binding::Variable(v) => format!("S{}", v.as_str()),
        Binding::ClosureVar { level, slot, .. } => format!("C{level}_{slot}"),
    }
}

fn definition(s: &Statement) -> Option<(String, &Expression)> {
    match s {
        Statement::Let { name, value, .. } if name.slot.is_none() => {
            Some((format!("V{}", name.as_str()), value))
        }
        Statement::Assign {
            target: AssignTarget::Binding(b),
            value,
        } => Some((binding_key(b), value)),
        _ => None,
    }
}

fn collect_definitions(stmts: &[Statement], out: &mut Vec<(String, Expression)>) {
    for s in stmts {
        if let Some((k, v)) = definition(s) {
            if !k.starts_with('S') && !k.starts_with('C') {
                out.push((k, v.clone()));
            }
        }
        crate::ir::for_each_nested_body(s, &mut |b| collect_definitions(b, out));
    }
}

fn remove_definitions(stmts: &mut Vec<Statement>, keys: &HashSet<String>) {
    stmts.retain(|s| !definition(s).is_some_and(|(k, _)| keys.contains(&k)));
    for s in stmts.iter_mut() {
        crate::ir::map_nested_bodies_mut(s, |mut b| {
            remove_definitions(&mut b, keys);
            b
        });
    }
}

fn reads(stmts: &[Statement]) -> HashSet<String> {
    struct R(HashSet<String>);
    impl<'a> crate::ir::Visitor<'a> for R {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(b)) = e {
                self.0.insert(binding_key(b));
            }
            self.walk_expression(e);
        }
    }
    let mut r = R(HashSet::new());
    for s in stmts {
        crate::ir::Visitor::visit_statement(&mut r, s);
    }
    r.0
}

// The parts as a template literal: strings in the text, the rest substituted.
fn template(parts: Vec<Expression>) -> Expression {
    let mut quasis = vec![String::new()];
    let mut expressions = Vec::new();
    for part in parts {
        match part {
            Expression::Value(Value::Constant(Constant::String(s))) => {
                quasis.last_mut().expect("one quasi at least").push_str(&s);
            }
            other => {
                expressions.push(other);
                quasis.push(String::new());
            }
        }
    }
    Expression::TemplateLiteral {
        quasis,
        expressions,
    }
}

struct Lower {
    // The function's variable names, for the ones an object rest adds
    // (`object_rest`), and how often each binding is read.
    names: HashSet<String>,
    reads: HashMap<String, usize>,
}

impl MutVisitor for Lower {
    fn visit_statement_list(&mut self, stmts: &mut Vec<Statement>) {
        for stmt in stmts.iter_mut() {
            if let Some(check) = ensure_object(stmt) {
                *stmt = check;
            }
        }
        let mut i = 0;
        while i < stmts.len() {
            if let Some((first, rest)) = object_rest(stmts, i, &self.reads, &mut self.names) {
                stmts.splice(first..=i, [rest]);
                i = first;
            }
            i += 1;
        }
        self.walk_statement_list(stmts);
    }

    fn visit_expression(&mut self, e: &mut Expression) {
        // The tag first, while its template object is still the builtin call:
        // walked first, that call became the stand-alone strings object.
        if let Some(tagged) = tagged_template(e) {
            *e = tagged;
        }
        self.walk_expression(e);
        if let Some(lowered) = lower(e) {
            *e = lowered;
        }
    }
}

// The builtin's name and arguments, for a call of `HermesBuiltin.<name>`.
// `copyDataProperties(target, source, excluded)`, an object rest: only as a
// statement of its own can it be written as the pattern it is (`object_rest`),
// so the inliners leave it one. Before W12 the call's `this` comes first.
pub(super) fn is_object_rest(e: &Expression) -> bool {
    matches!(
        builtin(e),
        Some(("copyDataProperties", [_, _, _] | [_, _, _, _]))
    )
}

fn builtin(e: &Expression) -> Option<(&str, &[Expression])> {
    let Expression::Call { callee, arguments } = e else {
        return None;
    };
    let Expression::Member {
        object,
        property: PropertyKey::Ident(name),
        ..
    } = callee.as_ref()
    else {
        return None;
    };
    let is_builtin_object = match object.as_ref() {
        Expression::Value(Value::Binding(Binding::Variable(v))) => v.as_str() == "HermesBuiltin",
        Expression::Member {
            object,
            property: PropertyKey::Ident(p),
            ..
        } => p == "HermesBuiltin" && matches!(object.as_ref(), Expression::Value(Value::Global)),
        _ => false,
    };
    is_builtin_object.then_some((name.as_str(), arguments.as_slice()))
}

#[cfg(test)]
fn var(name: &str) -> Expression {
    Expression::Value(Value::Binding(Binding::Variable(name.into())))
}

fn global(name: &str) -> Expression {
    Expression::member(Expression::Value(Value::Global), name)
}

fn call(callee: Expression, arguments: Vec<Expression>) -> Expression {
    Expression::Call {
        callee: Box::new(callee),
        arguments,
    }
}

fn undefined() -> Expression {
    Expression::Value(Value::Constant(Constant::Undefined))
}

fn spread(e: Expression) -> Expression {
    Expression::Spread(Box::new(e))
}

// A tag called with a template object first: the tagged template.
fn tagged_template(e: &Expression) -> Option<Expression> {
    if let Expression::Call { callee, arguments } = e {
        if let Some(raw) = arguments.first().and_then(template_raw) {
            let mut args = vec![Expression::Unknown {
                opcode: TAGGED_TEMPLATE.into(),
                operands: raw,
            }];
            // A template of n strings has n - 1 substitutions; pad if fewer
            // values were passed (`tag(strings)` called by hand).
            let wanted = match &args[0] {
                Expression::Unknown { operands, .. } => operands.len().saturating_sub(1),
                _ => 0,
            };
            let mut subs: Vec<Expression> = arguments[1..].to_vec();
            if subs.len() > wanted {
                return None;
            }
            subs.resize(wanted, undefined());
            args.extend(subs);
            return Some(call((**callee).clone(), args));
        }
    }
    None
}

fn lower(e: &Expression) -> Option<Expression> {
    let (name, args) = builtin(e)?;
    match (name, args) {
        ("copyRestArgs", [from]) => {
            // `Value::Arguments`: the renderer then prints no arrow, which has
            // no `arguments` of its own (`(...z) => z.join()`).
            let all = Expression::Array {
                elements: vec![Some(spread(Expression::Value(Value::Arguments)))],
            };
            let is_zero = matches!(
                from,
                Expression::Value(Value::Constant(Constant::Integer(0)))
            );
            Some(if is_zero {
                all
            } else {
                call(Expression::member(all, "slice"), vec![from.clone()])
            })
        }
        // An object rest `object_rest` could not write as its pattern (one
        // inside a larger expression, or with keys it cannot spell): the
        // printing it had before, `Object.assign`, which copies the excluded
        // keys in too. Inexact, but no new name: the builtin is not a global.
        ("copyDataProperties", [into, source, excluded]) => Some(call(
            Expression::member(global("Object"), "assign"),
            vec![into.clone(), source.clone(), excluded.clone()],
        )),
        ("arraySpread", [target, source, next]) => {
            // The position may be the spread before it, `push(...a)` by now
            // (inner calls are lowered first): `t.push(...a, ...b)`.
            let mut sources = match next {
                Expression::Call { callee, arguments }
                    if **callee == Expression::member(target.clone(), "push") =>
                {
                    arguments.clone()
                }
                _ => Vec::new(),
            };
            sources.push(spread(source.clone()));
            Some(call(Expression::member(target.clone(), "push"), sources))
        }
        ("apply", [f, list, this]) => Some(call(
            Expression::member(f.clone(), "apply"),
            vec![this.clone(), list.clone()],
        )),
        ("apply", [f, list]) => Some(Expression::New {
            callee: Box::new(f.clone()),
            arguments: vec![spread(list.clone())],
        }),
        ("applyWithNewTarget", [f, list, _this, new_target]) => Some(call(
            Expression::member(global("Reflect"), "construct"),
            vec![f.clone(), list.clone(), new_target.clone()],
        )),
        ("getMethod", [object, key]) => Some(Expression::binary(
            BinaryOp::NullishCoalesce,
            member(object.clone(), key),
            undefined(),
        )),
        ("getTemplateObject", _) => strings_object(args),
        _ => None,
    }
}

// `object[key]`, as `object.key` for a key that is a name.
fn member(object: Expression, key: &Expression) -> Expression {
    if let Expression::Value(Value::Constant(Constant::String(k))) = key {
        if is_identifier(k) {
            return Expression::member(object, k);
        }
    }
    Expression::Member {
        object: Box::new(object),
        property: PropertyKey::Computed(Box::new(key.clone())),
        optional: false,
    }
}

fn is_identifier(s: &str) -> bool {
    let mut chars = s.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_' || c == '$')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
}

// The arguments of `getTemplateObject(id, dup, raw..., cooked...)`: (raw, cooked).
// With `dup` the cooked strings are the raw ones and are not passed.
fn template_strings(args: &[Expression]) -> Option<(Vec<String>, Vec<Expression>)> {
    let [_id, Expression::Value(Value::Constant(Constant::Bool(dup))), strings @ ..] = args else {
        return None;
    };
    let text = |e: &Expression| match e {
        Expression::Value(Value::Constant(Constant::String(s))) => Some(s.clone()),
        _ => None,
    };
    if *dup {
        let raw: Option<Vec<String>> = strings.iter().map(text).collect();
        let raw = raw?;
        let cooked = strings.to_vec();
        return (!raw.is_empty()).then_some((raw, cooked));
    }
    if strings.is_empty() || strings.len() % 2 != 0 {
        return None;
    }
    let (raw, cooked) = strings.split_at(strings.len() / 2);
    let raw: Option<Vec<String>> = raw.iter().map(text).collect();
    Some((raw?, cooked.to_vec()))
}

fn template_raw(e: &Expression) -> Option<Vec<String>> {
    let (name, args) = builtin(e)?;
    if name != "getTemplateObject" {
        return None;
    }
    let (raw, _) = template_strings(args)?;
    // A raw string holding a backtick or `${` cannot come from a template literal.
    raw.iter()
        .all(|r| !has_unescaped(r, "`") && !has_unescaped(r, "${"))
        .then_some(raw)
}

// `needle` at a position not preceded by an odd run of backslashes.
fn has_unescaped(s: &str, needle: &str) -> bool {
    s.match_indices(needle).any(|(i, _)| {
        let slashes = s[..i].chars().rev().take_while(|&c| c == '\\').count();
        slashes % 2 == 0
    })
}

// A template object on its own. `Object(o)` is `o` for an object, so `Object`
// as the tag hands back the template's own strings object: frozen, its `raw`
// frozen and not enumerable, and one object per call site, as the VM keeps it
// (`` Object`q` ``). Only a raw string no template literal can hold falls back
// to building one, which is new on every run:
// `Object.freeze(Object.defineProperty([cooked...], "raw", { value: Object.freeze([raw...]) }))`.
fn strings_object(args: &[Expression]) -> Option<Expression> {
    let (raw, cooked) = template_strings(args)?;
    if raw
        .iter()
        .all(|r| !has_unescaped(r, "`") && !has_unescaped(r, "${"))
    {
        let mut arguments = vec![undefined(); raw.len()];
        arguments[0] = Expression::Unknown {
            opcode: TAGGED_TEMPLATE.into(),
            operands: raw,
        };
        return Some(call(global("Object"), arguments));
    }
    let array = |items: Vec<Expression>| Expression::Array {
        elements: items.into_iter().map(Some).collect(),
    };
    let freeze = |e: Expression| call(Expression::member(global("Object"), "freeze"), vec![e]);
    let raw = array(
        raw.into_iter()
            .map(|r| Expression::Value(Value::Constant(Constant::String(r))))
            .collect(),
    );
    let descriptor = Expression::Object {
        properties: vec![ObjectProperty {
            key: PropertyKey::Ident("value".into()),
            value: freeze(raw),
        }],
    };
    let with_raw = call(
        Expression::member(global("Object"), "defineProperty"),
        vec![
            array(cooked),
            Expression::Value(Value::Constant(Constant::String("raw".into()))),
            descriptor,
        ],
    );
    Some(freeze(with_raw))
}

// `x = copyDataProperties({}, source, { a: 0, "b-c": 0, __proto__: null })` is
// the rest of an object pattern, `const { a, "b-c": bc, ...x } = source`
// (hermesc genObjectPattern: the excluded object holds the keys the pattern
// names, with a null prototype; HBC < 97 builds it in statements,
// `e = Object.create(null); e.a = 0;`, just before the call, and those go with
// it). Written as that pattern, each named key going to a variable of its own
// that nothing reads: the copy skips those keys without reading them, as the
// builtin does. As `Object.assign` it copied the excluded keys in (`a: 0`).
// Only for keys spelled out (a computed key evaluated a second time could
// differ), a fresh target object, and a plain target the pattern can write.
// Returns the index of the first statement replaced, and the pattern.
fn object_rest(
    stmts: &[Statement],
    at: usize,
    reads: &HashMap<String, usize>,
    names: &mut HashSet<String>,
) -> Option<(usize, Statement)> {
    let Statement::Assign { target, value } = &stmts[at] else {
        return None;
    };
    if !matches!(
        target,
        AssignTarget::Binding(_) | AssignTarget::Member { .. }
    ) {
        return None;
    }
    let ("copyDataProperties", [into, source, excluded]) = builtin(value)? else {
        return None;
    };
    let Expression::Object { properties: fresh } = into else {
        return None;
    };
    if !fresh.is_empty() {
        return None;
    }
    let null = |e: &Expression| matches!(e, Expression::Value(Value::Constant(Constant::Null)));
    let key_name = |key: &PropertyKey| match key {
        PropertyKey::Ident(k) | PropertyKey::String(k) => Some(k.clone()),
        PropertyKey::Index(i) => Some(i.to_string()),
        PropertyKey::Computed(c) => match c.as_ref() {
            Expression::Value(Value::Constant(Constant::String(k))) => Some(k.clone()),
            _ => None,
        },
    };
    let mut keys: Vec<String> = Vec::new();
    let mut first = at;
    match excluded {
        Expression::Object { properties } => {
            for ObjectProperty { key, value } in properties {
                let name = key_name(key)?;
                // The null prototype, not a key.
                if name == crate::ir::PROTO_KEY && null(value) {
                    continue;
                }
                keys.push(name);
            }
        }
        // Built in statements: `e = Object.create(null)`, then `e.k = 0` each.
        Expression::Value(Value::Binding(b)) => {
            let k = binding_key(b);
            let is_e = |e: &Expression| matches!(e, Expression::Value(Value::Binding(x)) if binding_key(x) == k);
            let mut j = at;
            loop {
                j = j.checked_sub(1)?;
                match &stmts[j] {
                    Statement::Assign {
                        target:
                            AssignTarget::Member {
                                object, property, ..
                            },
                        value: Expression::Value(Value::Constant(_)),
                    } if is_e(object) => keys.push(property.clone()),
                    Statement::Assign {
                        target: AssignTarget::Index { object, key },
                        value: Expression::Value(Value::Constant(_)),
                    } if is_e(object) => match key {
                        Expression::Value(Value::Constant(Constant::String(s))) => {
                            keys.push(s.clone())
                        }
                        Expression::Value(Value::Constant(Constant::Integer(i))) => {
                            keys.push(i.to_string())
                        }
                        _ => return None,
                    },
                    Statement::Assign {
                        target: AssignTarget::Binding(x),
                        value: Expression::Call { callee, arguments },
                    } if binding_key(x) == k
                        && is_object_create(callee)
                        && matches!(arguments.as_slice(), [n] if null(n)) =>
                    {
                        break;
                    }
                    _ => return None,
                }
            }
            // Read only by its own stores and the call.
            if reads.get(&k).copied() != Some(at - j) {
                return None;
            }
            keys.reverse();
            first = j;
        }
        _ => return None,
    }
    let mut seen = HashSet::new();
    keys.retain(|k| seen.insert(k.clone()));
    let properties = keys
        .into_iter()
        .map(|key| {
            let name = fresh_name(&key, names);
            (
                key,
                AssignTarget::Binding(Binding::Variable(name.as_str().into())),
                None,
            )
        })
        .collect();
    Some((
        first,
        Statement::Assign {
            target: AssignTarget::DestructuringObjectRest {
                properties,
                rest: Box::new(target.clone()),
            },
            value: source.clone(),
        },
    ))
}

fn is_object_create(callee: &Expression) -> bool {
    let Expression::Member {
        object,
        property: PropertyKey::Ident(p),
        ..
    } = callee
    else {
        return false;
    };
    p == "create"
        && match object.as_ref() {
            Expression::Value(Value::Binding(Binding::Variable(v))) => v.as_str() == "Object",
            Expression::Member {
                object,
                property: PropertyKey::Ident(o),
                ..
            } => o == "Object" && matches!(object.as_ref(), Expression::Value(Value::Global)),
            _ => false,
        }
}

// A name for the variable an object rest's excluded key goes to: `_omitted_key`
// for a key that is a name, `_omitted` otherwise, numbered past the function's
// names. Not `_key`: Babel's own `_ref` and `_id` live in outer functions, and
// one declared here would hide them from the closures this function creates.
fn fresh_name(key: &str, names: &mut HashSet<String>) -> String {
    let base = if is_identifier(key) {
        format!("_omitted_{key}")
    } else {
        "_omitted".to_string()
    };
    let mut name = base.clone();
    let mut n = 2;
    while names.contains(&name) {
        name = format!("{base}{n}");
        n += 1;
    }
    names.insert(name.clone());
    name
}

// `ensureObject(v, message);` as a statement, `v` a plain value (read twice).
fn ensure_object(stmt: &Statement) -> Option<Statement> {
    let call_expr = match stmt {
        Statement::Expr(e) => e,
        Statement::Assign {
            target: AssignTarget::Binding(_),
            value,
        } => value,
        _ => return None,
    };
    let ("ensureObject", [value, message]) = builtin(call_expr)? else {
        return None;
    };
    if !matches!(value, Expression::Value(_)) {
        return None;
    }
    let boxed = call(global("Object"), vec![value.clone()]);
    Some(Statement::If {
        condition: Expression::binary(BinaryOp::StrictNeq, boxed, value.clone()),
        then_body: vec![Statement::Throw(Expression::New {
            callee: Box::new(global("TypeError")),
            arguments: vec![message.clone()],
        })],
        else_body: vec![],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hb(name: &str, arguments: Vec<Expression>) -> Expression {
        call(Expression::member(global("HermesBuiltin"), name), arguments)
    }

    fn string(s: &str) -> Expression {
        Expression::Value(Value::Constant(Constant::String(s.into())))
    }

    fn int(i: i32) -> Expression {
        Expression::Value(Value::Constant(Constant::Integer(i)))
    }

    // Printed by codegen: the IR's own Display shows a call in its Hermes form.
    fn render(stmts: &[Statement]) -> String {
        use crate::transforms::codegen::{Codegen, CodegenOptions};
        Codegen::new(CodegenOptions::new())
            .generate_statements(stmts)
            .trim()
            .to_string()
    }

    fn lowered(e: Expression) -> String {
        let mut stmts = vec![Statement::Expr(e)];
        lower_hermes_builtins(&mut stmts);
        render(&stmts)
    }

    #[test]
    fn rest_arguments() {
        assert_eq!(lowered(hb("copyRestArgs", vec![int(0)])), "[...arguments];");
        assert_eq!(
            lowered(hb("copyRestArgs", vec![int(2)])),
            "[...arguments].slice(2);"
        );
    }

    fn assign(name: &str, value: Expression) -> Statement {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(name.into())),
            value,
        }
    }

    fn object(props: &[(&str, Expression)]) -> Expression {
        Expression::Object {
            properties: props
                .iter()
                .map(|(k, v)| ObjectProperty {
                    key: PropertyKey::Ident((*k).into()),
                    value: v.clone(),
                })
                .collect(),
        }
    }

    // `const { a, ...rest } = o`: the excluded keys stay out, unread.
    #[test]
    fn an_object_rest_is_its_pattern() {
        let null = Expression::Value(Value::Constant(Constant::Null));
        let excluded = object(&[("a", int(0)), ("b-c", int(0)), ("__proto__", null)]);
        let mut stmts = vec![assign(
            "rest",
            hb("copyDataProperties", vec![object(&[]), var("o"), excluded]),
        )];
        lower_hermes_builtins(&mut stmts);
        assert_eq!(
            render(&stmts),
            "({ a: _omitted_a, \"b-c\": _omitted, ...rest } = o);"
        );
    }

    // HBC < 97 builds the excluded object in statements, which go with it.
    #[test]
    fn an_object_rest_built_in_statements() {
        let create = call(
            Expression::member(var("Object"), "create"),
            vec![Expression::Value(Value::Constant(Constant::Null))],
        );
        let mut stmts = vec![
            assign("e", create),
            Statement::Assign {
                target: AssignTarget::Member {
                    object: var("e"),
                    property: "a".into(),
                    own: false,
                },
                value: int(0),
            },
            assign(
                "rest",
                hb("copyDataProperties", vec![object(&[]), var("o"), var("e")]),
            ),
        ];
        lower_hermes_builtins(&mut stmts);
        assert_eq!(render(&stmts), "({ a: _omitted_a, ...rest } = o);");
    }

    #[test]
    fn spread_into_an_array() {
        let out = lowered(hb("arraySpread", vec![var("t"), var("s"), int(0)]));
        assert_eq!(out, "t.push(...s);");
        let inner = hb("arraySpread", vec![var("t"), var("r"), int(0)]);
        let out = lowered(hb("arraySpread", vec![var("t"), var("s"), inner]));
        assert_eq!(out, "t.push(...r, ...s);");
    }

    #[test]
    fn apply_with_and_without_this() {
        let out = lowered(hb("apply", vec![var("max"), var("xs"), var("Math")]));
        assert_eq!(out, "max.apply(Math, xs);");
        let out = lowered(hb("apply", vec![var("C"), var("xs")]));
        assert_eq!(out, "new C(...xs);");
    }

    #[test]
    fn a_tag_gets_its_template() {
        let strings = hb(
            "getTemplateObject",
            vec![
                int(0),
                Expression::Value(Value::Constant(Constant::Bool(true))),
                string("a"),
                string("b"),
            ],
        );
        let mut stmts = vec![Statement::Expr(call(var("tag"), vec![strings, var("x")]))];
        lower_hermes_builtins(&mut stmts);
        let Statement::Expr(Expression::Call { arguments, .. }) = &stmts[0] else {
            panic!("{stmts:?}")
        };
        assert!(
            matches!(&arguments[0], Expression::Unknown { opcode, operands }
            if opcode == TAGGED_TEMPLATE && operands == &vec!["a".to_string(), "b".to_string()])
        );
        assert_eq!(arguments[1], var("x"));
        assert_eq!(render(&stmts), "tag`a${x}b`;");
    }

    #[test]
    fn a_lone_template_object_is_its_own_strings() {
        let strings = hb(
            "getTemplateObject",
            vec![
                int(1),
                Expression::Value(Value::Constant(Constant::Bool(true))),
                string("q"),
            ],
        );
        assert_eq!(lowered(strings), "Object`q`;");
    }

    #[test]
    fn an_object_check_throws() {
        let out = lowered(hb("ensureObject", vec![var("it"), string("not an object")]));
        assert!(out.starts_with("if (Object(it) !== it)"), "{out}");
    }

    #[test]
    fn a_method_read_maps_null_to_undefined() {
        let out = lowered(hb("getMethod", vec![var("it"), string("return")]));
        assert_eq!(out, "it.return ?? undefined;");
    }

    #[test]
    fn a_concat_local_is_a_template() {
        // `concat = HermesInternal.concat; if (c) return concat(a, "_", b);
        // return concat(b, a);`
        let concat = |args: Vec<Expression>| call(var("concat"), args);
        let mut stmts = vec![
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable("concat".into())),
                value: Expression::member(var("HermesInternal"), "concat"),
            },
            Statement::If {
                condition: var("c"),
                then_body: vec![Statement::Return(Some(concat(vec![
                    var("a"),
                    string("_"),
                    var("b"),
                ])))],
                else_body: vec![],
            },
            Statement::Return(Some(concat(vec![var("b"), var("a")]))),
        ];
        lower_hermes_builtins(&mut stmts);
        let out = render(&stmts);
        assert!(!out.contains("concat"), "{out}");
        assert!(out.contains("return `${a}_${b}`;"), "{out}");
        assert!(out.contains("return `${b}${a}`;"), "{out}");
    }

    #[test]
    fn the_machines_builtins_stay() {
        let e = hb("createGenerator", vec![var("f")]);
        assert_eq!(lowered(e.clone()), render(&[Statement::Expr(e)]));
    }
}
