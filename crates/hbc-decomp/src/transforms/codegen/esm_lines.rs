// The lines of an ES module as data: its imports, its exports, and its body. They are
// moved, merged and renamed while the module is put together, and printed once at the end.
// Only code that has rendered already (a statement, a value) is text here.

use super::nested_facts::Names;
use super::offsets::Offset;
use super::replace_whole_word;
use crate::analysis::metro::registry::LoaderKind;
use crate::constants::is_reserved_word;
use crate::ir::Statement;
use crate::util::{escape_js_string, escape_js_string_bare, is_valid_identifier};
use std::borrow::Cow;
use std::collections::HashSet;
use std::fmt;

// `import … from "module" /* id */;`. The id is the key a reader maps back to a file, as
// Metro strips paths; two ids are two modules, whatever their names.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Import {
    pub(super) binds: Binds,
    pub(super) module: String,
    pub(super) id: Option<i64>,
    // What gives the value. Two loaders of one module give two values.
    pub(super) by: LoaderKind,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Binds {
    // `import "m";`
    Nothing,
    // `import local from "m";` of the default export, `import * as local from "m";` of all of
    // them: `by` says which.
    Whole(String),
    // `import { a, b as c } from "m";`
    Named(Vec<Specifier>),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Specifier {
    pub(super) export: String,
    pub(super) local: String,
}

impl Import {
    pub(super) fn bare(module: &str) -> Self {
        Import {
            binds: Binds::Nothing,
            module: module.to_string(),
            id: None,
            by: LoaderKind::Require,
        }
    }

    pub(super) fn whole(local: &str, module: &str, id: Option<i64>) -> Self {
        Import {
            binds: Binds::Whole(local.to_string()),
            module: module.to_string(),
            id,
            by: LoaderKind::Require,
        }
    }

    pub(super) fn loaded_by(self, by: LoaderKind) -> Self {
        Import { by, ..self }
    }

    pub(super) fn named(export: &str, local: &str, module: &str, id: Option<i64>) -> Self {
        Import {
            binds: Binds::Named(vec![Specifier {
                export: export.to_string(),
                local: local.to_string(),
            }]),
            module: module.to_string(),
            id,
            by: LoaderKind::Require,
        }
    }

    // The module this is from.
    pub(super) fn source(&self) -> (&str, Option<i64>) {
        (&self.module, self.id)
    }

    // The name the whole module goes by.
    pub(super) fn whole_name(&self) -> Option<&str> {
        match &self.binds {
            Binds::Whole(local) => Some(local),
            _ => None,
        }
    }

    pub(super) fn locals(&self) -> impl Iterator<Item = &str> {
        let specifiers = match &self.binds {
            Binds::Named(specifiers) => specifiers.as_slice(),
            _ => &[],
        };
        (self.whole_name().into_iter()).chain(specifiers.iter().map(|s| s.local.as_str()))
    }

    // Binds `name` no longer. The module is still loaded.
    pub(super) fn unbind(&mut self, name: &str) {
        let left = match &mut self.binds {
            Binds::Named(specifiers) => {
                specifiers.retain(|s| s.local != name);
                !specifiers.is_empty()
            }
            Binds::Whole(local) => local != name,
            Binds::Nothing => return,
        };
        if !left {
            *self = Import::bare(&self.module);
        }
    }

    pub(super) fn rename(&mut self, old: &str, new: &str) {
        let rename = |local: &mut String| {
            if local == old {
                *local = new.to_string();
            }
        };
        match &mut self.binds {
            Binds::Whole(local) => rename(local),
            Binds::Named(specifiers) => specifiers.iter_mut().for_each(|s| rename(&mut s.local)),
            Binds::Nothing => {}
        }
    }
}

impl fmt::Display for Specifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Specifier { export, local } = self;
        if !is_valid_identifier(export) {
            // ES2022 string export names: import { "get Foo" as get_Foo } from "…"
            write!(f, "\"{}\" as {local}", escape_js_string_bare(export))
        } else if export == local {
            f.write_str(local)
        } else {
            write!(f, "{export} as {local}")
        }
    }
}

