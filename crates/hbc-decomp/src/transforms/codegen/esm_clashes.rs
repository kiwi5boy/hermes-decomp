// A module's top level is one scope, and what goes in it comes from several places: its
// imports, its statements and its exports. Two bindings of one name there are a syntax
// error that takes the whole module down, so each pair is settled here.

use super::esm_lines::{mentions, Binds, Export, Import, Line};
use super::esm_scan::{top_level_bound_names, undeclared_assignments};
use super::sanitize_import_name;
use crate::util::is_valid_identifier;
use std::collections::{BTreeMap, HashMap, HashSet};

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

fn first_word(text: &str) -> &str {
    text.split(|c: char| !is_word(c)).next().unwrap_or("")
}

// `text` after `function name`, `function* name` or `function *name`'s keyword.
fn after_function(text: &str) -> Option<&str> {
    let rest = text.strip_prefix("function")?.trim_start();
    Some(rest.strip_prefix('*').unwrap_or(rest).trim_start())
}

/// `function name(){…}` + `export const name = …` → `export function name`.
///
/// Only where the exported value is that same function: mdast's `exports.exit =
/// { codeText, … }` beside a local `function exit` was dropped whole, and so was any
/// export a nested function shared its name with. Those keep their value
/// (`dedupe_const_export_collisions` names it apart).
pub(super) fn dedupe_function_export_collisions(body: &mut [Line], exports: &mut Vec<Export>) {
    let squeeze = |s: &str| -> String { s.split_whitespace().collect::<Vec<_>>().join(" ") };
    let mut functions: HashMap<String, String> = HashMap::new();
    for line in body.iter() {
        let text = line.text();
        let rest = text
            .strip_prefix("async function")
            .or_else(|| text.strip_prefix("function"));
        let Some(rest) = rest else { continue };
        let rest = rest.trim_start_matches('*').trim_start();
        if let Some(name) = rest.split(|c: char| c == '(' || c.is_whitespace()).next() {
            if is_valid_identifier(name) {
                functions.insert(name.to_string(), squeeze(&text));
            }
        }
    }
    if functions.is_empty() {
        return;
    }

    let mut promote: HashSet<String> = HashSet::new();
    exports.retain(|export| {
        let Export::Const { name, value } = export else {
            return true;
        };
        let same = functions
            .get(name)
            .is_some_and(|f| value == name || squeeze(value) == f.trim_end_matches(';'));
        if same {
            promote.insert(name.clone());
        }
        !same
    });
    if promote.is_empty() {
        return;
    }

    // Only a declaration at the top level of the module is the exported one; the same
    // name declared inside a nested body must stay as it is, `export` is not allowed
    // there.
    for text in body.iter_mut().filter_map(Line::code_mut) {
        let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
        let mut changed = false;
        for line in lines.iter_mut() {
            let declared = after_function(line.strip_prefix("async ").unwrap_or(line))
                .filter(|rest| rest[first_word(rest).len()..].starts_with('('))
                .map(first_word);
            if declared.is_some_and(|name| promote.contains(name)) {
                line.insert_str(0, "export ");
                changed = true;
            }
        }
        if changed {
            replace_lines(text, &lines);
        }
    }
}

fn replace_lines(text: &mut String, lines: &[String]) {
    let end = if text.ends_with('\n') { "\n" } else { "" };
    *text = lines.join("\n") + end;
}

/// Make import bindings unique.
///
/// Two distinct IR variables can carry the same name (upstream naming assigns one name to
/// both), and the same require can be classified twice, so the naive emission produces
/// `import x from "a"; import x from "b";`. An exact repeat is dropped. A real conflict
/// keeps one binding, preferring the import whose module the name came from, and the
/// others lose it, which keeps the dependency visible without asserting a binding the body
/// cannot honour.
pub(super) fn dedupe_import_bindings(imports: &mut Vec<Import>) {
    let mut seen = HashSet::new();
    imports.retain(|import| seen.insert(import.clone()));

    let mut by_name: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (i, import) in imports.iter().enumerate() {
        for name in import.locals() {
            by_name.entry(name.to_string()).or_default().push(i);
        }
    }
    for (name, at) in by_name {
        // The binding belongs to the import it was named after, when there is one
        // (`import infoLog from "infoLog"`), else to the first.
        let keeper = (at.iter().copied())
            .find(|&i| sanitize_import_name(&imports[i].module) == name)
            .unwrap_or(at[0]);
        for i in at.into_iter().filter(|&i| i != keeper) {
            imports[i].unbind(&name);
        }
    }

    // Two imports of one module that lost their names are the same line.
    let mut seen = HashSet::new();
    imports.retain(|import| seen.insert(import.clone()));
}

/// The name a top-level declaration line introduces (`export const x = …`,
/// `function x(…)`, `class x …`), if any.
fn declared_name(line: &str) -> Option<&str> {
    // Indented lines are nested inside another declaration, not top level.
    if line.starts_with(char::is_whitespace) {
        return None;
    }
    let rest = line.strip_prefix("export ").unwrap_or(line);
    let rest = rest.strip_prefix("async ").unwrap_or(rest);
    let rest = ["const", "let", "var", "function", "class"]
        .iter()
        .find_map(|kw| rest.strip_prefix(kw))
        // The keyword has to end there: `constant = 1` declares nothing.
        .filter(|rest| rest.starts_with(char::is_whitespace) || rest.starts_with('*'))?;
    let name = rest
        .trim_start_matches('*')
        .trim_start()
        .split(|c: char| c == '(' || c == '=' || c == ';' || c.is_whitespace())
        .next()?;
    is_valid_identifier(name).then_some(name)
}

