// What a statement or an expression reads and writes.

use crate::ir::{AssignTarget, Binding, Expression, Statement, Value};

// Whether a flat statement can change what a property read evaluates to: it
// calls something, constructs something, stores into a property or index,
// deletes one, or suspends. An array or object literal with no call inside
// does none of that, even though it counts as an effect elsewhere.
pub(super) fn stmt_may_write_memory(stmt: &Statement) -> bool {
    use crate::ir::Visitor;
    if matches!(stmt, Statement::Delete { .. }) {
        return true;
    }
    let mut c = MayWrite(false);
    c.visit_statement(stmt);
    c.0
}

struct MayWrite(bool);

impl<'a> crate::ir::Visitor<'a> for MayWrite {
    fn visit_expression(&mut self, e: &'a Expression) {
        if matches!(
            e,
            Expression::Call { .. }
                | Expression::New { .. }
                | Expression::Assignment { .. }
                | Expression::Await(_)
                | Expression::Yield { .. }
                | Expression::Unknown { .. }
                | Expression::Unary {
                    op: crate::ir::UnaryOp::Delete,
                    ..
                }
        ) {
            self.0 = true;
        }
        self.walk_expression(e);
    }
    fn visit_assign_target(&mut self, target: &'a AssignTarget) {
        if !matches!(target, AssignTarget::Binding(_)) {
            self.0 = true;
        }
        self.walk_assign_target(target);
    }
}

pub(super) fn assigned_variable_names(stmt: &Statement) -> Vec<String> {
    use crate::ir::Visitor;
    struct C(Vec<String>);
    impl<'a> Visitor<'a> for C {
        fn visit_assign_target(&mut self, target: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(name)) = target {
                self.0.push(name.name.clone());
            }
            self.walk_assign_target(target);
        }
        fn visit_binding_def(&mut self, name: &'a str) {
            self.0.push(name.to_string());
        }
    }
    let mut c = C(Vec::new());
    c.visit_statement(stmt);
    c.0
}

// Variables holding an object or array literal that nothing else has seen yet
// (`crate::ir::FreshObjects`, for names).
#[derive(Default)]
pub(crate) struct FreshLiterals(std::collections::HashSet<String>);

impl FreshLiterals {
    pub(crate) fn stores_to_shared(&self, stmt: &Statement) -> bool {
        let Statement::Assign {
            target: AssignTarget::Member { object, .. } | AssignTarget::Index { object, .. },
            ..
        } = stmt
        else {
            return matches!(stmt, Statement::Delete { .. });
        };
        !matches!(object, Expression::Value(Value::Binding(Binding::Variable(v))) if self.0.contains(&v.name))
    }

    pub(crate) fn step(&mut self, stmt: &Statement) {
        use crate::ir::Visitor;
        struct Escapes<'f>(&'f mut std::collections::HashSet<String>);
        impl<'a> Visitor<'a> for Escapes<'_> {
            fn visit_expression(&mut self, e: &'a Expression) {
                if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                    self.0.remove(&v.name);
                }
                self.walk_expression(e);
            }
            fn visit_assign_target(&mut self, target: &'a AssignTarget) {
                if let AssignTarget::Binding(Binding::Variable(v)) = target {
                    self.0.remove(&v.name);
                }
                self.walk_assign_target(target);
            }
        }
        let (name, value) = match stmt {
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(v)),
                value,
            } => (v, value),
            Statement::Let { name, value, .. } => (name, value),
            Statement::Assign { target, value } if !self.stores_to_shared(stmt) => {
                let mut escapes = Escapes(&mut self.0);
                escapes.visit_expression(value);
                if let AssignTarget::Index { key, .. } = target {
                    escapes.visit_expression(key);
                }
                return;
            }
            other => return Escapes(&mut self.0).visit_statement(other),
        };
        Escapes(&mut self.0).visit_expression(value);
        let literal = matches!(value, Expression::Object { .. } | Expression::Array { .. });
        if literal && name.slot.is_none() {
            self.0.insert(name.name.clone());
        } else {
            self.0.remove(&name.name);
        }
    }
}

// Whether a statement assigns a variable that closures share: any call may
// read or write it.
pub(crate) fn stores_captured_variable(stmt: &Statement) -> bool {
    use crate::ir::Visitor;
    struct C(bool);
    impl<'a> Visitor<'a> for C {
        fn visit_assign_target(&mut self, target: &'a AssignTarget) {
            if let AssignTarget::Binding(b) = target {
                self.0 |= match b {
                    Binding::Variable(v) => v.slot.is_some(),
                    Binding::ClosureVar { .. } => true,
                    Binding::Register(_) => false,
                };
            }
            self.walk_assign_target(target);
        }
    }
    let mut c = C(matches!(stmt, Statement::Let { name, .. } if name.slot.is_some()));
    c.visit_statement(stmt);
    c.0
}

pub(super) fn stmt_reads_variable(stmt: &Statement, name: &str) -> bool {
    use crate::ir::Visitor;
    struct C<'n>(&'n str, bool);
    impl<'a> Visitor<'a> for C<'_> {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(n))) = e {
                if n == self.0 {
                    self.1 = true;
                }
            }
            self.walk_expression(e);
        }
    }
    let mut c = C(name, false);
    c.visit_statement(stmt);
    c.1
}

pub(super) fn reads_property(expr: &Expression) -> bool {
    use crate::ir::Visitor;
    struct C(bool);
    impl<'a> Visitor<'a> for C {
        fn visit_expression(&mut self, e: &'a Expression) {
            if matches!(e, Expression::Member { .. }) {
                self.0 = true;
            }
            self.walk_expression(e);
        }
    }
    let mut c = C(false);
    c.visit_expression(expr);
    c.0
}

pub(super) fn expr_reads_variable(expr: &Expression, name: &str) -> bool {
    use crate::ir::Visitor;
    struct C<'n>(&'n str, bool);
    impl<'a> Visitor<'a> for C<'_> {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(n))) = e {
                if n == self.0 {
                    self.1 = true;
                }
            }
            self.walk_expression(e);
        }
    }
    let mut c = C(name, false);
    c.visit_expression(expr);
    c.1
}
