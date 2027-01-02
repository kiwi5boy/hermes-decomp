// Transform pipeline stages (inline, async, generator collapse, folding).
use super::super::ir_gen::convert_yields_to_awaits;
use super::async_detection;
use super::generator_wrapper::{
    generator_made_last, generator_wrapper_steps_once, generator_wrapper_target, reads_its_call,
};
use super::PipelineContext;
use crate::analysis::ClosureContext;
use crate::file::BytecodeFile;
use crate::ir::{Statement, VarAt};
use crate::transforms;
use std::collections::BTreeMap;

impl PipelineContext {
    pub(super) fn run_transform_pipeline(
        all_ir: &mut BTreeMap<u32, Vec<Statement>>,
        closure_ctx: &mut Option<crate::analysis::ClosureContext>,
        global_analysis: &mut crate::analysis::GlobalAnalysis,
        file: &BytecodeFile,
        factories: &BTreeMap<u32, u32>,
    ) {
        use super::super::timing;
        // STAGE W12: Strip meaningless Hermes `this` from Call expressions
        let t = timing::start("W12 private callees, strip this");
        {
            use rayon::prelude::*;
            let ctx = closure_ctx.as_ref();
            all_ir.par_iter_mut().for_each(|(&function, stmts)| {
                transforms::name_private_method_callees(stmts, ctx, function);
                transforms::strip_hermes_this(stmts);
            });
        }
        t.end();

        crate::analysis::closure::stamps::report("after W12", all_ir, closure_ctx.as_ref());

        // A slot copied from a register its body reuses is a variable apart,
        // before W13 and the render merge `slot = local` of one spelling.
        // The context names the slot so too: the render declares a body's own
        // slots by the names the context gives them. This goes before the locals
        // move: d3's timer list is copied from `self = this`, and left with that
        // name it was a global's, which a module declares no variable under.
        let t = timing::start("slots apart from reused registers");
        let split = transforms::separate_slots_from_reused_locals(
            all_ir,
            &global_analysis.param_names,
            closure_ctx.as_mut(),
        );
        t.end();
        log::debug!(
            "[pipeline] slots apart from reused registers: {}",
            split.len()
        );

        // A variable a body reaches only through a closure's environment, off
        // its chain (an inlined call's copy), takes its owner's name, which a
        // local of the body can hold too: `sum1 = sum1`, the store into the
        // callee's `id`, is then dropped as a self-assignment by W13. A local
        // named like a variable of an enclosing function is taken for it as
        // well: d3's `num = num2`, the store of a scale's factor into the outer
        // `num`, went with the body's own `num = 2`. Such a local takes a fresh
        // name before W13.
        let t = timing::start("separate locals from captures (before W13)");
        if let Some(ctx) = closure_ctx.as_ref() {
            Self::separate_locals_from_captures(all_ir, ctx, Separate::BeforeInlining);
        }
        t.end();

        // STAGE W13: Inline single-use temporaries (tmp*, closure_*, rN), parallel.
        // A name a nested function reads stays bound here whatever this body
        // does with it.
        let t = std::time::Instant::now();
        let tp = timing::start("W13 names used by descendants");
        let captured = transforms::names_used_by_descendants_in(all_ir, closure_ctx.as_ref());
        tp.end();
        let tp = timing::start("W13 variable inlining");
        {
            use rayon::prelude::*;
            let keys: Vec<u32> = all_ir.keys().copied().collect();
            let mut entries: Vec<(u32, Vec<Statement>)> = keys
                .into_iter()
                .filter_map(|id| all_ir.remove(&id).map(|s| (id, s)))
                .collect();
            let none = std::collections::HashSet::new();
            entries.par_iter_mut().for_each(|(id, stmts)| {
                let old = std::mem::take(stmts);
                let keep = captured.get(id).unwrap_or(&none);
                *stmts = timing::each("W13 variable inlining", *id, old, |old| {
                    let changing = closure_ctx.as_ref().map(|c| c.may_change(*id, &old));
                    transforms::inline_named_variables_keeping(old, keep, &|b| {
                        changing.as_ref().is_some_and(|c| c(b))
                    })
                });
            });
            for (id, stmts) in entries {
                all_ir.insert(id, stmts);
            }
        }
        tp.end();
        log::debug!("[pipeline] variable inlining: {:.2?}", t.elapsed());

        crate::analysis::closure::stamps::report("after W13", all_ir, closure_ctx.as_ref());

        // STAGE W14: Detect async generator patterns (yield → await)
        let t = timing::start("W14 async generators");
        if let Some(ctx) = closure_ctx.as_mut() {
            let async_gen_ids = async_detection::detect_async_generator_wrappers(all_ir, ctx);
            for func_id in &async_gen_ids {
                ctx.mark_async(*func_id);
            }
            if !async_gen_ids.is_empty() {
                for func_id in &async_gen_ids {
                    if let Some(stmts) = all_ir.get_mut(func_id) {
                        let old = std::mem::take(stmts);
                        *stmts = convert_yields_to_awaits(old);
                    }
                }
                log::debug!(
                    "[pipeline] async detection: {} functions converted yield→await",
                    async_gen_ids.len()
                );
            }
        }

        t.end();
        crate::analysis::closure::stamps::report("after W14", all_ir, closure_ctx.as_ref());

        // STAGE W15: Unwrap Babel async wrappers
        let t = timing::start("W15 async wrapper unwrap");
        let mut async_originals = async_detection::Unwrapped::new();
        if let Some(ctx) = closure_ctx.as_mut() {
            let unwrapped = async_detection::unwrap_async_wrappers(
                all_ir,
                ctx,
                &mut global_analysis.param_names,
                file,
                &mut async_originals,
            );
            if unwrapped > 0 {
                log::debug!("[pipeline] async wrapper unwrap: {unwrapped} functions unwrapped");
            }
        }

        t.end();
        crate::analysis::closure::stamps::report("after W15", all_ir, closure_ctx.as_ref());

        // STAGE W16: Post-IPA transforms (reserved words, object/array folding, arguments simplification)
        let t = timing::start("W16 post-IPA transforms");
        Self::apply_post_ipa_transforms(all_ir, closure_ctx.as_ref());
        t.end();
        let t = timing::start("W16b restore inlined constructors");
        // `new C(...)` hermesc inlined, whose body names C's private fields
        // outside C (W16b).
        transforms::restore_inlined_constructors(
            all_ir,
            &global_analysis.param_names,
            closure_ctx.as_ref(),
        );
        t.end();

        // NOTE: do NOT run promote_const_bindings here. Env slots are shared
        // across closures; a binding that looks unreassigned in one body is often
        // mutated in a sibling. Promotion caused const-reassign / TDZ parse fails.

        crate::analysis::closure::stamps::report("after W16", all_ir, closure_ctx.as_ref());

        // STAGE W16a2: while(true)+trailing break → do/while (after inlining cleans latch)
        let t = timing::start("W16a2 do/while");
        {
            use rayon::prelude::*;
            let keys: Vec<u32> = all_ir.keys().copied().collect();
            let mut entries: Vec<(u32, Vec<Statement>)> = keys
                .into_iter()
                .filter_map(|id| all_ir.remove(&id).map(|s| (id, s)))
                .collect();
            entries.par_iter_mut().for_each(|(id, stmts)| {
                let old = std::mem::take(stmts);
                *stmts = timing::each("W16a2 do/while", *id, old, |old| {
                    let new = transforms::convert_while_true_loops(old);
                    transforms::fold_guarded_loops(new)
                });
            });
            for (id, stmts) in entries {
                all_ir.insert(id, stmts);
            }
        }

        t.end();
        crate::analysis::closure::stamps::report("after W16a2", all_ir, closure_ctx.as_ref());

        // STAGE W16a3: second JSX pass after inlining (props often still variables before)
        let t = timing::start("W16a3 JSX");
        {
            use rayon::prelude::*;
            let keys: Vec<u32> = all_ir.keys().copied().collect();
            let mut entries: Vec<(u32, Vec<Statement>)> = keys
                .into_iter()
                .filter_map(|id| all_ir.remove(&id).map(|s| (id, s)))
                .collect();
            entries.par_iter_mut().for_each(|(id, stmts)| {
                let old = std::mem::take(stmts);
                *stmts = timing::each("W16a3 JSX", *id, old, |old| match closure_ctx.as_ref() {
                    Some(c) => {
                        let changing = c.may_change(*id, &old);
                        transforms::reconstruct_jsx(old, &changing)
                    }
                    None => transforms::reconstruct_jsx(old, &|_| true),
                });
            });
            for (id, stmts) in entries {
                all_ir.insert(id, stmts);
            }
        }

        t.end();
        crate::analysis::closure::stamps::report("after W16a3", all_ir, closure_ctx.as_ref());

        // STAGE W16b: Collapse generator wrappers. A `function* gen()` compiles to
        // a thin wrapper that does `CreateGenerator(body); return it`, with the
        // actual state machine (the yields) in a separate inner function. Inline
        // the inner body into the wrapper so we emit `function* gen() { yield ... }`
        // instead of `function* gen() { return function*() { yield ... } }`.
        let t = timing::start("W16b collapse generator wrappers");
        if let Some(ctx) = closure_ctx.as_mut() {
            Self::collapse_generator_wrappers(
                all_ir,
                ctx,
                &mut global_analysis.param_names,
                &async_originals,
            );
        }

        t.end();
        crate::analysis::closure::stamps::report("after W16b", all_ir, closure_ctx.as_ref());

        // STAGE W16f: object-key names (`{ login: closure_1_0 }`) are often only
        // visible after slot-fill folding and v98 generator reconstruct. Re-run
        // closure naming so a captured param stored under a property key is named
        // from that key (ground truth), including the parent parameter.
        if let Some(ctx) = closure_ctx.as_mut() {
            let t = timing::start("W16f closure naming from object keys");
            let renamed = transforms::rename_closure_variables_cross_function(
                all_ir,
                ctx,
                &mut global_analysis.param_names,
            );
            t.end();
            let t = timing::start("W16f inherit slot names");
            let inherited =
                transforms::inherit_slot_names(all_ir, ctx, &global_analysis.param_names);
            t.end();
            let t = timing::start("W16f name components");
            let components = transforms::name_components(all_ir, ctx, &global_analysis.param_names);
            t.end();
            log::debug!(target: "slots", "W16f: {components} variables named as components");
            if renamed > 0 || inherited > 0 {
                log::debug!(
                    "[pipeline] post-reconstruct object-key naming: {renamed} closures, {inherited} inherited"
                );
            }
        }

        crate::analysis::closure::stamps::report("after W16f", all_ir, closure_ctx.as_ref());

        // SC2c: a shared function that creates itself, as a factory over the
        // block it is created on, before W16g declares it once.
        let mut sc2c_outcome = BTreeMap::new();
        let t = timing::start("SC2c creation factories");
        if let Some(ctx) = closure_ctx.as_mut() {
            let c = transforms::creation_factory::make_creation_factories(
                all_ir,
                ctx,
                &mut global_analysis.param_names,
                transforms::creation_factory::Turn::Itself,
            );
            log::debug!(target: "slots", "SC2c: made {}, refused {:?}", c.made, c.refused);
            sc2c_outcome = c.outcome;
        }
        t.end();

        // INLINED_HELPERS_PLAN.md B2: an inlined helper whose original
        // survives: each copy that is the original's body with the site's
        // values becomes a call to it, which W16g then declares once.
        let t = timing::start("B2 call surviving originals");
        if let Some(ctx) = closure_ctx.as_mut() {
            let c = transforms::call_originals::call_surviving_originals(
                all_ir,
                ctx,
                &mut global_analysis.param_names,
            );
            log::debug!(target: "planb", "B2: {c:?}");
        }
        t.end();

        // SC2c again: the shared functions that their own callbacks create.
        let t = timing::start("SC2c creation factories, through callbacks");
        if let Some(ctx) = closure_ctx.as_mut() {
            let c = transforms::creation_factory::make_creation_factories(
                all_ir,
                ctx,
                &mut global_analysis.param_names,
                transforms::creation_factory::Turn::Callbacks,
            );
            log::debug!(target: "slots", "SC2c through callbacks: made {}, refused {:?}", c.made, c.refused);
            sc2c_outcome.extend(c.outcome);
        }
        t.end();

        // STAGE W16g: hermesc creates a non-escaping function declaration afresh at every
        // call site. Give each such function one declaration in the scope the
        // sites share, so the text of a module grows with its source and not
        // with its call sites.
        let t = timing::start("W16g hoist repeated closures");
        {
            let empty = BTreeMap::new();
            let parent_of = closure_ctx
                .as_ref()
                .map(|c| &c.parent_function)
                .unwrap_or(&empty);
            // Kept at their sites: a function created on a block environment,
            // and a shared function (S3.3), whose creators each render their
            // own copy of the body; one declaration would read one creator's
            // scope from all of them.
            let stay: std::collections::BTreeSet<u32> = closure_ctx
                .as_ref()
                .map(|c| {
                    c.block_created
                        .iter()
                        .chain(c.shared_creations.keys())
                        .copied()
                        .collect()
                })
                .unwrap_or_default();
            let hoisted = transforms::hoist_repeated_closures_checked(
                all_ir,
                parent_of,
                factories,
                &stay,
                closure_ctx.as_ref(),
            );
            log::debug!("[pipeline] hoisted {hoisted} repeated closures");
            log::debug!(target: "slots", "W16g hoisted {hoisted} repeated closures");
        }
        t.end();
        crate::analysis::closure::stamps::report("after W16g", all_ir, closure_ctx.as_ref());

        let t = timing::start("separate locals from captures (after W16g)");
        if let Some(ctx) = closure_ctx.as_ref() {
            Self::separate_locals_from_captures(all_ir, ctx, Separate::AfterHoisting);
        }
        t.end();

        // STAGE W16j: a closure call hermesc inlined into a function that
        // cannot name the callee's scope is put back as the call.
        let t = timing::start("W16j put back inlined calls");
        if let Some(ctx) = closure_ctx.as_ref() {
            let off_chain: BTreeMap<u32, std::collections::BTreeSet<u32>> = ctx
                .off_chain_reads
                .iter()
                .map(|(&f, scopes)| {
                    let ids = scopes
                        .iter()
                        .filter_map(|&r| ctx.known_scope_id(r))
                        .collect();
                    (f, ids)
                })
                .collect();
            // A scope's parent: a block's builder scope, a function's
            // creation scope.
            let parent = |id: u32| -> Option<u32> {
                let r = match ctx.scope_ref(id) {
                    (f, Some(site)) => *ctx.block_parents.get(&(f, site))?,
                    (f, None) => *ctx
                        .scope_parents
                        .get(&f)
                        .or_else(|| ctx.shared_parents.get(&f))?,
                };
                ctx.known_scope_id(r)
            };
            let scope_chain = |c: u32| -> Vec<u32> {
                let mut out = Vec::new();
                let mut cur = ctx
                    .scope_parents
                    .get(&c)
                    .or_else(|| ctx.shared_parents.get(&c))
                    .and_then(|&r| ctx.known_scope_id(r));
                while let Some(id) = cur {
                    if out.contains(&id) || out.len() > 64 {
                        break;
                    }
                    out.push(id);
                    cur = parent(id);
                }
                out
            };
            let arity = |c: u32| {
                file.function_headers
                    .get(c as usize)
                    .map(|h| h.param_count().saturating_sub(1))
            };
            let stats = transforms::uninline_closure_calls(
                all_ir,
                &transforms::UninlineInput {
                    off_chain: &off_chain,
                    unplaced: &ctx
                        .unplaced_closures
                        .iter()
                        .filter_map(|(&f, &closure)| closure.then_some(f))
                        .collect(),
                    scope_chain: &scope_chain,
                    arity: &arity,
                    deleted: &|c: u32| {
                        file.function_headers
                            .get(c as usize)
                            .is_some_and(|h| h.bytecode_size_in_bytes() == 0)
                    },
                },
            );
            log::debug!(
                target: "slots",
                "W16j inlined calls: {} sites, {} put back, {} bodies rebuilt, {} marked; {:?}",
                stats.sites,
                stats.rewritten,
                stats.bodies_rebuilt,
                stats.bodies_marked,
                stats.census
            );
        }
        t.end();
        crate::analysis::closure::stamps::report("after W16j", all_ir, closure_ctx.as_ref());

        // PARENT_CYCLES_PLAN.md §8: an own slot spelled like a slot the body
        // captures is named apart, so the capture is not shadowed.
        let t = timing::start("own slots apart from captures");
        let apart = transforms::separate_own_slots_from_captures(
            all_ir,
            &global_analysis.param_names,
            closure_ctx.as_mut(),
        );
        log::debug!(target: "slots", "own slots apart from captures: {}", apart.len());
        t.end();
        // STAGE W16k: Babel's ES5 classes are the classes they were.
        let t = timing::start("W16k rebuild Babel classes");
        let c = transforms::rebuild_babel_classes(all_ir, factories);
        log::debug!(target: "classes", "W16k: {c:?}");
        t.end();
        let t = timing::start("censuses (log only)");
        // SC2a: the census for rebuilding a helper a self-creating function's
        // creators inlined. Log only.
        if let Some(ctx) = closure_ctx.as_ref() {
            if log::log_enabled!(target: "helper_census", log::Level::Debug) {
                let c = transforms::helper_census::self_creating_census(all_ir, ctx);
                log::debug!(target: "helper_census", "SC2a: {c:?}");
            }
            // INLINED_HELPERS_PLAN.md B0b: the inlined helpers whose original
            // survives as one of the creators. Log only.
            if log::log_enabled!(target: "planb", log::Level::Debug) {
                let c = transforms::inlined_slices::surviving_originals_census(all_ir, ctx);
                log::debug!(target: "planb", "B0b: {c:?}");
                // B0c: SC2c's factories and refusals, by what could reach
                // the refused.
                let c =
                    transforms::inlined_slices::creation_factory_census(all_ir, ctx, &sc2c_outcome);
                log::debug!(target: "planb", "B0c: {c:?}");
                // B1a: each creation site's slice, or why it has none.
                let c = transforms::inlined_slices::slice_census(all_ir, ctx);
                log::debug!(target: "planb", "B1a: {c:?}");
                // B1b: whether the copies of each helper match.
                let (b, c) = transforms::inlined_slices::slice_comparison(all_ir, ctx);
                log::debug!(target: "planb", "B1b: {b:?}; matched share {:.3}", b.matched_share());
                // B1c: the same with arguments and result abstracted.
                log::debug!(target: "planb", "B1c: {c:?}; matched share {:.3}", c.matched_share());
            }
        }
        t.end();
        timing::top(file);
    }

