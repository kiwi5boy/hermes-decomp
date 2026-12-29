use super::esm_imports::{
    consolidate_imports, fold_redundant_imports, make_default_imports_distinct,
};
use super::text_edits;
use super::{replace_whole_word, sanitize_import_name, Codegen, DescriptorInfo, EsmClassification};
use crate::ir::Statement;

impl Codegen {
    // Generate ESM-style module output from IR statements.
    // Classifies statements into imports, body, and exports at the IR level,
    // replacing regex-based text rewriting.
    pub fn generate_esm_module(
        &mut self,
        statements: &[Statement],
        // As the bundle registered it, which may be wider than a u32.
        module_id: i64,
        module_name: Option<&str>,
    ) -> String {
        use std::collections::{HashMap, HashSet};

        // Pre-pass 0: Detect re-export modules (Object.keys(source).forEach pattern)
        // These modules just re-export everything from another module.
        if let Some(reexport) = self.detect_reexport_module(statements) {
            text_edits::nothing_printed();
            let mut output = String::new();
            if let Some(name) = module_name {
                output.push_str(&format!("// Module {module_id} ({name})\n"));
            } else {
                output.push_str(&format!("// Module {module_id}\n"));
            }
            output.push_str(&reexport);
            output.push('\n');
            return output;
        }

        // Pre-pass: rename a generic import binding (`closure_3 = require(id)`) to
        // its module's name, so it renders as `import _slicedToArray from
        // "_slicedToArray"` instead of `import closure_3 from "_slicedToArray"`, and
        // several captures of one module collapse to a single binding (which import
        // consolidation then folds into one line).
        let import_renames = self.import_binding_renames(statements);
        let renamed_owned: Vec<Statement>;
        let statements: &[Statement] = if import_renames.is_empty() {
            statements
        } else {
            let mut s = statements.to_vec();
            crate::analysis::naming::rename_variables_in_stmts(&mut s, &import_renames);
            for (old, new_name) in &import_renames {
                text_edits::factory(old, new_name);
            }
            renamed_owned = s;
            &renamed_owned
        };

        // Pre-pass: names the module writes to more than once at top level. The
        // first write may look like a module load and become an import, but an ESM
        // import binding is immutable, so any later write to the same name has to
        // land on a local instead.
        // Counting reaches nested blocks and bodies, not just the top level, because
        // a write buried in a branch invalidates the import just as surely. Counting
        // one name too many only costs a local alias that is still correct JS, while
        // missing one emits an assignment to an import, which is not.
        let rebound: HashSet<String> = {
            use crate::ir::{AssignTarget, Visitor};
            struct W<'a>(&'a mut HashMap<String, u32>);
            impl<'b> Visitor<'b> for W<'_> {
                fn visit_statement(&mut self, s: &'b Statement) {
                    if let Statement::Let { name, .. } = s {
                        *self.0.entry(name.name.clone()).or_insert(0) += 1;
                    }
                    self.walk_statement(s);
                }
                fn visit_assign_target(&mut self, t: &'b AssignTarget) {
                    if let AssignTarget::Binding(crate::ir::Binding::Variable(name)) = t {
                        *self.0.entry(name.name.clone()).or_insert(0) += 1;
                    }
                    self.walk_assign_target(t);
                }
            }
            let mut writes: HashMap<String, u32> = HashMap::new();
            {
                let mut w = W(&mut writes);
                // Loading the same module again into the name is no other value: one
                // import. With a local for it, a function called above the local's
                // declaration read it too early (BlueWallet 2132's `utils`).
                let mut loaded: HashMap<&str, i64> = HashMap::new();
                for stmt in statements {
                    let load = match stmt {
                        Statement::Let { name, value, .. }
                        | Statement::Assign {
                            target: AssignTarget::Binding(crate::ir::Binding::Variable(name)),
                            value,
                        } => self
                            .resolve_require_module_id(value)
                            .map(|(_, id)| (name.name.as_str(), id)),
                        _ => None,
                    };
                    if let Some((name, id)) = load {
                        if loaded.get(name) == Some(&id) {
                            continue;
                        }
                        loaded.entry(name).or_insert(id);
                    }
                    w.visit_statement(stmt);
                }
            }
            // Bodies inlined into this module are rendered strings by now, so their
            // writes are folded in from the count the pipeline took over the IR of
            // every descendant function.
            for (name, count) in &self.nested_writes {
                *writes.entry(name.clone()).or_insert(0) += *count as u32;
            }
            writes
                .into_iter()
                .filter(|(_, c)| *c > 1)
                .map(|(n, _)| n)
                .collect()
        };

        // Pre-pass: collect descriptor variables (objects with get/value used in defineProperty)
        let mut descriptor_vars: HashMap<String, DescriptorInfo> = HashMap::new();
        let mut consumed_descriptors: HashSet<String> = HashSet::new();

        // Pass 1: Find all Let/Assign that define descriptor-like objects
        for stmt in statements {
            match stmt {
                Statement::Let { name, value, .. } => {
                    if let Some(info) = self.extract_descriptor_info(value) {
                        descriptor_vars.insert(name.name.clone(), info);
                    }
                }
                Statement::Assign {
                    target: crate::ir::AssignTarget::Binding(crate::ir::Binding::Variable(name)),
                    value,
                } => {
                    if let Some(info) = self.extract_descriptor_info(value) {
                        descriptor_vars.insert(name.name.clone(), info);
                    }
                }
                _ => {}
            }
        }

        // Pass 2: Find defineProperty calls that reference descriptor vars, mark them consumed
        for stmt in statements {
            if let Statement::Expr(expr) = stmt {
                if let Some(var_name) = self.get_define_property_descriptor_var(expr) {
                    if descriptor_vars.contains_key(&var_name) {
                        consumed_descriptors.insert(var_name);
                    }
                }
            }
        }

        // Pre-pass 3: Detect `Object.keys(X) + X.forEach(...)` re-export pairs
        // Pattern: X = Object.keys(X); let _ = X.forEach(cb) → export * from "modName"
        // Build a map of import variable → module name from the statements
        let mut import_var_to_module: HashMap<String, String> = HashMap::new();
        for stmt in statements {
            match stmt {
                Statement::Let { name, value, .. }
                | Statement::Assign {
                    target: crate::ir::AssignTarget::Binding(crate::ir::Binding::Variable(name)),
                    value,
                } => {
                    if let Some(mod_name) = self.resolve_require_module(value) {
                        import_var_to_module.insert(name.name.clone(), mod_name);
                    }
                    // Also check wrapper(require(N))
                    if let crate::ir::Expression::Call { arguments, .. } = value {
                        for arg in Self::effective_args(arguments) {
                            if let Some(mod_name) = self.resolve_require_module(arg) {
                                import_var_to_module.insert(name.name.clone(), mod_name);
                                break;
                            }
                        }
                    }
                }
                _ => {}
            }
        }

        // Find Object.keys(X) assignments followed by X.forEach(...) calls
        let mut reexport_vars: HashSet<String> = HashSet::new(); // vars that are re-exported via forEach
        let mut reexport_skip_stmts: HashSet<usize> = HashSet::new(); // indices to skip
        let mut reexport_exports: Vec<(usize, String)> = Vec::new(); // (insert_at_index, export_line)

        for (i, stmt) in statements.iter().enumerate() {
            // Detect: X = Object.keys(X) (Assign where value is keys() call)
            // Also extract the source variable from Object.keys(SRC)
            let keys_info = match stmt {
                Statement::Assign {
                    target: crate::ir::AssignTarget::Binding(crate::ir::Binding::Variable(name)),
                    value,
                } => {
                    if self.is_object_keys_call(value) {
                        let src = self
                            .extract_object_keys_source(value)
                            .unwrap_or_else(|| name.name.clone());
                        Some((name.name.clone(), src))
                    } else {
                        None
                    }
                }
                Statement::Let { name, value, .. } => {
                    if self.is_object_keys_call(value) {
                        let src = self
                            .extract_object_keys_source(value)
                            .unwrap_or_else(|| name.name.clone());
                        Some((name.name.clone(), src))
                    } else {
                        None
                    }
                }
                _ => None,
            };
            if let Some((target_var, source_var)) = keys_info {
                // Look for the next statement: _ = X.forEach(callback) or let _ = X.forEach(callback)
                if i + 1 < statements.len() {
                    let next = &statements[i + 1];
                    let is_foreach = match next {
                        Statement::Let { value, .. }
                        | Statement::Expr(value)
                        | Statement::Assign { value, .. } => {
                            self.is_foreach_on_var(value, &target_var)
                                && self.copies_to_exports(value)
                        }
                        _ => false,
                    };
                    if is_foreach {
                        // The load this enumeration copies: the nearest earlier
                        // `source = require(N)`. One register serves every
                        // re-export of a module (`m = require(A); m = keys(m);
                        // …; m = require(B)`), so the name alone maps to the
                        // last load. Between the load and the keys sit the
                        // stores of the module into the slot the copying
                        // callback reads (`m2 = m`): they go with it.
                        let mut nearest: Option<(usize, String)> = None;
                        let mut slot_copies = Vec::new();
                        for j in (0..i).rev() {
                            match &statements[j] {
                                Statement::Let { name, value, .. }
                                | Statement::Assign {
                                    target:
                                        crate::ir::AssignTarget::Binding(crate::ir::Binding::Variable(
                                            name,
                                        )),
                                    value,
                                } if name.name == source_var => {
                                    if let Some(m) = self.resolve_require_module(value) {
                                        nearest = Some((j, m));
                                    }
                                    break;
                                }
                                Statement::Let {
                                    name,
                                    value:
                                        crate::ir::Expression::Value(crate::ir::Value::Binding(
                                            crate::ir::Binding::Variable(v),
                                        )),
                                    ..
                                }
                                | Statement::Assign {
                                    target:
                                        crate::ir::AssignTarget::Binding(crate::ir::Binding::Variable(
                                            name,
                                        )),
                                    value:
                                        crate::ir::Expression::Value(crate::ir::Value::Binding(
                                            crate::ir::Binding::Variable(v),
                                        )),
                                } if v.name == source_var
                                    && name.name != source_var
                                    && mentions(statements, &name.name) <= 1 =>
                                {
                                    slot_copies.push(j);
                                }
                                _ => break,
                            }
                        }
                        let mod_name = nearest
                            .as_ref()
                            .map(|(_, m)| m)
                            .or_else(|| import_var_to_module.get(&source_var))
                            .or_else(|| import_var_to_module.get(&target_var));
                        if let Some(mod_name) = mod_name {
                            if let Some((j, _)) = &nearest {
                                reexport_skip_stmts.insert(*j);
                                reexport_skip_stmts.extend(slot_copies.iter().copied());
                            }
                            reexport_skip_stmts.insert(i);
                            reexport_skip_stmts.insert(i + 1);
                            reexport_exports.push((i, format!("export * from \"{mod_name}\";")));
                            reexport_vars.insert(source_var);
                        }
                    }
                }
            }
        }

        let mut imports = Vec::new();
        let mut body_stmts = Vec::new();
        // Local aliases already declared for a re-bound module load.
        let mut declared_aliases: HashSet<String> = HashSet::new();
        let mut exports = Vec::new();

        let mut skipped_helpers: Vec<(usize, String, String)> = Vec::new();
        // Loads an `export *` took over: the statement, the name, its import line,
        // and an alias line with its place in the body.
        type Load = (usize, String, String, Option<(usize, String)>);
        let mut reexported_loads: Vec<Load> = Vec::new();
        let last_writes = last_export_writes(statements);
        let placed = super::esm_order::Placed::find(statements, |i, name| {
            last_writes.get(name).is_some_and(|&(at, _)| at == i)
        });
        for (i, stmt) in statements.iter().enumerate() {
            // An export given another value later is the last write; what is read of it
            // before then is the module's own object.
            if export_write(stmt).is_some_and(|(name, value)| {
                last_writes
                    .get(&name)
                    .is_some_and(|&(at, last)| i < at && value != last)
            }) && !reexport_skip_stmts.contains(&i)
            {
                match self.classify_esm_stmt_with_descriptors(stmt, &descriptor_vars, &rebound) {
                    EsmClassification::Skip => text_edits::skipped(i),
                    _ => body_stmts.push(self.generate_stmt(stmt)),
                }
                continue;
            }
            // Skip statements consumed by re-export pattern
            if reexport_skip_stmts.contains(&i) {
                text_edits::skipped(i);
                // If this index has a re-export line, emit it
                for (idx, line) in &reexport_exports {
                    if *idx == i {
                        exports.push(line.clone());
                    }
                }
                if let Some(name) = bound_name(stmt) {
                    let at = body_stmts.len();
                    match self.classify_esm_stmt_with_descriptors(stmt, &descriptor_vars, &rebound)
                    {
                        EsmClassification::Import(imp) => {
                            reexported_loads.push((i, name.to_string(), imp, None));
                        }
                        EsmClassification::ImportAndBody(imp, line) => {
                            let line = Some((at, line));
                            reexported_loads.push((i, name.to_string(), imp, line));
                        }
                        _ => {}
                    }
                }
                continue;
            }

            // Skip Let/Assign that define consumed descriptor variables
            let skip_descriptor = match stmt {
                // The descriptor's own definition, not another value the name
                // holds (tslib's `obj = function __assign`, a slot spelled like
                // the descriptor's register).
                Statement::Let { name, value, .. }
                | Statement::Assign {
                    target: crate::ir::AssignTarget::Binding(crate::ir::Binding::Variable(name)),
                    value,
                } => {
                    consumed_descriptors.contains(name.as_str())
                        && self.extract_descriptor_info(value).is_some()
                }
                _ => false,
            };
            if skip_descriptor {
                text_edits::skipped(i);
                continue;
            }

            // Skip import statements for variables that became export * re-exports
            // (the import is subsumed by the export * from)
            let is_reexport_import = match stmt {
                Statement::Let { name, .. }
                | Statement::Assign {
                    target: crate::ir::AssignTarget::Binding(crate::ir::Binding::Variable(name)),
                    ..
                } => reexport_vars.contains(name.as_str()),
                _ => false,
            };

            match self.classify_esm_stmt_with_descriptors(stmt, &descriptor_vars, &rebound) {
                EsmClassification::Import(line) => {
                    // Skip import for re-exported modules
                    if is_reexport_import {
                        if let Some(name) = bound_name(stmt) {
                            reexported_loads.push((i, name.to_string(), line, None));
                        }
                        continue;
                    }
                    imports.push(line);
                }
                EsmClassification::Export(line) => {
                    exports.push(line);
                    body_stmts.extend(placed.mark(i));
                }
                EsmClassification::ImportAndExport(imp, exp) => {
                    imports.push(imp);
                    exports.push(exp);
                    body_stmts.extend(placed.mark(i));
                }
                EsmClassification::ImportAndBody(imp, line) => {
                    let (imp, line) = alias_of_its_own(&imports, imp, line);
                    if !is_reexport_import || !imports.contains(&imp) {
                        imports.push(imp);
                    }
                    // A module can load the same dependency from several places, and
                    // each load asks for the same local alias. Declaring it every
                    // time redeclares the binding, which is a syntax error, so only
                    // the first one declares and the rest assign.
                    body_stmts.push(alias_line_once(line, &mut declared_aliases));
                }
                EsmClassification::Skip => {
                    text_edits::skipped(i);
                    if let Some(name) = interop_helper_name(stmt) {
                        skipped_helpers.push((i, name, self.generate_stmt(stmt)));
                    }
                }
                EsmClassification::Body => body_stmts.push(self.generate_stmt(stmt)),
            }
        }
        // `exports.X = undefined`, skipped as what Babel sets before the value, is the
        // export itself where no value follows.
        for name in undefined_exports(statements) {
            let written = format!("exports.{name}");
            let has_value = (exports.iter().flat_map(|e| e.lines()))
                .any(|line| exported_names(line).any(|n| n == name))
                || super::esm_imports::contains_whole_word_in(&body_stmts, &written)
                || super::esm_imports::contains_whole_word_in(&exports, &written);
            if !has_value {
                exports.push(if name == "default" {
                    "export default undefined;".to_string()
                } else if crate::constants::is_reserved_word(&name) || name == "undefined" {
                    format!(
                        "const {name}_export = undefined;\nexport {{ {name}_export as {name} }};"
                    )
                } else {
                    format!("export const {name} = undefined;")
                });
            }
        }
        // `export * from "m"` binds nothing: a module that also uses `m` (`export *
        // from "./scale"; create(scale.vertical)`) still imports it.
        for (i, name, import, alias) in reexported_loads.into_iter().rev() {
            if super::esm_imports::contains_whole_word_in(&body_stmts, &name)
                || super::esm_imports::contains_whole_word_in(&exports, &name)
            {
                text_edits::printed(i);
                if !imports.contains(&import) {
                    imports.push(import);
                }
                if let Some((at, line)) = alias {
                    let line = alias_line_once(line, &mut declared_aliases);
                    body_stmts.insert(at.min(body_stmts.len()), line);
                }
            }
        }
        // A local interop helper is skipped because its calls become imports
        // (`x = _interopRequireDefault(require(N))`); a call left in the body
        // (`devAssert = _interopRequireDefault(devAssert2)`, the import already
        // taken apart) still needs it. It reads nothing of the module's, so it
        // goes first.
        for (i, name, line) in skipped_helpers.into_iter().rev() {
            if super::esm_imports::contains_whole_word_in(&body_stmts, &name)
                || super::esm_imports::contains_whole_word_in(&exports, &name)
            {
                text_edits::printed(i);
                body_stmts.insert(0, line);
            }
        }

        // Post-pass: rename closure_N imports to meaningful names
        // e.g. `import closure_0 from "_typeof"` → `import _typeof from "_typeof"`
        let mut closure_renames: HashMap<String, String> = HashMap::new();
        let mut used_import_names: HashSet<String> = HashSet::new();
        // Collect names already used by non-closure imports
        for imp in &imports {
            // Extract import name from patterns like `import X from` or `import { X }` or `import { Y as X }`
            if let Some(rest) = imp.strip_prefix("import ") {
                if let Some(name) = rest.split_whitespace().next() {
                    if !name.starts_with('{') && !name.starts_with('*') {
                        used_import_names.insert(name.to_string());
                    }
                }
            }
        }
        for imp in &imports {
            // Match: import closure_N from "modName";
            if let Some(rest) = imp.strip_prefix("import ") {
                let parts: Vec<&str> = rest.splitn(3, ' ').collect();
                if parts.len() >= 3
                    && crate::ir::placeholder::has_prefix(parts[0])
                    && parts[1] == "from"
                {
                    let mod_name = parts[2].trim_matches(|c| c == '"' || c == ';');
                    let sanitized = sanitize_import_name(mod_name);
                    if !sanitized.is_empty()
                        && sanitized != parts[0]
                        && !used_import_names.contains(&sanitized)
                    {
                        used_import_names.insert(sanitized.clone());
                        closure_renames.insert(parts[0].to_string(), sanitized);
                    }
                }
            }
            // Match: import { default as closure_N } from "modName";
            if imp.contains("default as closure_") {
                if let Some(start) = imp.find("default as closure_") {
                    let after = &imp[start + "default as ".len()..];
                    if let Some(end) = after.find([' ', '}']) {
                        let closure_name = &after[..end];
                        if crate::ir::placeholder::has_prefix(closure_name) {
                            if let Some(from_idx) = imp.find("from \"") {
                                let mod_part = &imp[from_idx + 6..];
                                if let Some(end_quote) = mod_part.find('"') {
                                    let mod_name = &mod_part[..end_quote];
                                    let sanitized = sanitize_import_name(mod_name);
                                    if !sanitized.is_empty()
                                        && sanitized != closure_name
                                        && !used_import_names.contains(&sanitized)
                                    {
                                        used_import_names.insert(sanitized.clone());
                                        closure_renames.insert(closure_name.to_string(), sanitized);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        // Apply renames to imports and body (using whole-word replacement to avoid partial matches)
        // Sort renames by key for deterministic output
        if !closure_renames.is_empty() {
            let mut sorted_renames: Vec<_> = closure_renames.iter().collect();
            sorted_renames.sort_by_key(|(a, _)| *a);
            for (old, new_name) in &sorted_renames {
                text_edits::all(old, new_name);
            }
            for imp in imports.iter_mut() {
                for (old, new_name) in &sorted_renames {
                    *imp = replace_whole_word(imp, old, new_name);
                }
            }
            for body in body_stmts.iter_mut() {
                for (old, new_name) in &sorted_renames {
                    *body = replace_whole_word(body, old, new_name);
                }
            }
            for exp in exports.iter_mut() {
                for (old, new_name) in &sorted_renames {
                    *exp = replace_whole_word(exp, old, new_name);
                }
            }
        }

        // Consolidate imports: drop the repeated identical lines a module emits when
        // it requires the same dependency from many functions (e.g. `import _curry2
        // from "_curry2";` x65), and merge distinct named imports of the same module
        // into one `import { a, b } from "M";`.
        let mut imports = consolidate_imports(imports);
        // Consolidation collapses the same dependency imported twice. Two
        // different dependencies that inferred one name are still two lines
        // binding it, so they are separated here, body included.
        make_default_imports_distinct(&mut imports, &mut body_stmts, &mut exports);
        let (mut imports, mut extra_consts) =
            fold_redundant_imports(imports, &mut body_stmts, &mut exports);
        // Consolidation and folding collapse *one* module's imports, but two
        // *different* modules can still contribute the same binding name; those
        // have to be made unique or the module does not parse.
        dedupe_import_bindings(&mut imports);

        // Deduplicate exports (e.g. multiple export * from same module)
        {
            let mut seen = HashSet::new();
            exports.retain(|e| seen.insert(e.clone()));
        }
        // `module.exports = exports.default` at the end of a module re-exports
        // the default it already declared; a second `export default` is a parse
        // error and the whole module would be lost for it.
        if exports
            .iter()
            .filter(|e| e.starts_with("export default "))
            .count()
            > 1
        {
            exports.retain(|e| e.trim() != "export default exports.default;");
        }
        // Any other second default still takes the module down. A module only
        // has one; a later declaration keeps its binding without the export,
        // and a later bare expression goes. (The pseudo-module 4294967295, which
        // collects functions no module claims, is where several turn up.)
        let mut defaults = 0;
        exports.retain_mut(|e| {
            let Some(rest) = e.strip_prefix("export default ") else {
                return true;
            };
            defaults += 1;
            if defaults == 1 {
                return true;
            }
            let declares = ["function", "async function", "class "]
                .iter()
                .any(|kw| rest.starts_with(kw));
            if declares {
                *e = rest.to_string();
            }
            declares
        });

        // `function name(){…}` + `export const name = …` → `export function name`
        dedupe_function_export_collisions(&mut body_stmts, &mut exports);
        // An import binding and a top-level declaration cannot share a name
        // either; rewrite longhand re-exports to `export … from` clauses and
        // demote the remaining collisions to side-effect imports.
        resolve_import_declaration_collisions(&mut imports, &body_stmts, &mut exports);
        assign_classes_over_a_value(&mut body_stmts);
        demote_alias_lines_shadowed_by_declarations(&mut body_stmts);
        raise_alias_lines_over_their_reads(&mut body_stmts);

        // `const X = ...` in the body plus `export const X = ...` binds X twice at
        // module level, which a parser rejects and the whole module is lost. The
        // exported value is a different expression from the local, so the local
        // cannot simply be promoted: the export takes a private binding and is
        // published under the name it always had.
        declare_written_exports(&imports, &mut body_stmts, &exports);
        dedupe_const_export_collisions(&imports, &mut body_stmts, &mut exports);
        dedupe_exported_function_collisions(&imports, &mut body_stmts, &mut exports);

        // A hoisted `let X;` in front of a `class X` or `function X` redeclares it,
        // which a parser rejects and takes the whole module down with it. The hoist
        // is inserted per function, before the class reconstruction has turned the
        // assignment into a declaration, so only the assembled module can see the
        // pair.
        drop_hoists_shadowed_by_declarations(&mut body_stmts);

        // A module that still calls `require` needs it bound. Metro keeps some
        // dependencies lazy, most visibly in the React Native index where every
        // export is a getter closing over `require(...)`, and turning those into
        // static imports would load eagerly and change what the module does. The
        // call is therefore kept as written, and the binding it needs is declared
        // here: Metro publishes its loader on the global as `__r`.
        // The binding and the call may sit in different lists (a `const
        // require = ...` in the body, the calls in the export lines), so both
        // are read as one module before deciding.
        let module_lines: Vec<String> = body_stmts.iter().chain(exports.iter()).cloned().collect();
        if body_calls_require(&module_lines) {
            extra_consts.insert(0, "const require = globalThis.__r;".to_string());
        }

        // Names the module writes without ever binding. Hermes shares one
        // environment slot between a function and the closures inside it, and the
        // pass that inserts declarations runs per function, so a slot owned by a
        // function that renders as an inline body is written by everyone and
        // declared by nobody. A module is always strict, so those writes throw
        // instead of quietly making a global. The module is the only scope that
        // sees every rendered body, so the binding is declared here.
        let mut dangling = undeclared_assignments(&imports, &body_stmts, &exports);
        let written = dangling.clone();
        // So is every slot the module owns: closures read and write it by name,
        // and a function elsewhere in the module declaring the same name for
        // itself hides it from the scan above, which takes a binding anywhere
        // in the text as one for the whole module (React's current fiber,
        // `_null2`, unbound in every hook once one helper had a `_null2`).
        // What Metro passes the module counts too, read by no closure: it is a
        // parameter of the factory, and the factory is not printed.
        let mut owned: Vec<String> = self.module_slot_names.iter().cloned().collect();
        owned.extend(["importDefault", "importAll"].map(String::from));
        if self.dependency_list.is_some() {
            owned.push("dependencyMap".to_string());
        }
        {
            // The import aliases (`const X = X2;`) sit in `extra_consts`.
            let top_lines: Vec<String> = body_stmts.iter().chain(&extra_consts).cloned().collect();
            let top = top_level_bound_names(&imports, &top_lines, &exports);
            for name in &owned {
                let name = crate::util::sanitize_identifier(name);
                // Only a name the module still uses: a slot whose statements
                // were folded away (a re-export's copy of the module) binds
                // nothing.
                let used = super::esm_imports::contains_whole_word_in(&body_stmts, &name)
                    || super::esm_imports::contains_whole_word_in(&exports, &name);
                if used
                    && !top.contains(name.as_str())
                    && crate::util::is_valid_identifier(&name)
                    && !crate::ir::expr::display::is_builtin_global(&name)
                {
                    dangling.push(name);
                }
            }
            dangling.sort();
            dangling.dedup();
        }
        // What the module gets from Metro and still reads has a value: the loaders
        // are on the global as `require` is, and the dependencies are known.
        let mut from_metro = Vec::new();
        dangling.retain(|name| {
            let value = match name.as_str() {
                _ if written.contains(name) => None,
                "importDefault" | "importAll" => Some(format!("globalThis.__r.{name}")),
                "dependencyMap" => self.dependency_list.clone(),
                _ => None,
            };
            from_metro.extend(value.as_ref().map(|v| format!("const {name} = {v};")));
            value.is_none()
        });
        extra_consts.splice(0..0, from_metro);
        if !dangling.is_empty() {
            extra_consts.push(format!("let {};", dangling.join(", ")));
        }

        super::pattern_decls::declare_module_patterns(&mut body_stmts, &exports);
        placed.put(&mut body_stmts, &mut exports);

        // Build output
        let mut output = String::new();

        // Module header
        if let Some(name) = module_name {
            output.push_str(&format!("// Module {module_id} ({name})\n"));
        } else {
            output.push_str(&format!("// Module {module_id}\n"));
        }

        // Imports
        if !imports.is_empty() {
            for imp in &imports {
                output.push_str(imp);
                output.push('\n');
            }
            if extra_consts.is_empty() {
                output.push('\n');
            }
        }
        if !extra_consts.is_empty() {
            if !imports.is_empty() {
                output.push('\n');
            }
            for c in &extra_consts {
                output.push_str(c);
                output.push('\n');
            }
            output.push('\n');
        }

        // Body (skip leading/trailing empty lines)
        let body_text: String = body_stmts.concat();
        let trimmed = body_text.trim();
        if !trimmed.is_empty() {
            output.push_str(trimmed);
            output.push('\n');
        }

        // Exports
        if !exports.is_empty() {
            output.push('\n');
            for exp in &exports {
                output.push_str(exp);
                output.push('\n');
            }
        }

        output
    }
}

/// When body already has `function name(…)` and exports have `export const name =`
/// that same function, promote the declaration to `export function name` and drop
/// the export const. A different value under the name is not the function:
/// mdast's `exports.exit = { codeText, … }` beside a local `function exit` was
/// dropped whole, and so was any export a nested function shared its name with.
/// Those keep their value (`dedupe_const_export_collisions` names it apart).
fn dedupe_function_export_collisions(body_stmts: &mut [String], exports: &mut Vec<String>) {
    use std::collections::{HashMap, HashSet};

    let squeeze = |s: &str| -> String { s.split_whitespace().collect::<Vec<_>>().join(" ") };
    let mut functions: HashMap<String, String> = HashMap::new();
    for body in body_stmts.iter() {
        let rest = body
            .strip_prefix("async function")
            .or_else(|| body.strip_prefix("function"));
        let Some(rest) = rest else { continue };
        let rest = rest.trim_start_matches('*').trim_start();
        if let Some(name) = rest.split(|c: char| c == '(' || c.is_whitespace()).next() {
            if crate::util::is_valid_identifier(name) {
                functions.insert(name.to_string(), squeeze(body));
            }
        }
    }
    if functions.is_empty() {
        return;
    }

    let mut promote: HashSet<String> = HashSet::new();
    exports.retain(|exp| {
        let Some((name, value)) = exp
            .strip_prefix("export const ")
            .and_then(|rest| rest.split_once(" = "))
        else {
            return true;
        };
        let name = name.trim();
        let value = squeeze(value.trim_end().trim_end_matches(';'));
        let same = functions
            .get(name)
            .is_some_and(|f| value == name || value == f.trim_end_matches(';'));
        if same {
            promote.insert(name.to_string());
        }
        !same
    });
    if promote.is_empty() {
        return;
    }

    // Only a declaration at the top level of the module is the exported
    // one; the same name declared inside a nested body must stay as it is,
    // `export` is not allowed there.
    for body in body_stmts.iter_mut() {
        let mut lines: Vec<String> = body.lines().map(str::to_string).collect();
        let mut changed = false;
        for line in lines.iter_mut() {
            if line.starts_with("export ") || line.starts_with(char::is_whitespace) {
                continue;
            }
            for name in &promote {
                let heads = [
                    format!("async function* {name}("),
                    format!("async function {name}("),
                    format!("function* {name}("),
                    format!("function {name}("),
                ];
                if heads.iter().any(|h| line.starts_with(h.as_str())) {
                    line.insert_str(0, "export ");
                    changed = true;
                    break;
                }
            }
        }
        if changed {
            let mut rebuilt = lines.join("\n");
            if body.ends_with('\n') {
                rebuilt.push('\n');
            }
            *body = rebuilt;
        }
    }
}

fn parse_import_line(line: &str) -> (Option<&str>, Option<&str>) {
    let module = line
        .rfind("from \"")
        .map(|i| i + "from \"".len())
        .or_else(|| line.starts_with("import \"").then_some("import \"".len()))
        .and_then(|start| {
            let rest = &line[start..];
            rest.find('"').map(|end| &rest[..end])
        });

    let Some(rest) = line.strip_prefix("import ") else {
        return (None, module);
    };
    // `import { x } from …`, `import { x as y } from …`, `import * as y from …`
    let binding = if let Some(inner) = rest.strip_prefix('{') {
        inner
            .split_once('}')
            .map(|(names, _)| names)
            .and_then(|names| names.rsplit(" as ").next())
            .map(str::trim)
    } else if let Some(after) = rest.strip_prefix("* as ") {
        after.split_whitespace().next()
    } else {
        rest.split_whitespace().next().filter(|b| *b != "from")
    };

    (
        binding.filter(|b| !b.is_empty() && crate::util::is_valid_identifier(b)),
        module,
    )
}

/// Make import bindings unique, which the module needs in order to parse.
///
/// Two distinct IR variables can carry the same name (upstream naming assigns
/// one name to both), and the same require can be classified twice, so the
/// naive emission produces `import x from "a"; import x from "b";`. An exact
/// repeat is dropped. A real conflict keeps one binding — preferring the import
/// whose module the name came from — and demotes the rest to side-effect
/// imports, which keeps the dependency visible without asserting a binding the
/// body cannot honour.
fn dedupe_import_bindings(imports: &mut Vec<String>) {
    use std::collections::{HashMap, HashSet};

    let mut seen_lines: HashSet<&str> = HashSet::new();
    let mut exact_dupes: Vec<usize> = Vec::new();
    for (i, line) in imports.iter().enumerate() {
        if !seen_lines.insert(line.as_str()) {
            exact_dupes.push(i);
        }
    }
    for i in exact_dupes.into_iter().rev() {
        imports.remove(i);
    }

    // binding → indices of the import lines that introduce it
    let mut by_binding: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, line) in imports.iter().enumerate() {
        if let (Some(binding), _) = parse_import_line(line) {
            by_binding.entry(binding.to_string()).or_default().push(i);
        }
    }

    let mut demote: Vec<(usize, String)> = Vec::new();
    for (binding, indices) in by_binding {
        if indices.len() < 2 {
            continue;
        }
        // The binding belongs to the import it was named after, when there is
        // one (`import infoLog from "infoLog"`), else to the first.
        let keeper = indices
            .iter()
            .copied()
            .find(|&i| {
                parse_import_line(&imports[i])
                    .1
                    .is_some_and(|m| sanitize_import_name(m) == binding)
            })
            .unwrap_or(indices[0]);
        for i in indices {
            if i == keeper {
                continue;
            }
            if let Some(module) = parse_import_line(&imports[i]).1 {
                demote.push((i, format!("import \"{module}\";")));
            }
        }
    }

    for (i, line) in demote {
        imports[i] = line;
    }

    // Demotion can turn two different lines into the same side-effect import.
    let mut seen = HashSet::new();
    imports.retain(|line| seen.insert(line.clone()));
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
    crate::util::is_valid_identifier(name).then_some(name)
}

/// `export { prop as name } from "module";`, spelled the short way when the
/// exported name already matches the property.
// The binding a local interop helper's definition assigns.
fn interop_helper_name(stmt: &Statement) -> Option<String> {
    let (name, value) = match stmt {
        Statement::Let { name, value, .. } => (name, value),
        Statement::Assign {
            target: crate::ir::AssignTarget::Binding(crate::ir::Binding::Variable(name)),
            value,
        } => (name, value),
        _ => return None,
    };
    Codegen::is_interop_wrapper_def(value).then(|| name.name.clone())
}

fn format_reexport(prop: &str, name: &str, module: &str) -> String {
    if prop == name {
        format!("export {{ {name} }} from \"{module}\";")
    } else {
        format!("export {{ {prop} as {name} }} from \"{module}\";")
    }
}

/// Resolve a name shared by an import binding and a declaration, which is as
/// unparseable as two identical import bindings.
///
/// Most of these are re-exports the classifier spelled out longhand — a barrel
/// binds a dependency under the dependency's own name and then re-exports it:
/// `import DrawerActions from "DrawerActions"; export const DrawerActions =
/// DrawerActions.default;`. Rewriting that to a real `export … from` clause
/// removes the local declaration, so the collision goes with it, and the line
/// says what it means. Where the initializer cannot be expressed as a re-export
/// the declaration keeps the name and the import is demoted to a side-effect
/// import, the same policy `dedupe_import_bindings` uses. Not one the module
/// still reads: that read would find the export below it, not set yet. The
/// import keeps the name and `dedupe_const_export_collisions` moves the export.
fn resolve_import_declaration_collisions(
    imports: &mut [String],
    body_stmts: &[String],
    exports: &mut [String],
) {
    use std::collections::HashMap;

    // binding → (index in `imports`, module it comes from)
    let mut bindings: HashMap<String, (usize, String)> = HashMap::new();
    for (i, line) in imports.iter().enumerate() {
        if let (Some(binding), Some(module)) = parse_import_line(line) {
            bindings.insert(binding.to_string(), (i, module.to_string()));
        }
    }
    if bindings.is_empty() {
        return;
    }

    let mut demote: Vec<usize> = Vec::new();

    let read_by_an_export: Vec<bool> = exports
        .iter()
        .map(|exp| {
            declared_name(exp).is_some_and(|name| {
                exports.iter().any(|other| {
                    let value = other.split_once(" = ").map(|(_, value)| value);
                    value.is_some_and(|v| super::replace_whole_word(v, name, "\0") != v)
                })
            })
        })
        .collect();
    for (exp, read_by_an_export) in exports.iter_mut().zip(read_by_an_export) {
        let Some(name) = declared_name(exp) else {
            continue;
        };
        let Some(&(import_idx, _)) = bindings.get(name) else {
            continue;
        };

        // `export const name = <initializer>;`
        let initializer = exp
            .strip_prefix("export const ")
            .and_then(|rest| rest.split_once(" = "))
            .filter(|(declared, _)| *declared == name)
            .map(|(_, init)| init.trim().trim_end_matches(';'));

        let rewritten = initializer.and_then(|init| {
            let (root, prop) = match init.split_once('.') {
                Some((root, prop)) => (root, prop),
                // `export const x = dep;` re-exports that module's default.
                None => (init, "default"),
            };
            if !crate::util::is_valid_identifier(root) || !crate::util::is_valid_identifier(prop) {
                return None;
            }
            match bindings.get(root) {
                Some((_, module)) => Some(format_reexport(prop, name, module)),
                // A local value can still be exported without redeclaring it,
                // but only when the whole initializer is that one name.
                None if init == root => Some(format!("export {{ {root} as {name} }};")),
                None => None,
            }
        });

        match rewritten {
            Some(line) => *exp = line,
            None if exp.starts_with("export const ")
                && (read_by_an_export
                    || super::esm_imports::contains_whole_word_in(body_stmts, name)) => {}
            None => demote.push(import_idx),
        }
    }

    // Declarations in the body cannot be turned into re-exports at all.
    for body in body_stmts {
        for line in body.lines() {
            if let Some(name) = declared_name(line) {
                if let Some(&(import_idx, _)) = bindings.get(name) {
                    demote.push(import_idx);
                }
            }
        }
    }

    for i in demote {
        if let Some(module) = parse_import_line(&imports[i]).1 {
            imports[i] = format!("import \"{module}\";");
        }
    }
}

impl Codegen {
    // Map each generic import binding (`closure_3 = require(id)`) to its module's
    // name so it renders as `import <module> from "<module>"`. Multiple captures of
    // the same module map to the same name (they hold the same value, so merging is
    // correct). A target that collides with an unrelated existing binding, or a
    // module whose inferred name is generic, is skipped.
    fn import_binding_renames(
        &self,
        statements: &[Statement],
    ) -> std::collections::BTreeMap<String, String> {
        use crate::ir::{AssignTarget, Expression, Value, Visitor};
        use std::collections::{BTreeMap, HashSet};

        // Every variable name referenced in the body (collision guard).
        let mut body_vars: HashSet<String> = HashSet::new();
        struct V<'a>(&'a mut HashSet<String>);
        impl<'a> Visitor<'a> for V<'_> {
            fn visit_expression(&mut self, e: &'a Expression) {
                if let Expression::Value(Value::Binding(crate::ir::Binding::Variable(n))) = e {
                    self.0.insert(n.name.clone());
                }
                self.walk_expression(e);
            }
            // A class the module declares binds its name as firmly as a
            // variable does; an import must not take it.
            fn visit_binding_def(&mut self, name: &'a str) {
                self.0.insert(name.to_string());
            }
        }
        {
            let mut v = V(&mut body_vars);
            for s in statements {
                v.visit_statement(s);
            }
        }

        let mut renames: BTreeMap<String, String> = BTreeMap::new();
        // One binding per distinct module id, so two captures of the SAME module
        // merge but two DIFFERENT modules that inferred the same name never collapse.
        let mut id_to_binding: std::collections::HashMap<i64, String> =
            std::collections::HashMap::new();
        let mut used_targets: HashSet<String> = HashSet::new();

        for stmt in statements {
            let (name, value) = match stmt {
                Statement::Let { name, value, .. } => (name, value),
                Statement::Assign {
                    target: AssignTarget::Binding(crate::ir::Binding::Variable(name)),
                    value,
                } => (name, value),
                _ => continue,
            };
            if !is_generic_import_binding(name) {
                continue;
            }
            // Resolve (module name, absolute id) from `require(id)` or
            // `wrapper(require(id))`.
            let resolved = self.resolve_require_module_id(value).or_else(|| {
                if let Expression::Call { arguments, .. } = value {
                    Self::effective_args(arguments)
                        .iter()
                        .find_map(|a| self.resolve_require_module_id(a))
                } else {
                    None
                }
            });
            let Some((mod_name, id)) = resolved else {
                continue;
            };
            let base = super::sanitize_import_name(&mod_name);
            if !crate::util::is_valid_identifier(&base) || is_bad_module_binding(&base) {
                continue;
            }

            let target = if let Some(existing) = id_to_binding.get(&id) {
                existing.clone()
            } else {
                // Uniquify against other assigned bindings and any unrelated body
                // variable of the same name (sources are `closure_N`, never a module
                // name, so a base colliding with body_vars is a genuine other var).
                let mut cand = base.clone();
                let mut i = 2u32;
                while used_targets.contains(&cand) || body_vars.contains(&cand) {
                    cand = format!("{base}{i}");
                    i += 1;
                }
                used_targets.insert(cand.clone());
                id_to_binding.insert(id, cand.clone());
                cand
            };
            renames.insert(name.name.clone(), target);
        }
        renames
    }
}

// A binding whose name is a decompiler placeholder that should take its module's
// name when it is an import.
fn is_generic_import_binding(name: &str) -> bool {
    if crate::ir::placeholder::has_prefix(name) {
        return true;
    }
    let result_stem = name.trim_end_matches(|c: char| c.is_ascii_digit());
    if result_stem.ends_with("Result") {
        return true;
    }
    let digit_suffix = |prefix: &str| {
        name.strip_prefix(prefix)
            .is_some_and(|rest| rest.is_empty() || rest.chars().all(|c| c.is_ascii_digit()))
    };
    digit_suffix("tmp")
        || (name.starts_with('r')
            && name.len() > 1
            && name[1..].chars().all(|c| c.is_ascii_digit()))
        || digit_suffix("obj")
        || digit_suffix("arr")
}

// Module names too generic to become a binding (would not read better than the
// placeholder).
fn is_bad_module_binding(name: &str) -> bool {
    crate::analysis::metro::is_generic_module_specifier(name)
        || matches!(name, "module" | "exports" | "default" | "require")
}

// Whether the rendered lines call `require` without binding it first. A property
// access (`x.require(...)`) or a longer identifier ending in `require` is not a
// call to the module loader.
fn body_calls_require(lines: &[String]) -> bool {
    let mut calls = false;
    for line in lines {
        for (idx, _) in line.match_indices("require") {
            let before = line[..idx].chars().next_back();
            if matches!(before, Some(c) if c == '.' || c == '_' || c.is_alphanumeric()) {
                continue;
            }
            let after = line[idx + "require".len()..].trim_start();
            if after.starts_with('(') {
                calls = true;
            }
            // `const require = ...`, `let require = ...`, `require = ...` or a
            // parameter list entry all bind the name, so nothing is dangling.
            if after.starts_with('=') && !after.starts_with("==") {
                return false;
            }
        }
    }
    calls
}

// Each name the module's top level writes with a value of its own, and the last
// statement that does: `exports.Realm = Realm; …; exports.Realm = ns`.
fn last_export_writes(
    statements: &[Statement],
) -> std::collections::HashMap<String, (usize, &crate::ir::Expression)> {
    use crate::ir::{Constant, Expression, Value};
    let mut last = std::collections::HashMap::new();
    for (i, s) in statements.iter().enumerate() {
        if let Some((name, value)) = export_write(s) {
            if !matches!(
                value,
                Expression::Value(Value::Constant(Constant::Undefined))
            ) {
                last.insert(name, (i, value));
            }
        }
    }
    last
}

// `exports.X = value`, but for the names that stand for the whole module.
pub(super) fn export_write(s: &Statement) -> Option<(String, &crate::ir::Expression)> {
    let Statement::Assign {
        target: crate::ir::AssignTarget::Member { object, property },
        value,
    } = s
    else {
        return None;
    };
    let name = property.to_string();
    (super::is_exports_like(&object.to_string())
        && !matches!(name.as_str(), "default" | "__esModule" | "exports"))
    .then_some((name, value))
}

// The names of the module's top-level `exports.X = undefined`, in order. Those before
// `module.exports = value` are on an object the module does not give.
fn undefined_exports(statements: &[Statement]) -> Vec<String> {
    use crate::ir::{AssignTarget, Constant, Expression, Value};
    let mut names = Vec::new();
    for s in statements {
        if let Statement::Assign {
            target: AssignTarget::Member { object, property },
            ..
        } = s
        {
            if super::is_module_like(&object.to_string()) && *property == "exports" {
                names.clear();
            }
        }
        if let Statement::Assign {
            target: AssignTarget::Member { object, property },
            value: Expression::Value(Value::Constant(Constant::Undefined)),
        } = s
        {
            let name = property.to_string();
            if super::is_exports_like(&object.to_string())
                && crate::util::is_valid_identifier(&name)
                && !matches!(name.as_str(), "__esModule" | "exports")
                && !names.contains(&name)
            {
                names.push(name);
            }
        }
    }
    names
}

// The names an export line gives: `export const a`, `export function a`, `export { b as a }`.
pub(super) fn exported_names(line: &str) -> impl Iterator<Item = &str> {
    let rest = line.strip_prefix("export ").unwrap_or("");
    let list = rest.strip_prefix('{').and_then(|r| r.split_once('}'));
    let (clause, one) = match list {
        Some((clause, _)) => (clause, ""),
        None => ("", rest),
    };
    let end = |c: char| !(c.is_alphanumeric() || c == '_' || c == '$');
    let mut words = one.split(end).filter(|w| !w.is_empty()).peekable();
    // `async` is a word like any other but in front of `function`.
    let mut declared = words.next();
    if declared == Some("async") && words.peek() == Some(&"function") {
        declared = words.next();
    }
    if matches!(
        declared,
        Some("function" | "class" | "const" | "let" | "var")
    ) {
        declared = words.next();
    }
    (clause.split(','))
        .filter_map(|c| c.rsplit(" as ").next().map(str::trim))
        .chain(declared)
        .filter(|n| !n.is_empty())
}

#[cfg(test)]
mod tests {
    use super::{
        declared_name, dedupe_import_bindings, parse_import_line,
        resolve_import_declaration_collisions,
    };

    #[test]
    fn parses_every_emitted_import_form() {
        let cases = [
            ("import foo from \"mod\";", (Some("foo"), Some("mod"))),
            ("import { foo } from \"mod\";", (Some("foo"), Some("mod"))),
            (
                "import { bar as foo } from \"mod\";",
                (Some("foo"), Some("mod")),
            ),
            (
                "import { default as foo } from \"mod\";",
                (Some("foo"), Some("mod")),
            ),
            ("import * as foo from \"mod\";", (Some("foo"), Some("mod"))),
            ("import \"mod\";", (None, Some("mod"))),
        ];
        for (line, want) in cases {
            assert_eq!(parse_import_line(line), want, "parsing {line}");
        }
    }

    #[test]
    fn identical_imports_collapse() {
        let mut imports = vec![
            "import polyfillGlobal from \"polyfillGlobal\";".to_string(),
            "import polyfillGlobal from \"polyfillGlobal\";".to_string(),
        ];
        dedupe_import_bindings(&mut imports);
        assert_eq!(imports, ["import polyfillGlobal from \"polyfillGlobal\";"]);
    }

    #[test]
    fn conflicting_binding_is_demoted_to_a_side_effect_import() {
        // Two IR variables named `toPropertyKey`, importing different modules.
        let mut imports = vec![
            "import toPropertyKey from \"toPropertyKey\";".to_string(),
            "import toPropertyKey from \"infoLog\";".to_string(),
        ];
        dedupe_import_bindings(&mut imports);
        assert_eq!(
            imports,
            [
                "import toPropertyKey from \"toPropertyKey\";",
                "import \"infoLog\";",
            ]
        );
    }

    #[test]
    fn the_module_the_name_came_from_keeps_the_binding() {
        // The conflicting import comes first here, so order must not decide it.
        let mut imports = vec![
            "import toPropertyKey from \"module_503\";".to_string(),
            "import toPropertyKey from \"toPropertyKey\";".to_string(),
        ];
        dedupe_import_bindings(&mut imports);
        assert_eq!(
            imports,
            [
                "import \"module_503\";",
                "import toPropertyKey from \"toPropertyKey\";",
            ]
        );
    }

    #[test]
    fn distinct_bindings_are_left_alone() {
        let imports = vec![
            "import a from \"one\";".to_string(),
            "import { x as b } from \"two\";".to_string(),
            "import \"three\";".to_string(),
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

    // A barrel binds a dependency under its own name and re-exports it, which
    // the classifier spells out longhand as a colliding `export const`.
    #[test]
    fn longhand_reexport_becomes_a_real_reexport() {
        let mut imports = vec!["import DrawerActions from \"DrawerActions\";".to_string()];
        let mut exports = vec!["export const DrawerActions = DrawerActions.default;".to_string()];
        resolve_import_declaration_collisions(&mut imports, &[], &mut exports);
        assert_eq!(
            exports,
            ["export { default as DrawerActions } from \"DrawerActions\";"]
        );
        // The import stays: the body may still use the binding.
        assert_eq!(imports, ["import DrawerActions from \"DrawerActions\";"]);
    }

    #[test]
    fn reexport_keeps_the_property_name() {
        let mut imports = vec!["import StackActions from \"StackActions\";".to_string()];
        let mut exports =
            vec!["export const StackActions = StackActions.StackActions;".to_string()];
        resolve_import_declaration_collisions(&mut imports, &[], &mut exports);
        assert_eq!(exports, ["export { StackActions } from \"StackActions\";"]);
    }

    #[test]
    fn initializer_may_come_from_a_different_import() {
        let mut imports = vec![
            "import checksum from \"checksum\";".to_string(),
            "import EAN2 from \"EAN2\";".to_string(),
        ];
        let mut exports = vec!["export const EAN2 = checksum.default;".to_string()];
        resolve_import_declaration_collisions(&mut imports, &[], &mut exports);
        assert_eq!(exports, ["export { default as EAN2 } from \"checksum\";"]);
    }

    #[test]
    fn a_local_value_is_exported_without_redeclaring_it() {
        let mut imports = vec!["import Constants from \"Constants\";".to_string()];
        let mut exports = vec!["export const Constants = obj;".to_string()];
        resolve_import_declaration_collisions(&mut imports, &[], &mut exports);
        assert_eq!(exports, ["export { obj as Constants };"]);
    }

    #[test]
    fn an_inexpressible_initializer_demotes_the_import() {
        let mut imports = vec!["import Button from \"Facebook\";".to_string()];
        let mut exports = vec!["export const Button = require(3003).ShareAsset;".to_string()];
        resolve_import_declaration_collisions(&mut imports, &[], &mut exports);
        // The declaration keeps the name, the dependency stays visible.
        assert_eq!(exports, ["export const Button = require(3003).ShareAsset;"]);
        assert_eq!(imports, ["import \"Facebook\";"]);
    }

    #[test]
    fn a_class_over_a_value_is_assigned() {
        let mut body = vec![
            "const D = obj;\n".to_string(),
            "class D {\n  m() {\n  }\n}\n".to_string(),
            "class E {\n}\n".to_string(),
        ];
        super::assign_classes_over_a_value(&mut body);
        assert_eq!(body[0], "let D = obj;\n");
        assert_eq!(body[1], "D = class D {\n  m() {\n  }\n};\n");
        assert_eq!(body[2], "class E {\n}\n");

        let mut body = vec![
            "let D;\n".to_string(),
            "D = obj;\n".to_string(),
            "class D {\n}\n".to_string(),
        ];
        super::assign_classes_over_a_value(&mut body);
        assert_eq!(body, ["let D;\n", "D = obj;\n", "D = class D {\n};\n"]);
    }

    #[test]
    fn an_import_alias_stands_above_its_first_read() {
        let lines = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let mut body = lines(&[
            "function f() {\n  return rn;\n}\n",
            "let a = 1;\n",
            "const b = rn.x;\n",
            "let rn = rn_mod;\n",
        ]);
        super::raise_alias_lines_over_their_reads(&mut body);
        assert_eq!(
            body[2..],
            lines(&["let rn = rn_mod;\n", "const b = rn.x;\n"])
        );
        // The name has a `let` of its own, and the module loads it again below.
        let mut body = lines(&[
            "let a;\nlet Icon;\n",
            "const s = Icon.size;\n",
            "Icon = Icon_mod;\n",
            "const t = Icon.get(s);\n",
        ]);
        super::raise_alias_lines_over_their_reads(&mut body);
        assert_eq!(body[0], "let a;\nlet Icon = Icon_mod;\n");
        assert_eq!(body[2], "Icon = Icon_mod;\n");
    }

    // Expo's `if (!Circle || !Circle.__esModule) ...; exports.Circle = ...`: the
    // import went, and the test above the export read the export.
    #[test]
    fn an_import_the_module_reads_keeps_its_name() {
        let before = vec!["import Circle from \"Circle\";".to_string()];
        let mut imports = before.clone();
        let mut body = vec!["const Circle2 = Circle.__esModule ? Circle : {};\n".to_string()];
        let mut exports = vec!["export const Circle = Circle2.default;".to_string()];
        resolve_import_declaration_collisions(&mut imports, &body, &mut exports);
        super::dedupe_const_export_collisions(&imports, &mut body, &mut exports);
        assert_eq!(imports, before);
        assert_eq!(body[1], "const Circle_export = Circle2.default;\n");
        assert_eq!(exports, ["export { Circle_export as Circle };"]);
    }

    #[test]
    fn an_export_of_a_global_does_not_hide_it() {
        let mut body = Vec::new();
        let mut exports = vec!["export const NaN = NaN;".to_string()];
        super::dedupe_const_export_collisions(&[], &mut body, &mut exports);
        assert_eq!(body, ["const NaN_export = NaN;\n"]);
        assert_eq!(exports, ["export { NaN_export as NaN };"]);
    }

    #[test]
    fn a_body_declaration_takes_the_name_from_the_import() {
        let mut imports = vec!["import getIteratorFn from \"getIteratorFn\";".to_string()];
        let body = vec!["function getIteratorFn(iterable) {
  return null;
}
"
        .to_string()];
        let mut exports: Vec<String> = vec![];
        resolve_import_declaration_collisions(&mut imports, &body, &mut exports);
        assert_eq!(imports, ["import \"getIteratorFn\";"]);
    }

    #[test]
    fn non_colliding_declarations_are_left_alone() {
        let mut imports = vec!["import dep from \"dep\";".to_string()];
        let body = vec!["function helper() {}
"
        .to_string()];
        let mut exports = vec!["export const value = dep.default;".to_string()];
        let (i0, e0) = (imports.clone(), exports.clone());
        resolve_import_declaration_collisions(&mut imports, &body, &mut exports);
        assert_eq!((imports, exports), (i0, e0));
    }
}

// How many reads and assignment targets of the variable `name` the statements
// make (a declaration's own name is not counted).
fn bound_name(stmt: &Statement) -> Option<&str> {
    match stmt {
        Statement::Let { name, .. }
        | Statement::Assign {
            target: crate::ir::AssignTarget::Binding(crate::ir::Binding::Variable(name)),
            ..
        } => Some(name.as_str()),
        _ => None,
    }
}

fn mentions(statements: &[Statement], name: &str) -> usize {
    use crate::ir::Visitor;
    struct C<'n>(&'n str, usize);
    impl<'a> Visitor<'a> for C<'_> {
        fn visit_expression(&mut self, e: &'a crate::ir::Expression) {
            if let crate::ir::Expression::Value(crate::ir::Value::Binding(
                crate::ir::Binding::Variable(v),
            )) = e
            {
                if v.name == self.0 {
                    self.1 += 1;
                }
            }
            self.walk_expression(e);
        }
        fn visit_assign_target(&mut self, t: &'a crate::ir::AssignTarget) {
            if let crate::ir::AssignTarget::Binding(crate::ir::Binding::Variable(v)) = t {
                if v.name == self.0 {
                    self.1 += 1;
                }
            }
            self.walk_assign_target(t);
        }
    }
    let mut c = C(name, 0);
    for s in statements {
        c.visit_statement(s);
    }
    c.1
}

// Every name the rendered module assigns to without binding it anywhere.
//
// Deliberately one sided: a name is reported only when no binding form for it
// appears anywhere in the module, so a missed binding form costs a redundant
// declaration rather than a wrong one. Builtin globals are never reported, since
// writing to one is the module's own business.
fn undeclared_assignments(imports: &[String], body: &[String], exports: &[String]) -> Vec<String> {
    use std::collections::HashSet;
    use std::sync::OnceLock;
    static PATS: OnceLock<(Vec<regex::Regex>, regex::Regex, regex::Regex)> = OnceLock::new();
    let (binders, assign, method) = PATS.get_or_init(|| {
        let binders = [
            // let / const / var, including a comma list and a destructuring head
            r"\b(?:let|const|var)\s+([A-Za-z_$][\w$]*(?:\s*,\s*[A-Za-z_$][\w$]*)*)",
            r"\b(?:let|const|var)\s*[\[{]([^\]}]*)[\]}]",
            // function name and parameter list, arrow parameters, catch binding
            r"\bfunction\s*\*?\s*([A-Za-z_$][\w$]*)?\s*\(([^)]*)\)",
            r"\(([^)]*)\)\s*=>",
            r"(?:^|[^.\w$])([A-Za-z_$][\w$]*)\s*=>",
            r"\bcatch\s*\(\s*([A-Za-z_$][\w$]*)",
            r"\bclass\s+([A-Za-z_$][\w$]*)",
            // import default and named list
            r"^\s*import\s+(?:\{([^}]*)\}|([A-Za-z_$][\w$]*))",
        ]
        .iter()
        .map(|p| regex::Regex::new(p).expect("static pattern"))
        .collect::<Vec<_>>();
        let assign = regex::Regex::new(
            r"^\s*([A-Za-z_$][\w$]*)\s*(?:=[^=>]|\+=|-=|\*=|/=|%=|&=|\^=|\|=|\+\+|--)",
        )
        .expect("static pattern");
        // A method shorthand head binds its parameters, but `if (x === 2) {` has
        // the very same shape, so the head word is checked against the statement
        // keywords before its parentheses are read as a parameter list.
        let method = regex::Regex::new(r"^\s*([A-Za-z_$][\w$]*)\s*\(([^)]*)\)\s*\{")
            .expect("static pattern");
        (binders, assign, method)
    });

    let mut bound: HashSet<&str> = HashSet::new();
    let mut assigned: Vec<&str> = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();

    // Each rendered statement can span many lines, and the anchored patterns match
    // the start of the haystack, so the scan has to see one real line at a time.
    for chunk in imports.iter().chain(body).chain(exports) {
        for line in chunk.lines() {
            for rx in binders {
                for caps in rx.captures_iter(line) {
                    for group in caps.iter().skip(1).flatten() {
                        for part in group.as_str().split([',', ' ', '\t']) {
                            let name = part.trim().trim_start_matches("...");
                            // `a as b` binds b, `a = 1` binds a
                            let name = name.rsplit(" as ").next().unwrap_or(name);
                            let name = name.split('=').next().unwrap_or(name).trim();
                            if !name.is_empty() {
                                bound.insert(name);
                            }
                        }
                    }
                }
            }
            if let Some(caps) = method.captures(line) {
                let head = caps.get(1).map(|m| m.as_str()).unwrap_or("");
                let is_keyword = matches!(
                    head,
                    "if" | "while"
                        | "for"
                        | "switch"
                        | "catch"
                        | "do"
                        | "else"
                        | "try"
                        | "return"
                        | "with"
                        | "function"
                        | "typeof"
                        | "in"
                        | "of"
                        | "new"
                );
                if !is_keyword {
                    if let Some(params) = caps.get(2) {
                        for part in params.as_str().split([',', ' ', '\t']) {
                            let name = part.trim().trim_start_matches("...");
                            let name = name.split('=').next().unwrap_or(name).trim();
                            if !name.is_empty() {
                                bound.insert(name);
                            }
                        }
                    }
                }
            }
            if let Some(caps) = assign.captures(line) {
                if let Some(m) = caps.get(1) {
                    if seen.insert(m.as_str()) {
                        assigned.push(m.as_str());
                    }
                }
            }
        }
    }

    let mut out: Vec<String> = assigned
        .into_iter()
        .filter(|n| {
            !bound.contains(n)
                && !crate::ir::expr::display::is_builtin_global(n)
                && crate::util::is_valid_identifier(n)
        })
        .map(str::to_string)
        .collect();
    out.sort();
    out.dedup();
    out
}

// The names the module's top level binds: an import, or a declaration that
// starts a line at column zero (`let a, b;`, `const x = …`, `function f`,
// `class C`, any of them exported).
pub(super) fn top_level_bound_names<'a>(
    imports: &'a [String],
    body: &'a [String],
    exports: &'a [String],
) -> std::collections::HashSet<&'a str> {
    use std::sync::OnceLock;
    static PATS: OnceLock<(regex::Regex, regex::Regex, regex::Regex)> = OnceLock::new();
    let (decl, list, import) = PATS.get_or_init(|| {
        (
            regex::Regex::new(
                r"^(?:export\s+)?(?:default\s+)?(?:async\s+)?(?:function\s*\*?|class)\s*([A-Za-z_$][\w$]*)",
            )
            .expect("static pattern"),
            regex::Regex::new(r"^(?:export\s+)?(?:let|const|var)\s+([^=;]*)").expect("static pattern"),
            regex::Regex::new(r"^\s*import\s+(?:\{([^}]*)\}|([A-Za-z_$][\w$]*)|\*\s+as\s+([A-Za-z_$][\w$]*))")
                .expect("static pattern"),
        )
    });
    let mut out = std::collections::HashSet::new();
    for chunk in imports.iter().chain(body).chain(exports) {
        for line in chunk.lines() {
            if let Some(c) = import.captures(line) {
                for g in c.iter().skip(1).flatten() {
                    for part in g.as_str().split(',') {
                        let name = part.rsplit(" as ").next().unwrap_or(part).trim();
                        if !name.is_empty() {
                            out.insert(name);
                        }
                    }
                }
                continue;
            }
            if line.starts_with(char::is_whitespace) {
                continue;
            }
            if let Some(c) = decl.captures(line) {
                if let Some(m) = c.get(1) {
                    out.insert(m.as_str());
                }
            }
            let pattern = super::pattern_decls::declared_names(line);
            if !pattern.is_empty() {
                out.extend(pattern);
                continue;
            }
            if let Some(c) = list.captures(line) {
                if let Some(m) = c.get(1) {
                    for part in m.as_str().split(',') {
                        let name = part.trim();
                        if !name.is_empty() && !name.starts_with(['{', '[']) {
                            out.insert(name);
                        }
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod const_export_tests {
    use super::{dedupe_const_export_collisions, dedupe_exported_function_collisions};

    fn v(items: &[&str]) -> Vec<String> {
        items.iter().map(|x| (*x).to_string()).collect()
    }

    #[test]
    fn an_exported_function_colliding_with_a_local_takes_a_private_name() {
        let mut body = v(&[
            "const createHash = native.createHash;\n",
            "export function createHash(a) {\n  return new Hash(a);\n}\n",
            "export default function reverse(x) {\n}\n",
            "let reverse = 1;\n",
        ]);
        let mut exports = Vec::new();
        dedupe_exported_function_collisions(&[], &mut body, &mut exports);
        assert_eq!(body[0], "const createHash = native.createHash;\n");
        assert_eq!(
            body[1],
            "function createHash_export(a) {\n  return new Hash(a);\n}\nexport { createHash_export as createHash };"
        );
        assert_eq!(body[2], "export default function reverse_export(x) {\n}\n");
    }

    #[test]
    fn an_export_colliding_with_a_local_takes_a_private_binding() {
        // `const X` plus `export const X` binds X twice at module level, and the
        // module stops parsing. The exported value reads the very local it
        // collides with, so promoting the local would change what is exported.
        let mut body = v(&["const StackToolbar = load();\n"]);
        let mut exports = v(&["export const StackToolbar = StackToolbar.default;"]);
        dedupe_const_export_collisions(&[], &mut body, &mut exports);
        assert_eq!(
            exports,
            v(&["export { StackToolbar_export as StackToolbar };"])
        );
        assert_eq!(
            body[1],
            "const StackToolbar_export = StackToolbar.default;\n"
        );
    }

    // An interop unwrap comes out as `import X from "X"` then
    // `export const X = X.X`, which binds X twice at module level and loses the
    // whole module. The import binds the name just as a local const does.
    #[test]
    fn an_export_colliding_with_an_import_takes_a_private_binding() {
        let imports = v(&["import BasicAlertDialog from \"BasicAlertDialog\";"]);
        let mut body = v(&[]);
        let mut exports =
            v(&["export const BasicAlertDialog = BasicAlertDialog.BasicAlertDialog;"]);
        dedupe_const_export_collisions(&imports, &mut body, &mut exports);
        assert_eq!(
            exports,
            v(&["export { BasicAlertDialog_export as BasicAlertDialog };"])
        );
        assert_eq!(
            body[0],
            "const BasicAlertDialog_export = BasicAlertDialog.BasicAlertDialog;\n"
        );
    }

    #[test]
    fn a_named_import_specifier_binds_its_local_name() {
        assert_eq!(
            super::import_bound_names("import a, { b, c as d } from \"m\";"),
            vec!["a".to_string(), "b".to_string(), "d".to_string()]
        );
        assert_eq!(
            super::import_bound_names("import * as ns from \"m\";"),
            vec!["ns".to_string()]
        );
        assert!(super::import_bound_names("const x = 1;").is_empty());
    }

    #[test]
    fn an_export_with_no_local_of_that_name_is_untouched() {
        let mut body = v(&["const other = 1;\n"]);
        let before = v(&["export const StackToolbar = load();"]);
        let mut exports = before.clone();
        dedupe_const_export_collisions(&[], &mut body, &mut exports);
        assert_eq!(exports, before);
        assert_eq!(body.len(), 1, "nothing should be appended");
    }

    #[test]
    fn a_taken_alias_is_skipped() {
        let mut body = v(&["const X = 1;\n", "const X_export = 2;\n"]);
        let mut exports = v(&["export const X = X.default;"]);
        dedupe_const_export_collisions(&[], &mut body, &mut exports);
        assert_eq!(exports, v(&["export { X_export2 as X };"]));
    }

    #[test]
    fn a_declaration_already_exported_is_not_counted_as_a_local() {
        // `export const X` in the body is the export itself, not a competing local.
        let mut body = v(&["export const X = 1;\n"]);
        let before = v(&["export const X = load();"]);
        let mut exports = before.clone();
        dedupe_const_export_collisions(&[], &mut body, &mut exports);
        assert_eq!(exports, before);
    }
}

#[cfg(test)]
mod hoist_tests {
    use super::drop_hoists_shadowed_by_declarations;

    fn run(v: &[&str]) -> Vec<String> {
        let mut b: Vec<String> = v.iter().map(|x| (*x).to_string()).collect();
        drop_hoists_shadowed_by_declarations(&mut b);
        b
    }

    #[test]
    fn a_hoist_in_front_of_a_class_is_dropped() {
        // `let DOMRect;` then `class DOMRect ...` binds the name twice, which a
        // parser rejects outright and the whole module stops parsing.
        let out = run(&[
            "let DOMRect;",
            "class DOMRect extends Base {
}",
        ]);
        assert_eq!(out[0], "");
        assert!(out[1].starts_with("class DOMRect"));
    }

    #[test]
    fn a_hoist_in_front_of_a_function_is_dropped() {
        for decl in [
            "function handler(a) {
}",
            "export function handler(a) {
}",
            "function* handler(a) {
}",
        ] {
            let out = run(&["let handler;", decl]);
            assert_eq!(out[0], "", "hoist should go for {decl}");
        }
    }

    #[test]
    fn a_hoist_with_no_matching_declaration_stays() {
        let out = run(&["let counter;", "counter = 1;"]);
        assert_eq!(out[0], "let counter;");
    }

    #[test]
    fn a_hoist_of_a_different_name_stays() {
        let out = run(&[
            "let other;",
            "class DOMRect extends Base {
}",
        ]);
        assert_eq!(out[0], "let other;");
    }

    #[test]
    fn an_initialised_declaration_is_never_touched() {
        // Only a bare hoist is redundant. `let x = 1;` carries a value.
        let out = run(&[
            "let DOMRect = 1;",
            "class DOMRect extends Base {
}",
        ]);
        assert_eq!(out[0], "let DOMRect = 1;");
    }

    #[test]
    fn a_nested_hoist_inside_a_body_is_removed_only_when_it_matches() {
        // The hoist can be one line of a larger rendered chunk.
        let out = run(&[
            "let DOMRect;
const p = DOMRect.prototype;",
            "class DOMRect {
}",
        ]);
        assert_eq!(out[0], "const p = DOMRect.prototype;");
    }
}

