use super::builder::ClassBuilder;
use super::utils::{
    extract_inheritance, extract_method_array, extract_name, get_target_name, is_create_class_call,
    is_define_property_call, is_likely_class_name, is_set_prototype_of_call,
};
use crate::ir::{
    AssignTarget, Binding, Constant, Expression, MethodKind, PropertyKey, Statement, Value,
};
use std::collections::{BTreeMap, HashSet};

mod emit;
pub(crate) use emit::is_object_create_new_target;

pub struct ClassAnalyzer<'a> {
    file: &'a crate::BytecodeFile,
    format: &'a crate::BytecodeFormat,
    options: &'a crate::DecompileOptionsV2,
    closure_ctx: Option<&'a crate::ClosureContext>,
    // Map from register/variable name to class being built
    pub(super) classes: BTreeMap<String, ClassBuilder>,
    // Track which statements have been consumed into classes
    pub(super) consumed: HashSet<usize>,
    // Statement indices consumed on behalf of each class (key = class map key).
    // The class is emitted at its earliest index, so multiple classes in one
    // function each surface at the right position (and exactly once).
    pub(super) class_indices: BTreeMap<String, Vec<usize>>,
    // Variables/registers aliasing `<Class>.prototype` (e.g. HBC >=97 emits
    // `home = Class.prototype; home["m"] = fn`). Maps alias name → class map key.
    pub(super) proto_aliases: BTreeMap<String, String>,
    // What a consumed statement holds that a class body has no place for,
    // printed after the class: the plain values of `Foo.prototype = { ... }`.
    pub(super) kept: BTreeMap<usize, Vec<Statement>>,
    // Registers holding a second function of a class's name, and the name for each.
    namesakes: BTreeMap<u32, String>,
}

// Whether a constructor refuses a call without `new`, as a class's does: Babel's
// `_classCallCheck(this, X)`, however the helper is reached. Where hermesc inlined the
// helper, the check stays in the body and the constructor a function: its subclasses had
// theirs inlined too, are not rebuilt, and run it with `Base.apply(this, arguments)`. A
// constructor without the check is a function in the source too, which others may run
// on an object of theirs (`Component.call(this, props)`); a class would throw there.
fn checks_new(name: &str, body: &[Statement]) -> bool {
    use crate::ir::Visitor;
    // `selves` are what the body copies `this` into.
    struct Find<'n> {
        name: &'n str,
        selves: Vec<Binding>,
        found: bool,
    }
    impl<'b> Visitor<'b> for Find<'_> {
        fn visit_statement(&mut self, s: &'b Statement) {
            if let Statement::Assign {
                target: AssignTarget::Binding(to),
                value: Expression::Value(Value::This),
            } = s
            {
                self.selves.push(to.clone());
            }
            self.walk_statement(s);
        }
        fn visit_expression(&mut self, e: &'b Expression) {
            if let Expression::Call { arguments, .. } = e {
                let arguments = match arguments.as_slice() {
                    [Expression::Value(Value::Constant(Constant::Undefined)), rest @ ..] => rest,
                    all => all,
                };
                if let [Expression::Value(object), Expression::Value(Value::Binding(own))] =
                    arguments
                {
                    let this = match object {
                        Value::This => true,
                        Value::Binding(b) => self.selves.contains(b),
                        _ => false,
                    };
                    self.found |=
                        this && matches!(own, Binding::Variable(v) if v.name == self.name);
                }
            }
            self.walk_expression(e);
        }
    }
    let mut find = Find {
        name,
        selves: Vec::new(),
        found: false,
    };
    body.iter().for_each(|s| find.visit_statement(s));
    find.found
}

// The functions whose `prototype` is stored to (`Sub.prototype = Object.create(...)`)
// by a statement other than those at the top of the list in `consumed`, whose object
// went into the class's own body. A class's `prototype` cannot be replaced: the store
// is lost, or throws.
fn replaced_prototypes(stmts: &[Statement], consumed: &HashSet<usize>) -> HashSet<String> {
    use crate::ir::Visitor;
    struct Find(HashSet<String>);
    impl<'b> Visitor<'b> for Find {
        fn visit_statement(&mut self, s: &'b Statement) {
            if let Statement::Assign {
                target:
                    AssignTarget::Member {
                        object, property, ..
                    },
                ..
            } = s
            {
                if property == "prototype" {
                    self.0.extend(extract_name(object));
                }
            }
            self.walk_statement(s);
        }
    }
    let mut find = Find(HashSet::new());
    for (idx, s) in stmts.iter().enumerate() {
        if !consumed.contains(&idx) {
            find.visit_statement(s);
        }
    }
    find.0
}

impl<'a> ClassAnalyzer<'a> {
    pub fn new(
        file: &'a crate::BytecodeFile,
        format: &'a crate::BytecodeFormat,
        options: &'a crate::DecompileOptionsV2,
        closure_ctx: Option<&'a crate::ClosureContext>,
    ) -> Self {
        Self {
            file,
            format,
            options,
            closure_ctx,
            classes: BTreeMap::new(),
            consumed: HashSet::new(),
            class_indices: BTreeMap::new(),
            proto_aliases: BTreeMap::new(),
            kept: BTreeMap::new(),
            namesakes: BTreeMap::new(),
        }
    }

    // Mark statement `idx` as consumed on behalf of class `class_key`.
    pub(super) fn consume(&mut self, class_key: &str, idx: usize) {
        self.consumed.insert(idx);
        self.class_indices
            .entry(class_key.to_string())
            .or_default()
            .push(idx);
    }

