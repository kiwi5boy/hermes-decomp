use super::registry::{MetroModule, MetroRegistry};
use crate::ir::{Binding, Expression, Statement, Value};
use std::collections::HashMap;

pub struct MetroDetector;

impl MetroDetector {
    // Metro uses `__d(undefined, factory, moduleId, dependencyMap)` to register modules.
    // The __d function is typically stored in a variable like `r0 = __r.__d`.
    pub fn analyze_statements(
        statements: &[Statement],
        registry: &mut MetroRegistry,
        param_counts: &HashMap<u32, u32>,
    ) {
        let mut reg_functions: HashMap<String, u32> = HashMap::new();
        let mut reg_arrays: HashMap<String, DepList> = HashMap::new();
        let mut reg_integers: HashMap<String, i64> = HashMap::new();

        for stmt in statements {
            Self::analyze_stmt(
                stmt,
                &mut reg_functions,
                &mut reg_arrays,
                &mut reg_integers,
                registry,
                param_counts,
            );
        }
    }

    fn analyze_stmt(
        stmt: &Statement,
        reg_functions: &mut HashMap<String, u32>,
        reg_arrays: &mut HashMap<String, DepList>,
        reg_integers: &mut HashMap<String, i64>,
        registry: &mut MetroRegistry,
        param_counts: &HashMap<u32, u32>,
    ) {
        match stmt {
            Statement::Assign { target, value } => {
                let var_name = match target {
                    crate::ir::AssignTarget::Binding(Binding::Register(r)) => Some(format!("r{r}")),
                    crate::ir::AssignTarget::Binding(Binding::Variable(n)) => Some(n.name.clone()),
                    _ => None,
                };

                if let Some(name) = var_name {
                    if let Expression::Function { id, .. } = value {
                        reg_functions.insert(name.clone(), id.0);
                    }
                    if let Some(deps) = extract_dep_list(value, Some(reg_integers)) {
                        reg_arrays.insert(name.clone(), deps);
                    }
                    if let Some(n) = extract_integer(value) {
                        reg_integers.insert(name.clone(), n);
                    }
                }

                Self::check_for_d_call(
                    value,
                    reg_functions,
                    reg_arrays,
                    reg_integers,
                    registry,
                    param_counts,
                );
            }
            // A bundle whose last statement registers a module returns the call.
            Statement::Expr(expr) | Statement::Return(Some(expr)) => {
                Self::check_for_d_call(
                    expr,
                    reg_functions,
                    reg_arrays,
                    reg_integers,
                    registry,
                    param_counts,
                );
            }
            Statement::If {
                then_body,
                else_body,
                ..
            } => {
                for s in then_body {
                    Self::analyze_stmt(
                        s,
                        reg_functions,
                        reg_arrays,
                        reg_integers,
                        registry,
                        param_counts,
                    );
                }
                for s in else_body {
                    Self::analyze_stmt(
                        s,
                        reg_functions,
                        reg_arrays,
                        reg_integers,
                        registry,
                        param_counts,
                    );
                }
            }
            Statement::While { body, .. } => {
                for s in body {
                    Self::analyze_stmt(
                        s,
                        reg_functions,
                        reg_arrays,
                        reg_integers,
                        registry,
                        param_counts,
                    );
                }
            }
            Statement::For { body, .. } => {
                for s in body {
                    Self::analyze_stmt(
                        s,
                        reg_functions,
                        reg_arrays,
                        reg_integers,
                        registry,
                        param_counts,
                    );
                }
            }
            Statement::Block(inner) => {
                for s in inner {
                    Self::analyze_stmt(
                        s,
                        reg_functions,
                        reg_arrays,
                        reg_integers,
                        registry,
                        param_counts,
                    );
                }
            }
            _ => {}
        }
    }

