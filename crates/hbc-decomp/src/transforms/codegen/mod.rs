mod class_statics;
mod control_flow;
mod esm_boilerplate;
mod esm_clashes;
mod esm_classify;
mod esm_descriptors;
mod esm_gen;
mod esm_imports;
mod esm_lines;
mod esm_order;
mod esm_patterns;
mod esm_scan;
mod expr_gen;
mod format;
mod function_text;
mod method_homes;
pub(crate) mod module_returns;
mod nested_facts;
mod offsets;
mod pattern_decls;
mod proto_literal;
mod stmt_gen;
pub(crate) mod template_lines;
pub(crate) mod text_edits;

#[cfg(test)]
mod tests;

pub use function_text::FunctionText;
pub use method_homes::{drop_parent_reads, method_homes, reads_super, MethodHomes};
pub use nested_facts::NestedFacts;
pub use offsets::{OffsetSites, Sites};

use crate::ir::Statement;
use esm_lines::{Export, Import};
use std::collections::BTreeMap;
use std::sync::Arc;

pub(super) fn is_effectively_empty(stmts: &[Statement]) -> bool {
    stmts.iter().all(|s| match s {
        Statement::Block(inner) => inner.is_empty() || is_effectively_empty(inner),
        // `continue` is no such thing: with code after the `if`, an `else { continue; }`
        // left out fell into that code.
        _ => false,
    })
}

pub(super) fn is_exports_like(name: &str) -> bool {
    crate::analysis::metro::registry::FactoryRoles::matches_exports_name(name)
}

pub(super) fn is_module_like(name: &str) -> bool {
    crate::analysis::metro::registry::FactoryRoles::matches_module_name(name)
}

pub(super) fn indent_multiline(s: &str, prefix: &str) -> String {
    let mut lines = s.lines();
    let mut result = String::new();
    if let Some(first) = lines.next() {
        result.push_str(prefix);
        result.push_str(first);
    }
    for line in lines {
        result.push('\n');
        template_lines::indent_line(&mut result, line, prefix);
    }
    result
}

// Sanitize a module name into a valid JavaScript identifier for import renaming.
// e.g. "react-native" -> "reactNative", "@babel/runtime/helpers/interop" -> "interop"
pub(super) fn sanitize_import_name(mod_name: &str) -> String {
    // Take the last path component
    let base = mod_name.rsplit('/').next().unwrap_or(mod_name);
    if base.is_empty() {
        return String::new();
    }

    // Convert to valid camelCase identifier
    let mut result = String::new();
    let mut capitalize_next = false;
    for ch in base.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '$' {
            if capitalize_next && !result.is_empty() {
                result.extend(ch.to_uppercase());
                capitalize_next = false;
            } else {
                result.push(ch);
                capitalize_next = false;
            }
        } else if ch == '-' || ch == '.' || ch == ' ' {
            // Spaces appear in Metro-inferred names like "get ActivityIndicator"
            capitalize_next = true;
        }
        // Skip other non-identifier chars
    }

    // Ensure starts with valid identifier char
    if result.starts_with(|c: char| c.is_ascii_digit()) {
        result.insert(0, '_');
    }

    // Reject empty, too-short (single char), or JS reserved words
    if result.len() <= 1
        || matches!(
            result.as_str(),
            "default"
                | "export"
                | "import"
                | "class"
                | "function"
                | "return"
                | "var"
                | "let"
                | "const"
                | "if"
                | "else"
                | "for"
                | "while"
                | "do"
                | "switch"
                | "case"
                | "break"
                | "continue"
                | "new"
                | "delete"
                | "typeof"
                | "void"
                | "in"
                | "of"
                | "instanceof"
                | "this"
                | "super"
                | "with"
                | "throw"
                | "try"
                | "catch"
                | "finally"
                | "yield"
                | "await"
                | "async"
                | "from"
                | "true"
                | "false"
                | "null"
                | "undefined"
        )
    {
        return String::new();
    }

    result
}

