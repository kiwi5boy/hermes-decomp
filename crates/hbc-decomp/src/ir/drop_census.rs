// The `x = x` drop census (BINDING_MODEL.md §5 step 1): how many self-assignments
// the passes drop where the two sides are different variables.
//
// `Var` compares by spelling (types.rs), so `x = x` is dropped as noise in
// `cleanup_noise` and in codegen even when the target and the value carry two
// identities, a slot and a local, or two registers. Each such drop merges two
// variables silently. This counts them by site and kind, with a capped sample
// of where they happen. Log only: nothing here changes what is dropped.
//
// On under `RUST_LOG=binding=debug` (totals and samples) or `binding=trace`
// (also each drop as it happens); otherwise each call costs one load of a
// cached flag. Measure with `--no-cache`: a cached function's IR is not
// rebuilt, so its drops are not seen.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, OnceLock};

use super::{Identity, Var};

pub const TARGET: &str = "binding";

// Where a drop happens.
pub const CLEANUP_ASSIGN: &str = "cleanup x = x";
// `slot = local` dropped after `stamp_merged` made the local's other references
// the slot's: a merge on purpose, not a lost store.
pub const CLEANUP_RESTAMPED: &str = "cleanup restamped";
pub const CLEANUP_LET: &str = "cleanup let x = x";
pub const CODEGEN_LET: &str = "codegen let x = x";
pub const CODEGEN_ASSIGN: &str = "codegen x = x";
// A store of one spelling in a class method's copy of its body, which codegen
// then drops (counted again there): not a drop of its own.
pub const CLASS_METHOD: &str = "in class method";

const SAMPLES: usize = 12;

static ON: OnceLock<bool> = OnceLock::new();

pub fn enabled() -> bool {
    *ON.get_or_init(|| log::log_enabled!(target: TARGET, log::Level::Debug))
}

// One dropped store, as a variable pair: its site, both identities, the
// function it was dropped in and the spelling.
type Key = (
    &'static str,
    Option<Identity>,
    Option<Identity>,
    u32,
    String,
);

#[derive(Default)]
struct State {
    // pair -> (drops, order first seen)
    pairs: HashMap<Key, (u64, u64)>,
    next: u64,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

// What one side of the store is.
fn side(id: Option<Identity>) -> &'static str {
    match id {
        Some(Identity::Slot(_)) => "slot",
        Some(Identity::Local(l)) if l.is_param() => "param",
        Some(Identity::Local(l)) if l.is_made() => "made",
        Some(Identity::Local(_)) => "reg",
        None => "none",
    }
}

// The function an identity belongs to: the function whose body holds a slot's
// environment, or a local's function, each through `scope_function`, which maps
// a block scope to the function that built it and a lifted generator's body to
// the wrapper that took it over.
fn home(id: Option<Identity>, scope_function: &dyn Fn(u32) -> u32) -> Option<u32> {
    match id {
        Some(Identity::Slot(s)) => Some(scope_function(s.owner)),
        Some(Identity::Local(l)) => Some(scope_function(l.function)),
        None => None,
    }
}

// `target <- value` by side, or `same` when both carry one identity; ` across`
// when the two belong to different functions: a variable of an inlined body,
// or of a shared body's copy, stored into or read from another function's.
pub fn kind(
    target: Option<Identity>,
    value: Option<Identity>,
    scope_function: &dyn Fn(u32) -> u32,
) -> String {
    match (target, value) {
        (Some(a), Some(b)) if a == b => "same".to_string(),
        _ => {
            let across = matches!(
                (home(target, scope_function), home(value, scope_function)),
                (Some(a), Some(b)) if a != b
            );
            format!(
                "{}<-{}{}",
                side(target),
                side(value),
                if across { " across" } else { "" }
            )
        }
    }
}