    // The wrapper statements that must survive its body being replaced: the
    // stores that hand a parameter, the receiver or `arguments` to an
    // environment slot (an async method's `self = this`). Everything else a
    // wrapper does is bookkeeping (zeroing the status and label slots) or the
    // return of the generator object itself, both of which the replacement
    // supersedes.
    fn parameter_captures(body: &[Statement]) -> Vec<Statement> {
        use crate::ir::{AssignTarget, Expression, Value};
        let from_caller = |e: &Expression| match e {
            Expression::Value(Value::Parameter(_) | Value::This | Value::Arguments) => true,
            Expression::Value(Value::Binding(crate::ir::Binding::Variable(v))) => v == "arguments",
            e => super::generator_wrapper::is_rest_parameter(e),
        };
        body.iter()
            .filter(|stmt| {
                matches!(
                    stmt,
                    Statement::Assign {
                        target: AssignTarget::Binding(_),
                        value,
                    } if from_caller(value)
                )
            })
            .cloned()
            .collect()
    }

    // Whether `body` ever reads `binding`. A capture the replacement body never
    // looks at is not a link between the two, it is a store to a name the output
    // does not otherwise mention, so keeping it would add the very kind of line
    // this change exists to remove.
    fn body_reads_binding(body: &[Statement], binding: &crate::ir::Binding) -> bool {
        use crate::ir::{Expression, Value, Visitor};
        struct Find<'a> {
            want: &'a crate::ir::Binding,
            found: bool,
        }
        impl<'a, 'b> Visitor<'b> for Find<'a> {
            fn visit_expression(&mut self, expr: &'b Expression) {
                if let Expression::Value(Value::Binding(b)) = expr {
                    if b == self.want {
                        self.found = true;
                    }
                }
                self.walk_expression(expr);
            }
        }
        let mut find = Find {
            want: binding,
            found: false,
        };
        for stmt in body {
            find.visit_statement(stmt);
        }
        find.found
    }

    // Drop a store whose source is a name this body never writes and never
    // mentions again.
    //
    // A generator carries its scope in an environment, and capturing one reads
    // `StoreToEnvironment parent, slot, thisEnv`. The environment creation itself
    // has no JavaScript form and emits nothing, so the register naming it is never
    // defined and the store came out as `closure_0 = tmp2`, which stops the module
    // at that line. Suppressing the store in the builder was tried and removed 64
    // string literals and 629 property accesses from the reference bundle: later
    // passes read it. Removing it here, once the body is rebuilt and self
    // contained, is the narrow form.
    //
    // The condition is structural rather than by name, and it has to hold at both
    // ends. The source is never assigned in this body and is mentioned nowhere
    // else in it, and the target is never read in it either. Testing only the
    // source deleted the resume value of an await, because a parameter is written
    // by the call and not by a statement: `closure_130_3 = value` looked like a
    // read of nothing and was in fact the blob id the next line returns.
    fn drop_stores_from_undefined_sources(body: Vec<Statement>) -> Vec<Statement> {
        use crate::ir::{AssignTarget, Binding, Expression, Value, Visitor};
        use std::collections::{HashMap, HashSet};

        struct Scan {
            assigned: HashSet<Binding>,
            reads: HashMap<Binding, usize>,
        }
        impl<'b> Visitor<'b> for Scan {
            fn visit_assign_target(&mut self, t: &'b AssignTarget) {
                if let AssignTarget::Binding(b) = t {
                    self.assigned.insert(b.clone());
                }
                self.walk_assign_target(t);
            }
            fn visit_statement(&mut self, st: &'b Statement) {
                if let Statement::Let { name, .. } = st {
                    self.assigned.insert(Binding::Variable(name.clone()));
                }
                self.walk_statement(st);
            }
            fn visit_expression(&mut self, e: &'b Expression) {
                if let Expression::Value(Value::Binding(b)) = e {
                    *self.reads.entry(b.clone()).or_insert(0) += 1;
                }
                self.walk_expression(e);
            }
        }

        let mut scan = Scan {
            assigned: HashSet::new(),
            reads: HashMap::new(),
        };
        for st in &body {
            scan.visit_statement(st);
        }

        let doomed = |st: &Statement| -> bool {
            let Statement::Assign {
                target: AssignTarget::Binding(dst),
                value: Expression::Value(Value::Binding(src)),
            } = st
            else {
                return false;
            };
            let source_is_undefined =
                !scan.assigned.contains(src) && scan.reads.get(src).copied().unwrap_or(0) == 1;
            let target_is_unread = scan.reads.get(dst).copied().unwrap_or(0) == 0;
            source_is_undefined && target_is_unread
        };

        fn strip(body: Vec<Statement>, doomed: &impl Fn(&Statement) -> bool) -> Vec<Statement> {
            body.into_iter()
                .filter(|st| !doomed(st))
                .map(|st| crate::ir::map_nested_bodies(st, |inner| strip(inner, doomed)))
                .collect()
        }
        strip(body, &doomed)
    }

    // A machine that does not lift is printed as what the bytecode does: its
    // wrapper hands the step function to `CreateGenerator`, whose `next`,
    // `throw` and `return` call it with 0, 1 and 2 and return its `{ value,
    // done }` as is. So the creation reads `HermesBuiltin.createGenerator(step)`
    // with `step` a plain function, the way an unlowered async body reads
    // `HermesBuiltin.spawnAsync(...)`; as `(function* step() {...})()` it was a
    // real generator that returned the step's result object once. A function
    // W15 unwrapped into the wrapper's body gets its own back and is not
    // `async`: its `spawnAsync` call is what drives the machine.
    fn keep_raw_machines(
        all_ir: &mut BTreeMap<u32, Vec<Statement>>,
        closure_ctx: &mut ClosureContext,
        param_names: &mut BTreeMap<u32, Vec<Option<String>>>,
        async_originals: &async_detection::Unwrapped,
        raw: &[(u32, u32)],
    ) {
        use crate::ir::{Expression, MutVisitor, SlotRef, Value};
        struct Create(u32);
        impl MutVisitor for Create {
            fn visit_expression(&mut self, e: &mut Expression) {
                if let Expression::Call { callee, arguments } = e {
                    let plain_args = arguments.iter().all(|a| {
                        matches!(
                            a,
                            Expression::Value(
                                Value::Constant(crate::ir::Constant::Undefined) | Value::This
                            )
                        )
                    });
                    if let Expression::Function {
                        id,
                        is_generator: true,
                        ..
                    } = callee.as_ref()
                    {
                        if id.0 == self.0 && plain_args {
                            let mut step = callee.as_ref().clone();
                            if let Expression::Function {
                                is_generator,
                                is_async,
                                ..
                            } = &mut step
                            {
                                *is_generator = false;
                                *is_async = false;
                            }
                            *e = Expression::Call {
                                callee: Box::new(Expression::member(
                                    Expression::Value(Value::Binding(
                                        crate::ir::Binding::Variable(crate::ir::Var::free(
                                            "HermesBuiltin",
                                        )),
                                    )),
                                    "createGenerator",
                                )),
                                arguments: vec![step],
                            };
                            return;
                        }
                    }
                }
                self.walk_expression(e);
            }
        }
        // A function W15 unwrapped is not the machine's wrapper: its body was
        // a copy of the wrapper's, and it gets its own back (`spawnAsync(…)`)
        // before anything is moved to the wrapper proper.
        let mut caught_up = 0usize;
        for &(fid, inner) in raw {
            if let Some(original) = async_originals.get(&fid) {
                // Kept aside at W15, the body missed W16 to W16a3.
                let body = catch_up_w16(original.body.clone());
                if body != original.body {
                    caught_up += 1;
                    log::trace!(target: "slots", "F{fid}: restored body changed by W16-W16a3");
                }
                all_ir.insert(fid, body);
                crate::analysis::closure::stamps::restored(fid);
                // The scopes W15 re-owned go back to the function whose
                // body this was not.
                if original.from != fid {
                    closure_ctx.block_function.remove(&original.from);
                    for &id in &original.rehomed {
                        closure_ctx.block_function.insert(id, original.from);
                        closure_ctx
                            .block_index
                            .retain(|&(f, _), v| !(f == fid && *v == id));
                    }
                }
                match &original.params {
                    Some(p) => param_names.insert(fid, p.clone()),
                    None => param_names.remove(&fid),
                };
                closure_ctx.async_functions.remove(&fid);
                closure_ctx.declared_by.remove(&fid);
                closure_ctx.generator_functions.remove(&inner);
                closure_ctx.async_functions.remove(&inner);
            }
        }
        if !raw.is_empty() {
            log::debug!(target: "slots", "W16b restored {caught_up} bodies W16-W16a3 would change");
        }
        // The environment a machine builds on its first step is parked in its
        // wrapper's slot and lives as long as the generator: its slots (a loop
        // counter across yields) are the wrapper's variables. Declared in the
        // step, they restarted each call. The scope is rehomed to the wrapper
        // and marked parked (`ClosureContext::parked_scopes`), so its slots
        // keep their own stamps, are captures in the step and every closure
        // the step creates, and the wrapper binds each one (S3.2b).
        let mut moved_to: BTreeMap<u32, (u32, u32)> = BTreeMap::new();
        for &(fid, inner) in raw {
            if async_originals.contains_key(&fid) {
                continue;
            }
            for (k, scope) in closure_ctx
                .rehome_block_scopes(inner, fid)
                .into_iter()
                .enumerate()
            {
                moved_to.insert(scope, (fid, k as u32));
                closure_ctx.parked_scopes.insert(scope);
            }
            closure_ctx.generator_functions.remove(&inner);
            closure_ctx.async_functions.remove(&inner);
            closure_ctx.async_functions.remove(&fid);
            if let Some(body) = all_ir.get_mut(&fid) {
                Create(inner).visit_statement_list(body);
            }
        }
        if moved_to.is_empty() {
            return;
        }
        // One binding per slot here; the other names a slot goes by by the
        // time it renders are bound then (`bind_parked_slots`).
        let mut bound: BTreeMap<u32, BTreeMap<SlotRef, String>> = BTreeMap::new();
        for stmts in all_ir.values() {
            for (name, slot) in crate::analysis::closure::stamps::var_refs(stmts) {
                let Some(slot) = slot else { continue };
                let Some(&(fid, _)) = moved_to.get(&slot.owner) else {
                    continue;
                };
                bound
                    .entry(fid)
                    .or_default()
                    .entry(slot)
                    .or_insert_with(|| name.to_string());
            }
        }
        for (fid, slots) in bound {
            if let Some(body) = all_ir.get_mut(&fid) {
                let lets = slots.into_iter().map(|(slot, name)| Statement::Let {
                    name: crate::ir::Var {
                        name,
                        slot: Some(slot),
                        local: None,
                    },
                    value: Expression::Value(Value::Constant(crate::ir::Constant::Undefined)),
                    kind: crate::ir::VarKind::Let,
                });
                body.splice(0..0, lets);
            }
        }
    }

    // A body's own local named like a variable of an enclosing scope the same
    // body reads (I2 CaptureAndLocal, 4 850 on Discord; `obj` alone 2 140):
    // the slot's name comes from the owner's local and reaches its readers when
    // closures are resolved, whatever the reader already calls its own
    // temporaries. Printed as is, the local is not declared (the name is taken)
    // and its writes land in the outer variable: `consoleTablePolyfill`'s
    // `obj = {}` replaced the console's level table it reads as `obj.info`.
    // The local is the body's alone (a nested function reaches a variable of
    // this body through a slot, stamped), so it takes a fresh name.
    //
    // A local stored into the slot of its spelling is left to merge with it
    // (`items = [..]; <slot items> = items`), but for one the slot is read
    // beside: `rest = [f, rest]` is `items[1] = <slot items>` before that
    // store, and merged the list held itself. That is settled in the first
    // call, before W13 drops the store, and so is a local that one name with
    // the outer variable would print wrong (`merged_locals`).
    fn separate_locals_from_captures(
        all_ir: &mut BTreeMap<u32, Vec<Statement>>,
        ctx: &ClosureContext,
        when: Separate,
    ) {
        use crate::ir::{AssignTarget, Binding, Expression, MutVisitor, Value, Var, Visitor};
        use std::collections::{HashMap, HashSet};
        #[derive(Default)]
        struct Use {
            captured: bool,
            // Captured off the chain.
            off_chain: bool,
            plain_write: bool,
        }
        struct Scan<'c> {
            ctx: &'c ClosureContext,
            // The scopes enclosing the body: a slot of one of them (or of a
            // block scope one of them built) is a capture. A block's builder
            // need not be among them itself: the chain can go from the block
            // to the builder's own parent (react-dom's `(function () { … })()`
            // around everything it declares). Any other stamp
            // (the body's own scopes, or the machine a generator wrapper took
            // its body from) is the body's variable, whose plain references
            // only lost their stamp.
            ancestors: HashSet<u32>,
            own: HashSet<u32>,
            // Scopes the body reads through a closure, off its chain.
            off_chain: HashSet<u32>,
            uses: HashMap<String, Use>,
        }
        impl Scan<'_> {
            fn note(&mut self, v: &Var, write: bool) {
                let u = self.uses.entry(v.name.clone()).or_default();
                match v.slot {
                    Some(s) if self.off_chain.contains(&s.owner) => {
                        u.captured = true;
                        u.off_chain = true;
                    }
                    Some(s)
                        if !self.own.contains(&s.owner)
                            && (self.ancestors.contains(&s.owner)
                                || self.ancestors.contains(&self.ctx.scope_function(s.owner))) =>
                    {
                        u.captured = true
                    }
                    Some(_) => {}
                    None => u.plain_write |= write,
                }
            }
        }
        impl<'a> Visitor<'a> for Scan<'_> {
            fn visit_var(&mut self, v: &'a Var, at: VarAt) {
                if at != VarAt::Class {
                    self.note(v, at != VarAt::Read);
                }
            }
        }
        // The locals written, then a slot of the name read, then stored there.
        #[derive(Default)]
        struct Beside {
            written: HashSet<String>,
            read: HashSet<String>,
            found: HashSet<String>,
        }
        impl<'a> Visitor<'a> for Beside {
            fn visit_statement(&mut self, s: &'a Statement) {
                let (target, value) = match s {
                    Statement::Let { name, value, .. } => (name, value),
                    Statement::Assign {
                        target: AssignTarget::Binding(Binding::Variable(v)),
                        value,
                    } => (v, value),
                    _ => return self.walk_statement(s),
                };
                self.visit_expression(value);
                if target.slot.is_none() {
                    self.written.insert(target.name.clone());
                    self.read.remove(&target.name);
                    return;
                }
                let own = matches!(value, Expression::Value(Value::Binding(Binding::Variable(v)))
                    if v.slot.is_none() && v.name == target.name);
                if own && self.read.contains(&target.name) {
                    self.found.insert(target.name.clone());
                }
                self.written.remove(&target.name);
                self.read.remove(&target.name);
            }
            fn visit_expression(&mut self, e: &'a Expression) {
                if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                    if v.slot.is_some() && self.written.contains(&v.name) {
                        self.read.insert(v.name.clone());
                    }
                }
                self.walk_expression(e);
            }
        }
        struct Rename<'r>(&'r HashMap<String, String>);
        impl Rename<'_> {
            fn var(&self, v: &mut Var) {
                if v.slot.is_none() {
                    if let Some(n) = self.0.get(&v.name) {
                        v.name = n.clone();
                    }
                }
            }
        }
        impl MutVisitor for Rename<'_> {
            fn visit_var(&mut self, v: &mut Var, at: VarAt) {
                if at != VarAt::Class {
                    self.var(v);
                }
            }
        }
        use rayon::prelude::*;
        let mut bodies: Vec<_> = all_ir.iter_mut().collect();
        bodies.par_iter_mut().for_each(|(&fid, body)| {
            let off_chain: HashSet<u32> = ctx
                .off_chain_reads
                .get(&fid)
                .into_iter()
                .flatten()
                .filter_map(|&r| ctx.known_scope_id(r))
                .collect();
            let mut beside = Beside::default();
            let mut merging = HashSet::new();
            if when == Separate::BeforeInlining {
                for s in body.iter() {
                    beside.visit_statement(s);
                }
                merging = super::merged_locals::merging_locals(body, &ctx.may_change(fid, body));
            }
            let mut scan = Scan {
                ctx,
                ancestors: ctx.ancestors_of(fid).into_iter().collect(),
                own: crate::analysis::closure::stamps::own_scopes(ctx, fid),
                off_chain,
                uses: HashMap::new(),
            };
            for s in body.iter() {
                scan.visit_statement(s);
            }
            // In name order: fresh names are handed out in turn, and the map's
            // order changes from run to run (`obj` and `obj2` of one body
            // took `obj285` by turns).
            let mut clashing: Vec<String> = scan
                .uses
                .iter()
                .filter(|(n, u)| {
                    let merges = !u.off_chain && merging.contains(*n);
                    u.captured && u.plain_write && !merges || beside.found.contains(*n)
                })
                .map(|(n, _)| n.clone())
                .collect();
            clashing.sort();
            if clashing.is_empty() {
                return;
            }
            let mut used: HashSet<String> = scan.uses.keys().cloned().collect();
            let mut renames: HashMap<String, String> = HashMap::new();
            for name in clashing {
                let mut k = 2;
                let fresh = loop {
                    let candidate = format!("{name}{k}");
                    if !used.contains(&candidate) {
                        break candidate;
                    }
                    k += 1;
                };
                used.insert(fresh.clone());
                renames.insert(name, fresh);
            }
            Rename(&renames).visit_statement_list(body);
        });
    }

    // A wrapper that stays is a plain function: it runs its generator's prologue and
    // hands the generator back. A v98 one passes the parameters through its environment
    // and drops the machine's status and label here, now that it is lifted; a v96 one is
    // made as a generator closure, and `CreateGenerator` passes its call's arguments on.
    fn keep_stepping_wrappers(
        all_ir: &mut BTreeMap<u32, Vec<Statement>>,
        closure_ctx: &mut ClosureContext,
        stepping: &BTreeMap<u32, u32>,
    ) {
        use crate::ir::MutVisitor;
        if stepping.is_empty() {
            return;
        }
        for (&fid, &inner) in stepping {
            closure_ctx.generator_functions.remove(&fid);
            let own = crate::analysis::closure::stamps::own_scopes(closure_ctx, fid);
            let Some(body) = all_ir.get_mut(&fid) else {
                continue;
            };
            let kept = (body.iter())
                .filter(|s| !matches!(s, Statement::Comment(_)))
                .count();
            // `const g = (function*(){…})(); g.next(); return g;`, no environment filled.
            if kept == 3 {
                Pass(inner).visit_statement_list(body);
            } else {
                *body = drop_unread_bookkeeping(std::mem::take(body), &own);
            }
        }
        for body in all_ir.values_mut() {
            Plain(stepping).visit_statement_list(body);
        }
    }

    // A function that works before it returns the generator it makes is a plain
    // function: as `function*` it gave its caller the generator only as its return
    // value, and yielded nothing. An `async` one's result is the same either way.
    fn keep_making_wrappers(
        all_ir: &mut BTreeMap<u32, Vec<Statement>>,
        closure_ctx: &mut ClosureContext,
        making: &BTreeMap<u32, u32>,
    ) {
        use crate::ir::MutVisitor;
        for (&fid, &inner) in making {
            log::trace!(target: "genlift", "F{fid} makes F{inner} last, async {}", closure_ctx.is_async(fid));
            let reads = all_ir.get(&inner).is_some_and(|b| reads_its_call(b));
            if let Some(body) = all_ir.get_mut(&fid).filter(|_| reads) {
                Pass(inner).visit_statement_list(body);
            }
        }
        let plain: BTreeMap<u32, u32> = making
            .iter()
            .filter(|(&f, _)| !closure_ctx.is_async(f))
            .map(|(&f, &g)| (f, g))
            .collect();
        if plain.is_empty() {
            return;
        }
        for fid in plain.keys() {
            closure_ctx.generator_functions.remove(fid);
        }
        for body in all_ir.values_mut() {
            Plain(&plain).visit_statement_list(body);
        }
    }

    // See STAGE W16b. Replace each generator wrapper's body with the inner
    // generator body it merely creates and returns.
    pub(super) fn collapse_generator_wrappers(
        all_ir: &mut BTreeMap<u32, Vec<Statement>>,
        closure_ctx: &mut ClosureContext,
        param_names: &mut BTreeMap<u32, Vec<Option<String>>>,
        async_originals: &async_detection::Unwrapped,
    ) {
        // Names each function's nested functions still read: never dropped as
        // dead by the cleanups below.
        let tt = crate::pipeline::timing::start("W16b/ descendant names");
        let mut captured = transforms::names_used_by_descendants_in(all_ir, Some(closure_ctx));
        // A wrapper is any function whose body merely returns a generator object
        // created via CreateGenerator (`return (function*(){...})()` or bare
        // `return function*(){...}`, after env-slot init). The wrapper itself is
        // often a plain CreateClosure (not CreateGeneratorClosure); detecting by
        // shape, not by the is_generator flag on the wrapper, is required.
        // `generator_wrapper_target` only matches Function{is_generator:true}, so
        // the inner is a generator even if analysis missed marking it earlier.
        tt.end();
        let tt = crate::pipeline::timing::start("W16b/ scan wrappers");
        let mut replacements: Vec<(u32, u32, Vec<Statement>)> = Vec::new();
        // Machines lifted and left raw, by kind and reason (GENERATOR_LIFT_PLAN.md G0).
        let mut genlift: std::collections::BTreeMap<String, u32> = Default::default();
        let mut raw: Vec<(u32, u32)> = Vec::new();
        // Wrappers that step their generator once, past a parameter prologue:
        // the machine's first suspend is that step's, not the source's.
        let mut stepped_once: std::collections::HashSet<u32> = Default::default();
        // Generators v96 makes in a function that does more than that.
        let mut making: BTreeMap<u32, u32> = BTreeMap::new();
        // The wrappers that stay, by their generator.
        let mut stepping: BTreeMap<u32, u32> = BTreeMap::new();
        for (&fid, body) in all_ir.iter() {
            if let Some(inner) = generator_wrapper_target(body) {
                let stepped = generator_wrapper_steps_once(body);
                if stepped {
                    stepped_once.insert(fid);
                }
                // A prologue that acts runs at the call: the wrapper stays as it is,
                // stepping a generator of its own.
                let mut acts = stepped
                    && !(closure_ctx.is_async(fid) || closure_ctx.is_async(inner))
                    && all_ir
                        .get(&inner)
                        .is_some_and(|b| transforms::prologue_acts(b));
                // A v98 machine that will not lift stays apart from its
                // wrapper. Its status and label live in the wrapper's
                // environment, kept from one call of the machine to the next;
                // moved into the wrapper they became locals the machine
                // declared afresh on every call (`let c0; if (c0 === 2)`),
                // 1 750 of them on Discord.
                let stays_raw = all_ir.get(&inner).is_some_and(|b| {
                    if !transforms::is_generator_state_machine_v98(b) {
                        return false;
                    }
                    // Every machine is decided here, so the census is kept
                    // here: by kind and, for one that stays raw, why
                    // (GENERATOR_LIFT_PLAN.md G0).
                    let async_ = closure_ctx.is_async(fid) || closure_ctx.is_async(inner);
                    let kind = if async_ { "async" } else { "generator" };
                    match transforms::lift_generator_v98(b) {
                        Ok(lifted) => {
                            acts = stepped && !async_ && transforms::prologue_acts(&lifted);
                            *genlift.entry(format!("{kind}: lifted")).or_default() += 1;
                            false
                        }
                        Err(why) => {
                            log::trace!(target: "genlift", "F{inner} ({kind}) bail: {why}");
                            *genlift.entry(format!("{kind}: {why}")).or_default() += 1;
                            true
                        }
                    }
                });
                if inner != fid && stays_raw {
                    raw.push((fid, inner));
                } else if acts {
                    log::trace!(target: "genlift", "F{fid} keeps its wrapper: F{inner}'s prologue acts");
                    stepping.insert(fid, inner);
                } else if inner != fid && all_ir.contains_key(&inner) {
                    replacements.push((fid, inner, Self::parameter_captures(body)));
                }
            } else if closure_ctx.is_generator(fid) {
                if let Some(inner) = generator_made_last(body).filter(|&g| g != fid) {
                    making.insert(fid, inner);
                }
            }
        }
        // A factory that returns a generator *function* (`function make() {
        // return gen; }` with `function* gen`) has the same shape as a wrapper
        // that returns a generator object, but its inner is itself a wrapper.
        // Collapsing both moved `gen`'s wrapper body into `make` and then
        // removed `gen`, so the state machine was lost. Only the innermost link
        // of a chain is a real wrapper.
        let wrappers: std::collections::HashSet<u32> =
            replacements.iter().map(|(fid, _, _)| *fid).collect();
        replacements.retain(|(_, inner, _)| !wrappers.contains(inner));
        Self::keep_stepping_wrappers(all_ir, closure_ctx, &stepping);
        Self::keep_making_wrappers(all_ir, closure_ctx, &making);
        tt.end();
        let tt = crate::pipeline::timing::start("W16b/ keep raw machines");
        Self::keep_raw_machines(all_ir, closure_ctx, param_names, async_originals, &raw);
        crate::analysis::closure::stamps::report("after W16b-raw", all_ir, Some(closure_ctx));
        // Parameter captures held back from each collapsed wrapper, re-attached
        // once the state machine has been lifted.
        tt.end();
        let tt = crate::pipeline::timing::start("W16b/ collapse");
        let mut wrapper_captures: BTreeMap<u32, Vec<Statement>> = BTreeMap::new();
        let mut collapsed: BTreeMap<u32, u32> = BTreeMap::new();
        for (fid, inner, captures) in replacements {
            if let Some(inner_body) = all_ir.get(&inner).cloned() {
                // The wrapper's body goes away, but the stores that put its
                // parameters into the environment the generator reads are the only
                // link between the two. Dropping them left the body awaiting a slot
                // nothing ever wrote (`Promise.resolve(closure_0)` for a parameter
                // named `x`), which is a lost argument, not just a lost name.
                // Keep only what the replacement body actually reads. The
                // reconstruction below rebuilds the body from the state machine
                // dispatch, so these are re-attached there rather than here.
                let captures: Vec<Statement> = captures
                    .into_iter()
                    .filter(|stmt| match stmt {
                        Statement::Assign {
                            target: crate::ir::AssignTarget::Binding(b),
                            ..
                        } => Self::body_reads_binding(&inner_body, b),
                        _ => false,
                    })
                    .collect();
                if !captures.is_empty() {
                    wrapper_captures.insert(fid, captures);
                }
                // The wrapper's parameter names were checked against its own
                // body; they now render with the inner one, whose locals may
                // hold the same name (`function* f(items) { items = []; ... }`).
                if let Some(names) = param_names.get_mut(&fid) {
                    crate::pipeline::clear_param_names_taken_by_locals(fid, names, &inner_body);
                }
                all_ir.insert(fid, inner_body);
                crate::analysis::closure::stamps::replaced_by(fid, inner);
                // Both ends are generators: wrapper becomes the callable function*,
                // inner was the CreateGenerator body (state machine / yields).
                closure_ctx.mark_generator(fid);
                closure_ctx.mark_generator(inner);
                // The inner body now lives in the wrapper; drop the standalone copy
                // so it is not also emitted as an orphan function.
                all_ir.remove(&inner);
                closure_ctx.rehome_block_scopes(inner, fid);
                collapsed.insert(inner, fid);
            }
        }
        tt.end();
        let tt = crate::pipeline::timing::start("W16b/ adopt collapsed");
        adopt_collapsed_machines(all_ir, &collapsed, closure_ctx);
        // What the closures of a collapsed body read stays bound in the wrapper
        // that holds the body now.
        for (inner, &wrapper) in &collapsed {
            if let Some(names) = captured.get(inner).cloned() {
                captured.entry(wrapper).or_default().extend(names);
            }
        }
        crate::analysis::closure::stamps::report("after W16b-col", all_ir, Some(closure_ctx));
        // The wrapper collapse above just marked new generators, and W14 marked the
        // wrappers async. Propagate now so a generator whose parent is async is
        // known to be async BEFORE the reconstruction loop below, which is what
        // decides whether its `yield`s become `await`s.
        closure_ctx.propagate_async_to_generators();

        // STAGE W16c: Reconstruct HBC >=97 generator state machines into flat
        // `yield` bodies. v97 removed the generator opcodes; `function*` is now a
        // desugared switch over status/label env slots. The recognizer is
        // conservative, it returns the body unchanged on any shape mismatch.
        tt.end();
        let tt = crate::pipeline::timing::start("W16b/ W16c reconstruct");
        let gen_ids: Vec<u32> = all_ir
            .keys()
            .copied()
            .filter(|fid| closure_ctx.is_generator(*fid))
            .collect();
        for fid in gen_ids {
            if let Some(body) = all_ir.remove(&fid) {
                // A wrapper that was collapsed into this body held the stores
                // that hand its parameters to the environment the machine reads.
                // They go back on the front here, after the lift, because the
                // lift rebuilds the body from the dispatch and would drop
                // anything sitting in front of it.
                let captures = wrapper_captures.remove(&fid).unwrap_or_default();
                let prepend = |body: Vec<Statement>| -> Vec<Statement> {
                    if captures.is_empty() {
                        return body;
                    }
                    let mut merged = captures.clone();
                    merged.extend(body);
                    merged
                };
                let Some(lifted) = transforms::try_reconstruct_generator_v98(&body) else {
                    // The machine did not lift, so it stays exactly as decoded.
                    // The cleanup below reads data flow to decide what is dead,
                    // and in a raw resume machine the flow runs through the label
                    // and status slots, which those passes cannot follow: they
                    // then delete live code. That is how the header build in
                    // `piloteAuthHeaders`, `Bearer ` and `x-refresh-token`
                    // included, disappeared from the output while still being
                    // present in the per function decompile of the same body.
                    // A body the CFG lift (G2) already flattened has its
                    // suspends; only a machine still raw keeps every one.
                    let mut body = body;
                    if stepped_once.contains(&fid)
                        && !transforms::is_generator_state_machine_v98(&body)
                    {
                        transforms::drop_initial_suspend(&mut body);
                    }
                    all_ir.insert(fid, prepend(body));
                    continue;
                };
                let mut lifted = lifted;
                if stepped_once.contains(&fid) {
                    transforms::drop_initial_suspend(&mut lifted);
                }
                let mut body = prepend(lifted);
                // Reconstruct runs after the W14 yield→await pass, so a v98
                // machine that just became `yield` still needs the async rewrite.
                // An async generator's body (it delegates) stays a generator.
                if closure_ctx.is_async(fid) && async_detection::delegates(&body) {
                    closure_ctx.unmark_async(fid);
                }
                if closure_ctx.is_async(fid) {
                    body = convert_yields_to_awaits(body);
                }
                // Flat body: inline `obj2 = {login}; obj1.body = obj2` then
                // fold placeholder members into the literal, then drop the
                // leftover state-machine temps (`c1 = tmp3`, `dependencyMap = 0`).
                let none = std::collections::HashSet::new();
                let keep = captured.get(&fid).unwrap_or(&none);
                let changing = closure_ctx.may_change(fid, &body);
                body = transforms::inline_named_variables_keeping(body, keep, &changing);
                transforms::fold_slot_index_fills(&mut body, &changing);
                let changing = closure_ctx.may_change(fid, &body);
                body = transforms::inline_named_variables_keeping(body, keep, &changing);
                transforms::fold_slot_index_fills(&mut body, &changing);
                body = transforms::remove_dead_temp_bindings_keeping(body, keep, keep);
                body = transforms::eliminate_dead_stores(body, keep);
                let own = crate::analysis::closure::stamps::own_scopes(closure_ctx, fid);
                body = drop_unread_bookkeeping(body, &own);
                body = Self::drop_stores_from_undefined_sources(body);
                body = drop_duplicate_bare_requires(body);
                all_ir.insert(fid, body);
            }
        }
        if !genlift.is_empty() {
            log::debug!(target: "genlift", "census: {genlift:?}");
        }
        crate::analysis::closure::stamps::report("after W16c", all_ir, Some(closure_ctx));

        // W14 ran before reconstruct, so v98 machines had no `yield` yet and
        // detect may have missed `asyncGeneratorStep(undefined, function*(){})`.
        // Re-scan and convert now that bodies are flat.
        tt.end();
        let tt = crate::pipeline::timing::start("W16b/ async rescans");
        let async_ids = async_detection::detect_async_generator_wrappers(all_ir, closure_ctx);
        for func_id in &async_ids {
            closure_ctx.mark_async(*func_id);
        }
        // A raw machine's wrapper is what `spawnAsync` is handed, which the
        // scan takes for an async helper's body; it returns the generator
        // object that call drives, so it stays a plain function.
        for (fid, inner) in &raw {
            closure_ctx.async_functions.remove(fid);
            closure_ctx.async_functions.remove(inner);
        }
        // Every async function renders as `async function`, never `async
        // function*` (Hermes has no async generators; Babel lowers them), so a
        // `yield` left in one does not parse. Bodies reach an async function by
        // several routes: W14's detection, the wrapper unwrap, the generator
        // wrapper collapse above, each converting only what it recognised. A
        // v96 wrapper around a helper imported without a name
        // (`_mod47.default(function*(){})`) slipped through all three.
        let async_fids: Vec<u32> = all_ir
            .keys()
            .copied()
            .filter(|&f| closure_ctx.is_async(f))
            .collect();
        for func_id in async_fids {
            if let Some(body) = all_ir.remove(&func_id) {
                if async_detection::delegates(&body) {
                    closure_ctx.unmark_async(func_id);
                    all_ir.insert(func_id, body);
                    continue;
                }
                all_ir.insert(func_id, convert_yields_to_awaits(body));
            }
        }
        async_detection::strip_redundant_async_helpers(all_ir, closure_ctx);
        let n = async_detection::drop_babel_helpers(all_ir, closure_ctx);
        log::debug!("[pipeline] asyncToGenerator calls dropped: {n}");
        let raw: std::collections::HashSet<u32> = raw.iter().flat_map(|&(f, g)| [f, g]).collect();
        async_detection::fold_async_generators(all_ir, closure_ctx, param_names, &raw);

        // STAGE W16d: Reconstruct HBC >=97 array destructuring from the flat
        // iterator protocol (after the cleanup-handler skip un-nests it). The
        // matcher is conservative, it only rewrites a recognized `iter =
        // src[Symbol.iterator](); ...advances/binds...; iter.return()` block.
        tt.end();
        let tt = crate::pipeline::timing::start("W16b/ W16d destructuring, short circuits");
        {
            use rayon::prelude::*;
            let mut bodies: Vec<&mut Vec<Statement>> = all_ir.values_mut().collect();
            bodies.par_iter_mut().for_each(|stmts| {
                let body = std::mem::take(*stmts);
                // Two lowerings reach here. Hermes emits the flat iterator protocol
                // for source that still had `[a, b] = src`, while Babel had already
                // rewritten its own inputs into a runtime helper call. A bundle
                // built through Babel carries both.
                let body = transforms::reconstruct_v98_array_destructuring(body);
                let body = transforms::reconstruct_babel_array_destructuring(body);
                // Short circuit folding also runs before naming, where the pattern
                // is still spelled in registers. Naming and the later transforms
                // introduce it again on named bindings, so it runs a second time
                // here, once every body is in its final form.
                **stmts = transforms::detect_short_circuit_logic(body);
            });
        }

        tt.end();
        let tt = crate::pipeline::timing::start("W16b/ W16i literals");
        // STAGE W16i: HBC >= 97 builds a literal whole, with placeholders, and
        // fills it as each value is computed, often inside a branch. Move each
        // literal down to the fills that complete it and fold them, in every
        // nested body, now that no generator machine is left to hide.
        let literals =
            |fid: u32, stmts: &mut Vec<Statement>| close_literals(closure_ctx, fid, stmts);
        let steps = {
            use rayon::prelude::*;
            let mut bodies: Vec<(&u32, &mut Vec<Statement>)> = all_ir.iter_mut().collect();
            bodies
                .par_iter_mut()
                .map(|(fid, stmts)| literals(**fid, stmts))
                .reduce(Default::default, |a, b| {
                    std::array::from_fn(|i| a[i] + b[i])
                })
        };
        for (name, took) in [
            "W16i/ sink to fills (summed over threads)",
            "W16i/ slot fills (summed over threads)",
            "W16i/ object folds (summed over threads)",
            "W16i/ array folds (summed over threads)",
            "W16i/ inner literals (summed over threads)",
        ]
        .into_iter()
        .zip(steps)
        {
            crate::pipeline::timing::record(name, took);
        }

        tt.end();
        let tt = crate::pipeline::timing::start("W16b/ W16e jsx");
        // STAGE W16e: JSX reconstruction on the fully-assembled, named IR. The
        // in-pipeline pass (F10) runs before object-literal reconstruction, so it
        // misses calls whose props object is materialized later; rerun here where
        // `jsx(Tag, {props, children})` is complete.
        let jsx = |fid: u32, stmts: &mut Vec<Statement>| {
            let mut steps = [std::time::Duration::ZERO; 3];
            let n = stmts.len();
            let at = std::time::Instant::now();
            let changing = closure_ctx.may_change(fid, stmts);
            *stmts =
                transforms::reconstruct_jsx_timed(std::mem::take(stmts), &changing, &mut steps);
            (steps, (at.elapsed(), fid, n))
        };
        let done: Vec<_> = {
            use rayon::prelude::*;
            let mut bodies: Vec<(&u32, &mut Vec<Statement>)> = all_ir.iter_mut().collect();
            bodies
                .par_iter_mut()
                .map(|(fid, stmts)| jsx(**fid, stmts))
                .collect()
        };
        let mut steps = [std::time::Duration::ZERO; 3];
        let mut slowest: Vec<(std::time::Duration, u32, usize)> = Vec::new();
        for (took, body) in done {
            for (total, t) in steps.iter_mut().zip(took) {
                *total += t;
            }
            if crate::pipeline::timing::per_function() {
                slowest.push(body);
            }
        }
        for (name, took) in [
            "W16e/ fold props (summed over threads)",
            "W16e/ props vars (summed over threads)",
            "W16e/ lower (summed over threads)",
        ]
        .into_iter()
        .zip(steps)
        {
            crate::pipeline::timing::record(name, took);
        }
        slowest.sort_by_key(|s| std::cmp::Reverse(s.0));
        for (took, fid, n) in slowest.iter().take(20) {
            log::trace!(target: "timing", "[timing]   W16e F{fid:<7} {n:>6} stmts {:>10.1}ms", took.as_secs_f64() * 1000.0);
        }
        crate::analysis::closure::stamps::report("after W16e", all_ir, Some(closure_ctx));

        tt.end();
        let tt = crate::pipeline::timing::start("W16b/ inlining");
        // Single-use `tmp = fn()` / `tmp = x.prop` created by the passes above
        // are still inlinable. Same rule as the earlier pass: one definition,
        // one use. No name is invented.
        {
            use rayon::prelude::*;
            let keys: Vec<u32> = all_ir.keys().copied().collect();
            let mut entries: Vec<(u32, Vec<Statement>)> = keys
                .into_iter()
                .filter_map(|id| all_ir.remove(&id).map(|s| (id, s)))
                .collect();
            let none = std::collections::HashSet::new();
            entries.par_iter_mut().for_each(|(id, stmts)| {
                let old = std::mem::take(stmts);
                let keep = captured.get(id).unwrap_or(&none);
                let changing = closure_ctx.may_change(*id, &old);
                *stmts = transforms::inline_named_variables_keeping(old, keep, &changing);
            });
            for (id, stmts) in entries {
                all_ir.insert(id, stmts);
            }
        }

        tt.end();
    }

    pub(super) fn apply_post_ipa_transforms(
        all_ir: &mut BTreeMap<u32, Vec<Statement>>,
        closure_ctx: Option<&ClosureContext>,
    ) {
        use rayon::prelude::*;
        let mut bodies: Vec<(&u32, &mut Vec<Statement>)> = all_ir.iter_mut().collect();
        bodies.par_iter_mut().for_each(|(id, stmts)| {
            let body = std::mem::take(*stmts);
            **stmts = super::super::timing::each("W16 post-IPA transforms", **id, body, |mut b| {
                match closure_ctx {
                    Some(c) => {
                        let changing = c.may_change(**id, &b);
                        post_ipa_body(&mut b, &changing);
                    }
                    None => post_ipa_body(&mut b, &|_| true),
                }
                b
            });
        });
    }
}