    fn check_for_d_call(
        expr: &Expression,
        reg_functions: &HashMap<String, u32>,
        reg_arrays: &HashMap<String, DepList>,
        reg_integers: &HashMap<String, i64>,
        registry: &mut MetroRegistry,
        param_counts: &HashMap<u32, u32>,
    ) {
        if let Expression::Call { callee, arguments } = expr {
            // Metro format: __d(undefined, factory, moduleId, deps)
            // Arguments: [0] = undefined/context, [1] = function, [2] = moduleId, [3] = deps
            // `deps` may be left out. `xs.reduce(fn, 0)` has that shape too, so
            // there the callee has to be `__d`.
            if arguments.len() == 4
                || (arguments.len() == 3
                    && crate::transforms::collapse_registry::callee_is_define(callee))
            {
                // Get function ID - either directly or via register/variable lookup
                let function_id = match &arguments[1] {
                    Expression::Function { id, .. } => Some(id.0),
                    Expression::Value(Value::Binding(Binding::Register(r))) => {
                        reg_functions.get(&format!("r{r}")).copied()
                    }
                    Expression::Value(Value::Binding(Binding::Variable(n))) => {
                        reg_functions.get(n.as_str()).copied()
                    }
                    _ => None,
                };

                // Get module ID - either directly or via register/variable lookup
                let module_id = match &arguments[2] {
                    e @ Expression::Value(Value::Constant(_)) => extract_integer(e),
                    Expression::Value(Value::Binding(Binding::Register(r))) => {
                        reg_integers.get(&format!("r{r}")).copied()
                    }
                    Expression::Value(Value::Binding(Binding::Variable(n))) => {
                        reg_integers.get(n.as_str()).copied()
                    }
                    _ => None,
                };

                // Get dependencies - either directly or via register/variable lookup
                let dependencies = match arguments.get(3) {
                    Some(deps @ Expression::Array { .. }) => {
                        extract_dep_list(deps, Some(reg_integers)).unwrap_or_default()
                    }
                    Some(Expression::Value(Value::Binding(Binding::Register(r)))) => reg_arrays
                        .get(&format!("r{r}"))
                        .cloned()
                        .unwrap_or_default(),
                    Some(Expression::Value(Value::Binding(Binding::Variable(n)))) => {
                        reg_arrays.get(n.as_str()).cloned().unwrap_or_default()
                    }
                    _ => DepList::default(),
                };

                // Register the module if we have function and module IDs
                if let (Some(func_id), Some(mod_id)) = (function_id, module_id) {
                    let mod_id = registry.intern_module_id(mod_id);
                    let dependency_slots = dependencies.slots.map(|slots| {
                        slots
                            .into_iter()
                            .map(|d| d.map(|d| registry.intern_module_id(d)))
                            .collect::<Vec<_>>()
                    });
                    if let Some(slots) = &dependency_slots {
                        let hole = slots.iter().position(Option::is_none);
                        if let Some(at) = hole {
                            log::debug!(
                                target: "depmap",
                                "module {mod_id}: null at {at}, {} entries after it",
                                slots[at..].iter().flatten().count()
                            );
                        }
                    }
                    let dependencies = dependencies
                        .ids
                        .into_iter()
                        .map(|d| registry.intern_module_id(d))
                        .collect();
                    let inferred_name = match &arguments[1] {
                        Expression::Function { name: Some(n), .. } if is_meaningful_name(n) => {
                            Some(n.clone())
                        }
                        _ => None,
                    };

                    let module = MetroModule {
                        module_id: mod_id,
                        function_id: func_id,
                        name: inferred_name,
                        dependencies,
                        dependency_slots,
                        exports: HashMap::new(),
                        // The factory's declared parameter count (this-excluded)
                        // determines the Metro convention (classic 4-param vs
                        // modern 7-param with importDefault/importAll).
                        roles: param_counts
                            .get(&func_id)
                            .map(|&n| {
                                crate::analysis::metro::registry::FactoryRoles::from_param_count(n)
                            })
                            .unwrap_or_else(
                                crate::analysis::metro::registry::FactoryRoles::standard,
                            ),
                        name_from_default_export: false,
                    };
                    registry.function_to_module.insert(func_id, mod_id);
                    registry.factories.insert(func_id, module.clone());
                    registry.modules.insert(mod_id, module);
                }
            }
        }
    }
}

// A module id, exactly. Most fit a u32, but react-native-worklets registers
// each worklet factory as a module keyed by its hash, which does not: cast to
// u32, all 1,447 of Expensify's saturated to one id and overwrote each other.
fn extract_integer(expr: &Expression) -> Option<i64> {
    match expr {
        Expression::Value(Value::Constant(crate::ir::Constant::Integer(n))) => i64::from(*n).into(),
        Expression::Value(Value::Constant(crate::ir::Constant::Number(n)))
            if n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_992.0 =>
        {
            Some(*n as i64)
        }
        _ => None,
    }
}

// A module's dependency array as the bundle gives it.
#[derive(Clone, Default)]
struct DepList {
    ids: Vec<i64>,
    // Every entry, `None` for the `null` Metro leaves where an optional package
    // is not installed. `None` as a whole when an entry could not be read.
    slots: Option<Vec<Option<i64>>>,
}

