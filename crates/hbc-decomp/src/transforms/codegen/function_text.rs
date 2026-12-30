// A function as it prints, with where its parts are: a method of a class or a literal is
// put together from them, and a function whose own name binds nothing prints without it.
use super::template_lines;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FunctionText {
    text: String,
    // `None` for text that is the app's own (a worklet's source).
    head: Option<Head>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Head {
    is_async: bool,
    is_generator: bool,
    // `None` for an arrow too.
    name: Option<String>,
    // Where the parameter list starts and where its `)` is behind us.
    params: usize,
    params_end: usize,
    // The value of `(a) => value`, without parentheses put around it.
    value: Option<(usize, usize)>,
}

impl FunctionText {
    pub fn foreign(text: String) -> Self {
        FunctionText { text, head: None }
    }

    // `body` with its braces.
    pub fn function(
        (is_async, is_generator): (bool, bool),
        name: Option<&str>,
        params: &str,
        body: &str,
    ) -> Self {
        let mut text = function_word(is_async, is_generator).to_string();
        if let Some(name) = name {
            text.push(' ');
            text.push_str(name);
        }
        let start = text.len();
        text.push_str(&format!("({params})"));
        let params_end = text.len();
        text.push_str(&format!(" {body}"));
        FunctionText {
            text,
            head: Some(Head {
                is_async,
                is_generator,
                name: name.map(str::to_string),
                params: start,
                params_end,
                value: None,
            }),
        }
    }

    // `body` with its braces, or a value.
    pub fn arrow(is_async: bool, params: &str, body: Result<&str, &str>) -> Self {
        let mut text = if is_async { "async " } else { "" }.to_string();
        let start = text.len();
        text.push_str(&format!("({params})"));
        let params_end = text.len();
        text.push_str(" => ");
        let value = match body {
            Ok(block) => {
                text.push_str(block);
                None
            }
            Err(value) => {
                // `=> {` opens a body.
                let wrapped = ["{", "function", "async function"]
                    .iter()
                    .any(|s| value.starts_with(s));
                let from = text.len() + usize::from(wrapped);
                if wrapped {
                    text.push_str(&format!("({value})"));
                } else {
                    text.push_str(value);
                }
                Some((from, from + value.len()))
            }
        };
        FunctionText {
            text,
            head: Some(Head {
                is_async,
                is_generator: false,
                name: None,
                params: start,
                params_end,
                value,
            }),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }

    // How many functions in it could not be printed.
    pub fn holes(&self) -> usize {
        self.text.matches(super::BODY_HOLE).count()
    }

    pub fn is_foreign(&self) -> bool {
        self.head.is_none()
    }

    pub fn name(&self) -> Option<&str> {
        self.head.as_ref()?.name.as_deref()
    }

    // As it stands in code at `indent`: the first line stays, the rest take it.
    pub(super) fn at(&self, indent: &str) -> String {
        indented(&self.text, indent)
    }

    // The same without its name.
    pub(super) fn nameless_at(&self, indent: &str) -> String {
        match &self.head {
            Some(h) if h.name.is_some() => {
                let word = function_word(h.is_async, h.is_generator);
                format!("{word}{}", indented(&self.text[h.params..], indent))
            }
            _ => self.at(indent),
        }
    }

    // As a method named `key`: `async *key(a) {…}`, and `(a) => value` as
    // `key(a) { return value; }`.
    pub(super) fn method_at(&self, key: &str, indent: &str) -> Option<String> {
        let h = self.head.as_ref()?;
        let word = if h.is_async { "async " } else { "" };
        let star = if h.is_generator { "*" } else { "" };
        let part = |from: usize, to: usize| indented(&self.text[from..to], indent);
        let params = part(h.params, h.params_end);
        let body = match h.value {
            Some((from, to)) => {
                format!("{{\n{indent}  return {};\n{indent}}}", part(from, to))
            }
            None => {
                let body = self.text[h.params_end..].trim_start();
                let body = body.strip_prefix("=>").unwrap_or(body).trim_start();
                indented(body, indent)
            }
        };
        Some(format!("{word}{star}{key}{params} {body}"))
    }
}

fn function_word(is_async: bool, is_generator: bool) -> &'static str {
    match (is_async, is_generator) {
        (false, false) => "function",
        (false, true) => "function*",
        (true, false) => "async function",
        (true, true) => "async function*",
    }
}

fn indented(text: &str, indent: &str) -> String {
    if indent.is_empty() {
        return text.to_string();
    }
    let mut lines = text.lines();
    let mut out = lines.next().unwrap_or_default().to_string();
    for line in lines {
        out.push('\n');
        template_lines::indent_line(&mut out, line, indent);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_method_is_put_together_from_the_parts() {
        let plain = (false, false);
        let f = |kind, name, params, body| FunctionText::function(kind, name, params, body);
        for (text, key, indent, want) in [
            (
                f(plain, Some("one"), "a, b", "{\n  return a;\n}"),
                "one",
                "",
                "one(a, b) {\n  return a;\n}",
            ),
            (
                f((true, false), Some("f"), "", "{\n}"),
                "load",
                "",
                "async load() {\n}",
            ),
            (
                f((true, true), Some("f"), "", "{\n}"),
                "load",
                "",
                "async *load() {\n}",
            ),
            (
                f((false, true), Some("f"), "", "{\n}"),
                "items",
                "  ",
                "*items() {\n  }",
            ),
            (f(plain, None, "", "{\n}"), "\"a b\"", "", "\"a b\"() {\n}"),
            (
                FunctionText::arrow(false, "x = (a) => a", Ok("{\n  return x;\n}")),
                "id",
                "",
                "id(x = (a) => a) {\n  return x;\n}",
            ),
            (
                FunctionText::arrow(true, "x", Err("x.y")),
                "get",
                "",
                "async get(x) {\n  return x.y;\n}",
            ),
            (
                FunctionText::arrow(false, "", Err("{ a: 1 }")),
                "make",
                "",
                "make() {\n  return { a: 1 };\n}",
            ),
            (
                FunctionText::arrow(false, "", Err("(a || b)(c)")),
                "go",
                "  ",
                "go() {\n    return (a || b)(c);\n  }",
            ),
        ] {
            assert_eq!(text.method_at(key, indent).as_deref(), Some(want));
        }
        let worklet = FunctionText::foreign("/* worklet */ function f() {}".to_string());
        assert_eq!(worklet.method_at("f", ""), None);
    }

    #[test]
    fn only_a_named_function_loses_its_name() {
        let named = FunctionText::function((true, true), Some("f"), "a", "{\n}");
        assert_eq!(named.as_str(), "async function* f(a) {\n}");
        assert_eq!(named.nameless_at("  "), "async function*(a) {\n  }");
        let arrow = FunctionText::arrow(false, "a", Err("{ a }"));
        assert_eq!(arrow.nameless_at(""), "(a) => ({ a })");
    }
}
