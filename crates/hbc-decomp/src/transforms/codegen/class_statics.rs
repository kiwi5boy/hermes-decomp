// A class's static private members, which hermesc installs after the class.
//
// `static #made = 0;`, `static { C.#made = 100; }` and the static brand a static
// private method checks (`#C in C`) compile to `AddOwnPrivateBySym` and
// `PutOwnPrivateBySym` on the class right after its methods are defined, in
// source order. Left where they are they print as `C.#made = 0;` after the
// class, a syntax error: a private name can only be written inside the class
// that declares it. The run of them right after a class statement goes back
// into the class: the first write of a name becomes its declaration
// (`static #made = 0;`, `static #C;` for a brand installed as `undefined`), a
// later one a static block (`static { C.#made = 100; }`). JS evaluates static
// elements in order once the methods are defined and the class binding is
// initialised, which is where hermesc puts the writes, so the order holds.
//
// Only a value that reads the same inside the class moves: no `this`,
// `arguments`, `new.target`, `super`, `await`, `yield` or function (their
// meaning changes in a static initialiser), and nothing a statement it moves
// past defines. The statements it may move past are `x = C.prototype` reads,
// which hermesc emits between the methods and the installs and which no
// install can observe.

use crate::ir::{AssignTarget, Binding, Expression, PropertyKey, Statement, Value, Visitor};
use std::collections::BTreeSet;

// The members to print at the top of the class body (already indented), and
// the private names they declare, which the class must not declare again as
// instance fields.
#[derive(Default, Clone)]
pub(crate) struct ClassStatics {
    pub members: Vec<String>,
    pub names: BTreeSet<String>,
}

// The private name and value of `C.#name = value`, where `C` renders as
// `class_name`.
fn private_install<'a>(
    cg: &super::Codegen,
    stmt: &'a Statement,
    class_name: &str,
) -> Option<(String, &'a Expression)> {
    let Statement::Assign { target, value } = stmt else {
        return None;
    };
    let (object, name) = match target {
        AssignTarget::Index { object, key } => (
            object,
            crate::ir::expr::display::private_field_name(key)?.to_string(),
        ),
        AssignTarget::Member {
            object, property, ..
        } if property.starts_with('#') => (object, property.clone()),
        _ => return None,
    };
    let rest = name.trim_start_matches('#');
    if rest.is_empty() || !crate::util::is_valid_identifier(rest) {
        return None;
    }
    (cg.generate_expr(object) == class_name).then(|| (format!("#{rest}"), value))
}

// `x = C.prototype` (or `const x = C.prototype`): the name it defines.
fn prototype_read(cg: &super::Codegen, stmt: &Statement, class_name: &str) -> Option<String> {
    let (name, value) = match stmt {
        Statement::Let { name, value, .. } => (name.name.clone(), value),
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(v)),
            value,
        } => (v.name.clone(), value),
        _ => return None,
    };
    let Expression::Member {
        object,
        property: PropertyKey::Ident(p),
        optional: false,
    } = value
    else {
        return None;
    };
    (p == "prototype" && cg.generate_expr(object) == class_name).then_some(name)
}

// Whether `value` reads the same in a static initialiser of the class as at
// its place after the class.
fn movable(value: &Expression, defined: &BTreeSet<String>) -> bool {
    struct V<'d> {
        defined: &'d BTreeSet<String>,
        ok: bool,
    }
    impl<'a> Visitor<'a> for V<'_> {
        fn visit_expression(&mut self, e: &'a Expression) {
            match e {
                Expression::Value(
                    Value::This | Value::Arguments | Value::NewTarget | Value::Super,
                )
                | Expression::Await(_)
                | Expression::Yield { .. }
                | Expression::Function { .. }
                | Expression::Unknown { .. } => self.ok = false,
                Expression::Value(Value::Binding(Binding::Variable(v)))
                    if self.defined.contains(&v.name) =>
                {
                    self.ok = false
                }
                _ => {}
            }
            if self.ok {
                self.walk_expression(e);
            }
        }
    }
    let mut v = V { defined, ok: true };
    v.visit_expression(value);
    v.ok
}

fn is_undefined(e: &Expression) -> bool {
    matches!(
        e,
        Expression::Value(Value::Constant(crate::ir::Constant::Undefined))
    )
}

// The static private writes right after the class at `statements[0]`: the
// members they become, and the indices (into `statements`) they came from.
pub(crate) fn collect(
    cg: &mut super::Codegen,
    statements: &[Statement],
) -> Option<(ClassStatics, Vec<usize>)> {
    let Some(Statement::Class { name, .. }) = statements.first() else {
        return None;
    };
    let class_name = name.name.clone();
    let member_indent = format!("{}{}", cg.current_indent(), cg.options.indent);
    let mut statics = ClassStatics::default();
    let mut taken = Vec::new();
    let mut defined = BTreeSet::new();
    for (i, stmt) in statements.iter().enumerate().skip(1) {
        if let Some(n) = prototype_read(cg, stmt, &class_name) {
            defined.insert(n);
            continue;
        }
        let Some((private, value)) = private_install(cg, stmt, &class_name) else {
            break;
        };
        if !movable(value, &defined) {
            break;
        }
        if statics.names.insert(private.clone()) {
            if is_undefined(value) {
                statics
                    .members
                    .push(format!("{member_indent}static {private};\n"));
            } else {
                let v = cg.generate_expr(value);
                statics
                    .members
                    .push(format!("{member_indent}static {private} = {v};\n"));
            }
        } else {
            let v = cg.generate_expr(value);
            statics.members.push(format!(
                "{member_indent}static {{ {class_name}.{private} = {v}; }}\n"
            ));
        }
        taken.push(i);
    }
    (!taken.is_empty()).then_some((statics, taken))
}
