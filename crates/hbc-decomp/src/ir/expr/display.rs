use super::{BinaryOp, Expression, PropertyKey, UnaryOp};
use std::fmt;

impl fmt::Display for PropertyKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", format_key(self))
    }
}

impl fmt::Display for Expression {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", format_expr(self))
    }
}

fn escape_js_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            // Non-ASCII is escaped as on the value side: the Unicode line
            // terminators are legal in a string since ES2019 but every
            // line-based tool splits on them, and a lone surrogate survives
            // only as an escape.
            c if c.is_control() || !c.is_ascii() => {
                let code = c as u32;
                if code <= 0xFFFF {
                    out.push_str(&format!("\\u{code:04x}"));
                } else {
                    out.push_str(&format!("\\u{{{code:x}}}"));
                }
            }
            c => out.push(c),
        }
    }
    out
}

// Whether `f.apply(receiver, list)` is `f(...list)`: no receiver at all, or the
// object the method is read off.
pub fn apply_needs_no_receiver(f: &Expression, receiver: &Expression) -> bool {
    use crate::ir::{Constant, Value};
    match (f, receiver) {
        (_, Expression::Value(Value::Constant(Constant::Undefined))) => true,
        (Expression::Member { object, .. }, r) => **object == *r,
        _ => false,
    }
}

// The `#field` name behind a computed key, when the key is just that name. Any
// other computed expression keeps bracket syntax.
// The private name a property key spells, if it is one.
pub fn private_field_name_of(key: &crate::ir::PropertyKey) -> Option<&str> {
    match key {
        crate::ir::PropertyKey::Computed(e) => private_field_name(e),
        _ => None,
    }
}

pub fn private_field_name(expr: &Expression) -> Option<&str> {
    let Expression::Value(crate::ir::Value::Binding(crate::ir::Binding::Variable(name))) = expr
    else {
        return None;
    };
    let rest = name.strip_prefix('#')?;
    if rest.is_empty() || !crate::util::is_valid_identifier(rest) {
        return None;
    }
    Some(name)
}

/// Safe as `obj.name` (not `obj["name"]`).
fn is_dot_property_name(name: &str) -> bool {
    if name.is_empty() || name.starts_with('#') {
        return false;
    }
    if name.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    crate::util::is_valid_identifier(name)
}

// A key the bytecode names is a string: `x["@@iterator"]`, the fallback of old
// polyfills, is not `x[Symbol.iterator]`, which reaches here as a computed key.
// `0`, `42`: a key that is the number's own spelling needs no quotes.
fn is_index_name(name: &str) -> bool {
    name.parse::<u32>().is_ok_and(|n| n.to_string() == name)
}

pub fn format_key(key: &PropertyKey) -> String {
    match key {
        PropertyKey::Ident(name) => {
            if is_dot_property_name(name) || is_index_name(name) {
                name.clone()
            } else {
                format!("\"{}\"", escape_js_string(name))
            }
        }
        PropertyKey::String(s) => {
            format!("\"{}\"", escape_js_string(s))
        }
        PropertyKey::Computed(e) => format!("[{}]", format_expr(e)),
        PropertyKey::Index(i) => i.to_string(),
    }
}

// Format a member access expression with a customizable computed-key formatter.
// Display and Codegen share logic for Ident/String/Index; only Computed keys differ.
pub fn format_member_access_with(
    obj: &str,
    opt: &str,
    key: &PropertyKey,
    format_computed: impl Fn(&Expression) -> String,
) -> String {
    match key {
        PropertyKey::Ident(name) => {
            if is_dot_property_name(name) {
                format!("{obj}{opt}.{name}")
            } else if is_index_name(name) {
                format!("{obj}{opt}[{name}]")
            } else {
                format!("{obj}{opt}[\"{}\"]", escape_js_string(name))
            }
        }
        PropertyKey::String(s) => {
            format!("{obj}{opt}[\"{}\"]", escape_js_string(s))
        }
        PropertyKey::Computed(e) => {
            // A private class field reaches here as a computed key, because the
            // bytecode identifies it by the symbol register minted by
            // CreatePrivateName rather than by a string index. Once that register
            // resolves back to the field name it must print as `obj.#field`,
            // which is the only valid syntax for a private field.
            if let Some(name) = private_field_name(e) {
                format!("{obj}{opt}.{name}")
            } else {
                format!("{obj}{opt}[{}]", format_computed(e))
            }
        }
        PropertyKey::Index(i) => format!("{obj}{opt}[{i}]"),
    }
}

