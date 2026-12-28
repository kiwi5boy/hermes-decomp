pub(crate) mod for_in;
mod for_in_state;
mod for_loop;
mod for_of;
mod guarded_dowhile;
mod while_true;

pub use for_in::{detect_for_in_loops, UNRECOVERED_FOR_IN};
pub use for_in_state::unpark_for_in_state;
pub use for_loop::detect_for_loops;
pub use for_of::{
    detect_for_of_loops, detect_legacy_for_of, expand_iterator_steps, fold_babel_for_of,
    restore_hoisted_iterator_steps, unpark_for_of_state,
};
pub use guarded_dowhile::fold_guarded_loops;
pub use while_true::convert_while_true_loops;