impl fmt::Display for Import {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("import ")?;
        match &self.binds {
            Binds::Nothing => {}
            Binds::Whole(local) if self.by == LoaderKind::ImportDefault => {
                write!(f, "{local} from ")?;
            }
            Binds::Whole(local) => write!(f, "* as {local} from ")?,
            Binds::Named(specifiers) => {
                f.write_str("{ ")?;
                for (i, s) in specifiers.iter().enumerate() {
                    let comma = if i > 0 { ", " } else { "" };
                    write!(f, "{comma}{s}")?;
                }
                f.write_str(" } from ")?;
            }
        }
        write!(f, "\"{}\"", self.module)?;
        if let Some(id) = self.id {
            write!(f, " /* {id} */")?;
        }
        f.write_str(";")
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Export {
    // `export * from "m";`
    All {
        module: String,
    },
    // `export * as name from "m";`
    AllAs {
        name: String,
        module: String,
    },
    // `export { export as name } from "m";`
    From {
        export: String,
        name: String,
        module: String,
    },
    // `export { local as name };`
    Local {
        local: String,
        name: String,
    },
    // `export default value;`
    Default(String),
    // `export const name = value;`
    Const {
        name: String,
        value: String,
    },
    // `export function name() {}`, where `text` is the function.
    Function {
        name: String,
        text: String,
    },
    // `const local = value;` and `export { local as name };`: the module, or JavaScript,
    // has another use for the name.
    PrivateConst {
        local: String,
        value: String,
        name: String,
    },
    // The same for a function.
    PrivateFunction {
        local: String,
        text: String,
        name: String,
    },
    // The declaration of a second default, which a module cannot have.
    NotExported(String),
}

impl Export {
    // The name importers know it by.
    pub(super) fn name(&self) -> Option<&str> {
        match self {
            Export::From { name, .. }
            | Export::AllAs { name, .. }
            | Export::Local { name, .. }
            | Export::Const { name, .. }
            | Export::Function { name, .. }
            | Export::PrivateConst { name, .. }
            | Export::PrivateFunction { name, .. } => Some(name),
            Export::Default(_) => Some("default"),
            Export::All { .. } | Export::NotExported(_) => None,
        }
    }

    // What of it is the module's own code.
    pub(super) fn code(&self) -> &str {
        match self {
            Export::Local { local, .. } => local,
            Export::Default(value)
            | Export::Const { value, .. }
            | Export::PrivateConst { value, .. } => value,
            Export::Function { text, .. }
            | Export::PrivateFunction { text, .. }
            | Export::NotExported(text) => text,
            Export::All { .. } | Export::AllAs { .. } | Export::From { .. } => "",
        }
    }

    // Rewrites the module's own code in it.
    pub(super) fn rewrite(&mut self, with: impl Fn(&str) -> String) {
        match self {
            Export::Local { local: code, .. }
            | Export::Default(code)
            | Export::Const { value: code, .. }
            | Export::PrivateConst { value: code, .. }
            | Export::Function { text: code, .. }
            | Export::PrivateFunction { text: code, .. }
            | Export::NotExported(code) => *code = with(code),
            Export::All { .. } | Export::AllAs { .. } | Export::From { .. } => {}
        }
    }

    // As printed where code below writes the export again.
    pub(super) fn to_writable_string(&self) -> String {
        let line = self.to_string();
        match self {
            Export::Const { .. } | Export::PrivateConst { .. } => {
                line.replacen("const ", "let ", 1)
            }
            _ => line,
        }
    }
}

// A name as an export clause gives it. One that is no identifier is a string (ES2022).
fn exported(name: &str) -> Cow<'_, str> {
    if is_valid_identifier(name) || is_reserved_word(name) {
        Cow::Borrowed(name)
    } else {
        Cow::Owned(escape_js_string(name))
    }
}

impl fmt::Display for Export {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let clause = |f: &mut fmt::Formatter<'_>, from: &str, name: &str| {
            if from == name {
                write!(f, "export {{ {name} }}")
            } else {
                write!(f, "export {{ {from} as {} }}", exported(name))
            }
        };
        match self {
            Export::All { module } => write!(f, "export * from \"{module}\";"),
            Export::AllAs { name, module } => {
                write!(f, "export * as {} from \"{module}\";", exported(name))
            }
            Export::From {
                export,
                name,
                module,
            } => {
                clause(f, export, name)?;
                write!(f, " from \"{module}\";")
            }
            Export::Local { local, name } => {
                clause(f, local, name)?;
                f.write_str(";")
            }
            Export::Default(value) => write!(f, "export default {value};"),
            Export::Const { name, value } => write!(f, "export const {name} = {value};"),
            Export::Function { text, .. } => write!(f, "export {text}"),
            Export::PrivateConst { local, value, name } => {
                writeln!(f, "const {local} = {value};")?;
                clause(f, local, name)?;
                f.write_str(";")
            }
            Export::PrivateFunction { local, text, name } => {
                writeln!(f, "{text}")?;
                clause(f, local, name)?;
                f.write_str(";")
            }
            Export::NotExported(text) => f.write_str(text),
        }
    }
}

