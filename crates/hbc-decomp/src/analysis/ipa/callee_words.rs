// Whether the name of a called function says what its argument is.
//
// `useQueryClient(p)` and `getInputForChannelId(p)` name what they are given:
// the word is the function's own, so it holds for each of its callers, where a
// name taken from a call site is one caller's.
//
// `getRootSpan(p)` and `toArrayBuffer(p)` name what they return, not `p`.

use crate::ir::{Binding, Expression, PropertyKey, Value};

/// The name a call goes by, unless the function belongs to a builtin
/// (`Array.isArray`), whose words are the language's.
pub(super) fn called_name(callee: &Expression) -> Option<&str> {
    match callee {
        Expression::Value(Value::Binding(Binding::Variable(name))) => Some(&name.name),
        Expression::Member {
            object, property, ..
        } => {
            let (PropertyKey::Ident(name) | PropertyKey::String(name)) = property else {
                return None;
            };
            (!is_builtin(object)).then_some(name.as_str())
        }
        _ => None,
    }
}

fn is_builtin(object: &Expression) -> bool {
    let name = match object {
        Expression::Value(Value::Binding(Binding::Variable(name))) => &name.name,
        Expression::Member {
            property: PropertyKey::Ident(name) | PropertyKey::String(name),
            ..
        } => name,
        _ => return false,
    };
    crate::ir::expr::display::is_builtin_global(name)
}

/// `name` as `callee` confirms it: without the number that kept it apart from
/// another parameter of its function, where the callee has the word without it.
pub(super) fn confirmed_by<'n>(callee: &str, name: &'n str) -> Option<&'n str> {
    let callee = words(callee);
    let bare = name.trim_end_matches(|c: char| c.is_ascii_digit());
    [name, bare]
        .into_iter()
        .find(|n| !is_vague(n) && names_an_argument(&callee, &words(n)))
}

fn names_an_argument(callee: &[String], name: &[String]) -> bool {
    if name.is_empty() || name.len() > callee.len() {
        return false;
    }
    let returned = returned_word(callee);
    (0..=callee.len() - name.len())
        .filter(|&at| callee[at..at + name.len()] == *name)
        .any(|at| !returned.is_some_and(|r| (at..at + name.len()).contains(&r)))
}

// The word for what the function returns: the last before a preposition, after a
// verb that returns its object or after `to`. `getInputForChannelId` returns the
// input, `bufferLikeToArrayBuffer` the buffer, `getChannelName` the name.
fn returned_word(callee: &[String]) -> Option<usize> {
    let verb = match callee.first()?.as_str() {
        "get" | "find" | "fetch" | "create" | "make" | "build" | "generate" | "compute" => 0,
        _ => callee.iter().position(|w| w == "to")?,
    };
    let object = callee[verb + 1..]
        .iter()
        .take_while(|w| !matches!(w.as_str(), "by" | "for" | "from" | "of" | "in" | "with"))
        .count();
    (object > 0).then_some(verb + object)
}

// Words that say nothing of the value wherever they stand.
fn is_vague(name: &str) -> bool {
    let bare = name.trim_matches(|c: char| c == '_' || c.is_ascii_digit());
    bare.len() < 3
        || matches!(
            bare,
            "arr"
                | "current"
                | "data"
                | "element"
                | "flag"
                | "func"
                | "index"
                | "item"
                | "items"
                | "iter"
                | "obj"
                | "props"
                | "result"
                | "self"
                | "str"
                | "num"
                | "tmp"
                | "value"
        )
}

// The camelCase words of a name, in lower case: `parseURLId2` is parse, url, id2.
fn words(name: &str) -> Vec<String> {
    let chars: Vec<char> = name.chars().collect();
    let mut words = vec![String::new()];
    for (i, &c) in chars.iter().enumerate() {
        if !c.is_alphanumeric() {
            words.push(String::new());
            continue;
        }
        let after_lower = i > 0 && !chars[i - 1].is_uppercase();
        let before_lower = chars.get(i + 1).is_some_and(|n| n.is_lowercase());
        if c.is_uppercase() && (after_lower || before_lower) {
            words.push(String::new());
        }
        if let Some(word) = words.last_mut() {
            word.extend(c.to_lowercase());
        }
    }
    words.retain(|w| !w.is_empty());
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_camel_case() {
        assert_eq!(words("parseURLId2"), ["parse", "url", "id2"]);
        assert_eq!(words("_requestID"), ["request", "id"]);
        assert_eq!(words("GUILD_ROLE"), ["guild", "role"]);
    }

    #[test]
    fn a_whole_word_of_the_callee_names_its_argument() {
        let yes = |callee, name| assert_eq!(confirmed_by(callee, name), Some(name), "{callee}");
        yes("useQueryClient", "queryClient");
        yes("getBestActiveInputForChannelId", "channelId");
        yes("getChannelName", "channel");
        yes("isValidReportIDFromPath", "reportID");
        yes("convertDateToString", "date");
        yes("decodeBase64", "base64");
        assert_eq!(confirmed_by("isGroupPolicy", "policy2"), Some("policy"));
    }

    #[test]
    fn what_the_callee_returns_or_part_of_a_word_does_not() {
        let no = |callee, name| assert_eq!(confirmed_by(callee, name), None, "{callee}");
        no("getRootSpan", "rootSpan");
        no("getPrototypeOf", "prototypeOf");
        no("getSdkMetadataForEnvelopeHeader", "metadata");
        no("bufferLikeToArrayBuffer", "arrayBuffer");
        no("toString", "string");
        no("createElement", "element");
        no("isArrayLike", "arr");
        no("filterCards", "card");
        no("removeItem", "item2");
    }
}
