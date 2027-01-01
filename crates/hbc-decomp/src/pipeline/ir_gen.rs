// IR generation: transform bytecode into IR statements.
// Contains generate_ir() and build_closure_context_from_file().

use crate::analysis::{ClosureContext, StructureAnalysis};
use crate::error::Result;
use crate::file::BytecodeFile;
use crate::ir::{BinaryOp, Expression, IRBuilder, IRBuilderOptions, Statement, Terminator, CFG};
use crate::opcode::BytecodeFormat;
use crate::transforms::{
    self, cleanup_statements, detect_class_patterns, detect_patterns, inline_expressions,
    optimize_statements, propagate, PropagationConfig,
};
use crate::util::is_valid_identifier;
use std::collections::BTreeMap;

use super::env_plan::{plan_env_levels, record_access_scopes, verify_env_plans};
use super::DecompileOptionsV2;
use crate::analysis::closure::context::ScopeRef;

// Generate IR for a function (Analysis + Transform phases).

pub fn generate_ir(
    file: &BytecodeFile,
    format: &BytecodeFormat,
    function_id: u32,
    options: &DecompileOptionsV2,
    closure_ctx: Option<&ClosureContext>,
    perform_resolve: bool,
) -> Result<Vec<Statement>> {
    // Each stage below labels the `Var`s it makes without an identity (A3.0).
    let _run = crate::ir::identity_guard::function_run();
    // The function being built, for a pass inside that renames its registers
    // or makes a binding without being told which function it works on.
    let _here = crate::ir::in_function(function_id);
    let _traced = crate::analysis::structure::TracedFunction::set(function_id);
    let _live = crate::pipeline::timing::live_begin(function_id);
    crate::ir::identity_guard::stage("F1");
    // STAGE F1: IR Build (bytecode -> CFG)
    let builder_options = IRBuilderOptions {
        resolve_strings: options.resolve_strings,
        // Never as comments among the statements: a pass would read them as code. They are
        // found when a statement is printed (`Codegen::with_offsets`).
        include_offsets: false,
    };
    let mut builder = IRBuilder::new(file, format, builder_options);
    // The scope graph's levels, as the closure context built this function
    // with them; such a function has no shift.
    builder.env_plan = closure_ctx.and_then(|c| c.env_plans.get(&function_id).cloned());
    builder.env_scopes = closure_ctx.and_then(|c| c.access_scopes.get(&function_id).cloned());
    let mut cfg = builder.build_function(function_id)?;
    // The same level shift the closure context applied when it was built, so a
    // level means the same scope here as there.
    if let Some(ctx) = closure_ctx {
        crate::ir::shift_env_levels_cfg(&mut cfg, ctx.env_offset(function_id));
    }

    crate::ir::identity_guard::stage("F2");
    // STAGE F2: SSA / Live Range Splitting.
    // First resolve `globalThis` reads to the invariant value so the register
    // that held it is freed, the HBC >=97 allocator reuses it for unrelated
    // values, and an un-resolved read would force the SSA merge-freeze to
    // collapse the two live ranges under one name.
    transforms::resolve_global_reads(&mut cfg);
    transforms::drop_set_globals(&mut cfg);
    crate::pipeline::timing::stage_mark("F2/ ssa");
    transforms::transform_to_ssa(&mut cfg);
    transforms::drop_unused_objects(&mut cfg);
    transforms::drop_known_numeric(&mut cfg);

    crate::ir::identity_guard::stage("F3");
    // STAGE F3: Copy/Constant Propagation
    if options.propagate {
        // Cross-block copy propagation first: resolves register-to-register
        // copies whose source and use straddle a basic-block boundary (e.g. a
        // loop latch `Mov r0, i; ...; Inc i, r0`), which the intra-block pass
        // below cannot reach.
        crate::pipeline::timing::stage_mark("F3/ copies");
        transforms::propagate_copies(&mut cfg);
        crate::pipeline::timing::stage_mark("F3/ propagate");
        let changing = closure_ctx
            .and_then(|c| c.changing_seen.get(&function_id))
            .cloned()
            .unwrap_or_default();
        let config = PropagationConfig {
            changing,
            ..Default::default()
        };
        propagate(&mut cfg, &config);
    }

    crate::ir::identity_guard::stage("F4");
    // STAGE F4: Expression Simplification
    if options.simplify {
        for block in cfg.blocks_mut() {
            crate::transforms::simplify_statements(&mut block.statements);
        }
    }

    let inputs = CfgInputs {
        file,
        format,
        function_id,
        options,
        closure_ctx,
        perform_resolve,
    };
    // A generator machine read whole off the CFG lifts here, before the raw
    // body is structured at all: each suspend a `yield` (GENERATOR_LIFT_PLAN.md
    // G2). Every machine read lifts here, even one the statement lifter would
    // take now: the passes between this point and W16b reshape the body, and
    // 53 of CoachRX's machines it took here it refused there, left raw. The raw
    // body is structured only when the lift does not happen; structured first
    // and thrown away, its lost blocks were counted against output that never
    // printed it.
    use transforms::generator::machine_cfg;
    let census = log::log_enabled!(target: "genlift", log::Level::Debug);
    let mut machine = false;
    if options.recover_structures {
        crate::ir::identity_guard::stage("G2 rewrite");
        let chained = machine_cfg::chain_catch_table(&cfg);
        let cfg = chained.as_ref().unwrap_or(&cfg);
        // L4: a machine's `yield*` loops, each one `yield*` statement first.
        let delegating = crate::ir::yield_star::lift_machine(cfg, function_id);
        let cfg = delegating.as_ref().map_or(cfg, |d| &d.cfg);
        let ended = machine_cfg::cut_dead_ends(cfg);
        let cfg = ended.as_ref().unwrap_or(cfg);
        let reading = machine_cfg::read(cfg, false);
        machine = reading.is_ok();
        if let (Some(_), Err(why)) = (&delegating, &reading) {
            log::trace!(target: "yield_star", "F{function_id}: yield* lifted, machine unread: {why}");
        }
        if census {
            let raw = statements_from_cfg(cfg, &inputs, Finally::Copies(&[], &[]))?;
            if transforms::is_generator_state_machine_v98(&raw) {
                machine_cfg::record(function_id, &reading, &raw);
            }
        }
        let print = |f: u32| body_print(file, f);
        // The blocks of a lifted CFG its structured form leaves out.
        let unprinted = |lifted: &CFG, tree: &crate::analysis::structure::Structure| {
            let mut printed = std::collections::HashSet::new();
            tree.blocks(&mut printed);
            // A block of register loads alone may have gone into a
            // condition (`a && b`); one that does something is a statement.
            let does = |s: &Statement| {
                !matches!(
                    s,
                    Statement::Comment(_)
                        | Statement::Assign {
                            target: crate::ir::AssignTarget::Binding(crate::ir::Binding::Register(
                                _
                            )),
                            ..
                        }
                )
            };
            lifted
                .blocks_with_ids()
                .filter(|(id, b)| !printed.contains(id) && b.statements.iter().any(does))
                .count()
        };
        // Of an async function's machine no `.return` side runs, and any will do.
        let async_function = closure_ctx.is_some_and(|c| c.awaited_machines.contains(&function_id));
        if machine {
            crate::ir::finally_match::note_bodies(cfg, file);
        }
        // How many `try`s `Shape::in_catch` has a say in, known once one shape is tried.
        let in_catch = std::cell::Cell::new(0);
        // The lifted CFG, the `finally` copies, how many ways through it the
        // structurer prints as nothing, and whether the `.return` sides fit it.
        let lift = |machine: &machine_cfg::Machine, shape: machine_cfg::Shape, awaited: bool| {
            let mut lifted = cfg.clone();
            let mut copies = machine.finally_copies.clone();
            let rewritten = machine_cfg::rewrite(&mut lifted, machine, shape)?;
            copies.extend(rewritten.copies);
            in_catch.set(rewritten.in_catch);
            let mut fits = true;
            if !async_function || !rewritten.taken.is_empty() || crate::ir::finally_match::reports()
            {
                let (mut both, sides) =
                    machine_cfg::with_sides(&lifted, cfg, machine, &rewritten.yields);
                let kind = format!("{}-{awaited}", shape.name());
                let taken = machine_cfg::with_taken(&mut both, &rewritten.taken);
                let fit = crate::ir::finally_match::fits(&both, &sides, &taken, &kind);
                if fit.lost {
                    return Err("a `return` with a `finally` nothing prints");
                }
                fits = fit.returns && (fit.sides || async_function);
            }
            let structure = |side: &CFG| {
                let (tree, mut lost) = crate::analysis::structure::probe_losses(|| {
                    StructureAnalysis::analyze(side).root
                });
                lost += unprinted(side, &tree);
                let tree = crate::analysis::structure::probe(|| tree.to_statements(side));
                (tree, lost)
            };
            for &side in &machine.sides {
                copies.push(machine_cfg::side_copy(cfg, side, &print, &structure)?);
            }
            // A `.return()` during a `yield*` runs a copy too. Not an async
            // function's: nothing calls it there.
            if let Some(d) = delegating.as_ref().filter(|_| !awaited) {
                for (way, start) in d.sides.as_ref().map_err(|why| *why)? {
                    let ended = machine_cfg::cut_dead_ends(way);
                    let way = ended.as_ref().unwrap_or(way);
                    let copy = machine_cfg::side_copy(way, (None, *start), &print, &structure)?;
                    if !copy.is_empty() {
                        copies.push(copy);
                    }
                }
            }
            let (tree, mut lost) = crate::analysis::structure::probe_losses(|| {
                StructureAnalysis::analyze(&lifted).root
            });
            lost += unprinted(&lifted, &tree);
            if !copies.is_empty() {
                // Checked before the passes run: a refusal keeps the raw machine.
                let tree = crate::analysis::structure::probe(|| tree.to_statements(&lifted));
                machine_cfg::fold_finally(tree, &copies, &print)?;
            }
            let inferred = machine.inferred || rewritten.joined || ended.is_some();
            Ok::<_, &'static str>((lifted, copies, lost, inferred, fits))
        };
        // An async function's machine: its `.return` sides never run, so what
        // they hold need not be understood.
        let dead_returns = async_function.then(|| machine_cfg::read(cfg, true));
        // The first reading is the one most of the source's own `return`s come
        // back from. A reading must print every path: raw is better than wrong.
        // Those tried later or `inferred` hold to that strictly. The plain one is
        // still taken with losses where no other does better, as it was before
        // they were counted (STATUS.md counts these).
        let shape = |(in_catch, joined)| machine_cfg::Shape { in_catch, joined };
        let mut lifted = Err("");
        let mut lossy = None;
        // One with the wrong `try`s around some `yield`, for where no other is right.
        let mut unfit = None;
        // `scripts/build/unfit_machines.sh` lists those printed all the same.
        let report = |fits: bool| {
            let as_read = if fits { "fits" } else { "does not fit" };
            log::debug!(target: "unfit_machine", "F{function_id} {as_read}");
        };
        let all = u32::MAX;
        let whole = [(0, false), (all, false), (0, true), (all, true)];
        // Then with some of the `try`s in their `catch`es and some around them.
        let some = [false, true].into_iter().flat_map(|joined| {
            let count = in_catch.get();
            let end = if count > 4 { 0 } else { 1u32 << count };
            (1..end.saturating_sub(1)).map(move |some| (some, joined))
        });
        for shape in whole.into_iter().chain(some).map(shape) {
            for (awaited, reading) in [(false, Some(&reading)), (true, dead_returns.as_ref())] {
                let Some(reading) = reading.filter(|_| lifted.is_err()) else {
                    continue;
                };
                let tried = reading.as_ref().map_err(|why| *why).and_then(|m| {
                    let (cfg, copies, lost, inferred, fits) = lift(m, shape, awaited)?;
                    if lost > 0 {
                        if !(awaited || shape.in_catch != 0 || shape.joined || inferred) {
                            lossy = Some((lost, fits, (cfg, copies, awaited)));
                        }
                        return Err("a way through the lifted body has no structured form");
                    }
                    if !fits {
                        unfit.get_or_insert((cfg, copies, awaited));
                        return Err("a `.return` side not of the `finally`s around its `yield`");
                    }
                    Ok((cfg, copies, awaited))
                });
                if let (Ok(_), Err(why)) = (reading, &tried) {
                    log::trace!(target: "genlift", "F{function_id}: awaited {awaited} {shape:?}: {why}");
                }
                if tried.is_ok() {
                    report(true);
                    log::info!(target: "finally_match", "F{function_id} took {}-{awaited}", shape.name());
                }
                // The first reason is the one to report.
                if tried.is_ok() || lifted.as_ref().is_err_and(|why| why.is_empty()) {
                    lifted = tried;
                }
            }
        }
        if let (Err(_), Some(wrong)) = (&lifted, unfit) {
            report(false);
            log::info!(target: "finally_match", "F{function_id} took one that does not fit");
            lifted = Ok(wrong);
        }
        if let (Err(_), Some((lost, fits, plain))) = (&lifted, lossy) {
            report(fits);
            log::trace!(target: "genlift", "F{function_id}: lifted with {lost} losses");
            log::info!(target: "finally_match", "F{function_id} took plain-{}", plain.2);
            lifted = Ok(plain);
        }
        match lifted {
            Ok((lifted, copies, awaited)) => {
                let finally = if awaited && copies.is_empty() {
                    Finally::Awaited
                } else if async_function || copies.is_empty() {
                    Finally::Either(&copies, async_function)
                } else {
                    Finally::Copies(&copies, &[])
                };
                let statements = statements_from_cfg(&lifted, &inputs, finally)?;
                checkpoint(function_id, "after F4", &statements);
                return Ok(statements);
            }
            Err(why) => {
                log::trace!(target: "genlift", "F{function_id}: no CFG lift: {why}");
            }
        }
    }
    // A machine read but not lifted is lifted once its wrapper is known, or stays raw
    // and is counted as that: what this body loses is no loss of the output's.
    let _untraced = machine.then(crate::analysis::structure::TracedFunction::none);
    // A v96 generator's `.return` sides: the `finally` copies (L3). A function
    // that never suspends has none to miss.
    let finally = if suspends(&cfg) {
        Finally::Copies(&cfg.finally_copies, &cfg.finally_copies_open)
    } else {
        Finally::Awaited
    };
    let statements = statements_from_cfg(&cfg, &inputs, finally)?;
    checkpoint(function_id, "after F4", &statements);
    Ok(statements)
}

