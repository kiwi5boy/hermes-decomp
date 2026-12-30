// `let a; let b; ({ a, b } = x);` printed as `const { a, b } = x;`.
//
// The declaration pass declares a pattern's names at the top of the block, as
// two patterns can share a name. Here the block has printed, functions nested
// in it included, so whether a name occurs between its `let` and the pattern
// is a question about the text, and every use of it is in the block's text.

use super::esm_lines::Line;
use super::Codegen;
use crate::ir::{AssignTarget, Binding, Expression, Statement};
use std::collections::{HashMap, HashSet};

// One statement of the block as printed, with its index in the block.
pub(super) type Piece = (usize, String);

// A pattern assigned as a statement.
struct Pattern {
    names: Vec<String>,
    // Each with how many of the names are bound before it runs.
    defaults: Vec<(usize, String)>,
    text: String,
    value: String,
}

impl Codegen {
    pub(super) fn declare_patterns(&mut self, statements: &[Statement], pieces: &mut [Piece]) {
        let is_pattern = |s: &Statement| {
            matches!(
                s,
                Statement::Assign {
                    target: AssignTarget::DestructuringObject(_)
                        | AssignTarget::DestructuringObjectRest { .. }
                        | AssignTarget::DestructuringArray(_)
                        | AssignTarget::DestructuringArrayRest { .. },
                    ..
                }
            )
        };
        if !statements.iter().any(is_pattern) {
            return;
        }
        let indent = self.current_indent();
        let patterns: Vec<Option<Pattern>> = pieces
            .iter()
            .map(|(i, text)| self.assigned_pattern(&statements[*i], &indent, text))
            .collect();
        let mut texts: Vec<&mut String> = pieces.iter_mut().map(|(_, t)| t).collect();
        declare(&indent, patterns, &mut texts, &[]);
    }

    fn assigned_pattern(&mut self, stmt: &Statement, indent: &str, text: &str) -> Option<Pattern> {
        let Statement::Assign { target, .. } = stmt else {
            return None;
        };
        if matches!(target, AssignTarget::Binding(_)) {
            return None;
        }
        let mut names = Vec::new();
        let mut defaults = Vec::new();
        bound_names(target, &mut names, &mut defaults)?;
        let defaults = defaults
            .iter()
            .map(|(n, d)| (*n, self.generate_expr(d)))
            .collect();
        let pattern = self.generate_assign_target(target);
        let value = unwrapped(text.strip_prefix(indent)?)?
            .strip_prefix(pattern.as_str())?
            .strip_prefix(" = ")?
            .to_string();
        Some(Pattern {
            names,
            defaults,
            text: pattern,
            value,
        })
    }
}

// The same for a module's top level, whose lines the ESM pass has rewritten as
// text by the time they are settled. `after` prints below them.
pub(super) fn declare_module_patterns(lines: &mut [Line], after: &[String]) {
    let mut texts: Vec<String> = lines.iter().map(|l| l.text().into_owned()).collect();
    let patterns: Vec<Option<Pattern>> = texts.iter().map(|l| plain_pattern(l)).collect();
    declare(
        "",
        patterns,
        &mut texts.iter_mut().collect::<Vec<_>>(),
        after,
    );
    for (line, text) in lines.iter_mut().zip(texts) {
        if let Some(code) = line.code_mut() {
            *code = text;
        }
    }
}

// `({ a, "b-c": d } = value);` or `[a, , b] = value;`: names only, no default
// and nothing nested.
fn plain_pattern(line: &str) -> Option<Pattern> {
    let (pattern, names, value) = split_pattern(unwrapped(line)?)?;
    Some(Pattern {
        names: names.into_iter().map(str::to_string).collect(),
        defaults: Vec::new(),
        text: pattern.to_string(),
        value: value.to_string(),
    })
}

// The names a module-level line `const { a, b } = x;` binds.
pub(super) fn declared_names(line: &str) -> Vec<&str> {
    ["const ", "let "]
        .iter()
        .find_map(|kind| line.strip_prefix(kind))
        .and_then(split_pattern)
        .map(|(_, names, _)| names)
        .unwrap_or_default()
}