    pub fn analyze(&mut self, stmts: Vec<Statement>) -> Vec<Statement> {
        // Pass 1: Identify class candidates from prototype usage
        let candidates = self.find_candidates(&stmts);

        // Pass 1b: Collect `<Class>.prototype` aliases (HBC >=97 `home = C.prototype`).
        self.collect_proto_aliases(&stmts);

        // Pass 2: Scan for class patterns
        for (idx, stmt) in stmts.iter().enumerate() {
            self.analyze_statement(stmt, idx, &candidates);
        }

        // One class can be collected under two keys: the register its
        // constructor landed in and the variable it was later copied to. Left
        // apart they come out as two `class X` declarations of the same name,
        // and a module with two bindings of one name does not parse. Fold the
        // register-keyed builder into the named one first.
        for key in replaced_prototypes(&stmts, &self.consumed) {
            if let Some(b) = self.classes.get_mut(&key) {
                b.replaced = true;
            }
        }
        self.merge_same_named_builders();
        self.drop_replaced_prototypes();
        self.drop_unproven_classes();
        self.drop_classes_stored_above(&stmts);
        self.adopt_private_methods(&stmts);

        // Pass 3: Generate output, replacing consumed statements with classes.
        // Each class is emitted at its earliest consumed index so that multiple
        // classes in the same function keep their relative order and surface once.
        let mut anchor_to_class: BTreeMap<usize, String> = BTreeMap::new();
        for (class_key, indices) in &self.class_indices {
            if let Some(&min_idx) = indices.iter().min() {
                anchor_to_class.insert(min_idx, class_key.clone());
            }
        }

        let mut result = Vec::new();
        let mut emitted_classes: HashSet<String> = HashSet::new();

        for (idx, stmt) in stmts.into_iter().enumerate() {
            if self.consumed.contains(&idx) {
                // Emit the class anchored at this index (if any).
                if let Some(class_name) = anchor_to_class.get(&idx).cloned() {
                    if !emitted_classes.contains(&class_name) {
                        if let Some(builder) = self.classes.get(&class_name) {
                            let name = class_var(&builder.name, &class_name, builder.var.as_ref());
                            result.push(self.build_class(builder, name));
                            emitted_classes.insert(class_name);
                        }
                    }
                }
                result.extend(self.kept.remove(&idx).unwrap_or_default());
                continue;
            }

            // Recursively transform nested statements
            result.push(self.transform_recursive(stmt));
        }

        // The constructor closure landed in a register (e.g. `r10000 = function
        // Animal(){}`); that assignment was consumed, but later references to the
        // class (`new r10000(...)`, `r10000.prototype` reads) still point at the
        // register. Rename them to the class display name so we emit `new Animal`.
        let mut reg_to_class: BTreeMap<u32, String> = std::mem::take(&mut self.namesakes);
        for (key, builder) in &self.classes {
            if let Some(reg) = key.strip_prefix('r').and_then(|n| n.parse::<u32>().ok()) {
                if emit::is_real_class_name(&builder.name) && builder.name != *key {
                    reg_to_class.insert(reg, builder.name.clone());
                }
            }
        }
        if !reg_to_class.is_empty() {
            result = crate::analysis::rename_registers(result, &reg_to_class);
            // Each reference keeps the register's identity, and so does the
            // class's declaration (`declared_by`): a rename by identity moves
            // them together (IDENTITY_PLAN.md A3 step 5c).
        }

        result
    }

    // HBC >= 97 compiles a private method (`#m() {}`) to a closure the class's
    // module stores in an environment slot (`x = function #m() {}`), its calls
    // to `x(instance, ...)` behind a brand check. Its bytecode name is the
    // private name. With one class in this list it is that class's method; with
    // several, which class it belongs to is not decided here and it stays.
    fn adopt_private_methods(&mut self, stmts: &[Statement]) {
        let classes: Vec<String> = self
            .classes
            .iter()
            .filter(|(_, b)| b.constructor.is_some())
            .map(|(k, _)| k.clone())
            .collect();
        let [class] = classes.as_slice() else {
            return;
        };
        let class = class.clone();
        for (idx, stmt) in stmts.iter().enumerate() {
            if self.consumed.contains(&idx) {
                continue;
            }
            let value = match stmt {
                Statement::Assign {
                    target: AssignTarget::Binding(_),
                    value,
                } => value,
                Statement::Let { value, .. } => value,
                _ => continue,
            };
            let Expression::Function {
                name: Some(name),
                is_async,
                is_generator,
                ..
            } = value
            else {
                continue;
            };
            // Only a plain method: an async or generator body is lifted
            // elsewhere, from the closure it is now.
            if *is_async
                || *is_generator
                || crate::ir::expr::display::private_field_name(&Expression::Value(Value::Binding(
                    Binding::Variable(crate::ir::Var::free(name.as_str())),
                )))
                .is_none()
            {
                continue;
            }
            let key = name.clone();
            self.add_method(&class, key, value.clone(), false, MethodKind::Method, idx);
        }
    }

    // A constructor is a class's when a call without `new` fails: the bytecode's own mark
    // on a native class (HBC >= 97), or Babel's check in its body.
    fn is_class(&self, b: &ClassBuilder) -> bool {
        let Some(Expression::Function { id, name, .. }) = &b.constructor else {
            return false;
        };
        let native =
            (self.file.function_headers.get(id.0 as usize)).is_some_and(|h| h.prohibit_call());
        native
            || checks_new(
                name.as_deref().unwrap_or(&b.name),
                b.constructor_body.as_deref().unwrap_or_default(),
            )
    }

    // A capitalised `X = function(){}`, or one with a `prototype` it adds methods to, is
    // only a guess at a class. Promoted, a function component, a factory or a plain
    // constructor needs `new`, and `Y2(arg)` or `Component.call(this)` throws.
    //
    // Nor is one whose constructor this list does not define: the class
    // statement replaces the constructor's definition, so without it there is
    // nothing to replace, and the statement only declares the name again.
    // `lodash.range = function` in a block of `runInContext` became `class
    // lodash { static range ... }` inside that block, shadowing the real one
    // and dropping the assignment.
    fn drop_unproven_classes(&mut self) {
        let unproven: Vec<String> = self
            .classes
            .iter()
            .filter(|(_, b)| !self.is_class(b))
            .map(|(key, _)| key.clone())
            .collect();
        for key in unproven {
            log::debug!(target: "classes", "not a class, nothing refuses a call without `new`: {key}");
            self.classes.remove(&key);
            for idx in self.class_indices.remove(&key).unwrap_or_default() {
                self.consumed.remove(&idx);
                self.kept.remove(&idx);
            }
        }
    }

    // A constructor whose `prototype` is replaced stays a function: as a class it
    // kept its first prototype, without what it was to inherit (React's
    // `PureComponent.prototype = new ComponentDummy()`).
    fn drop_replaced_prototypes(&mut self) {
        let keys: Vec<String> = self
            .classes
            .iter()
            .filter(|(_, b)| b.replaced)
            .map(|(key, _)| key.clone())
            .collect();
        for key in keys {
            log::debug!(target: "classes", "not a class, its prototype is replaced: {key}");
            self.classes.remove(&key);
            for idx in self.class_indices.remove(&key).unwrap_or_default() {
                self.consumed.remove(&idx);
                self.kept.remove(&idx);
            }
        }
    }