// A function's bytecode, hashed: two copies of a `finally` match only where the
// closures they create have the same body (`machine_cfg::BodyPrint`).
pub(crate) fn body_print(file: &BytecodeFile, function: u32) -> Option<u64> {
    use std::hash::{Hash, Hasher};
    let h = file.function_headers.get(function as usize)?;
    let start = h.offset().checked_sub(file.instruction_offset)? as usize;
    let bytes = file
        .instructions
        .get(start..start.checked_add(h.bytecode_size_in_bytes() as usize)?)?;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (h.param_count(), h.frame_size(), bytes).hash(&mut hasher);
    Some(hasher.finish())
}

// What the passes after structure recovery read, the same for every lift of a body.
struct CfgInputs<'a> {
    file: &'a BytecodeFile,
    format: &'a BytecodeFormat,
    function_id: u32,
    options: &'a DecompileOptionsV2,
    closure_ctx: Option<&'a ClosureContext>,
    perform_resolve: bool,
}

fn suspends(cfg: &CFG) -> bool {
    cfg.blocks().any(|b| yields(&b.statements))
}

fn yields(stmts: &[Statement]) -> bool {
    use crate::ir::Visitor;
    struct Yields(bool);
    impl<'a> Visitor<'a> for Yields {
        fn visit_expression(&mut self, e: &'a Expression) {
            self.0 |= matches!(e, Expression::Yield { .. });
            self.walk_expression(e);
        }
    }
    let mut yields = Yields(false);
    for s in stmts {
        yields.visit_statement(s);
    }
    yields.0
}