#[cfg(test)]
mod alias_tests {
    use super::alias_line_once;
    use std::collections::HashSet;

    #[test]
    fn the_first_load_declares_and_the_rest_assign() {
        // A module loading the same dependency twice asked for the same alias
        // twice, and two `let size = size_mod;` lines are a syntax error that
        // stops the whole module from parsing.
        let mut seen = HashSet::new();
        let line = "let size = size_mod;\n".to_string();
        assert_eq!(
            alias_line_once(line.clone(), &mut seen),
            "let size = size_mod;\n"
        );
        assert_eq!(
            alias_line_once(line.clone(), &mut seen),
            "size = size_mod;\n"
        );
        assert_eq!(alias_line_once(line, &mut seen), "size = size_mod;\n");
    }

    #[test]
    fn two_different_aliases_each_keep_their_declaration() {
        let mut seen = HashSet::new();
        assert_eq!(
            alias_line_once("let a = a_mod;\n".to_string(), &mut seen),
            "let a = a_mod;\n"
        );
        assert_eq!(
            alias_line_once("let b = b_mod;\n".to_string(), &mut seen),
            "let b = b_mod;\n"
        );
    }

    #[test]
    fn a_line_that_is_not_a_declaration_is_passed_through() {
        let mut seen = HashSet::new();
        let line = "size = size_mod;\n".to_string();
        assert_eq!(alias_line_once(line.clone(), &mut seen), line);
        assert_eq!(alias_line_once(line.clone(), &mut seen), line);
    }
}

