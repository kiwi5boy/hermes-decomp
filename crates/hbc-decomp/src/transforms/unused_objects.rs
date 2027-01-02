// The object a `new` passes its constructor, where the text never reads it. hermesc makes
// it with `CreateThis`, and an instruction after that names it in the bytecode and not in
// our text; where the constructor's body was inlined and makes its own object, or nothing
// picks between the two (`SelectObject`), `Object.create(C.prototype);` stood alone before
// `new C()`.
//
// Run once the live ranges are split, when a register holds one value, and before anything
// is propagated: a call the app wrote still has its callee in a register, so only
// `Object.create` as the builder writes it matches.

use crate::ir::{
    AssignTarget, Binding, Expression, PropertyKey, Statement, Terminator, Value, Visitor, CFG,
};
use std::collections::HashSet;

pub fn drop_unused_objects(cfg: &mut CFG) {
    let made = |s: &Statement| set_to(s, is_made_object);
    let objects = (cfg.blocks())
        .flat_map(|b| b.statements.iter().filter_map(made))
        .collect();
    let dropped = drop_unread(cfg, objects, made);
    // What `CreateThis` was given (HBC 96): `C.prototype`, read for it alone.
    let mut parents = HashSet::new();
    for s in &dropped {
        Registers(|r| {
            parents.insert(r);
        })
        .visit_statement(s);
    }
    drop_unread(cfg, parents, |s| set_to(s, is_prototype_read));
}

// Drop the statements that give one of `registers`, as `sets` tells, when nothing reads it.
fn drop_unread(
    cfg: &mut CFG,
    mut registers: HashSet<u32>,
    sets: impl Fn(&Statement) -> Option<u32>,
) -> Vec<Statement> {
    if registers.is_empty() {
        return Vec::new();
    }
    let mut reads = Registers(|r| {
        registers.remove(&r);
    });
    for block in cfg.blocks() {
        for s in &block.statements {
            reads.visit_statement(s);
        }
        match &block.terminator {
            Terminator::Return(Some(e)) | Terminator::Throw(e) => reads.visit_expression(e),
            Terminator::Branch { condition, .. } => reads.visit_expression(condition),
            Terminator::Switch { value, cases, .. } => {
                reads.visit_expression(value);
                cases.iter().for_each(|(c, _)| reads.visit_expression(c));
            }
            _ => {}
        }
    }
    let mut dropped = Vec::new();
    if registers.is_empty() {
        return dropped;
    }
    for block in cfg.blocks_mut() {
        let gone = |s: &mut Statement| sets(s).is_some_and(|r| registers.contains(&r));
        dropped.extend(block.statements.extract_if(.., gone));
    }
    dropped
}

// The register a statement gives a value that `is` holds of.
fn set_to(s: &Statement, is: impl Fn(&Expression) -> bool) -> Option<u32> {
    match s {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(r)),
            value,
        } if is(value) => Some(*r),
        _ => None,
    }
}

// Every register an expression reads.
struct Registers<F: FnMut(u32)>(F);

impl<'b, F: FnMut(u32)> Visitor<'b> for Registers<F> {
    fn visit_expression(&mut self, e: &'b Expression) {
        if let Expression::Value(Value::Binding(Binding::Register(r))) = e {
            (self.0)(*r);
        }
        self.walk_expression(e);
    }
}

fn is_prototype_read(e: &Expression) -> bool {
    matches!(e, Expression::Member { property: PropertyKey::Ident(p), .. } if p == "prototype")
}

// `Object.create(C.prototype)` as `handle_create_this` builds it.
fn is_made_object(e: &Expression) -> bool {
    let is = |key: &PropertyKey, name: &str| matches!(key, PropertyKey::Ident(p) if p == name);
    let Expression::Call { callee, arguments } = e else {
        return false;
    };
    let Expression::Member {
        object, property, ..
    } = callee.as_ref()
    else {
        return false;
    };
    arguments.len() == 1
        && is(property, "create")
        && matches!(object.as_ref(), Expression::Member { object, property, .. }
            if matches!(object.as_ref(), Expression::Value(Value::Global))
                && is(property, "Object"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reg(r: u32) -> Expression {
        Expression::Value(Value::Binding(Binding::Register(r)))
    }

    fn set(r: u32, value: Expression) -> Statement {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(r)),
            value,
        }
    }

    fn create(parent: Expression) -> Expression {
        let object = Expression::member(Expression::Value(Value::Global), "Object");
        Expression::Call {
            callee: Box::new(Expression::member(object, "create")),
            arguments: vec![parent],
        }
    }

    fn left(statements: Vec<Statement>, returned: Expression) -> usize {
        let mut cfg = CFG::new();
        let entry = cfg.entry;
        let block = cfg.get_mut(entry).expect("the entry block");
        block.statements = statements;
        block.set_terminator(Terminator::Return(Some(returned)));
        drop_unused_objects(&mut cfg);
        cfg.get(entry).expect("the entry block").statements.len()
    }

    #[test]
    fn an_object_nothing_reads_is_dropped() {
        assert_eq!(left(vec![set(1, create(reg(0)))], reg(0)), 0);
    }

    #[test]
    fn one_that_is_returned_or_given_a_property_stays() {
        assert_eq!(left(vec![set(1, create(reg(0)))], reg(1)), 1);
        let store = Statement::Assign {
            target: AssignTarget::Member {
                object: reg(1),
                property: "x".to_string(),
                own: false,
            },
            value: reg(0),
        };
        assert_eq!(left(vec![set(1, create(reg(0))), store], reg(0)), 2);
    }

    #[test]
    fn the_prototype_read_for_it_goes_too() {
        let read = set(2, Expression::member(reg(0), "prototype"));
        let object = set(1, create(reg(2)));
        assert_eq!(left(vec![read.clone(), object.clone()], reg(0)), 0);
        assert_eq!(left(vec![read.clone(), object], reg(2)), 1);
        assert_eq!(left(vec![read], reg(0)), 1);
    }

    #[test]
    fn a_call_the_app_wrote_stays() {
        let call = Expression::Call {
            callee: Box::new(reg(2)),
            arguments: vec![reg(3), reg(0)],
        };
        assert_eq!(left(vec![set(1, call)], reg(0)), 1);
    }
}