// A literal that waited below a module load, in the functions whose loads W16h made reads
// of an import: `o = { w: this.w, s: null }; t = require(9); o.s = t.pick(x)`. What loads
// where the app has it is a call still, and keeps what it kept.
//
// In any function a method goes back to its call (`f = o.m; f.call(o, x)`): before, as a
// literal may wait for it, and after, where a literal held it up.
pub(super) fn close_literals_past_imports(
    all_ir: &mut BTreeMap<u32, Vec<Statement>>,
    closure_ctx: &ClosureContext,
    rewritten: &[u32],
    is_factory: &(impl Fn(u32) -> bool + Sync),
) {
    use rayon::prelude::*;
    let rewritten: std::collections::HashSet<u32> = rewritten.iter().copied().collect();
    let mut bodies: Vec<(&u32, &mut Vec<Statement>)> = all_ir.iter_mut().collect();
    bodies.par_iter_mut().for_each(|(fid, stmts)| {
        let back = |stmts: &mut Vec<Statement>| {
            let changing = closure_ctx.may_change(**fid, stmts);
            transforms::put_methods_back(stmts, is_factory(**fid), &changing)
        };
        if !back(stmts) && !rewritten.contains(fid) {
            return;
        }
        close_literals(closure_ctx, **fid, stmts);
        let changing = closure_ctx.may_change(**fid, stmts);
        **stmts = transforms::reconstruct_jsx(std::mem::take(*stmts), &changing);
        back(stmts);
    });
}