// The name an export binds in the module.
fn bound_by(export: &Export) -> Option<&str> {
    match export {
        Export::Const { name, .. } | Export::Function { name, .. } => Some(name),
        Export::PrivateConst { local, .. } | Export::PrivateFunction { local, .. } => Some(local),
        Export::NotExported(text) => declared_name(text),
        _ => None,
    }
}

// `export const name = value;` where the value is an import, one of its properties or a
// local variable, as an export clause: that binds no name.
fn as_clause(
    name: &str,
    value: &str,
    imports: &[Import],
    bindings: &HashMap<String, usize>,
) -> Option<Export> {
    let (root, property) = match value.split_once('.') {
        Some((root, property)) => (root, Some(property)),
        None => (value, None),
    };
    if !is_valid_identifier(root) || !property.is_none_or(is_valid_identifier) {
        return None;
    }
    let name = name.to_string();
    let Some(import) = bindings.get(root).map(|&i| &imports[i]) else {
        // A local value can be exported without redeclaring it.
        return property.is_none().then(|| Export::Local {
            local: root.to_string(),
            name,
        });
    };
    let export = match &import.binds {
        // `export const x = dep;` re-exports that module's default.
        Binds::Whole(_) => property.unwrap_or("default"),
        // A property of one of the module's exports is not one of them.
        Binds::Named(specifiers) if property.is_none() => {
            &specifiers.iter().find(|s| s.local == root)?.export
        }
        _ => return None,
    };
    Some(Export::From {
        export: export.to_string(),
        name,
        module: import.module.clone(),
    })
}

/// Resolve a name shared by an import binding and a declaration.
///
/// Most of these are re-exports the classifier spelled out longhand: a barrel binds a
/// dependency under the dependency's own name and then re-exports it, `import
/// DrawerActions from "DrawerActions"; export const DrawerActions =
/// DrawerActions.default;`. Rewriting that to a real `export … from` clause removes the
/// local declaration, so the collision goes with it, and the line says what it means.
/// Where the initializer cannot be expressed as a re-export the declaration keeps the name
/// and the import loses it, the same policy `dedupe_import_bindings` uses. Not one the
/// module still reads: that read would find the export below it, not set yet. The import
/// keeps the name and `dedupe_const_export_collisions` moves the export.
pub(super) fn resolve_import_declaration_collisions(
    imports: &mut [Import],
    body: &[Line],
    exports: &mut [Export],
) {
    let mut bindings: HashMap<String, usize> = HashMap::new();
    for (i, import) in imports.iter().enumerate() {
        bindings.extend(import.locals().map(|name| (name.to_string(), i)));
    }
    if bindings.is_empty() {
        return;
    }

    let mut lost: Vec<String> = Vec::new();
    let read_by_an_export: Vec<bool> = exports
        .iter()
        .map(|export| {
            bound_by(export)
                .filter(|name| bindings.contains_key(*name))
                .is_some_and(|name| exports.iter().any(|other| mentions(other.code(), name)))
        })
        .collect();
    for (export, read_by_an_export) in exports.iter_mut().zip(read_by_an_export) {
        let Some(name) = bound_by(export).filter(|name| bindings.contains_key(*name)) else {
            continue;
        };
        if let Export::Const { name, value } = &*export {
            if let Some(clause) = as_clause(name, value.trim(), imports, &bindings) {
                *export = clause;
                continue;
            }
            if read_by_an_export || body.iter().any(|line| mentions(&line.text(), name)) {
                continue;
            }
        }
        lost.push(name.to_string());
    }

    // Declarations in the body cannot be turned into re-exports at all.
    for line in body {
        lost.extend(
            (line.text().lines().filter_map(declared_name))
                .filter(|name| bindings.contains_key(*name))
                .map(str::to_string),
        );
    }
    for name in lost {
        imports[bindings[&name]].unbind(&name);
    }
}

/// A name two modules are loaded into has an import of each, and what each load sets is
/// its own module: `X_mod`, then `X_mod2`, never one name for both.
pub(super) fn alias_of_its_own(imports: &[Import], import: &mut Import) {
    let Binds::Whole(alias) = &import.binds else {
        return;
    };
    let of_another = |name: &str| {
        (imports.iter()).any(|i| i.whole_name() == Some(name) && i.source() != import.source())
    };
    let own = (2..)
        .map(|n| format!("{alias}{n}"))
        .find(|name| !of_another(name));
    if of_another(alias) {
        import.binds = Binds::Whole(own.expect("one name is free"));
    }
}