// Whether a `.return()` can come inside a `try` that has a `finally`.
fn suspends_in_finally(stmts: &[Statement]) -> bool {
    struct Tried(bool);
    impl<'a> crate::ir::Visitor<'a> for Tried {
        fn visit_statement(&mut self, s: &'a Statement) {
            if let Statement::TryCatch {
                try_body,
                catch_body,
                finally_body,
                ..
            } = s
            {
                self.0 |= !finally_body.is_empty() && (yields(try_body) || yields(catch_body));
            }
            self.walk_statement(s);
        }
    }
    let mut tried = Tried(false);
    for s in stmts {
        crate::ir::Visitor::visit_statement(&mut tried, s);
    }
    tried.0
}

// How `statements_from_cfg` folds a lowered `finally` back.
#[derive(Clone, Copy)]
enum Finally<'a> {
    // Against what the `.return` sides run, read one way or, failing that, the
    // other (`CFG::finally_copies_open`).
    Copies(&'a [Vec<Statement>], &'a [crate::ir::OpenCopy]),
    // An awaited machine's, or a plain function's: there is no `.return` side to
    // hold it to (`machine_cfg::fold_awaited`).
    Awaited,
    // A machine's whose `.return` sides never run or do nothing: as `Copies`, or as `Awaited`
    // where that gives a `finally` more. With whether they never run: else no `yield` may be
    // in a `try` that gets one.
    Either(&'a [Vec<Statement>], bool),
}

// The statements of a function without `.return` sides, its `finally`s folded back.
//
// hermesc copies a `finally` to each way out of its `try`. The fold finds the copies where each
// way ends inside the `try`, not behind it and a label, so of a `try` with several ways out that
// reading is kept if it gives a `finally` more, and no jump is lost for it.
fn tree_with_finallys(
    cfg: &crate::ir::CFG,
    print: transforms::generator::machine_cfg::BodyPrint,
) -> Vec<Statement> {
    use crate::analysis::structure::probe_losses;
    use std::collections::BTreeSet;
    let read = |whole: &BTreeSet<crate::ir::BlockId>| {
        let analysis = StructureAnalysis::analyze_whole(cfg, whole);
        crate::pipeline::timing::stage_mark("F5/ to statements");
        let tree = analysis.root.to_statements(cfg);
        let tree = transforms::generator::machine_cfg::fold_awaited(tree, print);
        (tree, analysis.split)
    };
    let mut whole = BTreeSet::new();
    if !cfg.exception_handlers.is_empty() {
        let ((tree, split), mut lost) = probe_losses(|| read(&whole));
        if split.is_empty() && lost == 0 {
            return tree;
        }
        let mut most = finallys(&tree);
        // A `try` can be several ranges: the `catch` in it is one of its own.
        let inside = |catch| -> BTreeSet<_> {
            let of = cfg.exception_handlers.iter();
            let of = of.filter(|h| h.catch_block == catch);
            of.flat_map(|h| h.try_blocks.iter().copied()).collect()
        };
        for &catch in &split {
            if whole.contains(&catch) {
                continue;
            }
            // The `try` by itself, then with the ones in it: a copy of its `finally` behind a
            // `catch` in it is found only if that one is whole too.
            let outer = inside(catch);
            let within = split.iter().copied().filter(|&c| {
                let inner = inside(c);
                inner.len() < outer.len() && inner.is_subset(&outer)
            });
            let alone = BTreeSet::from([catch]);
            let mut together: BTreeSet<_> = within.collect();
            together.insert(catch);
            let both = [alone, together];
            for more in &both[..if both[0] == both[1] { 1 } else { 2 }] {
                let tried: BTreeSet<_> = whole.union(more).copied().collect();
                let ((tree, _), loses) = probe_losses(|| read(&tried));
                let found = finallys(&tree);
                if found > most && loses <= lost {
                    (most, lost, whole) = (found, loses, tried);
                    break;
                }
            }
        }
    }
    read(&whole).0
}