fn extract_dep_list(
    expr: &Expression,
    reg_integers: Option<&HashMap<String, i64>>,
) -> Option<DepList> {
    let Expression::Array { elements } = expr else {
        return None;
    };
    let mut list = DepList {
        ids: Vec::new(),
        slots: Some(Vec::with_capacity(elements.len())),
    };
    for e in elements {
        let id = e.as_ref().and_then(|e| {
            extract_integer(e).or_else(|| match e {
                Expression::Value(Value::Binding(Binding::Register(r))) => {
                    reg_integers?.get(&format!("r{r}")).copied()
                }
                Expression::Value(Value::Binding(Binding::Variable(n))) => {
                    reg_integers?.get(n.as_str()).copied()
                }
                _ => None,
            })
        });
        let null = matches!(
            e,
            Some(Expression::Value(Value::Constant(
                crate::ir::Constant::Null
            )))
        );
        list.ids.extend(id);
        if id.is_some() || null {
            if let Some(slots) = &mut list.slots {
                slots.push(id);
            }
        } else {
            list.slots = None;
        }
    }
    Some(list)
}

pub(crate) fn is_meaningful_name(name: &str) -> bool {
    // Reject purely numeric names
    if name.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    // Reject f1234 pattern (decompiler-generated function names)
    if name.starts_with('f') && name.len() > 1 && name[1..].chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    // Reject obviously generic names (shared core)
    if super::is_obviously_generic(name) {
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{Constant, FunctionId};

    // `__d(undefined, F<func>, <id>, [])`
    fn d_call(func: u32, id: Constant) -> Statement {
        let function = Expression::Function {
            id: FunctionId(func),
            name: None,
            is_arrow: false,
            is_async: false,
            is_generator: false,
            env: None,
        };
        Statement::Expr(Expression::Call {
            callee: Box::new(Expression::Value(Value::Binding(Binding::Variable(
                "__d".into(),
            )))),
            arguments: vec![
                Expression::Value(Value::Constant(Constant::Undefined)),
                function,
                Expression::Value(Value::Constant(id)),
                Expression::Array { elements: vec![] },
            ],
        })
    }

    #[test]
    fn worklet_modules_keyed_by_hash_stay_apart() {
        let stmts = vec![
            d_call(10, Constant::Integer(7)),
            d_call(11, Constant::Number(4_739_766_416.0)),
            d_call(12, Constant::Number(15_714_428_054.0)),
        ];
        let mut registry = MetroRegistry::new();
        MetroDetector::analyze_statements(&stmts, &mut registry, &HashMap::new());
        assert_eq!(registry.modules.len(), 3);
        let shown: Vec<i64> = [10, 11, 12]
            .iter()
            .map(|f| registry.display_id(registry.function_to_module[f]))
            .collect();
        assert_eq!(shown, vec![7, 4_739_766_416, 15_714_428_054]);
    }

    // `<callee>(<this>, F<func>, <id>)`: no dependency list.
    fn no_deps(callee: Expression, func: u32, id: i32) -> Statement {
        let Statement::Expr(Expression::Call { mut arguments, .. }) =
            d_call(func, Constant::Integer(id))
        else {
            unreachable!()
        };
        arguments.pop();
        Statement::Expr(Expression::Call {
            callee: Box::new(callee),
            arguments,
        })
    }

    #[test]
    fn a_module_without_a_dependency_list_is_found() {
        let global = |p: &str| Expression::Member {
            object: Box::new(Expression::Value(Value::Global)),
            property: crate::ir::PropertyKey::Ident(p.into()),
            optional: false,
        };
        let items = Expression::Value(Value::Binding(Binding::Variable("items".into())));
        let reduce = Expression::Member {
            object: Box::new(items),
            property: crate::ir::PropertyKey::Ident("reduce".into()),
            optional: false,
        };
        let stmts = vec![
            d_call(10, Constant::Integer(7)),
            no_deps(global("__d"), 11, 8),
            no_deps(reduce, 12, 0),
        ];
        let mut registry = MetroRegistry::new();
        MetroDetector::analyze_statements(&stmts, &mut registry, &HashMap::new());
        let mut found: Vec<u32> = registry.function_to_module.keys().copied().collect();
        found.sort_unstable();
        assert_eq!(found, vec![10, 11]);
        let module = &registry.modules[&registry.function_to_module[&11]];
        assert_eq!(registry.display_id(module.module_id), 8);
        assert!(module.dependencies.is_empty());
    }

    #[test]
    fn a_dependency_that_is_not_installed_keeps_its_place() {
        let int = |n| Some(Expression::Value(Value::Constant(Constant::Integer(n))));
        let null = Some(Expression::Value(Value::Constant(Constant::Null)));
        let list = |elements| extract_dep_list(&Expression::Array { elements }, None).unwrap();
        let got = list(vec![int(4), null.clone(), int(-2), int(9)]);
        assert_eq!(got.ids, vec![4, -2, 9]);
        assert_eq!(got.slots, Some(vec![Some(4), None, Some(-2), Some(9)]));
        let text = Some(Expression::Value(Value::Constant(Constant::String(
            "a".into(),
        ))));
        assert_eq!(list(vec![int(4), text]).slots, None);
    }
}
