// `import("./x")`: Metro calls its `asyncRequire` with the module's id and the list of the
// bundles that hold it, `asyncRequire(12600, dependencyMap.paths)`, and in some apps the path
// as written. Only the transform writes that second argument: nothing else names the list.
//
// The load of `asyncRequire` is the transform's too, and goes where nothing else reads it.

use crate::ir::{
    AssignTarget, Binding, Constant, Expression, LocalRef, MutVisitor, PropertyKey, Statement,
    Value, Visitor, DYNAMIC_IMPORT,
};
use rayon::prelude::*;
use std::collections::{BTreeMap, HashSet};

pub fn name_dynamic_imports(all_ir: &mut BTreeMap<u32, Vec<Statement>>) {
    let mut bodies: Vec<&mut Vec<Statement>> = all_ir.values_mut().collect();
    let mut left: HashSet<LocalRef> = (bodies.par_iter_mut())
        .flat_map_iter(|stmts| {
            let mut name = Name(Vec::new());
            stmts.iter_mut().for_each(|s| name.visit_statement(s));
            name.0
        })
        .collect();
    if left.is_empty() {
        return;
    }
    let read: HashSet<LocalRef> = (bodies.par_iter())
        .flat_map_iter(|stmts| {
            let mut reads = Reads(&left, Vec::new());
            stmts.iter().for_each(|s| reads.visit_statement(s));
            reads.1
        })
        .collect();
    left.retain(|l| !read.contains(l));
    for l in &left {
        if let Some(stmts) = all_ir.get_mut(&l.function) {
            stmts.retain(|s| !is_load_into(s, *l));
        }
    }
}

// `const asyncRequire = require(2000)`
fn is_load_into(stmt: &Statement, local: LocalRef) -> bool {
    let (var, value) = match stmt {
        Statement::Let { name, value, .. } => (name, value),
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(name)),
            value,
        } => (name, value),
        _ => return false,
    };
    let loads = matches!(value, Expression::Call { arguments, .. }
        if matches!(arguments.as_slice(), [Expression::Value(Value::Constant(Constant::Integer(_)))]));
    loads && var.local == Some(local)
}

struct Reads<'l>(&'l HashSet<LocalRef>, Vec<LocalRef>);

impl<'a> Visitor<'a> for Reads<'_> {
    fn visit_expression(&mut self, e: &'a Expression) {
        if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
            self.1.extend(v.local.filter(|l| self.0.contains(l)));
        }
        self.walk_expression(e);
    }
}

// The variables that held the function of an import.
struct Name(Vec<LocalRef>);

impl MutVisitor for Name {
    fn visit_expression(&mut self, e: &mut Expression) {
        self.walk_expression(e);
        if let Expression::Call { callee, arguments } = e {
            let Expression::Value(Value::Binding(held)) = callee.as_ref() else {
                return;
            };
            if is_import(arguments) {
                if let Binding::Variable(v) = held {
                    self.0.extend(v.local);
                }
                arguments.remove(1);
                **callee = Expression::Unknown {
                    opcode: DYNAMIC_IMPORT.into(),
                    operands: Vec::new(),
                };
            }
        }
    }
}

fn is_import(arguments: &[Expression]) -> bool {
    let (id, paths) = match arguments {
        [id, paths] => (id, paths),
        [id, paths, Expression::Value(Value::Constant(Constant::String(_)))] => (id, paths),
        _ => return false,
    };
    matches!(id, Expression::Value(Value::Constant(Constant::Integer(_))))
        && matches!(paths, Expression::Member { object, property: PropertyKey::Ident(p), .. }
            if p == "paths" && is_dependency_map(object))
}

// What Metro's parameter is named here. An app may have a `deps` of its own.
fn is_dependency_map(e: &Expression) -> bool {
    matches!(e, Expression::Value(Value::Binding(Binding::Variable(v)))
        if v.name.strip_prefix("dependencyMap")
            .is_some_and(|rest| rest.chars().all(|c| c == '$' || c.is_ascii_digit())))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn name(n: &str) -> Expression {
        Expression::Value(Value::Binding(Binding::Variable(n.into())))
    }
    fn int(n: i32) -> Expression {
        Expression::Value(Value::Constant(Constant::Integer(n)))
    }
    fn after(callee: Expression, arguments: Vec<Expression>) -> Expression {
        let stmts = vec![Statement::Expr(Expression::call(callee, arguments))];
        let mut all = BTreeMap::from([(1, stmts)]);
        name_dynamic_imports(&mut all);
        match all.remove(&1).and_then(|mut stmts| stmts.pop()) {
            Some(Statement::Expr(e)) => e,
            _ => unreachable!("one expression in, one out"),
        }
    }

    #[test]
    fn metros_call_is_an_import() {
        let paths = || Expression::member(name("dependencyMap"), "paths");
        let Expression::Call { callee, arguments } =
            after(name("asyncRequire"), vec![int(7), paths()])
        else {
            panic!("a call");
        };
        assert!(matches!(*callee, Expression::Unknown { opcode, .. } if opcode == DYNAMIC_IMPORT));
        assert_eq!(arguments, vec![int(7)]);
    }

    #[test]
    fn any_other_call_is_what_it_is() {
        let paths = || Expression::member(name("dependencyMap"), "paths");
        for (callee, arguments) in [
            (name("asyncRequire"), vec![name("id"), paths()]),
            (
                name("load"),
                vec![int(7), Expression::member(name("deps"), "paths")],
            ),
            (
                Expression::member(name("asyncRequire"), "prefetch"),
                vec![int(7), paths()],
            ),
        ] {
            let call = Expression::call(callee.clone(), arguments.clone());
            assert_eq!(after(callee, arguments), call);
        }
    }
}
