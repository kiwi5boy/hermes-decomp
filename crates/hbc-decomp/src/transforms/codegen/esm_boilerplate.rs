use super::Codegen;
use crate::analysis::metro::registry::{FactoryRoles, LoaderKind};
use crate::ir::Statement;

// A module a factory loads, and the loader it asks: `importDefault` gives the default export
// where `require` gives all of them.
pub(super) struct Load {
    pub(super) name: String,
    pub(super) id: i64,
    pub(super) by: LoaderKind,
}

impl Codegen {
    // Check if a statement is an interopDefault check (if(!X) {... default ...} else {... __esModule ...})
    pub(super) fn is_interop_default_check(&self, stmt: &Statement) -> bool {
        if let Statement::If {
            then_body,
            else_body,
            ..
        } = stmt
        {
            // Check if either branch references __esModule or .default
            let debug_str = format!("{stmt:?}");
            if debug_str.contains("__esModule") || debug_str.contains("esModule") {
                return true;
            }
            // Check if it's an interop wrapper: if(!X) { obj.default = X } else { X.__esModule }
            if then_body.len() <= 4 && else_body.len() <= 4 {
                let has_default = debug_str.contains("\"default\"");
                if has_default {
                    return true;
                }
            }
        }
        false
    }

    // Check if a statement is __esModule boilerplate
    pub(super) fn is_esmodule_boilerplate_stmt(&self, stmt: &Statement) -> bool {
        match stmt {
            Statement::Expr(expr) => self.is_esmodule_boilerplate_expr(expr),
            Statement::Assign { value, .. } => self.is_esmodule_boilerplate_expr(value),
            _ => false,
        }
    }

    // Skip the `undefined` this-argument that Hermes prepends to call arguments.
    pub(super) fn effective_args(arguments: &[crate::ir::Expression]) -> &[crate::ir::Expression] {
        if arguments.len() >= 2
            && matches!(
                &arguments[0],
                crate::ir::Expression::Value(crate::ir::Value::Constant(
                    crate::ir::Constant::Undefined
                ))
            )
        {
            return &arguments[1..];
        }
        arguments
    }

    // Which of Metro's loaders a callee is. The factory receives them as parameters, so one
    // appears under its role name, under the positional name when naming did not reach it,
    // or as the loader's own member (`require.importAll`). Not any method of a value by
    // that name: a nested function's second parameter is spelled `arg1` too, and protobuf's
    // `writer.tag(1, 2)` printed as an import of module 1. A bare parameter belongs to the
    // function it is in, which has its own: a library bundled inside a module gets its
    // own loader as `arg2` (Discord 10939's JSZip).
    pub(super) fn loader_of(callee: &crate::ir::Expression) -> Option<LoaderKind> {
        use crate::ir::{Binding, Expression, PropertyKey, Value};

        match callee {
            Expression::Value(Value::Binding(Binding::Variable(name))) => {
                FactoryRoles::loader_kind(name)
            }
            Expression::Member {
                property: PropertyKey::Ident(p) | PropertyKey::String(p),
                ..
            } => FactoryRoles::loader_kind(p),
            _ => None,
        }
    }

    // The name of the module a `require(N)` or `arg1(dependencyMap[N])` call loads.
    pub(super) fn resolve_require_module(&self, expr: &crate::ir::Expression) -> Option<String> {
        self.resolve_load(expr).map(|load| load.name)
    }

    // The same, where a member of the value is an export of the module. One of
    // `importDefault(N)` is a member of its default export.
    pub(super) fn resolve_exports_of(&self, expr: &crate::ir::Expression) -> Option<String> {
        let load = self.resolve_load(expr)?;
        (load.by != LoaderKind::ImportDefault).then_some(load.name)
    }

    // What a call of one of Metro's loaders loads. For an integer the argument is the
    // module's id; for `dependencyMap[idx]` the id comes from the factory's dependency array
    // (`dep_ids`), falling back to the raw index.
    pub(super) fn resolve_load(&self, expr: &crate::ir::Expression) -> Option<Load> {
        use crate::ir::{Constant, Expression, Value};

        let Expression::Call { callee, arguments } = expr else {
            return None;
        };
        // The callee has to be a loader. Accepting any turned every call whose argument
        // happened to be an integer or an indexed member into a require:
        // `atob(jwt.split(".")[1])` was printed as `require("module_1977")`, naming a
        // dependency the program never loads.
        let by = Self::loader_of(callee)?;
        let id_arg = Self::effective_args(arguments).first()?;
        let (name, id) = if let Expression::Value(Value::Constant(Constant::Integer(id))) = id_arg {
            let id = *id as u32;
            (self.lookup_module_name(id, true)?, id)
        } else {
            let idx = Self::extract_array_index(id_arg)?;
            let id = self.dep_ids.as_ref().and_then(|m| m.get(&idx).copied());
            (self.lookup_module_name(idx, false)?, id.unwrap_or(idx))
        };
        Some(Load {
            name,
            id: self.shown_id(id),
            by,
        })
    }

