mod arg_hints;
mod body_hints;
mod builtin_signatures;
mod callee_words;
mod error_string_hints;
mod graph;
mod hints_tables;
pub(crate) mod inference;
mod property_accesses;
mod rank;
pub(crate) mod resolution;
mod structs;
pub(crate) mod traversal;

use crate::ir::Statement;
use graph::CallGraph;
use inference::vote_on_names;
use rank::{HintSite, ParamHint, ParamSource};
use std::collections::BTreeMap;
use std::collections::HashSet;

// Upper bound on parameter-slot vectors. Parameter indices come from parsed
// IR; a corrupt index could otherwise drive `vec![None; idx + 1]` / `resize`
// to allocate gigabytes and abort the process. No real function approaches
// this many parameters.
pub(crate) const MAX_PARAM_SLOTS: usize = 1 << 16;
pub use resolution::FunctionNameIndex;
pub use structs::GlobalAnalysis;

use super::metro::registry::MetroRegistry;

// Maximum iterations for fixed-point propagation via param_links.
// Convergence typically occurs in 2-5 iterations; 20 guarantees termination.
const MAX_PARAM_LINK_ITERATIONS: usize = 20;

// Generic type names derived from a parameter's body usage (string/array/etc.
// methods). `vote_on_names` rejects these as "generic", so they're only used as
// a last-resort fallback, a typed name (`str`, `obj`) reads better than `argN`.
fn is_type_fallback_name(name: &str) -> bool {
    matches!(
        name,
        "str" | "num" | "obj" | "arr" | "fn" | "flag" | "promise" | "items"
    )
}