    // A constructor stored into a variable of an enclosing function (`Queue`
    // declared at module level, assigned in `setup()`) stays a function. A
    // `class` statement declares a binding of this body, which shadows the
    // outer one: the store, `Queue = Queue` once both are named, was dropped
    // as a self-assignment, and every other function read the outer variable
    // never assigned.
    fn drop_classes_stored_above(&mut self, stmts: &[Statement]) {
        // Levels 1.. below the nested-environment base (128, env_state.rs)
        // walk up the parent chain.
        const NESTED_ENV_LEVEL_BASE: u32 = 128;
        let mut above: HashSet<String> = HashSet::new();
        for s in stmts {
            if let Statement::Assign {
                target: AssignTarget::Binding(Binding::ClosureVar { level, .. }),
                value: Expression::Value(Value::Binding(b)),
            } = s
            {
                if (1..NESTED_ENV_LEVEL_BASE).contains(level) {
                    above.insert(match b {
                        Binding::Register(r) => format!("r{r}"),
                        Binding::Variable(v) => v.name.clone(),
                        Binding::ClosureVar { .. } => continue,
                    });
                }
            }
        }
        let keys: Vec<String> = self
            .classes
            .iter()
            .filter(|(key, _)| above.contains(key.as_str()))
            .map(|(key, _)| key.clone())
            .collect();
        for key in keys {
            log::debug!(target: "classes", "not a class, stored above: {key}");
            self.classes.remove(&key);
            for idx in self.class_indices.remove(&key).unwrap_or_default() {
                self.consumed.remove(&idx);
            }
        }
    }

    fn merge_same_named_builders(&mut self) {
        let mut by_name: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (key, builder) in &self.classes {
            if emit::is_real_class_name(&builder.name) {
                by_name
                    .entry(builder.name.clone())
                    .or_default()
                    .push(key.clone());
            }
        }
        for (name, keys) in by_name {
            if keys.len() < 2 {
                continue;
            }
            // The key that is the class name itself survives, else the first.
            let keep = keys
                .iter()
                .find(|k| **k == name)
                .cloned()
                .unwrap_or_else(|| keys[0].clone());
            // Two constructors are two functions of one name, not one class under
            // two keys: `class Node {}` and the `function Node() { throw … }` a
            // module exports in its place. The one with the members is the class
            // and the other's statements stay; merged, the second was gone.
            // One function twice is two as well: a helper that makes a class, inlined
            // at both its calls (an icon set and its `Button`).
            let constructed = |a: &Self, k: &String| {
                matches!(a.classes[k].constructor, Some(Expression::Function { .. }))
            };
            if keys.iter().filter(|k| constructed(self, k)).count() > 1 {
                let class = keys
                    .iter()
                    .filter(|k| constructed(self, k))
                    .max_by_key(|k| {
                        let b = &self.classes[*k];
                        (b.methods.len(), b.super_class.is_some())
                    })
                    .cloned();
                let rest = keys.iter().filter(|k| Some(*k) != class.as_ref());
                for (n, key) in rest.enumerate() {
                    // Another class of that name (two minified `t` in one bundled
                    // module) is a class too, with a name of its own.
                    let b = &self.classes[key];
                    let is_class = !b.replaced && self.is_class(b);
                    if is_class {
                        let own = format!("{name}${}", n + 2);
                        self.classes.entry(key.clone()).and_modify(|b| b.name = own);
                        continue;
                    }
                    // Its variable keeps the name it shares, marked as another's.
                    if let Some(r) = key.strip_prefix('r').and_then(|r| r.parse().ok()) {
                        self.namesakes.insert(r, format!("{name}${}", n + 2));
                    }
                    self.classes.remove(key);
                    for idx in self.class_indices.remove(key).unwrap_or_default() {
                        self.consumed.remove(&idx);
                    }
                }
                continue;
            }
            for key in keys.into_iter().filter(|k| *k != keep) {
                let Some(other) = self.classes.remove(&key) else {
                    continue;
                };
                let indices = self.class_indices.remove(&key).unwrap_or_default();
                let Some(target) = self.classes.get_mut(&keep) else {
                    continue;
                };
                if target.constructor.is_none() {
                    target.constructor = other.constructor;
                    target.constructor_body = other.constructor_body;
                    target.constructor_params = other.constructor_params;
                }
                if target.super_class.is_none() {
                    target.super_class = other.super_class;
                }
                target.replaced |= other.replaced;
                for method in other.methods {
                    let dup = target
                        .methods
                        .iter()
                        .any(|m| m.key == method.key && m.is_static == method.is_static);
                    if !dup {
                        target.methods.push(method);
                    }
                }
                self.class_indices
                    .entry(keep.clone())
                    .or_default()
                    .extend(indices);
                for alias in self.proto_aliases.values_mut() {
                    if *alias == key {
                        *alias = keep.clone();
                    }
                }
            }
        }
    }

