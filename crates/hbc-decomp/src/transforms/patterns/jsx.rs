// Reconstructs JSXElement nodes from React.createElement and _jsx / _jsxs calls.
//
// 1. Fold `obj.prop = v` into the object literal.
// 2. Resolve a props variable one hop.
// 3. Lower the factory call to a JSXElement.

mod fold;
mod props;

use crate::ir::{
    Binding, Constant, Expression, MutVisitor, ObjectProperty, PropertyKey, Statement, Value,
};

pub fn reconstruct_jsx(
    mut stmts: Vec<Statement>,
    changing: super::super::Changing<'_>,
) -> Vec<Statement> {
    stmts = fold::fold_prop_assignments(stmts, changing);
    stmts = props::resolve_prop_object_vars(stmts);
    JSXReconstructor::new().visit_statement_list(&mut stmts);
    stmts
}

// `reconstruct_jsx`, adding each step's time to `steps` (fold, props, lower):
// the `timing` log's W16e sub-timers.
pub fn reconstruct_jsx_timed(
    mut stmts: Vec<Statement>,
    changing: super::super::Changing<'_>,
    steps: &mut [std::time::Duration; 3],
) -> Vec<Statement> {
    let at = std::time::Instant::now();
    stmts = fold::fold_prop_assignments(stmts, changing);
    steps[0] += at.elapsed();
    let at = std::time::Instant::now();
    stmts = props::resolve_prop_object_vars(stmts);
    steps[1] += at.elapsed();
    let at = std::time::Instant::now();
    JSXReconstructor::new().visit_statement_list(&mut stmts);
    steps[2] += at.elapsed();
    stmts
}

// ---------------------------------------------------------------------------
// Phase 2, factory match → JSXElement
// ---------------------------------------------------------------------------

pub struct JSXReconstructor;

impl JSXReconstructor {
    pub fn new() -> Self {
        Self
    }
}

impl MutVisitor for JSXReconstructor {
    fn visit_expression(&mut self, expr: &mut Expression) {
        self.walk_expression(expr);
        if let Expression::Call { callee, arguments } = expr {
            if is_jsx_call(callee)
                && !arguments.is_empty()
                && !is_dom_create_element(callee, arguments)
            {
                if let Some(jsx_node) = build_jsx_element(callee, arguments) {
                    *expr = jsx_node;
                }
            }
        }
    }
}

fn jsx_factory_name(callee: &Expression) -> Option<&str> {
    let raw = match callee {
        Expression::Member {
            property: PropertyKey::Ident(p) | PropertyKey::String(p),
            ..
        } => p.as_str(),
        Expression::Value(Value::Binding(Binding::Variable(n))) => n.as_str(),
        _ => return None,
    };
    // Strip leading underscores and common runtime prefixes.
    let stripped = raw.strip_prefix('_').unwrap_or(raw);
    Some(stripped)
}

fn is_jsx_call(callee: &Expression) -> bool {
    matches!(
        jsx_factory_name(callee),
        Some("createElement" | "jsx" | "jsxs" | "jsxDEV" | "jsxsDEV" | "jsxDev" | "jsxsDev")
    )
}

// `document.createElement("div")` is the DOM, not React. Babel's classic runtime
// always passes props, `null` at least, so a one-argument `createElement` is never
// JSX, and neither is one called on a document (`document`, `_document`,
// `this.ownerDocument`).
fn is_dom_create_element(callee: &Expression, arguments: &[Expression]) -> bool {
    if jsx_factory_name(callee) != Some("createElement") {
        return false;
    }
    if arguments.len() < 2 {
        return true;
    }
    let Expression::Member { object, .. } = callee else {
        return false;
    };
    let receiver = match object.as_ref() {
        Expression::Value(Value::Binding(Binding::Variable(v))) => v.name.as_str(),
        Expression::Member {
            property: PropertyKey::Ident(p) | PropertyKey::String(p),
            ..
        } => p.as_str(),
        _ => return false,
    };
    receiver.to_ascii_lowercase().contains("document")
}

fn is_modern_factory(callee: &Expression) -> bool {
    matches!(
        jsx_factory_name(callee),
        Some("jsx" | "jsxs" | "jsxDEV" | "jsxsDEV" | "jsxDev" | "jsxsDev")
    )
}