// W16i on one body: what each step took.
fn close_literals(
    closure_ctx: &ClosureContext,
    fid: u32,
    stmts: &mut Vec<Statement>,
) -> [std::time::Duration; 5] {
    let mut steps = [std::time::Duration::ZERO; 5];
    let old = std::mem::take(stmts);
    *stmts = crate::pipeline::timing::each("W16i literals", fid, old, |old| {
        let at = std::time::Instant::now();
        let changing = closure_ctx.may_change(fid, &old);
        let mut old = old;
        transforms::open_own_stores(&mut old);
        let mut s = transforms::sink_literals_to_fills(old, &changing);
        steps[0] += at.elapsed();
        let at = std::time::Instant::now();
        transforms::fold_slot_index_fills_nested(&mut s, &changing);
        steps[1] += at.elapsed();
        let at = std::time::Instant::now();
        let s = transforms::fold_object_literals(s, &changing);
        steps[2] += at.elapsed();
        let at = std::time::Instant::now();
        let mut s = transforms::fold_array_literals(s, &changing);
        steps[3] += at.elapsed();
        // One of these made inside another's: whole now, it goes where it is read,
        // and the store that reads it follows its literal. Each round is a level.
        let at = std::time::Instant::now();
        while transforms::put_literals_in_fills(&mut s, &changing) {
            s = transforms::sink_literals_to_fills(s, &changing);
            transforms::fold_slot_index_fills_nested(&mut s, &changing);
            s = transforms::fold_object_literals(s, &changing);
            s = transforms::fold_array_literals(s, &changing);
        }
        transforms::close_own_stores(&mut s);
        steps[4] += at.elapsed();
        s
    });
    steps
}

