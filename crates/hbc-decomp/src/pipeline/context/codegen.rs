// Per-function codegen from the precomputed pipeline context.
use super::super::{get_function_name, get_function_params};
use super::PipelineContext;
use crate::analysis::closure::bindings;
use crate::file::BytecodeFile;
use crate::ir::Statement;
use crate::transforms::{self, template_lines, text_edits, Codegen, CodegenOptions};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

impl PipelineContext {
    // Resolve the module a function belongs to (directly or via parent closures).
    pub(super) fn resolve_module_for_function(
        &self,
        function_id: u32,
    ) -> Option<&crate::analysis::MetroModule> {
        // Direct module factory
        if let Some(&mod_id) = self.registry.function_to_module.get(&function_id) {
            return self.registry.modules.get(&mod_id);
        }
        // Traverse parent closures with cycle detection
        if let Some(ctx) = &self.closure_ctx {
            let mut visited = std::collections::HashSet::new();
            visited.insert(function_id);
            let mut current = function_id;
            while let Some(&parent) = ctx.parent_function.get(&current) {
                if !visited.insert(parent) {
                    break;
                }
                if let Some(&mod_id) = self.registry.function_to_module.get(&parent) {
                    return self.registry.modules.get(&mod_id);
                }
                current = parent;
            }
        }
        None
    }

    // ESM maps for a function's enclosing Metro module, so nested/inlined
    // bodies resolve `require(id)` the same way the factory does. Without this,
    // inner generators render `v6OrEarlierAPIError(709)` instead of the module.
    // `imports`, when given, is what `build_import_map` returns for every
    // module (`all_import_names`), built once by a caller that renders many
    // functions.
    pub(super) fn with_module_esm_in(
        &self,
        mut codegen: crate::transforms::Codegen,
        function_id: u32,
        imports: Option<&Arc<BTreeMap<u32, String>>>,
    ) -> crate::transforms::Codegen {
        let Some(module) = self.resolve_module_for_function(function_id) else {
            return codegen;
        };
        codegen = match imports {
            Some(imports) => codegen.with_shared_imports(Arc::clone(imports)),
            None => codegen.with_imports(self.build_import_map(module)),
        };
        let mut dep_names = BTreeMap::new();
        let mut dep_ids = BTreeMap::new();
        for (idx, &dep_id) in module.indexed_dependencies().iter().enumerate() {
            if crate::analysis::metro::dependency_at(&[dep_id], 0).is_none() {
                continue;
            }
            dep_ids.insert(idx as u32, dep_id);
            if let Some(dep_mod) = self.registry.modules.get(&dep_id) {
                if let Some(name) = &dep_mod.name {
                    if crate::analysis::metro::is_usable_module_specifier(name) {
                        dep_names.insert(idx as u32, name.clone());
                    } else {
                        dep_names.insert(
                            idx as u32,
                            format!("module_{}", self.registry.display_id(dep_id)),
                        );
                    }
                } else {
                    dep_names.insert(
                        idx as u32,
                        format!("module_{}", self.registry.display_id(dep_id)),
                    );
                }
            }
        }
        if let Some(names) = self.hidden_globals_of(module.function_id) {
            codegen = codegen.with_hidden_globals(names);
        }
        codegen
            .with_esm_mode(dep_names)
            .with_esm_module_meta(dep_ids)
    }

    // Build import map (absolute Metro id → specifier). Starts with this factory's
    // declared deps, then every named module in the registry so `importDefault(4)`
    // / `require(4)` in a nested body still resolve when 4 is not in the dep array.
    pub(super) fn build_import_map(
        &self,
        module: &crate::analysis::MetroModule,
    ) -> BTreeMap<u32, String> {
        let mut imports = BTreeMap::new();
        for &dep_id in &module.dependencies {
            if let Some(name) = self.named_specifier(dep_id) {
                imports.insert(dep_id, name);
            }
        }
        for (&id, dep_mod) in &self.registry.modules {
            if imports.contains_key(&id) {
                continue;
            }
            if let Some(name) = &dep_mod.name {
                if crate::analysis::metro::is_usable_module_specifier(name) {
                    imports.insert(id, name.clone());
                }
            }
        }
        imports
    }