    fn find_candidates(&self, stmts: &[Statement]) -> HashSet<String> {
        let mut candidates = HashSet::new();

        for stmt in stmts {
            // Look for Foo.prototype usage
            if let Statement::Assign {
                target:
                    AssignTarget::Member {
                        object, property, ..
                    },
                ..
            } = stmt
            {
                if property == "prototype" {
                    if let Some(name) = extract_name(object) {
                        candidates.insert(name);
                    }
                } else if let Expression::Member {
                    object: inner,
                    property: PropertyKey::Ident(prop),
                    ..
                } = object
                {
                    if prop == "prototype" {
                        if let Some(name) = extract_name(inner) {
                            candidates.insert(name);
                        }
                    }
                }
            }

            // `home = X.prototype` (HBC >=97 method definitions go through the
            // home object) and the `extends` marker of a derived class both
            // name a class whose anonymous constructor closure would otherwise
            // stay a plain `const x = function(...)` next to an empty class.
            let alias_value = match stmt {
                Statement::Assign {
                    target:
                        AssignTarget::Binding(Binding::Register(_))
                        | AssignTarget::Binding(Binding::Variable(_)),
                    value,
                } => Some(value),
                Statement::Let { value, .. } => Some(value),
                _ => None,
            };
            if let Some(Expression::Member {
                object,
                property: PropertyKey::Ident(p),
                ..
            }) = alias_value
            {
                if p == "prototype" {
                    if let Some(name) = extract_name(object) {
                        candidates.insert(name);
                    }
                }
            }

            if let Statement::Expr(Expression::Call { callee, arguments }) = stmt {
                // Look for _createClass calls
                if is_create_class_call(callee) && !arguments.is_empty() {
                    if let Some(name) = extract_name(&arguments[0]) {
                        candidates.insert(name);
                    }
                }
                let is_marker = matches!(callee.as_ref(),
                    Expression::Value(Value::Binding(Binding::Variable(n))) if n == crate::ir::EXTENDS_MARKER);
                if is_marker {
                    if let Some(name) = arguments.first().and_then(extract_name) {
                        candidates.insert(name);
                    }
                }
            }
        }

        candidates
    }

    // Record `home = <Class>.prototype` aliases so `home["m"] = fn` can be tied
    // back to the class (HBC >=97 lowers derived-class method definitions this way).
    fn collect_proto_aliases(&mut self, stmts: &[Statement]) {
        for stmt in stmts {
            let (alias, value) = match stmt {
                Statement::Assign {
                    target:
                        target @ (AssignTarget::Binding(Binding::Register(_))
                        | AssignTarget::Binding(Binding::Variable(_))),
                    value,
                } => (get_target_name(target), value),
                Statement::Let { name, value, .. } => (Some(name.name.clone()), value),
                _ => continue,
            };
            if let (
                Some(alias),
                Expression::Member {
                    object,
                    property: PropertyKey::Ident(p),
                    ..
                },
            ) = (alias, value)
            {
                if p == "prototype" {
                    if let Some(class_key) = extract_name(object) {
                        self.proto_aliases.insert(alias, class_key);
                    }
                }
            }
        }
    }

    // Resolve the owning class of a method-assignment object, either a direct
    // `<Class>.prototype` member or a tracked prototype alias.
    fn resolve_proto_class(&self, object: &Expression) -> Option<String> {
        if let Expression::Member {
            object: inner,
            property: PropertyKey::Ident(p),
            ..
        } = object
        {
            if p == "prototype" {
                return extract_name(inner);
            }
        }
        let name = extract_name(object)?;
        self.proto_aliases.get(&name).cloned()
    }

    // `defineProperty(<target>, "name", { get, set })` as a class accessor:
    // (class, static?, name, getter, setter). The target is the prototype (a
    // direct `C.prototype` or an alias of it) or, for a static accessor, a class
    // this analyzer has a constructor for. The descriptor holds only `get` and
    // `set`, each a function or `undefined`: a class accessor is
    // non-enumerable, so one marked `enumerable: true` (an object literal's),
    // or with any other key, is not one.
    #[allow(clippy::type_complexity)]
    fn accessor_definition(
        &self,
        args: &[Expression],
    ) -> Option<(String, bool, String, Option<Expression>, Option<Expression>)> {
        let [target, key, Expression::Object { properties }] = args else {
            return None;
        };
        let (class_name, is_static) = match self.resolve_proto_class(target) {
            Some(c) => (c, false),
            None => {
                let name = extract_name(target)?;
                self.classes.get(&name)?.constructor.as_ref()?;
                (name, true)
            }
        };
        let name = match key {
            Expression::Value(Value::Constant(Constant::String(s))) => s.clone(),
            _ => return None,
        };
        let mut getter = None;
        let mut setter = None;
        for prop in properties {
            let (PropertyKey::Ident(k) | PropertyKey::String(k)) = &prop.key else {
                return None;
            };
            let slot = match k.as_str() {
                "get" => &mut getter,
                "set" => &mut setter,
                _ => return None,
            };
            match &prop.value {
                Expression::Function { .. } => *slot = Some(prop.value.clone()),
                Expression::Value(Value::Constant(Constant::Undefined)) => {}
                _ => return None,
            }
        }
        if getter.is_none() && setter.is_none() {
            return None;
        }
        Some((class_name, is_static, name, getter, setter))
    }