#[cfg(test)]
mod undeclared_tests {
    use super::undeclared_assignments;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| (*x).to_string()).collect()
    }

    #[test]
    fn a_name_a_function_writes_is_not_the_export_of_that_name() {
        let mut body = vec!["function lazy() {\n  X = native.X;\n}\n".to_string()];
        let mut exports = vec!["export const X = wrap(lazy);".to_string()];
        super::declare_written_exports(&[], &mut body, &exports);
        super::dedupe_const_export_collisions(&[], &mut body, &mut exports);
        assert_eq!(body[0], "let X;\n");
        assert_eq!(body[2], "const X_export = wrap(lazy);\n");
        assert_eq!(exports, ["export { X_export as X };"]);
    }

    #[test]
    fn a_name_written_but_never_bound_is_reported() {
        let body = s(&["closure_0 = arg0;\nclosure_1 = arguments;"]);
        assert_eq!(
            undeclared_assignments(&[], &body, &[]),
            vec!["closure_0".to_string(), "closure_1".to_string()]
        );
    }

    #[test]
    fn every_binding_form_counts_as_bound() {
        for bound in [
            "let a;",
            "const a = 1;",
            "var a;",
            "function f(a) {}",
            "const g = (a) => a;",
            "const h = a => a;",
            "try {} catch (a) {}",
            "class a {}",
            "import a from \"m\";",
            "import { a } from \"m\";",
            "let x, a, y;",
        ] {
            let body = s(&[bound, "a = 1;"]);
            assert!(
                undeclared_assignments(&[], &body, &[]).is_empty(),
                "{bound} should bind `a`"
            );
        }
    }

    #[test]
    fn writing_to_a_builtin_global_is_the_modules_own_business() {
        let body = s(&["console = 1;", "Object = 2;"]);
        assert!(undeclared_assignments(&[], &body, &[]).is_empty());
    }

    #[test]
    fn a_write_nested_inside_a_rendered_statement_is_seen() {
        // A rendered statement spans many lines, so the scan has to look at each
        // one rather than only the start of the chunk.
        let body = s(&["function outer() {\n  deep = 1;\n}"]);
        assert_eq!(
            undeclared_assignments(&[], &body, &[]),
            vec!["deep".to_string()]
        );
    }

    #[test]
    fn a_statement_head_is_not_a_method_binding_its_parameters() {
        // `if (c3 === 2) {` has the shape of a method shorthand head, so its
        // condition was read as a parameter list and every name in it counted as
        // bound. That alone hid 7746 unbound writes on the reference bundle.
        for head in [
            "if (c3 === 2) {",
            "while (c3 < 2) {",
            "switch (c3) {",
            "for (c3 = 0; c3 < 2; c3++) {",
        ] {
            let body = s(&[head, "c3 = 3;"]);
            assert_eq!(
                undeclared_assignments(&[], &body, &[]),
                vec!["c3".to_string()],
                "{head} must not bind c3"
            );
        }
    }

    #[test]
    fn a_real_method_shorthand_still_binds_its_parameters() {
        let body = s(&["render(item) {\n  item = 1;\n}"]);
        assert!(undeclared_assignments(&[], &body, &[]).is_empty());
    }

    #[test]
    fn comparisons_and_arrows_are_not_assignments() {
        let body = s(&["if (a === 1) {}", "const f = a => a;", "b == 2;"]);
        assert!(undeclared_assignments(&[], &body, &[]).is_empty());
    }
}