/// `const Decimal = obj;` with a `class Decimal` below it: one variable that held a value
/// first (decimal.js's defaults, then the constructor). The class cannot declare it, a
/// write above a class declaration throws, so the class is assigned.
pub(super) fn assign_classes_over_a_value(body: &mut [Line]) {
    let mut valued: HashMap<String, usize> = HashMap::new();
    for ci in 0..body.len() {
        let text = body[ci].text();
        let Some(rest) = text.strip_prefix("class ") else {
            let rest = text
                .strip_prefix("const ")
                .or_else(|| text.strip_prefix("let "))
                .unwrap_or(&text);
            let name = first_word(rest);
            if !name.is_empty() && rest[name.len()..].starts_with(" = ") {
                valued.entry(name.to_string()).or_insert(ci);
            }
            continue;
        };
        let name = first_word(rest).to_string();
        let end = text.find("\n}").map(|at| at + 2);
        let (Some(&at), Some(end)) = (valued.get(&name), end) else {
            continue;
        };
        let class = format!("{name} = {};{}", &text[..end], &text[end..]);
        let at_offset = body[ci].offset();
        body[ci] = Line::Code(class, at_offset);
        let hoisted = body[..at].iter().any(|line| hoists(line, &name));
        match &mut body[at] {
            Line::Alias { declares, .. } => *declares |= !hoisted,
            Line::Code(text, _) => {
                if let Some(rest) = text.strip_prefix("const ") {
                    *text = format!("let {rest}");
                } else if !hoisted && !text.starts_with("let ") {
                    text.insert_str(0, "let ");
                }
            }
            Line::Export(_) => {}
        }
    }
}

// Whether the line has `let name;` at the top level.
fn hoists(line: &Line, name: &str) -> bool {
    let is_hoist = |l: &str| {
        l.strip_prefix("let ")
            .and_then(|l| l.strip_suffix(';'))
            .is_some_and(|l| l == name)
    };
    matches!(line, Line::Code(text, _) if text.lines().any(is_hoist))
}

/// An alias (`let X = X_mod;`) stands where the module loads the import into a variable,
/// and another use of the same load can come first. The import is there from the start, so
/// the alias moves above the first statement that reads it.
pub(super) fn raise_alias_lines_over_their_reads(body: &mut [Line]) {
    for at in 1..body.len() {
        let Line::Alias {
            name,
            import,
            declares,
        } = body[at].clone()
        else {
            continue;
        };
        // A later load of another module into the name (`X = X_mod2`) stays where it is.
        if import != format!("{name}_mod") {
            continue;
        }
        let first = body[..at].iter().position(|line| {
            let text = line.text();
            let kinds = ["function", "async function", "class "];
            !kinds.iter().any(|kw| text.starts_with(kw))
                && !hoists(line, &name)
                && mentions(&text, &name)
        });
        let Some(first) = first else {
            continue;
        };
        if declares {
            body[first..=at].rotate_right(1);
        } else if let Some(line) = body[..first].iter_mut().find(|line| hoists(line, &name)) {
            // Declared above by itself: the alias is its value from there on.
            let hoist = format!("let {name};");
            let with_value = |line: &str| match line == hoist {
                true => format!("let {name} = {import};"),
                false => line.to_string(),
            };
            if let Some(text) = line.code_mut() {
                let lines: Vec<String> = text.lines().map(with_value).collect();
                replace_lines(text, &lines);
            }
        }
    }
}

/// A rebound import leaves `let X = X_mod;` in the body. When the module also declares `X`
/// at the top level in another form (a function, a class, a load through an alias the
/// import pass did not recognise), the alias is a second binding of the name; it becomes a
/// plain assignment instead.
///
/// So does any initialised `let`/`const` of a name a class or function declaration also
/// binds: hermesc's inliner can reuse one environment slot for a value and, later, for the
/// class stored into it (`const Decimal = obj;` next to `class Decimal`).
pub(super) fn demote_alias_lines_shadowed_by_declarations(body: &mut [Line]) {
    let mut declared: HashSet<String> = HashSet::new();
    let mut initialised: Vec<(usize, usize, String)> = Vec::new();
    for (ci, line) in body.iter().enumerate() {
        let Line::Code(text, _) = line else { continue };
        for (li, line) in text.lines().enumerate() {
            let rest = line.strip_prefix("export ").unwrap_or(line);
            let variable = rest
                .strip_prefix("let ")
                .or_else(|| rest.strip_prefix("const "));
            let name = variable
                .or_else(|| rest.strip_prefix("class "))
                .or_else(|| after_function(rest))
                .map_or("", first_word);
            if name.is_empty() {
                continue;
            }
            let has_value = |r: &str| r[name.len()..].trim_start().starts_with("= ");
            if variable.is_some_and(has_value) && !line.starts_with("export ") {
                initialised.push((ci, li, name.to_string()));
            } else {
                declared.insert(name.to_string());
            }
        }
    }
    let valued: HashSet<&String> = initialised.iter().map(|(.., name)| name).collect();
    for line in body.iter_mut() {
        if let Line::Alias { name, declares, .. } = line {
            *declares &= !declared.contains(name) && !valued.contains(name);
        }
    }
    for (ci, li, name) in &initialised {
        let Some(text) = body[*ci].code_mut().filter(|_| declared.contains(name)) else {
            continue;
        };
        let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
        let line = &mut lines[*li];
        if let Some(rest) = (line.strip_prefix("let ")).or_else(|| line.strip_prefix("const ")) {
            *line = rest.to_string();
        }
        replace_lines(text, &lines);
    }
}

