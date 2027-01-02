// Require call resolution, resolves require() calls to module IDs.

use super::is_dep_array_name;
use crate::analysis::metro::registry::{FactoryRoles, LoaderKind, MetroRegistry};
use crate::ir::{Expression, PropertyKey, Statement, Value};
use std::collections::{HashMap, HashSet};

pub(super) fn resolve_require_module(
    expr: &Expression,
    func_id: u32,
    registry: &MetroRegistry,
    reg_params: &HashMap<String, u32>,
    reg_props: &HashMap<String, (String, u32)>,
) -> Option<u32> {
    if let Expression::Call { callee, arguments } = expr {
        let is_require = match &**callee {
            Expression::Value(Value::Binding(crate::ir::Binding::Variable(name))) => {
                FactoryRoles::matches_require_loader_name(name)
            }
            Expression::Value(Value::Parameter(idx)) if *idx == 1 => true,
            _ => false,
        };

        if is_require {
            // Argument is usually at index 0 (if pure) or 1 (if call with this)
            let arg_expr = if arguments.len() == 1 {
                Some(&arguments[0])
            } else if arguments.len() == 2 {
                Some(&arguments[1])
            } else {
                None
            };

            if let Some(arg) = arg_expr {
                // Sub-case 1.1: Constant Integer
                if let Expression::Value(Value::Constant(crate::ir::Constant::Integer(id))) = arg {
                    return Some(*id as u32);
                }

                // Sub-case 1.2: Register (Dynamic Require via Dependency Array)
                let reg_name = match arg {
                    Expression::Value(Value::Binding(crate::ir::Binding::Register(r))) => {
                        Some(format!("r{r}"))
                    }
                    Expression::Value(Value::Binding(crate::ir::Binding::Variable(n))) => {
                        Some(n.name.clone())
                    }
                    _ => None,
                };

                if let Some(r) = reg_name {
                    // Trace r to find the source property access
                    if let Some((base, idx)) = reg_props.get(&r) {
                        // Check if base is a parameter (argN) or named dependency array
                        let is_dep = is_dep_array_name(base, &FactoryRoles::from_param_count(7))
                            || is_dep_array_name(base, &FactoryRoles::from_param_count(5));
                        let param_idx = reg_params
                            .get(base)
                            .copied()
                            .or_else(|| FactoryRoles::extract_param_index(base));

                        if is_dep || param_idx.is_some_and(FactoryRoles::is_deps_idx) {
                            if let Some(module) = registry.get_module_for_function(func_id) {
                                let deps = module.indexed_dependencies();
                                if let Some(id) =
                                    crate::analysis::metro::dependency_at(&deps, *idx as usize)
                                {
                                    return Some(id);
                                }
                            }
                        }
                    }
                }

                // Sub-case 1.3: Member Expression (Direct dependency map lookup)
                if let Some(Expression::Member {
                    object,
                    property: PropertyKey::Index(idx),
                    ..
                }) = arg_expr
                {
                    let base_name = match &**object {
                        Expression::Value(Value::Binding(crate::ir::Binding::Register(r))) => {
                            Some(format!("r{r}"))
                        }
                        Expression::Value(Value::Binding(crate::ir::Binding::Variable(n))) => {
                            Some(n.name.clone())
                        }
                        Expression::Value(Value::Parameter(i)) => Some(format!("arg{i}")),
                        _ => None,
                    };
                    if let Some(base) = base_name {
                        let is_dep_array =
                            is_dep_array_name(&base, &FactoryRoles::from_param_count(7))
                                || is_dep_array_name(&base, &FactoryRoles::from_param_count(5));
                        let param_idx = FactoryRoles::extract_param_index(&base)
                            .or_else(|| reg_params.get(&base).copied());
                        if is_dep_array || param_idx.is_some_and(FactoryRoles::is_deps_idx) {
                            if let Some(module) = registry.get_module_for_function(func_id) {
                                let deps = module.indexed_dependencies();
                                if let Some(id) =
                                    crate::analysis::metro::dependency_at(&deps, *idx as usize)
                                {
                                    return Some(id);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    None
}

// The modules a function loads through two loaders, each as the loader's argument reads
// (`dependencyMap[0]`). `require` gives all of a module's exports and `importDefault` its
// default one, so the two values are not one variable named after the module.
pub(super) struct TwoLoaders(HashSet<String>);

impl TwoLoaders {
    pub(super) fn of(stmts: &[Statement]) -> Self {
        let mut first: HashMap<String, LoaderKind> = HashMap::new();
        let mut two = HashSet::new();
        for stmt in stmts {
            let (Statement::Assign { value, .. } | Statement::Let { value, .. }) = stmt else {
                continue;
            };
            if let Some((by, what)) = loader_and_argument(value) {
                if *first.entry(what.clone()).or_insert(by) != by {
                    two.insert(what);
                }
            }
        }
        Self(two)
    }

    // What a variable holding `value`, a load of the module `name`, is called.
    pub(super) fn name_for(&self, value: &Expression, name: String) -> String {
        match loader_and_argument(value) {
            Some((by, what)) if self.0.contains(&what) => by.binding_name(name),
            _ => name,
        }
    }
}

fn loader_and_argument(value: &Expression) -> Option<(LoaderKind, String)> {
    let Expression::Call { callee, arguments } = value else {
        return None;
    };
    let by = match &**callee {
        Expression::Value(Value::Binding(crate::ir::Binding::Variable(name))) => {
            FactoryRoles::loader_kind(name)?
        }
        Expression::Value(Value::Parameter(idx)) => {
            FactoryRoles::loader_kind(&format!("arg{idx}"))?
        }
        _ => return None,
    };
    Some((by, arguments.last()?.to_string()))
}

// Extract module ID from a require() call expression.
// Matches patterns like:
// - require(123)
// - require(arg1, 123)  // with this pointer
pub(super) fn extract_require_module_id(expr: &Expression) -> Option<u32> {
    match expr {
        // Direct call: require(n) or _interopDefault(require(n))
        Expression::Call { callee, arguments } => {
            let is_require = is_require_callee(callee);
            let is_interop = is_interop_callee(callee);

            if is_require && arguments.len() == 1 {
                extract_module_id_from_arg(&arguments[0])
            } else if is_require && arguments.len() == 2 {
                extract_module_id_from_arg(&arguments[1])
            } else if is_interop && !arguments.is_empty() {
                for arg in arguments {
                    if let Some(id) = extract_require_module_id(arg) {
                        return Some(id);
                    }
                }
                None
            } else {
                None
            }
        }
        _ => None,
    }
}

// Check if callee is a require function
fn is_require_callee(callee: &Expression) -> bool {
    match callee {
        Expression::Value(Value::Binding(crate::ir::Binding::Variable(name))) => {
            FactoryRoles::matches_require_loader_name(name) || name.starts_with("require_")
        }
        Expression::Value(Value::Parameter(idx)) => *idx == 1,
        _ => false,
    }
}

// Check if callee is an interop default wrapper
fn is_interop_callee(callee: &Expression) -> bool {
    match callee {
        Expression::Value(Value::Binding(crate::ir::Binding::Variable(name))) => {
            name.contains("interop") || name.contains("_interop")
        }
        _ => false,
    }
}

// Extract module ID from a call argument
fn extract_module_id_from_arg(arg: &Expression) -> Option<u32> {
    match arg {
        Expression::Value(Value::Constant(crate::ir::Constant::Integer(n))) => Some(*n as u32),
        Expression::Value(Value::Constant(crate::ir::Constant::String(s))) => s.parse::<u32>().ok(),
        Expression::Value(Value::Parameter(_idx)) => None,
        Expression::Member {
            object, property, ..
        } => {
            if let Expression::Value(Value::Binding(crate::ir::Binding::Variable(name))) =
                object.as_ref()
            {
                if is_dep_array_name(name, &FactoryRoles::from_param_count(7))
                    || is_dep_array_name(name, &FactoryRoles::from_param_count(5))
                {
                    if let crate::ir::PropertyKey::Index(_idx) = property {
                        return None;
                    }
                }
            }
            None
        }
        _ => None,
    }
}