    // `import("./x" /* 12 */)`: the path the app wrote if it is known, or the module's name,
    // and the id every import has beside it.
    pub(super) fn dynamic_import(
        &self,
        callee: &crate::ir::Expression,
        arguments: &[crate::ir::Expression],
    ) -> Option<String> {
        use crate::ir::{Constant, Expression, Value, DYNAMIC_IMPORT};

        if !matches!(callee, Expression::Unknown { opcode, .. } if opcode == DYNAMIC_IMPORT) {
            return None;
        }
        let Some(Expression::Value(Value::Constant(Constant::Integer(id)))) = arguments.first()
        else {
            return None;
        };
        let id = *id as u32;
        let shown = self.shown_id(id);
        let name = match arguments.get(1) {
            Some(path) => self.generate_expr(path),
            None => match self.lookup_module_name(id, true) {
                Some(name) => format!("\"{name}\""),
                None => format!("\"module_{shown}\""),
            },
        };
        Some(format!("import({name} /* {shown} */)"))
    }

    // Whether two modules of the bundle print under this name.
    pub(super) fn is_shared_name(&self, name: &str) -> bool {
        let names = self.import_map.iter().flat_map(|names| names.values());
        names.filter(|n| *n == name).nth(1).is_some()
    }

    pub(crate) fn loads_module(&self, expr: &crate::ir::Expression) -> bool {
        self.resolve_load(expr).is_some()
    }