// A loop or `catch` variable that is still a register prints as `fallback`, and the body
// reads it so. No function in the body can read a register of this one.
pub(super) fn named_head<'b>(
    variable: &str,
    fallback: &str,
    body: &'b [Statement],
) -> (String, std::borrow::Cow<'b, [Statement]>) {
    use crate::ir::{AssignTarget, Binding, Expression, MutVisitor, Value};
    let digits = variable.strip_prefix('r');
    if !digits.is_some_and(|d| d.bytes().all(|c| c.is_ascii_digit())) {
        return (variable.to_string(), body.into());
    }
    struct Rename<'n>(&'n str, &'n str);
    impl Rename<'_> {
        fn binding(&self, b: &mut Binding) {
            if b.to_string() == self.0 {
                *b = Binding::Variable(self.1.into());
            }
        }
    }
    impl MutVisitor for Rename<'_> {
        fn visit_binding_def(&mut self, name: &mut String) {
            if name == self.0 {
                *name = self.1.to_string();
            }
        }
        fn visit_expression(&mut self, e: &mut Expression) {
            if let Expression::Value(Value::Binding(b)) = e {
                self.binding(b);
            }
            self.walk_expression(e);
        }
        fn visit_assign_target(&mut self, t: &mut AssignTarget) {
            if let AssignTarget::Binding(b) = t {
                self.binding(b);
            }
            self.walk_assign_target(t);
        }
    }
    let mut body = body.to_vec();
    let mut rename = Rename(variable, fallback);
    body.iter_mut().for_each(|s| rename.visit_statement(s));
    (fallback.to_string(), body.into())
}

// Replace all whole-word occurrences of `old` with `new_val` in `text`.
// A word boundary is a non-identifier character (not [a-zA-Z0-9_$]) or start/end of string.
pub(super) fn replace_whole_word(text: &str, old: &str, new_val: &str) -> String {
    if old.is_empty() {
        return text.to_string();
    }
    let is_word = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'$';
    let bytes = text.as_bytes();
    let mut result = String::with_capacity(text.len());
    let mut done = 0;
    for (at, _) in text.match_indices(old) {
        let end = at + old.len();
        if (at == 0 || !is_word(bytes[at - 1])) && bytes.get(end).is_none_or(|b| !is_word(*b)) {
            result.push_str(&text[done..at]);
            result.push_str(new_val);
            done = end;
        }
    }
    result.push_str(&text[done..]);
    result
}

use crate::analysis::structure::labels::labelled_block;

// What a function whose body could not be rendered prints as. It parses as
// an empty body, keeps the function id, and stays searchable.
// Whether a statement contains `break label` or `continue label`.
fn stmt_jumps_to_label(stmt: &Statement, label: &str) -> bool {
    use crate::ir::Visitor;
    struct J<'a>(&'a str, bool);
    impl<'a, 'b> Visitor<'b> for J<'a> {
        fn visit_statement(&mut self, s: &'b Statement) {
            match s {
                Statement::Break(Some(l)) | Statement::Continue(Some(l)) if l == self.0 => {
                    self.1 = true
                }
                _ => self.walk_statement(s),
            }
        }
    }
    let mut j = J(label, false);
    j.visit_statement(stmt);
    j.1
}

pub const BODY_HOLE: &str = "/* body not rendered";

pub fn body_hole(id: u32) -> String {
    format!("{{ {BODY_HOLE}: F{id} */ }}")
}

// `label0:` as the structure recovery spells a loop label, and nothing else.
pub(crate) fn loop_label(text: &str) -> Option<&str> {
    let name = text.strip_suffix(':')?;
    let digits = name.strip_prefix("label")?;
    (!digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit())).then_some(name)
}

// Options for code generation.
#[derive(Debug, Clone)]
pub struct CodegenOptions {
    // Indentation string.
    pub indent: String,
    // Include block labels as comments.
    pub include_labels: bool,
}

impl Default for CodegenOptions {
    fn default() -> Self {
        Self {
            indent: "  ".to_string(),
            include_labels: false,
        }
    }
}

impl CodegenOptions {
    pub fn new() -> Self {
        Self::default()
    }
}

// Info about a descriptor object used in Object.defineProperty calls.
pub(super) struct DescriptorInfo {
    // The rendered return value from a getter function, if present.
    pub getter_return: Option<String>,
    // The rendered direct "value" property, if present.
    pub value_prop: Option<String>,
}

