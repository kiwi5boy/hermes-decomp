use super::esm_lines::{mentions, Export};
use super::{is_exports_like, Codegen, DescriptorInfo, EsmClassification};
use crate::ir::Statement;

impl Codegen {
    // The value a getter returns. A body that does more first (`const obj =
    // require("tslib"); return obj.__importDefault(…).default;`) has its one local put
    // in the value, and any other is called where it stands: its `return` alone read
    // names nothing declared.
    fn getter_value(&self, body: &[Statement]) -> Option<String> {
        if let [Statement::Return(Some(value))] = body {
            return Some(self.generate_expr(value));
        }
        let folded = || {
            let [Statement::Let { name, value, .. }, Statement::Return(Some(rest))] = body else {
                return None;
            };
            let value = self.generate_expr(value);
            // Read first and once, so nothing runs before it that did not.
            let after = self.generate_expr(rest);
            let after = after.strip_prefix(name.name.as_str())?;
            (after.starts_with('.') && !mentions(after, &name.name) && !value.contains(' '))
                .then(|| format!("{value}{after}"))
        };
        folded().or_else(|| {
            let body = Codegen {
                indent_level: 1,
                ..self.clone()
            }
            .generate_statements(body);
            Some(format!("(() => {{\n{}\n}})()", body.trim()))
        })
    }

    // Resolve the exported value from a defineProperty descriptor.
    // Handles both inline descriptors and variable references.
    pub(super) fn resolve_descriptor_value(
        &self,
        descriptor: &crate::ir::Expression,
        descriptor_vars: &std::collections::HashMap<String, DescriptorInfo>,
    ) -> Option<String> {
        use crate::ir::{Expression, Value};

        // Case 1: Descriptor is a variable reference → lookup in descriptor_vars
        match descriptor {
            Expression::Value(Value::Binding(crate::ir::Binding::Variable(name))) => {
                if let Some(info) = descriptor_vars.get(name.as_str()) {
                    return info.getter_return.clone().or(info.value_prop.clone());
                }
            }
            Expression::Value(Value::Binding(crate::ir::Binding::Register(r))) => {
                let key = format!("r{r}");
                if let Some(info) = descriptor_vars.get(&key) {
                    return info.getter_return.clone().or(info.value_prop.clone());
                }
            }
            _ => {}
        }

        // Case 2: Descriptor is an inline object
        if let Some(info) = self.extract_descriptor_info(descriptor) {
            return info.getter_return.or(info.value_prop);
        }

        None
    }

    // Extract descriptor info from an object expression (looking for get/value properties).
    pub(super) fn extract_descriptor_info(
        &self,
        expr: &crate::ir::Expression,
    ) -> Option<DescriptorInfo> {
        use crate::ir::{Expression, PropertyKey};

        let properties = match expr {
            Expression::Object { properties } => properties,
            _ => return None,
        };

        let mut getter_return = None;
        let mut value_prop = None;

        for prop in properties {
            let key_name = match &prop.key {
                PropertyKey::Ident(k) | PropertyKey::String(k) => k.as_str(),
                _ => continue,
            };

            match key_name {
                "get" => {
                    // Extract return value from getter function
                    if let Expression::Function { id, .. } = &prop.value {
                        if let Some(body) = self.nested.getters.get(&id.0) {
                            getter_return = self.getter_value(body);
                        }
                    }
                }
                "value" => {
                    value_prop = Some(self.generate_expr(&prop.value));
                }
                _ => {} // skip enumerable, configurable, writable, set
            }
        }

        if getter_return.is_some() || value_prop.is_some() {
            Some(DescriptorInfo {
                getter_return,
                value_prop,
            })
        } else {
            None
        }
    }

