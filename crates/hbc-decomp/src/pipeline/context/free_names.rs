// The outer variables a nested function names: those it, or a function made in it, reads
// or writes and does not declare. Read off the bodies the functions print from; a word of
// their text may be a property, a string or a variable of their own.
use crate::ir::{AssignTarget, Binding, Expression, Statement, Value, Visitor};
use std::collections::{BTreeMap, BTreeSet, HashSet};

type Bodies = BTreeMap<u32, (Vec<String>, Vec<Statement>)>;

pub(super) struct FreeNames<'a> {
    pub(super) bodies: &'a Bodies,
    // What a function prints when that is not its body: a worklet's own source, or one
    // built later from bytecode. Any word of it counts.
    pub(super) text: &'a dyn Fn(u32) -> Option<String>,
}

impl FreeNames<'_> {
    // Whether `id` names one of these, or cannot be told.
    pub(super) fn any(&self, id: u32, names: &BTreeSet<String>) -> bool {
        self.free(id, &mut HashSet::new())
            .is_none_or(|free| free.iter().any(|n| names.contains(n)))
    }

    fn free(&self, id: u32, open: &mut HashSet<u32>) -> Option<HashSet<String>> {
        // One that makes itself: what it names is counted where it was entered.
        if !open.insert(id) {
            return Some(HashSet::new());
        }
        let found = self.free_of(id, open);
        open.remove(&id);
        found
    }

    fn free_of(&self, id: u32, open: &mut HashSet<u32>) -> Option<HashSet<String>> {
        if let Some(text) = (self.text)(id) {
            let word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
            return Some(text.split(|c| !word(c)).map(str::to_string).collect());
        }
        let (params, body) = self.bodies.get(&id)?;
        let mut said = Said::default();
        body.iter().for_each(|s| said.visit_statement(s));
        let mut free: HashSet<String> = said.names.iter().map(|n| n.to_string()).collect();
        for made in said.makes {
            free.extend(self.free(made, open)?);
        }
        // What a block declares is left in: the same name may be an outer one beside it.
        for s in body {
            if let Statement::Let { name, .. } | Statement::Class { name, .. } = s {
                free.remove(&name.name);
            }
        }
        params.iter().for_each(|p| {
            free.remove(p);
        });
        Some(free)
    }
}

#[derive(Default)]
struct Said<'b> {
    names: HashSet<&'b str>,
    makes: BTreeSet<u32>,
}

impl<'b> Visitor<'b> for Said<'b> {
    fn visit_statement(&mut self, s: &'b Statement) {
        // The walk leaves a class's bodies out.
        if let Statement::Class {
            constructor,
            methods,
            ..
        } = s
        {
            constructor.iter().for_each(|c| self.visit_statement(c));
            for m in methods {
                self.visit_expression(&m.value);
                m.body
                    .iter()
                    .flatten()
                    .for_each(|s| self.visit_statement(s));
            }
        }
        self.walk_statement(s);
    }
    fn visit_expression(&mut self, e: &'b Expression) {
        match e {
            Expression::Value(Value::Binding(Binding::Variable(v))) => {
                self.names.insert(&v.name);
            }
            Expression::Function { id, .. } => {
                self.makes.insert(id.0);
            }
            _ => {}
        }
        self.walk_expression(e);
    }
    fn visit_assign_target(&mut self, t: &'b AssignTarget) {
        if let AssignTarget::Binding(Binding::Variable(v)) = t {
            self.names.insert(&v.name);
        }
        self.walk_assign_target(t);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{FunctionId, Var, VarKind};

    fn read(name: &str) -> Statement {
        Statement::Expr(value(name))
    }
    fn value(name: &str) -> Expression {
        Expression::Value(Value::Binding(Binding::Variable(Var::from(
            name.to_string(),
        ))))
    }
    fn local(name: &str) -> Statement {
        Statement::Let {
            name: Var::from(name.to_string()),
            value: Expression::Value(Value::This),
            kind: VarKind::Let,
        }
    }
    fn makes(id: u32) -> Statement {
        Statement::Expr(Expression::Function {
            id: FunctionId(id),
            name: None,
            is_arrow: false,
            is_async: false,
            is_generator: false,
            env: None,
        })
    }

    #[test]
    fn only_what_a_function_does_not_declare_is_an_outer_name() {
        let member = Statement::Expr(Expression::member(value("o"), "size"));
        let block = Statement::Block(vec![local("inner")]);
        let bodies: Bodies = [
            (
                1,
                (
                    vec!["a".to_string()],
                    vec![read("a"), local("b"), member, makes(2)],
                ),
            ),
            (2, (vec![], vec![read("b"), read("c"), makes(1)])),
            (3, (vec![], vec![block, read("inner")])),
            (4, (vec![], vec![makes(9)])),
        ]
        .into();
        let none = |_: u32| None;
        let free = FreeNames {
            bodies: &bodies,
            text: &none,
        };
        let any = |id: u32, n: &str| free.any(id, &BTreeSet::from([n.to_string()]));
        assert!(any(1, "o") && any(1, "c"));
        assert!(!any(1, "a") && !any(1, "b") && !any(1, "size"));
        assert!(any(2, "b") && any(3, "inner"));
        // One with no body names anything.
        assert!(any(4, "x"));
    }
}