// Classification of an IR statement for ESM output generation.
enum EsmClassification {
    // Statement resolves to an ESM import (e.g. `import x from "mod"`)
    Import(Import),
    // Statement resolves to an ESM export (e.g. `export const x = ...`)
    Export(Export),
    // Statement generates both an import and an export (e.g. `export default require(dep)(args)`)
    ImportAndExport(Import, Export),
    // Statement generates an import, and a local variable that starts as it.
    // Used when the module writes to the name again later: an import binding is
    // immutable, so `invariant = require(31)` followed by `invariant = interop`
    // has to become `import invariant_mod ...` plus `let invariant = invariant_mod`.
    ImportAndLocal(Import, String),
    // Boilerplate that should be removed from output
    Skip,
    // Regular code to keep in the module body
    Body,
}

// Code generator.
#[derive(Clone)]
pub struct Codegen {
    pub(super) options: CodegenOptions,
    pub(super) indent_level: usize,
    // Expression nesting while rendering. A left-leaning chain of ten thousand
    // `+` terms exists in real bundles and would otherwise recurse once per
    // term; past the cap the innermost part is elided rather than the process
    // overflowing its stack.
    pub(super) expr_depth: std::cell::Cell<usize>,
    pub(super) import_map: Option<Arc<BTreeMap<u32, String>>>,
    // When true, generate ESM-style output for module factories.
    pub(super) esm_mode: bool,
    // Module dependency index -> name map (used in ESM mode to resolve require IDs).
    pub(super) dep_names: Option<BTreeMap<u32, String>>,
    // Module dependency index -> absolute module id (used to annotate imports with
    // the stable module id `/* N */` when the resolved require is `dependencyMap[idx]`).
    pub(super) dep_ids: Option<BTreeMap<u32, u32>>,
    // The bundle's own ids of the modules filed under another one
    // (`MetroRegistry::wide_ids`): what is printed.
    pub(super) wide_ids: Arc<BTreeMap<u32, i64>>,
    // Pre-rendered inline function bodies (function_id -> complete function expression string).
    pub(super) inline_bodies: Arc<BTreeMap<u32, FunctionText>>,
    // Functions whose own name, on an expression, would hide a variable they
    // use. A method or a declaration binds no name inside, and keeps it.
    pub(super) unnamed_functions: Arc<std::collections::BTreeSet<u32>>,
    // Functions `new` may be called on: `{ P: function P() {} }`, not `{ P() {} }`.
    pub(super) constructed_functions: Arc<std::collections::BTreeSet<u32>>,
    pub(super) method_homes: Arc<MethodHomes>,
    pub(super) nested: Arc<NestedFacts>,
    // Names written by the function bodies that get inlined into this module, with
    // the child's own `let` declarations already excluded. Those bodies are only
    // available here as rendered strings, so the ESM pass cannot see their writes
    // on its own, and a write buried in one of them invalidates an import binding
    // just as surely as a write at the top level.
    pub(super) nested_writes: BTreeMap<String, usize>,
    // The names the IR gives the module factory's own environment slots
    // (closure model K4.4b). Each one the module's top level does not bind is
    // declared there, whatever the rendered bodies declare for themselves.
    pub(super) module_slot_names: std::collections::BTreeSet<String>,
    pub(super) dependency_list: Option<String>,
    // Globals that a declaration of the module, or the one being printed, hides:
    // these print as `globalThis.fetch`. `export const setTimeout = (f) =>
    // setTimeout(f)` would call itself.
    pub(super) hidden_globals: Arc<std::collections::BTreeSet<String>>,
    // The static private members of the class statement being rendered, taken
    // from the writes right after it (`class_statics`).
    pub(super) class_statics: Option<class_statics::ClassStatics>,
    // The module being put together assigns a pattern at its top level.
    pub(super) declares_patterns: bool,
    // The variable the object literal being printed is bound to: the home object
    // of its methods that read `super` (`proto_literal`).
    pub(super) super_home: Vec<String>,
    // Where the function being printed comes from (`--show-offsets`).
    pub(super) offsets: Option<Sites>,
}

impl Codegen {
    pub fn new(options: CodegenOptions) -> Self {
        Codegen {
            options,
            indent_level: 0,
            expr_depth: std::cell::Cell::new(0),
            import_map: None,
            esm_mode: false,
            dep_names: None,
            dep_ids: None,
            wide_ids: Arc::default(),
            inline_bodies: Arc::new(BTreeMap::new()),
            unnamed_functions: Arc::default(),
            constructed_functions: Arc::default(),
            method_homes: Arc::default(),
            nested: Arc::default(),
            nested_writes: BTreeMap::new(),
            module_slot_names: std::collections::BTreeSet::new(),
            dependency_list: None,
            hidden_globals: Arc::default(),
            class_statics: None,
            declares_patterns: false,
            super_home: Vec::new(),
            offsets: None,
        }
    }