    fn analyze_statement(&mut self, stmt: &Statement, idx: usize, candidates: &HashSet<String>) {
        match stmt {
            // Pattern: Foo = function() { ... } (Constructor). Restrict to a plain
            // register/variable target so it does not swallow member-target method
            // assignments like `Foo.prototype.m = function() {}` (handled below).
            Statement::Assign {
                target:
                    target @ (AssignTarget::Binding(Binding::Register(_))
                    | AssignTarget::Binding(Binding::Variable(_))),
                value,
            } if matches!(value, Expression::Function { .. }) => {
                if let Some(name) = get_target_name(target) {
                    // A register holding a named constructor closure (`r5 = function
                    // Animal() {}`) is a class even though the register name itself
                    // isn't class-like; accept it when the closure carries a name.
                    let named_ctor = matches!(value, Expression::Function { name: Some(n), .. } if super::utils::is_likely_class_name(n));
                    if candidates.contains(&name) || is_likely_class_name(&name) || named_ctor {
                        let var = match target {
                            AssignTarget::Binding(Binding::Variable(v)) => Some(v),
                            _ => None,
                        };
                        self.register_constructor(&name, var, value.clone(), idx);
                    }
                }
            }

            // Pattern: let Foo = function() { ... }
            Statement::Let { name, value, .. } if matches!(value, Expression::Function { .. }) => {
                if candidates.contains(name.as_str()) || is_likely_class_name(name) {
                    self.register_constructor(name, Some(name), value.clone(), idx);
                }
            }

            // Pattern: Foo.prototype.method = function() { ... }
            Statement::Assign {
                target:
                    AssignTarget::Member {
                        object:
                            Expression::Member {
                                object: proto_obj,
                                property: PropertyKey::Ident(proto_prop),
                                ..
                            },
                        property,
                        ..
                    },
                value,
            } if matches!(value, Expression::Function { .. }) => {
                if proto_prop == "prototype" {
                    if let Some(class_name) = extract_name(proto_obj) {
                        self.add_method(
                            &class_name,
                            property.clone(),
                            value.clone(),
                            false,
                            MethodKind::Method,
                            idx,
                        );
                    }
                }
            }

            // Pattern: <Class>.prototype["m"] = function() {...}  OR  alias["m"] = fn
            // (HBC >=97 DefineOwnByVal): this is how hermesc lowers a method
            // written in a class body, so it goes back into the class body. A
            // `Foo.prototype.m = fn` written in the source is a PutById and
            // stays a member assignment (handled above). `Class["m"] = function`
            // is the static form of the same lowering.
            Statement::Assign {
                target: AssignTarget::Index { object, key },
                value,
            } if matches!(value, Expression::Function { .. }) => {
                if let Expression::Value(Value::Constant(Constant::String(method_name))) = key {
                    let (class_name, is_static) = match self.resolve_proto_class(object) {
                        Some(c) => (Some(c), false),
                        None => (
                            extract_name(object)
                                .filter(|n| candidates.contains(n) || self.classes.contains_key(n)),
                            true,
                        ),
                    };
                    if let Some(class_name) = class_name {
                        self.add_method(
                            &class_name,
                            method_name.clone(),
                            value.clone(),
                            is_static,
                            MethodKind::Method,
                            idx,
                        );
                    }
                }
            }

            // Pattern: Foo.staticMethod = function() { ... }
            Statement::Assign {
                target:
                    AssignTarget::Member {
                        object, property, ..
                    },
                value,
            } if matches!(value, Expression::Function { .. }) => {
                if let Some(class_name) = extract_name(object) {
                    if candidates.contains(&class_name) && property != "prototype" {
                        self.add_method(
                            &class_name,
                            property.clone(),
                            value.clone(),
                            true,
                            MethodKind::Method,
                            idx,
                        );
                    }
                }
            }

            // Pattern: Foo.prototype = { method: function() { ... }, ... }
            Statement::Assign {
                target:
                    AssignTarget::Member {
                        object, property, ..
                    },
                value: Expression::Object { properties },
            } if property == "prototype" => {
                if let Some(class_name) = extract_name(object) {
                    let mut kept = Vec::new();
                    for prop in properties {
                        let proto = || Expression::member(object.clone(), "prototype");
                        let target = match &prop.key {
                            PropertyKey::Ident(name) | PropertyKey::String(name) => {
                                if matches!(&prop.value, Expression::Function { .. }) {
                                    self.add_method(
                                        &class_name,
                                        name.clone(),
                                        prop.value.clone(),
                                        false,
                                        MethodKind::Method,
                                        idx,
                                    );
                                    continue;
                                }
                                AssignTarget::Member {
                                    object: proto(),
                                    property: name.clone(),
                                    own: false,
                                }
                            }
                            PropertyKey::Index(i) => AssignTarget::Index {
                                object: proto(),
                                key: Expression::constant(Constant::Integer(*i as i32)),
                            },
                            PropertyKey::Computed(key) => AssignTarget::Index {
                                object: proto(),
                                key: key.as_ref().clone(),
                            },
                        };
                        kept.push(Statement::Assign {
                            target,
                            value: prop.value.clone(),
                        });
                    }
                    self.kept.insert(idx, kept);
                    self.consume(&class_name, idx);
                }
            }

            // Pattern: _createClass(Foo, protoMethods, staticMethods)
            Statement::Expr(Expression::Call { callee, arguments })
                if is_create_class_call(callee) =>
            {
                if arguments.len() >= 2 {
                    if let Some(class_name) = extract_name(&arguments[0]) {
                        // Proto methods (2nd argument)
                        if let Some(methods) = extract_method_array(&arguments[1]) {
                            for (name, value, kind) in methods {
                                self.add_method(&class_name, name, value, false, kind, idx);
                            }
                        }
                        // Static methods (3rd argument if present)
                        if arguments.len() >= 3 {
                            if let Some(methods) = extract_method_array(&arguments[2]) {
                                for (name, value, kind) in methods {
                                    self.add_method(&class_name, name, value, true, kind, idx);
                                }
                            }
                        }
                        self.consume(&class_name, idx);
                    }
                }
            }

            // Pattern: __hermes_class_extends__(Class, Super), the synthetic marker
            // emitted by CreateDerivedClass desugaring (HBC >=97 `class B extends A`).
            Statement::Expr(Expression::Call { callee, arguments }) if matches!(callee.as_ref(), Expression::Value(Value::Binding(Binding::Variable(n))) if n == crate::ir::EXTENDS_MARKER) =>
            {
                if let [class_arg, super_arg] = arguments.as_slice() {
                    if let Some(class_name) = extract_name(class_arg) {
                        let builder = self.classes.entry(class_name.clone()).or_insert_with(|| {
                            ClassBuilder {
                                name: class_name.clone(),
                                ..Default::default()
                            }
                        });
                        // Stored as-is (often Register(baseClass)); the final
                        // register→class-name rename turns it into `extends A`.
                        builder.super_class = Some(super_arg.clone());
                        self.consume(&class_name, idx);
                    } else {
                        // Always drop the marker even if unresolved.
                        self.consumed.insert(idx);
                    }
                } else {
                    self.consumed.insert(idx);
                }
            }

            // Pattern: Object.setPrototypeOf(Foo.prototype, Bar.prototype) - inheritance
            Statement::Expr(Expression::Call { callee, arguments })
                if is_set_prototype_of_call(callee) =>
            {
                if arguments.len() >= 2 {
                    if let Some((class_name, super_name)) =
                        extract_inheritance(&arguments[0], &arguments[1])
                    {
                        // The base class's own variable, identity included,
                        // when `Bar.prototype` read one; else its name.
                        let super_var = match &arguments[1] {
                            Expression::Member { object, .. } => match object.as_ref() {
                                Expression::Value(Value::Binding(Binding::Variable(v)))
                                    if v.name == super_name =>
                                {
                                    Some(v.clone())
                                }
                                _ => None,
                            },
                            _ => None,
                        };
                        if let Some(builder) = self.classes.get_mut(&class_name) {
                            builder.super_class = Some(Expression::Value(Value::Binding(
                                Binding::Variable(super_var.unwrap_or_else(|| super_name.into())),
                            )));
                        }
                        self.consume(&class_name, idx);
                    }
                }
            }

            // Pattern: Object.defineProperty(Foo.prototype, "prop", { get: ..., set: ... })
            Statement::Expr(Expression::Call { callee, arguments })
                if is_define_property_call(callee) =>
            {
                // HBC >= 97 builds the call with the receiver first, as every
                // call is before `strip_hermes_this` runs.
                let args = match arguments.as_slice() {
                    [Expression::Value(Value::Constant(Constant::Undefined)), rest @ ..]
                        if rest.len() == 3 =>
                    {
                        rest
                    }
                    all => all,
                };
                if let Some((class_name, is_static, prop_name, getter, setter)) =
                    self.accessor_definition(args)
                {
                    if let Some(getter_fn) = getter {
                        self.add_method(
                            &class_name,
                            prop_name.clone(),
                            getter_fn,
                            is_static,
                            MethodKind::Getter,
                            idx,
                        );
                    }
                    if let Some(setter_fn) = setter {
                        self.add_method(
                            &class_name,
                            prop_name,
                            setter_fn,
                            is_static,
                            MethodKind::Setter,
                            idx,
                        );
                    }
                    self.consume(&class_name, idx);
                }
            }

            _ => {}
        }
    }
}