// The two times a body's locals are set apart from the variables it captures.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Separate {
    // Before W13, which compares variables by name.
    BeforeInlining,
    // After W16g: the clashes that the passes between have made.
    AfterHoisting,
}

// Those functions print without a `*`.
struct Plain<'a>(&'a BTreeMap<u32, u32>);
impl crate::ir::MutVisitor for Plain<'_> {
    fn visit_expression(&mut self, e: &mut crate::ir::Expression) {
        use crate::ir::Expression;
        if let Expression::Function {
            id, is_generator, ..
        } = e
        {
            *is_generator &= !self.0.contains_key(&id.0);
        }
        self.walk_expression(e);
    }
}
// `(function* () {…})()` is given the call's own `this` and arguments.
struct Pass(u32);
impl crate::ir::MutVisitor for Pass {
    fn visit_expression(&mut self, e: &mut crate::ir::Expression) {
        use crate::ir::{Expression, Value};
        if let Expression::Call { callee, arguments } = e {
            if matches!(callee.as_ref(), Expression::Function { id, .. } if id.0 == self.0) {
                let made = std::mem::replace(callee.as_mut(), Expression::Value(Value::Arguments));
                **callee = Expression::member(made, "apply");
                *arguments = vec![
                    Expression::Value(Value::This),
                    Expression::Value(Value::Arguments),
                ];
                return;
            }
        }
        self.walk_expression(e);
    }
}