fn build_jsx_element(callee: &Expression, arguments: &[Expression]) -> Option<Expression> {
    // JSX tags must be identifiers or member paths (or string HTML tags).
    // Calls like `importDefault(36)` are valid createElement first-args but NOT
    // valid JSX tag forms, leave those as jsx()/createElement() calls.
    // A variable tag is printed the way every other reference to it is:
    // sanitised. A slot named after its module (`react-native`) is bound as
    // `import react_native`, and `<react-native.View>` was not even JSX.
    let tag_name = match &arguments[0] {
        Expression::Value(Value::Constant(Constant::String(s))) => s.clone(),
        // A lowercase tag is an intrinsic element, the string, not the
        // variable: `<closure_0 />` rendered a `closure_0` host element where
        // the bytecode passed a component. Such a name stays a call.
        Expression::Value(Value::Binding(Binding::Variable(_))) => arguments[0].jsx_tag_text()?,
        Expression::Member {
            object, property, ..
        } => {
            if !matches!(
                (object.as_ref(), property),
                (
                    Expression::Value(Value::Binding(Binding::Variable(_))),
                    PropertyKey::Ident(_),
                )
            ) {
                return None;
            }
            arguments[0].jsx_tag_text()?
        }
        _ => return None,
    };

    let is_fragment = tag_name == "Fragment"
        || tag_name == "_Fragment"
        || tag_name.ends_with(".Fragment")
        || tag_name == "React.Fragment"
        || is_numbered_fragment(&arguments[0]);

    let is_modern = is_modern_factory(callee);
    if let (true, Some(Expression::Object { properties })) = (is_modern, arguments.get(1)) {
        // Of two `children` the later is the element's. An earlier one with an
        // effect has no place in JSX, so the call stays one.
        let mut given = properties.iter().rev().filter(
            |p| matches!(&p.key, PropertyKey::Ident(k) | PropertyKey::String(k) if k == "children"),
        );
        given.next();
        if given.any(|p| p.value.has_side_effects()) {
            return None;
        }
    }
    let mut jsx_attributes = Vec::new();
    let mut jsx_children = Vec::new();

    if is_modern && arguments.len() >= 3 {
        if !matches!(
            arguments[2],
            Expression::Value(Value::Constant(Constant::Undefined | Constant::Null))
        ) {
            jsx_attributes.push(("key".to_string(), arguments[2].clone()));
        }
    }

    if is_modern {
        if arguments.len() >= 2 {
            match &arguments[1] {
                Expression::Object { properties } => {
                    push_props(properties, &mut jsx_attributes, &mut jsx_children, true);
                }
                Expression::Value(Value::Constant(Constant::Null | Constant::Undefined)) => {}
                other => jsx_attributes.push(("...".to_string(), other.clone())),
            }
        }
    } else {
        if arguments.len() >= 2 {
            match &arguments[1] {
                Expression::Object { properties } => {
                    push_props(properties, &mut jsx_attributes, &mut jsx_children, false);
                }
                Expression::Value(Value::Constant(Constant::Null | Constant::Undefined)) => {}
                // The spread attribute holds the bare expression; codegen adds
                // the dots. Wrapping it in `Spread` printed `{......obj}`.
                Expression::Spread(inner) => {
                    jsx_attributes.push(("...".to_string(), (**inner).clone()));
                }
                other => jsx_attributes.push(("...".to_string(), other.clone())),
            }
        }
        for child in arguments.iter().skip(2) {
            jsx_children.push(child.clone());
        }
    }

    // A Fragment prints as `<>...</>` only without attributes: a keyed one
    // has to name itself (`< key={k}>` is not JSX).
    let tag = if is_fragment && jsx_attributes.is_empty() {
        Expression::constant(Constant::String(String::new()))
    } else {
        arguments[0].clone()
    };
    Some(Expression::JSXElement {
        tag: Box::new(tag),
        attributes: jsx_attributes,
        children: jsx_children,
    })
}

// A local `Fragment` set apart from a captured variable of that name.
fn is_numbered_fragment(tag: &Expression) -> bool {
    let Expression::Value(Value::Binding(Binding::Variable(v))) = tag else {
        return false;
    };
    v.slot.is_none()
        && (v.name.strip_prefix("Fragment"))
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

fn push_props(
    properties: &[ObjectProperty],
    attrs: &mut Vec<(String, Expression)>,
    children: &mut Vec<Expression>,
    modern: bool,
) {
    for prop in properties {
        match &prop.key {
            PropertyKey::Ident(k) | PropertyKey::String(k) => {
                if modern && k == "children" {
                    children.clear();
                    if let Expression::Array { elements } = &prop.value {
                        children.extend(elements.iter().flatten().cloned());
                    } else {
                        children.push(prop.value.clone());
                    }
                } else {
                    attrs.push((k.clone(), prop.value.clone()));
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
#[path = "jsx/tests.rs"]
mod tests;
