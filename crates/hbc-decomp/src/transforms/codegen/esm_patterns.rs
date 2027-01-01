use super::esm_lines::{Export, Import};
use super::{is_exports_like, Codegen, DescriptorInfo};
use crate::analysis::metro::registry::LoaderKind;
use crate::util::sanitize_identifier;

impl Codegen {
    // Try to extract an import statement from a value expression.
    //
    // Local bindings are always sanitized to valid JS identifiers (e.g.
    // Metro names like `get ActivityIndicator` → `get_ActivityIndicator`) so
    // they match `Binding::Variable` Display / body codegen.
    pub(super) fn try_import_from_expr(
        &self,
        var_name: &str,
        value: &crate::ir::Expression,
    ) -> Option<Import> {
        use crate::ir::Expression;

        let local = sanitize_identifier(var_name);
        if local.is_empty() {
            return None;
        }

        // A member of `importDefault(N)` is one of the default export, and no import.
        let exports_of = |e: &Expression| {
            self.resolve_load(e)
                .filter(|load| load.by != LoaderKind::ImportDefault)
        };

        // Pattern 1: require(N) or arg1(dependencyMap[N]) -> import var from "ModName"
        if let Some(load) = self.resolve_load(value) {
            return Some(Import::whole(&local, &load.name, Some(load.id)).loaded_by(load.by));
        }

        // Pattern 2: require(N).prop or arg1(dependencyMap[N]).prop -> import { prop as var } from "ModName"
        if let Expression::Member {
            object, property, ..
        } = value
        {
            if let Some(load) = exports_of(object) {
                let prop = crate::ir::expr::display::format_key(property);
                return Some(Import::named(&prop, &local, &load.name, Some(load.id)));
            }
        }

        // Pattern 3: wrapper(require(N)) -> import var from "ModName"
        // Handles _interopDefault, _interopRequireDefault, or any wrapper function around require
        if let Expression::Call { arguments, .. } = value {
            for arg in Self::effective_args(arguments) {
                if let Some(load) = self.resolve_load(arg) {
                    let import = Import::whole(&local, &load.name, Some(load.id));
                    return Some(import.loaded_by(load.by));
                }
            }
        }

        // Pattern 4: wrapper(require(N)).prop -> import { prop as var } from "ModName"
        if let Expression::Member {
            object, property, ..
        } = value
        {
            if let Expression::Call { arguments, .. } = object.as_ref() {
                for arg in Self::effective_args(arguments) {
                    if let Some(load) = exports_of(arg) {
                        let prop = crate::ir::expr::display::format_key(property);
                        return Some(Import::named(&prop, &local, &load.name, Some(load.id)));
                    }
                }
            }
        }

        None
    }

    // Try to detect a side-effect import from a bare expression statement.
    // e.g. `require(N)` or `arg1(dependencyMap[N])` as a standalone statement.
    pub(super) fn try_side_effect_import(&self, expr: &crate::ir::Expression) -> Option<Import> {
        if let Some(mod_name) = self.resolve_require_module(expr) {
            return Some(Import::bare(&mod_name));
        }
        None
    }

    // Try to detect Object.defineProperty(exports, "name", { get: ... }) export patterns.
    // Try to convert defineProperty(exports, "name", descriptor) to ESM export.
    // Uses descriptor_vars map to resolve variable-held descriptors.
    pub(super) fn try_define_property_export_with_descriptors(
        &self,
        expr: &crate::ir::Expression,
        descriptor_vars: &std::collections::HashMap<String, DescriptorInfo>,
    ) -> Option<Export> {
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

        // Determine the argument layout:
        // Layout A (3 args): defineProperty(exports, "name", descriptor)
        //   - when effective_args stripped the undefined this-arg
        // Layout B (4 args): defineProperty(this, exports, "name", descriptor)
        //   - when the this-arg is Object/globalThis.Object (not undefined, so not stripped)
        let (target_idx, name_idx, desc_idx) = if args.len() == 3 {
            (0, 1, 2)
        } else if args.len() >= 4 {
            // Check if args[0] is exports-like (Layout A with extra args) or not (Layout B)
            let first_str = self.generate_expr(&args[0]);
            if is_exports_like(&first_str) {
                (0, 1, 2)
            } else {
                (1, 2, 3)
            }
        } else {
            return None;
        };

        // Target arg should be exports-like
        let target_str = self.generate_expr(&args[target_idx]);
        if !is_exports_like(&target_str) {
            return None;
        }

        // Name arg is the property name (string literal, or a simple variable
        // already holding a string, rare but seen after const folding gaps).
        let prop_name = match &args[name_idx] {
            Expression::Value(Value::Constant(Constant::String(s))) => s.clone(),
            Expression::Value(Value::Binding(crate::ir::Binding::Variable(n)))
                if crate::util::is_valid_identifier(n) && !n.starts_with("arg") =>
            {
                // Variable used as export name, only accept if it looks like a
                // real export identifier (not a generic register).
                n.name.clone()
            }
            _ => return None,
        };

        // Skip __esModule
        if prop_name == "__esModule" {
            return None;
        }

        // Try to extract the exported value from the descriptor
        let descriptor = &args[desc_idx];
        let value = self
            .resolve_descriptor_value(descriptor, descriptor_vars)
            .unwrap_or_else(|| "undefined".to_string());

        Some(if prop_name == "default" {
            Export::Default(value)
        } else if value == prop_name {
            // Avoid `export const X = X;` -- use `export { X }` instead
            Export::Local {
                local: value,
                name: prop_name,
            }
        } else {
            Export::Const {
                name: prop_name,
                value,
            }
        })
    }
}
