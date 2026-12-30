use super::esm_clashes as clashes;
use super::esm_imports::{consolidate_imports, fold_duplicate_defaults, fold_named_aliases};
use super::esm_lines::{
    mentions as mentions_word, module_mentions, rename_everywhere, Binds, Export, Import, Line,
};
use super::esm_scan::{calls_require, top_level_bound_names, undeclared_assignments};
use super::text_edits;
use super::{sanitize_import_name, Codegen, DescriptorInfo, EsmClassification};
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
            output.push_str(&format!("{reexport}\n"));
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
        let mut reexport_exports: Vec<(usize, Export)> = Vec::new(); // (insert_at_index, export)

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
                            let module = mod_name.clone();
                            reexport_exports.push((i, Export::All { module }));
                            reexport_vars.insert(source_var);
                        }
                    }
                }
            }
        }

        let mut imports: Vec<Import> = Vec::new();
        let mut body: Vec<Line> = Vec::new();
        // Local aliases already declared for a re-bound module load.
        let mut declared_aliases: HashSet<String> = HashSet::new();
        let mut exports: Vec<Export> = Vec::new();

        let mut skipped_helpers: Vec<(usize, String, String)> = Vec::new();
        // Loads an `export *` took over: the statement, the name, its import, and
        // whether the name is a variable of its own, with its place in the body.
        type Load = (usize, String, Import, Option<(usize, String)>);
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
                    _ => body.push(Line::Code(self.generate_stmt(stmt))),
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
                    let at = body.len();
                    match self.classify_esm_stmt_with_descriptors(stmt, &descriptor_vars, &rebound)
                    {
                        EsmClassification::Import(imp) => {
                            reexported_loads.push((i, name.to_string(), imp, None));
                        }
                        EsmClassification::ImportAndLocal(imp, local) => {
                            let local = Some((at, local));
                            reexported_loads.push((i, name.to_string(), imp, local));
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
                    body.extend(placed.mark(i));
                }
                EsmClassification::ImportAndExport(imp, exp) => {
                    imports.push(imp);
                    exports.push(exp);
                    body.extend(placed.mark(i));
                }
                EsmClassification::ImportAndLocal(mut import, local) => {
                    clashes::alias_of_its_own(&imports, &mut import);
                    body.push(alias_line(&import, local, &mut declared_aliases));
                    if !is_reexport_import || !imports.contains(&import) {
                        imports.push(import);
                    }
                }
                EsmClassification::Skip => {
                    text_edits::skipped(i);
                    if let Some(name) = interop_helper_name(stmt) {
                        skipped_helpers.push((i, name, self.generate_stmt(stmt)));
                    }
                }
                EsmClassification::Body => body.push(Line::Code(self.generate_stmt(stmt))),
            }
        }
        // `exports.X = undefined`, skipped as what Babel sets before the value, is the
        // export itself where no value follows.
        for name in undefined_exports(statements) {
            let written = format!("exports.{name}");
            let has_value = exports.iter().any(|e| e.name() == Some(&name))
                || module_mentions(&body, &exports, &written);
            if !has_value {
                let value = "undefined".to_string();
                exports.push(if name == "default" {
                    Export::Default(value)
                } else if crate::constants::is_reserved_word(&name) || name == value {
                    Export::PrivateConst {
                        local: format!("{name}_export"),
                        value,
                        name,
                    }
                } else {
                    Export::Const { name, value }
                });
            }
        }
        // `export * from "m"` binds nothing: a module that also uses `m` (`export *
        // from "./scale"; create(scale.vertical)`) still imports it.
        for (i, name, import, alias) in reexported_loads.into_iter().rev() {
            // FIXME: the name of the module in `export * from "m"` is no use of `m`.
            let in_a_specifier = || exports.iter().any(|e| mentions_word(&e.to_string(), &name));
            if module_mentions(&body, &exports, &name) || in_a_specifier() {
                text_edits::printed(i);
                if let Some((at, local)) = alias {
                    let line = alias_line(&import, local, &mut declared_aliases);
                    body.insert(at.min(body.len()), line);
                }
                if !imports.contains(&import) {
                    imports.push(import);
                }
            }
        }
        // A local interop helper is skipped because its calls become imports
        // (`x = _interopRequireDefault(require(N))`); a call left in the body
        // (`devAssert = _interopRequireDefault(devAssert2)`, the import already
        // taken apart) still needs it. It reads nothing of the module's, so it
        // goes first.
        for (i, name, line) in skipped_helpers.into_iter().rev() {
            if module_mentions(&body, &exports, &name) {
                text_edits::printed(i);
                body.insert(0, Line::Code(line));
            }
        }

        // Post-pass: rename closure_N imports to meaningful names
        // e.g. `import closure_0 from "_typeof"` → `import _typeof from "_typeof"`
        let closure_renames = placeholder_import_renames(&imports);
        for (old, new_name) in &closure_renames {
            text_edits::all(old, new_name);
            imports.iter_mut().for_each(|i| i.rename(old, new_name));
        }
        rename_everywhere(&closure_renames, &mut body, &mut exports);

        // The same dependency required from many functions is one import (`_curry2`
        // x65), and so are the named imports of one module. Two different
        // dependencies that inferred one name are still two bindings of it, so they
        // are separated next, in the module's code included.
        let mut imports = consolidate_imports(imports);
        let distinct = clashes::make_default_imports_distinct(&mut imports);
        rename_everywhere(&distinct, &mut body, &mut exports);
        let folded = fold_named_aliases(&mut imports);
        rename_everywhere(&folded, &mut body, &mut exports);
        let mut extra_consts: Vec<String> = fold_duplicate_defaults(&mut imports, &body, &exports)
            .into_iter()
            .map(|(name, kept)| format!("const {name} = {kept};"))
            .collect();
        // Those collapse *one* module's imports, but two *different* modules can still
        // contribute the same binding name; those have to be made unique or the module
        // does not parse.
        clashes::dedupe_import_bindings(&mut imports);

        // Deduplicate exports (e.g. multiple export * from same module)
        {
            let mut seen = HashSet::new();
            exports.retain(|e| seen.insert(e.clone()));
        }
        keep_one_default(&mut exports);

        // Each name of the module's scope gets one binding.
        clashes::dedupe_function_export_collisions(&mut body, &mut exports);
        clashes::resolve_import_declaration_collisions(&mut imports, &body, &mut exports);
        clashes::assign_classes_over_a_value(&mut body);
        clashes::demote_alias_lines_shadowed_by_declarations(&mut body);
        clashes::raise_alias_lines_over_their_reads(&mut body);
        clashes::declare_written_exports(&imports, &mut body, &exports);
        clashes::dedupe_const_export_collisions(&imports, &body, &mut exports);
        clashes::dedupe_exported_function_collisions(&imports, &mut body, &mut exports);
        clashes::drop_hoists_shadowed_by_declarations(&mut body);

        // A module that still calls `require` needs it bound. Metro keeps some
        // dependencies lazy, most visibly in the React Native index where every
        // export is a getter closing over `require(...)`, and turning those into
        // static imports would load eagerly and change what the module does. The
        // call is therefore kept as written, and the binding it needs is declared
        // here: Metro publishes its loader on the global as `__r`.
        // The binding and the call may sit in different lists (a `const
        // require = ...` in the body, the calls in the export lines), so both
        // are read as one module before deciding.
        let export_code: Vec<String> = exports.iter().map(Export::to_string).collect();
        let code: Vec<String> = (body.iter().map(|line| line.text().into_owned()))
            .chain(export_code.iter().cloned())
            .collect();
        if calls_require(&code) {
            extra_consts.insert(0, "const require = globalThis.__r;".to_string());
        }

        // Names the module writes without ever binding. Hermes shares one
        // environment slot between a function and the closures inside it, and the
        // pass that inserts declarations runs per function, so a slot owned by a
        // function that renders as an inline body is written by everyone and
        // declared by nobody. A module is always strict, so those writes throw
        // instead of quietly making a global. The module is the only scope that
        // sees every rendered body, so the binding is declared here.
        let mut dangling = undeclared_assignments(&imports, &code);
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
            let mut top = top_level_bound_names(code.iter().chain(&extra_consts));
            top.extend(imports.iter().flat_map(Import::locals));
            for name in &owned {
                let name = crate::util::sanitize_identifier(name);
                // Only a name the module still uses: a slot whose statements
                // were folded away (a re-export's copy of the module) binds
                // nothing.
                let used = module_mentions(&body, &exports, &name);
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

        super::pattern_decls::declare_module_patterns(&mut body, &export_code);
        placed.put(&mut body, &mut exports);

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
                output.push_str(&format!("{imp}\n"));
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
        let body_text: String = body.iter().map(Line::text).collect();
        let trimmed = body_text.trim();
        if !trimmed.is_empty() {
            output.push_str(trimmed);
            output.push('\n');
        }

        // Exports
        if !exports.is_empty() {
            output.push('\n');
            for exp in &exports {
                output.push_str(&format!("{exp}\n"));
            }
        }

        output
    }
}