    // Get the variable name of the descriptor argument in a defineProperty call.
    pub(super) fn get_define_property_descriptor_var(
        &self,
        expr: &crate::ir::Expression,
    ) -> Option<String> {
        use crate::ir::{Constant, Expression, Value};

        let (callee, arguments) = match expr {
            Expression::Call { callee, arguments } => (callee, arguments),
            _ => return None,
        };

        let callee_str = self.generate_expr(callee);
        if !callee_str.contains("defineProperty") {
            return None;
        }

        let args = Self::effective_args(arguments);

        // Same layout detection as try_define_property_export_with_descriptors
        let (target_idx, name_idx, desc_idx) = if args.len() == 3 {
            (0, 1, 2)
        } else if args.len() >= 4 {
            let first_str = self.generate_expr(&args[0]);
            if is_exports_like(&first_str) {
                (0, 1, 2)
            } else {
                (1, 2, 3)
            }
        } else {
            return None;
        };

        // Check target is exports-like
        let target_str = self.generate_expr(&args[target_idx]);
        if !is_exports_like(&target_str) {
            return None;
        }

        // Check prop name is not __esModule
        if let Expression::Value(Value::Constant(Constant::String(s))) = &args[name_idx] {
            if s == "__esModule" {
                return None;
            }
        }

        // Return the variable name of the descriptor
        match &args[desc_idx] {
            Expression::Value(Value::Binding(crate::ir::Binding::Variable(name))) => {
                Some(name.name.clone())
            }
            Expression::Value(Value::Binding(crate::ir::Binding::Register(r))) => {
                Some(format!("r{r}"))
            }
            _ => None, // inline descriptor, not a variable
        }
    }

    // Classify an ESM statement with descriptor context for defineProperty resolution.
    pub(super) fn classify_esm_stmt_with_descriptors(
        &self,
        stmt: &Statement,
        descriptor_vars: &std::collections::HashMap<String, DescriptorInfo>,
        rebound: &std::collections::HashSet<String>,
    ) -> EsmClassification {
        // First try the Expr handler with descriptors for defineProperty
        if let Statement::Expr(expr) = stmt {
            if self.is_esmodule_boilerplate_expr(expr) {
                return EsmClassification::Skip;
            }
            if let Some(exp) =
                self.try_define_property_export_with_descriptors(expr, descriptor_vars)
            {
                return EsmClassification::Export(exp);
            }
            if let Some(imp) = self.try_side_effect_import(expr) {
                return EsmClassification::Import(imp);
            }
        }

        // Fall back to standard classification for everything else
        self.classify_esm_stmt(stmt, rebound)
    }

