// What ESM output changes after a module's statements rendered: the names it
// rewrites as text and the statements it leaves out. Recorded for the
// wrong-variable check (analysis/closure/bindings.rs), which walks the IR and
// has to spell each name the way it printed. Off unless `start` was called on
// this thread, so a normal run pays one thread-local read per edit.

use crate::analysis::closure::bindings::TextEdits;
use std::cell::RefCell;
use std::collections::HashSet;

thread_local! {
    static EDITS: RefCell<Option<TextEdits>> = const { RefCell::new(None) };
}

fn with(f: impl FnOnce(&mut TextEdits)) {
    EDITS.with(|e| {
        if let Some(e) = e.borrow_mut().as_mut() {
            f(e);
        }
    });
}

pub(crate) fn start() {
    EDITS.with(|e| *e.borrow_mut() = Some(TextEdits::default()));
}

pub(crate) fn take() -> TextEdits {
    EDITS.with(|e| e.borrow_mut().take()).unwrap_or_default()
}

// `old` became `new` in the factory's own statements.
pub(super) fn factory(old: &str, new: &str) {
    with(|e| e.factory.push((old.to_string(), new.to_string())));
}

// `old` became `new` everywhere in the module's text.
pub(super) fn all(old: &str, new: &str) {
    with(|e| e.all.push((old.to_string(), new.to_string())));
}

// Two locals of one export of one module, folded into `new` (everywhere).
pub(super) fn one_import(old: &str, new: &str) {
    all(old, new);
    with(|e| e.one_import.push((old.to_string(), new.to_string())));
}

// Two modules imported under `old`: the later import became `new`, and so did
// every use of `old` in the text.
pub(super) fn second_import(old: &str, new: &str) {
    all(old, new);
    with(|e| {
        e.second_import.insert(new.to_string());
    });
}

// The factory's top-level statement `i` does not print.
pub(super) fn skipped(i: usize) {
    with(|e| {
        e.skipped.insert(i);
    });
}

// One recorded as skipped that prints after all.
pub(super) fn printed(i: usize) {
    with(|e| {
        e.skipped.remove(&i);
    });
}

pub(super) fn nothing_printed() {
    with(|e| e.nothing_printed = true);
}

// The names a module's printed text binds at its top level.
pub(crate) fn top_level_names(text: &str) -> HashSet<String> {
    let lines: Vec<String> = text
        .lines()
        .filter(|l| l.starts_with(|c: char| c.is_ascii_lowercase()))
        .map(str::to_string)
        .collect();
    super::esm_gen::top_level_bound_names(&[], &lines, &[])
        .into_iter()
        .map(str::to_string)
        .collect()
}