    pub fn with_imports(mut self, imports: BTreeMap<u32, String>) -> Self {
        self.import_map = Some(Arc::new(imports));
        self
    }

    // `with_imports`, sharing a map many codegens read.
    pub fn with_shared_imports(mut self, imports: Arc<BTreeMap<u32, String>>) -> Self {
        self.import_map = Some(imports);
        self
    }

    pub fn with_esm_mode(mut self, dep_names: BTreeMap<u32, String>) -> Self {
        self.esm_mode = true;
        self.dep_names = Some(dep_names);
        self
    }

    // Provide the dependency-index -> absolute-module-id map so imports can be
    // annotated with the stable module id `/* N */`.
    pub fn with_esm_module_meta(mut self, dep_ids: BTreeMap<u32, u32>) -> Self {
        self.dep_ids = Some(dep_ids);
        self
    }

    pub fn with_wide_ids(mut self, wide_ids: Arc<BTreeMap<u32, i64>>) -> Self {
        self.wide_ids = wide_ids;
        self
    }

    // The id the bundle registered a module under.
    pub(super) fn shown_id(&self, id: u32) -> i64 {
        self.wide_ids.get(&id).copied().unwrap_or(i64::from(id))
    }

    pub fn with_inline_bodies(mut self, bodies: Arc<BTreeMap<u32, FunctionText>>) -> Self {
        self.inline_bodies = bodies;
        self
    }

    pub fn with_nested_facts(mut self, facts: Arc<NestedFacts>) -> Self {
        self.nested = facts;
        self
    }

    pub fn with_method_homes(mut self, homes: Arc<MethodHomes>) -> Self {
        self.method_homes = homes;
        self
    }

    pub fn with_constructed_functions(
        mut self,
        functions: Arc<std::collections::BTreeSet<u32>>,
    ) -> Self {
        self.constructed_functions = functions;
        self
    }

    pub fn with_unnamed_functions(
        mut self,
        functions: Arc<std::collections::BTreeSet<u32>>,
    ) -> Self {
        self.unnamed_functions = functions;
        self
    }

    // Writes performed by the descendant bodies rendered inside this module.
    pub fn with_nested_writes(mut self, writes: BTreeMap<String, usize>) -> Self {
        self.nested_writes = writes;
        self
    }

    // The globals this module exports a value of its own under.
    pub fn with_hidden_globals(mut self, names: Arc<std::collections::BTreeSet<String>>) -> Self {
        self.hidden_globals = names;
        self
    }

    // Whether `globalThis.name` can print as `name`.
    pub(super) fn is_plain_global(&self, name: &str) -> bool {
        crate::ir::expr::display::is_builtin_global(name) && !self.hidden_globals.contains(name)
    }

    // The module's dependency array as printed, when all of it is known.
    pub fn with_dependency_list(mut self, list: Option<String>) -> Self {
        self.dependency_list = list;
        self
    }

    // The names the module factory's own slots carry (`module_slot_names`).
    pub fn with_module_slot_names(mut self, names: std::collections::BTreeSet<String>) -> Self {
        self.module_slot_names = names;
        self
    }