// A statement as it rendered, which can be many lines of text, with what it binds and the
// offset it comes from (`offsets.rs`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Code {
    declares: Declares,
    // The variables in it, where the module has a pattern to declare.
    uses: Option<Names>,
    text: String,
    at: Option<Offset>,
}

// What a statement binds at the module's top level.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Declares {
    Nothing,
    // `let a, b;`, or one with a value, as a `const` has.
    Variables { names: Vec<String>, valued: bool },
    Function(String),
    Class(String),
}

impl Declares {
    // Of the statement `stmt` as `text`. A `let` can print as a function, or not at all.
    pub(super) fn of(stmt: &Statement, text: &str) -> Self {
        let name = match stmt {
            Statement::Class { name, .. } => return Declares::Class(name.to_string()),
            Statement::Let { name, .. } => crate::util::sanitize_identifier(name),
            _ => return Declares::Nothing,
        };
        let variable = (KEYWORDS.iter()).find_map(|keyword| text.strip_prefix(keyword));
        match variable {
            Some(rest) => Declares::Variables {
                valued: rest[name.len()..].starts_with(" = "),
                names: vec![name.to_string()],
            },
            None if text.is_empty() => Declares::Nothing,
            None => Declares::Function(name.to_string()),
        }
    }

    pub(super) fn names(&self) -> &[String] {
        match self {
            Declares::Nothing => &[],
            Declares::Variables { names, .. } => names,
            Declares::Function(name) | Declares::Class(name) => std::slice::from_ref(name),
        }
    }

    fn names_mut(&mut self) -> &mut [String] {
        match self {
            Declares::Nothing => &mut [],
            Declares::Variables { names, .. } => names,
            Declares::Function(name) | Declares::Class(name) => std::slice::from_mut(name),
        }
    }
}

const KEYWORDS: [&str; 3] = ["let ", "const ", "var "];

// A line of the module's body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Line {
    Code(Code),
    // `let name = import;`: the module writes `name` again, which it cannot do to an
    // import. Without `declares`, `name = import;`.
    Alias {
        name: String,
        import: String,
        declares: bool,
    },
    // Where an export of `esm_order::Placed` goes.
    Export(usize),
}

impl Line {
    // A line that binds nothing.
    pub(super) fn code(text: impl Into<String>) -> Self {
        Line::Code(Code {
            declares: Declares::Nothing,
            text: text.into(),
            uses: None,
            at: None,
        })
    }

    pub(super) fn statement(
        stmt: &Statement,
        text: String,
        uses: Option<Names>,
        at: Option<Offset>,
    ) -> Self {
        Line::Code(Code {
            declares: Declares::of(stmt, &text),
            uses,
            text,
            at,
        })
    }

    // A line as a test writes it.
    #[cfg(test)]
    pub(super) fn parsed(text: &str) -> Self {
        let name = |rest: &str| -> String {
            let word = |c: &char| c.is_alphanumeric() || matches!(c, '_' | '$');
            rest.chars().take_while(word).collect()
        };
        let declares = if let Some(rest) = text.strip_prefix("class ") {
            Declares::Class(name(rest))
        } else if let Some(rest) = text.strip_prefix("function ") {
            Declares::Function(name(rest))
        } else if let Some(rest) = KEYWORDS.iter().find_map(|k| text.strip_prefix(k)) {
            Declares::Variables {
                names: vec![name(rest)],
                valued: rest.contains(" = "),
            }
        } else {
            Declares::Nothing
        };
        Line::Code(Code {
            declares,
            text: text.to_string(),
            uses: None,
            at: None,
        })
    }

    // `let a, b;`
    pub(super) fn variables(names: Vec<String>) -> Self {
        Line::Code(Code {
            text: format!("let {};\n", names.join(", ")),
            declares: Declares::Variables {
                names,
                valued: false,
            },
            uses: None,
            at: None,
        })
    }

