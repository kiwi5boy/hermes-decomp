// An object literal with a `__proto__` and a method that reads `super`.
//
// hermesc compiles `{ __proto__: base, name: "obj", greet() { return super.greet(); } }`
// to `NewObjectWithParent` and one define per property, which print as
// `const obj = Object.create(base); obj.name = "obj"; obj.greet = () => { … super.greet() … };`.
// `super` is only legal in method syntax, so that last line does not parse: the
// method's home object is the literal, and only the literal can give it one. When
// such a run holds a function that reads `super`, it goes back into one literal,
// up to and including the last such function (what follows stays as it was):
// `const obj = { __proto__: base, name: "obj", greet() { … } };`. The defines run
// in order on the new object, which is what the literal does too; a value that
// reads the object itself outside a function would see it unbound in the literal,
// so it ends the run.

use crate::ir::{
    AssignTarget, Binding, Constant, Expression, PropertyKey, Statement, Value, Visitor,
};

// The object `Object.create(parent)` binds, and the parent, from `const x = …` or
// `x = …`.
fn create_with_parent<'a>(
    cg: &super::Codegen,
    stmt: &'a Statement,
) -> Option<(String, &'a Expression)> {
    let (name, value) = match stmt {
        Statement::Let { name, value, .. } => (name.name.clone(), value),
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(v)),
            value,
        } => (v.name.clone(), value),
        _ => return None,
    };
    let Expression::Call { callee, arguments } = value else {
        return None;
    };
    if arguments.len() != 1 || cg.generate_expr(callee) != "Object.create" {
        return None;
    }
    Some((name, &arguments[0]))
}

// The key and value of `x.key = value` or `x["key"] = value`, `x` being `object`.
fn define_on<'a>(stmt: &'a Statement, object: &str) -> Option<(PropertyKey, &'a Expression)> {
    let Statement::Assign { target, value } = stmt else {
        return None;
    };
    let (obj, key) = match target {
        AssignTarget::Member { object, property } if !property.starts_with('#') => {
            (object, PropertyKey::Ident(property.clone()))
        }
        AssignTarget::Index { object, key } => match key {
            Expression::Value(Value::Constant(Constant::String(s))) => {
                (object, PropertyKey::String(s.clone()))
            }
            _ => return None,
        },
        _ => return None,
    };
    let Expression::Value(Value::Binding(Binding::Variable(v))) = obj else {
        return None;
    };
    (v.name == object && key_name(&key) != Some("__proto__")).then_some((key, value))
}

fn key_name(key: &PropertyKey) -> Option<&str> {
    match key {
        PropertyKey::Ident(s) | PropertyKey::String(s) => Some(s),
        _ => None,
    }
}

// Whether `e` reads `name` outside a function (a function body is its own IR).
fn reads(e: &Expression, name: &str) -> bool {
    struct R<'n>(&'n str, bool);
    impl<'a> Visitor<'a> for R<'_> {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                self.1 |= v.name == self.0;
            }
            self.walk_expression(e);
        }
    }
    let mut r = R(name, false);
    r.visit_expression(e);
    r.1
}

// Whether `e` is a function whose rendered text reads `super`.
pub(super) fn reads_super(cg: &super::Codegen, e: &Expression) -> bool {
    let Expression::Function { id, .. } = e else {
        return false;
    };
    cg.inline_bodies
        .get(&id.0)
        .is_some_and(|text| text_reads_super(text))
}

pub(super) fn text_reads_super(text: &str) -> bool {
    let bytes = text.as_bytes();
    text.match_indices("super").any(|(at, _)| {
        let before = at.checked_sub(1).map(|i| bytes[i]);
        let after = bytes.get(at + 5).copied();
        !before.is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b == b'.')
            && matches!(after, Some(b'.' | b'['))
    })
}

// The literal statement and how many statements after the first it takes.
pub(crate) fn fold(cg: &super::Codegen, statements: &[Statement]) -> Option<(Statement, usize)> {
    let first = statements.first()?;
    let (object, parent) = create_with_parent(cg, first)?;
    if reads(parent, &object) {
        return None;
    }
    let mut props = vec![crate::ir::ObjectProperty {
        key: PropertyKey::Ident("__proto__".into()),
        value: parent.clone(),
    }];
    let mut last_super = None;
    for (i, stmt) in statements.iter().enumerate().skip(1) {
        let Some((key, value)) = define_on(stmt, &object) else {
            break;
        };
        if !matches!(value, Expression::Function { .. }) && reads(value, &object) {
            break;
        }
        props.push(crate::ir::ObjectProperty {
            key,
            value: value.clone(),
        });
        if reads_super(cg, value) {
            last_super = Some(i);
        }
    }
    let last = last_super?;
    props.truncate(last + 1);
    let literal = Expression::Object { properties: props };
    let stmt = match first {
        Statement::Let { name, kind, .. } => Statement::Let {
            name: name.clone(),
            value: literal,
            kind: *kind,
        },
        Statement::Assign { target, .. } => Statement::Assign {
            target: target.clone(),
            value: literal,
        },
        _ => return None,
    };
    Some((stmt, last))
}

#[cfg(test)]
mod tests {
    use super::text_reads_super;

    #[test]
    fn super_reads_are_found_in_text() {
        assert!(text_reads_super("() => {\n  return super.greet();\n}"));
        assert!(text_reads_super("() => super[k]"));
        assert!(!text_reads_super("() => supers.x + a.super.y + \"super\""));
    }
}