/// Remove a top level `let X;` when the module also declares `X` as a class, a function or
/// an initialised `let`/`const` at that level: the declaration it was reserving a slot for
/// arrived in a stronger form. The hoist is inserted per function, before the class
/// reconstruction has turned the assignment into a declaration, so only the assembled
/// module can see the pair.
///
/// Only top level lines count. A `let X;` nested inside a function is a different binding
/// and shadowing there is legal.
pub(super) fn drop_hoists_shadowed_by_declarations(body: &mut [Line]) {
    let mut declared: HashSet<String> = HashSet::new();
    for line in body.iter() {
        for line in line.text().lines() {
            let rest = line.strip_prefix("export ").unwrap_or(line);
            // A `let X = ...` at the top level is the alias a rebound import leaves
            // behind; it binds X as surely as a class does, and the bare hoist next to it
            // is the redundant one.
            let initialised = || {
                rest.strip_prefix("let ")
                    .or_else(|| rest.strip_prefix("const "))
                    .filter(|r| r.contains('='))
            };
            let name = rest
                .strip_prefix("class ")
                .or_else(|| after_function(rest))
                .or_else(initialised)
                .map_or("", first_word);
            if !name.is_empty() {
                declared.insert(name.to_string());
            }
        }
    }
    if declared.is_empty() {
        return;
    }
    let shadowed = |line: &str| {
        line.trim_end()
            .strip_prefix("let ")
            .and_then(|l| l.strip_suffix(';'))
            .is_some_and(|name| declared.contains(name))
    };
    for text in body.iter_mut().filter_map(Line::code_mut) {
        if text.lines().any(shadowed) {
            let kept: Vec<&str> = text.lines().filter(|l| !shadowed(l)).collect();
            let mut rebuilt = kept.join("\n");
            if text.ends_with('\n') && !rebuilt.is_empty() {
                rebuilt.push('\n');
            }
            *text = rebuilt;
        }
    }
}

/// `export const X` is written once, so a function that writes a bare `X` writes a
/// variable of the module's (gesture-handler's `DrawerLayoutAndroid`, the component it
/// loads when first drawn, beside the export that wraps it).
pub(super) fn declare_written_exports(
    imports: &[Import],
    body: &mut Vec<Line>,
    exports: &[Export],
) {
    let constants: HashSet<&str> = exports
        .iter()
        .filter_map(|e| match e {
            Export::Const { name, .. } => Some(name.as_str()),
            _ => None,
        })
        .collect();
    if constants.is_empty() {
        return;
    }
    let code: Vec<_> = body.iter().map(Line::text).collect();
    let mut names = undeclared_assignments(imports, &code);
    names.retain(|n| constants.contains(n.as_str()));
    if !names.is_empty() {
        body.insert(0, Line::Code(format!("let {};\n", names.join(", ")), None));
    }
}

/// `const X = ...` in the body, or `import X from ...`, plus `export const X = ...`.
///
/// Unlike a function, whose declaration can simply be promoted, the exported value here is
/// an expression of its own, often reading the very local it collides with (`export const X
/// = X.default`). The value therefore moves into a private binding, and the export
/// publishes that binding under the original name.
///
/// The import side matters as much as the body side: an interop unwrap comes out as `import
/// X from "X"` followed by `export const X = X.X`, and that shape alone accounted for 40 of
/// the modules that would not parse.
pub(super) fn dedupe_const_export_collisions(
    imports: &[Import],
    body: &[Line],
    exports: &mut [Export],
) {
    let mut declared: HashSet<String> = (imports.iter().flat_map(Import::locals))
        .map(str::to_string)
        .collect();
    for line in body {
        for line in line.text().lines() {
            // A class or function declaration binds its name as surely as a `const`;
            // `class X {}` next to `export const X = _createClass(X)` was the largest
            // family of modules that would not parse.
            let t = line.trim_start();
            let rest = [
                "const ",
                "let ",
                "var ",
                "class ",
                "async function ",
                "function ",
            ]
            .iter()
            .find_map(|kw| t.strip_prefix(*kw))
            .map(|r| r.trim_start_matches('*').trim_start());
            let Some(rest) = rest else { continue };
            if let Some(name) = rest
                .split(|c: char| c == '=' || c == ';' || c == '(' || c == '{' || c.is_whitespace())
                .next()
            {
                if is_valid_identifier(name) {
                    declared.insert(name.to_string());
                }
            }
        }
    }
    for export in exports.iter_mut() {
        let Export::Const { name, value } = export else {
            continue;
        };
        // `export const NaN = NaN`: with no local of that name, the value is the global,
        // which the export would hide from its own initialiser.
        if !declared.contains(name) && value != name {
            continue;
        }
        let local = private_name(name, |n| declared.contains(n));
        declared.insert(local.clone());
        *export = Export::PrivateConst {
            local,
            value: std::mem::take(value),
            name: std::mem::take(name),
        };
    }
}

fn private_name(name: &str, taken: impl Fn(&str) -> bool) -> String {
    let mut local = format!("{name}_export");
    let mut n = 2u32;
    while taken(&local) {
        local = format!("{name}_export{n}");
        n += 1;
    }
    local
}