// `Finally::Either`: whichever of the two readings gives more `finally`s and loses no more.
fn tree_with_most(
    cfg: &crate::ir::CFG,
    copies: &[Vec<Statement>],
    awaited: bool,
    print: transforms::generator::machine_cfg::BodyPrint,
) -> Vec<Statement> {
    use crate::analysis::structure::probe_losses;
    if !cfg.exception_handlers.is_empty() {
        let (held, lost) = probe_losses(|| tree_with_copies(cfg, copies, &[], print));
        let (free, loses) = probe_losses(|| tree_with_finallys(cfg, print));
        if finallys(&free) > finallys(&held)
            && loses <= lost
            && (awaited || !suspends_in_finally(&free))
        {
            return tree_with_finallys(cfg, print);
        }
    }
    tree_with_copies(cfg, copies, &[], print)
}

// The statements of a generator's body, its `finally`s folded back: each is known by what a
// `.return()` runs, and all of them fold or none does. So where it has any, each `try` is read
// whole first, and then with what follows it behind it if that loses no `finally` and no jump,
// and no jump leaves a `try` that has its `finally`: the copy it goes to would run as well.
fn tree_with_copies(
    cfg: &crate::ir::CFG,
    copies: &[Vec<Statement>],
    open: &[crate::ir::OpenCopy],
    print: transforms::generator::machine_cfg::BodyPrint,
) -> Vec<Statement> {
    use crate::analysis::structure::probe_losses;
    use std::collections::BTreeSet;
    use transforms::generator::machine_cfg::{fold_finally, fold_finally_open};
    let read = |whole: &BTreeSet<crate::ir::BlockId>| {
        let analysis = StructureAnalysis::analyze_whole(cfg, whole);
        crate::pipeline::timing::stage_mark("F5/ to statements");
        let tree = analysis.root.to_statements(cfg);
        let tree = fold_finally(tree.clone(), copies, print)
            .or_else(|why| match open {
                [] => Err(why),
                open => fold_finally_open(tree.clone(), open, print),
            })
            .unwrap_or(tree);
        (tree, analysis.split)
    };
    let mut whole = BTreeSet::new();
    if !cfg.finally_copies.is_empty() {
        let ((_, split), _) = probe_losses(|| read(&whole));
        if !split.is_empty() {
            whole = split.iter().copied().collect();
            let ((tree, _), mut lost) = probe_losses(|| read(&whole));
            let mut most = finallys(&tree);
            let jumps = jumps_past_finallys(&tree);
            for catch in split {
                whole.remove(&catch);
                let ((tree, _), loses) = probe_losses(|| read(&whole));
                let found = finallys(&tree);
                if found >= most && loses <= lost && jumps_past_finallys(&tree) <= jumps {
                    (most, lost) = (found, loses);
                } else {
                    whole.insert(catch);
                }
            }
        }
    }
    read(&whole).0
}

fn finallys(stmts: &[Statement]) -> usize {
    struct Count(usize);
    impl<'a> crate::ir::Visitor<'a> for Count {
        fn visit_statement(&mut self, s: &'a Statement) {
            self.0 += usize::from(
                matches!(s, Statement::TryCatch { finally_body, .. } if !finally_body.is_empty()),
            );
            self.walk_statement(s);
        }
    }
    let mut count = Count(0);
    for s in stmts {
        crate::ir::Visitor::visit_statement(&mut count, s);
    }
    count.0
}

// How many `break label`s leave a `try` that has a `finally`.
fn jumps_past_finallys(stmts: &[Statement]) -> usize {
    // The labels each such `try` around has inside it, and the jumps found.
    #[derive(Default)]
    struct Jumps(Vec<Vec<String>>, usize);
    impl<'a> crate::ir::Visitor<'a> for Jumps {
        fn visit_statement(&mut self, s: &'a Statement) {
            match s {
                Statement::TryCatch { finally_body, .. } if !finally_body.is_empty() => {
                    self.0.push(Vec::new());
                    self.walk_statement(s);
                    self.0.pop();
                    return;
                }
                Statement::Break(Some(to)) => {
                    self.1 += usize::from(self.0.iter().any(|inside| !inside.contains(to)));
                }
                _ => {}
            }
            if let Some((label, _)) = crate::analysis::structure::labels::labelled_block(s) {
                self.0
                    .iter_mut()
                    .for_each(|inside| inside.push(label.into()));
            }
            self.walk_statement(s);
        }
    }
    let mut jumps = Jumps::default();
    for s in stmts {
        crate::ir::Visitor::visit_statement(&mut jumps, s);
    }
    jumps.1
}

