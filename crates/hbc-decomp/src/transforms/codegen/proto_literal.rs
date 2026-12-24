// An object literal with a `__proto__` and a method that reads `super`.
//
// hermesc compiles `{ __proto__: base, name: "obj", greet() { return super.greet(); } }`
// to `NewObjectWithParent` and one define per property, which print as
// `const obj = Object.create(base); obj.name = "obj"; obj.greet = () => { … super.greet() … };`.
// `super` is only legal in method syntax, so that last line does not parse: the
// method's home object is the literal, and only the literal can give it one. When
// such a run holds a method of the object that reads `super` (`is_method_of`), it goes back into one literal,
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

// Whether `e` is a method of the object `home` names: a function whose rendered
// text reads `super` through that object. hermesc looks a `super` property up
// from the method's home object, which the body names as
// `Object.getPrototypeOf(home)`. That read is what tells a method of the literal
// from an arrow in it, whose `super` is the enclosing method's
// (`{ a: () => super.x }`) and must stay an arrow.
pub(super) fn is_method_of(cg: &super::Codegen, e: &Expression, home: &str) -> bool {
    let Expression::Function { id, .. } = e else {
        return false;
    };
    cg.inline_bodies
        .get(&id.0)
        .is_some_and(|text| text_is_method_of(text, home))
}

fn text_is_method_of(text: &str, home: &str) -> bool {
    text_reads_super(text)
        && text.contains(&format!(
            "Object.getPrototypeOf({})",
            crate::util::sanitize_identifier(home)
        ))
}

// The variable a statement binds an object literal to.
pub(super) fn literal_home(stmt: &Statement) -> Option<String> {
    match stmt {
        Statement::Let {
            name,
            value: Expression::Object { .. },
            ..
        } => Some(name.name.clone()),
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(v)),
            value: Expression::Object { .. },
        } => Some(v.name.clone()),
        _ => None,
    }
}

fn text_reads_super(text: &str) -> bool {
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
        if is_method_of(cg, value, &object) {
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
    use super::{text_is_method_of, text_reads_super};

    #[test]
    fn super_reads_are_found_in_text() {
        assert!(text_reads_super("() => {\n  return super.greet();\n}"));
        assert!(text_reads_super("() => super[k]"));
        assert!(!text_reads_super("() => supers.x + a.super.y + \"super\""));
    }

    // An arrow's `super` belongs to the method around the literal.
    #[test]
    fn only_a_read_through_the_home_object_makes_a_method() {
        let method =
            "() => {\n  const p = Object.getPrototypeOf(obj3);\n  return super.greet();\n}";
        assert!(text_is_method_of(method, "obj3"));
        assert!(!text_is_method_of(method, "obj"));
        assert!(!text_is_method_of("() => super.greet()", "obj3"));
    }
}