// The per-body passes of W16 (see STAGE W16), each body on its own.
fn post_ipa_body(stmts: &mut Vec<Statement>, changing: transforms::Changing<'_>) {
    // Rename reserved JS keywords used as variable names (default → _default)
    transforms::rename_reserved_words(stmts);
    // Fold incremental object/array construction into literals
    transforms::fold_slot_index_fills(stmts, changing);
    let old = std::mem::take(stmts);
    *stmts = transforms::fold_object_literals(old, changing);
    let old = std::mem::take(stmts);
    *stmts = transforms::fold_array_literals(old, changing);
    // Spread calls the register-level pass could not see (W16).
    transforms::fold_named_spreads(stmts);
    // Simplify Babel arguments-to-array copy pattern
    let old = std::mem::take(stmts);
    *stmts = transforms::simplify_arguments_copy(old);
    // The Hermes builtins nothing above rebuilt, as the JavaScript they stand
    // for (rest, spread, apply, tagged templates, object checks).
    transforms::lower_hermes_builtins(stmts);
}

// What W16 to W16a3 do to one body, for a body that missed them: the
// wrapper's own body W15 kept aside, put back by `keep_raw_machines` after
// those stages ran (IDENTITY_PLAN.md A3 step 4a). W16's
// `restore_inlined_constructors` is left out: it needs every class in the
// program, and a restored wrapper only hands its arguments to `spawnAsync`.
fn catch_up_w16(stmts: Vec<Statement>) -> Vec<Statement> {
    let mut stmts = stmts;
    // Which captured variables a call sets is not known here.
    post_ipa_body(&mut stmts, &|_| true);
    let stmts = transforms::convert_while_true_loops(stmts);
    let stmts = transforms::fold_guarded_loops(stmts);
    transforms::reconstruct_jsx(stmts, &|_| true)
}

