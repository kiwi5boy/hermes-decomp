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

use super::DecompileOptionsV2;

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
struct FunctionEnv {
    facts: crate::ir::env_values::EnvFacts,
    // (offset, builder level) of each environment claimed past its own.
    sites: Vec<(u32, u32)>,
    // (offset, builder level) of each load and store, before any shift.
    access_levels: Vec<(u32, u32)>,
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

// A scope as the closure context names it: (function, None) for a function's
// own environment, (function, Some(creation site)) for a block environment it
// built.
type ScopeRef = (u32, Option<u32>);

// What `plan_env_levels` knows of the chains while it places the functions their creators
// make on a scope above their own.
struct Circle<'a> {
    // Each function not placed yet: who makes it, how many levels up.
    sites: &'a BTreeMap<u32, std::collections::BTreeSet<(u32, Option<u32>)>>,
    shared: &'a BTreeMap<u32, BTreeMap<u32, std::collections::BTreeSet<ScopeRef>>>,
    parents: &'a BTreeMap<u32, ScopeRef>,
    blocks: &'a BTreeMap<(u32, u32), ScopeRef>,
    follows: &'a std::collections::HashMap<u32, (u32, u32)>,
    built_on: &'a std::collections::HashMap<ScopeRef, u32>,
}

impl Circle<'_> {
    // The shared function whose creation scope `child` is made on at every site, when all
    // the ways there are come to that one. A way that comes back to where it has been
    // makes the closure on a scope it already had.
    fn made_beside(&self, child: u32) -> Option<u32> {
        let mut found = std::collections::BTreeSet::new();
        let mut seen = std::collections::BTreeSet::from([((child, None), 1)]);
        for &(g, level) in self.sites.get(&child)? {
            self.ways((g, None), level?, &mut seen, &mut found)?;
        }
        let g = found.pop_first()?;
        found.is_empty().then_some(g)
    }

    // Adds to `found` the shared functions whose creation scope is `up` levels above `at`;
    // None where some way comes to anything else.
    fn ways(
        &self,
        at: ScopeRef,
        up: u32,
        seen: &mut std::collections::BTreeSet<(ScopeRef, u32)>,
        found: &mut std::collections::BTreeSet<u32>,
    ) -> Option<()> {
        if up == 0 || up > 64 {
            return None;
        }
        if !seen.insert((at, up)) {
            return Some(());
        }
        let g = at.0;
        if let Some(site) = at.1 {
            return match self.blocks.get(&(g, site)) {
                Some(&on) => self.ways(on, up - 1, seen, found),
                None => self.ways((g, None), up - 1 + self.built_on.get(&at)?, seen, found),
            };
        }
        if let Some(creators) = self.shared.get(&g) {
            if up == 1 {
                found.insert(g);
                return Some(());
            }
            for &s in creators.values().flatten() {
                self.ways(s, up - 1, seen, found)?;
            }
            return Some(());
        }
        if let Some(&(creator, level)) = self.follows.get(&g) {
            return self.ways((creator, None), up - 1 + level, seen, found);
        }
        if let Some(&on) = self.parents.get(&g) {
            return self.ways(on, up - 1, seen, found);
        }
        for &(creator, level) in self.sites.get(&g)? {
            self.ways((creator, None), up - 1 + level?, seen, found)?;
        }
        Some(())
    }
}

