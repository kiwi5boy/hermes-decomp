use crate::analysis::metro::registry::MetroRegistry;
use crate::ir::expr::display::{is_standard_builtin, is_standard_method};
use crate::ir::{Expression, PropertyKey, Value};
use std::collections::HashMap;

use super::traversal::{DefLookup, Definition};

// Index of function names to candidate function IDs.
// We keep all IDs because names are often duplicated in production bundles.
pub type FunctionNameIndex = HashMap<String, Vec<u32>>;

pub(super) fn resolve_callee(
    callee: &Expression,
    defs: DefLookup<'_>,
    value_defs: &HashMap<String, Expression>,
    metro_registry: &MetroRegistry,
    func_name_index: &FunctionNameIndex,
) -> Option<u32> {
    match callee {
        Expression::Value(Value::Binding(crate::ir::Binding::Variable(name))) => {
            if let Some(fid) = resolve_named_definition(name, defs, metro_registry, func_name_index)
            {
                return Some(fid);
            }
            // `const defineProperty = Object.defineProperty`: named after the
            // builtin it holds, not after the bundle's function.
            if value_defs
                .get(&name.name)
                .is_some_and(|value| is_builtins_own(value, defs))
            {
                return None;
            }
            // Fallback: check if variable name matches a known function name
            if let Some(fid) = resolve_unique_by_name(name, func_name_index) {
                return Some(fid);
            }
            None
        }
        Expression::Value(Value::Binding(crate::ir::Binding::Register(r))) => {
            let r_name = format!("r{r}");
            resolve_named_definition(&r_name, defs, metro_registry, func_name_index)
        }
        Expression::Function { id, .. } => Some(id.0),

        // Handle member access: obj.methodName()
        Expression::Member {
            object, property, ..
        } => {
            // First try to resolve via module registry
            if let Some(base_name) = get_base_name(object) {
                if let Some(def) = defs(&base_name) {
                    if let Definition::Module(mod_id) = def {
                        let prop_name = match property {
                            PropertyKey::String(s) | PropertyKey::Ident(s) => Some(s.as_str()),
                            _ => None,
                        };
                        if let Some(prop_name) = prop_name {
                            if let Some(module) = metro_registry.get_module(mod_id) {
                                if let Some(fid) = module.exports.get(prop_name) {
                                    return Some(*fid);
                                }
                            }
                        }
                    }
                }
            }
            if is_builtins_own(callee, defs) {
                return None;
            }
            // Fallback: check if property name matches a known function name
            let prop_name = match property {
                PropertyKey::String(s) | PropertyKey::Ident(s) => Some(s.as_str()),
                _ => None,
            };
            if let Some(name) = prop_name {
                if let Some(fid) = resolve_unique_by_name(name, func_name_index) {
                    return Some(fid);
                }
            }
            None
        }
        _ => None,
    }
}

// Resolve a variable or register key through the tracked definitions: a direct
// function id, a module default export, or a `globalThis.foo` property read whose
// name is unique in the bundle.
fn resolve_named_definition(
    key: &str,
    defs: DefLookup<'_>,
    metro_registry: &MetroRegistry,
    func_name_index: &FunctionNameIndex,
) -> Option<u32> {
    match defs(key)? {
        Definition::Function(fid) => Some(fid),
        Definition::Module(mod_id) => metro_registry
            .get_module(mod_id)
            .and_then(|m| m.exports.get("default"))
            .copied(),
        Definition::GlobalMember(prop) if is_standard_builtin(&prop) => None,
        Definition::GlobalMember(prop) => resolve_unique_by_name(&prop, func_name_index),
        _ => None,
    }
}

// Whether a member read gives one of the language's own functions, so that a
// function of the bundle with its name is another one: `Object.defineProperty`,
// `parseInt`, `text.split`. A global the bundle may define itself (a polyfilled
// `fetch`) is not, nor is a method of `this` or of a module.
fn is_builtins_own(member: &Expression, defs: DefLookup<'_>) -> bool {
    let Expression::Member {
        object,
        property: PropertyKey::String(name) | PropertyKey::Ident(name),
        ..
    } = member
    else {
        return false;
    };
    let base = get_base_name(object).and_then(|b| defs(&b));
    if is_global_object(object, base.as_ref()) {
        return is_standard_builtin(name);
    }
    if is_builtin_object(object, defs) {
        return true;
    }
    is_standard_method(name)
        && !matches!(object.as_ref(), Expression::Value(Value::This))
        && !matches!(base, Some(Definition::Module(_)))
}

fn is_global_object(e: &Expression, def: Option<&Definition>) -> bool {
    matches!(e, Expression::Value(Value::Global)) || matches!(def, Some(Definition::Global))
}

// `Object`, `Array.prototype`: a builtin or something read off one. Not the
// globals React Native's own code fills in (`ErrorUtils`, `navigator`, `Promise`):
// their methods are functions of the bundle.
fn is_builtin_object(e: &Expression, defs: DefLookup<'_>) -> bool {
    let builtin = |name: &str| is_standard_builtin(name) || matches!(name, "Intl" | "document");
    if let Expression::Member {
        object,
        property: PropertyKey::String(name) | PropertyKey::Ident(name),
        ..
    } = e
    {
        let base = get_base_name(object).and_then(|b| defs(&b));
        return if is_global_object(object, base.as_ref()) {
            builtin(name)
        } else {
            is_builtin_object(object, defs)
        };
    }
    match get_base_name(e).and_then(|b| defs(&b)) {
        Some(Definition::GlobalMember(name)) => builtin(&name),
        _ => false,
    }
}