// Gives the file functions with these ids whose header says a plain call fails, as a
// native class's constructor has it, and ordinary ones below them.
#[cfg(test)]
fn mark_native(file: &mut crate::BytecodeFile, ids: &[u32]) {
    use crate::format::{FunctionHeader, PROHIBIT_CALL, PROHIBIT_NONE};
    let set = |h: &mut FunctionHeader, flags| match h {
        FunctionHeader::Legacy(h) => h.flags = flags,
        FunctionHeader::Modern(h) => h.flags = flags,
    };
    let mut plain = file.function_headers[0].clone();
    set(&mut plain, PROHIBIT_NONE);
    let last = ids.iter().max().map_or(0, |i| *i as usize);
    file.function_headers.resize(last + 1, plain);
    for id in ids {
        set(&mut file.function_headers[*id as usize], PROHIBIT_CALL);
    }
}

#[cfg(test)]
mod checks_new_tests {
    use super::*;

    fn var(name: &str) -> Expression {
        Expression::Value(Value::Binding(Binding::Variable(name.into())))
    }

    #[test]
    fn only_a_constructor_that_checks_itself_is_a_class() {
        let this = || Expression::Value(Value::This);
        let check =
            |object, own| Statement::Expr(Expression::call(var("helper"), vec![object, own]));
        assert!(checks_new("X", &[check(this(), var("X"))]));
        // `self = this; helper(self, X)`
        let copy = Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(4)),
            value: this(),
        };
        let own = Expression::Value(Value::Binding(Binding::Register(4)));
        assert!(checks_new("X", &[copy, check(own, var("X"))]));
        assert!(!checks_new("X", &[check(this(), var("options"))]));
        assert!(!checks_new("X", &[]));
    }
}

#[cfg(test)]
mod candidate_tests {
    use super::*;

    fn reg(n: u32) -> Expression {
        Expression::Value(Value::Binding(Binding::Register(n)))
    }

    #[test]
    fn a_string_keyed_prototype_method_joins_the_class_body() {
        let create = crate::write::CreateOptions {
            version: 98,
            ..Default::default()
        };
        let bytes = crate::write::create_minimal(&create).expect("minimal file");
        let mut file = crate::BytecodeFile::parse_auto(&bytes).expect("parse");
        super::mark_native(&mut file, &[900]);
        let format = crate::BytecodeFormat::for_version(file.header.version).expect("format");
        let options = crate::DecompileOptionsV2::default();
        let mut analyzer = ClassAnalyzer::new(&file, &format, &options, None);
        let func = |id: u32, name: &str| Expression::Function {
            id: crate::ir::FunctionId(id),
            name: Some(name.to_string()),
            is_arrow: false,
            is_async: false,
            is_generator: false,
            env: None,
        };
        // r1 = function Widget(){}; r2 = r1.prototype; r2["render"] = function render(){}
        let stmts = vec![
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(1)),
                value: func(900, "Widget"),
            },
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(2)),
                value: Expression::member(reg(1), "prototype"),
            },
            Statement::Assign {
                target: AssignTarget::Index {
                    object: reg(2),
                    key: Expression::Value(Value::Constant(Constant::String("render".into()))),
                },
                value: func(901, "render"),
            },
        ];
        let out = analyzer.analyze(stmts);
        let class = out
            .iter()
            .find_map(|s| match s {
                Statement::Class { name, methods, .. } => Some((name.clone(), methods)),
                _ => None,
            })
            .expect("a class is emitted");
        assert_eq!(class.0, "Widget");
        assert!(
            class.1.iter().any(|m| m.key == "render" && !m.is_static),
            "render is a method of the class, not a prototype assignment"
        );
        assert!(
            !out.iter().any(|s| matches!(
                s,
                Statement::Assign {
                    target: AssignTarget::Index { .. },
                    ..
                }
            )),
            "the prototype assignment was consumed"
        );
    }

    // `class DOMRectList { item() {} }` and the `function DOMRectList() { throw
    // … }` the module exports in its place share a name, not a definition.
    #[test]
    fn a_second_function_of_the_class_name_stays() {
        let create = crate::write::CreateOptions {
            version: 98,
            ..Default::default()
        };
        let bytes = crate::write::create_minimal(&create).expect("minimal file");
        let mut file = crate::BytecodeFile::parse_auto(&bytes).expect("parse");
        super::mark_native(&mut file, &[900]);
        let format = crate::BytecodeFormat::for_version(file.header.version).expect("format");
        let options = crate::DecompileOptionsV2::default();
        let mut analyzer = ClassAnalyzer::new(&file, &format, &options, None);
        let func = |id: u32, name: &str| Expression::Function {
            id: crate::ir::FunctionId(id),
            name: Some(name.to_string()),
            is_arrow: false,
            is_async: false,
            is_generator: false,
            env: None,
        };
        let set = |r: u32, value: Expression| Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(r)),
            value,
        };
        let out = analyzer.analyze(vec![
            set(1, func(900, "DOMRectList")),
            set(2, Expression::member(reg(1), "prototype")),
            Statement::Assign {
                target: AssignTarget::Index {
                    object: reg(2),
                    key: Expression::Value(Value::Constant(Constant::String("item".into()))),
                },
                value: func(901, "item"),
            },
            set(3, func(902, "DOMRectList")),
            Statement::Assign {
                target: AssignTarget::Member {
                    object: reg(3),
                    property: "prototype".into(),
                    own: false,
                },
                value: Expression::member(reg(1), "prototype"),
            },
        ]);
        assert!(
            out.iter()
                .any(|s| matches!(s, Statement::Class { methods, .. } if methods.len() == 2)),
            "{out:?}"
        );
        assert!(
            out.iter().any(|s| matches!(s, Statement::Assign {
                value: Expression::Function { id, .. }, .. } if id.0 == 902)),
            "the second function was dropped: {out:?}"
        );
        assert!(
            out.iter().any(|s| matches!(s, Statement::Assign {
                target: AssignTarget::Member { object: Expression::Value(Value::Binding(Binding::Variable(v))), .. },
                ..
            } if v == "DOMRectList$2")),
            "its variable has a name of its own: {out:?}"
        );
    }

    #[test]
    fn a_prototype_alias_and_an_extends_marker_name_the_class() {
        let create = crate::write::CreateOptions {
            version: 98,
            ..Default::default()
        };
        let bytes = crate::write::create_minimal(&create).expect("minimal file");
        let file = crate::BytecodeFile::parse_auto(&bytes).expect("parse");
        let format = crate::BytecodeFormat::for_version(file.header.version).expect("format");
        let options = crate::DecompileOptionsV2::default();
        let analyzer = ClassAnalyzer::new(&file, &format, &options, None);
        // r1 = function(){}; r2 = r1.prototype; __hermes_class_extends__(r1, r3)
        let stmts = vec![
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(2)),
                value: Expression::member(reg(1), "prototype"),
            },
            Statement::Expr(Expression::Call {
                callee: Box::new(Expression::Value(Value::Binding(Binding::Variable(
                    crate::ir::EXTENDS_MARKER.into(),
                )))),
                arguments: vec![reg(4), reg(3)],
            }),
        ];
        let candidates = analyzer.find_candidates(&stmts);
        assert!(candidates.contains("r1"), "home = r1.prototype names r1");
        assert!(candidates.contains("r4"), "the extends marker names r4");
    }
}