    // Detect re-export modules: modules that just re-export everything from another module.
    // Pattern: import X; X = Object.keys(X); X.forEach(key => { defineProperty(exports, key, ...) })
    // Returns `Some("export * from \"module\";")` if the pattern matches.
    pub(super) fn detect_reexport_module(&self, statements: &[Statement]) -> Option<Export> {
        use crate::ir::{AssignTarget, Constant, Expression, Value};

        // Filter out noise: return undefined, __esModule boilerplate, comments
        let meaningful: Vec<&Statement> = statements
            .iter()
            .filter(|s| {
                !matches!(s, Statement::Return(None))
                    && !matches!(
                        s,
                        Statement::Return(Some(Expression::Value(Value::Constant(
                            Constant::Undefined
                        ))))
                    )
                    && !matches!(s, Statement::Comment(_))
                    && !self.is_esmodule_boilerplate_stmt(s)
                    && !self.is_interop_default_check(s)
            })
            .collect();

        // A re-export module typically has 3-5 meaningful statements
        if meaningful.len() < 2 || meaningful.len() > 8 {
            return None;
        }

        // Find the import statement and the module name
        let mut import_var = None;
        let mut module_name = None;

        for stmt in &meaningful {
            match stmt {
                Statement::Let { name, value, .. } => {
                    if let Some(mod_name) = self.resolve_require_module(value) {
                        import_var = Some(name.clone());
                        module_name = Some(mod_name);
                    }
                    if module_name.is_none() {
                        if let Expression::Call { arguments, .. } = value {
                            for arg in Self::effective_args(arguments) {
                                if let Some(mod_name) = self.resolve_require_module(arg) {
                                    import_var = Some(name.clone());
                                    module_name = Some(mod_name);
                                    break;
                                }
                            }
                        }
                    }
                }
                Statement::Assign {
                    target: AssignTarget::Binding(crate::ir::Binding::Variable(name)),
                    value,
                } => {
                    if let Some(mod_name) = self.resolve_require_module(value) {
                        import_var = Some(name.clone());
                        module_name = Some(mod_name);
                    }
                    if module_name.is_none() {
                        if let Expression::Call { arguments, .. } = value {
                            for arg in Self::effective_args(arguments) {
                                if let Some(mod_name) = self.resolve_require_module(arg) {
                                    import_var = Some(name.clone());
                                    module_name = Some(mod_name);
                                    break;
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }

        let _import_var = import_var?;
        let module_name = module_name?;

        // `export *` stands for the whole module, so nothing else may be in it: a
        // module that also exports a function, or calls one, lost that.
        let is_load = |value: &Expression| {
            self.resolve_require_module(value).is_some()
                || matches!(value, Expression::Call { arguments, .. }
                    if Self::effective_args(arguments)
                        .iter()
                        .any(|a| self.resolve_require_module(a).is_some()))
        };
        let mut loads = 0;
        for stmt in &meaningful {
            let value = match stmt {
                Statement::Let { value, .. }
                | Statement::Assign {
                    target: AssignTarget::Binding(_),
                    value,
                }
                | Statement::Expr(value) => value,
                _ => return None,
            };
            if is_load(value) {
                loads += 1;
            } else if !(self.is_object_keys_call(value)
                || (self.is_foreach_call(value) && self.copies_to_exports(value))
                || matches!(value, Expression::Value(Value::Binding(_))))
            {
                return None;
            }
        }
        if loads != 1 {
            return None;
        }

        // Check that there's an Object.keys assignment AND a forEach call
        let has_object_keys = meaningful.iter().any(|s| {
            let expr = match s {
                Statement::Assign { value: expr, .. } => expr,
                Statement::Let { value: expr, .. } => expr,
                Statement::Expr(expr) => expr,
                _ => return false,
            };
            self.is_object_keys_call(expr)
        });

        let has_foreach = meaningful.iter().any(|s| {
            let expr = match s {
                Statement::Assign { value: expr, .. } => expr,
                Statement::Let { value: expr, .. } => expr,
                Statement::Expr(expr) => expr,
                _ => return false,
            };
            self.is_foreach_call(expr)
        });

        if has_object_keys && has_foreach {
            return Some(Export::All {
                module: module_name,
            });
        }

        None
    }

    // Whether the callback of a `keys.forEach(callback)` is the one Babel writes for
    // `export * from`: it leaves the key `"default"` out. Any other loop over a
    // module's keys is the module's own code (color-convert builds its table so).
    pub(super) fn copies_to_exports(&self, foreach: &crate::ir::Expression) -> bool {
        use crate::ir::Expression;
        let Expression::Call { arguments, .. } = foreach else {
            return false;
        };
        arguments.iter().all(|a| match a {
            Expression::Function { id, .. } => {
                self.nested.says_default.contains(&id.0) || !self.inline_bodies.contains_key(&id.0)
            }
            _ => true,
        })
    }

    // Check if an expression is Object.keys(X) or X.keys(X)
    pub(super) fn is_object_keys_call(&self, expr: &crate::ir::Expression) -> bool {
        use crate::ir::{Expression, PropertyKey};

        if let Expression::Call { callee, .. } = expr {
            if let Expression::Member {
                property: PropertyKey::Ident(name),
                ..
            } = callee.as_ref()
            {
                return name == "keys";
            }
        }
        false
    }

    // Extract the source variable from Object.keys(SRC) or SRC.keys(SRC)
    pub(super) fn extract_object_keys_source(
        &self,
        expr: &crate::ir::Expression,
    ) -> Option<String> {
        use crate::ir::{Expression, PropertyKey, Value};

        if let Expression::Call { callee, arguments } = expr {
            if let Expression::Member {
                property: PropertyKey::Ident(name),
                ..
            } = callee.as_ref()
            {
                if name == "keys" {
                    // The argument to keys() is the source object
                    let args = Self::effective_args(arguments);
                    if let Some(arg) = args.first() {
                        if let Expression::Value(Value::Binding(crate::ir::Binding::Variable(
                            var_name,
                        ))) = arg
                        {
                            return Some(var_name.name.clone());
                        }
                    }
                }
            }
        }
        None
    }

    // Check if an expression is X.forEach(callback)
    pub(super) fn is_foreach_call(&self, expr: &crate::ir::Expression) -> bool {
        use crate::ir::{Expression, PropertyKey};

        if let Expression::Call { callee, .. } = expr {
            if let Expression::Member {
                property: PropertyKey::Ident(name),
                ..
            } = callee.as_ref()
            {
                return name == "forEach";
            }
        }
        false
    }

    // Check if an expression is VAR.forEach(callback) where VAR matches the given variable name.
    pub(super) fn is_foreach_on_var(&self, expr: &crate::ir::Expression, var_name: &str) -> bool {
        use crate::ir::{Expression, PropertyKey, Value};

        if let Expression::Call { callee, .. } = expr {
            if let Expression::Member {
                object,
                property: PropertyKey::Ident(method),
                ..
            } = callee.as_ref()
            {
                if method == "forEach" {
                    if let Expression::Value(Value::Binding(crate::ir::Binding::Variable(name))) =
                        object.as_ref()
                    {
                        return name == var_name;
                    }
                }
            }
        }
        false
    }
}

#[cfg(test)]
mod getter_value_tests {
    use crate::ir::{BinaryOp, Binding, Constant, Expression, Statement, Value, Var, VarKind};
    use crate::transforms::{Codegen, CodegenOptions};

    fn var(name: &str) -> Expression {
        Expression::Value(Value::Binding(Binding::Variable(Var::from(
            name.to_string(),
        ))))
    }
    fn of(name: &str, key: &str) -> Expression {
        Expression::member(var(name), key)
    }
    fn call(callee: Expression, arguments: Vec<Expression>) -> Expression {
        Expression::Call {
            callee: Box::new(callee),
            arguments,
        }
    }
    fn local(name: &str, value: Expression) -> Statement {
        Statement::Let {
            name: Var::from(name.to_string()),
            value,
            kind: VarKind::Const,
        }
    }
    fn value(body: &[Statement]) -> String {
        let codegen = Codegen::new(CodegenOptions::default());
        codegen.getter_value(body).unwrap_or_default()
    }

    #[test]
    fn a_getter_is_read_whole() {
        let give = |e: Expression| Statement::Return(Some(e));
        assert_eq!(value(&[give(of("a", "b"))]), "a.b");
        let path = Expression::constant(Constant::String("tslib".to_string()));
        let one = Expression::constant(Constant::Integer(1));
        let rest = Expression::member(call(of("obj", "f"), vec![one]), "default");
        assert_eq!(
            value(&[local("obj", call(var("require"), vec![path])), give(rest)]),
            "require(\"tslib\").f(1).default"
        );
        // Its local read twice, or a test before the return: called as it is.
        let twice = Expression::binary(BinaryOp::Add, of("a", "b"), of("a", "c"));
        assert_eq!(
            value(&[local("a", call(var("f"), vec![])), give(twice)]),
            "(() => {\nconst a = f();\n  return a.b + a.c;\n})()"
        );
        let test = Statement::If {
            condition: var("a"),
            then_body: vec![give(var("b"))],
            else_body: vec![],
        };
        assert_eq!(
            value(&[test, give(var("c"))]),
            "(() => {\nif (a) {\n    return b;\n  }\n  return c;\n})()"
        );
    }
}