// Where the scope graph's word goes into the closure context (V98_ENV_PLAN.md
// E4): the parents it resolves, for functions and block environments, and the
// level of every load and store whose scope it places somewhere the builder's
// level does not reach. Returns the census, and the scope each planned access
// should reach once the parents are in (`verify_env_plans`).
fn plan_env_levels(
    ctx: &mut ClosureContext,
    graph: &crate::analysis::closure::scope_graph::ScopeGraph,
    env: &[(u32, FunctionEnv)],
) -> (BTreeMap<String, u32>, ExpectedScopes, AccessScopes) {
    use crate::analysis::closure::scope_graph::Scope;
    use std::collections::HashMap;
    let site_level: HashMap<(u32, u32), u32> = env
        .iter()
        .flat_map(|(f, e)| e.sites.iter().map(move |&(site, l)| ((*f, site), l)))
        .collect();
    for (&key, &level) in &site_level {
        ctx.site_levels.insert(key, level);
    }
    // A created scope the builder saw is the context's block at that site.
    let to_ref = |s: Scope| -> Option<ScopeRef> {
        match s {
            Scope::Fn(g) => Some((g, None)),
            Scope::Created(g, site) => site_level
                .contains_key(&(g, site))
                .then_some((g, Some(site))),
        }
    };
    let mut census: BTreeMap<String, u32> = BTreeMap::new();
    let mut count = |k: &str| *census.entry(k.to_string()).or_default() += 1;

    for f in graph.functions_created() {
        if let Some(r) = graph.creation(f).and_then(to_ref) {
            if r != (f, None) {
                ctx.scope_parents.insert(f, r);
                count("parents: functions");
            }
        }
    }
    for &(g, site) in site_level.keys() {
        if let Some(r) = graph.parent(Scope::Created(g, site)).and_then(to_ref) {
            if r != (g, Some(site)) {
                ctx.block_parents.insert((g, site), r);
                count("parents: blocks");
            }
        }
    }

    // S3.3: a function created with several scopes, by the function whose
    // body creates it and every scope it creates it on there. Each creator
    // renders the one body, so each scope needs its own reading of the body's
    // slots: several creators each on one scope, or one creator on several
    // (copies of an inlined factory).
    let mut creations_of: HashMap<u32, Vec<(u32, &crate::ir::env_values::Env)>> = HashMap::new();
    for (g, e) in env {
        for (child, through) in &e.facts.closures {
            if graph.creations(*child).is_some() {
                creations_of.entry(*child).or_default().push((*g, through));
            }
        }
    }
    // The scope graph leaves out a function's creations of itself (its chain
    // would run through its own scope): one created once outside and again by
    // itself still has two creation scopes (INLINED_HELPERS_PLAN.md B3a:
    // `arrayChainable` inlined into its own `optional`).
    creations_of.retain(|f, sites| {
        graph.creations(*f).is_some_and(|set| set.len() > 1) || sites.iter().any(|(g, _)| g == f)
    });
    // The chain the levels below are counted on: the graph's single answers,
    // and for a shared function its first creation scope (S3.4). It is the
    // plan's alone (IDENTITY_PLAN.md A2d): `ctx.scope_parents` keeps only the
    // graph's answers, so `parent_function` is the tree the creations make, not
    // a representative's, and every access through a shared function is
    // placed by the scope it records, not by a walk up that representative.
    let mut chain_parents = ctx.scope_parents.clone();
    let mut installed: Vec<u32> = Vec::new();
    for (f, sites) in creations_of {
        let mut by_creator: BTreeMap<u32, std::collections::BTreeSet<ScopeRef>> = BTreeMap::new();
        let mut unresolved = false;
        for (g, through) in sites {
            match graph.resolve(g, through).and_then(to_ref) {
                Some(r) => {
                    by_creator.entry(g).or_default().insert(r);
                }
                None => {
                    log::trace!(target: "slots", "S3.3 F{f} in F{g}: {through:?} unresolved");
                    unresolved = true
                }
            }
        }
        let scopes: usize = by_creator.values().map(|s| s.len()).sum();
        log::trace!(target: "slots", "S3.3 F{f}: creators {by_creator:?}");
        if unresolved || scopes < 2 {
            count("shared: a creation scope unresolved");
            continue;
        }
        if by_creator.values().any(|s| s.len() > 1) {
            count("shared: functions with copies in one creator");
        }
        // S3.4: the chain needs one parent for the function; take its first
        // creation scope. The body is named against that scope, and every
        // other creation scope reads a copy renamed onto its own slots, so a
        // read two levels down through the function lands on a slot the copy
        // renames, not past the function into whatever `add_child` linked.
        if let Some(&rep) = by_creator.values().next().and_then(|s| s.iter().next()) {
            if let std::collections::btree_map::Entry::Vacant(e) = chain_parents.entry(f) {
                e.insert(rep);
                installed.push(f);
            }
        }
        ctx.shared_creations.insert(f, by_creator);
        count("shared: functions");
    }

    // The scope `n` hops up the installed chain from `from`.
    let walk = |from: ScopeRef, n: u32| -> Option<ScopeRef> {
        let mut cur = from;
        for _ in 0..n {
            cur = match cur {
                (g, None) => *chain_parents.get(&g)?,
                (g, Some(site)) => *ctx.block_parents.get(&(g, site))?,
            };
        }
        Some(cur)
    };
    // A shared function one of whose creators is itself or sits below it
    // (ts-pattern's `optional`, whose inlined helper creates it again): it is
    // declared once per creator, not copied, so a single parent would read one
    // creator's scope from every declaration.
    let creates_itself =
        |g: u32, creators: &BTreeMap<u32, std::collections::BTreeSet<ScopeRef>>| {
            creators.keys().any(|&c| {
                let mut cur: ScopeRef = (c, None);
                for _ in 0..64 {
                    if cur == (g, None) {
                        return true;
                    }
                    match walk(cur, 1) {
                        Some(next) => cur = next,
                        None => return false,
                    }
                }
                false
            })
        };
    // Such a function keeps no parent, and its reads the level model's answer.
    let selfish: Vec<u32> = installed
        .iter()
        .copied()
        .filter(|g| creates_itself(*g, &ctx.shared_creations[g]))
        .collect();
    for g in &selfish {
        chain_parents.remove(g);
    }
    for _ in &selfish {
        count("shared: functions that create themselves");
    }
    // SC0 (SELF_CREATING_SHARED_PLAN.md): each such function by its creators
    // outside itself (not itself, nor below it): (a) one, on several scopes,
    // copies; (b) several; (c) one, on one scope, plain recursion through an
    // inlined helper; (d) none. Each listed under `trace` with its scopes and
    // the parent of each, so SC1's condition can be read off real cases.
    let below_itself = |g: u32, c: u32| -> bool {
        let mut cur: ScopeRef = (c, None);
        for _ in 0..64 {
            if cur.0 == g {
                return true;
            }
            match ctx
                .scope_parents
                .get(&cur.0)
                .copied()
                .or_else(|| match cur {
                    (f, Some(site)) => ctx.block_parents.get(&(f, site)).copied(),
                    _ => None,
                }) {
                Some(next) => cur = next,
                None => return false,
            }
        }
        false
    };
    for &g in &selfish {
        let creators = &ctx.shared_creations[&g];
        // A creator in the same recursion is inner too: one `g` creates
        // (mutually recursive helpers created by each other and by one outside
        // function).
        let (inner, outside): (Vec<_>, Vec<_>) = creators.iter().partition(|(c, _)| {
            below_itself(g, **c)
                || ctx
                    .shared_creations
                    .get(*c)
                    .is_some_and(|cr| cr.contains_key(&g))
        });
        let class = match outside.as_slice() {
            [] => "d: no outside creator",
            [(_, s)] if s.len() == 1 => "c: one outside scope",
            [_] => "a: one outside creator, several scopes",
            _ => "b: several outside creators",
        };
        count(&format!("shared, creates itself: {class}"));
        let parent_of = |s: &ScopeRef| -> Option<ScopeRef> {
            match *s {
                (f, None) => ctx.scope_parents.get(&f).copied(),
                (f, Some(site)) => ctx.block_parents.get(&(f, site)).copied(),
            }
        };
        let show = |v: &[(&u32, &std::collections::BTreeSet<ScopeRef>)]| -> String {
            v.iter()
                .map(|(c, ss)| {
                    let ss: Vec<String> = ss
                        .iter()
                        .map(|s| format!("{s:?}^{:?}", parent_of(s)))
                        .collect();
                    format!("F{c}: {}", ss.join(" "))
                })
                .collect::<Vec<_>>()
                .join("; ")
        };
        log::trace!(
            target: "slots",
            "SC0 F{g} {class}: outside [{}] inner [{}]",
            show(&outside),
            show(&inner)
        );
    }
    // A function a shared one creates on a scope it was itself created with
    // (an async function's generator: both closures get the outer
    // environment) has as many creation scopes as its creator, and no single
    // one. It goes where its creator goes: its chain is the creator's, and
    // the copy of the creator's body for another scope renames it too.
    let mut follows: HashMap<u32, (u32, u32)> = HashMap::new();
    // The level of its own function's chain each block was built on that the graph has no
    // parent for (its function is shared, or in a circle of functions that create each
    // other).
    let mut built_on: HashMap<ScopeRef, u32> = HashMap::new();
    for (g, e) in env {
        for (site, on) in &e.facts.created {
            if ctx.block_parents.contains_key(&(*g, *site)) {
                continue;
            }
            let level = on.as_ref().and_then(|on| match on {
                crate::ir::env_values::Env::Closure(m) => Some(*m),
                on => graph.chain_level(*g, on),
            });
            if let Some(m) = level.filter(|m| *m > 0) {
                built_on.insert((*g, Some(*site)), m);
            }
        }
    }
    // The level of `g`'s own chain `through` is. One up from a block `g` built
    // is the level it built the block on, also where that level is another
    // scope for each creator: a generator's block, parked in a slot over a
    // `yield`, with a callback made one up from it (CoachRX module 1563).
    fn level_on_chain(
        graph: &crate::analysis::closure::scope_graph::ScopeGraph,
        g: u32,
        e: &FunctionEnv,
        through: &crate::ir::env_values::Env,
    ) -> Option<u32> {
        use crate::ir::env_values::Env;
        if let Some(n) = graph.chain_level(g, through) {
            return Some(n);
        }
        let Env::Up(inner, n) = through else {
            return None;
        };
        let Some(Scope::Created(at, site)) = graph.resolve(g, inner) else {
            return None;
        };
        let (_, on) = e
            .facts
            .created
            .iter()
            .find(|(s, _)| at == g && *s == site)?;
        let on = match on.as_ref()? {
            Env::Closure(m) => *m,
            on => graph.chain_level(g, on)?,
        };
        Some(on + n.checked_sub(1)?)
    }
    {
        let mut sites: BTreeMap<u32, std::collections::BTreeSet<(u32, Option<u32>)>> =
            BTreeMap::new();
        // A creation the graph resolves beside one it does not is no single
        // answer, though it is the only one the graph has: Redux Toolkit's
        // `createPause`, whose `pause` makes its last callback on the scope
        // `pause` was made on, another for each, and which `fork` calls at
        // once, making the callback on a scope of its own.
        let mut also_on: BTreeMap<u32, BTreeMap<u32, std::collections::BTreeSet<ScopeRef>>> =
            BTreeMap::new();
        let partly: std::collections::BTreeSet<u32> = env
            .iter()
            .flat_map(|(g, e)| e.facts.closures.iter().map(move |c| (*g, c)))
            .filter(|(g, (_, through))| graph.resolve(*g, through).is_none())
            .map(|(_, (child, _))| *child)
            .filter(|child| graph.creations(*child).is_some())
            .collect();
        for (g, e) in env {
            for (child, through) in &e.facts.closures {
                if partly.contains(child) {
                    if let Some(r) = graph.resolve(*g, through).and_then(to_ref) {
                        also_on
                            .entry(*child)
                            .or_default()
                            .entry(*g)
                            .or_default()
                            .insert(r);
                        continue;
                    }
                } else if graph.creations(*child).is_some() {
                    continue;
                }
                let level = level_on_chain(graph, *g, e, through).filter(|n| *n > 0);
                sites.entry(*child).or_default().insert((*g, level));
            }
        }
        // Made again by itself on the scope it was made on, it stays there.
        for (child, sites) in &mut sites {
            sites.remove(&(*child, Some(1)));
        }
        sites.retain(|child, sites| {
            !sites.is_empty()
                && sites.iter().all(|(g, level)| g != child && level.is_some())
                && (!partly.contains(child) || also_on.contains_key(child))
        });
        loop {
            let mut placed = Vec::new();
            for (&child, sites) in &sites {
                // Made at several sites (a helper inlined into a handler and
                // into the handler's own callbacks), all of them on one scope
                // above one shared function: that many levels above it.
                let from = |&(g, level): &(u32, Option<u32>)| {
                    let (mut g, mut level) = (g, level?);
                    if sites.len() == 1 {
                        return Some((g, level));
                    }
                    for _ in 0..64 {
                        if level == 0 || ctx.shared_creations.contains_key(&g) {
                            break;
                        }
                        (g, level) = match (follows.get(&g), chain_parents.get(&g)) {
                            (Some(&(creator, up)), _) => (creator, up + level - 1),
                            (None, Some(&(up, None))) => (up, level - 1),
                            _ => return None,
                        };
                    }
                    (level > 0 && ctx.shared_creations.contains_key(&g)).then_some((g, level))
                };
                let Some((g, level)) = sites.first().and_then(from) else {
                    continue;
                };
                if g == child || sites.iter().any(|s| from(s) != Some((g, level))) {
                    continue;
                }
                let up = |r: ScopeRef| match r {
                    (f, None) => chain_parents.get(&f).copied(),
                    (f, Some(site)) => ctx.block_parents.get(&(f, site)).copied(),
                };
                let climb = |from: ScopeRef, n: u32| (0..n).try_fold(from, |r, _| up(r));
                // As `uppers_of` below: every creation scope has a scope that
                // far up, none past another shared function, none of them a
                // creation scope itself.
                let own_uppers =
                    |creators: &BTreeMap<u32, std::collections::BTreeSet<ScopeRef>>, above: u32| {
                        let made: std::collections::BTreeSet<_> =
                            creators.values().flatten().collect();
                        made.iter().all(|&&s| {
                            let mut at = s;
                            for hop in 1..=above {
                                if hop < above
                                    && at.1.is_none()
                                    && (ctx.shared_creations.contains_key(&at.0)
                                        || follows.contains_key(&at.0))
                                {
                                    return false;
                                }
                                let Some(next) = up(at) else { return false };
                                at = next;
                            }
                            !made.contains(&at)
                        })
                    };
                let mut cur: Option<ScopeRef> = Some((g, None));
                for hop in 0..level {
                    // Past a shared function, where its creators agree, or
                    // each reaches a scope of its own there, which its copy
                    // renames (`shared_uppers`): TypeScript's `step`, made
                    // by the `verb` closures of two inlined `__generator`s.
                    if let Some((f, None)) = cur {
                        let above = level - hop - 1;
                        if let Some(creators) = ctx.shared_creations.get(&f).filter(|_| above > 0) {
                            let reached: std::collections::BTreeSet<_> = creators
                                .values()
                                .flatten()
                                .filter_map(|&s| climb(s, above))
                                .collect();
                            if reached.len() != 1 && !own_uppers(creators, above) {
                                cur = None;
                            }
                        }
                    }
                    cur = cur.and_then(up);
                }
                if let Some(at) = cur.filter(|at| at.0 != child) {
                    placed.push((child, (g, level), at));
                }
            }
            // Functions that make each other wait for each other's place: RxJS's
            // `mergeInternals`, whose `doInnerSub` hermesc inlined into the callbacks it
            // makes. Every way out of the circle has to come to one scope.
            if placed.is_empty() {
                let circle = Circle {
                    sites: &sites,
                    shared: &ctx.shared_creations,
                    parents: &chain_parents,
                    blocks: &ctx.block_parents,
                    follows: &follows,
                    built_on: &built_on,
                };
                for &child in sites.keys().filter(|c| !also_on.contains_key(c)) {
                    let g = circle.made_beside(child);
                    if let Some((g, at)) = g.and_then(|g| Some((g, *chain_parents.get(&g)?))) {
                        placed.push((child, (g, 1), at));
                    }
                }
            }
            if placed.is_empty() {
                break;
            }
            for (child, from, at) in placed {
                sites.remove(&child);
                // One creation scope per creator, as any shared function has:
                // its creator's, which that one's copies rename in this body
                // too, and those of the others.
                if let Some(mut creators) = also_on.remove(&child) {
                    if creators.contains_key(&from.0)
                        || creators.values().flatten().any(|r| *r == at)
                    {
                        continue;
                    }
                    creators.insert(from.0, std::collections::BTreeSet::from([at]));
                    log::trace!(target: "partly_placed", "S3.3 F{child}: creators {creators:?}, one through its creator");
                    ctx.shared_creations.insert(child, creators);
                    ctx.scope_parents.remove(&child);
                    chain_parents.insert(child, at);
                    installed.push(child);
                    count("shared: functions placed with one creator, and others");
                    continue;
                }
                follows.insert(child, from);
                chain_parents.insert(child, at);
                installed.push(child);
                count("shared: functions placed with their creator");
            }
        }
    }
    for g in &installed {
        if let Some(&r) = chain_parents.get(g) {
            ctx.shared_parents.insert(*g, r);
        }
    }
    // The level that reaches `s` from `f`: its own scopes directly, anything
    // else as the hops up its chain -- the chain of parents installed above,
    // which is the one `slot_owner` will walk, not the graph's own: a level
    // every creator of a shared function reaches the same way is one answer
    // to the graph and none to a single parent link.
    let level_for = |f: u32, s: Scope| -> Option<u32> {
        match s {
            Scope::Fn(g) if g == f => return Some(0),
            Scope::Created(g, site) if g == f => return site_level.get(&(f, site)).copied(),
            _ => {}
        }
        let want = to_ref(s)?;
        let mut cur: ScopeRef = (f, None);
        for k in 1..=64u32 {
            cur = match cur {
                (g, None) => *chain_parents.get(&g)?,
                (g, Some(site)) => match ctx.block_parents.get(&(g, site)) {
                    Some(&r) => r,
                    None => return None,
                },
            };
            if cur == want {
                return Some(k);
            }
        }
        None
    };
    // The same walk on the chain as it now stands.
    let walk = |from: ScopeRef, n: u32| -> Option<ScopeRef> {
        let mut cur = from;
        for _ in 0..n {
            cur = match cur {
                (g, None) => *chain_parents.get(&g)?,
                (g, Some(site)) => *ctx.block_parents.get(&(g, site))?,
            };
        }
        Some(cur)
    };
    // S3.4: what a closure access the graph left unresolved reads on the
    // installed chain, when that reading holds for every creator: through a
    // shared function, the creation scope itself is renamed per copy, and a
    // scope past it must be the same from every creation scope.
    // `Err(Some((g, up)))`: the creation scopes of `g` disagree `up` levels
    // above them, so there is no single answer (`shared_uppers`, or an
    // explicit unknown). `Err(None)`: the chain breaks
    // (a link the graph does not have), and the level model's walk up the
    // lexical parents stays, being right more often than not.
    //
    // A block the graph has no parent for was built on some level of its own
    // function's chain, so the walk goes on from there (`built_on`). Round a circle it comes back to a question already being
    // asked, which adds nothing to the ways out of the circle: regenerator's
    // async iterator, whose callbacks create each other (CoachRX module 177).
    type Answer = std::result::Result<ScopeRef, Option<(u32, u32)>>;
    type Question = (ScopeRef, u32);
    // An answer, with what it rests on: the questions met on the way to it, and
    // of those the ones already open, which gave none. Asked again, it is the
    // same wherever just those are open.
    #[derive(Clone)]
    struct Known {
        met: std::collections::BTreeSet<Question>,
        cut: std::collections::BTreeSet<Question>,
        answer: Answer,
    }
    // The questions open, and the answers known. Creators share creators of
    // their own, round circles too, and each path to one asked it again:
    // fifteen Discord functions made 120 million calls.
    #[derive(Default)]
    struct Asked {
        open: std::collections::BTreeSet<Question>,
        known: HashMap<Question, Vec<Known>>,
        // What the question being answered has met so far.
        met: std::collections::BTreeSet<Question>,
        cut: std::collections::BTreeSet<Question>,
    }
    impl Asked {
        fn recall(&self, q: &Question) -> Option<Known> {
            self.known
                .get(q)?
                .iter()
                .find(|k| {
                    k.met
                        .iter()
                        .all(|m| self.open.contains(m) == k.cut.contains(m))
                })
                .cloned()
        }
    }
    // What the walk reads, by reference: the plan is written meanwhile.
    struct Chains<'a> {
        shared: &'a BTreeMap<u32, BTreeMap<u32, std::collections::BTreeSet<ScopeRef>>>,
        parents: &'a BTreeMap<u32, ScopeRef>,
        blocks: &'a BTreeMap<(u32, u32), ScopeRef>,
        follows: &'a HashMap<u32, (u32, u32)>,
        built_on: &'a HashMap<ScopeRef, u32>,
    }
    // What the creators of `g` say together, each asked `rest` levels up.
    fn agree(from: ScopeRef, g: u32, rest: u32, each: &[(ScopeRef, Answer)]) -> Answer {
        if let Some(e) = each.iter().find_map(|(_, a)| a.err().flatten()) {
            return Err(Some(e));
        }
        let answers: Vec<ScopeRef> = each.iter().filter_map(|(_, a)| a.ok()).collect();
        let first = *answers.first().ok_or(None)?;
        if answers.iter().any(|a| *a != first) {
            if log::log_enabled!(target: "unknown_env", log::Level::Trace) {
                log::trace!(target: "unknown_env", "{from:?} via F{g} rest {rest}: {each:?}");
            }
            return Err(Some((g, rest)));
        }
        // Every creator with an answer reaches `first` at
        // level `n`: that is the read, whether or not `g`
        // keeps a parent of its own (a function that
        // creates itself keeps none).
        Ok(first)
    }
    fn answer(from: ScopeRef, n: u32, asked: &mut Asked, on: &Chains) -> Answer {
        let mut cur = from;
        // How far `cur` is from the end, which a function placed with its
        // creator moves: its level 1 is a level of the creator's.
        let mut n = n;
        let mut k = 0;
        while k < n {
            if let Some(&m) = on.built_on.get(&cur) {
                cur = (cur.0, None);
                n += m - 1;
                if n > 64 {
                    return Err(None);
                }
                continue;
            }
            if let (g, None) = cur {
                if let Some(&(creator, level)) = on.follows.get(&g) {
                    cur = (creator, None);
                    n += level - 1;
                    if n > 64 {
                        return Err(None);
                    }
                    continue;
                }
            }
            if let (g, None) = cur {
                if let Some(creators) = on.shared.get(&g) {
                    let rest = n - k - 1;
                    if rest > 0 {
                        // A creator whose scope the walk cannot leave is
                        // a copy hermesc inlined: the callee's scope made
                        // again in the caller (`startUploadTask` inlined in
                        // its caller, or a recursive `onTTFB` helper into
                        // itself), its parent the closure's environment or
                        // a level the graph leaves unresolved. Above the
                        // copy, the closure reads the scopes the callee's
                        // own creation reaches, so the creators with an
                        // answer decide; they still have to agree.
                        let q = (cur, rest);
                        if asked.open.contains(&q) {
                            asked.met.insert(q);
                            asked.cut.insert(q);
                            return Err(None);
                        }
                        if let Some(known) = asked.recall(&q) {
                            asked.met.extend(known.met);
                            asked.cut.extend(known.cut);
                            return known.answer;
                        }
                        let met = std::mem::replace(&mut asked.met, [q].into());
                        let cut = std::mem::take(&mut asked.cut);
                        asked.open.insert(q);
                        let mut each = Vec::new();
                        for &s in creators.values().flatten() {
                            let a = answer(s, rest, asked, on);
                            each.push((s, a));
                        }
                        asked.open.remove(&q);
                        // Open for what it asked, whoever asks it.
                        asked.cut.remove(&q);
                        let known = Known {
                            met: std::mem::replace(&mut asked.met, met),
                            cut: std::mem::replace(&mut asked.cut, cut),
                            answer: agree(from, g, rest, &each),
                        };
                        asked.met.extend(known.met.iter().copied());
                        asked.cut.extend(known.cut.iter().copied());
                        let agreed = known.answer;
                        asked.known.entry(q).or_default().push(known);
                        return agreed;
                    }
                }
            }
            cur = match cur {
                (g, None) => *on.parents.get(&g).ok_or(None)?,
                (g, Some(site)) => *on.blocks.get(&(g, site)).ok_or(None)?,
            };
            k += 1;
        }
        Ok(cur)
    }
    let chains = Chains {
        shared: &ctx.shared_creations,
        parents: &chain_parents,
        blocks: &ctx.block_parents,
        follows: &follows,
        built_on: &built_on,
    };
    // The chains stay as they are from here on, so what is known is kept.
    let asked = std::cell::RefCell::new(Asked::default());
    let chain_answer =
        |f: u32, n: u32| -> Answer { answer((f, None), n, &mut asked.borrow_mut(), &chains) };
    // The same as one scope: not the scope a shared function was created with,
    // which each creator's copy reads for itself.
    let one_scope = |mut f: u32, mut n: u32| -> Option<ScopeRef> {
        loop {
            let inner = chain_answer(f, n.checked_sub(1)?).ok()?;
            if inner.1.is_none() {
                if ctx.shared_creations.contains_key(&inner.0) {
                    return None;
                }
                if let Some(&(creator, level)) = follows.get(&inner.0) {
                    (f, n) = (creator, level);
                    continue;
                }
            }
            return chain_answer(f, n).ok();
        }
    };
    // `up` levels above each creation scope of `g`, where every one has its
    // own answer there, and never a scope `g` is itself created on. Not past
    // another shared function on the way, whose first creator would speak for
    // the rest; up to the scope that one was created on is fine, which its own
    // copies rename in this body too.
    let uppers_of = |g: u32, up: u32| -> Option<BTreeMap<ScopeRef, ScopeRef>> {
        chain_parents.get(&g)?;
        let creators = ctx.shared_creations.get(&g)?;
        let mut out = BTreeMap::new();
        for &s in creators.values().flatten() {
            let mut cur = s;
            for hop in 1..=up {
                if hop < up
                    && cur.1.is_none()
                    && (ctx.shared_creations.contains_key(&cur.0) || follows.contains_key(&cur.0))
                {
                    return None;
                }
                cur = walk(cur, 1)?;
            }
            out.insert(s, cur);
        }
        let created: std::collections::BTreeSet<_> = creators.values().flatten().collect();
        (!out.values().any(|at| created.contains(at))).then_some(out)
    };
    let mut uppers: BTreeMap<u32, BTreeMap<ScopeRef, BTreeMap<u32, ScopeRef>>> = BTreeMap::new();
    // The scope an environment out of a slot is, where the graph has no answer
    // for the scope that slot is in and every creator that has one agrees
    // (`one_scope`): `un`, which creates a shared callback reading
    // `fst`/`snd` out of the module's slots.
    fn place(
        graph: &crate::analysis::closure::scope_graph::ScopeGraph,
        f: u32,
        env: &crate::ir::env_values::Env,
        chain: &dyn Fn(u32, u32) -> Option<ScopeRef>,
        walk: &dyn Fn(ScopeRef, u32) -> Option<ScopeRef>,
    ) -> Option<Scope> {
        use crate::ir::env_values::Env;
        let scope = |(f, site): ScopeRef| match site {
            None => Scope::Fn(f),
            Some(site) => Scope::Created(f, site),
        };
        let reference = |s: Scope| match s {
            Scope::Fn(f) => (f, None),
            Scope::Created(f, site) => (f, Some(site)),
        };
        if let Some(s) = graph.resolve(f, env) {
            return Some(s);
        }
        match env {
            Env::Closure(n) => chain(f, *n).map(scope),
            Env::Up(inner, n) => {
                let from = place(graph, f, inner, chain, walk)?;
                walk(reference(from), *n).map(scope)
            }
            Env::InSlot(inner, slot) => {
                graph.parked_in(place(graph, f, inner, chain, walk)?, *slot)
            }
            Env::OfClosure(held) => {
                let Env::InSlot(inner, slot) = held.as_ref() else {
                    return None;
                };
                graph.closure_scope_in(place(graph, f, inner, chain, walk)?, *slot)
            }
            _ => None,
        }
    }
    // S3 (S3_PARKED_ENV_PLAN.md S3.0): for each parked (scope, slot), how the
    // accesses through an environment loaded out of it resolved. A parking
    // store is safe to drop only when every read through it resolved.
    let mut parked_reads: HashMap<(Scope, u32), (u32, u32)> = HashMap::new();
    if log::log_enabled!(target: "unknown_env", log::Level::Trace) {
        for (f, e) in env {
            for (site, on) in &e.facts.created {
                if let Some(on) = on.as_ref().filter(|on| graph.resolve(*f, on).is_none()) {
                    log::trace!(
                        target: "unknown_env",
                        "F{f}@{site} is built on {on}: {}",
                        graph.explain(*f, on)
                    );
                }
            }
            for (child, through) in &e.facts.closures {
                if graph.resolve(*f, through).is_none() {
                    log::trace!(
                        target: "unknown_env",
                        "F{f} creates F{child} with {through}: {}",
                        graph.explain(*f, through)
                    );
                }
            }
            for (through, slot, value) in &e.facts.parked {
                if graph.resolve(*f, value).is_none() {
                    log::trace!(
                        target: "unknown_env",
                        "F{f} parks {value} in {through}[{slot}]: {}",
                        graph.explain(*f, value)
                    );
                }
            }
        }
    }
    let mut expected = BTreeMap::new();
    let mut scopes = AccessScopes::new();
    for (f, e) in env {
        let raw: HashMap<u32, u32> = e.access_levels.iter().copied().collect();
        let shift = ctx.env_offset(*f);
        let mut levels = BTreeMap::new();
        for (off, through, slot, _) in &e.facts.accesses {
            let Some(&raw_level) = raw.get(off) else {
                count("access: the builder made none");
                continue;
            };
            let old = crate::ir::EnvPlan::shifted(shift, raw_level);
            let parked_key = parked_base(through)
                .and_then(|(inner, slot)| graph.resolve(*f, inner).map(|s| (s, slot)));
            let mut tally = |ok: bool| {
                if let Some(key) = parked_key {
                    let e = parked_reads.entry(key).or_default();
                    if ok {
                        e.0 += 1;
                    } else {
                        e.1 += 1;
                    }
                }
            };
            let mut found = graph.resolve(*f, through);
            // A slot that parks a scope of this function's own chain is read
            // as that level of it.
            let level = match (&found, through) {
                (None, crate::ir::env_values::Env::Closure(_)) => None,
                (None, _) => level_on_chain(graph, *f, e, through),
                _ => None,
            };
            let on_chain = level.map(crate::ir::env_values::Env::Closure);
            let through = on_chain.as_ref().unwrap_or(through);
            let mut placed = false;
            if level.is_some() {
                found = graph.resolve(*f, through);
                count("access: out of a slot, on the chain");
            } else if found.is_none() && !matches!(through, crate::ir::env_values::Env::Closure(_))
            {
                found = place(graph, *f, through, &one_scope, &walk);
                if found.is_some() {
                    count("access: out of a slot, every creator agrees");
                }
            }
            let Some(s) = found else {
                count(&format!("access: unresolved, {}", through.kind()));
                // Why, for a closure access: the first link up its chain
                // the graph does not have (S3.3).
                if let crate::ir::env_values::Env::Closure(n) = through {
                    let why = graph.why_unresolved(*f, *n);
                    count(&format!("unresolved closure: {why}"));
                    // Whether the scope read is a creation scope of a shared
                    // function the access sits in (itself at level 1, an
                    // enclosing function higher up): each of those creators
                    // reads its own copy of the body, so the graph's missing
                    // single answer is served at render (shared_bodies.rs).
                    let mut cur = Some(*f);
                    let mut shared = false;
                    for _ in 1..=*n {
                        let Some(g) = cur else { break };
                        if ctx.shared_creations.contains_key(&g) {
                            shared = true;
                            break;
                        }
                        cur = chain_parents.get(&g).map(|&(p, _)| p);
                    }
                    let place = if shared { "a shared body" } else { "elsewhere" };
                    count(&format!("unresolved closure in {place}: {why}"));
                    // S3.4: the chain's answer where it holds for every
                    // creator, else an explicit unknown rather than whatever
                    // the level model's walk reaches.
                    match chain_answer(*f, *n) {
                        Ok(r) => {
                            let l = *n;
                            if l != old {
                                levels.insert(*off, l);
                            }
                            expected.insert((*f, *off), r);
                            scopes.insert((*f, *off), (r, l));
                            placed = level.is_some();
                            count("unresolved closure: read on the chain");
                        }
                        Err(Some((g, up))) if uppers_of(g, up).is_some() => {
                            let at = uppers_of(g, up).unwrap();
                            let l = *n;
                            let named = at[&chain_parents[&g]];
                            for (s, above) in at {
                                uppers
                                    .entry(g)
                                    .or_default()
                                    .entry(s)
                                    .or_default()
                                    .insert(up, above);
                            }
                            if l != old {
                                levels.insert(*off, l);
                            }
                            expected.insert((*f, *off), named);
                            scopes.insert((*f, *off), (named, l));
                            placed = level.is_some();
                            count("unresolved closure: above the creation scope, per creator");
                        }
                        Err(Some(_)) => {
                            log::trace!(target: "unknown_env", "F{f} @{off}: creation scopes disagree, level {n}");
                            levels.insert(*off, crate::ir::UNKNOWN_ENV_LEVEL);
                            ctx.unplaced_closures.insert(*f, false);
                            count("unresolved closure: unknown, creation scopes disagree");
                        }
                        Err(None) => {
                            log::trace!(target: "unknown_env", "F{f} @{off}: chain broken, level {n}: {why}");
                            if let Some(l) = level {
                                levels.insert(*off, l);
                            }
                            ctx.guessed.push((*f, *off, level.unwrap_or(old), *slot));
                            count("unresolved closure: chain broken, level model");
                        }
                    }
                }
                if let crate::ir::env_values::Env::OfClosure(held) = through {
                    let why = graph.why_closure_env(*f, held);
                    log::trace!(target: "slots", "closure env: F{f} @{off} {through}: {why}");
                    count(&format!("unresolved closure's environment: {why}"));
                }
                // S3.4: an access through an environment loaded out of a
                // slot that the graph cannot place has no scope to name; the
                // level model would address a fake block scope keyed by the
                // slot number alone, shared with every other environment
                // parked in a slot of that number. An explicit unknown.
                if matches!(
                    through,
                    crate::ir::env_values::Env::InSlot(..)
                        | crate::ir::env_values::Env::Up(..)
                        | crate::ir::env_values::Env::OfClosure(_)
                ) {
                    levels.insert(*off, crate::ir::UNKNOWN_ENV_LEVEL);
                    let closure = matches!(through, crate::ir::env_values::Env::OfClosure(_));
                    *ctx.unplaced_closures.entry(*f).or_insert(true) &= closure;
                    log::trace!(target: "unknown_env", "F{f} @{off}: {}, {through}: {}", through.kind(), graph.explain(*f, through));
                    count(&format!("access: unknown, {}", through.kind()));
                }
                tally(placed);
                continue;
            };
            match (level_for(*f, s), to_ref(s)) {
                (Some(l), Some(r)) if l != old => {
                    levels.insert(*off, l);
                    expected.insert((*f, *off), r);
                    scopes.insert((*f, *off), (r, l));
                    count("access: level changed");
                    count(&format!("access: resolved, {}", through.kind()));
                    tally(true);
                }
                (Some(l), Some(r)) => {
                    scopes.insert((*f, *off), (r, l));
                    count("access: level kept");
                    count(&format!("access: resolved, {}", through.kind()));
                    tally(true);
                }
                // The scope may be off this function's chain (a closure's, a
                // sibling block, `make("left")` inlined beside it, or one above
                // either: Sentry's click handler reads the module through the
                // callback it is given): it has no level to reach it, but the
                // access is that scope's, and takes its name and stamp from it.
                (None, Some(r)) => {
                    scopes.insert((*f, *off), (r, old));
                    if r.1.is_some() {
                        ctx.off_chain_blocks.insert(r.0);
                    }
                    ctx.closure_reached.insert(r);
                    ctx.off_chain_reads.entry(*f).or_default().insert(r);
                    log::trace!(target: "slots", "closure env off the chain: F{f} @{off} {through} -> {r:?}");
                    count(&format!("access: off the chain, {}", through.kind()));
                    tally(true);
                }
                _ => {
                    count("access: resolved, not on the chain");
                    count(&format!(
                        "access: resolved, not on the chain, {}",
                        through.kind()
                    ));
                    tally(false);
                }
            }
        }
        if !levels.is_empty() {
            ctx.env_plans.insert(
                *f,
                crate::ir::EnvPlan {
                    levels,
                    shift,
                    drop_stores: Default::default(),
                },
            );
        }
    }
    ctx.shared_uppers = uppers;
    ctx.scope_sizes = env
        .iter()
        .flat_map(|(g, e)| e.facts.sizes.iter().map(|&(site, n)| ((*g, site), n)))
        .collect();
    ctx.fresh_slots = env
        .iter()
        .flat_map(|(f, e)| e.facts.fresh_slots.iter().map(|&slot| (*f, slot)))
        .collect();
    let (never, unfilled) = never_stored(env, graph, &scopes, to_ref, ctx);
    ctx.never_stored = never;
    ctx.changing_slots.clear();
    for (f, e) in env {
        for (_, through, slot, store) in &e.facts.accesses {
            if let Some(r) = store
                .then(|| graph.resolve(*f, through).and_then(to_ref))
                .flatten()
                .filter(|r| r.0 != *f)
            {
                ctx.changing_slots.entry((r, *slot)).or_default().insert(*f);
            }
        }
    }
    ctx.changing_seen.clear();
    for (f, e) in env {
        for (_, through, slot, _) in &e.facts.accesses {
            let at = graph.resolve(*f, through).and_then(to_ref);
            let Some((r, by)) = at.and_then(|r| Some((r, ctx.changing_slots.get(&(r, *slot))?)))
            else {
                continue;
            };
            let others = by.iter().any(|g| g != f);
            *ctx.changing_seen
                .entry(*f)
                .or_default()
                .entry((r.0 == *f, *slot))
                .or_default() |= others;
        }
    }
    ctx.unfilled = unfilled;
    ctx.made_under_shared = follows.keys().copied().collect();
    for (g, e) in env {
        for (child, _) in &e.facts.closures {
            let Some(&at) = chain_parents.get(child) else {
                continue;
            };
            let on = at.0;
            let mut cur = *g;
            for _ in 0..64 {
                if cur == on {
                    break;
                }
                // A scope every creator reaches is one variable: a single
                // declaration there serves them all.
                let own = ctx.shared_creations.get(&cur);
                let above = ctx.shared_uppers.get(&cur);
                if own.is_some_and(|c| c.values().any(|s| s.contains(&at)))
                    || above.is_some_and(|u| u.values().any(|t| t.values().any(|s| *s == at)))
                {
                    ctx.made_under_shared.insert(*child);
                    break;
                }
                let Some(&(up, _)) = chain_parents.get(&cur) else {
                    break;
                };
                cur = up;
            }
        }
    }
    // Each parking store, by whether the reads through what it parks
    // resolved. One whose reads all resolved, or that nobody reads, is
    // dropped from the output (S3.1); the parked scope must be the graph's
    // one answer for that slot, or another creator's reads could need it.
    let mut drops: BTreeMap<u32, std::collections::BTreeSet<u32>> = BTreeMap::new();
    for (f, e) in env {
        for ((through, slot, _), at) in e.facts.parked.iter().zip(&e.facts.parked_at) {
            let scope = graph.resolve(*f, through);
            let class = match scope.and_then(|s| parked_reads.get(&(s, *slot))) {
                None if scope.is_some() => "parking: store, never read",
                None => "parking: store, slot unresolved",
                Some(&(_, 0)) => "parking: store, every read resolved",
                Some(_) => "parking: store, a read unresolved",
            };
            count(class);
            if matches!(
                class,
                "parking: store, never read" | "parking: store, every read resolved"
            ) {
                drops.entry(*f).or_default().insert(*at);
            }
        }
    }
    // A plan that only drops stores moves no level: the function is rebuilt
    // unshifted (shift 0) and keeps its environment offset, so the shift
    // after the build (`shift_env_levels`) applies to it exactly as to a
    // function built without a plan, and dropping the stores is the only
    // difference between the two builds.
    let mut drop_only: std::collections::HashSet<u32> = std::collections::HashSet::new();
    for (f, set) in drops {
        let plan = ctx.env_plans.entry(f).or_insert_with(|| {
            drop_only.insert(f);
            crate::ir::EnvPlan {
                levels: BTreeMap::new(),
                shift: 0,
                drop_stores: Default::default(),
            }
        });
        plan.drop_stores = set;
    }
    let planned: Vec<u32> = ctx.env_plans.keys().copied().collect();
    for f in planned.iter().filter(|f| !drop_only.contains(f)) {
        ctx.env_offsets.remove(f);
    }
    census.insert("functions planned".to_string(), planned.len() as u32);
    let (creation, parked) = graph.conflicts();
    census.insert("conflicts: functions".to_string(), creation as u32);
    census.insert("conflicts: slots".to_string(), parked as u32);
    (census, expected, scopes)
}