/// An exported function declaration and another top-level binding of the same name: `const
/// createHash = NativeQuickCrypto.createHash` beside `export function createHash`. Both are
/// real bindings (the local is what the module's own code calls), so neither can go. The
/// exported function takes a private name and is published under the one it always had; a
/// default export's name is local only, so it is just renamed.
pub(super) fn dedupe_exported_function_collisions(
    imports: &[Import],
    body: &mut [Line],
    exports: &mut [Export],
) {
    use std::sync::OnceLock;
    static PAT: OnceLock<regex::Regex> = OnceLock::new();
    let pat = PAT.get_or_init(|| {
        regex::Regex::new(r"^(?:async\s+)?function\s*\*?\s*([A-Za-z_$][\w$]*)")
            .expect("static pattern")
    });

    let mut count: HashMap<String, usize> = HashMap::new();
    let imported: HashSet<&str> = imports.iter().flat_map(Import::locals).collect();
    for name in imported {
        *count.entry(name.to_string()).or_default() += 1;
    }
    let code = body.iter().map(|line| line.text().into_owned());
    for text in code.chain(exports.iter().map(Export::to_string)) {
        for name in top_level_bound_names([&text]) {
            *count.entry(name.to_string()).or_default() += 1;
        }
    }
    if !count.values().any(|&c| c > 1) {
        return;
    }

    // The function under a name of its own, with that name and the one it had.
    let mut named_apart = |function: &str| -> Option<(String, String, String)> {
        let name = pat.captures(function)?.get(1)?;
        let (range, name) = (name.range(), name.as_str().to_string());
        if count.get(&name).copied().unwrap_or(0) < 2 {
            return None;
        }
        let local = private_name(&name, |n| count.contains_key(n));
        count.insert(local.clone(), 1);
        *count.get_mut(&name).expect("counted") -= 1;
        let (head, rest) = (&function[..range.start], &function[range.end..]);
        Some((format!("{head}{local}{rest}"), local, name))
    };
    for text in body.iter_mut().filter_map(Line::code_mut) {
        let Some(function) = text.strip_prefix("export ") else {
            continue;
        };
        if let Some(function) = function.strip_prefix("default ") {
            if let Some((function, ..)) = named_apart(function) {
                *text = format!("export default {function}");
            }
        } else if let Some((function, local, name)) = named_apart(function) {
            let text_of_it = function.trim_end_matches('\n').to_string();
            *text = Export::PrivateFunction {
                local,
                text: text_of_it,
                name,
            }
            .to_string();
        }
    }
    for export in exports {
        match export {
            Export::Default(value) => {
                if let Some((function, ..)) = named_apart(value) {
                    *value = function;
                }
            }
            Export::Function { text, .. } => {
                if let Some((function, local, name)) = named_apart(text) {
                    *export = Export::PrivateFunction {
                        local,
                        text: function.trim_end_matches('\n').to_string(),
                        name,
                    };
                }
            }
            _ => {}
        }
    }
}

/// Give each dependency its own name.
///
/// The name comes from what the module inferred locally, and two dependencies in one file
/// can infer the same one, so both asked to be imported as `defineLazyObjectProperty_mod`.
/// The first keeps the name and later ones take a numbered form: the renames the module's
/// code needs, as that is where the binding is read.
pub(super) fn make_default_imports_distinct(imports: &mut [Import]) -> Vec<(String, String)> {
    let mut taken: HashSet<String> = (imports.iter().filter_map(Import::whole_name))
        .map(str::to_string)
        .collect();
    let mut owner: HashMap<String, Import> = HashMap::new();
    let mut renames = Vec::new();
    for import in imports.iter_mut() {
        let Some(name) = import.whole_name().map(str::to_string) else {
            continue;
        };
        match owner.get(&name) {
            // The same dependency imported twice collapses elsewhere.
            Some(existing) if existing == import => continue,
            None => {
                owner.insert(name, import.clone());
            }
            Some(_) => {
                let own = (2u32..)
                    .map(|n| format!("{name}{n}"))
                    .find(|own| taken.insert(own.clone()))
                    .expect("one name is free");
                import.rename(&name, &own);
                owner.insert(own.clone(), import.clone());
                super::text_edits::second_import(&name, &own);
                renames.push((name, own));
            }
        }
    }
    renames
}

#[cfg(test)]
mod tests {
    use super::super::esm_lines::rename_everywhere;
    use super::*;

    fn whole(local: &str, module: &str) -> Import {
        Import::whole(local, module, None)
    }
    fn constant(name: &str, value: &str) -> Export {
        Export::Const {
            name: name.into(),
            value: value.into(),
        }
    }
    fn code(lines: &[&str]) -> Vec<Line> {
        lines
            .iter()
            .map(|l| Line::Code(l.to_string(), None))
            .collect()
    }
    fn alias(name: &str, declares: bool) -> Line {
        Line::Alias {
            name: name.into(),
            import: format!("{name}_mod"),
            declares,
        }
    }
    fn texts(body: &[Line]) -> Vec<String> {
        body.iter().map(|l| l.text().into_owned()).collect()
    }
    fn printed<T: ToString>(items: &[T]) -> Vec<String> {
        items.iter().map(T::to_string).collect()
    }

    #[test]
    fn identical_imports_collapse() {
        let mut imports = vec![whole("polyfillGlobal", "polyfillGlobal"); 2];
        dedupe_import_bindings(&mut imports);
        assert_eq!(imports, [whole("polyfillGlobal", "polyfillGlobal")]);
    }

    #[test]
    fn conflicting_binding_is_demoted_to_a_side_effect_import() {
        // Two IR variables named `toPropertyKey`, importing different modules.
        let mut imports = vec![
            whole("toPropertyKey", "toPropertyKey"),
            whole("toPropertyKey", "infoLog"),
        ];
        dedupe_import_bindings(&mut imports);
        assert_eq!(
            imports,
            [
                whole("toPropertyKey", "toPropertyKey"),
                Import::bare("infoLog")
            ]
        );
    }