pub fn run_ipa(
    functions: &BTreeMap<u32, Vec<Statement>>,
    metro_registry: &MetroRegistry,
    func_name_index: &FunctionNameIndex,
) -> GlobalAnalysis {
    let mut analysis = GlobalAnalysis {
        param_names: BTreeMap::new(),
        param_links: Vec::new(),
        graph: CallGraph::new(),
        dead_code: HashSet::new(),
        builtin_names: BTreeMap::new(),
    };
    let mut names: BTreeMap<u32, HintSite> = BTreeMap::new();
    let mut call_sites: BTreeMap<u32, Vec<HintSite>> = BTreeMap::new();
    let mut self_param_names: BTreeMap<u32, Vec<HintSite>> = BTreeMap::new();

    let mut builtins = traversal::BuiltinUse::default();

    // Pass 1: Collect initial structural names and links
    // Each function writes a record of its own, joined in the functions' order:
    // the walk only ever adds to it.
    #[derive(Default)]
    struct Part {
        graph: CallGraph,
        call_sites: BTreeMap<u32, Vec<HintSite>>,
        self_param_names: BTreeMap<u32, Vec<HintSite>>,
        param_links: Vec<structs::ParamLink>,
        builtins: traversal::BuiltinUse,
    }
    let parts: Vec<Part> = {
        use rayon::prelude::*;
        functions
            .par_iter()
            .map(|(&func_id, stmts)| {
                let mut part = Part::default();
                let mut collect_ctx = traversal::CollectContext {
                    graph: &mut part.graph,
                    call_sites: &mut part.call_sites,
                    self_param_names: &mut part.self_param_names,
                    param_links: &mut part.param_links,
                    metro_registry,
                    func_name_index,
                    builtins: &mut part.builtins,
                };
                traversal::collect_info(func_id, stmts, &mut collect_ctx);
                part
            })
            .collect()
    };
    for part in parts {
        analysis.graph.append(part.graph);
        for (f, sites) in part.call_sites {
            call_sites.entry(f).or_default().extend(sites);
        }
        for (f, sites) in part.self_param_names {
            self_param_names.entry(f).or_default().extend(sites);
        }
        analysis.param_links.extend(part.param_links);
        for (at, names) in part.builtins.params {
            builtins.params.entry(at).or_default().extend(names);
        }
        builtins.globals.extend(part.builtins.globals);
    }

    // Type-only fallbacks (str/num/obj/...): voting rejects these as generic, but
    // a typed name still reads better than `argN`, so apply them last for params
    // that no semantic or propagated name ever filled. idx -> type name, first wins.
    let mut type_fallback: BTreeMap<u32, BTreeMap<usize, String>> = BTreeMap::new();

    // Pass 1b: Infer parameter names from body usage patterns
    let hints: Vec<_> = {
        use rayon::prelude::*;
        functions
            .par_iter()
            .map(|(&func_id, stmts)| {
                (
                    func_id,
                    body_hints::infer_param_names_from_body(stmts),
                    error_string_hints::hints_from_error_strings(stmts),
                )
            })
            .collect()
    };
    for (func_id, body_hints, err_hints) in hints {
        for (idx, hint) in body_hints {
            let idx = idx as usize;
            if idx > MAX_PARAM_SLOTS {
                continue;
            }
            if is_type_fallback_name(&hint.name) {
                type_fallback
                    .entry(func_id)
                    .or_default()
                    .entry(idx)
                    .or_insert_with(|| hint.name.clone());
            }
            let mut site = vec![None; idx + 1];
            site[idx] = Some(hint);
            self_param_names.entry(func_id).or_default().push(site);
        }
        // Pass 1c: Error-string hints (`throw new Error("… email …")` + param)
        if !err_hints.is_empty() {
            let max_idx = err_hints.keys().copied().max().unwrap_or(0) as usize;
            if max_idx < MAX_PARAM_SLOTS {
                let mut site = vec![None; max_idx + 1];
                for (idx, names) in err_hints {
                    if let Some(name) = names.into_iter().next() {
                        if (idx as usize) < site.len() {
                            site[idx as usize] = Some(ParamHint::new(name, ParamSource::ErrorText));
                        }
                    }
                }
                self_param_names.entry(func_id).or_default().push(site);
            }
        }
    }

    // One vote per function over its call sites and its body. A parameter no call
    // site passes is not named from the body.
    for (func_id, mut sites) in call_sites {
        let passed = sites.iter().map(Vec::len).max().unwrap_or(0);
        for mut site in self_param_names.remove(&func_id).unwrap_or_default() {
            site.truncate(passed);
            sites.push(site);
        }
        names.insert(func_id, vote_on_names(&sites));
    }
    for (func_id, sites) in self_param_names {
        names.insert(func_id, vote_on_names(&sites));
    }

    // Index links by src and dst for faster lookup
    let mut links_by_src: BTreeMap<u32, Vec<&structs::ParamLink>> = BTreeMap::new();
    let mut links_by_dst: BTreeMap<u32, Vec<&structs::ParamLink>> = BTreeMap::new();

    for link in &analysis.param_links {
        links_by_src.entry(link.src_func).or_default().push(link);
        links_by_dst.entry(link.dst_func).or_default().push(link);
    }

    let post_order = analysis.graph.compute_post_order();
    let mut top_order = post_order.clone();
    top_order.reverse();

    // Names that came over a link, for the census below.
    let mut linked: HashSet<(u32, usize)> = HashSet::new();

    // Pass 2: Propagate names across links, the strongest sources first: of two
    // links into one unnamed parameter, the better evidence names it.
    for weakest in ParamSource::spreading() {
        spread_over_links(
            &mut names,
            &analysis.param_links,
            [&links_by_src, &links_by_dst],
            [&top_order, &post_order],
            weakest,
            &mut linked,
        );
    }

    // Pass 3: what stayed below for want of support, where the call itself gives it.
    name_callers(
        &mut names,
        &analysis.param_links,
        &mut linked,
        |hint, link| {
            let name = callee_words::confirmed_by(link.callee.as_deref()?, &hint.name)?;
            Some(ParamHint {
                name: name.to_string(),
                ..hint.clone()
            })
        },
    );

    analysis.builtin_names = builtins.names();
    keys_for_items(&mut names, &analysis.builtin_names);

    // Pass 4: type-name fallback for params no name ever reached. Dedupe within
    // each function (two `str` params would be `function(str, str)`, a syntax
    // error), and never collide with a name already chosen for another param.
    for (func_id, idx_names) in type_fallback {
        let entry = names.entry(func_id).or_default();
        let mut used: HashSet<String> = entry.iter().flatten().map(|h| h.name.clone()).collect();
        let mut sorted: Vec<(usize, String)> = idx_names.into_iter().collect();
        sorted.sort_by_key(|(idx, _)| *idx);
        for (idx, base) in sorted {
            if entry.len() <= idx {
                entry.resize(idx + 1, None);
            }
            // A builtin says more than a type, later.
            let documented = (func_id, idx as u32);
            if entry[idx].is_some() || analysis.builtin_names.contains_key(&documented) {
                continue;
            }
            let name = unused_name(&base, &used);
            used.insert(name.clone());
            entry[idx] = Some(ParamHint::new(name, ParamSource::BodyType));
        }
    }

    // Detect Dead Code
    let mut roots = Vec::new();
    for module in metro_registry.modules.values() {
        roots.push(module.function_id);
    }
    if !roots.contains(&0) && functions.contains_key(&0) {
        roots.push(0);
    }

    let reachable = analysis.graph.get_reachable_functions(&roots);
    let all_funcs: HashSet<u32> = functions.keys().cloned().collect();
    analysis.dead_code = all_funcs.difference(&reachable).cloned().collect();

    if log::log_enabled!(target: "ipa", log::Level::Trace) {
        for (fid, hints) in &names {
            for (i, hint) in hints.iter().enumerate() {
                if let Some(h) = hint {
                    log::trace!(target: "ipa", "param {i} of fn{fid}: {} from {:?}{}", h.name, h.source,
                        if linked.contains(&(*fid, i)) { " linked" } else { "" });
                }
            }
        }
    }

    // Diagnostics: report unresolved parameter slots so `--log ipa=trace` shows
    // where naming stopped. An unresolved slot is NOT automatically a bug: Hermes
    // stores parameter names only in `-g3` debug scope descriptors, which stripped
    // production bundles omit, so a parameter with no data-flow anchor (a property
    // key, string literal, or resolvable call site) has no name source in the
    // bytecode at all. For those, argN is correct, exactly as the reference
    // decompiler emits raw registers. We separate the slots by whether the
    // parameter is even referenced, but a referenced-yet-unresolved slot may be
    // either a missed anchor OR a genuinely anchorless value; distinguishing the
    // two needs the debug info / a full chain-walk, not available here.
    if log::log_enabled!(target: "ipa", log::Level::Trace) {
        let (mut resolved, mut used_unresolved, mut unreferenced) = (0usize, 0usize, 0usize);
        for (fid, names) in &names {
            let body = functions.get(fid);
            for (i, n) in names.iter().enumerate() {
                if n.is_some() {
                    resolved += 1;
                    continue;
                }
                let used = body.is_some_and(|stmts| param_is_referenced(stmts, i as u32));
                if used {
                    used_unresolved += 1;
                    log::trace!(target: "ipa", "unresolved param {i} of fn{fid}: used in body, no name source recovered (missed anchor or genuinely anchorless)");
                } else {
                    unreferenced += 1;
                    log::trace!(target: "ipa", "unresolved param {i} of fn{fid}: never referenced, argN is correct");
                }
            }
        }
        log::trace!(
            target: "ipa",
            "param naming summary: {resolved} named, {used_unresolved} used but unresolved (no recovered name source), {unreferenced} unreferenced"
        );
    }

    analysis.param_names = names
        .into_iter()
        .map(|(fid, hints)| (fid, hints.into_iter().map(|h| h.map(|h| h.name)).collect()))
        .collect();

    // A call site that passes `arguments` along proposes it as the callee's
    // parameter name, but a module is strict and cannot bind `arguments` or
    // `eval`: `function f(arguments)` does not parse.
    // Nor can a parameter share a name with a class or lexical binding at the top
    // of its own body (`(…, URI) => { class URI {} }`): call sites pass the
    // value the body is about to define, and name the parameter after it.
    for (fid, names) in analysis.param_names.iter_mut() {
        let declared = functions
            .get(fid)
            .map(|body| top_level_declarations(body))
            .unwrap_or_default();
        for name in names.iter_mut() {
            let bad = match name.as_deref() {
                Some("arguments" | "eval") => true,
                Some(n) => declared.contains(n),
                None => false,
            };
            if bad {
                *name = None;
            }
        }
        number_repeated_names(names);
    }

    analysis
}