    // What `build_import_map` returns, which is the same for every module: a
    // dependency's specifier is its registry name, and every module of the
    // registry with a usable name is added after them.
    pub(super) fn all_import_names(&self) -> BTreeMap<u32, String> {
        self.registry
            .modules
            .iter()
            .filter_map(|(&id, m)| {
                let name = m.name.as_ref()?;
                crate::analysis::metro::is_usable_module_specifier(name).then(|| (id, name.clone()))
            })
            .collect()
    }

    // The registry's `wide_ids`, shared by every printer.
    pub(super) fn wide_ids(&self) -> Arc<BTreeMap<u32, i64>> {
        Arc::clone(
            self.wide_ids
                .get_or_init(|| Arc::new(self.registry.wide_ids.clone())),
        )
    }

    fn named_specifier(&self, id: u32) -> Option<String> {
        let name = self.registry.modules.get(&id)?.name.as_ref()?;
        if crate::analysis::metro::is_usable_module_specifier(name) {
            Some(name.clone())
        } else {
            None
        }
    }

    // Write counts for free variables mutated in descendant closures of `function_id`.
    // Used so parent scopes emit `let` instead of `const` when children reassign.
    pub(super) fn extra_writes_for_function(&self, function_id: u32) -> BTreeMap<String, usize> {
        self.extra_writes_for_function_in(function_id, None)
    }

    // `extra_writes_for_function`, reading each descendant from `nested`
    // (every body's `NestedWrites`, built once) when the caller has it.
    pub(super) fn extra_writes_for_function_in(
        &self,
        function_id: u32,
        nested: Option<&HashMap<u32, transforms::NestedWrites>>,
    ) -> BTreeMap<String, usize> {
        if self.closure_ctx.is_none() {
            return BTreeMap::new();
        }
        // parent -> children was inverted once at build time (self.child_functions).
        let children = &self.child_functions;
        // Collect all descendants (BFS)
        let mut nested_ids = Vec::new();
        let mut stack: Vec<u32> = children.get(&function_id).cloned().unwrap_or_default();
        let mut seen = std::collections::HashSet::new();
        while let Some(id) = stack.pop() {
            if !seen.insert(id) {
                continue;
            }
            nested_ids.push(id);
            if let Some(kids) = children.get(&id) {
                stack.extend(kids.iter().copied());
            }
        }

        // Slot names any descendant's declaration pass treats as captures:
        // the parent's, and those of every function between it and them.
        let mut slots = self.parent_slot_names(function_id);
        let mut added = std::collections::HashSet::new();
        for id in &nested_ids {
            if let Some(above) = self.ancestor_env_slots.get(id) {
                if added.insert(std::sync::Arc::as_ptr(above)) {
                    slots.extend(above.iter().cloned());
                }
            }
        }
        let mut extra = match nested {
            Some(nested) => {
                let bodies: Vec<&transforms::NestedWrites> =
                    nested_ids.iter().filter_map(|id| nested.get(id)).collect();
                transforms::extra_writes_from_nested_writes_of(function_id, &slots, &bodies)
            }
            None => {
                let bodies: Vec<&[Statement]> = nested_ids
                    .iter()
                    .filter_map(|id| self.all_ir.get(id).map(|s| s.as_slice()))
                    .collect();
                transforms::extra_writes_from_nested_bodies_of(function_id, &slots, &bodies)
            }
        };
        // The shared bodies this function creates, as it renders them (a
        // module factory; `build_all_inline_bodies` relaxes the others).
        for (name, n) in self.copy_writes.get(&function_id).into_iter().flatten() {
            *extra.entry(name.clone()).or_default() += n;
        }
        extra
    }