    #[test]
    fn the_module_the_name_came_from_keeps_the_binding() {
        // The conflicting import comes first here, so order must not decide it.
        let mut imports = vec![
            whole("toPropertyKey", "module_503"),
            whole("toPropertyKey", "toPropertyKey"),
        ];
        dedupe_import_bindings(&mut imports);
        assert_eq!(
            imports,
            [
                Import::bare("module_503"),
                whole("toPropertyKey", "toPropertyKey")
            ]
        );
    }

    #[test]
    fn distinct_bindings_are_left_alone() {
        let imports = vec![
            whole("a", "one"),
            Import::named("x", "b", "two", None),
            Import::bare("three"),
        ];
        let mut deduped = imports.clone();
        dedupe_import_bindings(&mut deduped);
        assert_eq!(deduped, imports);
    }

    #[test]
    fn declared_names_are_read_from_top_level_only() {
        assert_eq!(declared_name("export const Foo = x;"), Some("Foo"));
        assert_eq!(declared_name("function Foo(a) {"), Some("Foo"));
        assert_eq!(
            declared_name("export async function* Foo(a) {"),
            Some("Foo")
        );
        assert_eq!(declared_name("class Foo extends Bar {"), Some("Foo"));
        assert_eq!(declared_name("let Foo;"), Some("Foo"));
        // Nested in another declaration, so it introduces no top-level name.
        assert_eq!(declared_name("  const Foo = x;"), None);
        assert_eq!(declared_name("export { Foo } from \"m\";"), None);
        assert_eq!(declared_name("export default x;"), None);
    }

    // The export left of `export` beside the imports, with nothing in the body.
    fn resolved(imports: &mut [Import], export: Export) -> String {
        let mut exports = [export];
        resolve_import_declaration_collisions(imports, &[], &mut exports);
        exports[0].to_string()
    }

    // A barrel binds a dependency under its own name and re-exports it, which
    // the classifier spells out longhand as a colliding `export const`.
    #[test]
    fn longhand_reexport_becomes_a_real_reexport() {
        let mut imports = [whole("DrawerActions", "DrawerActions")];
        assert_eq!(
            resolved(
                &mut imports,
                constant("DrawerActions", "DrawerActions.default")
            ),
            "export { default as DrawerActions } from \"DrawerActions\";"
        );
        // The import stays: the body may still use the binding.
        assert_eq!(imports, [whole("DrawerActions", "DrawerActions")]);
    }

    #[test]
    fn reexport_keeps_the_property_name() {
        let mut imports = [whole("StackActions", "StackActions")];
        assert_eq!(
            resolved(
                &mut imports,
                constant("StackActions", "StackActions.StackActions")
            ),
            "export { StackActions } from \"StackActions\";"
        );
    }

    #[test]
    fn initializer_may_come_from_a_different_import() {
        let mut imports = [whole("checksum", "checksum"), whole("EAN2", "EAN2")];
        assert_eq!(
            resolved(&mut imports, constant("EAN2", "checksum.default")),
            "export { default as EAN2 } from \"checksum\";"
        );
    }

    // `a` is one export of the module, not the module.
    #[test]
    fn a_named_import_is_exported_as_what_it_is() {
        let named = || {
            [
                Import::named("alpha", "a", "m", None),
                whole("Name", "Name"),
            ]
        };
        assert_eq!(
            resolved(&mut named(), constant("Name", "a")),
            "export { alpha as Name } from \"m\";"
        );
        assert_eq!(
            resolved(&mut named(), constant("Name", "a.x")),
            "export const Name = a.x;"
        );
    }

    #[test]
    fn a_local_value_is_exported_without_redeclaring_it() {
        let mut imports = [whole("Constants", "Constants")];
        assert_eq!(
            resolved(&mut imports, constant("Constants", "obj")),
            "export { obj as Constants };"
        );
    }

    #[test]
    fn an_inexpressible_initializer_demotes_the_import() {
        let mut imports = [whole("Button", "Facebook")];
        // The declaration keeps the name, the dependency stays visible.
        assert_eq!(
            resolved(&mut imports, constant("Button", "require(3003).ShareAsset")),
            "export const Button = require(3003).ShareAsset;"
        );
        assert_eq!(imports, [Import::bare("Facebook")]);
    }

    // Expo's `if (!Circle || !Circle.__esModule) ...; exports.Circle = ...`: the
    // import went, and the test above the export read the export.
    #[test]
    fn an_import_the_module_reads_keeps_its_name() {
        let mut imports = [whole("Circle", "Circle")];
        let body = code(&["const Circle2 = Circle.__esModule ? Circle : {};\n"]);
        let mut exports = [constant("Circle", "Circle2.default")];
        resolve_import_declaration_collisions(&mut imports, &body, &mut exports);
        dedupe_const_export_collisions(&imports, &body, &mut exports);
        assert_eq!(imports, [whole("Circle", "Circle")]);
        assert_eq!(
            exports[0].to_string(),
            "const Circle_export = Circle2.default;\nexport { Circle_export as Circle };"
        );
    }

    #[test]
    fn a_body_declaration_takes_the_name_from_the_import() {
        let mut imports = [whole("getIteratorFn", "getIteratorFn")];
        let body = code(&["function getIteratorFn(iterable) {\n  return null;\n}\n"]);
        resolve_import_declaration_collisions(&mut imports, &body, &mut []);
        assert_eq!(imports, [Import::bare("getIteratorFn")]);
    }