#[cfg(test)]
mod merge_tests {
    use super::*;
    use crate::ir::{ClassMethod, MethodKind};
    use crate::transforms::class_patterns::builder::ClassBuilder;

    #[test]
    fn a_register_keyed_builder_folds_into_the_named_one() {
        let create = crate::write::CreateOptions {
            version: 98,
            ..Default::default()
        };
        let bytes = crate::write::create_minimal(&create).expect("minimal file");
        let file = crate::BytecodeFile::parse_auto(&bytes).expect("parse");
        let format = crate::BytecodeFormat::for_version(98).expect("format");
        let options = crate::DecompileOptionsV2::default();
        let mut analyzer = ClassAnalyzer::new(&file, &format, &options, None);
        analyzer.classes.insert(
            "Performance".into(),
            ClassBuilder {
                name: "Performance".into(),
                ..Default::default()
            },
        );
        let mut by_register = ClassBuilder {
            name: "Performance".into(),
            ..Default::default()
        };
        by_register.methods.push(ClassMethod {
            key: "now".into(),
            value: Expression::Value(Value::Constant(crate::ir::Constant::Undefined)),
            body: None,
            is_static: false,
            kind: MethodKind::Method,
            params: vec![],
        });
        analyzer.classes.insert("r10023".into(), by_register);
        analyzer.class_indices.insert("Performance".into(), vec![3]);
        analyzer.class_indices.insert("r10023".into(), vec![9]);

        analyzer.merge_same_named_builders();

        assert_eq!(analyzer.classes.len(), 1);
        let kept = &analyzer.classes["Performance"];
        assert_eq!(kept.methods.len(), 1);
        assert_eq!(analyzer.class_indices["Performance"], vec![3, 9]);
    }

    // `class t extends A {}` and `class t extends B {}` of two packages in one module.
    #[test]
    fn two_classes_of_one_name_stay_two_classes() {
        let create = crate::write::CreateOptions {
            version: 98,
            ..Default::default()
        };
        let bytes = crate::write::create_minimal(&create).expect("minimal file");
        let mut file = crate::BytecodeFile::parse_auto(&bytes).expect("parse");
        super::mark_native(&mut file, &[7, 8]);
        let format = crate::BytecodeFormat::for_version(98).expect("format");
        let options = crate::DecompileOptionsV2::default();
        // The second time, one function: a helper inlined at both its calls.
        for (first, second) in [(7, 8), (7, 7)] {
            let mut analyzer = ClassAnalyzer::new(&file, &format, &options, None);
            for (key, id) in [("r10023", first), ("r10040", second)] {
                let builder = ClassBuilder {
                    name: "t".into(),
                    constructor: Some(Expression::Function {
                        id: crate::ir::FunctionId(id),
                        name: Some("t".into()),
                        is_arrow: false,
                        is_async: false,
                        is_generator: false,
                        env: None,
                    }),
                    super_class: Some(Expression::register(id)),
                    ..Default::default()
                };
                analyzer.classes.insert(key.into(), builder);
                analyzer.class_indices.insert(key.into(), vec![id as usize]);
            }
            analyzer.merge_same_named_builders();
            let mut names: Vec<_> = analyzer.classes.values().map(|b| b.name.as_str()).collect();
            names.sort_unstable();
            assert_eq!(names, ["t", "t$2"]);
            assert_eq!(analyzer.class_indices.len(), 2);
        }
    }

    // `f.prototype = C.prototype`
    #[test]
    fn a_function_given_another_prototype_is_no_class() {
        let stmts = [Statement::Assign {
            target: AssignTarget::Member {
                object: Expression::register(4),
                property: "prototype".into(),
                own: false,
            },
            value: Expression::member(Expression::register(3), "prototype"),
        }];
        assert_eq!(
            replaced_prototypes(&stmts, &HashSet::new()),
            HashSet::from(["r4".to_string()])
        );
        // Its object went into the class's body.
        assert!(replaced_prototypes(&stmts, &HashSet::from([0])).is_empty());
    }
}