fn resolve_unique_by_name(name: &str, func_name_index: &FunctionNameIndex) -> Option<u32> {
    match func_name_index.get(name) {
        Some(ids) if ids.len() == 1 => ids.first().copied(),
        _ => None,
    }
}

pub(super) fn get_base_name(expr: &Expression) -> Option<String> {
    match expr {
        Expression::Value(Value::Binding(crate::ir::Binding::Variable(name))) => {
            Some(name.name.clone())
        }
        Expression::Value(Value::Binding(crate::ir::Binding::Register(r))) => Some(format!("r{r}")),
        _ => None,
    }
}

// Extract a name hint from a call expression's callee to name the return value or parameters.
//
// Heuristic:
// - If the function name is verb-noun (e.g., `getEmail`, `fetchUser`), we extract the noun.
// - We strip common verb prefixes ("get", "fetch", "load", etc.).
// - This helps naming variables holding the result: `var email = getEmail();`
pub(super) fn extract_name_from_callee(callee: &Expression) -> Option<String> {
    // A spelling to read, not a variable: a `String`, so no `Var` is made.
    let name: String = match callee {
        Expression::Value(Value::Binding(crate::ir::Binding::Variable(name))) => name.name.clone(),
        Expression::Member {
            property: PropertyKey::String(prop),
            ..
        }
        | Expression::Member {
            property: PropertyKey::Ident(prop),
            ..
        } => prop.clone(),
        _ => return None,
    };

    // Strip common prefixes: get, fetch, load, read, find, create, make, build
    let prefixes = [
        "get",
        "fetch",
        "load",
        "read",
        "find",
        "create",
        "make",
        "build",
        "compute",
        "calculate",
    ];
    let lower = name.to_lowercase();

    for prefix in prefixes {
        if lower.starts_with(prefix) && name.len() > prefix.len() {
            let rest = &name[prefix.len()..];
            // Make sure next char was uppercase (camelCase) or underscore
            if let Some(stripped) = rest.strip_prefix('_') {
                return Some(stripped.to_string());
            } else if rest
                .chars()
                .next()
                .map(|c| c.is_uppercase())
                .unwrap_or(false)
            {
                // Convert first char to lowercase: Email -> email
                let mut chars = rest.chars();
                if let Some(first) = chars.next() {
                    return Some(first.to_lowercase().chain(chars).collect());
                }
            }
        }
    }

    // No prefix found, return as-is if it looks like a noun (not a verb pattern)
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::MetroRegistry;
    use crate::ir::{AssignTarget, PropertyKey, Statement};
    use std::collections::BTreeMap;

    // Top level functions call each other through the global object:
    // `r1 = globalThis.mid; r1(undefined, arg)`. The register callee must still
    // resolve to `mid` so the call graph links caller to callee.
    #[test]
    fn indirect_global_member_call_resolves() {
        // Caller body: r1 = globalThis.mid; r2 = r1(undefined, r0)
        let caller = vec![
            Statement::Assign {
                target: AssignTarget::Binding(crate::ir::Binding::Register(1)),
                value: Expression::Member {
                    object: Box::new(Expression::Value(Value::Global)),
                    property: PropertyKey::Ident("mid".into()),
                    optional: false,
                },
            },
            Statement::Assign {
                target: AssignTarget::Binding(crate::ir::Binding::Register(2)),
                value: Expression::Call {
                    callee: Box::new(Expression::Value(Value::Binding(
                        crate::ir::Binding::Register(1),
                    ))),
                    arguments: vec![
                        Expression::Value(Value::Constant(crate::ir::Constant::Undefined)),
                        Expression::Value(Value::Binding(crate::ir::Binding::Register(0))),
                    ],
                },
            },
        ];

        let mut functions: BTreeMap<u32, Vec<Statement>> = BTreeMap::new();
        functions.insert(0, caller);
        functions.insert(7, Vec::new()); // the callee `mid` has function id 7

        let mut name_index: FunctionNameIndex = HashMap::new();
        name_index.insert("mid".into(), vec![7]);

        let analysis = crate::analysis::run_ipa(&functions, &MetroRegistry::new(), &name_index);
        let callees = analysis.graph.calls.get(&0).cloned().unwrap_or_default();
        assert!(
            callees.contains(&7),
            "expected caller 0 to link to callee 7, got {callees:?}"
        );
    }

    // A property name that is not a unique function must not invent an edge.
    #[test]
    fn indirect_global_member_ambiguous_name_does_not_resolve() {
        let caller = vec![
            Statement::Assign {
                target: AssignTarget::Binding(crate::ir::Binding::Register(1)),
                value: Expression::Member {
                    object: Box::new(Expression::Value(Value::Global)),
                    property: PropertyKey::Ident("run".into()),
                    optional: false,
                },
            },
            Statement::Assign {
                target: AssignTarget::Binding(crate::ir::Binding::Register(2)),
                value: Expression::Call {
                    callee: Box::new(Expression::Value(Value::Binding(
                        crate::ir::Binding::Register(1),
                    ))),
                    arguments: vec![],
                },
            },
        ];
        let mut functions: BTreeMap<u32, Vec<Statement>> = BTreeMap::new();
        functions.insert(0, caller);

        let mut name_index: FunctionNameIndex = HashMap::new();
        name_index.insert("run".into(), vec![3, 4]); // two candidates, ambiguous

        let analysis = crate::analysis::run_ipa(&functions, &MetroRegistry::new(), &name_index);
        assert!(
            analysis
                .graph
                .calls
                .get(&0)
                .is_none_or(|c| !c.contains(&3) && !c.contains(&4)),
            "ambiguous name must not create a call edge"
        );
    }
}