// Structure recovery and everything after it.
fn statements_from_cfg(
    cfg: &crate::ir::CFG,
    inputs: &CfgInputs<'_>,
    finally: Finally<'_>,
) -> Result<Vec<Statement>> {
    let CfgInputs {
        file,
        format,
        function_id,
        options,
        closure_ctx,
        perform_resolve,
    } = *inputs;
    crate::ir::finally_match::report(cfg, &[], "late");
    crate::ir::identity_guard::stage("F5");
    // STAGE F5: Structure Recovery (CFG -> if/while/for/switch/try)
    let statements = if options.recover_structures {
        crate::pipeline::timing::stage_mark("F5/ analyze");
        // `generate_ir` has checked this one already.
        let print = |f: u32| body_print(file, f);
        let fold = |cfg: &crate::ir::CFG| match finally {
            Finally::Awaited => tree_with_finallys(cfg, &print),
            Finally::Copies(copies, open) => tree_with_copies(cfg, copies, open, &print),
            Finally::Either(copies, awaited) => tree_with_most(cfg, copies, awaited, &print),
        };
        let tree = fold(cfg);
        use crate::ir::finally_match::{lists_unfit, reports, still_caught, tagged};
        let held = cfg.finally_sides.as_ref().filter(|_| lists_unfit());
        if (reports() || held.is_some()) && !cfg.exception_handlers.is_empty() {
            let again = crate::analysis::structure::probe(|| fold(&tagged(cfg)));
            log::info!(target: "finally_match", "F{function_id} printed {} tagged {} caught {:?}",
                finallys(&tree), finallys(&again), still_caught(&again));
            if let Some(sides) = held {
                let fits = sides.fits && sides.run.is_disjoint(&still_caught(&again));
                let as_printed = if fits { "fits" } else { "does not fit" };
                log::debug!(target: "unfit_machine", "F{function_id} {as_printed}");
            }
        }
        crate::pipeline::timing::stage_mark("F5/ folds");
        let tree = transforms::generator::machine_cfg::fold_jumping(tree, &print);
        // The `f.call === functionPrototypeCall` diamonds hermesc emits are
        // still plain if/else here; fold them before anything reshapes them.
        let mut tree = transforms::fold_builtin_guards(tree);
        transforms::store_caught_registers(&mut tree);
        // HBC 99's inlined-call guard (`typeof f === "function"` or throw) nests
        // the rest of the function under every inlined call; make it a guard clause.
        transforms::flatten_deep_throws(transforms::flatten_call_guards(tree))
    } else {
        // Flatten blocks without structure recovery
        let mut stmts = Vec::new();
        for (id, block) in cfg.blocks_with_ids() {
            stmts.push(Statement::Comment(format!("{id}:")));
            stmts.extend(block.statements.clone());
            match &block.terminator {
                Terminator::Return(v) => stmts.push(Statement::Return(v.clone())),
                Terminator::Throw(e) => stmts.push(Statement::Throw(e.clone())),
                Terminator::Jump(t) => stmts.push(Statement::Goto(*t)),
                Terminator::Branch {
                    condition,
                    true_target,
                    false_target,
                } => {
                    stmts.push(Statement::CondGoto {
                        condition: condition.clone(),
                        target: *true_target,
                        fallthrough: *false_target,
                    });
                }
                Terminator::Switch {
                    value,
                    cases,
                    default,
                } => {
                    stmts.push(Statement::Comment("Switch dispatch".to_string()));
                    for (case_val, target) in cases {
                        let condition =
                            Expression::binary(BinaryOp::StrictEq, value.clone(), case_val.clone());
                        stmts.push(Statement::CondGoto {
                            condition,
                            target: *target,
                            fallthrough: *default,
                        });
                    }
                    stmts.push(Statement::Goto(*default));
                }
                _ => {}
            }
        }
        stmts
    };

    checkpoint(function_id, "before F5a", &statements);
    crate::ir::identity_guard::stage("F5a");
    // STAGE F5a: Reconstruct for-of / for-in loops from the iterator protocol right after
    // structure recovery, BEFORE inlining folds the iterator registers away
    // (later detect_patterns can no longer see `iter = src[Symbol.iterator]()`).
    let statements = if options.recover_structures {
        // Modern protocol (HBC >= 74: IteratorBegin/IteratorNext/IteratorClose).
        let s = transforms::unpark_for_of_state(statements);
        let s = transforms::detect_for_of_loops(s);
        // Legacy protocol (HBC 59-71: full spec {value,done} iterator).
        let s = transforms::detect_legacy_for_of(s);
        let s = transforms::unpark_for_in_state(s);
        let s = transforms::detect_for_in_loops(s);
        // Array destructuring shares the iterator protocol; match it here, before
        // inlining folds the iterator registers away.
        let s = transforms::detect_iterator_destructuring(s);
        // An iterator loop none of them took gets its step back inside it, and
        // every step left is written out with the iterator write it hides.
        let s = transforms::restore_hoisted_iterator_steps(s);
        transforms::expand_iterator_steps(s)
    } else {
        statements
    };

    // Check if this function contains generator patterns
    let has_generator = transforms::has_generator_patterns(&statements);
    // Determine if this is an async function from the closure context
    let is_async_function = closure_ctx
        .map(|ctx| ctx.is_async(function_id))
        .unwrap_or(false);

    // Apply high-level optimizations
    let mut statements = if options.simplify {
        checkpoint(function_id, "before F6", &statements);
        crate::ir::identity_guard::stage("F6");
        // STAGE F6: Statement Optimization (if inversion, ternary, dead assign)
        let unused = transforms::unused_reads(&statements);
        let statements = optimize_statements(statements);
        checkpoint(function_id, "before F7", &statements);
        crate::ir::identity_guard::stage("F7");
        // STAGE F7: Expression Inlining (single-use register elimination)
        let statements = match closure_ctx {
            Some(c) => {
                let changing = c.may_change(function_id, &statements);
                inline_expressions(statements, &changing)
            }
            None => inline_expressions(statements, &|_| true),
        };

        checkpoint(function_id, "before F8", &statements);
        crate::ir::identity_guard::stage("F8");
        // STAGE F8: Logic Transformation
        let mut statements = statements;
        transforms::transform_logic(&mut statements);
        let statements = statements;

        checkpoint(function_id, "before F9", &statements);
        crate::ir::identity_guard::stage("F9");
        // STAGE F9: Concatenation Propagation
        let statements = {
            let changing = closure_ctx.map(|c| c.may_change(function_id, &statements));
            transforms::data_flow::propagate_concatenation(statements, &|b| {
                changing.as_ref().is_some_and(|c| c(b))
            })
        };
        checkpoint(function_id, "before F10", &statements);
        crate::ir::identity_guard::stage("F10");
        // STAGE F10: Pattern Detection (string concat, nullish, optional chaining, short-circuit)
        let statements = detect_patterns(statements);

        checkpoint(function_id, "before F11", &statements);
        crate::ir::identity_guard::stage("F11");
        // STAGE F11: Class Pattern Detection (ES6 class reconstruction)
        let statements = detect_class_patterns(statements, file, format, options, closure_ctx);

        let mut statements = statements;

        checkpoint(function_id, "before F12", &statements);
        crate::ir::identity_guard::stage("F12");
        // STAGE F12: Object/Array Literal Reconstruction
        {
            let changing = closure_ctx.map(|c| c.may_change(function_id, &statements));
            transforms::transform_object_literals(&mut statements, &|b| {
                changing.as_ref().is_some_and(|c| c(b))
            });
        }
        transforms::arrays::transform_array_literals(&mut statements);
        checkpoint(function_id, "before F13", &statements);
        crate::ir::identity_guard::stage("F13");
        // STAGE F13: Default Parameter Detection
        transforms::transform_default_params(&mut statements);

        checkpoint(function_id, "before F14", &statements);
        crate::ir::identity_guard::stage("F14");
        // STAGE F14: Spread/Rest Operators
        transforms::transform_spread_rest(&mut statements);
        let statements = statements;

        checkpoint(function_id, "before F15", &statements);
        crate::ir::identity_guard::stage("F15");
        // STAGE F15: Destructuring Detection
        let mut statements = transforms::detect_destructuring(statements);
        transforms::keep_unused_reads(&mut statements, &unused);

        checkpoint(function_id, "before F16", &statements);
        crate::ir::identity_guard::stage("F16");
        // STAGE F16: Generator/Async Pattern Detection
        let statements = if has_generator {
            let statements = transforms::detect_generator_patterns(statements, is_async_function);
            let statements = transforms::simplify_state_machine(statements);
            transforms::cleanup_generator_comments(statements)
        } else {
            statements
        };

        checkpoint(function_id, "before F17", &statements);
        crate::ir::identity_guard::stage("F17");
        // STAGE F17: Yield-to-Await Conversion (async functions)
        let statements = if is_async_function {
            convert_yields_to_awaits(statements)
        } else {
            statements
        };

        checkpoint(function_id, "before F18", &statements);
        crate::ir::identity_guard::stage("F18");
        // STAGE F18: Cleanup (basic + advanced)
        let statements = cleanup_statements(statements);
        let statements = transforms::cleanup_advanced(statements);

        checkpoint(function_id, "before F19", &statements);
        crate::ir::identity_guard::stage("F19");
        // STAGE F19: Chain Access Optimization
        let statements = transforms::optimize_chain_access(statements);

        checkpoint(function_id, "before F20", &statements);
        crate::ir::identity_guard::stage("F20");
        // STAGE F20: Ternary Return Optimization
        let statements = transforms::optimize_ternary_returns(statements);

        checkpoint(function_id, "before F21", &statements);
        crate::ir::identity_guard::stage("F21");
        // STAGE F21: Logic Simplification (advanced)
        let statements = transforms::simplify_logic_advanced(statements);

        let mut statements = statements;

        checkpoint(function_id, "before F22", &statements);
        crate::ir::identity_guard::stage("F22");
        // STAGE F22: CommonJS Export Inference + Name Inference
        let param_count = file
            .function_headers
            .get(function_id as usize)
            .map(|h| h.param_count())
            .unwrap_or(0);

        // Only a module's own factory takes these names in its signature. A function of a
        // bundle inside a module looks the same, and wrote the outer `module.exports`.
        // Without a context nothing is printed: a first read, for the module table.
        let factory = closure_ctx.map_or(!perform_resolve, |c| {
            c.module_factories.contains(&function_id)
        });
        let names = factory
            .then(|| transforms::exports::infer_commonjs_names(&mut statements, param_count))
            .flatten();
        if let Some(names) = names {
            transforms::exports::rename_param_registers_of(&mut statements, &names, function_id);
        }

        transforms::infer_names(&mut statements);
        let statements = statements;

        checkpoint(function_id, "before F23", &statements);
        crate::ir::identity_guard::stage("F23");
        // STAGE F23: Register Naming (analyze + debug info merge + rename)
        let statements = super::apply_register_naming(statements, file, function_id);
        checkpoint(function_id, "after F23", &statements);

        checkpoint(function_id, "before F24", &statements);
        crate::ir::identity_guard::stage("F24");
        // STAGE F24: Semantic Variable Naming
        let mut statements = transforms::infer_variable_names(statements);
        checkpoint(function_id, "after F24", &statements);

        // Shape-table slot fills (`obj[N] = val`) only fold while the object is
        // still a Register. After naming they are Variable/Let — fold again.
        match closure_ctx {
            Some(c) => {
                let changing = c.may_change(function_id, &statements);
                transforms::fold_slot_index_fills(&mut statements, &changing);
            }
            None => transforms::fold_slot_index_fills(&mut statements, &|_| true),
        }

        checkpoint(function_id, "before F25", &statements);
        crate::ir::identity_guard::stage("F25");
        // STAGE F25: Final Simplification
        crate::transforms::simplify_statements(&mut statements);

        checkpoint(function_id, "before F25b", &statements);
        crate::ir::identity_guard::stage("F25b");
        // STAGE F25b: Bottom-tested `while (true) { …; if (EXIT) break; }` -> `do…while`,
        // then fold Hermes' guarded do-while shape back into a natural `for`/`while`.
        // Runs last, on fully-named statements, once cleanup has produced the clean
        // trailing `if (EXIT) break;` shape.
        let statements = transforms::convert_while_true_loops(statements);
        let statements = transforms::fold_guarded_loops(statements);
        // A base-class constructor builds and returns its own receiver; on
        // fully named statements, give it `this` back.
        transforms::restore_constructor_this(statements)
    } else {
        statements
    };

    checkpoint(function_id, "before F26", &statements);
    crate::ir::identity_guard::stage("F26");
    // STAGE F26: Closure Resolution (if context provided)
    if perform_resolve {
        if let Some(ctx) = closure_ctx {
            if ctx.sees_slots(function_id) {
                statements =
                    crate::analysis::closure::resolve_closures_in(statements, ctx, function_id).0;
            }
        }
    }
    checkpoint(function_id, "after F26", &statements);
    Ok(statements)
}