// The pattern of `{ a, "b-c": d } = value`, its names and the value.
fn split_pattern(text: &str) -> Option<(&str, Vec<&str>, &str)> {
    let close = match text.as_bytes().first()? {
        b'{' => "} = ",
        b'[' => "] = ",
        _ => return None,
    };
    let (pattern, value) = text.split_at(text.find(close)? + 1);
    let mut names = Vec::new();
    for item in pattern[1..pattern.len() - 1].split(',') {
        let item = item.trim();
        let name = item.rsplit_once(": ").map_or(item, |(_, n)| n);
        let name = name.strip_prefix("...").unwrap_or(name);
        if name.is_empty() {
            continue;
        }
        if !crate::util::is_valid_identifier(name) {
            return None;
        }
        names.push(name);
    }
    Some((pattern, names, value.strip_prefix(" = ")?))
}

// An assignment statement without its `;`, and without the parentheses an
// object pattern needs.
fn unwrapped(text: &str) -> Option<&str> {
    let text = text.strip_suffix(";\n")?;
    match text.strip_prefix('(') {
        Some(t) if t.starts_with('{') => t.strip_suffix(')'),
        _ => Some(text),
    }
}

fn declare(
    indent: &str,
    patterns: Vec<Option<Pattern>>,
    texts: &mut [&mut String],
    after: &[String],
) {
    // The names declared with no value so far: the pieces that declare each,
    // and store the `undefined` it has in it again.
    let mut open: HashMap<String, Vec<usize>> = HashMap::new();
    for (k, pattern) in patterns.into_iter().enumerate() {
        if let Some(line) = texts[k].strip_prefix(indent) {
            if let Some(name) = line
                .strip_prefix("let ")
                .and_then(|l| l.strip_suffix(";\n"))
                .filter(|n| crate::util::is_valid_identifier(n))
            {
                open.insert(name.to_string(), vec![k]);
                continue;
            }
            if let Some(at) = line
                .strip_suffix(" = undefined;\n")
                .and_then(|n| open.get_mut(n))
            {
                at.push(k);
                continue;
            }
        }
        if open.is_empty() {
            continue;
        }
        if let Some(p) = pattern.filter(|p| declares(p, &open)) {
            let set_again = p.names.iter().any(|n| {
                texts[k + 1..].iter().any(|t| writes(t, n)) || after.iter().any(|t| writes(t, n))
            });
            let kind = if set_again { "let" } else { "const" };
            for at in p.names.iter().filter_map(|n| open.remove(n)).flatten() {
                texts[at].clear();
            }
            *texts[k] = format!("{indent}{kind} {} = {};\n", p.text, p.value);
        }
        open.retain(|n, _| !mentions(texts[k], n));
    }
}

// Whether each name of the pattern is `open`. They are not set yet where the
// value and the defaults run.
fn declares(p: &Pattern, open: &HashMap<String, Vec<usize>>) -> bool {
    let distinct: HashSet<&String> = p.names.iter().collect();
    !p.names.is_empty()
        && distinct.len() == p.names.len()
        && p.names.iter().enumerate().all(|(at, n)| {
            open.contains_key(n)
                && !mentions(&p.value, n)
                && !p
                    .defaults
                    .iter()
                    .any(|(set, d)| at >= *set && mentions(d, n))
        })
}

