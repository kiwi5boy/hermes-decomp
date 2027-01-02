// `let a; let b; ({ a, b } = x);` printed as `const { a, b } = x;`.
//
// The declaration pass declares a pattern's names at the top of the block, as
// two patterns can share a name. Here the block has printed, functions nested
// in it included, and every use of a name is in the block's text. A word of it
// may be a property or a string all the same, so a name occurs between its
// `let` and the pattern when the text has it and the code does too.

use super::esm_lines::Line;
use super::nested_facts::Names;
use super::Codegen;
use crate::ir::{AssignTarget, Binding, Expression, Statement};
use std::collections::{HashMap, HashSet};

// One statement of the block as printed, with its index in the block.
pub(super) type Piece = (usize, String);

// A pattern assigned as a statement.
struct Pattern {
    names: Vec<String>,
    // Each with how many of the names are bound before it runs.
    defaults: Vec<(usize, Printed)>,
    text: String,
    value: Printed,
}

// Text, and the variables of the code it printed from when it is known to be that alone.
struct Printed {
    text: String,
    names: Option<Names>,
}

impl Printed {
    fn mentions(&self, name: &str) -> bool {
        mentions(&self.text, name) && self.names.as_ref().is_none_or(|n| n.may_have(name))
    }
}

pub(super) fn is_pattern(s: &Statement) -> bool {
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
}

impl Codegen {
    pub(super) fn declare_patterns(&mut self, statements: &[Statement], pieces: &mut [Piece]) {
        if !statements.iter().any(is_pattern) {
            return;
        }
        let indent = self.current_indent();
        let patterns: Vec<Option<Pattern>> = pieces
            .iter()
            .map(|(i, text)| self.assigned_pattern(&statements[*i], &indent, text))
            .collect();
        let names: Vec<Option<Names>> = (0..pieces.len())
            .map(|k| self.names_of_piece(statements, pieces, k))
            .collect();
        let mut texts: Vec<&mut String> = pieces.iter_mut().map(|(_, t)| t).collect();
        declare(&indent, patterns, &mut texts, &names, &[]);
    }

    // The variables of piece `k`, when it is its statement and nothing else: a class takes in
    // the statics set below it, and a literal the methods its prototype is given.
    fn names_of_piece(
        &self,
        statements: &[Statement],
        pieces: &[Piece],
        k: usize,
    ) -> Option<Names> {
        let at = pieces[k].0;
        let next = pieces.get(k + 1).map_or(statements.len(), |p| p.0);
        let alone = next == at + 1 && (k == 0 || pieces[k - 1].0 < at);
        let stmt = &statements[at];
        (alone && !matches!(stmt, Statement::Class { .. })).then(|| self.nested.names_of(stmt))
    }