// The variable the module keeps an import in: declared at its first load, since a second
// declaration would not parse, and set at the others.
fn alias_line(
    import: &Import,
    name: String,
    declared: &mut std::collections::HashSet<String>,
) -> Line {
    Line::Alias {
        import: import.locals().next().unwrap_or_default().to_string(),
        declares: declared.insert(name.clone()),
        name,
    }
}

// The module's name for each import that has a placeholder (`closure_0`), where no other
// import has it. One with an id was looked at with the statements
// (`import_binding_renames`).
fn placeholder_import_renames(imports: &[Import]) -> Vec<(String, String)> {
    let mut used: std::collections::HashSet<String> = (imports.iter())
        .filter_map(Import::whole_name)
        .map(str::to_string)
        .collect();
    let mut renames = std::collections::BTreeMap::new();
    for import in imports {
        let local = match &import.binds {
            Binds::Whole(local) if import.id.is_none() => Some(local),
            Binds::Named(specifiers) => (specifiers.iter())
                .find(|s| s.export == "default")
                .map(|s| &s.local),
            _ => None,
        };
        let Some(local) = local.filter(|l| crate::ir::placeholder::has_prefix(l)) else {
            continue;
        };
        let name = sanitize_import_name(&import.module);
        if !name.is_empty() && used.insert(name.clone()) {
            renames.insert(local.clone(), name);
        }
    }
    renames.into_iter().collect()
}

