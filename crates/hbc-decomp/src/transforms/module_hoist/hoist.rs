// Per-module hoist orchestration: collect, inject, rewrite.

use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use crate::analysis::closure::ClosureContext;
use crate::analysis::MetroRegistry;
use crate::ir::{AssignTarget, Constant, Expression, MutVisitor, Statement, Value, VarKind};
use crate::util::sanitize_identifier;

use super::detect::{loader_aliases, loader_call, loader_uses};
use super::kinds::{HoistKey, LoaderKind, LOADER_NAMES, RESERVED_BINDINGS};
use super::lazy::{collect_descriptor_getter_ids, is_pure_lazy_getter_body, lazy_getter_ids};
use super::names::{
    allocate_binding_name, binding_name_value, collect_existing_binding_names, is_reserved_binding,
    is_reused_binding,
};
use super::optional::loaded_sometimes;

type ParamNames = BTreeMap<u32, Vec<String>>;
type Children = BTreeMap<u32, Vec<u32>>;

// Entry point: hoist eager module loads for every Metro module factory.
// `param_names` is factory + descendant parameter names (IPA or header), used
// so an injected binding never shadows a child param/local.
pub fn hoist_module_loaders(
    all_ir: &mut BTreeMap<u32, Vec<Statement>>,
    registry: &MetroRegistry,
    child_functions: &BTreeMap<u32, Vec<u32>>,
    param_names: &BTreeMap<u32, Vec<String>>,
) {
    hoist_module_loaders_checked(all_ir, registry, child_functions, param_names, None);
}

// The same, refusing to hoist a loader whose callee names a slot the factory
// cannot see, when the closure context is known (IDENTITY_PLAN.md A3.0b step 2).
// Gives the functions in which a load became a read of its binding.
pub fn hoist_module_loaders_checked(
    all_ir: &mut BTreeMap<u32, Vec<Statement>>,
    registry: &MetroRegistry,
    child_functions: &BTreeMap<u32, Vec<u32>>,
    param_names: &BTreeMap<u32, Vec<String>>,
    ctx: Option<&ClosureContext>,
) -> Vec<u32> {
    let modules: Vec<(u32, Vec<u32>)> = registry
        .function_to_module
        .par_iter()
        .map(|(&f, _)| (f, descendants(f, child_functions, registry)))
        .collect();
    let hoist = |factory_id: u32, members: &[u32], ir: &mut BTreeMap<u32, Vec<Statement>>| {
        let deps = registry
            .get_module_for_function(factory_id)
            .map(|m| m.indexed_dependencies())
            .unwrap_or_default();
        hoist_one_module(
            factory_id,
            members,
            &deps,
            ir,
            registry,
            (param_names, child_functions),
            ctx,
        )
    };
    // A module reads and writes its own functions only, so the modules go side
    // by side, each with its functions taken out of the map. One that shares a
    // function with another (none should) waits, and goes in order.
    let mut holders: HashMap<u32, u32> = HashMap::new();
    for m in modules.iter().flat_map(|(_, members)| members) {
        *holders.entry(*m).or_default() += 1;
    }
    let (alone, sharing): (Vec<_>, Vec<_>) = modules
        .into_iter()
        .partition(|(_, members)| members.iter().all(|m| holders[m] == 1));
    let mut parts: Vec<_> = alone
        .into_iter()
        .map(|(f, members)| {
            let ir: BTreeMap<u32, Vec<Statement>> = members
                .iter()
                .filter_map(|m| all_ir.remove(m).map(|s| (*m, s)))
                .collect();
            (f, members, ir)
        })
        .collect();
    let mut done: Vec<Hoisted> = parts
        .par_iter_mut()
        .map(|(f, members, ir)| hoist(*f, members, ir))
        .collect();
    for (_, _, ir) in parts {
        all_ir.extend(ir);
    }
    for (f, members) in &sharing {
        done.push(hoist(*f, members, all_ir));
    }
    let refused: usize = done.iter().map(|d| d.refused).sum();
    if ctx.is_some() {
        log::debug!(target: "slots", "W16h relocation check: {refused} loaders refused by stamp");
    }
    done.into_iter().flat_map(|d| d.rewritten).collect()
}

// What one module's hoisting did: the loaders it refused, the functions it changed.
#[derive(Default)]
struct Hoisted {
    refused: usize,
    rewritten: Vec<u32>,
}