// The variables a pattern sets, and its defaults; `None` when it sets anything
// else (`({ a: this.a } = x)` is no declaration).
fn bound_names<'a>(
    target: &'a AssignTarget,
    names: &mut Vec<String>,
    defaults: &mut Vec<(usize, &'a Expression)>,
) -> Option<()> {
    match target {
        AssignTarget::Binding(Binding::Variable(v)) => {
            names.push(crate::util::sanitize_identifier(v).to_string());
        }
        AssignTarget::DestructuringObject(props) => {
            for (_, t, d) in props {
                defaults.extend(d.iter().map(|d| (names.len(), d)));
                bound_names(t, names, defaults)?;
            }
        }
        AssignTarget::DestructuringObjectRest { properties, rest } => {
            for (_, t, d) in properties {
                defaults.extend(d.iter().map(|d| (names.len(), d)));
                bound_names(t, names, defaults)?;
            }
            bound_names(rest, names, defaults)?;
        }
        AssignTarget::DestructuringArray(items) => {
            for (t, d) in items.iter().flatten() {
                defaults.extend(d.iter().map(|d| (names.len(), d)));
                bound_names(t, names, defaults)?;
            }
        }
        AssignTarget::DestructuringArrayRest { elements, rest } => {
            for (t, d) in elements.iter().flatten() {
                defaults.extend(d.iter().map(|d| (names.len(), d)));
                bound_names(t, names, defaults)?;
            }
            bound_names(rest, names, defaults)?;
        }
        AssignTarget::Rest(inner) => bound_names(inner, names, defaults)?,
        _ => return None,
    }
    Some(())
}

// Where `name` occurs in `text` as a word that can be the variable: not as a
// property (`x.name`), though `...name` is one.
fn occurrences<'t>(text: &'t str, name: &'t str) -> impl Iterator<Item = usize> + 't {
    let bytes = text.as_bytes();
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b >= 0x80;
    text.match_indices(name)
        .map(|(at, _)| at)
        .filter(move |&at| {
            let before = &bytes[..at];
            let after = bytes.get(at + name.len());
            !before.last().is_some_and(|&b| word(b))
                && !after.is_some_and(|&b| word(b))
                && (!before.ends_with(b".") || before.ends_with(b"..."))
        })
}

fn mentions(text: &str, name: &str) -> bool {
    occurrences(text, name).next().is_some()
}