    // Generate code for a list of statements.
    //
    // Bounded on the same budget as expressions: `if`/`while`/`try` bodies are
    // themselves statement lists, so this recurses once per level of block
    // nesting. See `crate::ir::depth`.
    pub fn generate_statements(&mut self, statements: &[Statement]) -> String {
        let Some(_guard) = crate::ir::depth::DepthGuard::enter() else {
            return format!(
                "{}{}
",
                self.current_indent(),
                crate::ir::depth::TOO_DEEP
            );
        };
        let mut pieces: Vec<pattern_decls::Piece> = Vec::new();
        // A loop label the structure recovery left as `labelN:` belongs to
        // the next loop of this list, which later passes may have separated
        // from it by hoisted declarations. A label with no loop after it is
        // dropped: a label before a `const` is a syntax error.
        let mut pending_label: Option<String> = None;
        // Statements a class above took into its body (`class_statics`).
        let mut taken: std::collections::HashSet<usize> = std::collections::HashSet::new();
        for (i, stmt) in statements.iter().enumerate() {
            if taken.contains(&i) {
                continue;
            }
            // A private name parked in an environment slot is bookkeeping: it is
            // no value a program can hold, and the slot reads as the name.
            if is_private_name_store(stmt, &statements[i + 1..]) {
                continue;
            }
            if let Some((literal, names, took)) = proto_literal::fold(self, &statements[i..]) {
                taken.extend((1..=took).map(|r| i + r));
                let homes = proto_literal::literal_home(&literal)
                    .into_iter()
                    .chain(names.iter().filter_map(proto_literal::bound_name))
                    .collect();
                pieces.push((i, self.generate_with_homes(&literal, homes)));
                for name in &names {
                    pieces.push((i, self.generate_stmt(name)));
                }
                continue;
            }
            if matches!(stmt, Statement::Class { .. }) {
                if let Some((statics, rel)) = class_statics::collect(self, &statements[i..]) {
                    taken.extend(rel.into_iter().map(|r| i + r));
                    self.class_statics = Some(statics);
                }
            }
            if let Statement::Comment(text) = stmt {
                if let Some(label) = loop_label(text) {
                    pending_label = Some(label.to_string());
                    continue;
                }
            }
            if let Some(label) = pending_label.take() {
                if matches!(
                    stmt,
                    Statement::While { .. }
                        | Statement::DoWhile { .. }
                        | Statement::For { .. }
                        | Statement::ForIn { .. }
                        | Statement::ForOf { .. }
                ) {
                    // A label no `break`/`continue` names is noise: 5 654 of
                    // them for 14 labelled jumps on the reference bundle.
                    let named = labelled_block(stmt).is_none() && stmt_jumps_to_label(stmt, &label);
                    if named {
                        pieces.push((i, format!("{}{label}:\n", self.current_indent())));
                    }
                } else {
                    pending_label = Some(label);
                }
            }
            pieces.push((i, self.generate_with_home(stmt)));
        }
        self.declare_patterns(statements, &mut pieces);
        (pieces.into_iter())
            .map(|(i, text)| self.placed(&statements[i], text))
            .collect()
    }

    // `stmt`, with the variable it binds an object literal to as the home object
    // of that literal's methods.
    fn generate_with_home(&mut self, stmt: &Statement) -> String {
        let home = proto_literal::literal_home(stmt).into_iter().collect();
        self.generate_with_homes(stmt, home)
    }

    // The same, the object going by several names.
    fn generate_with_homes(&mut self, stmt: &Statement, homes: Vec<String>) -> String {
        let outer = std::mem::replace(&mut self.super_home, homes);
        let text = self.generate_stmt(stmt);
        self.super_home = outer;
        text
    }

    pub(super) fn current_indent(&self) -> String {
        self.options.indent.repeat(self.indent_level)
    }
}

// `slot = #name`: a private name parked in an environment slot, which every
// reader names after it; or a local declared with one that nothing after it reads
// (what `new C()` restored from an inlined constructor left behind). A local
// still read (`const tmp = #x; this[tmp] = v`) stays.
fn is_private_name_store(stmt: &Statement, rest: &[Statement]) -> bool {
    let (var, value) = match stmt {
        Statement::Let { name, value, .. } => (name, value),
        Statement::Assign {
            target: crate::ir::AssignTarget::Binding(crate::ir::Binding::Variable(v)),
            value,
        } => (v, value),
        _ => return false,
    };
    if crate::ir::expr::display::private_field_name(value).is_none() {
        return false;
    }
    var.slot.is_some()
        || (matches!(stmt, Statement::Let { .. }) && !reads_variable(rest, &var.name))
}

fn reads_variable(stmts: &[Statement], name: &str) -> bool {
    use crate::ir::{Binding, Expression, Value, Visitor};
    struct R<'n>(&'n str, bool);
    impl<'a> Visitor<'a> for R<'_> {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                self.1 |= v.name == self.0;
            }
            self.walk_expression(e);
        }
    }
    let mut r = R(name, false);
    for s in stmts {
        r.visit_statement(s);
    }
    r.1
}