fn format_member_access(obj: &str, opt: &str, key: &PropertyKey) -> String {
    format_member_access_with(obj, opt, key, format_expr)
}

fn format_property(prop: &super::ObjectProperty) -> String {
    use crate::ir::Value;

    if let PropertyKey::Ident(key_name) = &prop.key {
        if let Expression::Value(Value::Binding(crate::ir::Binding::Variable(var_name))) =
            &prop.value
        {
            if key_name == var_name {
                return key_name.clone();
            }
        }
    }

    if let PropertyKey::Ident(key_name) = &prop.key {
        if let Expression::Function {
            name: Some(fn_name),
            ..
        } = &prop.value
        {
            if key_name == fn_name {
                return format_expr(&prop.value);
            }
        }
    }

    format!("{}: {}", format_key(&prop.key), format_expr(&prop.value))
}

fn format_expr_with_parens(expr: &Expression, parent_prec: u8) -> String {
    let needs_parens = match expr {
        Expression::Binary { op, .. } => op.precedence() < parent_prec,
        _ => false,
    };
    let s = format_expr(expr);
    if needs_parens {
        format!("({s})")
    } else {
        s
    }
}

fn join_exprs(exprs: &[Expression]) -> String {
    exprs.iter().map(format_expr).collect::<Vec<_>>().join(", ")
}

fn format_call(callee: &Expression, arguments: &[Expression], extra_suffix: &str) -> String {
    // Named function expressions as callees need parens: (function F(){})(args)
    let callee_str = match callee {
        Expression::Function { .. } => format!("({})", format_expr(callee)),
        _ => format_expr(callee),
    };

    if let Some((first, rest)) = arguments.split_first() {
        let is_trivial_this = matches!(
            first,
            Expression::Value(crate::ir::Value::Constant(crate::ir::Constant::Undefined))
                | Expression::Value(crate::ir::Value::Global)
        ) || matches!(first, Expression::Value(crate::ir::Value::Binding(crate::ir::Binding::Variable(v))) if v == "globalThis");

        if is_trivial_this {
            format!("{}({}){}", callee_str, join_exprs(rest), extra_suffix)
        } else {
            let is_method_call = if let Expression::Member { object, .. } = callee {
                **object == *first || format_expr(object) == format_expr(first)
            } else {
                false
            };

            if is_method_call {
                format!("{}({}){}", callee_str, join_exprs(rest), extra_suffix)
            } else {
                format!(
                    "{}.call({}){}",
                    callee_str,
                    join_exprs(arguments),
                    extra_suffix
                )
            }
        }
    } else {
        format!("{}({}){}", callee_str, join_exprs(arguments), extra_suffix)
    }
}