// After a collapse the machine's body is the wrapper's, but its variables are
// still stamped with the machine as owner, a function with no body now: to the
// wrapper they read as another function's slots (a local, whatever its
// closures did), and to the closures made in the body as slots of an owner
// that binds nothing, so they declared their own (`let session` in an arrow
// whose write had to reach the async function's `session`). The machine's
// scope is the wrapper's, as a raw machine's parked scope is (S3.2b): marked
// parked, held by the wrapper (`block_function`), its slots keep their stamps
// and the wrapper binds each one.
fn adopt_collapsed_machines(
    all_ir: &mut BTreeMap<u32, Vec<crate::ir::Statement>>,
    collapsed: &BTreeMap<u32, u32>,
    ctx: &mut ClosureContext,
) {
    use crate::ir::{Expression, SlotRef, Statement, Value};
    if collapsed.is_empty() {
        return;
    }
    for (&machine, &wrapper) in collapsed {
        ctx.parked_scopes.insert(machine);
        ctx.block_function.insert(machine, wrapper);
    }
    // One binding per slot here, as for a raw machine's parked scope.
    let mut bound: BTreeMap<u32, BTreeMap<SlotRef, String>> = BTreeMap::new();
    for stmts in all_ir.values() {
        for (name, slot) in crate::analysis::closure::stamps::var_refs(stmts) {
            let Some(slot) = slot else { continue };
            if let Some(&wrapper) = collapsed.get(&slot.owner) {
                bound
                    .entry(wrapper)
                    .or_default()
                    .entry(slot)
                    .or_insert_with(|| name.to_string());
            }
        }
    }
    for (wrapper, slots) in bound {
        if let Some(body) = all_ir.get_mut(&wrapper) {
            let lets = slots.into_iter().map(|(slot, name)| Statement::Let {
                name: crate::ir::Var {
                    name,
                    slot: Some(slot),
                    local: None,
                },
                value: Expression::Value(Value::Constant(crate::ir::Constant::Undefined)),
                kind: crate::ir::VarKind::Let,
            });
            body.splice(0..0, lets);
        }
    }
}

// Drop leftover state-machine bookkeeping that reconstruct no longer reads
// (`c1 = tmp3`, `dependencyMap = 0`). Only unread trivial copies/scalars.
// A protocol variable is a slot of the machine's own scopes (`own`: the
// function and the machine scopes collapsed into it) or a local; a store into
// another function's slot is never bookkeeping, whatever its spelling
// (IDENTITY_PLAN.md A3 step 4c). Reads are still counted by name, which only
// keeps more.
fn drop_unread_bookkeeping(
    stmts: Vec<crate::ir::Statement>,
    own: &std::collections::HashSet<u32>,
) -> Vec<crate::ir::Statement> {
    use crate::ir::{AssignTarget, Expression, Statement, Value, Visitor};
    use std::collections::HashMap;

    struct Reads<'a>(&'a mut HashMap<String, u32>);
    impl Visitor<'_> for Reads<'_> {
        fn visit_expression(&mut self, e: &Expression) {
            if let Expression::Value(Value::Binding(crate::ir::Binding::Variable(n))) = e {
                *self.0.entry(n.name.clone()).or_insert(0) += 1;
            }
            self.walk_expression(e);
        }
    }
    let mut reads = HashMap::new();
    {
        let mut c = Reads(&mut reads);
        for s in &stmts {
            c.visit_statement(s);
        }
    }
    stmts
        .into_iter()
        .filter(|stmt| match stmt {
            Statement::Let { name, value, .. }
            | Statement::Assign {
                target: AssignTarget::Binding(crate::ir::Binding::Variable(name)),
                value,
            } => {
                if !is_bookkeeping_name(name) {
                    return true;
                }
                if name.slot.is_some_and(|s| !own.contains(&s.owner)) {
                    return true;
                }
                if reads.get(name.as_str()).copied().unwrap_or(0) != 0 {
                    return true;
                }
                !is_trivial_bookkeeping_value(value)
            }
            _ => true,
        })
        .collect()
}

fn is_bookkeeping_name(name: &str) -> bool {
    if name == "dependencyMap" || name == "_dependencyMap" {
        return true;
    }
    if name == "tmp"
        || name
            .strip_prefix("tmp")
            .is_some_and(|r| r.chars().all(|c| c.is_ascii_digit()))
    {
        return true;
    }
    let mut ch = name.chars();
    matches!(
        (ch.next(), ch.as_str()),
        (Some('c' | 'v'), rest) if !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit())
    )
}

