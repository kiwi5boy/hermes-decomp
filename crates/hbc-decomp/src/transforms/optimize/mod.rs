mod builtin_guard;
mod call_guard;
mod dead_assign;
mod dead_bindings;
pub(crate) mod invert;
mod merge_returns;
mod switch_clobber;
pub(crate) mod ternary;
#[cfg(test)]
mod tests;
mod unused_reads;

use crate::ir::Statement;

use dead_assign::remove_dead_assignments;
use invert::invert_empty_ifs;
use merge_returns::merge_sequential_returns;
use ternary::detect_ternaries;

// Dead-store elimination usable on its own late in the pipeline (after naming),
// where a reused slot's dead stores are consecutive and named. Drops a store whose
// value is never read before the next store, keeping a side-effecting call.
pub use builtin_guard::fold_builtin_guards;
pub(crate) use call_guard::non_function_guard;
pub use call_guard::{flatten_call_guards, flatten_deep_throws};
pub use dead_bindings::{remove_dead_temp_bindings, remove_dead_temp_bindings_keeping};
pub use switch_clobber::repair_switch_clobbers;
pub(crate) use unused_reads::reads_property;
pub use unused_reads::{keep_unused_reads, unused_reads};

// `captured` holds the names a nested function uses.
pub fn eliminate_dead_stores(
    stmts: Vec<Statement>,
    captured: &std::collections::HashSet<String>,
) -> Vec<Statement> {
    remove_dead_assignments(stmts, captured)
}

pub fn optimize_statements(stmts: Vec<Statement>) -> Vec<Statement> {
    crate::pipeline::timing::stage_mark("F6/ invert");
    let stmts = invert_empty_ifs(stmts);
    crate::pipeline::timing::stage_mark("F6/ ternaries");
    let stmts = detect_ternaries(stmts);
    crate::pipeline::timing::stage_mark("F6/ dead assignments");
    let stmts = remove_dead_assignments(stmts, &std::collections::HashSet::new());
    crate::pipeline::timing::stage_mark("F6/ merge returns");
    merge_sequential_returns(stmts)
}