// One function's IR as the closure context reads it, with what the builder
// recorded on the way.
struct FunctionIr {
    id: u32,
    name: Option<String>,
    statements: Vec<Statement>,
    created_in_block: Vec<(u32, u32, Option<u32>)>,
    created_with_env: Vec<(u32, u32)>,
    slot_held_accesses: u32,
    env: FunctionEnv,
}

// What the environment-value pass and the builder say about one function's
// environments, by instruction offset.
#[derive(Default)]
pub(super) struct FunctionEnv {
    pub(super) facts: crate::ir::env_values::EnvFacts,
    // (offset, builder level) of each environment claimed past its own.
    pub(super) sites: Vec<(u32, u32)>,
    // (offset, builder level) of each load and store, before any shift.
    pub(super) access_levels: Vec<(u32, u32)>,
}

fn build_for_context(
    file: &BytecodeFile,
    format: &BytecodeFormat,
    function_id: u32,
    plan: Option<crate::ir::EnvPlan>,
) -> Option<FunctionIr> {
    let builder_options = IRBuilderOptions {
        resolve_strings: true,
        include_offsets: false,
    };
    let header = &file.function_headers[function_id as usize];
    let name = file
        .string_at(header.function_name())
        .filter(|e| !e.value.is_empty() && is_valid_identifier(&e.value))
        .map(|e| e.value.clone());

    let mut builder = IRBuilder::new(file, format, builder_options);
    builder.collect_env_facts = plan.is_none();
    builder.env_plan = plan;
    let _live = crate::pipeline::timing::live_begin(function_id);
    let mut cfg = builder.build_function(function_id).ok()?;
    crate::pipeline::timing::live_mark("W1/ propagate");
    propagate(&mut cfg, &PropagationConfig::default());

    crate::pipeline::timing::live_mark("W1/ structure");
    let analysis = StructureAnalysis::analyze(&cfg);
    crate::pipeline::timing::live_mark("W1/ to statements");
    let statements = analysis.root.to_statements(&cfg);
    crate::pipeline::timing::live_mark("W1/ done");

    let debug_names = if let Some(debug_info) = &file.debug_info {
        // Via `function_scopes`, not via the location stream's
        // `scopeAddress`: that field is 0 on real output, so this used to
        // resolve to the empty scope even once the streams were readable.
        debug_info.variable_map_for_function(function_id)
    } else {
        BTreeMap::new()
    };
    let statements = if !debug_names.is_empty() {
        crate::analysis::rename_registers_of(statements, &debug_names, function_id)
    } else {
        statements
    };

    Some(FunctionIr {
        id: function_id,
        name,
        statements,
        created_in_block: std::mem::take(&mut builder.created_in_block),
        created_with_env: std::mem::take(&mut builder.created_with_env),
        slot_held_accesses: builder.slot_held_accesses,
        env: FunctionEnv {
            facts: std::mem::take(&mut builder.env_facts),
            sites: std::mem::take(&mut builder.env_sites),
            access_levels: std::mem::take(&mut builder.env_access_levels),
        },
    })
}