// The group a kind is summed into, as BINDING_MODEL.md §5 names them.
pub fn group(kind: &str) -> &'static str {
    let Some((t, v)) = kind.split_once("<-") else {
        return "same identity";
    };
    let (v, across) = match v.strip_suffix(" across") {
        Some(v) => (v, true),
        None => (v, false),
    };
    let local = |s: &str| s == "reg" || s == "made";
    let g = match (t, v) {
        ("none", _) | (_, "none") => "no identity",
        ("slot", "slot") => "slot/slot",
        ("slot", "param") | ("param", "slot") => "param/slot",
        ("slot", x) | (x, "slot") if local(x) => "slot/local",
        ("param", _) | (_, "param") => "param/local",
        _ => "local/local",
    };
    if !across {
        return g;
    }
    match g {
        "slot/slot" => "slot/slot across",
        "param/slot" => "param/slot across",
        "slot/local" => "slot/local across",
        "param/local" => "param/local across",
        _ => "local/local across",
    }
}

fn function_of(target: &Var, value: &Var) -> u32 {
    super::current_function()
        .or(target.local.map(|l| l.function))
        .or(value.local.map(|l| l.function))
        .or(target.slot.map(|s| s.owner))
        .unwrap_or(u32::MAX)
}

// A store `target = value` (or `let target = value`) is being dropped at `site`
// because the two are spelled alike.
pub fn record(site: &'static str, target: &Var, value: &Var) {
    if site != CLASS_METHOD && crate::analysis::closure::bindings::enabled() {
        super::merges::dropped(target, value);
    }
    if !enabled() {
        return;
    }
    let key = (
        site,
        target.identity(),
        value.identity(),
        function_of(target, value),
        target.name.clone(),
    );
    log::trace!(
        target: TARGET,
        "drop at {site}: F{} `{}`: {:?} <- {:?}",
        key.3,
        key.4,
        key.1,
        key.2
    );
    let Ok(mut st) = STATE.lock() else { return };
    let st = st.get_or_insert_with(State::default);
    let next = st.next;
    let e = st.pairs.entry(key).or_insert((0, next));
    if e.0 == 0 {
        st.next += 1;
    }
    e.0 += 1;
}

// Stores named apart instead of dropped (BINDING_MODEL.md §5 step 2), by what
// was split: count and a capped sample.
static SPLITS: Mutex<BTreeMap<&'static str, (u64, Vec<String>)>> = Mutex::new(BTreeMap::new());

pub const SPLIT_SLOT: &str = "slot named apart";
pub const SPLIT_LOCAL: &str = "local named apart";
// A store of one spelling kept merged: printing the two as one reads the same.
pub const MERGE_SAFE: &str = "kept merged (equivalent)";
// A slot read from a body outside the one storing into it: left merged.
pub const SPLIT_SLOT_LEFT: &str = "slot left (read outside the storing body)";

// One variable named apart from another of its spelling; `sample` describes it.
pub fn split(what: &'static str, sample: impl FnOnce() -> String) {
    if !enabled() {
        return;
    }
    let Ok(mut m) = SPLITS.lock() else { return };
    let e = m.entry(what).or_default();
    e.0 += 1;
    if e.1.len() < SAMPLES {
        e.1.push(sample());
    }
}

fn report_splits() {
    let Some(m) = SPLITS.lock().ok().map(|mut m| std::mem::take(&mut *m)) else {
        return;
    };
    for (what, (n, s)) in &m {
        log::debug!(target: TARGET, "x = x {what}: {n}");
        for line in s {
            log::debug!(target: TARGET, "    {line}");
        }
    }
}

fn show(id: Option<Identity>) -> String {
    match id {
        Some(Identity::Slot(s)) => format!("slot {}:{}", s.owner, s.slot),
        Some(Identity::Local(l)) if l.is_param() => {
            format!("param {}#{}", l.function, l.param_index().unwrap_or(0))
        }
        Some(Identity::Local(l)) if l.is_made() => format!("made {}", l.function),
        Some(Identity::Local(l)) => format!("reg {}:{}", l.function, l.reg),
        None => "none".to_string(),
    }
}