#[cfg(test)]
mod nesting_tests {
    use super::*;

    fn with_analyzer(run: impl FnOnce(&mut ClassAnalyzer<'_>)) {
        let create = crate::write::CreateOptions {
            version: 98,
            ..Default::default()
        };
        let bytes = crate::write::create_minimal(&create).expect("minimal file");
        let mut file = crate::BytecodeFile::parse_auto(&bytes).expect("parse");
        super::mark_native(&mut file, &[900]);
        let format = crate::BytecodeFormat::for_version(file.header.version).expect("format");
        let options = crate::DecompileOptionsV2::default();
        let mut analyzer = ClassAnalyzer::new(&file, &format, &options, None);
        run(&mut analyzer);
    }

    fn func(id: u32, name: &str) -> Expression {
        Expression::Function {
            id: crate::ir::FunctionId(id),
            name: Some(name.to_string()),
            is_arrow: false,
            is_async: false,
            is_generator: false,
            env: None,
        }
    }

    fn reg(n: u32) -> Expression {
        Expression::Value(Value::Binding(Binding::Register(n)))
    }

    fn call(name: &str) -> Statement {
        Statement::Expr(Expression::call(
            Expression::Value(Value::Binding(Binding::Variable(name.into()))),
            vec![],
        ))
    }

    fn has_call(stmts: &[Statement], name: &str) -> bool {
        format!("{stmts:?}").contains(&format!("\"{name}\""))
    }

    // The class consumes statements 0 to 2 of the outer list; the nested
    // list's statements 0 to 2 are another list's and stay (lodash lost its
    // `lodash.prototype[name] = function` installs to classes declared inside
    // the loop that makes them).
    #[test]
    fn a_nested_list_keeps_the_statements_an_outer_class_consumed_by_index() {
        with_analyzer(|analyzer| {
            let stmts = vec![
                Statement::Assign {
                    target: AssignTarget::Binding(Binding::Register(1)),
                    value: func(900, "Widget"),
                },
                Statement::Assign {
                    target: AssignTarget::Binding(Binding::Register(2)),
                    value: Expression::member(reg(1), "prototype"),
                },
                Statement::Assign {
                    target: AssignTarget::Index {
                        object: reg(2),
                        key: Expression::Value(Value::Constant(Constant::String("render".into()))),
                    },
                    value: func(901, "render"),
                },
                Statement::While {
                    condition: Expression::Value(Value::Constant(Constant::Bool(true))),
                    body: vec![call("first"), call("second"), call("third")],
                },
            ];
            let out = analyzer.analyze(stmts);
            let classes = out
                .iter()
                .filter(|s| matches!(s, Statement::Class { .. }))
                .count();
            assert_eq!(classes, 1, "{out:?}");
            let Some(Statement::While { body, .. }) =
                out.iter().find(|s| matches!(s, Statement::While { .. }))
            else {
                panic!("the loop is gone: {out:?}");
            };
            assert_eq!(body.len(), 3, "{body:?}");
            for name in ["first", "second", "third"] {
                assert!(has_call(body, name), "{name} is gone: {body:?}");
            }
        });
    }

    // `Comment.prototype = { nodeName: "#comment", render: function }`: the
    // class takes the method, and the plain value stays, after the class.
    #[test]
    fn a_prototype_literals_plain_values_stay_after_the_class() {
        with_analyzer(|analyzer| {
            let stmts = vec![
                Statement::Assign {
                    target: AssignTarget::Binding(Binding::Register(1)),
                    value: func(900, "Comment"),
                },
                Statement::Assign {
                    target: AssignTarget::Member {
                        object: reg(1),
                        property: "prototype".into(),
                        own: false,
                    },
                    value: Expression::Object {
                        properties: vec![
                            crate::ir::ObjectProperty {
                                key: PropertyKey::Ident("nodeName".into()),
                                value: Expression::constant(Constant::String("#comment".into())),
                            },
                            crate::ir::ObjectProperty {
                                key: PropertyKey::Ident("render".into()),
                                value: func(901, "render"),
                            },
                        ],
                    },
                },
            ];
            let out = analyzer.analyze(stmts);
            let [Statement::Class { .. }, Statement::Assign {
                target:
                    AssignTarget::Member {
                        object, property, ..
                    },
                value: Expression::Value(Value::Constant(Constant::String(value))),
            }] = out.as_slice()
            else {
                panic!("{out:?}");
            };
            assert!(
                matches!(object, Expression::Member { property: PropertyKey::Ident(p), .. } if p == "prototype")
            );
            assert_eq!(
                (property.as_str(), value.as_str()),
                ("nodeName", "#comment")
            );
        });
    }

    // `Lodash.range = function range` and `Lodash.prototype.chain = ...` with
    // no `Lodash` constructor in the list are assignments to a class defined
    // elsewhere, not a class.
    #[test]
    fn a_static_member_without_its_constructor_stays_an_assignment() {
        with_analyzer(|analyzer| {
            let lodash = || Expression::Value(Value::Binding(Binding::Variable("Lodash".into())));
            let stmts = vec![
                Statement::Assign {
                    target: AssignTarget::Member {
                        object: lodash(),
                        property: "range".into(),
                        own: false,
                    },
                    value: func(902, "range"),
                },
                Statement::Assign {
                    target: AssignTarget::Member {
                        object: Expression::member(lodash(), "prototype"),
                        property: "chain".into(),
                        own: false,
                    },
                    value: func(903, "chain"),
                },
            ];
            let out = analyzer.analyze(stmts.clone());
            assert_eq!(out, stmts);
        });
    }
}

// The class's declaration carries the identity its references do: the
// variable its constructor was assigned to, when the class keeps that
// variable's name, or else the register `rN` its key names, whose references
// were renamed to the class. With neither, the name alone (counted).
fn class_var(name: &str, key: &str, var: Option<&crate::ir::Var>) -> crate::ir::Var {
    if let Some(v) = var.filter(|v| v.name == name) {
        return v.clone();
    }
    let reg = key.strip_prefix('r').and_then(|n| n.parse::<u32>().ok());
    match (reg, crate::ir::current_function()) {
        (Some(reg), Some(function)) => {
            crate::ir::Var::with_local(name, crate::ir::LocalRef { function, reg })
        }
        _ => name.into(),
    }
}