    #[test]
    fn non_colliding_declarations_are_left_alone() {
        let mut imports = [whole("dep", "dep")];
        let mut exports = [constant("value", "dep.default")];
        let (i0, e0) = (imports.clone(), exports.clone());
        resolve_import_declaration_collisions(
            &mut imports,
            &code(&["function helper() {}\n"]),
            &mut exports,
        );
        assert_eq!((imports, exports), (i0, e0));
    }

    #[test]
    fn a_class_over_a_value_is_assigned() {
        let mut body = code(&[
            "const D = obj;\n",
            "class D {\n  m() {\n  }\n}\n",
            "class E {\n}\n",
        ]);
        assign_classes_over_a_value(&mut body);
        assert_eq!(
            texts(&body),
            [
                "let D = obj;\n",
                "D = class D {\n  m() {\n  }\n};\n",
                "class E {\n}\n"
            ]
        );

        let mut body = code(&["let D;\n", "D = obj;\n", "class D {\n}\n"]);
        assign_classes_over_a_value(&mut body);
        assert_eq!(
            texts(&body),
            ["let D;\n", "D = obj;\n", "D = class D {\n};\n"]
        );
    }

    #[test]
    fn an_import_alias_stands_above_its_first_read() {
        let mut body = code(&[
            "function f() {\n  return rn;\n}\n",
            "let a = 1;\n",
            "const b = rn.x;\n",
        ]);
        body.push(alias("rn", true));
        raise_alias_lines_over_their_reads(&mut body);
        assert_eq!(
            texts(&body)[2..],
            ["let rn = rn_mod;\n", "const b = rn.x;\n"]
        );
        // The name has a `let` of its own, and the module loads it again below.
        let mut body = code(&["let a;\nlet Icon;\n", "const s = Icon.size;\n"]);
        body.push(alias("Icon", false));
        body.extend(code(&["const t = Icon.get(s);\n"]));
        raise_alias_lines_over_their_reads(&mut body);
        assert_eq!(texts(&body)[0], "let a;\nlet Icon = Icon_mod;\n");
        assert_eq!(texts(&body)[2], "Icon = Icon_mod;\n");
    }

    #[test]
    fn an_alias_of_a_declared_name_is_an_assignment() {
        let mut body = vec![alias("X", true), alias("Y", true)];
        body.extend(code(&["function X() {\n}\n"]));
        demote_alias_lines_shadowed_by_declarations(&mut body);
        assert_eq!(texts(&body)[..2], ["X = X_mod;\n", "let Y = Y_mod;\n"]);
    }

    #[test]
    fn a_name_of_two_modules_has_an_import_of_each() {
        let imports = [Import::whole("X_mod", "a", Some(1))];
        for (id, name) in [(1, "X_mod"), (2, "X_mod2")] {
            let mut import = Import::whole("X_mod", "a", Some(id));
            alias_of_its_own(&imports, &mut import);
            assert_eq!(import.whole_name(), Some(name));
        }
    }

    #[test]
    fn an_export_of_a_global_does_not_hide_it() {
        let mut exports = [constant("NaN", "NaN")];
        dedupe_const_export_collisions(&[], &[], &mut exports);
        assert_eq!(
            exports[0].to_string(),
            "const NaN_export = NaN;\nexport { NaN_export as NaN };"
        );
    }

    #[test]
    fn an_exported_function_colliding_with_a_local_takes_a_private_name() {
        let mut body = code(&[
            "const createHash = native.createHash;\n",
            "export function createHash(a) {\n  return new Hash(a);\n}\n",
            "export default function reverse(x) {\n}\n",
            "let reverse = 1;\n",
        ]);
        dedupe_exported_function_collisions(&[], &mut body, &mut []);
        assert_eq!(
            texts(&body)[..3],
            [
                "const createHash = native.createHash;\n",
                "function createHash_export(a) {\n  return new Hash(a);\n}\nexport { createHash_export as createHash };",
                "export default function reverse_export(x) {\n}\n"
            ]
        );
    }

    #[test]
    fn an_exported_function_colliding_with_an_import_takes_a_private_name() {
        let mut exports = [Export::Function {
            name: "f".into(),
            text: "async function f() {\n}".into(),
        }];
        dedupe_exported_function_collisions(&[whole("f", "m")], &mut [], &mut exports);
        assert_eq!(
            exports[0].to_string(),
            "async function f_export() {\n}\nexport { f_export as f };"
        );
    }

    // `const X` plus `export const X` binds X twice at module level, and the module
    // stops parsing. The exported value reads the very local it collides with, so
    // promoting the local would change what is exported.
    #[test]
    fn an_export_colliding_with_a_local_takes_a_private_binding() {
        let mut exports = [constant("StackToolbar", "StackToolbar.default")];
        let body = code(&["const StackToolbar = load();\n"]);
        dedupe_const_export_collisions(&[], &body, &mut exports);
        assert_eq!(
            exports[0].to_string(),
            "const StackToolbar_export = StackToolbar.default;\nexport { StackToolbar_export as StackToolbar };"
        );
    }

    // An interop unwrap comes out as `import X from "X"` then `export const X = X.X`.
    // The import binds the name just as a local const does, under each specifier too.
    #[test]
    fn an_export_colliding_with_an_import_takes_a_private_binding() {
        for import in [
            whole("Dialog", "m"),
            Import::named("a", "Dialog", "m", None),
        ] {
            let mut exports = [constant("Dialog", "Dialog.Dialog")];
            dedupe_const_export_collisions(&[import], &[], &mut exports);
            assert_eq!(
                exports[0].to_string(),
                "const Dialog_export = Dialog.Dialog;\nexport { Dialog_export as Dialog };"
            );
        }
    }