// Closures of one factory. Other Metro factories are siblings even if a
// parent_function edge exists (never happens in practice; defensive).
fn descendants(
    factory_id: u32,
    child_functions: &BTreeMap<u32, Vec<u32>>,
    registry: &MetroRegistry,
) -> Vec<u32> {
    let mut out = vec![factory_id];
    let mut stack = vec![factory_id];
    let mut seen = HashSet::new();
    seen.insert(factory_id);
    while let Some(id) = stack.pop() {
        if let Some(kids) = child_functions.get(&id) {
            for &k in kids {
                if k != factory_id && registry.function_to_module.contains_key(&k) {
                    continue;
                }
                if seen.insert(k) {
                    out.push(k);
                    stack.push(k);
                }
            }
        }
    }
    out
}

fn hoist_one_module(
    factory_id: u32,
    members: &[u32],
    deps: &[u32],
    all_ir: &mut BTreeMap<u32, Vec<Statement>>,
    registry: &MetroRegistry,
    (param_names, child_functions): (&ParamNames, &Children),
    ctx: Option<&ClosureContext>,
) -> Hoisted {
    // Existing module-scope bindings at factory top: (id, kind) -> name.
    let mut existing: HashMap<HoistKey, String> = HashMap::new();
    if let Some(factory) = all_ir.get(&factory_id) {
        let aliases = loader_aliases(factory);
        for s in factory {
            if let Some((name, value)) = binding_name_value(s) {
                if let Some((id, kind, _)) = loader_call(value, &aliases, deps) {
                    existing
                        .entry((id, kind))
                        .or_insert_with(|| name.to_string());
                }
            }
        }
    }

    // Functions used as `get:` descriptor values — lazy regardless of body shape.
    let mut getter_fns: HashSet<u32> = HashSet::new();
    for &fid in members {
        if let Some(stmts) = all_ir.get(&fid) {
            getter_fns.extend(collect_descriptor_getter_ids(stmts));
        }
    }
    // A Metro factory is never itself a lazy getter.
    getter_fns.remove(&factory_id);

    let factory_params = (factory_id, param_names.get(&factory_id).map(Vec::as_slice));
    let mut lazy_ids: HashSet<u32> = HashSet::new();
    let mut eager: HashMap<HoistKey, Expression> = HashMap::new();
    if let Some(factory) = all_ir.get(&factory_id) {
        lazy_ids.extend(loaded_sometimes(factory, &loader_aliases(factory), deps));
    }
    let mut existing_names: HashSet<String> = HashSet::new();
    for n in RESERVED_BINDINGS {
        existing_names.insert((*n).to_string());
    }
    for &fid in members {
        if let Some(ps) = param_names.get(&fid) {
            for p in ps {
                if !p.is_empty() {
                    existing_names.insert(p.clone());
                }
            }
        }
        let Some(stmts) = all_ir.get(&fid) else {
            continue;
        };
        collect_existing_binding_names(stmts, &mut existing_names);
        let aliases = loader_aliases(stmts);
        if getter_fns.contains(&fid) {
            for (id, _, _) in loader_uses(stmts, &aliases, deps) {
                lazy_ids.insert(id);
            }
            continue;
        }
        for id in lazy_getter_ids(stmts, &aliases, deps) {
            lazy_ids.insert(id);
        }
        if is_pure_lazy_getter_body(stmts, &aliases, deps) {
            continue;
        }
        for (id, kind, callee) in loader_uses(stmts, &aliases, deps) {
            eager
                .entry((id, kind))
                .or_insert_with(|| module_scope_loader(callee, kind, factory_params));
        }
    }

    let mut hoist: Vec<(HoistKey, Expression)> = eager
        .into_iter()
        .filter(|((id, _), _)| !lazy_ids.contains(id))
        .collect();
    // The callee moves to the factory's top: a slot it names must be one the
    // factory can see.
    let before = hoist.len();
    if let Some(ctx) = ctx {
        hoist.retain(|(key, callee)| {
            let wrapped = Statement::Expr(callee.clone());
            let refs =
                crate::analysis::closure::stamps::var_refs(std::slice::from_ref(&wrapped));
            let lost = crate::analysis::closure::stamps::lost_on_move(
                ctx,
                &refs,
                &HashSet::new(),
                factory_id,
            );
            if !lost.is_empty() {
                log::debug!(target: "slots", "W16h keeps {key:?} in place: F{factory_id} cannot see {lost:?}");
            }
            lost.is_empty()
        });
    }
    let refused = before - hoist.len();
    let mut rewritten: Vec<u32> = Vec::new();
    if hoist.is_empty() {
        return Hoisted { refused, rewritten };
    }
    hoist.sort_by_key(|(k, _)| *k);

    let mut bindings: BTreeMap<HoistKey, String> = BTreeMap::new();
    let mut inject: Vec<(HoistKey, Expression)> = Vec::new();
    // A variable named after its module can be `react-native` still, which prints
    // as `react_native`: that is the name to keep clear of.
    let mut used: HashSet<String> = existing_names
        .iter()
        .map(|n| sanitize_identifier(n))
        .collect();
    used.extend(existing_names);
    let mut fresh_name = |(id, kind): HoistKey| {
        let base = registry
            .modules
            .get(&id)
            .and_then(|m| m.name.clone())
            .map(|n| sanitize_identifier(&n))
            .filter(|n| !n.is_empty() && !is_reserved_binding(n));
        // Prefer module name; for non-require loaders suffix to avoid interop collision.
        let preferred = base.map(|b| kind.binding_name(b));
        allocate_binding_name(preferred, id, kind, &mut used)
    };
    // A function with a local of its own named like the module's variable
    // (`const utils = secp.schnorr.utils` in one that also reads
    // `require(2127).Script`, which the module has as `utils`), or inside one,
    // would read that local: it gets the module under another name.
    let mut apart: BTreeMap<HoistKey, (crate::ir::Var, HashSet<u32>)> = BTreeMap::new();
    let mut own_names: HashMap<u32, HashSet<String>> = HashMap::new();
    if hoist.iter().any(|(key, _)| existing.contains_key(key)) {
        for &f in members.iter().filter(|f| **f != factory_id) {
            let names = own_names.entry(f).or_default();
            if let Some(stmts) = all_ir.get(&f) {
                collect_existing_binding_names(stmts, names);
            }
            names.extend(param_names.get(&f).into_iter().flatten().cloned());
        }
    }
    for (key, callee) in &hoist {
        let Some(name) = existing.get(key) else {
            bindings.insert(*key, fresh_name(*key));
            inject.push((*key, callee.clone()));
            continue;
        };
        bindings.insert(*key, name.clone());
        let hidden: HashSet<u32> = members
            .iter()
            .filter(|f| own_names.get(f).is_some_and(|names| names.contains(name)))
            .flat_map(|f| descendants(*f, child_functions, registry))
            .filter(|f| {
                all_ir.get(f).is_some_and(|stmts| {
                    let aliases = loader_aliases(stmts);
                    loader_uses(stmts, &aliases, deps)
                        .iter()
                        .any(|(id, kind, _)| (*id, *kind) == *key)
                })
            })
            .collect();
        if !hidden.is_empty() {
            let var =
                crate::ir::Var::with_local(fresh_name(*key), crate::ir::LocalRef::made(factory_id));
            if crate::analysis::closure::bindings::enabled() {
                crate::ir::merges::names_module(&var, key.1.name(), key.0);
            }
            apart.insert(*key, (var, hidden));
            inject.push((*key, callee.clone()));
        }
    }

    // Each binding's variable: an existing one keeps the identity its `let` or
    // store has; a new one is made here (IDENTITY_PLAN.md A3 step 2.0). A read
    // without the slot of a store `react-native = require(5)` kept that name
    // when the slot became `react_native`, and printed as a third variable.
    let vars: BTreeMap<HoistKey, crate::ir::Var> = bindings
        .iter()
        .map(|(key, name)| {
            let had = existing.contains_key(key).then(|| {
                all_ir.get(&factory_id).and_then(|f| {
                    f.iter().find_map(|s| match s {
                        Statement::Let { name: v, .. }
                        | Statement::Assign {
                            target: AssignTarget::Binding(crate::ir::Binding::Variable(v)),
                            ..
                        } if v.name == *name => Some(v.clone()),
                        _ => None,
                    })
                })
            });
            let var = had.flatten().unwrap_or_else(|| {
                crate::ir::Var::with_local(name.clone(), crate::ir::LocalRef::made(factory_id))
            });
            if crate::analysis::closure::bindings::enabled() {
                crate::ir::merges::names_module(&var, key.1.name(), key.0);
            }
            (*key, var)
        })
        .collect();

    let hoist_keys: BTreeSet<HoistKey> = hoist.iter().map(|(k, _)| *k).collect();
    for &fid in members {
        if let Some(stmts) = all_ir.get_mut(&fid) {
            let aliases = loader_aliases(stmts);
            if getter_fns.contains(&fid) || is_pure_lazy_getter_body(stmts, &aliases, deps) {
                continue;
            }
            let mut own: Option<BTreeMap<HoistKey, crate::ir::Var>> = None;
            for (key, (var, _)) in apart.iter().filter(|(_, (_, h))| h.contains(&fid)) {
                own.get_or_insert_with(|| vars.clone())
                    .insert(*key, var.clone());
            }
            let mut rw = LoaderRewriter {
                bindings: own.as_ref().unwrap_or(&vars),
                aliases: &aliases,
                keys: &hoist_keys,
                deps,
                hit: false,
            };
            if fid == factory_id && !existing.is_empty() {
                for stmt in stmts.iter_mut() {
                    if is_reused_binding(stmt, &existing, &aliases, deps) {
                        continue;
                    }
                    rw.visit_statement(stmt);
                }
            } else {
                rw.visit_statement_list(stmts);
            }
            if rw.hit {
                rewritten.push(fid);
            }
        }
    }

    if !inject.is_empty() {
        if let Some(factory) = all_ir.get_mut(&factory_id) {
            let mut injected: Vec<Statement> = Vec::new();
            for (key, callee) in &inject {
                let apart = apart.get(key).map(|(var, _)| var);
                let name = apart.or(vars.get(key)).cloned().unwrap_or_default();
                let id = key.0;
                injected.push(Statement::Let {
                    name,
                    value: Expression::Call {
                        callee: Box::new(callee.clone()),
                        arguments: vec![Expression::Value(Value::Constant(Constant::Integer(
                            id as i32,
                        )))],
                    },
                    kind: VarKind::Const,
                });
            }
            injected.extend(std::mem::take(factory));
            *factory = injected;
        }
    }
    Hoisted { refused, rewritten }
}