// Name the unnamed parameters linked to one whose name is `weakest` or better.
// A link joins a caller's parameter to the one it is passed as. A name goes down
// it always, and up it unless it is one caller's word (`from_one_caller`).
fn spread_over_links(
    names: &mut BTreeMap<u32, HintSite>,
    param_links: &[structs::ParamLink],
    [links_by_src, links_by_dst]: [&BTreeMap<u32, Vec<&structs::ParamLink>>; 2],
    [top_order, post_order]: [&[u32]; 2],
    weakest: ParamSource,
    linked: &mut HashSet<(u32, usize)>,
) {
    let goes_down = |h: &ParamHint| h.source >= weakest && h.source.spreads();
    let goes_up = |h: &ParamHint| goes_down(h) && !h.from_one_caller;

    // Iteration 1: Top-Down (Caller -> Callee)
    for &func_id in top_order {
        let src_names = names.get(&func_id).cloned().unwrap_or_default();

        if let Some(links) = links_by_src.get(&func_id) {
            for link in links {
                if link.dst_param as usize >= MAX_PARAM_SLOTS {
                    continue;
                }
                if let Some(Some(name)) = src_names.get(link.src_param as usize) {
                    let entry = names.entry(link.dst_func).or_default();
                    if entry.len() <= link.dst_param as usize {
                        entry.resize(link.dst_param as usize + 1, None);
                    }

                    if entry[link.dst_param as usize].is_none() && goes_down(name) {
                        entry[link.dst_param as usize] = Some(name.passed_down());
                        linked.insert((link.dst_func, link.dst_param as usize));
                    }
                }
            }
        }
    }

    // Iteration 2: Bottom-Up (Callee -> Caller)
    for &func_id in post_order {
        let dst_names = names.get(&func_id).cloned().unwrap_or_default();

        if let Some(links) = links_by_dst.get(&func_id) {
            for link in links {
                if link.src_param as usize >= MAX_PARAM_SLOTS {
                    continue;
                }
                if let Some(Some(name)) = dst_names.get(link.dst_param as usize) {
                    let entry = names.entry(link.src_func).or_default();
                    if entry.len() <= link.src_param as usize {
                        entry.resize(link.src_param as usize + 1, None);
                    }

                    if entry[link.src_param as usize].is_none() && goes_up(name) {
                        entry[link.src_param as usize] = Some(name.clone());
                        linked.insert((link.src_func, link.src_param as usize));
                    }
                }
            }
        }
    }

    // Iteration 3: Final Sweep (Fixed-point propagation via param_links)
    // Propagates names across function boundaries via param_links until no changes occur.
    for _ in 0..MAX_PARAM_LINK_ITERATIONS {
        let mut changes = false;
        let mut updates = Vec::new();

        for link in param_links {
            if let Some(src_names) = names.get(&link.src_func) {
                if let Some(Some(name)) = src_names.get(link.src_param as usize) {
                    if goes_down(name) {
                        updates.push((link.dst_func, link.dst_param as usize, name.passed_down()));
                    }
                }
            }

            if let Some(dst_names) = names.get(&link.dst_func) {
                if let Some(Some(name)) = dst_names.get(link.dst_param as usize) {
                    if goes_up(name) {
                        updates.push((link.src_func, link.src_param as usize, name.clone()));
                    }
                }
            }
        }

        // One anchored name copied into every empty linked slot is how a single
        // identifier ended up on unrelated functions. A real forward touches a
        // handful of callees. A name queued for more destinations than this in
        // one sweep is a broadcast, and it is not applied.
        const MAX_LINK_FANOUT: usize = 8;
        let mut fanout: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        for (id, idx, name) in &updates {
            let empty = match names.get(id) {
                None => true,
                Some(entry) => entry.get(*idx).and_then(|s| s.as_ref()).is_none(),
            };
            if empty {
                *fanout.entry(name.name.clone()).or_default() += 1;
            }
        }
        for (id, idx, name) in updates {
            if fanout.get(&name.name).copied().unwrap_or(0) > MAX_LINK_FANOUT {
                continue;
            }
            let entry = names.entry(id).or_default();
            if entry.len() <= idx {
                entry.resize(idx + 1, None);
            }

            let current_is_none = entry[idx].is_none();
            if current_is_none {
                entry[idx] = Some(name);
                linked.insert((id, idx));
                changes = true;
            }
        }

        if !changes {
            break;
        }
    }
}

