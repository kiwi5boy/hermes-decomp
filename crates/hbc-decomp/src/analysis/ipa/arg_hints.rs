// Derive a parameter-naming hint from a call-site argument, following local
// register/variable definitions.
//
// IPA runs early, before the pipeline inlines temporaries, so a call argument is
// often an intermediate register rather than the source expression. For a call
// like `loginWithToken(email, first.join(""))` the second argument reaches IPA as
// `r5` where `r5 = first.join("")`; without following that definition the hint
// `first` is lost and the parameter stays `argN`. Resolving through the local
// definitions recovers it.

use std::collections::HashMap;

use crate::ir::{Constant, Expression, PropertyKey, Value};

use super::inference::is_generic_name;
use super::rank::{ParamHint, ParamSource};
use super::resolution::extract_name_from_callee;

// Bounds the def-chasing so a cyclic definition (`r5 = r6; r6 = r5`) terminates.
const MAX_RESOLVE_DEPTH: u8 = 4;

pub(super) fn hint_from_arg(
    arg: &Expression,
    value_defs: &HashMap<String, Expression>,
) -> Option<ParamHint> {
    hint_inner(arg, value_defs, MAX_RESOLVE_DEPTH)
}

fn hint_inner(
    arg: &Expression,
    value_defs: &HashMap<String, Expression>,
    depth: u8,
) -> Option<ParamHint> {
    match arg {
        Expression::Value(Value::Binding(crate::ir::Binding::Variable(name))) => {
            if is_environment_object(name) {
                return None;
            }
            if !is_generic_name(name) {
                return Some(ParamHint::new(name.name.clone(), ParamSource::CallArg));
            }
            resolve(name, value_defs, depth)
        }
        Expression::Value(Value::Binding(crate::ir::Binding::Register(r))) => {
            resolve(&format!("r{r}"), value_defs, depth)
        }
        Expression::Value(Value::Constant(Constant::String(s))) => {
            if names_a_value(s) {
                Some(ParamHint::new(s.clone(), ParamSource::CallConstant))
            } else {
                None
            }
        }
        Expression::Member {
            object, property, ..
        } => {
            // `obj.prop` passed directly names the parameter after the property.
            if let PropertyKey::String(p) | PropertyKey::Ident(p) = property {
                if is_environment_object(p) {
                    return None;
                }
                if !is_generic_name(p) {
                    return Some(ParamHint::new(p.clone(), ParamSource::CallArg));
                }
            }
            // A module's `default` is the module's value; any other member with a
            // generic name (`match[1]`) is not its object.
            match property {
                PropertyKey::String(p) | PropertyKey::Ident(p) if p == "default" => {
                    object_hint(object, value_defs, depth)
                }
                _ => None,
            }
        }
        // A call argument: the noun of a resolvable callee (`getEmail()` -> email).
        // A method's receiver is not used: `x.join("")` or `user.getName()` is what
        // the method returns, not `x` or `user`.
        Expression::Call { callee, .. } => {
            extract_name_from_callee(callee).map(|n| ParamHint::new(n, ParamSource::CallResult))
        }
        _ => None,
    }
}

// The object the program runs in, passed as a value: `f(window)` says nothing of
// what other callers pass (`startProfileForSpan(window)` is given a span).
fn is_environment_object(name: &str) -> bool {
    matches!(
        name,
        "window" | "document" | "navigator" | "process" | "global" | "globalThis"
    )
}

// Resolve a register/variable name to its local definition and re-derive the hint.
fn resolve(key: &str, value_defs: &HashMap<String, Expression>, depth: u8) -> Option<ParamHint> {
    if depth == 0 {
        return None;
    }
    let def = value_defs.get(key)?;
    hint_inner(def, value_defs, depth - 1)
}

// The base object of a member access, resolving it when it is a register or a
// generic temporary (`tmp.email` where `tmp` was defined as `user`).
fn object_hint(
    object: &Expression,
    value_defs: &HashMap<String, Expression>,
    depth: u8,
) -> Option<ParamHint> {
    match object {
        Expression::Value(Value::Binding(crate::ir::Binding::Variable(name)))
            if !is_generic_name(name) =>
        {
            Some(ParamHint::new(name.name.clone(), ParamSource::CallArg))
        }
        Expression::Value(Value::Binding(crate::ir::Binding::Variable(name))) => {
            resolve(name, value_defs, depth)
        }
        Expression::Value(Value::Binding(crate::ir::Binding::Register(r))) => {
            resolve(&format!("r{r}"), value_defs, depth)
        }
        _ => None,
    }
}

// Whether a string passed as an argument reads as a name for it. Text that starts
// with a digit is a number: `padStart(2, "0")` named the parameter `_0`.
pub(super) fn names_a_value(text: &str) -> bool {
    text.starts_with(|c: char| !c.is_numeric())
        && text.chars().all(|c| c.is_alphanumeric() || c == '_')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{Expression, PropertyKey, Value};

    fn var(n: &str) -> Expression {
        Expression::Value(Value::Binding(crate::ir::Binding::Variable(n.into())))
    }

    #[test]
    fn the_environment_passed_as_an_argument_names_nothing() {
        let defs = HashMap::new();
        assert_eq!(hint_from_arg(&var("window"), &defs), None);
        let member = Expression::Member {
            object: Box::new(var("globalThis")),
            property: PropertyKey::Ident("window".to_string()),
            optional: false,
        };
        assert_eq!(hint_from_arg(&member, &defs), None);
        assert!(hint_from_arg(&var("span"), &defs).is_some());
    }

    fn method_call(obj: Expression, method: &str) -> Expression {
        Expression::Call {
            callee: Box::new(Expression::Member {
                object: Box::new(obj),
                property: PropertyKey::Ident(method.to_string()),
                optional: false,
            }),
            arguments: vec![],
        }
    }

    #[test]
    fn transform_method_receiver_is_not_named() {
        // `first.join("")` passed as an argument: the value is the joined string, not
        // the array `first`, so naming the parameter after the receiver is rejected.
        let defs = HashMap::new();
        let arg = method_call(var("first"), "join");
        assert_eq!(hint_from_arg(&arg, &defs), None);
    }

    #[test]
    fn transformed_value_yields_no_hint() {
        // r5 = first.join(""); f(r5) -> the parameter holds the joined string, NOT the
        // array `first`, so no name is guessed from the transform receiver.
        let mut defs = HashMap::new();
        defs.insert("r5".to_string(), method_call(var("first"), "join"));
        let arg = Expression::Value(Value::Binding(crate::ir::Binding::Register(5)));
        assert_eq!(hint_from_arg(&arg, &defs), None);
    }

    #[test]
    fn resolves_generic_variable_to_source() {
        // tmp = user.email; f(tmp) -> "email".
        let mut defs = HashMap::new();
        defs.insert(
            "tmp".to_string(),
            Expression::Member {
                object: Box::new(var("user")),
                property: PropertyKey::Ident("email".to_string()),
                optional: false,
            },
        );
        let arg = var("tmp");
        assert_eq!(
            hint_from_arg(&arg, &defs),
            Some(ParamHint::new("email", ParamSource::CallArg))
        );
    }

    #[test]
    fn generic_without_definition_yields_none() {
        let defs = HashMap::new();
        assert_eq!(
            hint_from_arg(
                &Expression::Value(Value::Binding(crate::ir::Binding::Register(9))),
                &defs
            ),
            None
        );
    }
}
