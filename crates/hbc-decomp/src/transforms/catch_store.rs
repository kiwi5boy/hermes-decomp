// `catch (e) { failed = true; err = e; } if (failed) throw err;`: hermesc catches
// straight into the register `err` lives in, and that register prints as the
// `catch` parameter, which ends with the handler. The code after it then read
// what the register held before the `try`: `throw undefined`. Such a handler
// takes a parameter of its own and stores it first.

use crate::ir::{AssignTarget, Binding, Expression, Statement, Value, Visitor};
use std::collections::BTreeSet;

pub fn store_caught_registers(stmts: &mut Vec<Statement>) {
    let mut scan = Scan::default();
    for s in stmts.iter() {
        scan.visit_statement(s);
    }
    let read: BTreeSet<u32> = scan.params.intersection(&scan.read).copied().collect();
    if !read.is_empty() {
        let mut next = scan.max + 1;
        store(stmts, &read, &mut next);
    }
}

fn register(param: &str) -> Option<u32> {
    param.strip_prefix('r')?.parse().ok()
}

#[derive(Default)]
struct Scan {
    // The parameters of the handlers around this point.
    inside: Vec<u32>,
    params: BTreeSet<u32>,
    // Registers read outside every handler that catches into them.
    read: BTreeSet<u32>,
    max: u32,
}

impl<'a> Visitor<'a> for Scan {
    fn visit_statement(&mut self, s: &'a Statement) {
        if let Statement::TryCatch {
            try_body,
            catch_param: Some(param),
            catch_body,
            finally_body,
        } = s
        {
            if let Some(r) = register(param) {
                self.params.insert(r);
                self.max = self.max.max(r);
                for s in try_body.iter().chain(finally_body) {
                    self.visit_statement(s);
                }
                self.inside.push(r);
                for s in catch_body {
                    self.visit_statement(s);
                }
                self.inside.pop();
                return;
            }
        }
        self.walk_statement(s);
    }

    fn visit_expression(&mut self, e: &'a Expression) {
        if let Expression::Value(Value::Binding(Binding::Register(r))) = e {
            self.max = self.max.max(*r);
            if !self.inside.contains(r) {
                self.read.insert(*r);
            }
        }
        self.walk_expression(e);
    }

    fn visit_assign_target(&mut self, t: &'a AssignTarget) {
        if let AssignTarget::Binding(Binding::Register(r)) = t {
            self.max = self.max.max(*r);
        }
        self.walk_assign_target(t);
    }
}

fn store(stmts: &mut Vec<Statement>, read: &BTreeSet<u32>, next: &mut u32) {
    for s in stmts {
        crate::ir::map_nested_bodies_mut(s, |mut b| {
            store(&mut b, read, next);
            b
        });
        if let Statement::TryCatch {
            catch_param: Some(param),
            catch_body,
            ..
        } = s
        {
            let Some(r) = register(param).filter(|r| read.contains(r)) else {
                continue;
            };
            *param = format!("r{next}");
            catch_body.insert(
                0,
                Statement::Assign {
                    target: AssignTarget::Binding(Binding::Register(r)),
                    value: Expression::register(*next),
                },
            );
            *next += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caught(after: Option<u32>) -> Vec<Statement> {
        let read = |r| Statement::Throw(Expression::register(r));
        let mut out = vec![Statement::TryCatch {
            try_body: vec![],
            catch_param: Some("r3".into()),
            catch_body: vec![Statement::Expr(Expression::register(3))],
            finally_body: vec![],
        }];
        out.extend(after.map(read));
        out
    }

    #[test]
    fn a_caught_register_read_after_its_handler_is_stored() {
        let mut out = caught(Some(3));
        store_caught_registers(&mut out);
        let Statement::TryCatch {
            catch_param,
            catch_body,
            ..
        } = &out[0]
        else {
            panic!("no try");
        };
        assert_eq!(catch_param.as_deref(), Some("r4"));
        assert_eq!(catch_body.len(), 2);
        assert!(matches!(&catch_body[0], Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(3)), value,
        } if *value == Expression::register(4)));
    }

    #[test]
    fn one_read_only_in_its_handler_stays() {
        for after in [None, Some(5)] {
            let mut out = caught(after);
            store_caught_registers(&mut out);
            assert_eq!(out, caught(after));
        }
    }
}