// A name two modules are loaded into has an import of each, and what each load sets
// is its own module: `X_mod`, then `X_mod2`, never one name for both.
fn alias_of_its_own(imports: &[String], imp: String, line: String) -> (String, String) {
    let Some((alias, from)) = imp
        .strip_prefix("import ")
        .and_then(|rest| rest.split_once(" from "))
        .filter(|(alias, _)| alias.ends_with("_mod"))
    else {
        return (imp, line);
    };
    let of_another = |name: &str| {
        let head = format!("import {name} from ");
        imports
            .iter()
            .any(|i| i.strip_prefix(&head).is_some_and(|rest| rest != from))
    };
    let mut own = alias.to_string();
    let mut n = 2;
    while of_another(&own) {
        own = format!("{alias}{n}");
        n += 1;
    }
    if own == alias {
        return (imp, line);
    }
    let set = line.replace(&format!("= {alias};"), &format!("= {own};"));
    (format!("import {own} from {from}"), set)
}

// The local alias for a re-bound module load, declared once per module.
//
// A module can load the same dependency from several places, and every load
// asks for the same alias. Declaring it each time redeclares the binding, which
// a parser rejects outright, so the first occurrence declares and the rest
// assign to what it declared.
fn alias_line_once(line: String, declared: &mut std::collections::HashSet<String>) -> String {
    let name = line.split(" = ").next().unwrap_or(&line);
    if declared.insert(name.to_string()) {
        return line;
    }
    match line.strip_prefix("let ") {
        Some(rest) => rest.to_string(),
        None => line,
    }
}

