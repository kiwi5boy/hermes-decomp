use super::Codegen;

impl Codegen {
    pub(super) fn format_member_access(
        &self,
        obj: &str,
        opt: &str,
        key: &crate::ir::PropertyKey,
    ) -> String {
        crate::ir::expr::display::format_member_access_with(obj, opt, key, |e| {
            self.generate_expr(e)
        })
    }

    pub(super) fn format_call(
        &self,
        callee_str: &str,
        _callee_expr: Option<&crate::ir::Expression>,
        arguments: &[crate::ir::Expression],
        extra_suffix: &str,
    ) -> String {
        // After strip_hermes_this() in the pipeline, `this` has already been removed from
        // Call arguments. All remaining arguments are real user-visible arguments.
        format!(
            "{}({}){}",
            callee_str,
            self.join_exprs(arguments),
            extra_suffix
        )
    }

    // The key of a literal's property. A computed one is code: the IR's own printer
    // shows a call in it in its Hermes form (`[s.split.call(":")]`).
    fn format_key(&self, key: &crate::ir::PropertyKey) -> String {
        match key.computed() {
            Some(e) => format!("[{}]", self.generate_expr(e)),
            None => crate::ir::expr::display::format_key(key),
        }
    }

    pub(super) fn format_property(&self, prop: &crate::ir::ObjectProperty) -> String {
        use crate::ir::{Expression, PropertyKey, Value};

        // Shorthand: { x } instead of { x: x }
        if let PropertyKey::Ident(key_name) = &prop.key {
            if let Expression::Value(Value::Binding(crate::ir::Binding::Variable(var_name))) =
                &prop.value
            {
                // Only a key that is itself an identifier can be shorthand;
                // `{ "a.b" }` and `{ [[Value]] }` are not.
                if key_name == var_name
                    && crate::util::is_valid_identifier(key_name)
                    && !crate::constants::is_reserved_word(key_name)
                {
                    return key_name.clone();
                }
            }
        }

        // A method reading `super` must be printed as a method of the literal, its home
        // object: `{ greet() { return super.greet(); } }`.
        if self
            .super_home
            .iter()
            .any(|home| super::proto_literal::is_method_of(self, &prop.value, home))
        {
            let key = self.format_key(&prop.key);
            let text = self.function_text(&prop.value);
            if let Some(method) = text.and_then(|t| t.method_at(&key, &self.current_indent())) {
                return method;
            }
        }

        // Method shorthand: { foo() { ... } } instead of { foo: function foo() { ... } }
        if let PropertyKey::Ident(key_name) = &prop.key {
            if let Expression::Function {
                id,
                name: Some(fn_name),
                ..
            } = &prop.value
            {
                // `parse scheme start() {}` is not a method; a key that is not
                // an identifier keeps the `key: function` form, quoted below.
                if key_name == fn_name
                    && crate::util::is_valid_identifier(key_name)
                    && !self.constructed_functions.contains(&id.0)
                {
                    // One that printed as an arrow, or without a name (a reserved
                    // word, `return`), keeps its key.
                    let text = self.function_text(&prop.value);
                    let method = text
                        .filter(|t| t.name().is_some())
                        .and_then(|t| t.method_at(key_name, &self.current_indent()));
                    if let Some(method) = method {
                        return method;
                    }
                }
            }
        }

        format!(
            "{}: {}",
            self.format_key(&prop.key),
            self.generate_expr(&prop.value)
        )
    }

    // One property of an object pattern: `a`, `a = 1`, `a: b = 1`.
    fn pattern_property(
        &self,
        (key, target, default): &(
            String,
            crate::ir::AssignTarget,
            Option<crate::ir::Expression>,
        ),
    ) -> String {
        use crate::ir::{AssignTarget, Binding};
        let printed = destructuring_key(key);
        // `({ async = 1 } = o)` is JavaScript, but Hermes' own parser takes the word for the
        // start of a method there.
        let method = default.is_some() && matches!(key.as_str(), "async" | "get" | "set");
        let short = !method
            && printed == *key
            && matches!(target, AssignTarget::Binding(Binding::Variable(name)) if name == key);
        let base = if short {
            key.clone()
        } else {
            format!("{printed}: {}", self.generate_assign_target(target))
        };
        match default {
            Some(d) => format!("{base} = {}", self.generate_expr(d)),
            None => base,
        }
    }