// Whether `text` may assign `name`. A default (`{ name = 1 }`) reads as one,
// which costs a `const` and nothing else.
fn writes(text: &str, name: &str) -> bool {
    occurrences(text, name).any(|at| {
        let before = &text[..at];
        let after = text[at + name.len()..].trim_start_matches(' ');
        // Another variable of the name, in a function or a block of its own.
        if before.ends_with("let ") || before.ends_with("const ") {
            return false;
        }
        if before.ends_with("++") || before.ends_with("--") || before.ends_with("for (") {
            return true;
        }
        if after.starts_with("++") || after.starts_with("--") {
            return true;
        }
        if let Some(rest) = after.strip_prefix('=') {
            return !rest.starts_with(['=', '>']);
        }
        let op = after.trim_start_matches(['+', '-', '*', '/', '%', '<', '>', '&', '|', '^', '?']);
        if op.len() < after.len() && op.starts_with('=') && !op.starts_with("==") {
            let sign = &after[..after.len() - op.len()];
            return !matches!(sign, "<" | ">");
        }
        // An element of a pattern assigned as a statement.
        let line = before.rsplit('\n').next().unwrap_or(before).trim_start();
        (line.starts_with("({") || line.starts_with('[')) && after.starts_with([',', '}', ']'])
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{Constant, Value};
    use crate::transforms::codegen::CodegenOptions;

    fn var(name: &str) -> Expression {
        Expression::Value(Value::Binding(Binding::Variable(name.into())))
    }
    fn unset(name: &str) -> Statement {
        Statement::let_stmt(
            name,
            Expression::Value(Value::Constant(Constant::Undefined)),
        )
    }
    fn target(name: &str) -> AssignTarget {
        AssignTarget::Binding(Binding::Variable(name.into()))
    }
    fn pattern(names: &[&str], value: Expression) -> Statement {
        Statement::Assign {
            target: AssignTarget::DestructuringObject(
                names
                    .iter()
                    .map(|n| (n.to_string(), target(n), None))
                    .collect(),
            ),
            value,
        }
    }
    fn print(stmts: &[Statement]) -> String {
        Codegen::new(CodegenOptions::new()).generate_statements(stmts)
    }

    #[test]
    fn a_pattern_declares_its_names() {
        let text = print(&[unset("a"), unset("b"), pattern(&["a", "b"], var("x"))]);
        assert_eq!(text, "const { a, b } = x;\n");
    }

    #[test]
    fn an_array_pattern_declares_its_names() {
        let stmt = Statement::Assign {
            target: AssignTarget::DestructuringArray(vec![None, Some((target("a"), None))]),
            value: var("x"),
        };
        assert_eq!(print(&[unset("a"), stmt]), "const [, a] = x;\n");
    }

    #[test]
    fn a_second_undefined_goes_with_the_let() {
        let again = Statement::Assign {
            target: target("a"),
            value: Expression::Value(Value::Constant(Constant::Undefined)),
        };
        let text = print(&[unset("a"), again, pattern(&["a"], var("x"))]);
        assert_eq!(text, "const { a } = x;\n");
    }

    #[test]
    fn a_modules_lines() {
        let run = |lines: &[&str], after: &[&str]| {
            let mut lines: Vec<Line> = (lines.iter())
                .map(|l| Line::Code(format!("{l}\n"), None))
                .collect();
            let after: Vec<String> = after.iter().map(|l| l.to_string()).collect();
            declare_module_patterns(&mut lines, &after);
            lines.iter().map(Line::text).collect::<String>()
        };
        assert_eq!(
            run(&["let a;", "let b;", "f();", "[a, , b] = x;"], &[]),
            "f();\nconst [a, , b] = x;\n"
        );
        assert_eq!(
            run(
                &["let a;", "({ \"b-c\": a } = x);"],
                &["export function f() { a = 1; }"]
            ),
            "let { \"b-c\": a } = x;\n"
        );
        for kept in ["({ b: a.c } = x);", "({ a = 1 } = x);", "({ b: [a] } = x);"] {
            assert_eq!(run(&["let a;", kept], &[]), format!("let a;\n{kept}\n"));
        }
    }

    #[test]
    fn what_a_modules_pattern_binds() {
        assert_eq!(declared_names("const { a, \"b-c\": d } = x;"), ["a", "d"]);
        assert_eq!(declared_names("let [, a, ...b] = x;"), ["a", "b"]);
        assert!(declared_names("const a = { b } = x;").is_empty());
    }

    #[test]
    fn a_name_set_again_is_a_let() {
        let again = pattern(&["a"], var("y"));
        let text = print(&[unset("a"), pattern(&["a"], var("x")), again]);
        assert_eq!(text, "let { a } = x;\n({ a } = y);\n");
    }

    #[test]
    fn a_name_used_before_the_pattern_keeps_its_let() {
        let call = Statement::Expr(var("a"));
        let text = print(&[unset("a"), call, pattern(&["a"], var("x"))]);
        assert_eq!(text, "let a;\na;\n({ a } = x);\n");
        // `const { a } = a` reads the new `a`, which is not set.
        let text = print(&[unset("a"), pattern(&["a"], var("a"))]);
        assert_eq!(text, "let a;\n({ a } = a);\n");
    }

    #[test]
    fn a_pattern_that_sets_a_property_is_no_declaration() {
        let stmt = Statement::Assign {
            target: AssignTarget::DestructuringObject(vec![
                ("a".into(), target("a"), None),
                (
                    "b".into(),
                    AssignTarget::Member {
                        object: var("o"),
                        property: "b".into(),
                    },
                    None,
                ),
            ]),
            value: var("x"),
        };
        assert_eq!(print(&[unset("a"), stmt]), "let a;\n({ a, b: o.b } = x);\n");
    }

    #[test]
    fn what_writes_a_name() {
        for t in [
            "a = 1;",
            "a += 1;",
            "a >>>= 1;",
            "a ??= 1;",
            "a++;",
            "--a;",
            "for (a of b) {",
            "  ({ a, c } = x);",
            "  ({ c: a } = x);",
            "  [b, a] = x;",
        ] {
            assert!(writes(t, "a"), "{t}");
        }
        for t in [
            "x.a = 1;",
            "a == 1;",
            "a === 1;",
            "a >= 1;",
            "a <= 1;",
            "a !== 1;",
            "a => 1;",
            "f(a, b);",
            "ab = 1;",
            "x = { a };",
            "let a = 1;",
        ] {
            assert!(!writes(t, "a"), "{t}");
        }
    }
}