// Logs and clears the census. `scope_function` maps a scope id to the function
// whose body it belongs to (`ClosureContext::scope_function`), so a block
// scope's slot and its own function's local are not counted as across.
pub fn report(scope_function: &dyn Fn(u32) -> u32) {
    if !enabled() {
        return;
    }
    report_splits();
    let Some(st) = STATE.lock().ok().and_then(|mut s| s.take()) else {
        log::debug!(target: TARGET, "x = x drops: none");
        return;
    };
    let mut pairs: Vec<_> = st.pairs.into_iter().collect();
    pairs.sort_by_key(|(_, (_, order))| *order);
    // (site, kind) -> (drops, distinct pairs)
    let mut kinds: BTreeMap<(&'static str, String), (u64, u64)> = BTreeMap::new();
    let mut groups: BTreeMap<(&'static str, &'static str), (u64, u64)> = BTreeMap::new();
    let mut samples: BTreeMap<(&'static str, String), Vec<String>> = BTreeMap::new();
    for ((site, t, v, func, name), (n, _)) in &pairs {
        let k = kind(*t, *v, scope_function);
        let e = kinds.entry((site, k.clone())).or_default();
        e.0 += n;
        e.1 += 1;
        let g = groups.entry((site, group(&k))).or_default();
        g.0 += n;
        g.1 += 1;
        if k != "same" {
            let s = samples.entry((site, k)).or_default();
            if s.len() < SAMPLES {
                s.push(format!("F{func} `{name}`: {} <- {}", show(*t), show(*v)));
            }
        }
    }
    log::debug!(target: TARGET, "x = x drops by site and group (drops / distinct pairs):");
    for ((site, g), (n, d)) in &groups {
        log::debug!(target: TARGET, "  {site:<18} {g:<20} {n:>8} / {d:>8}");
    }
    log::debug!(target: TARGET, "x = x drops by site and kind (target <- value):");
    for ((site, k), (n, d)) in &kinds {
        log::debug!(target: TARGET, "  {site:<18} {k:<20} {n:>8} / {d:>8}");
    }
    for ((site, k), s) in &samples {
        log::debug!(target: TARGET, "sample {site} {k}:");
        for line in s {
            log::debug!(target: TARGET, "    {line}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{LocalRef, SlotRef};

    fn var(name: &str, slot: Option<SlotRef>, local: Option<LocalRef>) -> Var {
        let mut v = Var::with_slot(name, slot);
        v.local = local;
        v
    }

    #[test]
    fn kinds_and_groups() {
        // Scope 900 is a block scope that function 3 built.
        let scope_function = |id: u32| if id == 900 { 3 } else { id };
        let k = |a: &Var, b: &Var| kind(a.identity(), b.identity(), &scope_function);
        let slot = Some(SlotRef { owner: 3, slot: 1 });
        let other_slot = Some(SlotRef { owner: 3, slot: 2 });
        let block_slot = Some(SlotRef {
            owner: 900,
            slot: 0,
        });
        let reg = Some(LocalRef {
            function: 3,
            reg: 5,
        });
        let reg2 = Some(LocalRef {
            function: 3,
            reg: 6,
        });
        let param = Some(LocalRef::param(3, 0));

        let s = var("x", slot, None);
        let s_reg = var("x", slot, reg); // a slot wins over the register
        assert_eq!(k(&s, &s_reg), "same");
        assert_eq!(group(&k(&s, &s_reg)), "same identity");

        let r = var("x", None, reg);
        assert_eq!(k(&s, &r), "slot<-reg");
        assert_eq!(group(&k(&s, &r)), "slot/local");
        assert_eq!(group(&k(&r, &s)), "slot/local");
        // A block scope of the local's own function is not across.
        assert_eq!(k(&var("x", block_slot, None), &r), "slot<-reg");

        let r2 = var("x", None, reg2);
        assert_eq!(k(&r, &r2), "reg<-reg");
        assert_eq!(group(&k(&r, &r2)), "local/local");
        assert_eq!(k(&r, &r.clone()), "same");

        let p = var("x", None, param);
        assert_eq!(group(&k(&s, &p)), "param/slot");
        assert_eq!(group(&k(&r, &p)), "param/local");

        let s2 = var("x", other_slot, None);
        assert_eq!(group(&k(&s, &s2)), "slot/slot");

        let inlined = var(
            "x",
            None,
            Some(LocalRef {
                function: 9,
                reg: 5,
            }),
        );
        assert_eq!(k(&s, &inlined), "slot<-reg across");
        assert_eq!(group(&k(&s, &inlined)), "slot/local across");
        assert_eq!(group(&k(&r, &inlined)), "local/local across");

        let none = var("x", None, None);
        assert_eq!(k(&none, &none), "none<-none");
        assert_eq!(group(&k(&none, &r)), "no identity");
    }
}