    // Extract the integer index from a member expression like `dependencyMap[0]`.
    // Handles both PropertyKey::Index(i64) and PropertyKey::Computed(Integer(N)).
    pub(super) fn extract_array_index(expr: &crate::ir::Expression) -> Option<u32> {
        use crate::ir::{Constant, Expression, PropertyKey, Value};

        match expr {
            Expression::Member {
                property: PropertyKey::Index(idx),
                ..
            } => Some(*idx as u32),
            Expression::Member {
                property: PropertyKey::Computed(key),
                ..
            } => {
                if let Expression::Value(Value::Constant(Constant::Integer(idx))) = key.as_ref() {
                    Some(*idx as u32)
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    // Look up a module name by ID. If `is_absolute_id` is true, treats id as a module ID.
    // If false, treats it as a dependency array index and looks up via dep_names.
    pub(super) fn lookup_module_name(&self, id: u32, is_absolute_id: bool) -> Option<String> {
        if !is_absolute_id {
            // Index-based lookup via dep_names
            if let Some(ref dep_map) = self.dep_names {
                if let Some(name) = dep_map.get(&id) {
                    if crate::analysis::metro::is_usable_module_specifier(name) {
                        return Some(name.clone());
                    }
                }
            }
            return None;
        }

        // Absolute module ID lookup. Must NOT consult `dep_names` (those keys are
        // dependency *indices* within a factory, not absolute Metro module ids).
        // Hoisted loads inject `loader(absId)`; probing dep_names would mis-name
        // any absId that collides with a small dep index.
        if let Some(ref imp_map) = self.import_map {
            if let Some(name) = imp_map.get(&id) {
                if crate::analysis::metro::is_usable_module_specifier(name) {
                    return Some(name.clone());
                }
            }
        }

        // Honest fallback: not a recovered name.
        Some(format!("module_{}", self.shown_id(id)))
    }

    // Check if an expression is __esModule boilerplate that should be skipped.
    pub(super) fn is_esmodule_boilerplate_expr(&self, expr: &crate::ir::Expression) -> bool {
        use crate::analysis::metro::registry::FactoryRoles;
        use crate::ir::{Constant, Expression, Value};

        // Pattern 1: Object.defineProperty(exports, "__esModule", ...)
        if let Expression::Call { callee, arguments } = expr {
            let callee_str = self.generate_expr(callee);
            if callee_str.contains("defineProperty") && arguments.len() >= 2 {
                // On the module's exports only: esbuild's `__toModule` marks the
                // object it returns, `x = defineProperty(copy, "__esModule", ..)`.
                if let Expression::Value(Value::Constant(Constant::String(s))) = &arguments[1] {
                    if s == "__esModule" && FactoryRoles::is_exports_value(&arguments[0]) {
                        return true;
                    }
                }
            }
        }

        // Pattern 2: Direct member access like exports.__esModule = true
        if let Expression::Member {
            property: crate::ir::PropertyKey::Ident(prop),
            ..
        } = expr
        {
            if prop == "__esModule" {
                return true;
            }
        }

        // Pattern 3: Assignments like Object2 = globalThis.Object (shallow check only)
        // Only check top-level variable/value, never recurse into function bodies
        if let Expression::Value(Value::Binding(crate::ir::Binding::Variable(name))) = expr {
            if name == "Object2" || name == "globalThisObject" {
                return true;
            }
        }

        false
    }

    // Check if an expression is an interop wrapper function definition.
    // These are boilerplate in ESM mode since imports already handle the unwrapping.
    pub(super) fn is_interop_wrapper_def(expr: &crate::ir::Expression) -> bool {
        if let crate::ir::Expression::Function {
            name: Some(name), ..
        } = expr
        {
            let n = name.to_lowercase();
            return n.contains("interop");
        }
        false
    }

    // Check if a Let/Assign defines a global alias (e.g. `const Object = globalThis.Object`).
    pub(crate) fn is_global_alias_def(name: &str, value: &crate::ir::Expression) -> bool {
        use crate::ir::{Expression, PropertyKey, Value};

        // Pattern 1: const X = globalThis.X (member access on globalThis/Global)
        if let Expression::Member {
            object,
            property: PropertyKey::Ident(prop),
            ..
        } = value
        {
            let is_global_obj = match object.as_ref() {
                Expression::Value(Value::Global) => true,
                Expression::Value(Value::Binding(crate::ir::Binding::Variable(v)))
                    if v == "globalThis" =>
                {
                    true
                }
                _ => false,
            };
            // Only the exact name is redundant: bare `Object` already resolves to
            // the global. `Object2 = globalThis.Object` binds a name its uses
            // are rendered with, so dropping the declaration left `Object2(...)`
            // referring to nothing. And only a built-in's: `cap = globalThis.cap`
            // holds what an app's own global was then (it may be set or
            // removed later), and one never set reads as `undefined`, where the
            // bare name throws.
            if is_global_obj
                && name == prop.as_str()
                && crate::ir::expr::display::is_builtin_global(name)
            {
                return true;
            }
        }

        // Only `globalThis.X` itself: `const captureStackTrace =
        // globalThis.Error.captureStackTrace` binds a name that is no global, and
        // dropping it left `captureStackTrace(...)` calling nothing (the same for
        // `prototype` and `valueOf` taken off a built-in).

        // Pattern 2: const X = globalThis (direct Global value). Only redundant
        // when X is a conventional global alias (window/self/global/globalThis),         // those are interchangeable with `globalThis`. For any other name, dropping
        // the binding is unsafe: the variable may be reused as a plain value (e.g.
        // `print = globalThis; print = print.print`), and removing its definition
        // leaves later uses referencing `undefined`.
        let is_global_alias_name = matches!(
            name,
            "window" | "self" | "global" | "globalThis" | "globalObject"
        );
        if is_global_alias_name {
            match value {
                Expression::Value(Value::Global) => return true,
                Expression::Value(Value::Binding(crate::ir::Binding::Variable(v)))
                    if v == "globalThis" =>
                {
                    return true
                }
                _ => {}
            }
        }

        false
    }
}

#[cfg(test)]
mod tests {
    use crate::analysis::metro::registry::LoaderKind;
    use crate::ir::{Expression, Value};
    use crate::transforms::Codegen;

    fn global(path: &[&str]) -> Expression {
        let mut e = Expression::Value(Value::Global);
        for p in path {
            e = Expression::member(e, p);
        }
        e
    }

    // A nested function's `arg1` is a value like any other: its methods load no
    // module. The loader's own interop member does.
    #[test]
    fn a_method_of_the_second_parameter_is_no_loader() {
        let arg1 =
            || Expression::Value(Value::Binding(crate::ir::Binding::Variable("arg1".into())));
        let loader = |e: Expression| Codegen::loader_of(&e);
        assert_eq!(loader(arg1()), Some(LoaderKind::Require));
        assert_eq!(loader(Expression::member(arg1(), "tag")), None);
        let all = Expression::member(arg1(), "importAll");
        assert_eq!(loader(all), Some(LoaderKind::ImportAll));
    }

    // Only `globalThis.X` bound as `X` is redundant: a name taken off a
    // built-in (`Error.captureStackTrace`) is no global of its own.
    #[test]
    fn a_member_of_a_builtin_is_no_global_alias() {
        assert!(Codegen::is_global_alias_def("Object", &global(&["Object"])));
        // An app's own global is a value read when the line runs.
        assert!(!Codegen::is_global_alias_def("cap", &global(&["cap"])));
        assert!(!Codegen::is_global_alias_def(
            "captureStackTrace",
            &global(&["Error", "captureStackTrace"])
        ));
        assert!(!Codegen::is_global_alias_def(
            "valueOf",
            &global(&["Boolean", "prototype", "valueOf"])
        ));
    }
}