    #[test]
    fn an_export_with_no_local_of_that_name_is_untouched() {
        let mut exports = [constant("StackToolbar", "load()")];
        dedupe_const_export_collisions(&[], &code(&["const other = 1;\n"]), &mut exports);
        assert_eq!(exports, [constant("StackToolbar", "load()")]);
    }

    #[test]
    fn a_taken_alias_is_skipped() {
        let mut exports = [constant("X", "X.default")];
        let body = code(&["const X = 1;\n", "const X_export = 2;\n"]);
        dedupe_const_export_collisions(&[], &body, &mut exports);
        assert!(exports[0]
            .to_string()
            .ends_with("export { X_export2 as X };"));
    }

    #[test]
    fn a_declaration_already_exported_is_not_counted_as_a_local() {
        // `export const X` in the body is the export itself, not a competing local.
        let mut exports = [constant("X", "load()")];
        dedupe_const_export_collisions(&[], &code(&["export const X = 1;\n"]), &mut exports);
        assert_eq!(exports, [constant("X", "load()")]);
    }

    #[test]
    fn a_name_a_function_writes_is_not_the_export_of_that_name() {
        let mut body = code(&["function lazy() {\n  X = native.X;\n}\n"]);
        let mut exports = [constant("X", "wrap(lazy)")];
        declare_written_exports(&[], &mut body, &exports);
        dedupe_const_export_collisions(&[], &body, &mut exports);
        assert_eq!(texts(&body)[0], "let X;\n");
        assert_eq!(
            exports[0].to_string(),
            "const X_export = wrap(lazy);\nexport { X_export as X };"
        );
    }

    #[test]
    fn an_export_goes_only_when_it_is_the_function_of_its_name() {
        let mut body = code(&[
            "function exit(a) {\n  this.exit(a);\n}\n",
            "function same(a) {\n  return a;\n}\n",
            "function outer() {\n  function nested() {}\n}\n",
        ]);
        let mut exports = vec![
            constant("exit", "{ table: exit }"),
            constant("same", "same"),
            constant("nested", "1"),
        ];
        dedupe_function_export_collisions(&mut body, &mut exports);
        assert_eq!(
            printed(&exports),
            [
                "export const exit = { table: exit };",
                "export const nested = 1;"
            ]
        );
        let body = texts(&body);
        assert!(body[0].starts_with("function exit("));
        assert!(body[1].starts_with("export function same("));
        assert!(body[2].contains("\n  function nested("));
    }

    // `body` after the hoists another declaration makes redundant went.
    fn without_hoists(body: &[&str]) -> Vec<String> {
        let mut body = code(body);
        drop_hoists_shadowed_by_declarations(&mut body);
        texts(&body)
    }

    // `let DOMRect;` then `class DOMRect ...` binds the name twice, which a parser
    // rejects outright and the whole module stops parsing.
    #[test]
    fn a_hoist_in_front_of_a_class_or_function_is_dropped() {
        for decl in [
            "class handler extends Base {\n}",
            "function handler(a) {\n}",
            "export function handler(a) {\n}",
            "function* handler(a) {\n}",
        ] {
            assert_eq!(without_hoists(&["let handler;", decl]), ["", decl]);
        }
    }

    #[test]
    fn a_hoist_nothing_else_declares_stays() {
        for body in [
            ["let counter;", "counter = 1;"],
            ["let other;", "class DOMRect extends Base {\n}"],
            // Only a bare hoist is redundant. `let x = 1;` carries a value.
            ["let DOMRect = 1;", "class DOMRect extends Base {\n}"],
        ] {
            assert_eq!(without_hoists(&body), body);
        }
    }

    #[test]
    fn a_hoist_can_be_one_line_of_a_larger_statement() {
        let body = [
            "let DOMRect;\nconst p = DOMRect.prototype;",
            "class DOMRect {\n}",
        ];
        assert_eq!(without_hoists(&body)[0], "const p = DOMRect.prototype;");
    }

    #[test]
    fn two_dependencies_asking_for_one_name_are_separated() {
        let mut imports = [whole("m", "a"), whole("m", "b")];
        let renames = make_default_imports_distinct(&mut imports);
        assert_eq!(imports, [whole("m", "a"), whole("m2", "b")]);
        // The code follows the rename. Only whole words move, so `m_other` is left alone.
        let mut body = code(&["use(m, m_other);\n"]);
        let mut exports = [constant("y", "m")];
        rename_everywhere(&renames, &mut body, &mut exports);
        assert_eq!(texts(&body), ["use(m2, m_other);\n"]);
        assert_eq!(exports, [constant("y", "m2")]);
    }

    #[test]
    fn only_two_whole_modules_of_one_name_are_separated() {
        for imports in [
            // The same dependency twice is left to the usual collapse.
            [whole("m", "a"), whole("m", "a")],
            [
                Import::named("a", "b", "x", None),
                Import::named("c", "b", "y", None),
            ],
        ] {
            let mut after = imports.clone();
            assert!(make_default_imports_distinct(&mut after).is_empty());
            assert_eq!(after, imports);
        }
    }
}