// Build a closure context by analyzing all functions.
// This enables cross-function closure resolution.
pub fn build_closure_context_from_file(
    file: &BytecodeFile,
    format: &BytecodeFormat,
) -> Result<ClosureContext> {
    use rayon::prelude::*;

    // Parallel: compute per-function data (name + analyzed statements).
    // rayon preserves input order in the output Vec.
    let t = crate::pipeline::timing::start("W1/ build functions");
    let mut results: Vec<Option<FunctionIr>> = (0..file.function_headers.len() as u32)
        .into_par_iter()
        .map(|f| build_for_context(file, format, f, None))
        .collect();

    t.end();
    // Sequential: build ClosureContext from computed results (order is preserved).
    let t = crate::pipeline::timing::start("W1/ scopes and graph");
    // Creation scopes first, so every parent link the walk records sees them.
    let mut ctx = ClosureContext::new();
    let mut created = Vec::new();
    let env: Vec<(u32, FunctionEnv)> = results
        .iter_mut()
        .flatten()
        .map(|r| (r.id, std::mem::take(&mut r.env)))
        .collect();
    for item in results.iter().flatten() {
        for &(child, level, site) in &item.created_in_block {
            ctx.set_creation_scope(child, item.id, level, site);
        }
        created.extend(
            item.created_with_env
                .iter()
                .map(|&(child, level)| (item.id, child, level)),
        );
        ctx.slot_held_accesses += item.slot_held_accesses;
    }
    for (_, e) in &env {
        for (_, through, _, _) in &e.facts.accesses {
            *ctx.env_access_kinds
                .entry(through.kind().to_string())
                .or_default() += 1;
        }
    }
    let scope_graph = crate::analysis::closure::scope_graph::ScopeGraph::build(
        env.iter().map(|(f, e)| (*f, &e.facts)),
    );
    // Each function's levels count from the environment it was created with;
    // shift them so level L is L hops up the parent chain before anything
    // keys a slot by level.
    ctx.set_env_offsets(&created);
    for (f, e) in &env {
        for (child, through) in &e.facts.closures {
            if matches!(
                scope_graph.resolve(*f, through),
                Some(crate::analysis::closure::scope_graph::Scope::Created(..))
            ) || matches!(through, crate::ir::env_values::Env::Created { .. })
            {
                ctx.block_created.insert(*child);
            }
        }
    }
    // Then the scope graph's word wherever it has one (V98_ENV_PLAN.md E4):
    // the parents it resolves, and the levels of the accesses whose scope it
    // places differently. A function whose levels change is built again with
    // them, and that build is final.
    t.end();
    let t = crate::pipeline::timing::start("W1/ plan levels");
    let (mut census, expected, scopes) = plan_env_levels(&mut ctx, &scope_graph, &env);
    t.end();
    let t = crate::pipeline::timing::start("W1/ build again");
    let rebuilt: Vec<Option<FunctionIr>> = ctx
        .env_plans
        .iter()
        .collect::<Vec<_>>()
        .into_par_iter()
        .map(|(&f, plan)| build_for_context(file, format, f, Some(plan.clone())))
        .collect();
    for item in rebuilt.into_iter().flatten() {
        let id = item.id as usize;
        if let Some(Some(slot)) = results.get_mut(id) {
            slot.statements = item.statements;
        }
    }
    t.end();
    let t = crate::pipeline::timing::start("W1/ analyze functions");
    results.par_iter_mut().flatten().for_each(|item| {
        crate::ir::shift_env_levels(&mut item.statements, ctx.env_offset(item.id));
    });
    // In order: what one function says of another is there for the next.
    for item in results.iter_mut().flatten() {
        if let Some(name) = item.name.take() {
            ctx.add_function_name(item.id, name);
        }
        ctx.analyze_function(item.id, &item.statements);
    }
    results.into_par_iter().for_each(drop);
    t.end();
    let t = crate::pipeline::timing::start("W1/ verify and record");
    ctx.break_parent_cycles();
    verify_env_plans(&ctx, &expected, &mut census);
    record_access_scopes(&mut ctx, &scopes, &mut census);
    for &(f, off, level, slot) in &std::mem::take(&mut ctx.guessed) {
        let at = ctx.slot_owner(f, level);
        let size = at.and_then(|id| ctx.scope_sizes.get(&ctx.scope_ref(id)).copied());
        let class = match (at, size) {
            (None, _) => "guess: reaches nothing",
            (_, None) => "guess: a scope of unknown size",
            (_, Some(n)) if slot >= n => "guess: a scope too small",
            _ => "guess: a scope with the slot",
        };
        log::trace!(target: "guess", "{class}: F{f} @{off} level {level} slot {slot} -> {:?} size {size:?}", at.map(|id| ctx.scope_ref(id)));
        *census.entry(class.to_string()).or_default() += 1;
    }
    // A block a shared function is created on, which no access names (all it
    // holds is an argument the inlined call left out): its creator still
    // renders the shared body for it.
    let created_on: Vec<ScopeRef> = ctx
        .shared_creations
        .values()
        .flat_map(|c| c.values().flatten().copied())
        .collect();
    for r in created_on {
        if ctx.known_scope_id(r).is_none() {
            ctx.scope_id(r);
        }
    }
    ctx.scope_graph_stats = census;
    if let Ok(path) = std::env::var("HD_ENV_DUMP") {
        dump_env_facts(
            &path,
            &ctx,
            &scope_graph,
            env.iter().map(|(f, e)| (*f, &e.facts)),
        );
    }

    // Propagate async flag from outer wrappers to inner generators
    ctx.propagate_async_to_generators();
    t.end();

    Ok(ctx)
}