// Canonical expression formatter used by Display and Codegen.
//
// Every other formatter in this file (`format_expr_with_parens`, `join_exprs`,
// `format_call`, `format_object_property`) recurses through here, so one bound at
// this door covers the whole tree. See `crate::ir::depth` for why it exists and
// what it is worth: measured, `Display` dies at ~5,000 levels on a 2 MiB stack,
// and the deepest expression in a real 62k-function bundle is 79.
pub fn format_expr(expr: &Expression) -> String {
    let Some(_guard) = crate::ir::depth::DepthGuard::enter() else {
        return crate::ir::depth::TOO_DEEP_EXPR.to_string();
    };
    match expr {
        Expression::Value(v) => format!("{v}"),
        Expression::Binary { op, left, right } => {
            let prec = op.precedence();
            let (l_prec, r_prec) = if matches!(op, BinaryOp::Exp) {
                (prec + 1, prec)
            } else {
                (prec, prec + 1)
            };
            // `-a ** b` does not parse: the left of `**` cannot be a unary
            // expression, whatever the precedence says.
            let l = if matches!(op, BinaryOp::Exp)
                && matches!(left.as_ref(), Expression::Unary { .. })
            {
                format!("({})", format_expr(left))
            } else {
                format_expr_with_parens(left, l_prec)
            };
            let r = format_expr_with_parens(right, r_prec);
            format!("{l} {op} {r}")
        }
        Expression::Unary { op, operand } => match operand.as_ref() {
            Expression::Binary { .. } | Expression::Conditional { .. } => {
                format!("{op}({})", format_expr(operand))
            }
            _ => match global_under_typeof(*op, operand) {
                Some(name) => format!("{op}{name}"),
                None => format!("{op}{}", format_expr(operand)),
            },
        },
        Expression::Conditional {
            condition,
            then_expr,
            else_expr,
        } => {
            format!(
                "{} ? {} : {}",
                format_expr(condition),
                format_expr(then_expr),
                format_expr(else_expr)
            )
        }
        Expression::Member {
            object,
            property,
            optional,
        } => {
            if !*optional {
                if let Expression::Value(crate::ir::Value::Global) = &**object {
                    if let PropertyKey::Ident(name) = property {
                        if is_builtin_global(name) {
                            return name.clone();
                        }
                    }
                }
                if let Expression::Value(crate::ir::Value::Binding(crate::ir::Binding::Variable(
                    v,
                ))) = &**object
                {
                    if v == "globalThis" {
                        if let PropertyKey::Ident(name) = property {
                            if is_standard_builtin(name) {
                                return name.clone();
                            }
                        }
                    }
                }
            }
            let obj = format_expr(object);
            let opt = if *optional { "?" } else { "" };
            if opt.is_empty() {
                if let PropertyKey::Ident(name) = property {
                    if obj == "globalThis" && is_standard_builtin(name) {
                        return name.clone();
                    }
                }
            }
            format_member_access(&obj, opt, property)
        }
        Expression::Call { callee, arguments } => {
            if let Expression::Member {
                object,
                property: super::PropertyKey::Ident(method),
                ..
            } = callee.as_ref()
            {
                if method == "apply" && arguments.len() >= 3 {
                    let args_str = format_expr(&arguments[arguments.len() - 1]);
                    if args_str == "arguments"
                        && apply_needs_no_receiver(object, &arguments[arguments.len() - 2])
                    {
                        return format!("{}(...arguments)", format_expr(object));
                    }
                }
            }
            format_call(callee, arguments, "")
        }
        Expression::New { callee, arguments } => {
            format!("new {}({})", format_expr(callee), join_exprs(arguments))
        }
        Expression::Array { elements } => {
            let elems: Vec<String> = elements
                .iter()
                .map(|e| e.as_ref().map(format_expr).unwrap_or_default())
                .collect();
            format!("[{}]", elems.join(", "))
        }
        Expression::Object { properties } => {
            if properties.is_empty() {
                "{}".to_string()
            } else {
                let props: Vec<String> = properties.iter().map(format_property).collect();
                format!("{{ {} }}", props.join(", "))
            }
        }
        Expression::Function {
            id,
            name,
            is_arrow,
            is_async,
            is_generator,
            ..
        } => {
            let async_prefix = if *is_async { "async " } else { "" };
            let gen_star = if *is_generator { "*" } else { "" };
            match (is_arrow, name) {
                (true, Some(n)) => format!("{async_prefix}function {n}() {{ ... }}"),
                (true, None) => format!("{async_prefix}() => {{ ... }}"),
                (false, Some(n)) => format!("{async_prefix}function{gen_star} {n}() {{ ... }}"),
                (false, None) => format!(
                    "/* F{} */ {}function{}() {{ ... }}",
                    id.0, async_prefix, gen_star
                ),
            }
        }
        Expression::Assignment { target, value } => {
            format!("{target} = {}", format_expr(value))
        }
        Expression::Spread(inner) => format!("...{}", format_expr(inner)),
        Expression::TemplateLiteral {
            quasis,
            expressions,
        } => {
            let mut out = String::from("`");
            for (i, quasi) in quasis.iter().enumerate() {
                out.push_str(quasi);
                if let Some(expr) = expressions.get(i) {
                    out.push_str(&format!("${{{}}}", format_expr(expr)));
                }
            }
            out.push('`');
            out
        }
        Expression::RegExp { pattern, flags } => format!("/{pattern}/{flags}"),
        Expression::Yield { value, delegate } => {
            if *delegate {
                format!("yield* {}", format_expr(value))
            } else {
                format!("yield {}", format_expr(value))
            }
        }
        Expression::Await(value) => format!("await {}", format_expr(value)),
        Expression::JSXElement {
            tag,
            attributes,
            children,
        } => {
            let mut attrs = Vec::new();
            for (key, val) in attributes {
                // If the value is a string constant without expressions, we could ideally render `key="value"`,
                // but for simplicity we render `key={value}` until refinement.
                attrs.push(format!("{}={{{}}}", key, format_expr(val)));
            }
            let attr_str = if attrs.is_empty() {
                String::new()
            } else {
                format!(" {}", attrs.join(" "))
            };
            let tag = tag.jsx_tag_text().unwrap_or_else(|| format_expr(tag));

            if children.is_empty() {
                format!("<{tag}{attr_str} />")
            } else {
                let child_str = children
                    .iter()
                    .map(format_expr)
                    .collect::<Vec<_>>()
                    .join("");
                format!("<{tag}{attr_str}>{child_str}</{tag}>")
            }
        }
        Expression::Unknown { opcode, operands } => {
            format!("/* {} {} */", opcode, operands.join(", "))
        }
    }
}

