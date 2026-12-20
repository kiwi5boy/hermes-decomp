// Every name a body binds or refers to, for the naming passes' clash tests.
// (The capture sync that lived here renames by identity now: `slot_names`.)

use crate::ir::{AssignTarget, Binding, Statement, Visitor};
use std::collections::HashSet;

/// Every name a body binds or refers to.
pub(super) fn names_in(stmts: &[Statement]) -> HashSet<String> {
    let mut b = Bound(HashSet::new());
    let mut r = Refs(HashSet::new());
    for s in stmts {
        b.visit_statement(s);
        r.visit_statement(s);
    }
    b.0.extend(r.0);
    b.0
}

struct Refs(HashSet<String>);

impl<'a> Visitor<'a> for Refs {
    fn visit_assign_target(&mut self, t: &'a AssignTarget) {
        if let AssignTarget::Binding(Binding::Variable(n)) = t {
            self.0.insert(n.name.clone());
        }
        self.walk_assign_target(t);
    }
    fn visit_expression(&mut self, e: &'a crate::ir::Expression) {
        if let crate::ir::Expression::Value(crate::ir::Value::Binding(Binding::Variable(n))) = e {
            self.0.insert(n.name.clone());
        }
        self.walk_expression(e);
    }
}

struct Bound(HashSet<String>);

impl<'a> Visitor<'a> for Bound {
    fn visit_assign_target(&mut self, t: &'a AssignTarget) {
        if let AssignTarget::Binding(Binding::Variable(n)) = t {
            self.0.insert(n.name.clone());
        }
        self.walk_assign_target(t);
    }
    fn visit_binding_def(&mut self, name: &'a str) {
        self.0.insert(name.to_string());
    }
}