    pub(crate) fn generate_assign_target(&self, target: &crate::ir::AssignTarget) -> String {
        use crate::ir::AssignTarget;
        match target {
            AssignTarget::Binding(crate::ir::Binding::Register(r)) => format!("r{r}"),
            AssignTarget::Binding(crate::ir::Binding::Variable(n)) => {
                crate::util::sanitize_identifier(n)
            }
            AssignTarget::Member {
                object, property, ..
            } => {
                let obj = self.generate_expr(object);
                let obj = if matches!(
                    object,
                    crate::ir::Expression::Binary { .. }
                        | crate::ir::Expression::Conditional { .. }
                        | crate::ir::Expression::Assignment { .. }
                ) {
                    format!("({obj})")
                } else {
                    obj
                };
                // Same rules as Expression::Member, non-identifier keys need brackets.
                crate::ir::expr::display::format_member_access_with(
                    &obj,
                    "",
                    &crate::ir::PropertyKey::Ident(property.clone()),
                    |e| self.generate_expr(e),
                )
            }
            AssignTarget::Index { object, key } => {
                let obj = self.generate_expr(object);
                // A private field is only ever written `obj.#f`.
                if let Some(name) = crate::ir::expr::display::private_field_name(key) {
                    return format!("{obj}.{name}");
                }
                let k = self.generate_expr(key);
                format!("{obj}[{k}]")
            }
            // Must match `Value::closure_var_name` so load/store of the same
            // captured slot use the same identifier.
            AssignTarget::Binding(crate::ir::Binding::ClosureVar { level, slot, .. }) => {
                crate::ir::Value::closure_var_name(*level, *slot)
            }
            AssignTarget::DestructuringArray(elements) => {
                let elems: Vec<String> = elements
                    .iter()
                    .map(|e| {
                        e.as_ref()
                            .map(|(t, def)| {
                                let t_str = self.generate_assign_target(t);
                                if let Some(d) = def {
                                    format!("{} = {}", t_str, self.generate_expr(d))
                                } else {
                                    t_str
                                }
                            })
                            .unwrap_or_default()
                    })
                    .collect();
                format!("[{}]", elems.join(", "))
            }
            AssignTarget::DestructuringArrayRest { elements, rest } => {
                let mut elems: Vec<String> = elements
                    .iter()
                    .map(|e| {
                        e.as_ref()
                            .map(|(t, def)| {
                                let t_str = self.generate_assign_target(t);
                                if let Some(d) = def {
                                    format!("{} = {}", t_str, self.generate_expr(d))
                                } else {
                                    t_str
                                }
                            })
                            .unwrap_or_default()
                    })
                    .collect();
                elems.push(format!("...{}", self.generate_assign_target(rest)));
                format!("[{}]", elems.join(", "))
            }
            AssignTarget::DestructuringObject(props) => {
                let p: Vec<String> = props.iter().map(|p| self.pattern_property(p)).collect();
                format!("{{ {} }}", p.join(", "))
            }
            AssignTarget::DestructuringObjectRest { properties, rest } => {
                let mut p: Vec<String> = properties
                    .iter()
                    .map(|p| self.pattern_property(p))
                    .collect();
                p.push(format!("...{}", self.generate_assign_target(rest)));
                format!("{{ {} }}", p.join(", "))
            }
            AssignTarget::Rest(inner) => format!("...{}", self.generate_assign_target(inner)),
        }
    }
}

// A destructuring key that is not an identifier (`aria-busy`) has to be
// quoted, as in an object literal.
fn destructuring_key(key: &str) -> String {
    if crate::util::is_valid_identifier(key) {
        key.to_string()
    } else {
        crate::util::escape_js_string(key)
    }
}