// Name the still unnamed parameters passed to a named one, with what `supported`
// makes of its name. Runs after `spread_over_links`, so it takes no place that
// better evidence fills. Of two such names the stronger source wins, then the
// first call.
fn name_callers(
    names: &mut BTreeMap<u32, HintSite>,
    param_links: &[structs::ParamLink],
    linked: &mut HashSet<(u32, usize)>,
    supported: impl Fn(&ParamHint, &structs::ParamLink) -> Option<ParamHint>,
) {
    let at = |names: &BTreeMap<u32, HintSite>, func: u32, idx: u32| {
        names.get(&func)?.get(idx as usize)?.clone()
    };
    for _ in 0..MAX_PARAM_LINK_ITERATIONS {
        let mut found: BTreeMap<(u32, usize), ParamHint> = BTreeMap::new();
        for link in param_links {
            let idx = link.src_param as usize;
            if idx >= MAX_PARAM_SLOTS || at(names, link.src_func, link.src_param).is_some() {
                continue;
            }
            let Some(hint) = at(names, link.dst_func, link.dst_param) else {
                continue;
            };
            let Some(hint) = supported(&hint, link) else {
                continue;
            };
            let place = found.entry((link.src_func, idx)).or_insert(hint.clone());
            if hint.source > place.source {
                *place = hint;
            }
        }
        if found.is_empty() {
            break;
        }
        for ((func, idx), hint) in found {
            let entry = names.entry(func).or_default();
            if entry.len() <= idx {
                entry.resize(idx + 1, None);
            }
            entry[idx] = Some(hint);
            linked.insert((func, idx));
        }
    }
}