    pub(super) fn text(&self) -> Cow<'_, str> {
        match self {
            Line::Code(code) => Cow::Borrowed(&code.text),
            Line::Alias {
                name,
                import,
                declares,
            } => {
                let kind = if *declares { "let " } else { "" };
                Cow::Owned(format!("{kind}{name} = {import};\n"))
            }
            Line::Export(_) => Cow::Borrowed(""),
        }
    }

    pub(super) fn offset(&self) -> Option<Offset> {
        match self {
            Line::Code(code) => code.at,
            _ => None,
        }
    }

    pub(super) fn code_mut(&mut self) -> Option<&mut String> {
        match self {
            Line::Code(code) => Some(&mut code.text),
            _ => None,
        }
    }

    // The variables in it, when they are known.
    pub(super) fn uses(&self) -> Option<&Names> {
        match self {
            Line::Code(code) => code.uses.as_ref(),
            _ => None,
        }
    }

    // The names it binds.
    pub(super) fn names(&self) -> &[String] {
        match self {
            Line::Code(code) => code.declares.names(),
            Line::Alias {
                name,
                declares: true,
                ..
            } => std::slice::from_ref(name),
            _ => &[],
        }
    }

    pub(super) fn is_function_or_class(&self) -> bool {
        matches!(
            self,
            Line::Code(Code {
                declares: Declares::Function(_) | Declares::Class(_),
                ..
            })
        )
    }

    // The variable it declares with a value.
    pub(super) fn valued(&self) -> Option<&str> {
        match self {
            Line::Code(Code {
                declares:
                    Declares::Variables {
                        names,
                        valued: true,
                    },
                ..
            }) => names.first().map(String::as_str),
            _ => None,
        }
    }

    // Whether it is `let name;`.
    pub(super) fn hoists(&self, name: &str) -> bool {
        matches!(self, Line::Code(Code {
            declares: Declares::Variables { names, valued: false },
            ..
        }) if matches!(names.as_slice(), [n] if n == name))
    }

    // `let name;` as `let name = value;`.
    pub(super) fn set_hoist(&mut self, value: &str) {
        let Line::Code(code) = self else { return };
        if let Declares::Variables { names, valued } = &mut code.declares {
            code.text = format!("let {} = {value};\n", names.join(", "));
            code.uses = None;
            *valued = true;
        }
    }

    // `let name = value;` as `name = value;`.
    pub(super) fn undeclare(&mut self) {
        let Line::Code(code) = self else { return };
        let keyword = (KEYWORDS.iter()).find(|keyword| code.text.starts_with(**keyword));
        if let Some(keyword) = keyword {
            code.text.drain(..keyword.len());
            code.declares = Declares::Nothing;
        }
    }
}

// The same renames everywhere in the module.
pub(super) fn rename_everywhere(
    renames: &[(String, String)],
    body: &mut [Line],
    exports: &mut [Export],
) {
    if renames.is_empty() {
        return;
    }
    let all = |code: &str| {
        (renames.iter()).fold(code.to_string(), |code, (old, new)| {
            replace_whole_word(&code, old, new)
        })
    };
    for line in body {
        match line {
            Line::Code(code) => {
                code.text = all(&code.text);
                (code.declares.names_mut().iter_mut()).for_each(|name| *name = all(name));
                (code.uses.iter_mut()).for_each(|uses| uses.rename(all));
            }
            Line::Alias { name, import, .. } => {
                *name = all(name);
                *import = all(import);
            }
            Line::Export(_) => {}
        }
    }
    for export in exports {
        export.rewrite(all);
    }
}

pub(super) fn mentions(code: &str, name: &str) -> bool {
    code.contains(name) && replace_whole_word(code, name, "\0") != code
}

// Whether the module's code has `name` in it.
pub(super) fn module_mentions(body: &[Line], exports: &[Export], name: &str) -> bool {
    body.iter().any(|l| mentions(&l.text(), name))
        || exports.iter().any(|e| mentions(e.code(), name))
}