    // Generate decompiled code for a single function using cached analysis.
    // The statements a function renders from: its IR after the parameter names,
    // the cleanups that only make sense on final names, and the collision repairs.
    // Declarations are not inserted yet; that depends on how the body is placed.
    pub(super) fn codegen_statements(
        &self,
        function_id: u32,
        statements: &[Statement],
    ) -> Vec<Statement> {
        let mut statements = statements.to_vec();
        let _here = crate::ir::in_function(function_id);

        // Apply IPA parameter names to the IR
        if let Some(param_names) = self.global_analysis.param_names.get(&function_id) {
            transforms::exports::rename_param_registers_of(
                &mut statements,
                param_names,
                function_id,
            );
        }

        // Lightweight cleanup after IPA renames (self-assignments, reserved words)
        statements = transforms::cleanup_noise(statements);
        // The names a nested function still reads.
        let none = std::collections::HashSet::new();
        let keep = self
            .captured_by_descendants
            .get(&function_id)
            .unwrap_or(&none);
        // Drop dead stores of a reused slot (the entry function's
        // `nativePerformanceNowResult = __d(...)` repeated per Metro module): keep
        // the side-effecting call, discard the useless assignment target.
        statements = transforms::eliminate_dead_stores(statements, keep);
        // Drop dead argument-setup copies (`let tmp19 = tmp12; ...` left over when a
        // call was rebuilt from its source registers) and other unread pure temps,
        // never a name a nested function still reads.
        let read_below = self.outer_read_below.get(&function_id).unwrap_or(&none);
        statements = transforms::remove_dead_temp_bindings_keeping(statements, keep, read_below);
        // Fold the long `__d(factory, id, deps)` registration run (the modules it
        // wires are already rendered above) into a single marker comment.
        statements = transforms::collapse_metro_registry(statements);
        // A shared body this function creates is its own copy (S3.3).
        if let (Some(map), Some(ctx)) = (
            self.holder_variants.get(&function_id),
            self.closure_ctx.as_ref(),
        ) {
            super::shared_bodies::point_at_copies(ctx, function_id, &mut statements, map);
        }
        transforms::rename_reserved_words(&mut statements);
        transforms::make_sanitized_names_distinct(&mut statements);
        // Same collision as prepare_render_bodies: the parameter rename is
        // what makes `kind = kind.kind` clobber the object.
        statements = transforms::repair_switch_clobbers(statements);
        if let Some(names) = self.copy_unset.get(&function_id) {
            super::shared_bodies::declare_unsaid(&mut statements, names);
        }
        // A local stored to or from another variable of its spelling is named
        // apart, so the store renders (BINDING_MODEL.md §5 step 2).
        transforms::split_same_spelled_locals(&mut statements, keep);
        statements
    }

    // The parameter names a top-level function renders with.
    fn codegen_params(&self, file: &BytecodeFile, function_id: u32) -> Vec<String> {
        let body = self
            .all_ir
            .get(&function_id)
            .map(|s| s.as_slice())
            .unwrap_or(&[]);
        if let Some(names) = self.global_analysis.param_names.get(&function_id) {
            crate::pipeline::params_from_names(file, function_id, names, body)
        } else {
            get_function_params(file, function_id, body)
        }
    }

    // A module factory's body as codegen emits it, declarations included: what
    // `generate_function_code` renders, for the checks that need every body in
    // its final form (`check_slot_identity`).
    pub(super) fn prepare_factory_body(
        &self,
        file: &BytecodeFile,
        function_id: u32,
    ) -> Option<(Vec<String>, Vec<Statement>)> {
        let statements = self.all_ir.get(&function_id)?;
        let mut statements = self.codegen_statements(function_id, statements);
        let params = self.codegen_params(file, function_id);
        self.insert_factory_declarations(function_id, &mut statements, &params);
        Some((params, statements))
    }

    pub fn generate_function_code(&self, file: &BytecodeFile, function_id: u32) -> String {
        self.generate_checked(file, function_id, None).0
    }