type Slots = std::collections::BTreeSet<(ScopeRef, u32)>;

// The slots read somewhere and stored nowhere. A store whose scope the graph
// does not have counts against that slot number in every scope whose function
// makes the storing one, directly or below. And `ClosureContext::unfilled`.
fn never_stored(
    env: &[(u32, FunctionEnv)],
    graph: &crate::analysis::closure::scope_graph::ScopeGraph,
    scopes: &AccessScopes,
    to_ref: impl Fn(crate::analysis::closure::scope_graph::Scope) -> Option<ScopeRef>,
    ctx: &ClosureContext,
) -> (Slots, std::collections::BTreeSet<(u32, ScopeRef, u32)>) {
    let mut read = std::collections::BTreeSet::new();
    let mut stored = std::collections::BTreeSet::new();
    let mut loose: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for (f, e) in env {
        for (off, through, slot, store) in &e.facts.accesses {
            if !store {
                if let Some((r, _)) = scopes.get(&(*f, *off)) {
                    read.insert((*r, *slot));
                }
                continue;
            }
            match graph.resolve(*f, through).and_then(&to_ref) {
                Some(r) => {
                    stored.insert((r, *slot));
                }
                None => loose.entry(*slot).or_default().push(*f),
            }
        }
    }
    let made: std::collections::HashMap<u32, &[(u32, crate::ir::env_values::Env)]> = env
        .iter()
        .map(|(f, e)| (*f, e.facts.closures.as_slice()))
        .collect();
    let below = |from: u32, any: &[u32]| {
        let mut seen = std::collections::BTreeSet::new();
        let mut work = vec![from];
        while let Some(g) = work.pop() {
            if !seen.insert(g) {
                continue;
            }
            if any.contains(&g) {
                return true;
            }
            work.extend(made.get(&g).into_iter().flat_map(|c| c.iter().map(|c| c.0)));
        }
        false
    };
    read.retain(|key| {
        !stored.contains(key) && !loose.get(&key.1).is_some_and(|any| below(key.0 .0, any))
    });
    let mut unfilled = std::collections::BTreeSet::new();
    for (&f, creators) in ctx
        .shared_creations
        .iter()
        .filter(|(f, c)| c.contains_key(f))
    {
        for &r in creators.values().flatten() {
            for slot in 0..ctx.scope_sizes.get(&r).copied().unwrap_or(0) {
                let others: Vec<u32> = loose
                    .get(&slot)
                    .into_iter()
                    .flatten()
                    .copied()
                    .filter(|&g| g != f)
                    .collect();
                if !stored.contains(&(r, slot)) && (others.is_empty() || !below(r.0, &others)) {
                    unfilled.insert((f, r, slot));
                }
            }
        }
    }
    (read, unfilled)
}