// A rebound import leaves `let X = X_mod;` in the body. When the module also
// declares `X` at the top level in another form (a function, a class, a load
// through an alias the import pass did not recognise), the alias line is a
// second binding of the name; it becomes a plain assignment instead.
/// `const Decimal = obj;` with a `class Decimal` below it: one variable that held
/// a value first (decimal.js's defaults, then the constructor). The class cannot
/// declare it, a write above a class declaration throws, so the class is assigned.
fn assign_classes_over_a_value(body: &mut [String]) {
    let name_of = |rest: &str| -> String {
        rest.chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '$')
            .collect()
    };
    let mut valued: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for ci in 0..body.len() {
        if let Some(rest) = body[ci].strip_prefix("class ") {
            let name = name_of(rest);
            let end = body[ci].find("\n}").map(|at| at + 2);
            if let (Some(&at), Some(end)) = (valued.get(&name), end) {
                body[ci].insert(end, ';');
                body[ci].insert_str(0, &format!("{name} = "));
                let hoist = format!("let {name};");
                let hoisted = body[..at]
                    .iter()
                    .any(|chunk| chunk.lines().any(|line| line == hoist));
                if let Some(rest) = body[at].strip_prefix("const ") {
                    body[at] = format!("let {rest}");
                } else if !hoisted && !body[at].starts_with("let ") {
                    body[at].insert_str(0, "let ");
                }
            }
            continue;
        }
        let rest = body[ci]
            .strip_prefix("const ")
            .or_else(|| body[ci].strip_prefix("let "))
            .unwrap_or(&body[ci]);
        let name = name_of(rest);
        if !name.is_empty() && rest[name.len()..].starts_with(" = ") {
            valued.entry(name).or_insert(ci);
        }
    }
}

