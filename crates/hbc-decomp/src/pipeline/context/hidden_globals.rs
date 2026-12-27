//! The globals a module exports a value of its own under.
//!
//! `exports.setTimeout = (f, ms) => setTimeout(bind(f), ms)` prints as an
//! `export const setTimeout`, and the read inside it would be the export: the
//! function calls itself, and a read above the declaration throws. A global of
//! such a name prints as `globalThis.setTimeout` in that module.

use super::PipelineContext;
use crate::ir::expr::display::is_builtin_global;
use crate::ir::{AssignTarget, Constant, Expression, Statement, Value, Visitor};
use std::collections::{BTreeMap, BTreeSet};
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

impl PipelineContext {
    pub(super) fn hidden_globals_of(&self, factory: u32) -> Option<Arc<BTreeSet<String>>> {
        self.hidden_globals
            .get_or_init(|| {
                let mut all = BTreeMap::new();
                for factory in self.registry.function_to_module.keys() {
                    let mut named = Named(BTreeSet::new());
                    for s in self.all_ir.get(factory).into_iter().flatten() {
                        named.visit_statement(s);
                    }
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
