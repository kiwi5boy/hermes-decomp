use crate::ir::{
    AssignTarget, BinaryOp, Binding, Constant, Expression, MutVisitor, Statement, Value, Visitor,
};
use crate::transforms::chain_access::{count_register_defs, count_register_uses};
use crate::transforms::inline::eval_order::{always_holds, copy_holds, Changing, Key};
use std::collections::{BTreeMap, BTreeSet};

// Propagates string concatenations across multiple assignments to reconstruct
// complete template literals.
//
// Example:
// ```javascript
// let r1 = "User ";
// let r2 = r1 + name;
// let r3 = r2 + " signed in.";
// console.log(r3);
// ```
// Becomes:
// ```javascript
// ...
// console.log(`User ${name} signed in.`);
// ```
//
// A string that reads a property or a captured slot is only copied up to what may change it:
// `s = "b" + o.x; o.x = 2; return s` returned the new `o.x`.
pub fn propagate_concatenation(
    mut stmts: Vec<Statement>,
    changing: Changing<'_>,
) -> Vec<Statement> {
    let (mut reads, mut sets) = (BTreeMap::new(), BTreeMap::new());
    for s in &stmts {
        count_register_uses(s, &mut reads);
        count_register_defs(s, &mut sets);
    }
    // A block printed in two branches sets and reads the register once in each.
    reads.retain(|r, n| *n > sets.get(r).copied().unwrap_or(1));
    let mut visitor = ConcatPropagator::new(changing, reads);
    visitor.visit_statement_list(&mut stmts);
    stmts
}

struct ConcatPropagator<'c> {
    changing: Changing<'c>,
    // The registers read more often than they are set: a join in one stays where it is.
    reads: BTreeMap<u32, usize>,
    // Maps a register to its current known TemplateLiteral state
    tracked_strings: BTreeMap<u32, Expression>,
    // Those of them a statement may change: each is asked about at every statement,
    // and a function can hold thousands of constant strings, which nothing changes.
    // One tracked no longer may still be here.
    changeable: BTreeSet<u32>,
}

impl<'c> ConcatPropagator<'c> {
    fn new(changing: Changing<'c>, reads: BTreeMap<u32, usize>) -> Self {
        Self {
            changing,
            reads,
            tracked_strings: BTreeMap::new(),
            changeable: BTreeSet::new(),
        }
    }

    fn track(&mut self, r: u32, template: Expression) {
        if always_holds(&template, self.changing) {
            self.changeable.remove(&r);
        } else {
            self.changeable.insert(r);
        }
        self.tracked_strings.insert(r, template);
    }

    // Whether copying `text` to the reads of `r` would join it more than once.
    fn joined_twice(&self, r: u32, text: &Expression) -> bool {
        matches!(text, Expression::TemplateLiteral { expressions, .. } if !expressions.is_empty())
            && self.reads.contains_key(&r)
    }

    fn build_template_literal(s: &str) -> Expression {
        Expression::TemplateLiteral {
            quasis: vec![s.to_string()],
            expressions: vec![],
        }
    }

    fn append_to_template(base: &Expression, addition: &Expression) -> Option<Expression> {
        if let Expression::TemplateLiteral {
            quasis,
            expressions,
        } = base
        {
            let mut new_quasis = quasis.clone();
            let mut new_exprs = expressions.clone();

            match addition {
                Expression::Value(Value::Constant(Constant::String(s))) => {
                    // Append to the last quasi
                    if let Some(last) = new_quasis.last_mut() {
                        last.push_str(s);
                    } else {
                        new_quasis.push(s.clone());
                    }
                }
                _ => {
                    // Add as a new expression
                    new_exprs.push(addition.clone());
                    new_quasis.push(String::new()); // Followed by an empty quasi
                }
            }

            Some(Expression::TemplateLiteral {
                quasis: new_quasis,
                expressions: new_exprs,
            })
        } else {
            None
        }
    }