/// An import's alias (`let X = X_mod;`) stands where the module loads it into a
/// variable, and another use of the same load can come first. The import is
/// there from the start, so the alias moves above the first statement that reads it.
fn raise_alias_lines_over_their_reads(body: &mut [String]) {
    for at in 1..body.len() {
        let declares = body[at].starts_with("let ");
        let line = body[at].strip_prefix("let ").unwrap_or(&body[at]);
        let Some(name) = line
            .split_once(" = ")
            .filter(|(name, value)| value.trim_end() == format!("{name}_mod;"))
            .map(|(name, _)| name.to_string())
        else {
            continue;
        };
        let hoist = format!("let {name};");
        let is_hoist = |chunk: &String| chunk.lines().any(|line| line == hoist);
        let first = body[..at].iter().position(|chunk| {
            let kinds = ["function", "async function", "class "];
            !kinds.iter().any(|kw| chunk.starts_with(kw))
                && !is_hoist(chunk)
                && super::replace_whole_word(chunk, &name, "\0") != *chunk
        });
        let Some(first) = first else {
            continue;
        };
        if declares {
            body[first..=at].rotate_right(1);
        } else if let Some(at) = body[..first].iter().position(is_hoist) {
            // Declared above by itself: the alias is its value from there on.
            let with_value = |line: &str| match line == hoist {
                true => format!("let {name} = {name}_mod;"),
                false => line.to_string(),
            };
            let lines: Vec<String> = body[at].lines().map(with_value).collect();
            let end = if body[at].ends_with('\n') { "\n" } else { "" };
            body[at] = lines.join("\n") + end;
        }
    }
}

