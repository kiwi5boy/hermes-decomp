// Functions that are referenced by id but never made it into `all_ir` (IR
// generation failed, or the body was dropped) render as `{ ... }`. Rebuild
// each one from bytecode, to print with the others.
// A factory is skipped: its source is already the module itself. A body over
// the size cap is skipped too, so one giant object copied into a thousand
// schemas cannot multiply the output.

use std::collections::{BTreeMap, BTreeSet};

use rayon::prelude::*;

use crate::analysis::closure::bindings::Bodies;
use crate::file::BytecodeFile;
use crate::ir::Statement;
use crate::opcode::BytecodeFormat;
use crate::pipeline::get_function_params;
use crate::pipeline::{generate_ir, DecompileOptionsV2};
use crate::transforms::FunctionText;

use super::PipelineContext;

const MAX_FILLED_BODY_CHARS: usize = 48_000;
const MAX_FILLED_FUNCTIONS: usize = 4_096;

pub(super) fn ids_referenced_but_missing(
    prepared: &BTreeMap<u32, (Vec<String>, Vec<Statement>)>,
    factories: &BTreeMap<u32, u32>,
) -> Vec<u32> {
    let mut ids = Vec::new();
    let mut seen = BTreeSet::new();
    for (_, stmts) in prepared.values() {
        let mut refs = Vec::new();
        super::collect_function_refs(stmts, &mut refs);
        for id in refs {
            if !prepared.contains_key(&id) && !factories.contains_key(&id) && seen.insert(id) {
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

impl PipelineContext {
    // The parameters and statements of each.
    pub(super) fn build_missing_from_bytecode(&self, file: &BytecodeFile, ids: &[u32]) -> Bodies {
        let Ok(format) = BytecodeFormat::for_version(file.header.version) else {
            return BTreeMap::new();
        };
        // The pipeline's own options. `default()` turns structure recovery off,
        // so a body filled in here printed as `goto B1` and bare labels.
        let options = DecompileOptionsV2::optimized();
        let ctx = self.closure_ctx.as_ref();
        ids.par_iter()
            .filter_map(|&id| {
                let stmts = generate_ir(file, &format, id, &options, ctx, false).ok()?;
                Some((id, (get_function_params(file, id, &stmts), stmts)))
            })
            .collect()
    }
}

// Whether a function built here goes into those that make it. A module's body is far
// past the size and stays a hole; a small one registered as a module is worth it.
pub(super) fn worth_keeping(text: &FunctionText) -> bool {
    let (holes, text) = (text.holes(), text.as_str());
    let hole_only = holes == 1 && text.trim().ends_with("*/ }") && text.len() < 80;
    text.len() <= MAX_FILLED_BODY_CHARS && !hole_only
}
