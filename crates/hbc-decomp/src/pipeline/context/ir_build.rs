// Metro registry + parallel optimized IR generation.
use super::super::{apply_register_naming, generate_ir, DecompileOptionsV2};
use super::PipelineContext;
use crate::file::BytecodeFile;
use crate::ir::Statement;
use crate::opcode::BytecodeFormat;
use crate::transforms;
use std::collections::BTreeMap;

impl PipelineContext {
    // The modules the entry function registers: their ids, factories and dependencies.
    // Their names and exports come from the later stages.
    pub fn build_metro_registry(
        file: &BytecodeFile,
        format: &BytecodeFormat,
    ) -> crate::analysis::MetroRegistry {
        let t = std::time::Instant::now();
        let raw_options = DecompileOptionsV2 {
            resolve_strings: true,
            ..DecompileOptionsV2::default()
        };

        let mut registry = crate::analysis::MetroRegistry::new();
        let global_idx = file.header.global_code_index;
        // function_id -> declared parameter count (this-excluded), so Metro
        // factory roles are derived from the real arity (4-param classic vs
        // 7-param modern with importDefault/importAll).
        let param_counts: std::collections::HashMap<u32, u32> = file
            .function_headers
            .iter()
            .enumerate()
            .map(|(id, h)| (id as u32, h.param_count().saturating_sub(1)))
            .collect();
        if let Ok(stmts) = generate_ir(file, format, global_idx, &raw_options, None, false) {
            registry.analyze_statements_with_params(&stmts, &param_counts);
        }
        log::debug!(
            "[pipeline] metro detection: {:.2?} ({} modules)",
            t.elapsed(),
            registry.modules.len()
        );
        registry
    }

    // Phase 2: Generate optimized IR in parallel, then run closure analysis sequentially.
    pub(super) fn generate_all_optimized_ir(
        file: &BytecodeFile,
        format: &BytecodeFormat,
        options: &DecompileOptionsV2,
        registry: &crate::analysis::MetroRegistry,
        closure_ctx: &mut Option<crate::analysis::ClosureContext>,
    ) -> BTreeMap<u32, Vec<Statement>> {
        use rayon::prelude::*;

        use crate::pipeline::timing;
        use std::sync::atomic::{AtomicU64, Ordering};
        use std::time::{Duration, Instant};

        // Summed over threads, per step, when `timing=debug` is on.
        let timed = timing::enabled();
        let steps: [AtomicU64; 4] = Default::default();
        let lap = |at: &mut Instant, step: usize| {
            if timed {
                let now = Instant::now();
                steps[step].fetch_add((now - *at).as_nanos() as u64, Ordering::Relaxed);
                *at = now;
            }
        };

        if let Some(ctx) = closure_ctx.as_mut() {
            ctx.module_factories = registry.function_to_module.keys().copied().collect();
        }
        let t = std::time::Instant::now();
        let build = |i: u32, ctx_ref: Option<&crate::analysis::ClosureContext>| {
            let begun = Instant::now();
            let mut at = begun;
            timing::stage_begin(i);
            let stmts = generate_ir(file, format, i, options, ctx_ref, false)
                .map_err(|e| log::debug!("[pipeline] IR gen failed for func {i}: {e}"));
            timing::stage_end();
            let stmts = stmts.ok()?;
            lap(&mut at, 0);
            let named = apply_register_naming(stmts, file, i);
            lap(&mut at, 1);
            let semantic = transforms::infer_variable_names(named);
            lap(&mut at, 2);
            let mut final_stmts = semantic;
            crate::transforms::simplify_statements(&mut final_stmts);
            lap(&mut at, 3);
            timing::note("W3-W4 IR generation", i, final_stmts.len(), begun.elapsed());
            Some((i, final_stmts))
        };
        let mut all_ir: BTreeMap<u32, Vec<Statement>> = {
            let ctx_ref = closure_ctx.as_ref();
            let built: Vec<_> = (0..file.header.function_count)
                .into_par_iter()
                .map(|i| build(i, ctx_ref))
                .collect();
            built.into_iter().flatten().collect()
        };
        log::debug!(
            "[pipeline] optimized IR generation (parallel): {:.2?}",
            t.elapsed()
        );
        if timed {
            for (step, name) in [
                "W3-W4/ generate_ir (summed)",
                "W3-W4/ register naming (summed)",
                "W3-W4/ infer variable names (summed)",
                "W3-W4/ simplify (summed)",
            ]
            .iter()
            .enumerate()
            {
                timing::record(
                    name,
                    Duration::from_nanos(steps[step].load(Ordering::Relaxed)),
                );
            }
        }

        // A machine left raw because of what a `.return` would run, in an async
        // function, which nothing calls `.return` on: read again, knowing it.
        let t = std::time::Instant::now();
        if let Some(ctx) = closure_ctx.as_mut() {
            let raw: Vec<u32> = all_ir
                .par_iter()
                .filter(|(_, body)| transforms::is_generator_state_machine_v98(body))
                .map(|(&i, _)| i)
                .collect();
            if !raw.is_empty() {
                ctx.awaited_machines =
                    super::awaited::awaited_machines(&raw, &all_ir, registry, ctx);
                let ctx_ref = Some(&*ctx);
                let again: Vec<_> = ctx
                    .awaited_machines
                    .par_iter()
                    .map(|&i| build(i, ctx_ref))
                    .collect();
                all_ir.extend(again.into_iter().flatten());
            }
        }
        timing::record("W3-W4/ awaited machines", t.elapsed());

        let t = std::time::Instant::now();
        if let Some(ctx) = closure_ctx.as_mut() {
            for (&i, final_stmts) in &all_ir {
                ctx.analyze_function(i, final_stmts);
            }
        }
        if let Some(ctx) = closure_ctx.as_mut() {
            ctx.propagate_async_to_generators();
            let made: std::collections::BTreeSet<u32> =
                ctx.generator_functions.iter().copied().collect();
            ctx.babel_async = super::awaited::babel_async(&made, &all_ir, registry, ctx);
            log::debug!(
                "[pipeline] given to Babel's asyncToGenerator: {} of {} generators",
                ctx.babel_async.len(),
                made.len()
            );
        }
        log::debug!("[pipeline] closure analyze + insert: {:.2?}", t.elapsed());
        timing::record("W3-W4/ closure analyze + insert", t.elapsed());
        timing::top(file);
        timing::stage_report(file);
        all_ir
    }
}
