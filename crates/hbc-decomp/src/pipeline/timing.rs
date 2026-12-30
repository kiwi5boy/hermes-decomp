// Per-pass timing of the analysis pipeline: `--log timing=debug`.
//
// Each pass takes a `Pass` from `start` and ends it with `end`; the time goes to
// the log as `[timing] <pass>: <secs>` and into a list that `summary` prints
// sorted by time, with each pass's share of the total. One `Instant` per pass,
// so the cost with the log off is two clock reads a pass.
//
// `--log timing=trace` also records each function's time in the per-function
// passes that call `each`, and `top` logs the 20 slowest per pass.

use crate::file::BytecodeFile;
use crate::ir::Statement;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const TARGET: &str = "timing";

static PASSES: Mutex<Vec<(String, Duration)>> = Mutex::new(Vec::new());
static BEGUN: Mutex<Option<Instant>> = Mutex::new(None);
// (pass, function, statements, time) for `timing=trace`.
static FUNCTIONS: Mutex<Vec<(&'static str, u32, usize, Duration)>> = Mutex::new(Vec::new());

// The start of the run `summary` measures the total from.
pub(crate) fn begin() {
    if let Ok(mut at) = BEGUN.lock() {
        *at = Some(Instant::now());
    }
}

pub(crate) fn enabled() -> bool {
    log::log_enabled!(target: TARGET, log::Level::Debug)
}

pub(crate) fn per_function() -> bool {
    log::log_enabled!(target: TARGET, log::Level::Trace)
}

#[must_use]
pub(crate) struct Pass {
    name: String,
    at: Instant,
}

pub(crate) fn start(name: impl Into<String>) -> Pass {
    Pass {
        name: name.into(),
        at: Instant::now(),
    }
}

impl Pass {
    pub(crate) fn end(self) {
        let took = self.at.elapsed();
        if !enabled() {
            return;
        }
        log::debug!(target: TARGET, "[timing] {}: {:.3}s", self.name, took.as_secs_f64());
        if let Ok(mut passes) = PASSES.lock() {
            passes.push((self.name, took));
        }
    }
}

// A time measured in pieces (say one pass's step, summed over every body),
// logged and listed like a pass that `end` closed.
pub(crate) fn record(name: &str, took: Duration) {
    if !enabled() {
        return;
    }
    log::debug!(target: TARGET, "[timing] {}: {:.3}s", name, took.as_secs_f64());
    if let Ok(mut passes) = PASSES.lock() {
        passes.push((name.to_string(), took));
    }
}

// Run `f` on one function's body, recording its time under `pass` when
// `timing=trace` is on.
pub(crate) fn each<T>(
    pass: &'static str,
    id: u32,
    body: Vec<Statement>,
    f: impl FnOnce(Vec<Statement>) -> T,
) -> T {
    if !per_function() {
        return f(body);
    }
    let n = body.len();
    let at = Instant::now();
    let out = f(body);
    let took = at.elapsed();
    if let Ok(mut fns) = FUNCTIONS.lock() {
        fns.push((pass, id, n, took));
    }
    out
}

// Record one function's time under `pass`, measured by the caller, when
// `timing=trace` is on (for passes whose per-function work isn't one closure).
pub(crate) fn note(pass: &'static str, id: u32, statements: usize, took: Duration) {
    if !per_function() {
        return;
    }
    if let Ok(mut fns) = FUNCTIONS.lock() {
        fns.push((pass, id, statements, took));
    }
}

// Per-stage time inside `generate_ir`, for `timing=trace`: each stage label
// (`identity_guard::stage`) charges the time since the previous label to that
// label, per function. `stage_end` closes the last one.
thread_local! {
    static IR_STAGE: std::cell::Cell<Option<(u32, &'static str, Instant)>> =
        const { std::cell::Cell::new(None) };
}
static IR_STAGES: Mutex<Vec<(u32, &'static str, Duration)>> = Mutex::new(Vec::new());

fn charge(now: Instant) {
    if let Some((id, name, at)) = IR_STAGE.with(std::cell::Cell::take) {
        let took = now - at;
        if let Ok(mut stages) = IR_STAGES.lock() {
            stages.push((id, name, took));
        }
    }
}

pub(crate) fn stage_begin(id: u32) {
    if !per_function() {
        return;
    }
    let now = Instant::now();
    charge(now);
    IR_STAGE.with(|s| s.set(Some((id, "F0 setup", now))));
}

// `--log stages=trace`: the stages of a function as they start, once it has taken a
// tenth of a second, so that a run that does not end shows where it is.
const STAGES: &str = "stages";

thread_local! {
    static LIVE: std::cell::Cell<Option<(u32, Instant)>> = const { std::cell::Cell::new(None) };
}

// A function's stages are its own until this is dropped: one can be built in the
// middle of another's.
#[must_use]
pub(crate) struct Live(Option<(u32, Instant)>);

impl Drop for Live {
    fn drop(&mut self) {
        LIVE.with(|l| l.set(self.0));
    }
}

pub(crate) fn live_begin(id: u32) -> Live {
    let on = log::log_enabled!(target: STAGES, log::Level::Trace);
    Live(LIVE.with(|l| l.replace(on.then(|| (id, Instant::now())))))
}

pub(crate) fn live_mark(name: &str) {
    if let Some((id, at)) = LIVE.with(std::cell::Cell::get) {
        let took = at.elapsed().as_secs_f64();
        if took > 0.1 {
            log::trace!(target: STAGES, "F{id} at {took:.1}s: {name}");
        }
    }
}

pub(crate) fn stage_mark(name: &'static str) {
    live_mark(name);
    if !per_function() {
        return;
    }
    let now = Instant::now();
    let id = IR_STAGE.with(|s| s.get().map(|(id, ..)| id));
    let Some(id) = id else {
        return;
    };
    charge(now);
    IR_STAGE.with(|s| s.set(Some((id, name, now))));
}

pub(crate) fn stage_end() {
    if !per_function() {
        return;
    }
    charge(Instant::now());
}

// The stage sums over every function, and the stages of the slowest functions.
pub(crate) fn stage_report(file: &BytecodeFile) {
    if !per_function() {
        return;
    }
    let Ok(mut stages) = IR_STAGES.lock() else {
        return;
    };
    let mut sums: std::collections::BTreeMap<&'static str, Duration> = Default::default();
    let mut per_fn: std::collections::HashMap<u32, Duration> = Default::default();
    for (id, name, d) in stages.iter() {
        *sums.entry(name).or_default() += *d;
        *per_fn.entry(*id).or_default() += *d;
    }
    let mut sorted: Vec<_> = sums.into_iter().collect();
    sorted.sort_by_key(|a| std::cmp::Reverse(a.1));
    log::trace!(target: TARGET, "[timing] IR generation stages, summed over functions:");
    for (name, d) in &sorted {
        log::trace!(target: TARGET, "[timing]   {:>9.3}s  {name}", d.as_secs_f64());
    }
    let mut fns: Vec<_> = per_fn.into_iter().collect();
    fns.sort_by_key(|a| std::cmp::Reverse(a.1));
    for (id, total) in fns.iter().take(8) {
        let mut of: std::collections::BTreeMap<&'static str, Duration> = Default::default();
        for (_, name, d) in stages.iter().filter(|(i, ..)| i == id) {
            *of.entry(name).or_default() += *d;
        }
        let mut of: Vec<_> = of.into_iter().collect();
        of.sort_by_key(|a| std::cmp::Reverse(a.1));
        let parts: Vec<String> = of
            .iter()
            .take(6)
            .map(|(n, d)| format!("{n} {:.0}ms", d.as_secs_f64() * 1000.0))
            .collect();
        log::trace!(
            target: TARGET,
            "[timing]   F{id:<7} {:<28} {:>9.1}ms: {}",
            super::get_function_name(file, *id),
            total.as_secs_f64() * 1000.0,
            parts.join(", ")
        );
    }
    stages.clear();
}

// The 20 slowest functions of each pass `each` recorded, then forget them.
pub(crate) fn top(file: &BytecodeFile) {
    if !per_function() {
        return;
    }
    let Ok(mut fns) = FUNCTIONS.lock() else {
        return;
    };
    let mut passes: Vec<&'static str> = Vec::new();
    for (p, ..) in fns.iter() {
        if !passes.contains(p) {
            passes.push(p);
        }
    }
    for pass in passes {
        let mut of: Vec<_> = fns.iter().filter(|(p, ..)| *p == pass).collect();
        let total: Duration = of.iter().map(|(.., d)| *d).sum();
        of.sort_by_key(|a| std::cmp::Reverse(a.3));
        log::trace!(
            target: TARGET,
            "[timing] slowest in {pass} ({} functions, {:.3}s summed over threads):",
            of.len(),
            total.as_secs_f64()
        );
        for (_, id, n, d) in of.iter().take(20) {
            let share = if total.is_zero() {
                0.0
            } else {
                d.as_secs_f64() / total.as_secs_f64() * 100.0
            };
            log::trace!(
                target: TARGET,
                "[timing]   F{id:<7} {:<32} {n:>6} stmts {:>10.1}ms {share:>5.1}%",
                super::get_function_name(file, *id),
                d.as_secs_f64() * 1000.0
            );
        }
    }
    fns.clear();
}

// Every pass `end` recorded, slowest first, with its share of the time since
// `begin`.
pub(crate) fn summary() {
    if !enabled() {
        return;
    }
    let Some(total) = BEGUN.lock().ok().and_then(|at| at.map(|t| t.elapsed())) else {
        return;
    };
    let Ok(mut passes) = PASSES.lock() else {
        return;
    };
    // A part of a pass (`W16g/ plan`) is listed under the passes, not added
    // to the timed total.
    let mut sorted: Vec<_> = passes
        .iter()
        .filter(|(n, _)| !n.contains("/ "))
        .cloned()
        .collect();
    let mut parts: Vec<_> = passes
        .iter()
        .filter(|(n, _)| n.contains("/ "))
        .cloned()
        .collect();
    sorted.sort_by_key(|a| std::cmp::Reverse(a.1));
    parts.sort_by_key(|a| std::cmp::Reverse(a.1));
    let timed: Duration = sorted.iter().map(|(_, d)| *d).sum();
    log::debug!(
        target: TARGET,
        "[timing] summary: {} passes, {:.1}s timed of {:.1}s",
        sorted.len(),
        timed.as_secs_f64(),
        total.as_secs_f64()
    );
    for (name, d) in &sorted {
        log::debug!(
            target: TARGET,
            "[timing]   {:>8.2}s {:>5.1}%  {name}",
            d.as_secs_f64(),
            d.as_secs_f64() / total.as_secs_f64().max(1e-9) * 100.0
        );
    }
    if !parts.is_empty() {
        log::debug!(target: TARGET, "[timing] parts of passes:");
        for (name, d) in parts.iter().filter(|(_, d)| d.as_secs_f64() >= 0.05) {
            log::debug!(
                target: TARGET,
                "[timing]   {:>8.2}s {:>5.1}%  {name}",
                d.as_secs_f64(),
                d.as_secs_f64() / total.as_secs_f64().max(1e-9) * 100.0
            );
        }
    }
    passes.clear();
}