// A callback's role gives `item` where the builtin knows better:
// `keys.forEach((key) => Object.defineProperty(o, key, d))`. Its other names
// wait for the end of naming (`GlobalAnalysis::name_by_builtins`).
fn keys_for_items(
    names: &mut BTreeMap<u32, HintSite>,
    builtins: &BTreeMap<(u32, u32), &'static str>,
) {
    for (&(func_id, idx), &name) in builtins {
        let Some(hints) = names.get_mut(&func_id).filter(|_| name == "key") else {
            continue;
        };
        let used = hints.iter().flatten().map(|h| h.name.clone()).collect();
        if let Some(Some(hint)) = hints.get_mut(idx as usize) {
            if hint.source == ParamSource::CallbackRole && hint.name == "item" {
                *hint = ParamHint::new(unused_name(name, &used), ParamSource::Builtin);
            }
        }
    }
}

fn unused_name(base: &str, used: &HashSet<String>) -> String {
    let mut name = base.to_string();
    let mut n = 2;
    while used.contains(&name) {
        name = format!("{base}{n}");
        n += 1;
    }
    name
}

// Give the second of two parameters of one name a number. Links name each
// parameter on its own, and the body is renamed from this list, so
// `matchesPattern(pathname, pathname)` read one parameter for both: numbering
// the signature alone (`make_params_distinct`) left the body wrong.
pub(crate) fn number_repeated_names(names: &mut [Option<String>]) {
    let mut taken: HashSet<String> = names.iter().flatten().cloned().collect();
    let mut seen: HashSet<String> = HashSet::new();
    for name in names.iter_mut().flatten() {
        if seen.insert(name.clone()) {
            continue;
        }
        let fresh = (2..)
            .map(|n| format!("{name}{n}"))
            .find(|n| !taken.contains(n))
            .expect("an unused number");
        taken.insert(fresh.clone());
        seen.insert(fresh.clone());
        *name = fresh;
    }
}

// Whether parameter `idx` is referenced anywhere in a function body. Used only by
// the `--log ipa=trace` diagnostics to tell a broken naming chain (the parameter
// is used, so a name should have reached it) from an exhausted one (never used).
fn param_is_referenced(stmts: &[Statement], idx: u32) -> bool {
    use crate::ir::{Expression, Value, Visitor};
    struct Find {
        idx: u32,
        found: bool,
    }
    impl<'a> Visitor<'a> for Find {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Parameter(i)) = e {
                if *i == self.idx {
                    self.found = true;
                }
            }
            self.walk_expression(e);
        }
    }
    let mut f = Find { idx, found: false };
    for s in stmts {
        f.visit_statement(s);
    }
    f.found
}

// Names a function body binds at its top level that a parameter would collide
// with: classes, `let`/`const`, and a function expression stored under its own
// name (the form a class constructor takes before it becomes a class).
fn top_level_declarations(body: &[Statement]) -> HashSet<String> {
    use crate::ir::{AssignTarget, Binding, Expression};
    body.iter()
        .filter_map(|s| match s {
            Statement::Class { name, .. } => Some(name.name.clone()),
            Statement::Let { name, .. } => Some(name.name.clone()),
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(v)),
                value: Expression::Function { name: Some(f), .. },
            } if v.name == *f => Some(f.clone()),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests;