// A second `export default` is a parse error, and the whole module would be lost for it.
// `module.exports = exports.default` at the end of a module only gives the default it
// already has. Any other later one keeps its declaration without the export, and a bare
// expression goes. (The pseudo-module 4294967295, which collects functions no module
// claims, is where several turn up.)
fn keep_one_default(exports: &mut Vec<Export>) {
    let is_default = |e: &&Export| matches!(e, Export::Default(_));
    if exports.iter().filter(is_default).count() > 1 {
        exports.retain(|e| !matches!(e, Export::Default(v) if v.trim() == "exports.default"));
    }
    let mut first = true;
    exports.retain_mut(|export| {
        let Export::Default(value) = export else {
            return true;
        };
        if std::mem::take(&mut first) {
            return true;
        }
        let declares = ["function", "async function", "class "]
            .iter()
            .any(|kw| value.starts_with(kw));
        *export = Export::NotExported(format!("{value};"));
        declares
    });
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_load_declares_and_the_rest_assign() {
        // A module loading the same dependency twice asked for the same alias
        // twice, and two `let size = size_mod;` lines are a syntax error that
        // stops the whole module from parsing.
        let mut declared = std::collections::HashSet::new();
        let mut line = |name: &str| {
            let import = Import::whole(&format!("{name}_mod"), name, None);
            alias_line(&import, name.to_string(), &mut declared)
                .text()
                .into_owned()
        };
        assert_eq!(line("size"), "let size = size_mod;\n");
        assert_eq!(line("size"), "size = size_mod;\n");
        assert_eq!(line("other"), "let other = other_mod;\n");
        assert_eq!(line("size"), "size = size_mod;\n");
    }

    #[test]
    fn a_placeholder_takes_the_name_of_its_module() {
        let imports = [
            Import::whole("closure_0", "_typeof", None),
            Import::named("default", "closure_1", "lib/thing", None),
            Import::whole("closure_2", "taken", None),
            Import::whole("taken", "other", None),
        ];
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(
            placeholder_import_renames(&imports),
            [pair("closure_0", "_typeof"), pair("closure_1", "thing")]
        );
    }

    #[test]
    fn a_module_has_one_default() {
        let default = |v: &str| Export::Default(v.to_string());
        let mut exports = vec![
            default("a"),
            default("exports.default"),
            default("function f() {}"),
            default("b"),
        ];
        keep_one_default(&mut exports);
        assert_eq!(
            exports,
            [default("a"), Export::NotExported("function f() {};".into())]
        );
    }
}