// The global a `typeof` asks about, which is safe to name bare whether it is
// there or not: `typeof globalThis.window` as `typeof window`.
//
// Elsewhere only a read off `Value::Global` itself prints bare. That is the
// source's bare `fetch` (`TryGetById`, which throws when there is none);
// `globalThis.fetch` reads `globalThis` first and is `undefined` then, so it
// keeps the longer form for all but the globals every engine has
// (`is_standard_builtin`).
pub(crate) fn global_under_typeof(op: UnaryOp, operand: &Expression) -> Option<&str> {
    let Expression::Member {
        object,
        property: PropertyKey::Ident(name),
        optional: false,
    } = operand
    else {
        return None;
    };
    (op == UnaryOp::TypeOf && is_builtin_global(name) && format_expr(object) == "globalThis")
        .then_some(name)
}

// Globals every ECMAScript engine this bytecode ran on has, so loading one does
// nothing. A missing global throws when it is read, which rules out the host's
// (`fetch`, `window`) and the standard ones Hermes lacks or gained late
// (`SharedArrayBuffer`, `Intl`, `WeakRef`, `BigInt`, `Promise`): a dead load of
// one of those may be a feature test. Narrower than `is_builtin_global`.
pub(crate) fn is_standard_builtin(name: &str) -> bool {
    matches!(
        name,
        "Object"
            | "Function"
            | "Array"
            | "String"
            | "Number"
            | "Boolean"
            | "Symbol"
            | "Math"
            | "JSON"
            | "Date"
            | "RegExp"
            | "Reflect"
            | "Proxy"
            | "Map"
            | "Set"
            | "WeakMap"
            | "WeakSet"
            | "Error"
            | "TypeError"
            | "RangeError"
            | "ReferenceError"
            | "SyntaxError"
            | "URIError"
            | "EvalError"
            | "ArrayBuffer"
            | "DataView"
            | "Int8Array"
            | "Uint8Array"
            | "Uint8ClampedArray"
            | "Int16Array"
            | "Uint16Array"
            | "Int32Array"
            | "Uint32Array"
            | "Float32Array"
            | "Float64Array"
            | "parseInt"
            | "parseFloat"
            | "isNaN"
            | "isFinite"
            | "encodeURI"
            | "decodeURI"
            | "encodeURIComponent"
            | "decodeURIComponent"
    )
}