    // Drop what is known of the registers `stmt` assigns, and the templates
    // that read them.
    fn forget_assigned_in(&mut self, stmt: &Statement) {
        struct Assigned(BTreeSet<u32>);
        impl<'a> Visitor<'a> for Assigned {
            fn visit_assign_target(&mut self, t: &'a AssignTarget) {
                if let AssignTarget::Binding(Binding::Register(r)) = t {
                    self.0.insert(*r);
                }
                self.walk_assign_target(t);
            }
        }
        struct Reads<'s>(&'s BTreeSet<u32>, bool);
        impl<'a> Visitor<'a> for Reads<'_> {
            fn visit_expression(&mut self, e: &'a Expression) {
                self.1 |= ConcatPropagator::get_register(e).is_some_and(|r| self.0.contains(&r));
                self.walk_expression(e);
            }
        }
        if self.tracked_strings.is_empty() {
            return;
        }
        let mut assigned = Assigned(BTreeSet::new());
        assigned.visit_statement(stmt);
        self.tracked_strings.retain(|r, template| {
            let mut reads = Reads(&assigned.0, assigned.0.contains(r));
            reads.visit_expression(template);
            !reads.1
        });
    }

    fn get_register(expr: &Expression) -> Option<u32> {
        if let Expression::Value(Value::Binding(Binding::Register(r))) = expr {
            Some(*r)
        } else {
            None
        }
    }

    fn is_string_or_template(expr: &Expression) -> bool {
        matches!(
            expr,
            Expression::TemplateLiteral { .. }
                | Expression::Value(Value::Constant(Constant::String(_)))
        )
    }

    fn expr_to_template_base(expr: &Expression) -> Expression {
        match expr {
            Expression::TemplateLiteral { .. } => expr.clone(),
            Expression::Value(Value::Constant(Constant::String(s))) => {
                Self::build_template_literal(s)
            }
            _ => Expression::TemplateLiteral {
                quasis: vec![String::new(), String::new()],
                expressions: vec![expr.clone()],
            },
        }
    }
}