fn demote_alias_lines_shadowed_by_declarations(body: &mut [String]) {
    use std::collections::HashMap;
    let mut declared: HashMap<String, usize> = HashMap::new();
    let mut bound: HashMap<String, usize> = HashMap::new();
    let mut alias_lines: Vec<(usize, usize, String, Option<String>)> = Vec::new();
    for (ci, chunk) in body.iter().enumerate() {
        for (li, line) in chunk.lines().enumerate() {
            let rest = line.strip_prefix("export ").unwrap_or(line);
            let name = if let Some(r) = rest
                .strip_prefix("let ")
                .or_else(|| rest.strip_prefix("const "))
            {
                r.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
                    .next()
            } else if let Some(r) = rest.strip_prefix("class ") {
                r.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
                    .next()
            } else if let Some(r) = rest.strip_prefix("function") {
                r.trim_start()
                    .strip_prefix('*')
                    .unwrap_or(r)
                    .trim_start()
                    .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
                    .next()
            } else {
                None
            };
            let Some(name) = name.filter(|n| !n.is_empty()) else {
                continue;
            };
            // An import alias (`let X = X_mod;`), or any initialised `let`/`const`
            // of a name a class or function declaration also binds: hermesc's
            // inliner can reuse one environment slot for a value and, later, for
            // the class stored into it (`const Decimal = obj;` next to
            // `class Decimal`). The declaration owns the name; the line becomes
            // an assignment to it.
            let is_alias = rest.starts_with("let ")
                && rest.trim_end().ends_with("_mod;")
                && rest.trim_end() == format!("let {name} = {name}_mod;");
            let initialised = !line.starts_with("export ")
                && (rest.starts_with("let ") || rest.starts_with("const "))
                && rest[rest.find(name).unwrap_or(0) + name.len()..]
                    .trim_start()
                    .starts_with("= ");
            if is_alias {
                alias_lines.push((ci, li, name.to_string(), None));
            } else if initialised {
                alias_lines.push((ci, li, name.to_string(), Some(line.to_string())));
                *bound.entry(name.to_string()).or_insert(0) += 1;
            } else {
                *declared.entry(name.to_string()).or_insert(0) += 1;
                *bound.entry(name.to_string()).or_insert(0) += 1;
            }
        }
    }
    for (ci, li, name, full) in alias_lines {
        // An alias yields to any other binding of the name; an initialised
        // declaration only to a class, function or hoisted `let`.
        let shadowed = match &full {
            None => bound.contains_key(&name),
            Some(_) => declared.contains_key(&name),
        };
        if !shadowed {
            continue;
        }
        let chunk = &mut body[ci];
        let mut lines: Vec<String> = chunk.lines().map(str::to_string).collect();
        lines[li] = match full {
            None => format!("{name} = {name}_mod;"),
            Some(line) => {
                let rest = line
                    .strip_prefix("let ")
                    .or_else(|| line.strip_prefix("const "))
                    .unwrap_or(&line);
                rest.to_string()
            }
        };
        let mut rebuilt = lines.join("\n");
        if chunk.ends_with('\n') {
            rebuilt.push('\n');
        }
        *chunk = rebuilt;
    }
}

