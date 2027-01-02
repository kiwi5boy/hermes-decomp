pub mod arrays;
mod builtins;
pub mod call_originals;
mod catch_store;
pub mod chain_access;
mod class_patterns;
mod cleanup;
mod codegen;
pub mod creation_factory;
pub mod data_flow;
pub mod default_params;
pub mod destructuring;
pub mod exports;
pub mod generator;
pub mod helper_census;
mod hoist_closures;
mod inline;
pub mod inlined_slices;
pub mod logic_patterns;
pub mod logic_simplify;
mod module_hoist;
mod name_inference;
pub mod numeric;
pub mod objects;
mod optimize;
pub(crate) mod patterns;
mod propagate;
mod simplify;
pub mod spread_rest;
pub mod ssa;
pub mod ternary_returns;
mod uninline;
pub use catch_store::store_caught_registers;
pub use uninline::{uninline_closure_calls, UninlineInput, UninlineStats};
mod unused_objects;
mod var_kind;
pub mod var_naming;
pub mod worklet_source;

pub use chain_access::optimize_chain_access;
pub use class_patterns::{
    detect_class_patterns, rebuild_babel_classes, restore_constructor_this,
    restore_inlined_constructors,
};
pub use cleanup::advanced::cleanup_advanced;
pub use cleanup::cleanup_statements;
pub use codegen::{
    body_hole, drop_parent_reads, method_homes, reads_super, Codegen, CodegenOptions, FunctionText,
    MethodHomes, NestedFacts, OffsetSites, Sites, BODY_HOLE,
};
pub(crate) use codegen::{module_returns::end_module_without_return, template_lines, text_edits};
pub use default_params::transform_default_params;
pub use destructuring::{
    detect_destructuring, detect_iterator_destructuring, reconstruct_babel_array_destructuring,
    reconstruct_v98_array_destructuring,
};
pub use generator::{
    cleanup_generator_comments, detect_generator_patterns, drop_initial_suspend,
    has_generator_patterns, is_generator_state_machine_v98, lift_generator_v98, prologue_acts,
    reconstruct_generator_v98, simplify_state_machine, try_reconstruct_generator_v98,
};
pub use hoist_closures::{hoist_repeated_closures, hoist_repeated_closures_checked};
pub(crate) use inline::eval_order::{nature_of, nature_of_statement, Nature};
pub(crate) use inline::Changing;
pub use inline::{
    assigned_here_first, assigned_only_in_blocks, assigned_only_in_loops, cleanup_noise,
    eliminate_immutable_aliases, extra_writes_from_nested_bodies,
    extra_writes_from_nested_bodies_of, extra_writes_from_nested_writes_of, fold_array_literals,
    fold_object_literals, inline_expressions, inline_named_variables,
    inline_named_variables_keeping, insert_declarations, insert_declarations_with_extra_writes,
    insert_declarations_with_outer, insert_declarations_with_slots, loop_variables,
    make_sanitized_names_distinct, name_private_method_callees, rename_reserved_words,
    separate_slots_from_reused_locals, simplify_arguments_copy, store_shared_loop_variables,
    strip_hermes_this, NestedWrites, SlotReads,
};
pub use inline::{
    names_used_by_descendants, names_used_by_descendants_in, one_slot_names,
    outer_names_read_below, outer_names_used_by_descendants, renamed_reserved,
};
pub use inline::{
    note_class_method_stores, separate_own_slots_from_captures, split_same_spelled_locals,
};
pub use logic_simplify::simplify_logic_advanced;
pub use module_hoist::{hoist_module_loaders, hoist_module_loaders_checked, name_dynamic_imports};
pub use name_inference::infer_names;
pub use objects::{
    close_own_stores, fold_slot_index_fills, fold_slot_index_fills_nested, open_own_stores,
    put_literals_in_fills, put_methods_back, sink_literals_to_fills, transform_object_literals,
};
pub(crate) mod collapse_registry;
pub use builtins::lower_hermes_builtins;
pub use collapse_registry::collapse_metro_registry;
pub use logic_patterns::transform_logic;
pub use numeric::drop_known_numeric;
pub use optimize::{
    eliminate_dead_stores, flatten_call_guards, flatten_deep_throws, fold_builtin_guards,
    keep_unused_reads, optimize_statements, remove_dead_temp_bindings,
    remove_dead_temp_bindings_keeping, repair_switch_clobbers, unused_reads,
};
pub use patterns::{
    convert_while_true_loops, detect_for_in_loops, detect_for_of_loops, detect_legacy_for_of,
    detect_patterns, detect_short_circuit_logic, expand_iterator_steps, fold_guarded_loops,
    reconstruct_jsx, reconstruct_jsx_timed, restore_hoisted_iterator_steps, unpark_for_in_state,
    unpark_for_of_state, UNRECOVERED_FOR_IN,
};
pub use propagate::{
    drop_set_globals, propagate, propagate_copies, resolve_global_reads, PropagationConfig,
};
pub use simplify::{settle_truth, simplify_expr, simplify_statements, simplify_stmt};
pub use spread_rest::{fold_named_spreads, transform_spread_rest};
pub use ssa::transform_to_ssa;
pub use ternary_returns::optimize_ternary_returns;
pub use unused_objects::drop_unused_objects;
pub use var_kind::promote_const_bindings;
pub use var_naming::{
    infer_variable_names, inherit_slot_names, name_components, rename_closure_variables,
    rename_closure_variables_cross_function, rename_closures_from_definitions, sanitize_slot_names,
    sync_slot_names,
};
pub use worklet_source::{collect_worklet_sources, WorkletSources};