impl MutVisitor for ConcatPropagator<'_> {
    fn visit_statement_list(&mut self, stmts: &mut Vec<Statement>) {
        // We process top-down linearly to follow data flow. A nested list
        // starts from what held before its statement, and what it tracks stays
        // in it: the `else` of an `if` does not run after the `then`
        // (react-native-svg's `if (cmd === "S") cmd = "C"; else if (cmd ===
        // "T")` compared `"C"` with `"T"`).
        let before = (self.tracked_strings.clone(), self.changeable.clone());
        for stmt in stmts.iter_mut() {
            let changing = self.changing;
            let mut ended = Vec::new();
            let tracked = &mut self.tracked_strings;
            self.changeable.retain(|r| {
                let Some(template) = tracked.get(r) else {
                    return false;
                };
                let (here, after) = copy_holds(Key::Register(*r), template, stmt, changing);
                if here && !after {
                    ended.push(*r);
                }
                if !here {
                    tracked.remove(r);
                }
                here
            });
            let set = match &*stmt {
                Statement::Assign {
                    target: AssignTarget::Binding(Binding::Register(r)),
                    ..
                } => Some(*r),
                _ => None,
            };
            self.visit_statement(stmt);
            for r in ended {
                if set != Some(r) {
                    self.tracked_strings.remove(&r);
                }
            }
        }
        (self.tracked_strings, self.changeable) = before;
    }

    fn visit_statement(&mut self, stmt: &mut Statement) {
        match stmt {
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(r)),
                value,
            } => {
                // First, try replacing variables inside the value using walk_expression
                self.walk_expression(value);

                // Now analyze if this assignment creates or extends a tracked string
                match &*value {
                    Expression::Value(Value::Constant(Constant::String(s))) => {
                        // Starts a string chain
                        self.track(*r, Self::build_template_literal(s));
                    }
                    Expression::Binary {
                        op: BinaryOp::Add,
                        left,
                        right,
                    } => {
                        // Check if either side guarantees this is a string concatenation
                        if Self::is_string_or_template(left) || Self::is_string_or_template(right) {
                            let base = Self::expr_to_template_base(left);
                            if let Some(new_tmpl) = Self::append_to_template(&base, right) {
                                // Copied into every read of `r`: a call or a
                                // `yield` inside would run once per read.
                                if new_tmpl.has_side_effects() || self.joined_twice(*r, &new_tmpl) {
                                    self.tracked_strings.remove(r);
                                } else {
                                    self.track(*r, new_tmpl.clone());
                                }
                                *value = new_tmpl; // Update AST inline
                            } else {
                                self.tracked_strings.remove(r);
                            }
                        } else {
                            self.tracked_strings.remove(r);
                        }
                    }
                    Expression::TemplateLiteral { .. }
                        if !value.has_side_effects() && !self.joined_twice(*r, value) =>
                    {
                        // Re-assignment of a tracked template literal
                        self.track(*r, value.clone());
                    }
                    _ => {
                        // Destroy tracking for this register
                        self.tracked_strings.remove(r);
                    }
                }
            }
            Statement::Assign { target, value } => {
                self.visit_assign_target(target);
                self.walk_expression(value);
            }
            // Control-flow barriers: a string assigned inside a branch/loop must
            // NOT be assumed to hold after the merge (it is conditional). Recurse
            // to propagate within the branch, then drop all tracking so nothing
            // leaks past the join (this fixed `x = x ?? "anon"` becoming "anon").
            Statement::If { .. } => {
                self.walk_statement(stmt);
                self.tracked_strings.clear();
            }
            // Its body runs once, in order: only what it assigns is unknown
            // after it.
            Statement::Block(_) => {
                self.forget_assigned_in(stmt);
                self.walk_statement(stmt);
            }
            // A loop's body also runs after itself, a `case` after the one it
            // falls out of, a `catch` after part of its `try`: what any of them
            // assigns is not known to hold where it starts.
            Statement::While { .. }
            | Statement::DoWhile { .. }
            | Statement::For { .. }
            | Statement::ForIn { .. }
            | Statement::ForOf { .. }
            | Statement::Switch { .. }
            | Statement::TryCatch { .. } => {
                self.forget_assigned_in(stmt);
                self.walk_statement(stmt);
                self.tracked_strings.clear();
            }
            _ => self.walk_statement(stmt),
        }
    }

    fn visit_expression(&mut self, expr: &mut Expression) {
        // Replace uses of the tracked string
        if let Some(r) = Self::get_register(expr) {
            if let Some(tmpl) = self.tracked_strings.get(&r) {
                *expr = tmpl.clone();
                return;
            }
        }

        self.walk_expression(expr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::Constant;

    // r1 = "S"; if (x) { r1 = "C" } else { if (r1 === "T") {} }
    #[test]
    fn a_string_set_in_one_arm_is_not_read_in_the_other() {
        let text = |s: &str| Expression::constant(Constant::String(s.to_string()));
        let is_t = Statement::If {
            condition: Expression::binary(BinaryOp::StrictEq, Expression::register(1), text("T")),
            then_body: vec![],
            else_body: vec![],
        };
        let set = |s: &str| Statement::assign_reg(1, text(s));
        let x = || Expression::Value(Value::Binding(Binding::Variable("x".into())));
        let out = propagate_concatenation(
            vec![Statement::If {
                condition: x(),
                then_body: vec![set("C")],
                else_body: vec![is_t.clone()],
            }],
            &|_| false,
        );
        let Statement::If { else_body, .. } = &out[0] else {
            panic!("{out:?}");
        };
        assert_eq!(format!("{:?}", else_body[0]), format!("{is_t:?}"));
        // A loop reads what its last round assigned.
        let out = propagate_concatenation(
            vec![
                set("S"),
                Statement::While {
                    condition: x(),
                    body: vec![is_t.clone(), set("C")],
                },
            ],
            &|_| false,
        );
        let Statement::While { body, .. } = &out[1] else {
            panic!("{out:?}");
        };
        assert_eq!(format!("{:?}", body[0]), format!("{is_t:?}"));
    }

    #[test]
    fn test_propagate_string_concat() {
        // r1 = "User "
        // r2 = r1 + x
        // r3 = r2 + " connected"
        // return r3

        let stmts = vec![
            Statement::assign_reg(
                1,
                Expression::constant(Constant::String("User ".to_string())),
            ),
            Statement::assign_reg(
                2,
                Expression::binary(
                    BinaryOp::Add,
                    Expression::register(1),
                    Expression::Value(Value::Binding(Binding::Variable("x".into()))),
                ),
            ),
            Statement::assign_reg(
                3,
                Expression::binary(
                    BinaryOp::Add,
                    Expression::register(2),
                    Expression::constant(Constant::String(" connected".to_string())),
                ),
            ),
            Statement::Return(Some(Expression::register(3))),
        ];

        let result = propagate_concatenation(stmts, &|_| false);

        // r3 should be replaced in the return statement
        if let Statement::Return(Some(Expression::TemplateLiteral {
            quasis,
            expressions,
        })) = &result[3]
        {
            assert_eq!(quasis, &vec!["User ".to_string(), " connected".to_string()]);
            assert_eq!(expressions.len(), 1);
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = &expressions[0] {
                assert_eq!(v, "x");
            } else {
                panic!("Expected variable x");
            }
        } else {
            panic!("Expected template literal in return array");
        }
    }
}