// The scope each planned level should reach, by (function, offset)
// (`verify_env_plans`).
type ExpectedScopes = BTreeMap<(u32, u32), ScopeRef>;

// Each access the plan places, by (function, offset): its scope and the level
// it is built with (IDENTITY_PLAN.md A1a1).
type AccessScopes = BTreeMap<(u32, u32), (ScopeRef, u32)>;

// A1a1: the scope of every access the plan places, kept for the builder to
// address it by (A1a3), and checked against what its level reaches the way
// everything downstream reads it (`slot_owner`); the census counts both.
fn record_access_scopes(
    ctx: &mut ClosureContext,
    scopes: &AccessScopes,
    census: &mut BTreeMap<String, u32>,
) {
    for (&(f, off), &(r, level)) in scopes {
        // A block only read from the bodies that build it (Expensify F71548's
        // second inlined `inspect`) is built here, by its site (A2c).
        let known = ctx.known_scope_id(r).or_else(|| match r {
            (g, Some(site)) if ctx.site_levels.contains_key(&(g, site)) => {
                *census
                    .entry("scopes: built for its accesses".to_string())
                    .or_default() += 1;
                Some(ctx.scope_id(r))
            }
            _ => None,
        });
        let class = match known {
            None => {
                log::trace!(target: "slots", "access scope: F{f} @{off} level {level}: {r:?} never built");
                "scopes: block scope never built"
            }
            Some(id) => {
                ctx.access_scopes.entry(f).or_default().insert(off, r);
                if ctx.slot_owner(f, level) == Some(id) {
                    "scopes: the level agrees"
                } else {
                    log::trace!(target: "slots", "access scope: F{f} @{off} level {level} reaches {:?}, not {r:?}", ctx.slot_owner(f, level).map(|id| ctx.scope_ref(id)));
                    "scopes: the level disagrees"
                }
            }
        };
        *census.entry(class.to_string()).or_default() += 1;
    }
}