// Methods of strings, arrays, functions and dates that a call by member name
// means, whatever it is called on. Names an app's own objects use as readily
// (`router.push`, `cache.get`, `text.replace`) are left out, and so are those of
// promises, which React Native brings its own of.
pub(crate) fn is_standard_method(name: &str) -> bool {
    matches!(
        name,
        "apply"
            | "at"
            | "bind"
            | "call"
            | "charAt"
            | "charCodeAt"
            | "codePointAt"
            | "concat"
            | "endsWith"
            | "every"
            | "filter"
            | "findIndex"
            | "findLast"
            | "findLastIndex"
            | "flat"
            | "flatMap"
            | "forEach"
            | "hasOwnProperty"
            | "includes"
            | "indexOf"
            | "isPrototypeOf"
            | "join"
            | "lastIndexOf"
            | "localeCompare"
            | "map"
            | "matchAll"
            | "padEnd"
            | "padStart"
            | "propertyIsEnumerable"
            | "reduce"
            | "reduceRight"
            | "replaceAll"
            | "shift"
            | "slice"
            | "some"
            | "sort"
            | "splice"
            | "split"
            | "startsWith"
            | "subarray"
            | "substr"
            | "substring"
            | "toFixed"
            | "toISOString"
            | "toLocaleLowerCase"
            | "toLocaleString"
            | "toLocaleUpperCase"
            | "toLowerCase"
            | "toPrecision"
            | "toString"
            | "toUpperCase"
            | "trim"
            | "trimEnd"
            | "trimStart"
            | "unshift"
            | "valueOf"
    )
}

