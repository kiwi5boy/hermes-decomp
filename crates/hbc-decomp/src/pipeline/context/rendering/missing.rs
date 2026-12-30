// Functions that are referenced by id but never made it into `all_ir` (IR
// generation failed, or the body was dropped) render as `{ ... }`. Rebuild
// each one from bytecode and render it against the bodies we already have.
// A factory is skipped: its source is already the module itself. A body over
// the size cap is skipped too, so one giant object copied into a thousand
// schemas cannot multiply the output.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use rayon::prelude::*;

use crate::file::BytecodeFile;
use crate::ir::Statement;
use crate::opcode::BytecodeFormat;
use crate::pipeline::get_function_params;
use crate::pipeline::{generate_ir, DecompileOptionsV2};

use super::PipelineContext;

const MAX_FILLED_BODY_CHARS: usize = 48_000;
const MAX_FILLED_FUNCTIONS: usize = 4_096;

pub(super) fn ids_referenced_but_missing(
    prepared: &BTreeMap<u32, (Vec<String>, Vec<Statement>)>,
    have: &BTreeMap<u32, String>,
    factories: &BTreeMap<u32, u32>,
) -> Vec<u32> {
    let mut ids = Vec::new();
    let mut seen = BTreeSet::new();
    for (_, stmts) in prepared.values() {
        let mut refs = Vec::new();
        super::collect_function_refs(stmts, &mut refs);
        for id in refs {
            if !have.contains_key(&id) && !factories.contains_key(&id) && seen.insert(id) {
                ids.push(id);
            }
        }
    }
    if ids.len() > MAX_FILLED_FUNCTIONS {
        log::debug!(
            "[pipeline] inline bodies: {} missing ids, only {} rebuilt",
            ids.len(),
            MAX_FILLED_FUNCTIONS
        );
    }
    ids.truncate(MAX_FILLED_FUNCTIONS);
    ids
}

type Body = (Vec<String>, Vec<crate::ir::Statement>);

impl PipelineContext {
    // `have` is the map of rendered bodies; each body recovered here is also
    // inserted into it, so the next pass renders against it. The bodies
    // recovered are returned too.
    pub(super) fn render_missing_from_bytecode(
        &self,
        file: &BytecodeFile,
        missing: &[u32],
        prepared: &BTreeMap<u32, (Vec<String>, Vec<crate::ir::Statement>)>,
        have: &mut BTreeMap<u32, String>,
        imports: &Arc<BTreeMap<u32, String>>,
    ) -> BTreeMap<u32, (String, Body)> {
        let Ok(format) = BytecodeFormat::for_version(file.header.version) else {
            return BTreeMap::new();
        };
        // The pipeline's own options. `default()` turns structure recovery off,
        // so a body filled in here printed as `goto B1` and bare labels.
        let options = DecompileOptionsV2::optimized();
        let mut out = BTreeMap::new();
        // Inner functions are missing too. Each pass renders against what the
        // previous pass just recovered, so a method body exists before the
        // object that stores it. Within a pass every body renders against the
        // same map, so the ids are rebuilt in parallel; `missing` holds each id
        // once, and the results keep its order.
        for _ in 0..4 {
            let map = Arc::new(std::mem::take(have));
            let gained: Vec<(u32, (String, Body))> = missing
                .par_iter()
                .filter_map(|&id| {
                    // Factories are referenced too. A real module body is far past
                    // the size cap below and is left as a hole. A small function
                    // that was registered as a module still has a body worth inlining.
                    let stmts = generate_ir(
                        file,
                        &format,
                        id,
                        &options,
                        self.closure_ctx.as_ref(),
                        false,
                    )
                    .ok()?;
                    let params = get_function_params(file, id, &stmts);
                    let rendered = self.render_one_body(
                        file,
                        id,
                        (&params, &stmts),
                        prepared,
                        &map,
                        Some(imports),
                    );
                    if rendered.len() > MAX_FILLED_BODY_CHARS || hole_only(&rendered) {
                        return None;
                    }
                    let prev = map
                        .get(&id)
                        .map(|s| s.matches(crate::transforms::BODY_HOLE).count())
                        .unwrap_or(usize::MAX);
                    (rendered.matches(crate::transforms::BODY_HOLE).count() < prev)
                        .then_some((id, (rendered, (params, stmts))))
                })
                .collect();
            *have = Arc::try_unwrap(map).unwrap_or_else(|a| (*a).clone());
            if gained.is_empty() {
                break;
            }
            for (id, body) in gained {
                have.insert(id, body.0.clone());
                out.insert(id, body);
            }
        }
        out
    }
}

fn hole_only(rendered: &str) -> bool {
    let holes = rendered.matches(crate::transforms::BODY_HOLE).count();
    holes == 1 && rendered.trim().ends_with("*/ }") && rendered.len() < 80
}