// The parked slot an access goes through: `InSlot(E, s)` directly, or under
// a walk up from it (`Up(InSlot(E, s), n)`).
fn parked_base(env: &crate::ir::env_values::Env) -> Option<(&crate::ir::env_values::Env, u32)> {
    match env {
        crate::ir::env_values::Env::InSlot(inner, slot) => Some((inner, *slot)),
        crate::ir::env_values::Env::Up(inner, _) => parked_base(inner),
        _ => None,
    }
}

// Whether each planned level, read the way everything downstream reads it
// (`slot_owner` over the parent chain), reaches the scope the graph gave it.
fn verify_env_plans(
    ctx: &ClosureContext,
    expected: &BTreeMap<(u32, u32), ScopeRef>,
    census: &mut BTreeMap<String, u32>,
) {
    for (&(f, off), &want) in expected {
        let Some(&level) = ctx.env_plans.get(&f).and_then(|p| p.levels.get(&off)) else {
            continue;
        };
        let class = match ctx.slot_owner(f, level) {
            Some(id) if ctx.scope_ref(id) == want => "verify: reaches its scope",
            Some(id) => {
                log::trace!(target: "slots", "env plan: F{f} @{off} level {level} reaches {:?}, not {want:?}", ctx.scope_ref(id));
                "verify: reaches another scope"
            }
            None => {
                log::trace!(target: "slots", "env plan: F{f} @{off} level {level} reaches nothing, not {want:?}");
                "verify: reaches nothing"
            }
        };
        *census.entry(class.to_string()).or_default() += 1;
    }
}