// Every name of ASCII word characters `module_mentions` finds, for asking about many.
pub(super) fn module_words(body: &[Line], exports: &[Export]) -> HashSet<String> {
    let mut words = HashSet::new();
    let mut take = |code: &str| {
        let word = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '$';
        for w in code.split(|c| !word(c)).filter(|w| !w.is_empty()) {
            if !words.contains(w) {
                words.insert(w.to_string());
            }
        }
    };
    body.iter().for_each(|l| take(&l.text()));
    exports.iter().for_each(|e| take(e.code()));
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_import_prints() {
        let id = Some(530);
        for (import, line) in [
            (Import::bare("m"), "import \"m\";"),
            (Import::whole("a", "m", None), "import * as a from \"m\";"),
            (
                Import::whole("a", "m", None).loaded_by(LoaderKind::ImportDefault),
                "import a from \"m\";",
            ),
            (
                Import::whole("a", "m", None).loaded_by(LoaderKind::ImportAll),
                "import * as a from \"m\";",
            ),
            (
                Import::whole("a", "m", id),
                "import * as a from \"m\" /* 530 */;",
            ),
            (
                Import::named("a", "a", "m", id),
                "import { a } from \"m\" /* 530 */;",
            ),
            (
                Import::named("a", "b", "m", None),
                "import { a as b } from \"m\";",
            ),
            (
                Import::named("get Foo", "get_Foo", "m", None),
                "import { \"get Foo\" as get_Foo } from \"m\";",
            ),
        ] {
            assert_eq!(import.to_string(), line);
        }
    }

    #[test]
    fn a_name_that_is_no_identifier_is_bound_as_one() {
        let local = crate::util::sanitize_identifier("get ActivityIndicator");
        assert_eq!(
            Import::whole(&local, "get ActivityIndicator", None).to_string(),
            "import * as get_ActivityIndicator from \"get ActivityIndicator\";"
        );
    }

    #[test]
    fn a_name_an_import_loses_leaves_the_others() {
        let mut import = Import::named("a", "a", "m", Some(1));
        if let Binds::Named(specifiers) = &mut import.binds {
            specifiers.push(Specifier {
                export: "b".into(),
                local: "c".into(),
            });
        }
        assert_eq!(import.locals().collect::<Vec<_>>(), ["a", "c"]);
        import.unbind("c");
        assert_eq!(import.to_string(), "import { a } from \"m\" /* 1 */;");
        import.unbind("a");
        assert_eq!(import, Import::bare("m"));
    }

    #[test]
    fn every_export_prints() {
        let s = str::to_string;
        for (export, line) in [
            (Export::All { module: s("m") }, "export * from \"m\";"),
            (
                Export::AllAs {
                    name: s("a"),
                    module: s("m"),
                },
                "export * as a from \"m\";",
            ),
            (
                Export::From {
                    export: s("a"),
                    name: s("a"),
                    module: s("m"),
                },
                "export { a } from \"m\";",
            ),
            (
                Export::From {
                    export: s("a"),
                    name: s("default"),
                    module: s("m"),
                },
                "export { a as default } from \"m\";",
            ),
            (
                Export::Local {
                    local: s("a"),
                    name: s("a"),
                },
                "export { a };",
            ),
            (Export::Default(s("f()")), "export default f();"),
            (
                Export::Const {
                    name: s("a"),
                    value: s("1"),
                },
                "export const a = 1;",
            ),
            (
                Export::Function {
                    name: s("f"),
                    text: s("function f() {}"),
                },
                "export function f() {}",
            ),
            (
                Export::PrivateConst {
                    local: s("a_b_export"),
                    value: s("1"),
                    name: s("a b"),
                },
                "const a_b_export = 1;\nexport { a_b_export as \"a b\" };",
            ),
        ] {
            assert_eq!(export.to_string(), line);
        }
    }

    // Only the binding is the module's: its name for importers and the module it is from
    // stay as they are.
    #[test]
    fn a_rename_leaves_what_is_not_the_modules_own() {
        let mut import = Import::whole("dep", "dep", None);
        import.rename("dep", "dep2");
        assert_eq!(import.to_string(), "import * as dep2 from \"dep\";");
        let mut exports = [Export::Const {
            name: "dep".into(),
            value: "dep.x".into(),
        }];
        let renames = [("dep".to_string(), "dep2".to_string())];
        rename_everywhere(&renames, &mut [], &mut exports);
        assert_eq!(exports[0].to_string(), "export const dep = dep2.x;");
    }

    #[test]
    fn a_rename_leaves_a_word_that_only_contains_the_name() {
        assert_eq!(
            replace_whole_word("mm(m, m_m, $m)", "m", "m2"),
            "mm(m2, m_m, $m)"
        );
    }
}
