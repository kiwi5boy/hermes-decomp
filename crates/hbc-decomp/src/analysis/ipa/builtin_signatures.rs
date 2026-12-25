// The names JavaScript's own functions document for their parameters:
// `setTimeout(p, q)` calls `p` a callback and `q` a delay, whoever calls it.
//
// Names are those of MDN's syntax sections, with `callback` for `func` /
// `callbackFn` and `target` / `key` for the object and property of the functions
// that define or read one. `-` stands for a name that says nothing of the value
// (`obj`, `value`, `string`, `iterable`) or only repeats the call
// (`encodeURIComponent(uriComponent)`).
//
// `Object.create(proto)` is left out: every parameter it named, 27 on five bundles,
// was the base class of an inheritance helper (`b === null ? Object.create(b) : ...`).
//
// Hermes's private builtins (`HermesBuiltin.copyDataProperties`) are not here:
// they are how the compiler writes templates, spreads and rests, and their
// parameters are no values of the source.

use crate::ir::{Expression, PropertyKey, Value};

/// The documented name of argument `index` of a call with `count` arguments.
/// Only for a function read off the global object: a local of the name is
/// another function.
pub(super) fn documented_name(
    callee: &Expression,
    index: usize,
    count: usize,
) -> Option<&'static str> {
    let path = global_path(callee)?;
    let names = match path.as_slice() {
        ["Object", "defineProperty"] => "target key descriptor",
        ["Object", "defineProperties"] => "target props",
        ["Object", "assign"] => "target",
        ["Object", "setPrototypeOf"] => "- prototype",
        ["Object", "getOwnPropertyDescriptor" | "hasOwn"] => "- key",
        ["Reflect", "get"] => "target key receiver",
        ["Reflect", "set"] => "target key - receiver",
        ["Reflect", "has" | "deleteProperty" | "getOwnPropertyDescriptor"] => "target key",
        ["Reflect", "defineProperty"] => "target key attributes",
        ["Reflect", "getPrototypeOf" | "ownKeys"] => "target",
        ["Reflect", "setPrototypeOf"] => "target prototype",
        ["Reflect", "apply"] => "target thisArgument argumentsList",
        ["Reflect", "construct"] => "target argumentsList newTarget",
        ["Symbol", "for"] => "key",
        ["JSON", "parse"] => "text reviver",
        ["JSON", "stringify"] => "- replacer space",
        ["Array", "from"] => "- mapFn thisArg",
        ["Math", "pow"] => "base exponent",
        ["Promise", "reject"] => "reason",
        ["parseInt"] | ["Number", "parseInt"] => "- radix",
        ["encodeURI"] => "uri",
        ["decodeURI" | "decodeURIComponent"] => "encodedURI",
        ["atob"] => "encodedData",
        ["btoa"] => "stringToEncode",
        ["setTimeout" | "setInterval"] => "callback delay",
        ["setImmediate" | "queueMicrotask" | "requestAnimationFrame"] => "callback",
        ["clearTimeout"] => "timeoutID",
        ["clearInterval"] => "intervalID",
        ["cancelAnimationFrame"] => "requestID",
        ["fetch"] => "resource options",
        ["addEventListener" | "removeEventListener"] => "type listener options",
        ["RegExp"] => "pattern flags",
        ["Error" | "TypeError" | "RangeError" | "SyntaxError" | "ReferenceError"] => "message",
        ["Date", "UTC"] => DATE_PARTS,
        // Alone, it is a time or a date as text.
        ["Date"] if count > 1 => DATE_PARTS,
        ["Promise"] => "executor",
        ["Proxy"] => "target handler",
        ["WeakRef"] => "target",
        ["URL"] => "url base",
        ["WebSocket"] => "url protocols",
        ["DataView"] => "buffer byteOffset byteLength",
        // Alone, it is a length, a buffer or a list.
        ["Uint8Array" | "Uint8ClampedArray" | "Int8Array" | "Uint16Array" | "Int16Array"
        | "Uint32Array" | "Int32Array" | "Float32Array" | "Float64Array"]
            if count > 1 =>
        {
            "buffer byteOffset length"
        }
        ["Intl", "NumberFormat" | "DateTimeFormat"] => "locales options",
        _ => return None,
    };
    names.split(' ').nth(index).filter(|n| *n != "-")
}

const DATE_PARTS: &str = "year monthIndex day hours minutes seconds milliseconds";

// `Object.defineProperty` as its names after the global object, which
// `globalThis` and the like name again.
fn global_path(callee: &Expression) -> Option<Vec<&str>> {
    let Expression::Member {
        object,
        property: PropertyKey::Ident(name) | PropertyKey::String(name),
        ..
    } = callee
    else {
        return None;
    };
    let mut path = match object.as_ref() {
        Expression::Value(Value::Global) => Vec::new(),
        object => global_path(object)?,
    };
    if !(path.is_empty() && matches!(name.as_str(), "globalThis" | "window" | "global" | "self")) {
        path.push(name);
    }
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::Binding;

    fn global(path: &[&str]) -> Expression {
        path.iter().fold(Expression::Value(Value::Global), |e, n| {
            Expression::member(e, n)
        })
    }

    #[test]
    fn a_global_function_names_its_arguments() {
        let name = |path: &[&str], i, n| documented_name(&global(path), i, n);
        assert_eq!(name(&["setTimeout"], 1, 2), Some("delay"));
        assert_eq!(name(&["window", "setTimeout"], 0, 2), Some("callback"));
        assert_eq!(
            name(&["Object", "defineProperty"], 2, 3),
            Some("descriptor")
        );
        assert_eq!(name(&["Date"], 0, 1), None);
        assert_eq!(name(&["Date"], 0, 3), Some("year"));
        // Vague, or past the documented ones.
        assert_eq!(name(&["JSON", "stringify"], 0, 1), None);
        assert_eq!(name(&["setTimeout"], 2, 3), None);
    }

    #[test]
    fn a_local_of_the_name_is_another_function() {
        let local = Expression::Value(Value::Binding(Binding::Variable("setTimeout".into())));
        assert_eq!(documented_name(&local, 0, 2), None);
        let method = Expression::member(local, "defineProperty");
        assert_eq!(documented_name(&method, 0, 3), None);
    }
}