    fn assigned_pattern(&mut self, stmt: &Statement, indent: &str, text: &str) -> Option<Pattern> {
        let Statement::Assign { target, value } = stmt else {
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
            .map(|(n, d)| {
                let names = Some(self.nested.names_of_value(d));
                let text = self.generate_expr(d);
                (*n, Printed { text, names })
            })
            .collect();
        let pattern = self.generate_assign_target(target);
        let text = unwrapped(text.strip_prefix(indent)?)?
            .strip_prefix(pattern.as_str())?
            .strip_prefix(" = ")?
            .to_string();
        let value = Printed {
            text,
            names: Some(self.nested.names_of_value(value)),
        };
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
    let patterns: Vec<Option<Pattern>> = lines.iter().map(|l| plain_pattern(&l.text())).collect();
    if patterns.iter().all(Option::is_none) {
        return;
    }
    let mut texts: Vec<String> = lines.iter().map(|l| l.text().into_owned()).collect();
    let names: Vec<Option<Names>> = lines.iter().map(|l| l.uses().cloned()).collect();
    declare(
        "",
        patterns,
        &mut texts.iter_mut().collect::<Vec<_>>(),
        &names,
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
        value: Printed {
            text: value.to_string(),
            names: None,
        },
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
    names: &[Option<Names>],
    after: &[String],
) {
    // The names declared with no value so far: the pieces that declare each,
    // and store the `undefined` it has in it again.
    let mut open: HashMap<String, Vec<usize>> = HashMap::new();
    // Below the last pattern nothing is left to declare.
    let end = patterns
        .iter()
        .rposition(Option::is_some)
        .map_or(0, |k| k + 1);
    for (k, pattern) in patterns.into_iter().enumerate().take(end) {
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
            *texts[k] = format!("{indent}{kind} {} = {};\n", p.text, p.value.text);
        }
        let used: Vec<String> = {
            let may_have = |n: &String| names[k].as_ref().is_none_or(|names| names.may_have(n));
            let asked: Vec<&String> = open.keys().filter(|n| may_have(n)).collect();
            // A module can have thousands of names open: its text is read once for them all.
            let words = (asked.len() > 8).then(|| variables_in(texts[k]));
            let is_used = |n: &str| match &words {
                Some(words) => words.contains(n),
                None => mentions(texts[k], n),
            };
            (asked.into_iter().filter(|n| is_used(n)).cloned()).collect()
        };
        for n in used {
            open.remove(&n);
        }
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
                && !p.value.mentions(n)
                && !p
                    .defaults
                    .iter()
                    .any(|(set, d)| at >= *set && d.mentions(n))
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

// Every identifier `mentions` finds in `text`.
fn variables_in(text: &str) -> HashSet<&str> {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '$' || !c.is_ascii();
    text.split(|c| !word(c))
        .filter(|w| !w.is_empty())
        .filter(|w| {
            let before = &text[..w.as_ptr() as usize - text.as_ptr() as usize];
            !before.ends_with('.') || before.ends_with("...")
        })
        .collect()
}

// Whether `text` may assign `name`. A default (`{ name = 1 }`) reads as one,
// which costs a `const` and nothing else.
fn writes(text: &str, name: &str) -> bool {
    occurrences(text, name).any(|at| {
        let before = &text[..at];
        let after = &text[at + name.len()..];
        // `<View style={style} id="a" />`; an assignment prints with spaces.
        if before.ends_with(' ') && (after.starts_with("={") || after.starts_with("=\"")) {
            return false;
        }
        let after = after.trim_start_matches(' ');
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
    use crate::transforms::codegen::{CodegenOptions, FunctionText, NestedFacts};
    use std::collections::BTreeMap;
    use std::sync::Arc;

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
    // `{ a: value }`
    fn property_a(value: Expression) -> Expression {
        let key = crate::ir::PropertyKey::Ident("a".to_string());
        Expression::Object {
            properties: vec![crate::ir::ObjectProperty { key, value }],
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
    fn variables_read_at_once_are_the_ones_mentioned() {
        let text = "f(a.b, ...c, $d); x_1 = `${e}é`; é.g = [h];";
        for name in [
            "f", "a", "b", "c", "$d", "d", "x_1", "x", "e", "é", "g", "h",
        ] {
            assert_eq!(
                variables_in(text).contains(name),
                mentions(text, name),
                "{name}"
            );
        }
    }

    #[test]
    fn a_modules_lines() {
        let run = |lines: &[&str], after: &[&str]| {
            let mut lines: Vec<Line> = (lines.iter())
                .map(|l| Line::code(format!("{l}\n")))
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

    // `tmp = { a: x };` between them has a property of the name, and no use of it.
    #[test]
    fn a_property_of_the_name_is_no_use_of_it() {
        let give = |value: Expression| Statement::Assign {
            target: target("tmp"),
            value: property_a(value),
        };
        let text = |value| print(&[unset("a"), give(value), pattern(&["a"], var("tmp"))]);
        assert_eq!(text(var("x")), "tmp = { a: x };\nconst { a } = tmp;\n");
        assert_eq!(text(var("a")), "let a;\ntmp = { a };\n({ a } = tmp);\n");
    }

    // A function between them is asked too, and one nothing is known of may use the name.
    #[test]
    fn a_function_that_uses_the_name_keeps_the_let() {
        let make = Statement::Assign {
            target: target("f"),
            value: Expression::Function {
                id: crate::ir::FunctionId(1),
                name: None,
                is_arrow: true,
                is_async: false,
                is_generator: false,
                env: None,
            },
        };
        let stmts = [unset("a"), make, pattern(&["a"], var("x"))];
        let declared = |body: Option<Statement>, text: &str| {
            let bodies: BTreeMap<u32, _> = (body.into_iter())
                .map(|s| (1, (Vec::new(), vec![s])))
                .collect();
            let facts = NestedFacts::of(bodies.iter(), |_| None, |_| None);
            let printed = FunctionText::arrow(false, "", Ok(text));
            Codegen::new(CodegenOptions::new())
                .with_inline_bodies(Arc::new([(1, printed)].into()))
                .with_nested_facts(Arc::new(facts))
                .generate_statements(&stmts)
                .contains("const { a } = x;")
        };
        let property = Statement::Expr(property_a(var("x")));
        assert!(declared(Some(property), "({ a: x })"));
        assert!(!declared(Some(Statement::Expr(var("a"))), "a"));
        assert!(!declared(None, "a"));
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
                        own: false,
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
            "<View b a={a} />",
            "<View a=\"a\" />",
        ] {
            assert!(!writes(t, "a"), "{t}");
        }
    }
}