fn drop_duplicate_bare_requires(stmts: Vec<crate::ir::Statement>) -> Vec<crate::ir::Statement> {
    use crate::ir::{Expression, Statement};
    fn require_key(e: &Expression) -> Option<String> {
        let Expression::Call { arguments, .. } = e else {
            return None;
        };
        let args = if arguments.len() >= 2
            && matches!(
                &arguments[0],
                Expression::Value(crate::ir::Value::Constant(crate::ir::Constant::Undefined))
            ) {
            &arguments[1..]
        } else {
            arguments.as_slice()
        };
        match args.first() {
            Some(Expression::Value(crate::ir::Value::Constant(crate::ir::Constant::Integer(
                id,
            )))) => Some(format!("i{id}")),
            Some(Expression::Value(crate::ir::Value::Constant(crate::ir::Constant::String(s)))) => {
                Some(format!("s{s}"))
            }
            _ => None,
        }
    }
    use crate::ir::Visitor;
    struct Keys<'a>(&'a mut std::collections::HashSet<String>, bool);
    impl Visitor<'_> for Keys<'_> {
        fn visit_expression(&mut self, e: &Expression) {
            if let Some(k) = require_key(e) {
                if self.1 {
                    self.0.insert(k);
                }
            }
            self.walk_expression(e);
        }
    }
    let mut used = std::collections::HashSet::new();
    {
        let mut c = Keys(&mut used, true);
        for s in &stmts {
            if !matches!(s, Statement::Expr(e) if require_key(e).is_some()) {
                c.visit_statement(s);
            }
        }
    }
    stmts
        .into_iter()
        .filter(|s| match s {
            Statement::Expr(e) => require_key(e).is_none_or(|k| !used.contains(&k)),
            _ => true,
        })
        .collect()
}

fn is_trivial_bookkeeping_value(e: &crate::ir::Expression) -> bool {
    use crate::ir::{Constant, Expression, Value};
    matches!(
        e,
        Expression::Value(Value::Binding(crate::ir::Binding::Variable(_)))
            | Expression::Value(Value::Binding(crate::ir::Binding::Register(_)))
            | Expression::Value(Value::Parameter(_))
            | Expression::Value(Value::Constant(
                Constant::Integer(_) | Constant::Null | Constant::Undefined | Constant::Bool(_)
            ))
    )
}

#[cfg(test)]
mod generator_wrapper_tests {
    use super::PipelineContext;
    use crate::ir::{AssignTarget, Binding, Constant, Expression, Statement, Value};

    fn assign(target: &str, value: Expression) -> Statement {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(target.into())),
            value,
        }
    }

    fn read(name: &str) -> Expression {
        Expression::Value(Value::Binding(Binding::Variable(name.into())))
    }

    fn drop_stores(body: Vec<Statement>) -> Vec<Statement> {
        PipelineContext::drop_stores_from_undefined_sources(body)
    }

    // A generator captures its scope with a store of a freshly created
    // environment. The creation has no JavaScript form and emits nothing, so the
    // register naming it is never defined and the store reads a name that does not
    // exist. Nothing else in the body mentions either side.
    #[test]
    fn a_store_from_a_name_nothing_defines_is_dropped() {
        let body = vec![
            assign("closure_0", read("tmp2")),
            assign("closure_1", Expression::constant(Constant::Integer(1))),
            Statement::Return(Some(read("closure_1"))),
        ];
        let out = drop_stores(body);
        assert_eq!(out.len(), 2, "only the undefined read goes: {out:?}");
        assert!(
            matches!(&out[0], Statement::Assign { target: AssignTarget::Binding(Binding::Variable(n)), .. } if n == "closure_1")
        );
    }

    // The resume value of an await arrives as a parameter, which no statement
    // assigns. Testing only the source made that look like a read of nothing, and
    // deleting it lost the value the next line returns.
    #[test]
    fn a_store_whose_target_is_read_is_kept() {
        let body = vec![
            assign("closure_3", read("value")),
            Statement::Return(Some(read("closure_3"))),
        ];
        let out = drop_stores(body.clone());
        assert_eq!(out, body, "the target is read, so the store carries data");
    }

    #[test]
    fn a_source_mentioned_more_than_once_is_kept() {
        let body = vec![
            assign("closure_0", read("shared")),
            assign("closure_1", read("shared")),
        ];
        let out = drop_stores(body.clone());
        assert_eq!(out, body, "a name used twice is not a one off artefact");
    }

    #[test]
    fn a_store_from_a_name_the_body_assigns_is_kept() {
        let body = vec![
            assign("real", Expression::constant(Constant::Integer(7))),
            assign("closure_0", read("real")),
        ];
        let out = drop_stores(body.clone());
        assert_eq!(out, body, "the source is defined right above");
    }

    #[test]
    fn the_rule_reaches_into_nested_bodies() {
        let body = vec![Statement::If {
            condition: Expression::constant(Constant::Bool(true)),
            then_body: vec![assign("closure_0", read("tmp2"))],
            else_body: vec![],
        }];
        let out = drop_stores(body);
        match &out[0] {
            Statement::If { then_body, .. } => assert!(then_body.is_empty(), "{out:?}"),
            other => panic!("unexpected {other:?}"),
        }
    }

    // What the wrapper hands to the generator is the store of its parameter into
    // the environment the machine reads. It is the only link between the two.
    #[test]
    fn a_parameter_capture_is_picked_out_of_a_wrapper_body() {
        let body = vec![
            assign("closure_0", Expression::Value(Value::Parameter(0))),
            assign("c2", Expression::constant(Constant::Integer(0))),
            Statement::Return(None),
        ];
        let caps = PipelineContext::parameter_captures(&body);
        assert_eq!(caps.len(), 1, "only the parameter store: {caps:?}");
        assert_eq!(caps[0], body[0]);
    }

    #[test]
    fn a_wrapper_with_no_parameter_stores_yields_nothing() {
        let body = vec![
            assign("c2", Expression::constant(Constant::Integer(0))),
            Statement::Return(None),
        ];
        assert!(PipelineContext::parameter_captures(&body).is_empty());
    }

    #[test]
    fn a_capture_the_replacement_body_never_reads_is_not_a_link() {
        let inner = vec![Statement::Return(Some(read("closure_9")))];
        assert!(!PipelineContext::body_reads_binding(
            &inner,
            &Binding::Variable("closure_0".into())
        ));
        assert!(PipelineContext::body_reads_binding(
            &inner,
            &Binding::Variable("closure_9".into())
        ));
    }
}

#[cfg(test)]
mod separate_locals_tests {
    use super::{PipelineContext, Separate};
    use crate::analysis::ClosureContext;
    use crate::ir::{AssignTarget, Binding, Expression, SlotRef, Statement, Value, Var};
    use std::collections::BTreeMap;

    fn var(name: &str, slot: Option<SlotRef>) -> Var {
        Var {
            name: name.into(),
            slot,
            local: None,
        }
    }

    fn read(v: Var) -> Statement {
        Statement::Expr(Expression::Value(Value::Binding(Binding::Variable(v))))
    }

    fn write(v: Var) -> Statement {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(v)),
            value: Expression::Object { properties: vec![] },
        }
    }

    // Two locals both named like a capture, whose fresh names compete: `a`
    // tries a2, a3, ... and `a1` tries a12, a13, ..., and with a2..a11 taken
    // both want `a12`. Whichever goes first gets it, so the order is the
    // names', never the map's (Expensify's `styles`: `obj` and `obj2` took
    // `obj285` by turns from run to run).
    #[test]
    fn competing_fresh_names_go_in_name_order() {
        let mut ctx = ClosureContext::new();
        ctx.add_child(1, 2);
        for _ in 0..16 {
            let mut body = Vec::new();
            for (slot, n) in ["a", "a1"].iter().enumerate() {
                let s = SlotRef {
                    owner: 1,
                    slot: slot as u32,
                };
                body.push(read(var(n, Some(s))));
                body.push(write(var(n, None)));
            }
            for k in 2..=11 {
                body.push(read(var(&format!("a{k}"), None)));
            }
            let mut all_ir = BTreeMap::from([(1, vec![]), (2, body)]);
            PipelineContext::separate_locals_from_captures(
                &mut all_ir,
                &ctx,
                Separate::AfterHoisting,
            );
            let written: Vec<&str> = all_ir[&2]
                .iter()
                .filter_map(|s| match s {
                    Statement::Assign {
                        target: AssignTarget::Binding(Binding::Variable(v)),
                        ..
                    } => Some(v.name.as_str()),
                    _ => None,
                })
                .collect();
            assert_eq!(written, ["a12", "a13"]);
        }
    }

    const OUTER: SlotRef = SlotRef { owner: 1, slot: 0 };

    // The names of what a body of function 2, inside function 1, writes after
    // the first call: a slot's in brackets.
    fn written_before_inlining(ctx: &ClosureContext, body: Vec<Statement>) -> Vec<String> {
        let mut all_ir = BTreeMap::from([(1, vec![]), (2, body)]);
        PipelineContext::separate_locals_from_captures(&mut all_ir, ctx, Separate::BeforeInlining);
        all_ir[&2]
            .iter()
            .filter_map(|s| match s {
                Statement::Assign {
                    target: AssignTarget::Binding(Binding::Variable(v)),
                    ..
                } if v.slot.is_some() => Some(format!("[{}]", v.name)),
                Statement::Assign {
                    target: AssignTarget::Binding(Binding::Variable(v)),
                    ..
                } => Some(v.name.clone()),
                _ => None,
            })
            .collect()
    }

    fn nested() -> ClosureContext {
        let mut ctx = ClosureContext::new();
        ctx.add_child(1, 2);
        ctx
    }

    fn store(from: Var, to: Var) -> Statement {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(to)),
            value: Expression::Value(Value::Binding(Binding::Variable(from))),
        }
    }

    #[test]
    fn a_local_named_like_an_outer_variable_is_apart_before_inlining() {
        let body = vec![
            write(var("num", None)),
            store(var("num2", None), var("num", Some(OUTER))),
        ];
        assert_eq!(written_before_inlining(&nested(), body), ["num3", "[num]"]);
    }

    #[test]
    fn a_local_only_stored_into_the_outer_variable_merges_with_it() {
        let body = vec![
            write(var("items", None)),
            store(var("items", None), var("items", Some(OUTER))),
        ];
        assert_eq!(
            written_before_inlining(&nested(), body),
            ["items", "[items]"]
        );
    }

    #[test]
    fn a_local_with_a_write_that_is_not_stored_is_apart() {
        let body = vec![
            write(var("flag", None)),
            store(var("flag", None), var("flag", Some(OUTER))),
            write(var("flag", None)),
        ];
        assert_eq!(
            written_before_inlining(&nested(), body),
            ["flag2", "[flag]", "flag2"]
        );
    }
}