pub fn is_builtin_global(name: &str) -> bool {
    matches!(
        name,
        "Object"
            | "Array"
            | "Function"
            | "String"
            | "Number"
            | "Boolean"
            | "Symbol"
            | "Math"
            | "JSON"
            | "Date"
            | "RegExp"
            | "Promise"
            | "Proxy"
            | "Reflect"
            | "Map"
            | "Set"
            | "WeakMap"
            | "WeakSet"
            | "WeakRef"
            | "Error"
            | "TypeError"
            | "RangeError"
            | "ReferenceError"
            | "SyntaxError"
            | "URIError"
            | "EvalError"
            | "ArrayBuffer"
            | "SharedArrayBuffer"
            | "DataView"
            | "Int8Array"
            | "Uint8Array"
            | "Uint8ClampedArray"
            | "Int16Array"
            | "Uint16Array"
            | "Int32Array"
            | "Uint32Array"
            | "Float32Array"
            | "Float64Array"
            | "BigInt64Array"
            | "BigUint64Array"
            | "BigInt"
            | "Intl"
            | "Atomics"
            | "console"
            | "setTimeout"
            | "setInterval"
            | "clearTimeout"
            | "clearInterval"
            | "parseInt"
            | "parseFloat"
            | "isNaN"
            | "isFinite"
            | "encodeURI"
            | "decodeURI"
            | "encodeURIComponent"
            | "decodeURIComponent"
            | "NaN"
            | "Infinity"
            | "undefined"
            | "queueMicrotask"
            | "structuredClone"
            | "atob"
            | "btoa"
            | "fetch"
            | "Request"
            | "Response"
            | "Headers"
            | "URL"
            | "URLSearchParams"
            | "TextEncoder"
            | "TextDecoder"
            | "AbortController"
            | "AbortSignal"
            | "FormData"
            | "Blob"
            | "File"
            | "FileReader"
            | "performance"
            | "navigator"
            | "location"
            | "document"
            | "window"
            | "alert"
            | "confirm"
            | "prompt"
            | "HermesInternal"
            | "HermesBuiltin"
            | "__DEV__"
            | "ErrorUtils"
            | "__d"
            | "__r"
            | "requestAnimationFrame"
            | "cancelAnimationFrame"
            | "requestIdleCallback"
            | "cancelIdleCallback"
            | "setImmediate"
            | "clearImmediate"
            | "reportError"
            | "global"
            | "self"
            | "globalThis"
            | "process"
            | "Buffer"
            | "module"
            | "exports"
            | "require"
            | "WebSocket"
            | "XMLHttpRequest"
            | "Event"
            | "EventTarget"
            | "ReadableStream"
            | "WritableStream"
            | "TransformStream"
            | "DOMRect"
            | "DOMRectReadOnly"
            | "crypto"
            | "unescape"
            | "escape"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{BinaryOp, Constant, Value};

    #[test]
    fn test_precedence_parens() {
        let expr = Expression::binary(
            BinaryOp::Mul,
            Expression::binary(
                BinaryOp::Add,
                Expression::register(0),
                Expression::register(1),
            ),
            Expression::register(2),
        );
        assert_eq!(format!("{expr}"), "(r0 + r1) * r2");
    }
    #[test]
    fn test_format_expr_matches_display() {
        // Ensure format_expr and Display produce identical output
        let expr = Expression::binary(
            BinaryOp::Add,
            Expression::Value(Value::Binding(crate::ir::Binding::Register(0))),
            Expression::Value(Value::Constant(Constant::Integer(42))),
        );
        assert_eq!(format_expr(&expr), format!("{expr}"));
    }

    #[test]
    fn test_exp_right_associativity() {
        // a ** b ** c should NOT add parens (right-associative, natural grouping)
        let expr = Expression::binary(
            BinaryOp::Exp,
            Expression::register(0),
            Expression::binary(
                BinaryOp::Exp,
                Expression::register(1),
                Expression::register(2),
            ),
        );
        assert_eq!(format!("{expr}"), "r0 ** r1 ** r2");

        // (a ** b) ** c MUST add parens on left (overrides right-associativity)
        let expr = Expression::binary(
            BinaryOp::Exp,
            Expression::binary(
                BinaryOp::Exp,
                Expression::register(0),
                Expression::register(1),
            ),
            Expression::register(2),
        );
        assert_eq!(format!("{expr}"), "(r0 ** r1) ** r2");
    }

    #[test]
    fn special_property_names_use_brackets() {
        use crate::ir::Value;
        let expr = Expression::Member {
            object: Box::new(Expression::Value(Value::Binding(
                crate::ir::Binding::Variable("obj".into()),
            ))),
            property: PropertyKey::Ident("#private".into()),
            optional: false,
        };
        assert_eq!(format!("{expr}"), "obj[\"#private\"]");
        let expr = Expression::Member {
            object: Box::new(Expression::Value(Value::Binding(
                crate::ir::Binding::Variable("obj".into()),
            ))),
            property: PropertyKey::Ident("@wry/context:Slot".into()),
            optional: false,
        };
        assert_eq!(format!("{expr}"), "obj[\"@wry/context:Slot\"]");
    }

    #[test]
    fn apply_with_a_receiver_keeps_it() {
        use crate::ir::{Constant, Value};
        let var =
            |n: &str| Expression::Value(Value::Binding(crate::ir::Binding::Variable(n.into())));
        let undefined = Expression::Value(Value::Constant(Constant::Undefined));
        assert!(apply_needs_no_receiver(&var("f"), &undefined));
        assert!(!apply_needs_no_receiver(&var("f"), &var("s")));
        let read = Expression::member(var("o"), "m");
        assert!(apply_needs_no_receiver(&read, &var("o")));
        assert!(!apply_needs_no_receiver(&read, &var("s")));
    }
}
