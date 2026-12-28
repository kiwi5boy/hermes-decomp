// A property read whose value nothing uses: `const { type, error } = e` with `type`
// unused, or `node.offsetHeight;`. hermesc keeps it, as it runs a getter and throws on a
// missing object, but its register is a dead store, which the cleanup would drop with the
// read. Which they are is known before anything is inlined (`unused_reads`); a pattern may
// take one, and what is left becomes a statement of its own (`keep_unused_reads`).
use crate::ir::{AssignTarget, Binding, Expression, PropertyKey, Statement, Value, Visitor};
use std::collections::BTreeSet;

// The registers given a property read and never read themselves.
pub fn unused_reads(statements: &[Statement]) -> BTreeSet<u32> {
    #[derive(Default)]
    struct Find {
        used: BTreeSet<u32>,
        read: BTreeSet<u32>,
        // Given something else as well.
        other: BTreeSet<u32>,
    }
    impl<'b> Visitor<'b> for Find {
        fn visit_statement(&mut self, s: &'b Statement) {
            if let Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(r)),
                value,
            } = s
            {
                if is_read(value) {
                    self.read.insert(*r);
                } else {
                    self.other.insert(*r);
                }
            }
            self.walk_statement(s);
        }
        fn visit_expression(&mut self, e: &'b Expression) {
            if let Expression::Value(Value::Binding(Binding::Register(r))) = e {
                self.used.insert(*r);
            }
            self.walk_expression(e);
        }
    }
    let mut find = Find::default();
    statements.iter().for_each(|s| find.visit_statement(s));
    (find.read.into_iter())
        .filter(|r| !find.used.contains(r) && !find.other.contains(r))
        .collect()
}

// Of `unused`, those still unread: a pass that folds two reads of one property may use the
// first's register for both.
pub fn keep_unused_reads(statements: &mut [Statement], unused: &BTreeSet<u32>) {
    if unused.is_empty() {
        return;
    }
    let still = unused_reads(statements);
    keep(statements, &unused.intersection(&still).copied().collect());
}

fn keep(statements: &mut [Statement], unused: &BTreeSet<u32>) {
    for s in statements {
        if let Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(r)),
            value,
        } = s
        {
            if unused.contains(r) && is_read(value) {
                *s = Statement::Expr(value.clone());
                continue;
            }
        }
        crate::ir::utils::map_nested_bodies_mut(s, |mut body| {
            keep(&mut body, unused);
            body
        });
    }
}

// A read that can run a getter or throw: not one of a string's or a number's methods, nor
// of `arguments`. `X.prototype` is what `new X` reads for the object it makes, and a read
// of the global object is a global's own.
pub(crate) fn is_read(e: &Expression) -> bool {
    let Expression::Member {
        object, property, ..
    } = e
    else {
        return false;
    };
    let plain = matches!(
        object.as_ref(),
        Expression::Value(Value::Global | Value::Arguments | Value::Constant(_))
            | Expression::TemplateLiteral { .. }
    );
    let prototype =
        matches!(property, PropertyKey::Ident(p) | PropertyKey::String(p) if p == "prototype");
    !plain && !prototype
}

// Whether working out `e` reads a property anywhere in it.
pub(crate) fn reads_property(e: &Expression) -> bool {
    struct Find(bool);
    impl<'b> Visitor<'b> for Find {
        fn visit_expression(&mut self, e: &'b Expression) {
            self.0 |= is_read(e);
            self.walk_expression(e);
        }
    }
    let mut find = Find(false);
    find.visit_expression(e);
    find.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::Constant;

    fn set(r: u32, value: Expression) -> Statement {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(r)),
            value,
        }
    }

    #[test]
    fn an_unused_read_is_a_statement() {
        let arg = || Expression::Value(Value::Parameter(0));
        let text = Expression::Value(Value::Constant(Constant::String("a".into())));
        let mut body = vec![
            set(1, Expression::member(arg(), "type")),
            set(2, Expression::member(arg(), "error")),
            set(3, Expression::member(text, "concat")),
            set(4, Expression::member(arg(), "prototype")),
            Statement::Return(Some(Expression::register(2))),
        ];
        let unused = unused_reads(&body);
        assert_eq!(unused, BTreeSet::from([1]));
        keep_unused_reads(&mut body, &unused);
        assert_eq!(body[0], Statement::Expr(Expression::member(arg(), "type")));
        assert!(matches!(body[1], Statement::Assign { .. }));
        // Used since it was found.
        let mut body = vec![
            set(1, Expression::member(arg(), "type")),
            Statement::Return(Some(Expression::register(1))),
        ];
        keep_unused_reads(&mut body, &unused);
        assert!(matches!(body[0], Statement::Assign { .. }));
    }
}