// Remove a top level `let X;` when the module also declares `X` as a class, a
// function or an initialised `let`/`const` at that level. Both bind the same name in the same scope, and two
// bindings of one name is a syntax error, so the hoist is the one to go: the
// declaration it was reserving a slot for arrived in a stronger form.
//
// Only top level lines count. A `let X;` nested inside a function is a different
// binding and shadowing there is legal.
fn drop_hoists_shadowed_by_declarations(body: &mut [String]) {
    use std::collections::HashSet;
    let mut declared: HashSet<&str> = HashSet::new();
    for chunk in body.iter() {
        for line in chunk.lines() {
            let rest = line.strip_prefix("export ").unwrap_or(line);
            // A `let X = ...` at the top level is the alias a rebound import
            // leaves behind; it binds X as surely as a class does, and the bare
            // hoist next to it is the redundant one.
            let initialised = rest
                .strip_prefix("let ")
                .or_else(|| rest.strip_prefix("const "))
                .filter(|r| r.contains('='));
            let rest = match rest.strip_prefix("class ") {
                Some(r) => r,
                None => match rest.strip_prefix("function") {
                    // `function name`, `function* name` and `function *name`
                    Some(r) => r.trim_start().strip_prefix('*').unwrap_or(r).trim_start(),
                    None => match initialised {
                        Some(r) => r,
                        None => continue,
                    },
                },
            };
            let name: &str = rest
                .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
                .next()
                .unwrap_or("");
            if !name.is_empty() {
                declared.insert(name);
            }
        }
    }
    if declared.is_empty() {
        return;
    }
    let shadowed: HashSet<String> = declared.iter().map(|n| format!("let {n};")).collect();
    for chunk in body.iter_mut() {
        if chunk.lines().any(|l| shadowed.contains(l.trim_end())) {
            let kept: Vec<&str> = chunk
                .lines()
                .filter(|l| !shadowed.contains(l.trim_end()))
                .collect();
            let mut rebuilt = kept.join("\n");
            if chunk.ends_with('\n') && !rebuilt.is_empty() {
                rebuilt.push('\n');
            }
            *chunk = rebuilt;
        }
    }
}

// Resolve `const X` in the body colliding with `export const X`.
//
// Unlike a function, whose declaration can simply be promoted, the exported value
// here is an expression of its own, often reading the very local it collides with
// (`export const X = X.default`). The value therefore moves into a private
// binding, and the export publishes that binding under the original name.
// `const X = ...` in the body, or `import X from ...`, plus `export const X = ...`
// binds X twice at module level and a parser rejects the whole module. The export
// takes a private binding and is published under the name it always had.
//
// The import side matters as much as the body side: an interop unwrap comes out as
// `import X from "X"` followed by `export const X = X.X`, and that shape alone
// accounted for 40 of the modules that would not parse.
// The names an import line binds: the default, the namespace, and each specifier
// under its local name when it is aliased.
fn import_bound_names(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let t = line.trim();
    let Some(rest) = t.strip_prefix("import ") else {
        return out;
    };
    let Some(head) = rest.split(" from ").next() else {
        return out;
    };
    let head = head.trim();
    let mut push = |name: &str| {
        let name = name.trim();
        let local = name.rsplit(" as ").next().unwrap_or(name).trim();
        if crate::util::is_valid_identifier(local) {
            out.push(local.to_string());
        }
    };
    if let Some(ns) = head.strip_prefix("* as ") {
        push(ns);
        return out;
    }
    // `X`, `{ a, b as c }`, or `X, { a }`.
    let (default_part, braced) = match head.find('{') {
        Some(i) => (&head[..i], Some(&head[i..])),
        None => (head, None),
    };
    for part in default_part.split(',') {
        if !part.trim().is_empty() {
            push(part);
        }
    }
    if let Some(braced) = braced {
        let inner = braced.trim_start_matches('{').trim_end_matches('}');
        for spec in inner.split(',') {
            if !spec.trim().is_empty() {
                push(spec);
            }
        }
    }
    out
}

// `export const X` is written once, so a function that writes a bare `X` writes a
// variable of the module's (gesture-handler's `DrawerLayoutAndroid`, the component it
// loads when first drawn, beside the export that wraps it).
fn declare_written_exports(imports: &[String], body_stmts: &mut Vec<String>, exports: &[String]) {
    if !exports.iter().any(|e| e.starts_with("export const ")) {
        return;
    }
    let mut names = undeclared_assignments(imports, body_stmts, &[]);
    names.retain(|n| {
        let head = format!("export const {n} = ");
        exports.iter().any(|e| e.starts_with(&head))
    });
    if !names.is_empty() {
        body_stmts.insert(0, format!("let {};\n", names.join(", ")));
    }
}

fn dedupe_const_export_collisions(
    imports: &[String],
    body_stmts: &mut Vec<String>,
    exports: &mut [String],
) {
    use std::collections::HashSet;

    let mut declared: HashSet<String> = HashSet::new();
    for line in imports {
        for name in import_bound_names(line) {
            declared.insert(name);
        }
    }
    for body in body_stmts.iter() {
        for line in body.lines() {
            let t = line.trim_start();
            if t.starts_with("export ") {
                continue;
            }
            // A class or function declaration binds its name as surely as a
            // `const`; `class X {}` next to `export const X = _createClass(X)`
            // was the largest family of modules that would not parse.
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
                if !name.is_empty() && crate::util::is_valid_identifier(name) {
                    declared.insert(name.to_string());
                }
            }
        }
    }
    let mut extra: Vec<String> = Vec::new();
    for exp in exports.iter_mut() {
        let Some(rest) = exp.strip_prefix("export const ") else {
            continue;
        };
        let Some((name, value)) = rest.split_once(" = ") else {
            continue;
        };
        let name = name.trim().to_string();
        let value = value.trim_end().trim_end_matches(';');
        // `export const NaN = NaN`: with no local of that name, the value is the
        // global, which the export would hide from its own initialiser.
        if !declared.contains(&name) && value != name {
            continue;
        }
        let mut alias = format!("{name}_export");
        let mut n = 2u32;
        while declared.contains(&alias) {
            alias = format!("{name}_export{n}");
            n += 1;
        }
        declared.insert(alias.clone());
        extra.push(format!("const {alias} = {value};\n"));
        *exp = format!("export {{ {alias} as {name} }};");
    }
    body_stmts.extend(extra);
}

// An exported function declaration and another top-level binding of the same
// name: `const createHash = NativeQuickCrypto.createHash` beside `export function
// createHash`. Both are real bindings (the local is what the module's own code
// calls), so neither can be demoted to text. The exported function takes a
// private name and is published under the one it always had; a default export's
// name is local only, so it is just renamed.
fn dedupe_exported_function_collisions(
    imports: &[String],
    body_stmts: &mut [String],
    exports: &mut [String],
) {
    use std::collections::HashMap;
    use std::sync::OnceLock;
    static PAT: OnceLock<regex::Regex> = OnceLock::new();
    let pat = PAT.get_or_init(|| {
        regex::Regex::new(
            r"^export\s+(default\s+)?((?:async\s+)?function\s*\*?\s*)([A-Za-z_$][\w$]*)",
        )
        .expect("static pattern")
    });

    let mut count: HashMap<String, usize> = HashMap::new();
    for name in top_level_bound_names(imports, &[], &[]) {
        *count.entry(name.to_string()).or_default() += 1;
    }
    for chunk in body_stmts.iter().chain(exports.iter()) {
        let one = std::slice::from_ref(chunk);
        for name in top_level_bound_names(&[], one, &[]) {
            *count.entry(name.to_string()).or_default() += 1;
        }
    }
    if !count.values().any(|&c| c > 1) {
        return;
    }

    for chunk in body_stmts.iter_mut().chain(exports.iter_mut()) {
        let Some(c) = pat.captures(chunk) else {
            continue;
        };
        let name = c[3].to_string();
        if count.get(&name).copied().unwrap_or(0) < 2 {
            continue;
        }
        let is_default = c.get(1).is_some();
        let keyword = c[2].to_string();
        let end = c.get(0).map_or(0, |m| m.end());
        let mut alias = format!("{name}_export");
        let mut n = 2u32;
        while count.contains_key(&alias) {
            alias = format!("{name}_export{n}");
            n += 1;
        }
        count.insert(alias.clone(), 1);
        *count.get_mut(&name).expect("counted") -= 1;
        let rest = chunk[end..].to_string();
        *chunk = if is_default {
            format!("export default {keyword}{alias}{rest}")
        } else {
            format!(
                "{keyword}{alias}{rest}\nexport {{ {alias} as {name} }};",
                rest = rest.trim_end_matches('\n')
            )
        };
    }
}

#[cfg(test)]
mod top_level_tests {
    use super::{dedupe_function_export_collisions, top_level_bound_names};

    #[test]
    fn an_export_goes_only_when_it_is_the_function_of_its_name() {
        let mut body = vec![
            "function exit(a) {\n  this.exit(a);\n}\n".to_string(),
            "function same(a) {\n  return a;\n}\n".to_string(),
            "function outer() {\n  function nested() {}\n}\n".to_string(),
        ];
        let mut exports = vec![
            "export const exit = { table: exit };".to_string(),
            "export const same = same;".to_string(),
            "export const nested = 1;".to_string(),
        ];
        dedupe_function_export_collisions(&mut body, &mut exports);
        assert_eq!(
            exports,
            [
                "export const exit = { table: exit };",
                "export const nested = 1;"
            ]
        );
        assert!(body[0].starts_with("function exit("));
        assert!(body[1].starts_with("export function same("));
    }

    #[test]
    fn only_the_module_top_level_binds() {
        let imports = vec!["import react_native from \"react-native\";".to_string()];
        let body = vec![
            "let a, b;".to_string(),
            "export const c = 1;".to_string(),
            "function f(p) {\n  let inner;\n}".to_string(),
            "class K {}".to_string(),
        ];
        let names = top_level_bound_names(&imports, &body, &[]);
        for n in ["react_native", "a", "b", "c", "f", "K"] {
            assert!(names.contains(n), "{n} missing from {names:?}");
        }
        assert!(!names.contains("inner"), "{names:?}");
    }
}