// Convert all `Expression::Yield` to `Expression::Await` in a statement list.
// Used for async functions where the CFG-level generator transform emitted Yield
// but the function is actually async.
// Rewrite every `yield` into `await` in an async function body.
//
// Hermes compiles `async` to a generator, so the reconstructed body suspends
// with `yield`; the async form of the same suspension is `await`. This walks the
// whole tree through MutVisitor rather than a hand written match, because the
// previous hand written walk skipped object and array literals, `new`, spreads,
// switches and the for-in/for-of/do-while bodies, which left a bare `yield`
// inside a function rendered as `async`.
pub(crate) fn convert_yields_to_awaits(stmts: Vec<Statement>) -> Vec<Statement> {
    use crate::ir::MutVisitor;

    struct YieldToAwait;
    impl MutVisitor for YieldToAwait {
        fn visit_expression(&mut self, expr: &mut Expression) {
            self.walk_expression(expr);
            if let Expression::Yield { value, .. } = expr {
                let inner =
                    std::mem::replace(value.as_mut(), Expression::Value(crate::ir::Value::This));
                *expr = Expression::Await(Box::new(inner));
            }
        }
    }

    let mut stmts = stmts;
    YieldToAwait.visit_statement_list(&mut stmts);
    stmts
}

// A per-function checkpoint: the `supers` trace, and the stage dump
// (`HD_STAGE_DUMP`, see `stage_dump`).
pub(crate) fn checkpoint(function: u32, tag: &str, statements: &[crate::ir::Statement]) {
    trace_supers(tag, statements);
    super::stage_dump::dump(Some(function), tag, statements);
}

// Trace target `supers`: the `extends` expression of every class in the
// statements, tagged with the pipeline stage, to find the pass that rewrites it.
pub(crate) fn trace_supers(tag: &str, statements: &[crate::ir::Statement]) {
    if !log::log_enabled!(target: "supers", log::Level::Trace) {
        return;
    }
    for s in statements {
        if let crate::ir::Statement::Class {
            name, super_class, ..
        } = s
        {
            if let Some(sc) = super_class {
                log::trace!(target: "supers", "{tag}: class {name} extends {sc}");
                let needle = sc.to_string();
                for other in statements {
                    let text = other.to_string();
                    if !matches!(other, crate::ir::Statement::Class { .. })
                        && text.contains(&needle)
                    {
                        let line = text.lines().next().unwrap_or("");
                        log::trace!(target: "supers", "{tag}:   uses {needle}: {line}");
                    }
                }
            }
        }
    }
}

// One line per fact (`HD_ENV_DUMP=<path>`): the environment-value pass's view
// of every function, for reading a case by hand and for diffing two builds.
fn dump_env_facts<'a>(
    path: &str,
    ctx: &ClosureContext,
    graph: &crate::analysis::closure::scope_graph::ScopeGraph,
    facts: impl Iterator<Item = (u32, &'a crate::ir::env_values::EnvFacts)>,
) {
    use std::fmt::Write as _;
    let mut out = String::new();
    let scope = |f: u32, env: &crate::ir::env_values::Env| {
        graph
            .resolve(f, env)
            .map_or("?".to_string(), |s| s.to_string())
    };
    for (f, facts) in facts {
        if let Some(s) = graph.creation(f) {
            let _ = writeln!(out, "{f}	created-with	{s}");
        }
        for (site, parent) in &facts.created {
            let parent = parent
                .as_ref()
                .map_or("root".to_string(), |p| p.to_string());
            let _ = writeln!(out, "{f}	create	@{site}	{parent}");
        }
        for (through, slot, value) in &facts.parked {
            let _ = writeln!(out, "{f}	park	{through}[{slot}]	{value}");
        }
        for (child, env) in &facts.closures {
            let _ = writeln!(out, "{f}	closure	{child}	{env}	{}", scope(f, env));
        }
        let plan = ctx.env_plans.get(&f);
        for (off, through, slot, store) in &facts.accesses {
            let op = if *store { "store" } else { "load" };
            // Where the graph moved the access, the level it moved it to.
            let planned = plan
                .and_then(|p| p.levels.get(off))
                .map_or(String::new(), |l| format!("	level {l}"));
            let _ = writeln!(
                out,
                "{f}	{op}	@{off}	{through}[{slot}]	{}{planned}",
                scope(f, through)
            );
        }
    }
    if let Err(e) = std::fs::write(path, out) {
        log::warn!("cannot write {path}: {e}");
    }
}
