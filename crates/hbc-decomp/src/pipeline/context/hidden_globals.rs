//! The globals a module exports or declares a value of its own under.
//!
//! `exports.setTimeout = (f, ms) => setTimeout(bind(f), ms)` prints as an
//! `export const setTimeout`, and the read inside it would be the export: the
//! function calls itself, and a read above the declaration throws. A global of
//! such a name prints as `globalThis.setTimeout` in that module. So does one any
//! function of the module declares a variable under: Expensify's wrapper
//! `function requestAnimationFrame(cb)` called itself for the browser's, and
//! `typeof self` read a `const self = this`.

use super::PipelineContext;
use crate::ir::expr::display::is_builtin_global;
use crate::ir::{
    AssignTarget, Binding, Constant, Expression, PropertyKey, Statement, Value, Visitor,
};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;

// The properties the factory sets on something that is not the global object,
// and the names it passes to a call (`Object.defineProperty(exports, "fetch", ...)`).
// Wider than its exports; an extra name only prints in the longer form.
struct Named(BTreeSet<String>);

impl Named {
    fn add(&mut self, name: &str) {
        if name != "undefined" && is_builtin_global(name) {
            self.0.insert(name.to_string());
        }
    }
}

fn is_global_object(e: &Expression) -> bool {
    match e {
        Expression::Value(Value::Global) => true,
        Expression::Value(Value::Binding(crate::ir::Binding::Variable(v))) => v == "globalThis",
        _ => false,
    }
}

impl<'a> Visitor<'a> for Named {
    fn visit_statement(&mut self, s: &'a Statement) {
        if let Statement::Assign {
            target:
                AssignTarget::Member {
                    object,
                    property: name,
                    ..
                },
            ..
        } = s
        {
            if !is_global_object(object) {
                self.add(name);
            }
        }
        self.walk_statement(s);
    }

    fn visit_expression(&mut self, e: &'a Expression) {
        if let Expression::Call { arguments, .. } = e {
            for a in arguments {
                if let Expression::Value(Value::Constant(Constant::String(name))) = a {
                    self.add(name);
                }
            }
        }
        self.walk_expression(e);
    }
}

// The variables a body declares or sets, and the functions it creates.
struct Declared<'n> {
    named: &'n mut Named,
    functions: Vec<u32>,
}

impl Declared<'_> {
    // `Map = globalThis.Map` is the global itself, and prints as nothing.
    fn bound(&mut self, name: &str, value: Option<&Expression>) {
        let itself = value.is_some_and(|v| {
            matches!(v, Expression::Member { object, property: PropertyKey::Ident(p), .. }
                if p == name && is_global_object(object))
        });
        if !itself && name != "globalThis" {
            self.named.add(name);
        }
    }
}

impl<'a> Visitor<'a> for Declared<'_> {
    fn visit_statement(&mut self, s: &'a Statement) {
        match s {
            Statement::Let { name, value, .. } => self.bound(name, Some(value)),
            Statement::Class { name, .. } => self.bound(name, None),
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(name)),
                value,
            } => {
                self.bound(name, Some(value));
                self.visit_expression(value);
                return;
            }
            _ => {}
        }
        self.walk_statement(s);
    }

    fn visit_assign_target(&mut self, t: &'a AssignTarget) {
        if let AssignTarget::Binding(Binding::Variable(name)) = t {
            self.bound(name, None);
        }
        self.walk_assign_target(t);
    }

    fn visit_expression(&mut self, e: &'a Expression) {
        if let Expression::Function { id, .. } = e {
            self.functions.push(id.0);
        }
        self.walk_expression(e);
    }
}

impl PipelineContext {
    // The names the functions of the module declare, its factory's included.
    fn declared_in_module(&self, factory: u32, named: &mut Named) {
        let mut seen = HashSet::from([factory]);
        let mut todo = vec![factory];
        while let Some(f) = todo.pop() {
            let mut d = Declared {
                named: &mut *named,
                functions: Vec::new(),
            };
            for s in self.all_ir.get(&f).into_iter().flatten() {
                d.visit_statement(s);
            }
            todo.extend(d.functions.into_iter().filter(|g| seen.insert(*g)));
        }
    }

    pub(super) fn hidden_globals_of(&self, factory: u32) -> Option<Arc<BTreeSet<String>>> {
        self.hidden_globals
            .get_or_init(|| {
                let mut all = BTreeMap::new();
                for factory in self.registry.function_to_module.keys() {
                    let mut named = Named(BTreeSet::new());
                    for s in self.all_ir.get(factory).into_iter().flatten() {
                        named.visit_statement(s);
                    }
                    self.declared_in_module(*factory, &mut named);
                    if !named.0.is_empty() {
                        all.insert(*factory, Arc::new(named.0));
                    }
                }
                all
            })
            .get(&factory)
            .cloned()
    }
}