// Rewrite each eager loader call whose (id, kind) is hoisted into its binding.
struct LoaderRewriter<'a> {
    bindings: &'a BTreeMap<HoistKey, crate::ir::Var>,
    aliases: &'a HashMap<String, LoaderKind>,
    keys: &'a BTreeSet<HoistKey>,
    deps: &'a [u32],
    hit: bool,
}

impl MutVisitor for LoaderRewriter<'_> {
    fn visit_expression(&mut self, e: &mut Expression) {
        if let Some((id, kind, _)) = loader_call(e, self.aliases, self.deps) {
            let key = (id, kind);
            if self.keys.contains(&key) {
                if let Some(var) = self.bindings.get(&key) {
                    self.hit = true;
                    *e = Expression::Value(Value::Binding(crate::ir::Binding::Variable(
                        var.clone(),
                    )));
                    return;
                }
            }
        }
        self.walk_expression(e);
    }
}

// The loader as the module's top level can call it. A call through a local
// alias of it (`let tmp31 = require;` in a component, kept because a nested
// function happened to use a `tmp31` of its own) was hoisted with the alias as
// its callee, which the module's top level does not have: `const TextInput2 =
// tmp31(6286)` beside an undeclared `tmp31`. The alias stands for the loader
// itself, so the hoisted call uses the loader's own name: the factory's
// parameter, whose identity it carries (IDENTITY_PLAN.md A3 5c).
fn module_scope_loader(
    callee: Expression,
    kind: LoaderKind,
    (factory, params): (u32, Option<&[String]>),
) -> Expression {
    let Expression::Value(Value::Binding(crate::ir::Binding::Variable(v))) = &callee else {
        return callee;
    };
    if LOADER_NAMES.contains(&v.name.as_str()) {
        return callee;
    }
    match LOADER_NAMES
        .iter()
        .find(|n| LoaderKind::from_seed(n) == Some(kind))
    {
        Some(name) => {
            let v = match params.and_then(|ps| ps.iter().position(|p| p == name)) {
                Some(i) => {
                    crate::ir::Var::with_local(*name, crate::ir::LocalRef::param(factory, i as u32))
                }
                // Not the factory's parameter: the loader as a global.
                None => crate::ir::Var::free(*name),
            };
            Expression::Value(Value::Binding(crate::ir::Binding::Variable(v)))
        }
        None => callee,
    }
}

#[cfg(test)]
mod loader_alias_tests {
    use super::*;

    fn var(n: &str) -> Expression {
        Expression::Value(Value::Binding(crate::ir::Binding::Variable(n.into())))
    }

    #[test]
    fn a_call_through_a_local_alias_is_hoisted_with_the_loader() {
        assert_eq!(
            module_scope_loader(var("tmp31"), LoaderKind::Require, (0, None)),
            var("require")
        );
        assert_eq!(
            module_scope_loader(var("tmp3"), LoaderKind::ImportDefault, (0, None)),
            var("importDefault")
        );
        assert_eq!(
            module_scope_loader(var("require"), LoaderKind::Require, (0, None)),
            var("require")
        );
    }

    #[test]
    fn the_hoisted_loader_is_the_factorys_parameter() {
        let params = ["global".to_string(), "require".to_string()];
        let Expression::Value(Value::Binding(crate::ir::Binding::Variable(v))) =
            module_scope_loader(var("tmp31"), LoaderKind::Require, (7, Some(&params)))
        else {
            panic!("not a variable");
        };
        assert_eq!(v.local, Some(crate::ir::LocalRef::param(7, 1)));
    }
}