    // What the wrong-variable check reads of the program, when it is on.
    // `None` for a context read from the cache, which does not keep the bodies.
    pub(in crate::pipeline) fn binding_program(&self) -> Option<bindings::Program<'_>> {
        if !bindings::enabled() {
            return None;
        }
        let (Some(ctx), Some(bodies)) = (self.closure_ctx.as_ref(), self.printed_bodies.as_ref())
        else {
            log::warn!(target: bindings::TARGET, "no bodies to check (cached context): run with --no-cache");
            return None;
        };
        // The functions printed on their own: module factories and orphans.
        let roots = (self.all_ir.iter())
            .filter(|(f, _)| !bodies.contains_key(f))
            .map(|(&f, s)| (f, s.as_slice()));
        let stores = bindings::Stores::of(
            bodies
                .iter()
                .map(|(&f, (_, s))| (f, s.as_slice()))
                .chain(roots),
            &self.variant_origin,
        );
        let mut module_slots: HashMap<u32, Vec<(String, crate::ir::SlotRef)>> = HashMap::new();
        for (slot, names) in &self.slot_names {
            let owner = ctx.scope_function(slot.owner);
            if slot.slot != u32::MAX && self.registry.function_to_module.contains_key(&owner) {
                let of = module_slots.entry(owner).or_default();
                of.extend(names.all.iter().map(|n| (n.clone(), *slot)));
            }
        }
        Some(bindings::Program {
            ctx,
            bodies,
            texts: &self.inline_bodies,
            unnamed: &self.unnamed_functions,
            origin: &self.variant_origin,
            stores,
            module_slots,
            rendered: true,
        })
    }

    // `generate_function_code`, and with a `program` the wrong-variable check
    // over what it printed.
    pub(in crate::pipeline) fn generate_checked(
        &self,
        file: &BytecodeFile,
        function_id: u32,
        program: Option<&bindings::Program>,
    ) -> (String, Option<bindings::Findings>) {
        if program.is_some() {
            text_edits::start();
            crate::ir::merges::start_here();
        }
        let _live = crate::pipeline::timing::live_begin(function_id);
        crate::pipeline::timing::live_mark("codegen/ statements");
        let mut printed = None;
        let text = template_lines::finish(self.generate_code(
            file,
            function_id,
            program.map(|_| &mut printed),
        ));
        crate::pipeline::timing::live_mark("codegen/ check");
        let found = program.map(|p| {
            let mut edits = text_edits::take();
            edits.hidden_globals = self.hidden_globals_of(function_id).unwrap_or_default();
            let merged = crate::ir::merges::take_here();
            let Some((params, stmts)) = &printed else {
                return bindings::Findings::default();
            };
            let module = self
                .registry
                .function_to_module
                .contains_key(&function_id)
                .then(|| bindings::Module {
                    binds: text_edits::top_level_names(&text),
                    slots: p
                        .module_slots
                        .get(&function_id)
                        .cloned()
                        .unwrap_or_default(),
                    edits,
                });
            bindings::check_root(
                p,
                &bindings::Root {
                    func: function_id,
                    params,
                    stmts,
                    text: &text,
                    module,
                    merged,
                },
            )
        });
        (text, found)
    }

    // `printed` receives the parameters and statements the text came from.
    fn generate_code(
        &self,
        file: &BytecodeFile,
        function_id: u32,
        printed: Option<&mut Option<(Vec<String>, Vec<Statement>)>>,
    ) -> String {
        // Reanimated worklet: emit its recovered original source.
        if let Some(src) = self.worklet_source_for(file, function_id) {
            return format!("{src}\n");
        }
        let Some(statements) = self.all_ir.get(&function_id) else {
            return format!("// Error: no IR for function {function_id}\n");
        };

        let mut statements = self.codegen_statements(function_id, statements);

        // Get function name
        // A name the bytecode confirmed for a proposal wins over the one the
        // string table carries, which for an obfuscated helper is absent anyway.
        let function_name = match self.cascade_names.get(&function_id) {
            Some(name) => name.clone(),
            None => get_function_name(file, function_id),
        };

        // Get params with IPA names
        let params = self.codegen_params(file, function_id);

        // Resolve module context and build import map
        let module = self.resolve_module_for_function(function_id);
        let import_map = module.map(|m| self.build_import_map(m));

        // Use pre-built inline bodies for nested function rendering
        let codegen_options = CodegenOptions::default();
        let mut codegen = Codegen::new(codegen_options)
            .with_inline_bodies(Arc::clone(&self.inline_bodies))
            .with_unnamed_functions(Arc::clone(&self.unnamed_functions))
            .with_constructed_functions(Arc::clone(&self.constructed_functions))
            .with_method_homes(Arc::clone(&self.method_homes))
            .with_nested_facts(Arc::clone(&self.nested_facts))
            .with_wide_ids(self.wide_ids());
        if let Some(imports) = import_map {
            codegen = codegen.with_imports(imports);
        }

        // Check if this is a module factory (directly)
        let is_factory = self.registry.function_to_module.contains_key(&function_id);

        if is_factory {
            // Build dep_names (index→name) for ESM mode
            let module = match self.registry.get_module_for_function(function_id) {
                Some(m) => m,
                None => {
                    // Registry inconsistency: function_to_module contains key but get_module_for_function returns None
                    return format!("// Error: module not found for function {function_id}\n");
                }
            };
            let mut dep_names = BTreeMap::new();
            let mut dep_ids = BTreeMap::new();
            for (idx, &dep_id) in module.indexed_dependencies().iter().enumerate() {
                if crate::analysis::metro::dependency_at(&[dep_id], 0).is_none() {
                    continue;
                }
                dep_ids.insert(idx as u32, dep_id);
                if let Some(dep_mod) = self.registry.modules.get(&dep_id) {
                    if let Some(name) = &dep_mod.name {
                        if crate::analysis::metro::is_usable_module_specifier(name) {
                            dep_names.insert(idx as u32, name.clone());
                        } else {
                            dep_names.insert(
                                idx as u32,
                                format!("module_{}", self.registry.display_id(dep_id)),
                            );
                        }
                    } else {
                        dep_names.insert(
                            idx as u32,
                            format!("module_{}", self.registry.display_id(dep_id)),
                        );
                    }
                }
            }
            if let Some(names) = self.hidden_globals_of(function_id) {
                codegen = codegen.with_hidden_globals(names);
            }
            let dependency_list = module.dependency_slots.as_ref().map(|slots| {
                let ids: Vec<String> = slots
                    .iter()
                    .map(|d| d.map_or("null".into(), |d| self.registry.display_id(d).to_string()))
                    .collect();
                format!("[{}]", ids.join(", "))
            });
            codegen = codegen
                .with_dependency_list(dependency_list)
                .with_esm_mode(dep_names)
                .with_esm_module_meta(dep_ids)
                .with_module_slot_names(self.slot_names_of(function_id).into_iter().collect());
            crate::pipeline::timing::live_mark("codegen/ declarations");
            transforms::end_module_without_return(&mut statements, &|e| codegen.loads_module(e));
            self.insert_factory_declarations(function_id, &mut statements, &params);
            let extra = self.extra_writes_for_function(function_id);
            crate::analysis::closure::stamps::record_render(
                self.closure_ctx.as_ref(),
                function_id,
                &statements,
            );
            codegen = codegen
                .with_nested_writes(extra)
                .with_offsets(self.offset_sites.get(&function_id), &statements);
            crate::pipeline::timing::live_mark("codegen/ text");
            let text = codegen.generate_esm_module(
                &statements,
                self.registry.display_id(module.module_id),
                module.name.as_deref(),
            );
            if let Some(p) = printed {
                *p = Some((params, statements));
            }
            text
        } else {
            // Insert const/let declarations into the IR before codegen.
            // Nested functions must not redeclare ancestor env slots.
            crate::pipeline::timing::live_mark("codegen/ declarations");
            self.insert_body_declarations(function_id, &mut statements, &params);
            self.declare_class_methods(&mut statements);

            codegen = codegen.with_offsets(self.offset_sites.get(&function_id), &statements);
            crate::pipeline::timing::live_mark("codegen/ text");
            let body = codegen.generate_statements(&statements);

            let is_async = self
                .closure_ctx
                .as_ref()
                .is_some_and(|c| c.is_async(function_id));
            let is_generator = self
                .closure_ctx
                .as_ref()
                .is_some_and(|c| c.prints_star(function_id));
            let async_prefix = if is_async { "async " } else { "" };
            let gen_star = if is_generator { "*" } else { "" };
            let params_str = params.join(", ");

            let mut output = String::new();
            output.push_str(&format!(
                "{async_prefix}function{gen_star} {function_name}({params_str}) {{\n"
            ));

            for line in body.lines() {
                template_lines::indent_line(&mut output, line, "  ");
                output.push('\n');
            }
            output.push_str("}\n");
            if let Some(p) = printed {
                *p = Some((params, statements));
            }
            output
        }
    }
}
