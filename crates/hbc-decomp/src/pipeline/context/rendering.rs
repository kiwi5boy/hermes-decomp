// Rendering: inline body building and this-usage detection helpers.

mod missing;
mod self_names;

// Each pass peels one level of nesting. Five was short of the chains in a
// real bundle. Past the point where `{ ... }` holes stop decreasing, another
// pass only re-embeds a cycle (a function whose body refers to itself through
// another function) and the strings grow without filling anything.
const MAX_INLINE_BODY_PASSES: usize = 64;
// Upper bound on the total rendered text held in memory across all bodies.
// A whole-bundle output is about 130 MB; ten times that is already far past
// what any nesting depth needs, and the machine that runs this has 16 GB.
const MAX_INLINE_BODY_BYTES: usize = 1_200_000_000;
// The largest text one inline body may reach through embedding. A real
// function is far smaller; anything past this is nesting that repeats.
const MAX_INLINE_BODY_CHARS: usize = 32_000_000;

use crate::file::BytecodeFile;
use crate::ir::Statement;
use crate::transforms::{self, template_lines, Codegen, CodegenOptions};
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use super::super::get_function_params;
use super::PipelineContext;
use crate::analysis::closure::stamps::ScopeIndex;

// `stmts` with every stamped reference to a name in `names` respelled, so a
// scan by name sees only the unstamped ones.
fn without_stamped(
    stmts: &[Statement],
    names: &HashMap<String, HashSet<crate::ir::SlotRef>>,
) -> Vec<Statement> {
    use crate::ir::{AssignTarget, Binding, Expression, MutVisitor, Value};
    struct Respell<'a>(&'a HashMap<String, HashSet<crate::ir::SlotRef>>);
    impl Respell<'_> {
        fn var(&self, v: &mut crate::ir::Var) {
            if v.slot.is_some() && self.0.contains_key(&v.name) {
                v.name = format!("{}#stamped", v.name);
            }
        }
    }
    impl MutVisitor for Respell<'_> {
        fn visit_statement(&mut self, s: &mut Statement) {
            if let Some(name) = s.declared_var_mut() {
                self.var(name);
            }
            self.walk_statement(s);
        }
        fn visit_expression(&mut self, e: &mut Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                self.var(v);
            }
            self.walk_expression(e);
        }
        fn visit_assign_target(&mut self, t: &mut AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                self.var(v);
            }
            self.walk_assign_target(t);
        }
    }
    let mut copy = stmts.to_vec();
    Respell(names).visit_statement_list(&mut copy);
    copy
}

// One name for a captured ancestor slot and for a local of this body: the
// body reads the capture by stamp and writes its own temporary first, under
// the same spelling (`obj.easingX` of the enclosing `const obj`, and the
// body's own `obj = { initialValues }`). Declaring the local would cut the
// capture and leaving it undeclared assigns the ancestor's binding, so the
// unstamped references take a fresh name; they meant the body's local in the
// output already. Only where the name's first unstamped occurrence is a write
// and it is never written by stamp: a store to the capture carries the
// slot's stamp.
// What W17's declarations look up for every body, built once before them:
// each function's own scopes, and each body's writes as its ancestors count
// them (`extra_writes_for_function`). The context and `all_ir` stay as they
// are while the bodies are prepared.
pub(super) struct PrepIndex {
    scopes: Option<ScopeIndex>,
    nested: HashMap<u32, transforms::NestedWrites>,
    // The slots some body stores into, by stamp.
    written_slots: HashSet<crate::ir::SlotRef>,
    // `outer_used_by_descendants`, and the same for the functions a body
    // creates that close over a scope further out.
    outer_used_below: BTreeMap<u32, HashSet<String>>,
}

// Whether `v` is a factory's parameter (SC2c): an outer variable of the function
// the factory makes, which may write it (lodash's `stack || (stack = new Stack)`).
fn is_factory_param(v: &crate::ir::Var) -> bool {
    v.slot.is_none()
        && v.local
            .is_some_and(|l| l.is_param() && transforms::creation_factory::is_factory(l.function))
}

// The factory parameters `stmts` write, by name.
fn factory_params(stmts: &[Statement]) -> HashSet<String> {
    use crate::ir::{AssignTarget, Binding, Visitor};
    struct Written(HashSet<String>);
    impl<'a> Visitor<'a> for Written {
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                if is_factory_param(v) {
                    self.0.insert(v.name.clone());
                }
            }
            self.walk_assign_target(t);
        }
    }
    let mut w = Written(HashSet::new());
    for s in stmts {
        w.visit_statement(s);
    }
    w.0
}

fn split_capture_and_local(
    ctx: &crate::analysis::closure::ClosureContext,
    func_id: u32,
    stmts: &mut [Statement],
    scopes: Option<&ScopeIndex>,
) {
    use crate::analysis::closure::stamps::{
        captured_slot_names, captured_slot_names_with, var_refs,
    };
    use crate::ir::{AssignTarget, Binding, Expression, MutVisitor, Value, Visitor};
    let caps = match scopes {
        Some(ix) => captured_slot_names_with(ctx, func_id, stmts, ix.own_scopes(func_id)),
        None => captured_slot_names(ctx, func_id, stmts),
    };
    if caps.is_empty() {
        return;
    }
    struct UnstampedWrites<'a>(&'a HashMap<String, HashSet<crate::ir::SlotRef>>, bool);
    impl<'a> Visitor<'a> for UnstampedWrites<'_> {
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                self.1 |= v.slot.is_none() && self.0.contains_key(&v.name);
            }
            self.walk_assign_target(t);
        }
    }
    let mut uw = UnstampedWrites(&caps, false);
    for s in stmts.iter() {
        uw.visit_statement(s);
    }
    if !uw.1 {
        return;
    }
    // Whose first *unstamped* occurrence is a write: the stamped references
    // are the capture and may come first (`let tmp = self; ... self = this`).
    // The scan runs on a copy with the stamped references respelled.
    let unstamped = transforms::written_first_vars(&without_stamped(stmts, &caps));
    // Or, by identity (A3 step 2c): every unstamped reference of the name is a
    // local of this body (a register or a made binding), whatever comes first.
    let own = own_local_names(stmts);
    let mut candidates: Vec<&String> = caps
        .keys()
        .filter(|n| unstamped.contains(*n) || own.contains(*n))
        .collect();
    if candidates.is_empty() {
        return;
    }
    struct StampedWrites(HashSet<String>);
    impl<'a> Visitor<'a> for StampedWrites {
        fn visit_statement(&mut self, s: &'a Statement) {
            if let Some(name) = s.declared_var() {
                if name.slot.is_some() {
                    self.0.insert(name.name.clone());
                }
            }
            self.walk_statement(s);
        }
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                if v.slot.is_some() {
                    self.0.insert(v.name.clone());
                }
            }
            self.walk_assign_target(t);
        }
    }
    let mut sw = StampedWrites(HashSet::new());
    for s in stmts.iter() {
        sw.visit_statement(s);
    }
    candidates.retain(|n| !sw.0.contains(*n));
    if candidates.is_empty() {
        return;
    }
    let mut taken: HashSet<String> = var_refs(stmts)
        .into_iter()
        .map(|(n, _)| n.to_string())
        .collect();
    taken.extend(caps.keys().cloned());
    let mut renames: HashMap<String, String> = HashMap::new();
    for n in candidates {
        let fresh = super::shared_bodies::fresh_name(n, &taken);
        taken.insert(fresh.clone());
        renames.insert(n.clone(), fresh);
    }
    struct Rename<'a>(&'a HashMap<String, String>);
    impl Rename<'_> {
        fn var(&self, v: &mut crate::ir::Var) {
            if v.slot.is_none() {
                if let Some(new) = self.0.get(&v.name) {
                    v.name = new.clone();
                }
            }
        }
    }
    impl MutVisitor for Rename<'_> {
        fn visit_statement(&mut self, s: &mut Statement) {
            if let Some(name) = s.declared_var_mut() {
                self.var(name);
            }
            self.walk_statement(s);
        }
        fn visit_expression(&mut self, e: &mut Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                self.var(v);
            }
            self.walk_expression(e);
        }
        fn visit_assign_target(&mut self, t: &mut AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                self.var(v);
            }
            self.walk_assign_target(t);
        }
    }
    let mut r = Rename(&renames);
    for s in stmts.iter_mut() {
        r.visit_statement(s);
    }
}

// The names whose unstamped references in `stmts` all carry a local identity
// (a register or a made binding, not a parameter): the body's own variables
// under those spellings.
fn own_local_names(stmts: &[Statement]) -> HashSet<String> {
    use crate::ir::{AssignTarget, Binding, Expression, Value, Var, Visitor};
    #[derive(Default)]
    struct V(HashMap<String, (usize, usize)>);
    impl V {
        fn see(&mut self, v: &Var) {
            if v.slot.is_some() {
                return;
            }
            let e = self.0.entry(v.name.clone()).or_default();
            e.0 += 1;
            e.1 += usize::from(v.local.is_some_and(|l| !l.is_param()));
        }
    }
    impl<'a> Visitor<'a> for V {
        fn visit_statement(&mut self, s: &'a Statement) {
            if let Some(name) = s.declared_var() {
                self.see(name);
            }
            self.walk_statement(s);
        }
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                self.see(v);
            }
            self.walk_expression(e);
        }
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                self.see(v);
            }
            self.walk_assign_target(t);
        }
    }
    let mut v = V::default();
    for s in stmts {
        v.visit_statement(s);
    }
    v.0.into_iter()
        .filter(|(_, (n, l))| *n > 0 && n == l)
        .map(|(name, _)| name)
        .collect()
}

// A name a function nested in this body captures (it is in `outer`, so this
// body must not declare it) that the body also uses for a variable of its own:
// one name, two variables in one scope. Left as it is, the body's writes land
// on the enclosing variable (Discord's `computeHappeningNowState` callback
// overwrote the hook's `hasItem1`, which an arrow inside it reads). The body's
// references, every one carrying a local identity of its own (a register, a
// made binding, or a parameter under a name the signature does not print:
// `obj = arg0`), take a
// fresh name, as `split_capture_and_local` does for a capture the body itself
// reads (IDENTITY_PLAN.md A3 step 2c). A name with any stamped reference here is
// that function's case, and one with a reference of no identity is left alone.
// Returns how many names were split.
fn split_local_from_nested_capture(
    stmts: &mut [Statement],
    outer: &HashSet<String>,
    params: &[String],
) -> usize {
    use crate::ir::{AssignTarget, Binding, Expression, MutVisitor, Value, Var, Visitor};
    if outer.is_empty() {
        return 0;
    }
    #[derive(Default)]
    struct Seen {
        // name -> (references, of which a local)
        refs: HashMap<String, (usize, usize)>,
        // A name only read here is no variable of this body, and hides none.
        bound: HashSet<String>,
    }
    impl Seen {
        fn see(&mut self, v: &Var) {
            let local = v.slot.is_none() && v.local.is_some() && !is_factory_param(v);
            let e = self.refs.entry(v.name.clone()).or_default();
            e.0 += 1;
            e.1 += usize::from(local);
        }
    }
    impl<'a> Visitor<'a> for Seen {
        fn visit_statement(&mut self, s: &'a Statement) {
            if let Some(name) = s.declared_var() {
                self.bound.insert(name.name.clone());
                self.see(name);
            }
            self.walk_statement(s);
        }
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                self.see(v);
            }
            self.walk_expression(e);
        }
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                self.bound.insert(v.name.clone());
                self.see(v);
            }
            self.walk_assign_target(t);
        }
    }
    let mut seen = Seen::default();
    for s in stmts.iter() {
        seen.visit_statement(s);
    }
    let mut names: Vec<&String> = seen
        .refs
        .iter()
        .filter(|(n, (all, local))| {
            *all > 0
                && all == local
                && seen.bound.contains(*n)
                && outer.contains(*n)
                && !params.iter().any(|p| p == *n)
        })
        .map(|(n, _)| n)
        .collect();
    if names.is_empty() {
        return 0;
    }
    names.sort();
    let mut taken: HashSet<String> = seen.refs.keys().cloned().collect();
    taken.extend(outer.iter().cloned());
    taken.extend(params.iter().cloned());
    let mut renames: HashMap<String, String> = HashMap::new();
    for n in names {
        let fresh = super::shared_bodies::fresh_name(n, &taken);
        taken.insert(fresh.clone());
        renames.insert(n.clone(), fresh);
    }
    struct Rename<'a>(&'a HashMap<String, String>);
    impl Rename<'_> {
        fn var(&self, v: &mut Var) {
            if v.slot.is_none() && v.local.is_some() {
                if let Some(new) = self.0.get(&v.name) {
                    v.name = new.clone();
                }
            }
        }
    }
    impl MutVisitor for Rename<'_> {
        fn visit_statement(&mut self, s: &mut Statement) {
            if let Some(name) = s.declared_var_mut() {
                self.var(name);
            }
            self.walk_statement(s);
        }
        fn visit_expression(&mut self, e: &mut Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                self.var(v);
            }
            self.walk_expression(e);
        }
        fn visit_assign_target(&mut self, t: &mut AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                self.var(v);
            }
            self.walk_assign_target(t);
        }
    }
    let mut r = Rename(&renames);
    for s in stmts.iter_mut() {
        r.visit_statement(s);
    }
    renames.len()
}

static NESTED_SPLITS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

impl PipelineContext {
    // The slots of a machine's scope parked in or collapsed into this function
    // (S3.2b), under every name they go by now: `keep_raw_machines` bound the
    // names the slots had then, and a later pass can name a slot's references
    // anew (`closure_5`), which nothing else declares, since a body below only
    // captures it. A name the body declares already, or a parameter, is left.
    fn bind_parked_slots(
        &self,
        func_id: u32,
        stmts: &mut Vec<Statement>,
        params: &[String],
        scopes: Option<&ScopeIndex>,
    ) {
        let Some(ctx) = self.closure_ctx.as_ref() else {
            return;
        };
        let owned: Vec<u32> = match scopes {
            Some(ix) => ix.parked_of(func_id).to_vec(),
            None => ctx
                .parked_scopes
                .iter()
                .copied()
                .filter(|&s| ctx.scope_function(s) == func_id)
                .collect(),
        };
        if owned.is_empty() {
            return;
        }
        let mut have: HashSet<String> = params.iter().cloned().collect();
        for s in stmts.iter() {
            if let Some(name) = s.declared_var() {
                have.insert(name.name.clone());
            }
        }
        // A name the body uses for something else is not this slot's to take.
        for (name, slot) in crate::analysis::closure::stamps::var_refs(stmts) {
            if !slot.is_some_and(|s| owned.contains(&s.owner)) {
                have.insert(name.to_string());
            }
        }
        let mut lets = Vec::new();
        for &scope in &owned {
            let from = crate::ir::SlotRef {
                owner: scope,
                slot: 0,
            };
            let to = crate::ir::SlotRef {
                owner: scope,
                slot: u32::MAX,
            };
            for (&slot, names) in self.slot_names.range(from..=to) {
                for name in &names.all {
                    // As render prep spelled it (`var` is `_var` by now).
                    let name = transforms::renamed_reserved(name);
                    if crate::util::is_valid_identifier(&name) && have.insert(name.clone()) {
                        lets.push(Statement::Let {
                            name: crate::ir::Var {
                                name: name.clone(),
                                slot: Some(slot),
                                local: None,
                            },
                            value: crate::ir::Expression::Value(crate::ir::Value::Constant(
                                crate::ir::Constant::Undefined,
                            )),
                            kind: crate::ir::VarKind::Let,
                        });
                    }
                }
            }
        }
        if !lets.is_empty() {
            lets.append(stmts);
            *stmts = lets;
        }
    }

    // The parameter names a body renders with.
    pub(super) fn render_params(
        &self,
        file: &BytecodeFile,
        func_id: u32,
        stmts: &[Statement],
    ) -> Vec<String> {
        if let Some(names) = self.global_analysis.param_names.get(&func_id) {
            // Two distinct names can collapse into one once sanitised, so
            // distinctness is checked after.
            crate::pipeline::make_params_distinct(
                crate::pipeline::params_from_names(file, func_id, names, stmts)
                    .iter()
                    .map(|p| crate::util::sanitize_identifier(p)),
            )
        } else {
            crate::pipeline::make_params_distinct(
                get_function_params(file, func_id, stmts)
                    .into_iter()
                    .map(|p| crate::util::sanitize_identifier(&p)),
            )
        }
    }

    // A parameter named like a variable of an enclosing function that the body,
    // or a function nested in it, reads under that name (IDENTITY_PLAN.md A3
    // step 4b, I2 `CaptureAndParam`). The parameter is named early, from what
    // callers pass (`activateKeepAwakeAsync(ExpoKeepAwakeDefaultTag)`), and the
    // enclosing variable late (W16h's module bindings, import names), so no
    // check at naming time saw the two meet: printed, the parameter shadowed
    // the capture (`module_2904.mapDeprecatedOptions(obj)` called on the
    // options object). Judged by identity: a reference under the name stamped
    // to a slot this function does not own is the capture; the parameter's
    // own references carry its parameter identity. A local of the body named
    // since is the same clash (`pendingLanes = root.pendingLanes` beside the
    // parameter `pendingLanes`): `params_held_by_locals`, `params_held_by_slots`. Only a slot of an
    // enclosing function counts: a nested function's own slot under the name
    // is bound there and hides nothing. The parameter takes
    // `arg<i>` then, its references renamed by that identity. A slot of the
    // function's own under the name (the parameter's copy, `url`) is not a
    // capture: `drop_slot_lets_of_params` decides that one.
    fn separate_params_from_captures(
        &self,
        func_id: u32,
        params: &mut [String],
        stmts: &mut [Statement],
    ) {
        use crate::ir::{AssignTarget, Binding, Expression, MutVisitor, Value};
        let Some(ctx) = self.closure_ctx.as_ref() else {
            return;
        };
        // A slot of an enclosing function (or a scope parked in one): what the
        // parameter would hide. A nested function's own slots are not: it
        // binds them itself.
        let ancestors: HashSet<u32> = ctx.ancestors_of(func_id).into_iter().collect();
        let outer = |s: &crate::ir::SlotRef| {
            ancestors.contains(&s.owner)
                || (ctx.is_block_scope(s.owner) || ctx.parked_scopes.contains(&s.owner))
                    && ancestors.contains(&ctx.scope_function(s.owner))
        };
        let captured_names = |body: &[Statement], into: &mut HashSet<String>| {
            for (name, slot) in crate::analysis::closure::stamps::var_refs(body) {
                if slot.as_ref().is_some_and(outer) {
                    into.insert(name.to_string());
                }
            }
        };
        let mut captures: HashSet<String> = HashSet::new();
        captured_names(stmts, &mut captures);
        let mut seen = HashSet::new();
        let mut visit = |roots: Vec<u32>, creations: bool, into: &mut HashSet<String>| {
            let mut stack = roots;
            while let Some(f) = stack.pop() {
                if !seen.insert(f) {
                    continue;
                }
                if let Some(body) = self.all_ir.get(&f) {
                    captured_names(body, into);
                    if creations {
                        collect_function_refs(body, &mut stack);
                    }
                }
                if let Some(kids) = self.child_functions.get(&f) {
                    stack.extend(kids.iter().copied());
                }
            }
        };
        let children = self.child_functions.get(&func_id);
        visit(children.cloned().unwrap_or_default(), false, &mut captures);
        // What the body creates beyond its children: a function inlined here
        // brought those it creates (Expensify 10287, `result`). One of them may be
        // shared, and stamped with another creator's scope: a name this
        // function's own copy of the parameter has is that copy there.
        let mut inlined: HashSet<String> = HashSet::new();
        let mut created = Vec::new();
        collect_function_refs(stmts, &mut created);
        visit(created, true, &mut inlined);
        let (held, copied) = params_held_by_slots(func_id, params, stmts);
        let mut locals = params_held_by_locals(func_id, params, stmts);
        // The parameter's copy keeps the name, so moving the parameter would
        // leave the local and the copy as they are and declare the name twice.
        locals.retain(|i| !copied.contains(i));
        locals.extend(held);
        let clashing: Vec<usize> = (0..params.len())
            .filter(|&i| {
                captures.contains(&params[i])
                    || locals.contains(&i)
                    || inlined.contains(&params[i]) && !copied.contains(&i)
            })
            .collect();
        captures.extend(inlined);
        if clashing.is_empty() {
            return;
        }
        let mut taken: HashSet<String> = params.iter().cloned().collect();
        crate::pipeline::collect_existing_var_names(stmts, &mut taken);
        taken.extend(captures.iter().cloned());
        let mut renames: HashMap<u32, String> = HashMap::new();
        for i in clashing {
            let mut fresh = format!("arg{i}");
            let mut k = 2;
            while taken.contains(&fresh) {
                fresh = format!("arg{i}_{k}");
                k += 1;
            }
            taken.insert(fresh.clone());
            log::debug!(target: "slots", "F{func_id}: parameter {i} `{}` is a capture's name; now `{fresh}`", params[i]);
            params[i] = fresh.clone();
            renames.insert(i as u32, fresh);
        }
        struct Rename<'r>(&'r HashMap<u32, String>);
        impl Rename<'_> {
            fn var(&self, v: &mut crate::ir::Var) {
                if v.slot.is_some() {
                    return;
                }
                if let Some(name) = v
                    .local
                    .and_then(|l| l.param_index())
                    .and_then(|i| self.0.get(&i))
                {
                    v.name = name.clone();
                }
            }
        }
        impl MutVisitor for Rename<'_> {
            fn visit_statement(&mut self, s: &mut Statement) {
                if let Some(name) = s.declared_var_mut() {
                    self.var(name);
                }
                self.walk_statement(s);
            }
            fn visit_expression(&mut self, e: &mut Expression) {
                if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                    self.var(v);
                }
                self.walk_expression(e);
            }
            fn visit_assign_target(&mut self, t: &mut AssignTarget) {
                if let AssignTarget::Binding(Binding::Variable(v)) = t {
                    self.var(v);
                }
                self.walk_assign_target(t);
            }
        }
        let mut r = Rename(&renames);
        for s in stmts.iter_mut() {
            r.visit_statement(s);
        }
    }

    // A bare `let x;` for a slot of this body named like one of its
    // parameters, a slot nothing ever writes: the body copied the parameter in
    // (an async wrapper's machine slots, `url = url` dropped as a
    // self-assignment), so the parameter is the slot's binding as printed, and
    // the `let` redeclared it, a syntax error (`(arg0, url) => { let url; }`),
    // when nothing writes the name.
    // Where anything writes the name, another variable may share it (a
    // response named after the key it is sent under, `action_type`): the
    // `let` stays, loud, until that variable is named apart.
    fn drop_slot_lets_of_params(
        &self,
        func_id: u32,
        stmts: &mut Vec<Statement>,
        params: &[String],
    ) {
        use crate::ir::{AssignTarget, Binding, Expression, SlotRef, Value, Visitor};
        let candidates: Vec<(SlotRef, String)> = stmts
            .iter()
            .filter_map(|s| match s {
                Statement::Let {
                    name,
                    value: Expression::Value(Value::Constant(crate::ir::Constant::Undefined)),
                    ..
                } if params.contains(&name.name) => name.slot.map(|slot| (slot, name.name.clone())),
                _ => None,
            })
            .collect();
        if candidates.is_empty() {
            return;
        }
        // Any write of the name, whatever its stamp: with the `let` gone, the
        // name binds to the parameter, and a write to another variable under
        // it (Discord's `_fireSurveyAction`, whose response slot shares the
        // parameter copy's name: `action_type = value`) would land there.
        // A copy of the parameter under its name (`url = url`: the slot
        // filled from the parameter, or the machine's prologue copying the
        // wrapper's slot into its own) is the same chain of copies of the
        // parameter, not another variable; render drops it. Told by identity
        // (IDENTITY_PLAN.md A3 step 4b): the value is the parameter or a slot.
        // A same-named value that is neither, a local of the body, is another
        // variable, and its write counts. `spelled` counts the copies the
        // spelling alone would have let through and identity does not.
        struct Writes<'a>(&'a [(SlotRef, String)], HashSet<SlotRef>, usize);
        impl<'a> Visitor<'a> for Writes<'_> {
            fn visit_statement(&mut self, s: &'a Statement) {
                if let Statement::Assign {
                    target: AssignTarget::Binding(Binding::Variable(t)),
                    value: Expression::Value(Value::Binding(Binding::Variable(v))),
                } = s
                {
                    if t.name == v.name {
                        let copy = v.slot.is_some() || v.local.is_some_and(|l| l.is_param());
                        if copy {
                            return;
                        }
                        if self
                            .0
                            .iter()
                            .any(|(slot, name)| t.name == *name || t.slot == Some(*slot))
                        {
                            self.2 += 1;
                        }
                    }
                }
                self.walk_statement(s);
            }
            fn visit_assign_target(&mut self, t: &'a AssignTarget) {
                if let AssignTarget::Binding(Binding::Variable(v)) = t {
                    // A write to a parameter itself, by identity, binds to that
                    // parameter with or without the `let`: it is no other
                    // variable landing there (A3 step 2c).
                    let to_a_param = v.slot.is_none() && v.local.is_some_and(|l| l.is_param());
                    for (slot, name) in self.0 {
                        if (v.name == *name && !to_a_param) || v.slot == Some(*slot) {
                            self.1.insert(*slot);
                        }
                    }
                }
                self.walk_assign_target(t);
            }
        }
        let candidates_ref = &candidates;
        let mut w = Writes(candidates_ref, HashSet::new(), 0);
        for s in stmts.iter() {
            w.visit_statement(s);
        }
        let mut stack: Vec<u32> = self
            .child_functions
            .get(&func_id)
            .cloned()
            .unwrap_or_default();
        let mut seen = HashSet::new();
        while let Some(f) = stack.pop() {
            if !seen.insert(f) {
                continue;
            }
            if let Some(body) = self.all_ir.get(&f) {
                for s in body {
                    w.visit_statement(s);
                }
            }
            if let Some(kids) = self.child_functions.get(&f) {
                stack.extend(kids.iter().copied());
            }
        }
        let written = w.1;
        if w.2 > 0 {
            log::debug!(target: "slots", "F{func_id}: {} same-named copies of a parameter slot are no copy by identity", w.2);
        }
        stmts.retain(|s| match s {
            Statement::Let {
                name,
                value: Expression::Value(Value::Constant(crate::ir::Constant::Undefined)),
                ..
            } => !name.slot.is_some_and(|slot| {
                candidates.iter().any(|(c, _)| *c == slot) && !written.contains(&slot)
            }),
            _ => true,
        });
    }

    // Build pre-rendered inline function bodies for ALL functions.
    // Multi-pass approach for multi-level nesting support.
    /// The slot identity check (closure model K4.3) over every body as codegen
    /// renders it: nested bodies as `build_all_inline_bodies` prepares them and
    /// module factories as `generate_function_code` does. `None` without a
    /// closure context.
    pub fn check_slot_identity(
        &self,
        file: &BytecodeFile,
    ) -> Option<crate::analysis::closure::identity::Violations> {
        use crate::analysis::closure::identity::{check_slot_identity, RenderedBody};
        let ctx = self.closure_ctx.as_ref()?;
        let mut prepared = self.prepare_render_bodies(file);
        crate::analysis::closure::stamps::report_identity_mix("at W17 (check)");
        // The copies of shared bodies, as `build_all_inline_bodies` makes
        // them; each sits in the body that creates it.
        let variants = self.shared_body_variants(&mut prepared);
        let factories: BTreeMap<u32, (Vec<String>, Vec<Statement>)> = self
            .registry
            .function_to_module
            .keys()
            .filter_map(|&f| self.prepare_factory_body(file, f).map(|b| (f, b)))
            .collect();
        let mut copy_parent: BTreeMap<u32, u32> = BTreeMap::new();
        for (&g, (_, stmts)) in prepared.iter().chain(factories.iter()) {
            for c in super::shared_bodies::created(stmts) {
                if variants.origin.contains_key(&c) {
                    copy_parent.insert(c, g);
                }
            }
        }
        let bodies = prepared
            .iter()
            .map(|b| (b, false))
            .chain(factories.iter().map(|b| (b, true)))
            .map(|((&f, (params, stmts)), module)| {
                let copy_of = variants
                    .origin
                    .get(&f)
                    .and_then(|&o| Some((o, *copy_parent.get(&f)?)));
                (
                    f,
                    RenderedBody {
                        params,
                        stmts,
                        module,
                        copy_of,
                    },
                )
            })
            .collect();
        Some(check_slot_identity(&bodies, ctx))
    }

    pub(super) fn build_all_inline_bodies(&mut self, file: &BytecodeFile) {
        // Precompute IPA-renamed + cleaned statements once to avoid cloning per rendering pass
        let tt = crate::pipeline::timing::start("W17/ prepare");
        let mut prepared = self.prepare_render_bodies(file);
        tt.end();
        prep_timers::report();
        crate::analysis::closure::stamps::report_identity_mix("at W17 declare");
        log::debug!(
            target: "slots",
            "at W17 declare  locals split from a nested capture: {}",
            NESTED_SPLITS.swap(0, std::sync::atomic::Ordering::Relaxed)
        );
        let tt = crate::pipeline::timing::start("W17/ shared body variants");
        self.log_shared_shapes(&prepared);
        let variants = self.shared_body_variants(&mut prepared);
        self.variant_origin = variants.origin;
        self.holder_variants = variants.by_holder;
        self.copy_writes = variants.writes;
        // `prepare_render_bodies` declared each creator before its copies
        // existed: a variable only a copy assigns was declared `const`.
        for (g, writes) in &self.copy_writes {
            if let Some((_, stmts)) = prepared.get_mut(g) {
                super::shared_bodies::relax_written_consts(stmts, writes);
            }
        }
        // A copy of the creator creates the same functions.
        let copies = self.variant_origin.iter().map(|(&id, &of)| (id, of));
        let creators = variants.undeclared.keys().map(|&g| (g, g));
        for (id, g) in creators.chain(copies) {
            if let (Some(names), Some((_, stmts))) =
                (variants.undeclared.get(&g), prepared.get_mut(&id))
            {
                super::shared_bodies::declare_unsaid(stmts, names);
            }
        }
        self.copy_unset = variants.undeclared;
        self.copy_unset.retain(|g, _| !prepared.contains_key(g));
        for (&func, (_, stmts)) in &prepared {
            crate::analysis::closure::stamps::record_render(self.closure_ctx.as_ref(), func, stmts);
        }
        tt.end();

        let tt = crate::pipeline::timing::start("W17/ names hiding a variable");
        self.unnamed_functions = Arc::new(self.functions_hiding_an_outer_variable(file, &prepared));
        tt.end();

        // Reverse dependency map: child function id -> parents that reference it by
        // id (`Expression::Function { id }`). A parent's rendered string only
        // changes between passes when one of the inline bodies it references
        // changed, so later passes re-render only the affected parents instead of
        // every function. This turns the multi-pass cost from passes x all
        // functions into all functions plus a quickly shrinking dirty set.
        let mut referenced_by: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        for (&func_id, (_, body_stmts)) in &prepared {
            let mut refs = Vec::new();
            collect_function_refs(body_stmts, &mut refs);
            refs.sort_unstable();
            refs.dedup();
            for child in refs {
                referenced_by.entry(child).or_default().push(func_id);
            }
        }

        // Pass 1: render every function against an empty inline map. Everything
        // produced counts as changed relative to that empty starting point.
        let tt = crate::pipeline::timing::start("W17/ render pass 1");
        // Every module's import map is the same; built once for all the
        // renders below.
        let imports = Arc::new(self.all_import_names());
        let mut current = self.render_prepared_bodies(
            file,
            &prepared,
            &Arc::new(BTreeMap::new()),
            None,
            &imports,
        );
        tt.end();
        let mut t_render = std::time::Duration::ZERO;
        let mut t_merge = std::time::Duration::ZERO;
        let mut t_count = std::time::Duration::ZERO;
        let mut n_passes = 0usize;
        let mut n_rendered = 0usize;
        let mut changed: Vec<u32> = current.keys().copied().collect();
        let mut holes = count_body_holes(&current);
        log::debug!(
            "[pipeline] inline bodies: {} prepared of {} ir, {} holes after pass 1",
            prepared.len(),
            self.all_ir.len(),
            holes
        );

        for _ in 1..MAX_INLINE_BODY_PASSES {
            // Dirty set: parents that reference a body which changed last pass.
            let mut dirty: BTreeSet<u32> = BTreeSet::new();
            for c in &changed {
                if let Some(parents) = referenced_by.get(c) {
                    dirty.extend(parents.iter().copied());
                }
            }
            if dirty.is_empty() {
                break;
            }

            let at = std::time::Instant::now();
            n_passes += 1;
            n_rendered += dirty.len();
            let shared = Arc::new(std::mem::take(&mut current));
            let updated =
                self.render_prepared_bodies(file, &prepared, &shared, Some(&dirty), &imports);
            current = Arc::try_unwrap(shared).unwrap_or_else(|a| (*a).clone());
            t_render += at.elapsed();
            let at = std::time::Instant::now();

            changed.clear();
            let mut capped = 0usize;
            for (id, body) in updated {
                // A body that grew past the cap keeps its previous rendering:
                // a function of that size only exists through embedding, and
                // holding it would let one pass take the whole run with it.
                if body.len() > MAX_INLINE_BODY_CHARS && current.contains_key(&id) {
                    capped += 1;
                    log::debug!(
                        "[pipeline] inline bodies: F{id} kept at its previous size, {} chars over cap",
                        body.len()
                    );
                    continue;
                }
                if current.get(&id).is_none_or(|prev| prev != &body) {
                    changed.push(id);
                }
                current.insert(id, body);
            }
            if capped > 0 {
                log::debug!(
                    "[pipeline] inline bodies: {capped} bodies over the size cap this pass"
                );
            }
            t_merge += at.elapsed();
            if changed.is_empty() {
                break;
            }
            let at = std::time::Instant::now();
            // Every function referenced by id is embedded as text in its
            // parent, so the size of the map grows with each level of nesting
            // and, where one function is referenced from many sites, with the
            // number of sites. Past a fixed budget the run is no longer
            // rendering, it is copying: stop here and leave the rest as holes.
            let bytes: usize = current.values().map(String::len).sum();
            if bytes > MAX_INLINE_BODY_BYTES {
                log::debug!(
                    "[pipeline] inline bodies: {bytes} bytes after pass, over budget, stopping"
                );
                t_count += at.elapsed();
                break;
            }
            holes = count_body_holes(&current);
            t_count += at.elapsed();
        }
        crate::pipeline::timing::record("W17/ later passes render", t_render);
        crate::pipeline::timing::record("W17/ later passes compare", t_merge);
        crate::pipeline::timing::record("W17/ later passes size and holes", t_count);
        log::debug!(
            target: "timing",
            "[timing] W17 later passes: {n_passes} passes, {n_rendered} bodies rendered"
        );
        let tt = crate::pipeline::timing::start("W17/ missing bodies");
        log::debug!("[pipeline] inline bodies: {holes} holes after passes");

        // Ids referenced from a rendered body but absent from the map (IR gen
        // skipped them, or they were dropped) stay as `{ ... }`. Build those
        // from bytecode once, then re-render only the parents that name them.
        // A module factory is referenced by the registration in the entry
        // function and is rendered as its module, never inline, so it is not
        // missing. Counting the 17k of them here used up the rebuild budget
        // before a single real gap was looked at.
        let missing = missing::ids_referenced_but_missing(
            &prepared,
            &current,
            &self.registry.function_to_module,
        );
        log::debug!(
            "[pipeline] inline bodies: {} referenced ids have no body",
            missing.len()
        );
        if !missing.is_empty() {
            let filled = self.render_missing_from_bytecode(file, &missing, &mut current, &imports);
            let mut dirty: BTreeSet<u32> = BTreeSet::new();
            for id in filled.keys() {
                if let Some(parents) = referenced_by.get(id) {
                    dirty.extend(parents.iter().copied());
                }
            }
            for (id, body) in filled {
                current.insert(id, body);
            }
            if !dirty.is_empty() {
                let shared = Arc::new(std::mem::take(&mut current));
                let updated =
                    self.render_prepared_bodies(file, &prepared, &shared, Some(&dirty), &imports);
                current = Arc::try_unwrap(shared).unwrap_or_else(|a| (*a).clone());
                for (id, body) in updated {
                    // Only keep a re-render that removes holes. A pass that
                    // copies a still-empty body into every caller multiplies them.
                    let old = current
                        .get(&id)
                        .map(|s| s.matches(crate::transforms::BODY_HOLE).count())
                        .unwrap_or(0);
                    if body.matches(crate::transforms::BODY_HOLE).count() <= old {
                        current.insert(id, body);
                    }
                }
            }
        }

        tt.end();
        self.inline_bodies = Arc::new(current);
        if crate::analysis::closure::bindings::enabled() {
            self.printed_bodies = Some(prepared);
        }
    }

    // The recovered worklet source for `func_id`, looked up by the function's
    // bytecode name (the join key, both the name and the source come from the
    // binary). Returns the source already shaped as a function expression.
    pub(super) fn worklet_source_for(&self, file: &BytecodeFile, func_id: u32) -> Option<String> {
        if self.worklet_sources.is_empty() {
            return None;
        }
        let name = file
            .function_headers
            .get(func_id as usize)
            .and_then(|h| file.string_at(h.function_name()))
            .map(|e| e.value.clone())?;
        let src = self.worklet_sources.get(&name)?;
        // The recovered text is the source of one function; an `export`
        // keyword on it belongs to the module it came from, not to the
        // expression position it is rendered in.
        let src = src
            .trim_start()
            .strip_prefix("export default ")
            .or_else(|| src.trim_start().strip_prefix("export "))
            .unwrap_or(src);
        Some(format!("/* worklet (recovered source) */ {src}"))
    }

    // Precompute IPA-renamed, cleaned, and declaration-inserted statements for all
    // non-factory functions. Each function is prepared independently from read only
    // shared state, so fan the work out across cores.
    // The names of a function's own environment slots, as the closure
    // context resolved them: what its closures read them as.
    pub(super) fn own_env_slot_names(&self, func_id: u32) -> HashSet<String> {
        let Some(ctx) = self.closure_ctx.as_ref() else {
            return HashSet::new();
        };
        let Some(info) = ctx.function_closures.get(&func_id) else {
            return HashSet::new();
        };
        info.slots
            .keys()
            .filter(|k| crate::analysis::closure::info::is_own_slot(**k))
            .map(|&k| info.get_slot_name(k))
            .collect()
    }

    // Declare a nested (non-factory) body's variables, as codegen renders it:
    // ancestors' env slots stay assignments (only slots: an ancestor's plain
    // local `obj` must not stop a child's own `let obj`), and its own slots are
    // declared by the names its context gives them and, from the stamps, by
    // the names the body uses for them. A name the body uses, by stamp, for an
    // ancestor's slot stays an assignment whatever the context calls the slot.
    pub(super) fn insert_body_declarations(
        &self,
        func_id: u32,
        stmts: &mut Vec<Statement>,
        params: &[String],
    ) {
        self.insert_body_declarations_in(func_id, stmts, params, None);
    }

    // `insert_body_declarations`, looking up what `prep` holds when the caller
    // built it once for every body.
    fn insert_body_declarations_in(
        &self,
        func_id: u32,
        stmts: &mut Vec<Statement>,
        params: &[String],
        prep: Option<&PrepIndex>,
    ) {
        let scopes = prep.and_then(|p| p.scopes.as_ref());
        if let Some(ctx) = self.closure_ctx.as_ref() {
            split_capture_and_local(ctx, func_id, stmts, scopes);
        }
        self.drop_slot_lets_of_params(func_id, stmts, params);
        self.bind_parked_slots(func_id, stmts, params, scopes);
        let mut extra = self.extra_writes_for_function_in(func_id, prep.map(|p| &p.nested));
        // A builtin saved under its own name has no write of its own left; one
        // counted by name is some nested function's local (lodash's own
        // `parseInt`).
        if let (Some(p), Some(ix)) = (prep, scopes) {
            let own = ix.own_scopes(func_id);
            extra.retain(|n, _| {
                if !crate::ir::expr::display::is_builtin_global(n) {
                    return true;
                }
                let mut slots = own
                    .iter()
                    .flat_map(|&owner| {
                        let from = crate::ir::SlotRef { owner, slot: 0 };
                        let to = crate::ir::SlotRef {
                            owner,
                            slot: u32::MAX,
                        };
                        self.slot_names.range(from..=to)
                    })
                    .filter(|(_, names)| names.all.contains(n))
                    .map(|(slot, _)| slot)
                    .peekable();
                slots.peek().is_none() || slots.any(|slot| p.written_slots.contains(slot))
            });
        }
        // The names this body stores into an ancestor's slot under, by stamp,
        // where the owner binds them; and the ancestors' slot names (as the
        // context has them) that a function nested here uses, so a local
        // declared here cannot hide the ancestor's variable from it. Any other
        // name an ancestor's slot merely shares is this body's local (each of a
        // module's functions with its own `hasOwnProperty` temporary). Without
        // a closure context, the ancestors' slot names as the context has them.
        let ancestors = self.ancestor_env_slots.get(&func_id);
        let outer: HashSet<String> = match self.closure_ctx.as_ref() {
            Some(ctx) => {
                let captured = match scopes {
                    Some(ix) => crate::analysis::closure::stamps::captured_slot_names_with(
                        ctx,
                        func_id,
                        stmts,
                        ix.own_scopes(func_id),
                    ),
                    None => {
                        crate::analysis::closure::stamps::captured_slot_names(ctx, func_id, stmts)
                    }
                };
                let mut outer: HashSet<String> = captured
                    .into_iter()
                    .filter(|(name, slots)| slots.iter().all(|s| self.owner_binds(ctx, *s, name)))
                    .map(|(name, _)| name)
                    .collect();
                if let (Some(ancestors), Some(below)) =
                    (ancestors, self.outer_used_by_descendants.get(&func_id))
                {
                    // Matched by name only, so never a name this body writes
                    // before reading: that is its own local (a store to an
                    // ancestor's slot carries the slot's stamp and is in
                    // `outer` above). Left undeclared, the write assigned the
                    // nearest enclosing binding of the name, often a `const`
                    // (an async state machine's `obj = { value, done }`).
                    let mine = transforms::written_first_vars(stmts);
                    outer.extend(
                        ancestors
                            .intersection(below)
                            .filter(|n| !mine.contains(*n))
                            .cloned(),
                    );
                }
                outer
            }
            None => ancestors.cloned().unwrap_or_default(),
        };
        let mut outer = outer;
        outer.extend(factory_params(stmts));
        // Also a name this body writes first, left out of `outer` as its own
        // local: a function below still means the variable above by it, which
        // the local's declaration hid from it (`obj`, for `_extends`).
        let mut hidden = outer.clone();
        let below = prep.map_or(&self.outer_used_by_descendants, |p| &p.outer_used_below);
        hidden.extend(below.get(&func_id).into_iter().flatten().cloned());
        let split = split_local_from_nested_capture(stmts, &hidden, params);
        if split > 0 {
            NESTED_SPLITS.fetch_add(split, std::sync::atomic::Ordering::Relaxed);
        }
        let mut own_slots = self.own_env_slot_names(func_id);
        let slot_names = self.slot_names_of(func_id);
        own_slots.extend(slot_names.iter().cloned());
        self.retain_read_slots(func_id, stmts, &mut own_slots);
        // The names the body uses for its own slots: by stamp, and by the name
        // the other bodies give the slot when this body's own reference lost
        // its stamp (moment's `keys = Object.keys`, read by `hooks.locales()`).
        let mut own_used = crate::analysis::closure::stamps::own_slot_names(func_id, stmts);
        if !slot_names.is_empty() {
            let here: HashSet<&str> = crate::analysis::closure::stamps::var_refs(stmts)
                .into_iter()
                .map(|(n, _)| n)
                .collect();
            own_used.extend(
                slot_names
                    .iter()
                    .filter(|n| here.contains(n.as_str()) && !outer.contains(*n))
                    .cloned(),
            );
        }
        let fresh_slots = self.fresh_slot_names(func_id, stmts);
        own_used.extend(self.store_shared_loop_variables(func_id, stmts, &fresh_slots, scopes));
        // The same for a block environment it builds, on its own scope or on one
        // above it (it has none, or a generator body's wrapper holds it): no
        // other function's scope binds those slots.
        let blocks = self.blocks_built(func_id, scopes);
        let mut of_blocks: HashMap<String, crate::ir::SlotRef> = HashMap::new();
        if !blocks.is_empty() {
            // Only a name that is one slot here.
            of_blocks.extend(
                transforms::one_slot_names(stmts)
                    .into_iter()
                    .filter_map(|(n, slot)| Some((n, slot?)))
                    .filter(|(n, slot)| {
                        blocks.contains(&slot.owner)
                            && !outer.contains(n)
                            && crate::util::is_valid_identifier(n)
                            // On its own scope, the `let` at a first store at
                            // this level is in every reader's sight.
                            && !(self.built_on_own_scope(slot.owner, func_id)
                                && transforms::assigned_here_first(stmts, n))
                    }),
            );
        }
        // A closure's read counts for the slot it reads, not for any of its
        // name: two blocks with a slot of one name have a binding each.
        let mut read_by = self.own_slots_read_below(func_id, stmts, &own_used, &of_blocks);
        if !of_blocks.is_empty() {
            let fresh = fresh_each_round(stmts, &read_by);
            of_blocks.retain(|n, _| {
                let keep = !fresh.contains(n);
                if !keep {
                    read_by.forget(n);
                }
                keep
            });
        }
        own_used.extend(of_blocks.into_keys());
        transforms::insert_declarations_with_slots(
            stmts,
            params,
            &extra,
            &outer,
            &own_slots,
            &own_used,
            &fresh_slots,
            &read_by,
        );
        self.identify_unset_lets(func_id, stmts, scopes);
    }

    // The `let name;` above the body for a slot of this function, or of a block
    // it builds, that only its closures name: the declaration takes the slot's
    // identity where no bytecode stores the slot, since `undefined` is then
    // what every reader gets. One that is stored somewhere keeps none: its
    // value went to another name, a fault the wrong-variable check must see
    // (IDENTITY_PLAN.md A4d-iv).
    fn identify_unset_lets(
        &self,
        func_id: u32,
        stmts: &mut [Statement],
        scopes: Option<&ScopeIndex>,
    ) {
        let Some(ctx) = self.closure_ctx.as_ref() else {
            return;
        };
        let unset = |s: &Statement| {
            matches!(
                s,
                Statement::Let { name, value: crate::ir::Expression::Value(crate::ir::Value::Constant(
                    crate::ir::Constant::Undefined,
                )), .. } if name.slot.is_none()
            )
        };
        if ctx.never_stored.is_empty() || !stmts.first().is_some_and(unset) {
            return;
        }
        let mut named: HashMap<&str, Option<crate::ir::SlotRef>> = HashMap::new();
        let blocks = self.blocks_built(func_id, scopes);
        // (The last slot number is the names of all its blocks, no slot.)
        for owner in std::iter::once(func_id).chain(blocks) {
            let at = |slot| crate::ir::SlotRef { owner, slot };
            for (&slot, names) in self.slot_names.range(at(0)..at(u32::MAX)) {
                for n in &names.all {
                    // A name two slots go by says neither.
                    named
                        .entry(n)
                        .and_modify(|have| *have = have.filter(|h| *h == slot))
                        .or_insert(Some(slot));
                }
            }
        }
        for s in stmts.iter_mut().take_while(|s| s.declared_var().is_some()) {
            if !unset(s) {
                continue;
            }
            let Some(v) = s.declared_var_mut() else {
                continue;
            };
            if let Some(Some(slot)) = named.get(v.name.as_str()) {
                if ctx
                    .never_stored
                    .contains(&(ctx.scope_ref(slot.owner), slot.slot))
                {
                    v.slot = Some(*slot);
                    v.local = None;
                }
            }
        }
    }

    // Declare the variables of every class method body in `stmts`, each as the
    // function it is. The class pass rebuilds those bodies from IR and keeps
    // them inside `Statement::Class`, where no declaration pass reached: a
    // constructor's locals (`tmp`, `obj`, destructured options) were bound
    // only by codegen's module-level `let`, which vanishes as soon as any
    // other function in the module declares the same name for itself.
    pub(super) fn declare_class_methods(&self, stmts: &mut Vec<Statement>) {
        self.declare_class_methods_in(stmts, None);
    }

    fn declare_class_methods_in(&self, stmts: &mut Vec<Statement>, prep: Option<&PrepIndex>) {
        use crate::ir::{Expression, MutVisitor};
        struct Methods<'c>(&'c PipelineContext, Option<&'c PrepIndex>);
        impl MutVisitor for Methods<'_> {
            fn visit_statement(&mut self, s: &mut Statement) {
                if let Statement::Class { methods, .. } = s {
                    for m in methods.iter_mut() {
                        let (Expression::Function { id, .. }, Some(body)) = (&m.value, &mut m.body)
                        else {
                            continue;
                        };
                        transforms::note_class_method_stores(id.0, body);
                        self.0
                            .insert_body_declarations_in(id.0, body, &m.params, self.1);
                        self.visit_statement_list(body);
                    }
                }
                self.walk_statement(s);
            }
        }
        Methods(self, prep).visit_statement_list(stmts);
    }

    // Whether the scope that owns `slot` binds it as `name`. A function owner
    // declares every name any body gives its slot (`slot_names_of`), so a store
    // under any of them reaches the owner's scope; while the names disagree
    // (I1) each is its own variable there, shared by the bodies that spell it
    // the same, until `rename_slot` gives the slot one name. (A module factory
    // gets them from ESM codegen, at module level: `with_module_slot_names`.)
    // A block scope binds only what the context calls the slot or its
    // builder's body does.
    // An owner nothing creates any more renders nowhere and binds nothing: the
    // async wrapper that took its generator's body leaves the generator's
    // environment-creating function behind, and the body that now reads its
    // slots declares them itself.
    fn owner_binds(
        &self,
        ctx: &crate::analysis::closure::ClosureContext,
        slot: crate::ir::SlotRef,
        name: &str,
    ) -> bool {
        // A machine's parked or collapsed scope: its wrapper binds every name
        // the slot goes by (`keep_raw_machines`, `adopt_collapsed_machines`).
        if ctx.parked_scopes.contains(&slot.owner) {
            return true;
        }
        let owner = ctx.scope_function(slot.owner);
        let renders = self.created_functions.contains(&owner)
            || self.registry.function_to_module.contains_key(&owner)
            || !ctx.parent_function.contains_key(&owner);
        if !renders {
            return false;
        }
        if ctx
            .function_closures
            .get(&slot.owner)
            .is_some_and(|info| info.get_slot_name(slot.slot) == name)
        {
            return true;
        }
        // A slot of a function's block scope that only closures touch is in no
        // list and has no name but the placeholder they all read it by. The
        // function declares that one (sentry's page-load span, `closure_1_1`,
        // set by one listener and read by two others). One renamed since (moved
        // aside for the function's own slot of the name, `closure_52`) has that
        // name on record, which `get_slot_name` answers with the slot's number:
        // undeclared here, the setter's store was printed as its own `let`.
        if owner != slot.owner
            && ctx
                .function_closures
                .get(&slot.owner)
                .and_then(|info| info.slots.get(&slot.slot))
                .is_none_or(
                    |v| matches!(v, crate::analysis::closure::ClosureSlotValue::Variable(n) if n == name),
                )
            && crate::ir::placeholder::parse(name).is_some()
            && self
                .slot_names
                .get(&slot)
                .is_some_and(|n| n.all.len() == 1 && n.all.contains(name))
        {
            return true;
        }
        self.slot_names.get(&slot).is_some_and(|n| {
            n.in_owner.contains(name)
                || (owner == slot.owner
                    && n.all.contains(name)
                    && crate::util::is_valid_identifier(name))
        })
    }

    // Every name any body gives one of the function's own slots. The owner
    // declares them all: a slot only its closures fill
    // (`defineLazyObjectProperty`'s value cache, set by `setValue` and read by
    // `getValue`) is bound by no statement of the owner, and a slot its
    // readers spell differently from the owner (React's current fiber, `c100`
    // here and `_null2` there) left the other spelling to codegen's
    // module-level `let`, which disappears as soon as any function in the
    // module declares that name for itself.
    // Every name the function's own environment slots go by (the context's
    // names and the names any body gives them), and its ancestors' slot names:
    // a descendant's declaration pass takes such a name for a capture and does
    // not declare it, whatever identity its write carries (A3 step 2a).
    pub(super) fn parent_slot_names(&self, func_id: u32) -> HashSet<String> {
        let mut names = self.own_env_slot_names(func_id);
        names.extend(self.slot_names_of(func_id));
        if let Some(above) = self.ancestor_env_slots.get(&func_id) {
            names.extend(above.iter().cloned());
        }
        names
    }

    pub(super) fn slot_names_of(&self, func_id: u32) -> HashSet<String> {
        // Slots order by owner first, so a function's slots are one range. The
        // context's slot list is not used: it misses a slot only closures touch.
        let from = crate::ir::SlotRef {
            owner: func_id,
            slot: 0,
        };
        let to = crate::ir::SlotRef {
            owner: func_id,
            slot: u32::MAX,
        };
        self.slot_names
            .range(from..=to)
            .flat_map(|(_, n)| n.all.iter().cloned())
            // A name that is no identifier (`react-native`, a slot whose
            // `require` was lost) is codegen's to bind or not.
            .filter(|n| crate::util::is_valid_identifier(n))
            .collect()
    }

    // The names `stmts` uses for own slots that each round of a loop has anew
    // (`ClosureContext::fresh_slots`), and for nothing else.
    fn fresh_slot_names(&self, func_id: u32, stmts: &[Statement]) -> HashSet<String> {
        let Some(ctx) = self.closure_ctx.as_ref() else {
            return HashSet::new();
        };
        let own = (func_id, 0)..=(func_id, u32::MAX);
        if ctx.fresh_slots.range(own).next().is_none() {
            return HashSet::new();
        }
        let (mut fresh, mut other) = (HashSet::new(), HashSet::new());
        for (name, slot) in crate::analysis::closure::stamps::var_refs(stmts) {
            match slot {
                Some(s) if ctx.fresh_slots.contains(&(s.owner, s.slot)) => &mut fresh,
                _ => &mut other,
            }
            .insert(name);
        }
        fresh.difference(&other).map(|n| n.to_string()).collect()
    }

    // `transforms::store_shared_loop_variables` for the function's own slots.
    fn store_shared_loop_variables(
        &self,
        func_id: u32,
        stmts: &mut [Statement],
        fresh: &HashSet<String>,
        scopes: Option<&ScopeIndex>,
    ) -> HashSet<String> {
        let mut names = transforms::loop_variables(stmts);
        names.retain(|n| !fresh.contains(n));
        if names.is_empty() {
            return names;
        }
        let from = crate::ir::SlotRef {
            owner: func_id,
            slot: 0,
        };
        let to = crate::ir::SlotRef {
            owner: func_id,
            slot: u32::MAX,
        };
        let slots: HashMap<&str, crate::ir::SlotRef> = self
            .slot_names
            .range(from..=to)
            .flat_map(|(slot, n)| n.all.iter().map(|n| (n.as_str(), *slot)))
            .collect();
        // A generator's variables are slots of a block environment, or (v96) of the
        // body merged into this function: a closure's read of one names that scope.
        let within = match (self.closure_ctx.as_ref(), scopes) {
            (Some(_), Some(ix)) => ix.own_scopes(func_id),
            (Some(ctx), None) => crate::analysis::closure::stamps::own_scopes(ctx, func_id),
            (None, _) => HashSet::new(),
        };
        // By the slot its stamped mentions agree on: the store of a merged body may
        // carry none.
        let mut one: HashMap<&str, Option<crate::ir::SlotRef>> = HashMap::new();
        for (n, slot) in crate::analysis::closure::stamps::var_refs(stmts) {
            if let Some(slot) = slot.filter(|_| names.contains(n)) {
                one.entry(n)
                    .and_modify(|have| *have = have.filter(|h| *h == slot))
                    .or_insert(Some(slot));
            }
        }
        let of_blocks: HashMap<String, crate::ir::SlotRef> = one
            .into_iter()
            .filter_map(|(n, slot)| Some((n.to_string(), slot?)))
            .filter(|(_, slot)| slot.owner != func_id && within.contains(&slot.owner))
            .collect();
        names.retain(|n| slots.contains_key(n.as_str()) || of_blocks.contains_key(n));
        let read_by = self.own_slots_read_below(func_id, stmts, &names, &of_blocks);
        transforms::store_shared_loop_variables(stmts, &names, &read_by, |n| {
            of_blocks.get(n).copied().unwrap_or_else(|| slots[n])
        })
    }

    // Declare a module factory's variables: codegen binds what the module writes
    // and never declares (an import, or a module-level `let`). Its class
    // methods are declared like any function.
    pub(super) fn insert_factory_declarations(
        &self,
        func_id: u32,
        stmts: &mut Vec<Statement>,
        params: &[String],
    ) {
        self.declare_class_methods(stmts);
        let extra = self.extra_writes_for_function(func_id);
        // A slot the module fills only inside a block (`if (x) h = a; else h =
        // b;`) and its functions read needs its binding above the block, as in
        // any function: a `let` in each branch hid the module's own from every
        // reader, which then saw `undefined` (an exported getter's value, the
        // scheduler's `schedulePerformWorkUntilDeadline`).
        let mut own_used = crate::analysis::closure::stamps::own_slot_names(func_id, stmts);
        // By stamp only: a temporary in a block that is merely spelled like a
        // slot of the module keeps its own `let`, or it would store into the
        // slot. A slot spelled like a global (`setTimeout`) stays as it was:
        // the module reads the global under that name too.
        let inside = transforms::assigned_only_in_blocks(stmts);
        own_used.retain(|n| inside.contains(n) && !crate::ir::expr::display::is_builtin_global(n));
        let fresh_slots = self.fresh_slot_names(func_id, stmts);
        own_used.extend(self.store_shared_loop_variables(func_id, stmts, &fresh_slots, None));
        let read_by = self.own_slots_read_below(func_id, stmts, &own_used, &HashMap::new());
        let none = HashSet::new();
        transforms::insert_declarations_with_slots(
            stmts,
            params,
            &extra,
            &none,
            &none,
            &own_used,
            &fresh_slots,
            &read_by,
        );
    }

    // Keep the own-slot names something reads as this function's variable:
    // the body itself, or a function below it, by a reference stamped with
    // one of this function's slots or unstamped. Any other name is one the
    // context or another body once gave the slot, and declaring it binds
    // nothing anyone uses (the global function's `let React10;`, a stale
    // `let value2;` beside the `value` its closures read). A reference below
    // stamped with an ancestor's slot is the ancestor's variable when the
    // ancestor binds the name (`owner_binds`), and this declaration would
    // only hide it. Any other stamped read keeps it: a body cloned from a
    // sibling keeps the sibling's stamps (d3's `link` factories share one
    // child, whose `linkSource2` names a slot of the last factory), and a
    // read under a name the owner never binds (I1) has this declaration as
    // its only binding, dead as it may be. Dropping it would turn an
    // `undefined` into a ReferenceError. K4.6 names it.
    // A shared function created here on this function's scope (S3.3): its
    // family stamps "its creation scope" with whichever creator's scope the
    // naming reached, so a read of this function's slot can carry another
    // creator's stamp and name. Its copy here reads this function's names
    // for the same slot indices (lodash `reject`'s negate copy reading
    // `iterateeResult`, filled in both branches of an `if`). By closure
    // created, the names this body stamps on its own scope for those slots.
    fn shared_family_reads(
        &self,
        func_id: u32,
        stmts: &[Statement],
    ) -> HashMap<u32, HashSet<String>> {
        let mut out: HashMap<u32, HashSet<String>> = HashMap::new();
        let Some(ctx) = self.closure_ctx.as_ref() else {
            return out;
        };
        for id in closures_created(stmts) {
            let Some(creators) = ctx.shared_creations.get(&id) else {
                continue;
            };
            // This function's scopes it is created on: its own, or a block
            // it builds (an inlined factory's environment).
            let here: HashSet<u32> = creators
                .get(&func_id)
                .into_iter()
                .flatten()
                .filter_map(|r| ctx.known_scope_id(*r))
                .filter(|o| ctx.scope_function(*o) == func_id)
                .collect();
            if here.is_empty() || out.contains_key(&id) {
                continue;
            }
            let scopes: HashSet<u32> = creators
                .values()
                .flatten()
                .filter_map(|r| ctx.known_scope_id(*r))
                .collect();
            let mut slots: HashSet<u32> = HashSet::new();
            let mut stack = vec![id];
            let mut seen = HashSet::new();
            while let Some(f) = stack.pop() {
                if !seen.insert(f) {
                    continue;
                }
                if let Some(body) = self.all_ir.get(&f) {
                    for (_, slot) in crate::analysis::closure::stamps::var_refs(body) {
                        if let Some(s) = slot.filter(|s| scopes.contains(&s.owner)) {
                            slots.insert(s.slot);
                        }
                    }
                    stack.extend(closures_created(body));
                }
            }
            // A block scope built in a loop is one binding per iteration: its
            // slots stay where the body declares them (a hoisted `let` would
            // be one binding the closures of every iteration share).
            let looped = written_in_loops(stmts);
            let names: HashSet<String> = crate::analysis::closure::stamps::var_refs(stmts)
                .into_iter()
                .filter(|(n, slot)| {
                    slot.is_some_and(|s| {
                        here.contains(&s.owner)
                            && slots.contains(&s.slot)
                            && (s.owner == func_id || !looped.contains(*n))
                    })
                })
                .map(|(n, _)| n.to_string())
                .collect();
            if !names.is_empty() {
                out.insert(id, names);
            }
        }
        out
    }

    fn retain_read_slots(&self, func_id: u32, stmts: &[Statement], names: &mut HashSet<String>) {
        let Some(ctx) = self.closure_ctx.as_ref() else {
            return;
        };
        let shared: Vec<String> = self
            .shared_family_reads(func_id, stmts)
            .into_values()
            .flatten()
            .filter(|n| names.contains(n))
            .collect();
        let ancestors: HashSet<u32> = ctx.ancestors_of(func_id).into_iter().collect();
        retain_read_slots(
            func_id,
            stmts,
            names,
            &self.all_ir,
            &self.child_functions,
            |slot, name| match slot {
                None => true,
                // ESM codegen declares no module slot spelled like a browser
                // global (`location`), whatever `owner_binds` says.
                Some(_) if crate::ir::expr::display::is_builtin_global(name) => true,
                Some(s) => {
                    let owner = ctx.scope_function(s.owner);
                    owner == func_id
                        || !(ancestors.contains(&owner) && self.owner_binds(ctx, s, name))
                }
            },
        );
        names.extend(shared);
    }

    fn built_on_own_scope(&self, block: u32, func_id: u32) -> bool {
        self.closure_ctx.as_ref().is_some_and(|ctx| {
            ctx.parent_function
                .get(&block)
                .is_none_or(|&p| ctx.scope_function(p) == func_id)
        })
    }

    // The block scopes `func_id` builds.
    fn blocks_built(
        &self,
        func_id: u32,
        scopes: Option<&crate::analysis::closure::stamps::ScopeIndex>,
    ) -> HashSet<u32> {
        let Some(ctx) = self.closure_ctx.as_ref() else {
            return HashSet::new();
        };
        let mut blocks = match scopes {
            Some(ix) => ix.own_scopes(func_id),
            None => crate::analysis::closure::stamps::own_scopes(ctx, func_id),
        };
        blocks.retain(|b| *b != func_id && ctx.is_block_scope(*b));
        blocks
    }

    // For each closure `stmts` create, the slots of `func_id` among `names`,
    // and those of `of_blocks`, that it or a function below it reads, by stamp.
    // The environments of `func_id` it creates `id` on, without the one that
    // creation `env` is on. None where there is one only, or it is not known.
    fn other_scopes_of_creation(&self, id: u32, func_id: u32, env: u32) -> Option<HashSet<u32>> {
        let ctx = self.closure_ctx.as_ref()?;
        let creators = ctx.shared_creations.get(&id)?.get(&func_id)?;
        let mut scopes: HashSet<u32> = creators
            .iter()
            .map(|r| ctx.known_scope_id(*r))
            .collect::<Option<_>>()?;
        let owner = super::shared_bodies::site_owner(ctx, id, func_id, Some(env))?;
        (scopes.len() > 1 && scopes.remove(&owner)).then_some(scopes)
    }

    fn own_slots_read_below(
        &self,
        func_id: u32,
        stmts: &[Statement],
        names: &HashSet<String>,
        of_blocks: &HashMap<String, crate::ir::SlotRef>,
    ) -> transforms::SlotReads {
        let mut out = transforms::SlotReads::default();
        if names.is_empty() && of_blocks.is_empty() {
            return out;
        }
        let creations = creations_in(stmts, true);
        if creations.is_empty() {
            return out;
        }
        let mut created: Vec<u32> = creations.iter().map(|(id, _)| *id).collect();
        created.sort_unstable();
        created.dedup();
        // Once for the body, not once per closure it creates.
        let shared = self.shared_family_reads(func_id, stmts);
        for id in created {
            let mut read = HashSet::new();
            let mut stack = vec![id];
            let mut seen = HashSet::new();
            while let Some(f) = stack.pop() {
                if !seen.insert(f) {
                    continue;
                }
                if let Some(body) = self.all_ir.get(&f) {
                    for (name, slot) in crate::analysis::closure::stamps::var_refs(body) {
                        let ours = slot.is_some_and(|s| {
                            if s.owner == func_id {
                                names.contains(name)
                            } else {
                                of_blocks.get(name) == Some(&s)
                            }
                        });
                        if ours {
                            read.insert(name.to_string());
                        }
                    }
                    // The closures the body creates, as its IR has them.
                    // `child_functions` goes by scope: a function with no
                    // environment of its own creates its closures on its
                    // parent's, so they are filed under the parent and never
                    // reached from it (ReadableStream.from's `a`, whose arrow
                    // reads `func_id`'s slot).
                    stack.extend(closures_created(body));
                }
                if let Some(children) = self.child_functions.get(&f) {
                    stack.extend(children.iter().copied());
                }
            }
            if let Some(names_here) = shared.get(&id) {
                let known = |n: &&String| names.contains(*n) || of_blocks.contains_key(*n);
                read.extend(names_here.iter().filter(known).cloned());
            }
            if read.is_empty() {
                continue;
            }
            // Created on several environments of this function, it reads one of
            // them at each: a call inlined before a loop and again inside it does
            // not make the loop's variables read outside.
            for env in creations.iter().filter(|c| c.0 == id).filter_map(|c| c.1) {
                if let Some(others) = self.other_scopes_of_creation(id, func_id, env) {
                    let owner = |n: &String| of_blocks.get(n).map_or(func_id, |s| s.owner);
                    let mut here = read.clone();
                    here.retain(|n| !others.contains(&owner(n)));
                    out.add_creation(id, env, here);
                }
            }
            out.add(id, read);
        }
        out
    }

    // Names each function's nested functions read or write (see
    // `names_used_by_descendants`).
    pub(crate) fn compute_captured_by_descendants(&self) -> BTreeMap<u32, HashSet<String>> {
        transforms::names_used_by_descendants_in(&self.all_ir, self.closure_ctx.as_ref())
    }

    // Names each function's nested functions use for an enclosing scope's
    // variable (see `outer_names_used_by_descendants`).
    pub(crate) fn compute_outer_used_by_descendants(&self) -> BTreeMap<u32, HashSet<String>> {
        self.outer_used_below(false)
    }

    fn outer_used_below(&self, where_made: bool) -> BTreeMap<u32, HashSet<String>> {
        let empty = BTreeMap::new();
        let parent_of = self
            .closure_ctx
            .as_ref()
            .map(|c| &c.parent_function)
            .unwrap_or(&empty);
        let scope_function = |scope| {
            self.closure_ctx
                .as_ref()
                .map_or(scope, |c| c.scope_function(scope))
        };
        transforms::outer_names_used_by_descendants(
            &self.all_ir,
            parent_of,
            scope_function,
            where_made,
        )
    }

    // Names each function's nested functions read for a variable that may be its
    // own (see `outer_names_read_below`).
    pub(crate) fn compute_outer_read_below(&self) -> BTreeMap<u32, HashSet<String>> {
        let empty = BTreeMap::new();
        let ctx = self.closure_ctx.as_ref();
        transforms::outer_names_read_below(
            &self.all_ir,
            ctx.map(|c| &c.parent_function).unwrap_or(&empty),
            |scope| ctx.map_or(scope, |c| c.scope_function(scope)),
        )
    }

    fn prepare_render_bodies(
        &self,
        file: &BytecodeFile,
    ) -> BTreeMap<u32, (Vec<String>, Vec<Statement>)> {
        // Env-slot names only (not every ancestor local), precomputed once on the
        // context so each function is O(slots), not O(ancestor-body-size).
        let captured = &self.captured_by_descendants;
        // What the declarations look up for every body, once.
        let prep = PrepIndex {
            scopes: self.closure_ctx.as_ref().map(ScopeIndex::new),
            nested: self
                .all_ir
                .par_iter()
                .map(|(&id, body)| (id, transforms::NestedWrites::of(body)))
                .collect(),
            written_slots: crate::analysis::closure::stamps::written_slots(self.all_ir.values()),
            outer_used_below: self.outer_used_below(true),
        };
        let prep = Some(&prep);
        self.all_ir
            .par_iter()
            .filter(|(func_id, _)| !self.registry.function_to_module.contains_key(func_id))
            .map(|(&func_id, stmts)| {
                let mut params = self.render_params(file, func_id, stmts);

                let mut body_stmts = stmts.clone();
                let _here = crate::ir::in_function(func_id);
                // Each prep pass labelled for the identity guard (A3 step 2.0).
                use crate::ir::identity_guard::stage;
                let _run = crate::ir::identity_guard::function_run();
                let mut _mark = prep_timers::Mark::new();
                _mark.step(0);
                stage("W17 params");
                if let Some(param_names) = self.global_analysis.param_names.get(&func_id) {
                    // As the signature prints them: xlsx's `ws["!margins"]` gave a
                    // parameter `!margins`, and the body's was then named apart
                    // from its copy `_margins`, away from the signature.
                    let printed: Vec<Option<String>> = param_names
                        .iter()
                        .zip(params.iter())
                        .map(|(name, p)| name.as_ref().map(|_| p.clone()))
                        .collect();
                    transforms::exports::rename_param_registers_of(
                        &mut body_stmts,
                        &printed,
                        func_id,
                    );
                }
                self.separate_params_from_captures(func_id, &mut params, &mut body_stmts);
                _mark.step(1);
                stage("W17 cleanup");
                body_stmts = transforms::cleanup_noise(body_stmts);
                // Drop dead stores of a reused slot (`nativePerformanceNowResult =
                // __d(...)` repeated for every Metro module): keep the side-effecting
                // call, discard the useless assignment target. Runs here, on the
                // final named form, where these stores are consecutive.
                _mark.step(2);
                stage("W17 dead stores");
                let none = HashSet::new();
                let keep = captured.get(&func_id).unwrap_or(&none);
                body_stmts = transforms::eliminate_dead_stores(body_stmts, keep);
                // Drop dead argument-setup copies and other unread pure temps,
                // never a name a nested function still reads.
                _mark.step(3);
                stage("W17 dead temps");
                let read_below = self.outer_read_below.get(&func_id).unwrap_or(&none);
                body_stmts =
                    transforms::remove_dead_temp_bindings_keeping(body_stmts, keep, read_below);
                _mark.step(4);
                stage("W17 reserved");
                transforms::rename_reserved_words(&mut body_stmts);
                _mark.step(5);
                stage("W17 sanitized");
                transforms::make_sanitized_names_distinct(&mut body_stmts);
                // After the parameter rename, a copy named for the property
                // `kind` lands on the parameter: `kind = kind.kind`. Split it
                // before declarations so the fresh name is declared and the
                // later `kind.voiceState` reads stay on the object.
                _mark.step(6);
                stage("W17 switch");
                body_stmts = transforms::repair_switch_clobbers(body_stmts);
                // A local stored to or from another variable of its spelling
                // is named apart, so the store renders (BINDING_MODEL.md §5
                // step 2).
                _mark.step(7);
                stage("W17 same spelling");
                {
                    let mut outer: HashSet<String> = keep.clone();
                    outer.extend(params.iter().cloned());
                    transforms::split_same_spelled_locals(&mut body_stmts, &outer);
                }
                crate::analysis::closure::stamps::record_identity_mix(&body_stmts);
                _mark.step(8);
                stage("W17 declare");
                self.insert_body_declarations_in(func_id, &mut body_stmts, &params, prep);
                self.declare_class_methods_in(&mut body_stmts, prep);
                _mark.done();

                (func_id, (params, body_stmts))
            })
            .collect()
    }

    // Render pre-prepared function bodies, using `existing_inline` for nested
    // function references. When `only` is `Some`, render just that subset (the
    // parents whose referenced bodies changed in the previous pass); otherwise
    // render every function.
    fn render_prepared_bodies(
        &self,
        file: &BytecodeFile,
        prepared: &BTreeMap<u32, (Vec<String>, Vec<Statement>)>,
        existing_inline: &Arc<BTreeMap<u32, String>>,
        only: Option<&BTreeSet<u32>>,
        imports: &Arc<BTreeMap<u32, String>>,
    ) -> BTreeMap<u32, String> {
        // Each function body renders independently from the shared `existing_inline`
        // map (read only) into its own entry, so a pass over the functions is
        // embarrassingly parallel. On a large bundle this is the dominant cost, so
        // fan it out across cores.
        prepared
            .par_iter()
            .filter(|(func_id, _)| only.is_none_or(|s| s.contains(func_id)))
            .map(|(&func_id, (params, body_stmts))| {
                (
                    func_id,
                    self.render_one_body(
                        file,
                        func_id,
                        params,
                        body_stmts,
                        existing_inline,
                        Some(imports),
                    ),
                )
            })
            .collect()
    }

    // The name a function expression prints with: the bytecode's, when it is an
    // identifier.
    fn printed_function_name(&self, file: &BytecodeFile, func_id: u32) -> Option<String> {
        file.function_headers
            .get(func_id as usize)
            .and_then(|h| file.string_at(h.function_name()))
            .filter(|e| {
                !e.value.is_empty()
                    && crate::util::is_valid_identifier(&e.value)
                    && !crate::constants::is_reserved_word(&e.value)
            })
            .map(|e| e.value.clone())
    }

    // The defaults a function's parameters have in the source.
    fn param_defaults(
        &self,
        file: &BytecodeFile,
        func_id: u32,
        params: &[String],
        body: &[Statement],
        texts: &BTreeMap<u32, String>,
    ) -> Option<super::param_defaults::Defaults> {
        file.function_headers.get(func_id as usize)?;
        let counted = crate::pipeline::user_param_count(file, func_id);
        let none = HashSet::new();
        let held = self.captured_by_descendants.get(&func_id).unwrap_or(&none);
        let text = |f: u32| texts.get(&f).cloned();
        let found = super::param_defaults::take(params, counted, body, held, &text);
        if params.len() > counted {
            log::trace!(
                target: "param_default",
                "F{func_id}: {} of {} past {counted}",
                found.as_ref().map_or(0, |d| d.params.iter().filter(|p| p.1.is_some()).count()),
                params.len() - counted
            );
        }
        found
    }

    // Render a single function body to its final source string, using
    // `existing_inline` for any nested function references.
    fn render_one_body(
        &self,
        file: &BytecodeFile,
        func_id: u32,
        params: &[String],
        body_stmts: &[Statement],
        existing_inline: &Arc<BTreeMap<u32, String>>,
        imports: Option<&Arc<BTreeMap<u32, String>>>,
    ) -> String {
        // A creator's copy of a shared body (S3.3) is that function otherwise.
        let func_id = self
            .variant_origin
            .get(&func_id)
            .copied()
            .unwrap_or(func_id);
        {
            // If this is a Reanimated worklet, emit its original source recovered
            // from the embedded `__initData.code` string instead of decompiling
            // (the compiled form often mis-renders, e.g. as a `class`).
            if let Some(src) = self.worklet_source_for(file, func_id) {
                return src;
            }
            // Render the body with existing inline bodies for nested functions
            let mut inner_codegen = Codegen::new(CodegenOptions::default())
                .with_inline_bodies(Arc::clone(existing_inline))
                .with_unnamed_functions(Arc::clone(&self.unnamed_functions))
                .with_wide_ids(self.wide_ids());
            inner_codegen = self.with_module_esm_in(inner_codegen, func_id, imports);
            let taken = self.param_defaults(file, func_id, params, body_stmts, existing_inline);
            let (params, body_stmts) = match &taken {
                Some(d) => {
                    let printed = d.params.iter().map(|(name, value)| match value {
                        Some(v) => {
                            let v =
                                inner_codegen.generate_statements(&[Statement::Expr(v.clone())]);
                            // An object literal stands in parentheses as a statement.
                            let v = v.trim().trim_end_matches(';');
                            let v = match v.strip_prefix('(').and_then(|v| v.strip_suffix(')')) {
                                Some(bare) if bare.starts_with('{') => bare,
                                _ => v,
                            };
                            format!("{name} = {v}")
                        }
                        None => name.clone(),
                    });
                    (printed.collect::<Vec<_>>(), d.body.as_slice())
                }
                None => (params.to_vec(), body_stmts),
            };
            let body = inner_codegen.generate_statements(body_stmts);
            // Indent body by one level (2 spaces) for proper nesting inside function { }
            let body_trimmed: String = body
                .trim_end()
                .lines()
                .map(|line| {
                    let mut out = String::new();
                    template_lines::indent_line(&mut out, line, "  ");
                    out
                })
                .collect::<Vec<_>>()
                .join("\n");

            // Get function properties (is_arrow, etc.) from closure context and bytecode header
            let is_async = self
                .closure_ctx
                .as_ref()
                .is_some_and(|c| c.is_async(func_id));
            let is_generator = self
                .closure_ctx
                .as_ref()
                .is_some_and(|c| c.is_generator(func_id));
            // Async generators (Babel pattern) should render as async, not function*
            let is_generator = is_generator && !is_async;
            // Arrow heuristic: anonymous, not generator, doesn't use `this`
            // or `arguments` (an arrow has neither of its own).
            let uses_this = stmts_use_this(body_stmts) || stmts_use_arguments(body_stmts);
            // `super` is only legal in a method or in an arrow nested in one:
            // Babel's `_superprop_getX` helpers are arrows in the source, and a
            // `function` declaration reading `super.x` does not parse.
            let uses_super = stmts_use_super(body_stmts);
            let is_arrow = !is_generator && (!uses_this || uses_super);
            let func_name = self.printed_function_name(file, func_id);

            let async_prefix = if is_async { "async " } else { "" };
            let gen_star = if is_generator { "*" } else { "" };
            let params_str = params.join(", ");

            let rendered = if is_arrow && (func_name.is_none() || uses_super) {
                // Arrow function rendering
                if body_stmts.len() == 1 {
                    if let Statement::Return(Some(expr)) = &body_stmts[0] {
                        // Concise arrow: (params) => expr
                        let expr_str =
                            inner_codegen.generate_statements(&[Statement::Expr(expr.clone())]);
                        let expr_trimmed = expr_str.trim().trim_end_matches(';');
                        // Wrap in parens if it starts with { (object literal ambiguity)
                        if expr_trimmed.starts_with('{') {
                            format!("{async_prefix}({params_str}) => ({expr_trimmed})")
                        } else {
                            format!("{async_prefix}({params_str}) => {expr_trimmed}")
                        }
                    } else {
                        // Single non-return statement: block arrow
                        format!("{async_prefix}({params_str}) => {{\n{body_trimmed}\n}}")
                    }
                } else {
                    // Block arrow
                    format!("{async_prefix}({params_str}) => {{\n{body_trimmed}\n}}")
                }
            } else {
                // Regular function rendering
                match &func_name {
                    Some(n) => format!(
                        "{async_prefix}function{gen_star} {n}({params_str}) {{\n{body_trimmed}\n}}"
                    ),
                    None => format!(
                        "{async_prefix}function{gen_star}({params_str}) {{\n{body_trimmed}\n}}"
                    ),
                }
            };

            rendered
        }
    }

    // What the IR calls each stamped slot: every name any body gives it, and the
    // names its owner's own body gives it.
    pub(in crate::pipeline) fn precompute_slot_names(
        &self,
    ) -> BTreeMap<crate::ir::SlotRef, super::SlotNames> {
        let mut out: BTreeMap<crate::ir::SlotRef, super::SlotNames> = BTreeMap::new();
        let Some(ctx) = self.closure_ctx.as_ref() else {
            return out;
        };
        use rayon::prelude::*;
        let refs: Vec<(u32, HashSet<(crate::ir::SlotRef, &str)>)> = self
            .all_ir
            .par_iter()
            .map(|(&func, stmts)| {
                let refs = crate::analysis::closure::stamps::var_refs(stmts)
                    .into_iter()
                    .filter_map(|(name, slot)| Some((slot?, name)))
                    .collect();
                (func, refs)
            })
            .collect();
        for (func, refs) in refs {
            for (slot, name) in refs {
                let names = out.entry(slot).or_default();
                if !names.all.contains(name) {
                    names.all.insert(name.to_string());
                }
                if ctx.scope_function(slot.owner) == func && !names.in_owner.contains(name) {
                    names.in_owner.insert(name.to_string());
                }
            }
        }
        // A block scope's slots are the variables of the function that built
        // it: an HBC 99 module (or any function) keeps them in a block
        // environment, not its own, and `slot_names_of` reads one owner's
        // range. Their names are gathered under the function at the last slot
        // index, which no real slot reaches, so a variable only nested
        // functions touch (rrweb's `wrappedEmit`, written in `record()` and
        // read by its siblings; React's current fiber in the reconciler
        // factory) is declared by the function that owns it.
        let mut by_function: BTreeMap<u32, BTreeSet<String>> = BTreeMap::new();
        for (slot, names) in &out {
            let f = ctx.scope_function(slot.owner);
            if f != slot.owner {
                by_function
                    .entry(f)
                    .or_default()
                    .extend(names.all.iter().cloned());
            }
        }
        for (f, names) in by_function {
            let entry = out
                .entry(crate::ir::SlotRef {
                    owner: f,
                    slot: u32::MAX,
                })
                .or_default();
            for n in names {
                if !entry.all.contains(&n) {
                    entry.all.insert(n);
                }
            }
        }
        out
    }

    pub(in crate::pipeline) fn precompute_created_functions(&self) -> HashSet<u32> {
        use crate::ir::{Expression, Visitor};
        struct Ids(HashSet<u32>);
        impl<'a> Visitor<'a> for Ids {
            fn visit_expression(&mut self, e: &'a Expression) {
                if let Expression::Function { id, .. } = e {
                    self.0.insert(id.0);
                }
                self.walk_expression(e);
            }
            // A class creates its methods; the walker does not visit them.
            fn visit_statement(&mut self, s: &'a Statement) {
                if let Statement::Class { methods, .. } = s {
                    for m in methods {
                        self.visit_expression(&m.value);
                        if let Some(body) = &m.body {
                            for st in body {
                                self.visit_statement(st);
                            }
                        }
                    }
                }
                self.walk_statement(s);
            }
        }
        use rayon::prelude::*;
        let bodies: Vec<&Vec<Statement>> = self.all_ir.values().collect();
        bodies
            .par_iter()
            .fold(
                || Ids(HashSet::new()),
                |mut ids, stmts| {
                    for s in stmts.iter() {
                        ids.visit_statement(s);
                    }
                    ids
                },
            )
            .map(|ids| ids.0)
            .reduce(HashSet::new, |mut a, b| {
                a.extend(b);
                a
            })
    }

    // Top-down: names(fn) = names(parent) ∪ slot names of parent. One pass, O(n).
    pub(in crate::pipeline) fn precompute_ancestor_env_slot_names(
        &self,
    ) -> BTreeMap<u32, HashSet<String>> {
        let Some(ctx) = self.closure_ctx.as_ref() else {
            return BTreeMap::new();
        };

        // Each scope's own slots by the context's names, less a name that went
        // stale (K4.4a): a slot whose stamped references all spell it another
        // way no longer answers to the context's name, and keeping the name kept
        // a child's unrelated local undeclared (lodash's `cloneRegExp`
        // destructuring into `source`). Only drops names; what the IR does call
        // the slot is K4.4b's to add.
        let mut own: BTreeMap<u32, HashSet<String>> = BTreeMap::new();
        for (&fid, info) in &ctx.function_closures {
            let mut names = HashSet::new();
            for &key in info.slots.keys() {
                let name = info.get_slot_name(key);
                let slot = crate::ir::SlotRef {
                    owner: fid,
                    slot: key,
                };
                let stale = crate::analysis::closure::info::is_own_slot(key)
                    && self
                        .slot_names
                        .get(&slot)
                        .is_some_and(|used| !used.all.contains(&name));
                if !stale {
                    names.insert(name);
                }
            }
            own.insert(fid, names);
        }

        let mut memo: BTreeMap<u32, HashSet<String>> = BTreeMap::new();
        let mut visiting = HashSet::new();
        for &id in self.all_ir.keys() {
            fill_ancestor_env_slots(id, &ctx.parent_function, &own, &mut memo, &mut visiting);
        }
        memo
    }
}

// The names stored in loops alone and read by no closure made outside them
// (`read_by`: what each closure `stmts` creates reads). A block with such a slot
// has a fresh environment each time round, and a `let` above the loop would
// share one between its closures. Read by a closure made after the loop
// (lodash's `flow`, its `wrapper`), it is one variable the loop fills, and
// needs that `let`.
fn fresh_each_round(stmts: &[Statement], read_by: &transforms::SlotReads) -> HashSet<String> {
    let mut fresh = transforms::assigned_only_in_loops(stmts);
    if !fresh.is_empty() {
        for read in creations_in(stmts, false)
            .iter()
            .filter_map(|(id, env)| read_by.at(*id, *env))
        {
            fresh.retain(|n| !read.contains(n));
        }
    }
    fresh
}

// The ids of the closures `stmts` create, nested ones included. A class's
// methods are closures too, but the walker does not visit them (moment's
// `hooks.locales()` reads the `keys` slot).
fn closures_created(stmts: &[Statement]) -> Vec<u32> {
    creations_in(stmts, true)
        .into_iter()
        .map(|(id, _)| id)
        .collect()
}

// The same, each with the environment it is created on where the builder knew it;
// without `loops`, only the ones no loop of `stmts` creates.
fn creations_in(stmts: &[Statement], loops: bool) -> Vec<(u32, Option<u32>)> {
    use crate::ir::{Expression, Visitor};
    struct Ids(Vec<(u32, Option<u32>)>, bool);
    impl<'a> Visitor<'a> for Ids {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Function { id, env, .. } = e {
                self.0.push((id.0, *env));
            }
            self.walk_expression(e);
        }
        fn visit_statement(&mut self, s: &'a Statement) {
            if let Statement::Class { methods, .. } = s {
                for m in methods {
                    self.visit_expression(&m.value);
                }
            }
            let is_loop = matches!(
                s,
                Statement::While { .. }
                    | Statement::DoWhile { .. }
                    | Statement::For { .. }
                    | Statement::ForIn { .. }
                    | Statement::ForOf { .. }
            ) && crate::analysis::structure::labels::labelled_block(s).is_none();
            if self.1 || !is_loop {
                self.walk_statement(s);
            }
        }
    }
    let mut ids = Ids(Vec::new(), loops);
    for s in stmts {
        ids.visit_statement(s);
    }
    ids.0
}

// `PipelineContext::retain_read_slots`, over the IR it is given: `children`
// lists each function's nested functions, and `needs_it` says whether a
// reference below, by its stamp and name, needs this function's declaration.
fn retain_read_slots(
    func_id: u32,
    stmts: &[Statement],
    names: &mut HashSet<String>,
    all_ir: &BTreeMap<u32, Vec<Statement>>,
    children: &BTreeMap<u32, Vec<u32>>,
    needs_it: impl Fn(Option<crate::ir::SlotRef>, &str) -> bool,
) {
    use crate::analysis::closure::stamps::var_refs;
    if names.is_empty() {
        return;
    }
    let here: HashSet<&str> = var_refs(stmts).into_iter().map(|(n, _)| n).collect();
    let mut unread: HashSet<String> = names
        .iter()
        .map(|n| crate::util::sanitize_identifier(n))
        .filter(|n| !here.contains(n.as_str()))
        .collect();
    // The functions below: the context's children, and the closures the IR
    // creates, which include bodies cloned after the context was built.
    let mut stack: Vec<u32> = children.get(&func_id).cloned().unwrap_or_default();
    stack.extend(closures_created(stmts));
    let mut seen = HashSet::new();
    while let Some(f) = stack.pop() {
        if unread.is_empty() {
            break;
        }
        if !seen.insert(f) {
            continue;
        }
        if let Some(body) = all_ir.get(&f) {
            for (name, slot) in var_refs(body) {
                if needs_it(slot, name) {
                    unread.remove(name);
                }
            }
            stack.extend(closures_created(body));
        }
        if let Some(c) = children.get(&f) {
            stack.extend(c.iter().copied());
        }
    }
    names.retain(|n| !unread.contains(&crate::util::sanitize_identifier(n)));
}

fn fill_ancestor_env_slots(
    id: u32,
    parent_of: &BTreeMap<u32, u32>,
    own: &BTreeMap<u32, HashSet<String>>,
    memo: &mut BTreeMap<u32, HashSet<String>>,
    visiting: &mut HashSet<u32>,
) {
    if memo.contains_key(&id) {
        return;
    }
    if !visiting.insert(id) {
        memo.insert(id, HashSet::new());
        return;
    }
    if let Some(&parent) = parent_of.get(&id) {
        fill_ancestor_env_slots(parent, parent_of, own, memo, visiting);
        let mut set = memo.get(&parent).cloned().unwrap_or_default();
        if let Some(parent_own) = own.get(&parent) {
            set.extend(parent_own.iter().cloned());
        }
        memo.insert(id, set);
    } else {
        memo.insert(id, HashSet::new());
    }
    visiting.remove(&id);
}

// Collect the ids of every function referenced by id (`Expression::Function { id }`)
// anywhere in `stmts`. These are the direct inline-body dependencies of the owning
// function: it re-renders when one of their rendered bodies changes.
// W17's preparation steps, timed per step and summed over every body (and
// thread), for `--log timing=debug`.
mod prep_timers {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Instant;

    const NAMES: [&str; 9] = [
        "params",
        "cleanup",
        "dead stores",
        "dead temps",
        "reserved",
        "sanitized",
        "switch",
        "same spelling",
        "declare",
    ];
    static NANOS: [AtomicU64; 9] = [const { AtomicU64::new(0) }; 9];

    pub(super) struct Mark {
        on: bool,
        step: Option<usize>,
        at: Instant,
    }

    impl Mark {
        pub(super) fn new() -> Self {
            Mark {
                on: crate::pipeline::timing::enabled(),
                step: None,
                at: Instant::now(),
            }
        }

        pub(super) fn step(&mut self, i: usize) {
            if !self.on {
                return;
            }
            self.done();
            self.step = Some(i);
            self.at = Instant::now();
        }

        pub(super) fn done(&mut self) {
            if let Some(prev) = self.step.take() {
                let ns = self.at.elapsed().as_nanos() as u64;
                NANOS[prev].fetch_add(ns, Ordering::Relaxed);
            }
        }
    }

    pub(super) fn report() {
        if !crate::pipeline::timing::enabled() {
            return;
        }
        for (i, name) in NAMES.iter().enumerate() {
            let ns = NANOS[i].swap(0, Ordering::Relaxed);
            crate::pipeline::timing::record(
                &format!("W17/ prepare {name} (summed over threads)"),
                std::time::Duration::from_nanos(ns),
            );
        }
    }
}

fn count_body_holes(bodies: &BTreeMap<u32, String>) -> usize {
    bodies
        .values()
        .map(|s| s.matches(crate::transforms::BODY_HOLE).count())
        .sum()
}

fn collect_function_refs(stmts: &[crate::ir::Statement], out: &mut Vec<u32>) {
    use crate::ir::{Expression, Visitor};
    struct C<'a>(&'a mut Vec<u32>);
    impl<'a, 'b> Visitor<'b> for C<'a> {
        fn visit_expression(&mut self, e: &'b Expression) {
            if let Expression::Function { id, .. } = e {
                self.0.push(id.0);
            }
            self.walk_expression(e);
        }
        // The visitor leaves method bodies alone, but a class renders its
        // methods' functions and whatever they create inline. Unrecorded, the
        // parent was never re-rendered once those bodies landed, and kept
        // `/* body not rendered */` for an arrow made in a constructor.
        fn visit_statement(&mut self, s: &'b crate::ir::Statement) {
            if let crate::ir::Statement::Class { methods, .. } = s {
                for method in methods {
                    self.visit_expression(&method.value);
                    for st in method.body.iter().flatten() {
                        self.visit_statement(st);
                    }
                }
            }
            self.walk_statement(s);
        }
    }
    let mut c = C(out);
    for s in stmts {
        c.visit_statement(s);
    }
}

// Whether the body reads `arguments`. Function bodies are separate IR, so the
// walk never enters a nested function.
// Whether these statements read `super` (`super.x`, `super[x]`, `super.m()`).
// Nested function bodies are separate functions and decide for themselves.
fn stmts_use_super(stmts: &[crate::ir::Statement]) -> bool {
    use crate::ir::{Expression, Value, Visitor};
    struct S(bool);
    impl<'a> Visitor<'a> for S {
        fn visit_expression(&mut self, e: &'a Expression) {
            if matches!(e, Expression::Value(Value::Super)) {
                self.0 = true;
            }
            self.walk_expression(e);
        }
    }
    let mut s = S(false);
    for st in stmts {
        s.visit_statement(st);
    }
    s.0
}

pub(super) fn stmts_use_arguments(stmts: &[crate::ir::Statement]) -> bool {
    use crate::ir::{Expression, Value, Visitor};
    struct C(bool);
    impl<'a> Visitor<'a> for C {
        fn visit_expression(&mut self, e: &'a Expression) {
            if matches!(e, Expression::Value(Value::Arguments)) {
                self.0 = true;
            }
            self.walk_expression(e);
        }
    }
    let mut c = C(false);
    for s in stmts {
        c.visit_statement(s);
    }
    c.0
}

// Check if any statement in the list references `this` (non-recursing into nested functions).
pub(super) fn stmts_use_this(stmts: &[crate::ir::Statement]) -> bool {
    for stmt in stmts {
        if stmt_uses_this(stmt) {
            return true;
        }
    }
    false
}

fn stmt_uses_this(stmt: &crate::ir::Statement) -> bool {
    use crate::ir::Statement;
    match stmt {
        Statement::Expr(e) | Statement::Return(Some(e)) | Statement::Throw(e) => expr_uses_this(e),
        Statement::Assign { target, value } => target_uses_this(target) || expr_uses_this(value),
        Statement::Let { value, .. } => expr_uses_this(value),
        Statement::If {
            condition,
            then_body,
            else_body,
        } => expr_uses_this(condition) || stmts_use_this(then_body) || stmts_use_this(else_body),
        Statement::While { condition, body } | Statement::DoWhile { body, condition } => {
            expr_uses_this(condition) || stmts_use_this(body)
        }
        Statement::For {
            init,
            condition,
            update,
            body,
        } => {
            init.as_ref().is_some_and(|s| stmt_uses_this(s))
                || condition.as_ref().is_some_and(expr_uses_this)
                || update.as_ref().is_some_and(|s| stmt_uses_this(s))
                || stmts_use_this(body)
        }
        Statement::ForIn { object, body, .. } => expr_uses_this(object) || stmts_use_this(body),
        Statement::ForOf { iterable, body, .. } => expr_uses_this(iterable) || stmts_use_this(body),
        Statement::Block(inner) => stmts_use_this(inner),
        Statement::TryCatch {
            try_body,
            catch_body,
            finally_body,
            ..
        } => stmts_use_this(try_body) || stmts_use_this(catch_body) || stmts_use_this(finally_body),
        Statement::Switch {
            discriminant,
            cases,
            default,
        } => {
            expr_uses_this(discriminant)
                || cases
                    .iter()
                    .any(|(e, body)| expr_uses_this(e) || stmts_use_this(body))
                || default.as_ref().is_some_and(|d| stmts_use_this(d))
        }
        _ => false,
    }
}

fn expr_uses_this(expr: &crate::ir::Expression) -> bool {
    use crate::ir::{Expression, Value};
    match expr {
        // `new.target` has no meaning in an arrow either.
        Expression::Value(Value::This) | Expression::Value(Value::NewTarget) => true,
        Expression::Binary { left, right, .. } => expr_uses_this(left) || expr_uses_this(right),
        Expression::Unary { operand, .. } => expr_uses_this(operand),
        Expression::Call { callee, arguments } | Expression::New { callee, arguments } => {
            expr_uses_this(callee) || arguments.iter().any(expr_uses_this)
        }
        Expression::Member {
            object, property, ..
        } => expr_uses_this(object) || property.computed().is_some_and(expr_uses_this),
        Expression::Conditional {
            condition,
            then_expr,
            else_expr,
        } => expr_uses_this(condition) || expr_uses_this(then_expr) || expr_uses_this(else_expr),
        Expression::Array { elements } => elements.iter().flatten().any(expr_uses_this),
        Expression::Object { properties } => properties
            .iter()
            .any(|p| p.key.computed().is_some_and(expr_uses_this) || expr_uses_this(&p.value)),
        Expression::Assignment { target, value } => {
            let mut hit = false;
            crate::ir::for_each_target_expression(target, &mut |e| hit |= expr_uses_this(e));
            hit || expr_uses_this(value)
        }
        Expression::Spread(inner) | Expression::Await(inner) => expr_uses_this(inner),
        Expression::Yield { value, .. } => expr_uses_this(value),
        Expression::TemplateLiteral { expressions, .. } => expressions.iter().any(expr_uses_this),
        Expression::Function { .. } => false, // Don't recurse into nested functions
        _ => false,
    }
}

fn target_uses_this(target: &crate::ir::AssignTarget) -> bool {
    use crate::ir::AssignTarget;
    match target {
        AssignTarget::Member { object, .. } => expr_uses_this(object),
        AssignTarget::Index { object, key } => expr_uses_this(object) || expr_uses_this(key),
        _ => false,
    }
}

#[cfg(test)]
mod retain_read_slots_tests {
    use super::retain_read_slots;
    use crate::ir::{AssignTarget, Binding, Expression, SlotRef, Statement, Value, Var};
    use std::collections::{BTreeMap, HashSet};

    fn var(name: &str, slot: Option<SlotRef>) -> Expression {
        Expression::Value(Value::Binding(Binding::Variable(Var {
            name: name.into(),
            slot,
            local: None,
        })))
    }

    fn read(name: &str, slot: Option<SlotRef>) -> Statement {
        Statement::Return(Some(var(name, slot)))
    }

    fn write(name: &str, slot: Option<SlotRef>) -> Statement {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(Var {
                name: name.into(),
                slot,
                local: None,
            })),
            value: Expression::constant(crate::ir::Constant::Null),
        }
    }

    fn names(ns: &[&str]) -> HashSet<String> {
        ns.iter().map(|n| n.to_string()).collect()
    }

    // F1 owns slot 0, which its child F2 reads as `value`; F3, nested in F2,
    // reads F0's slot under the name `value2`; nobody reads `stale`.
    #[test]
    fn keeps_only_names_read_as_this_function_slot() {
        let own = |slot| Some(SlotRef { owner: 1, slot });
        let other = Some(SlotRef { owner: 0, slot: 0 });
        let all_ir = BTreeMap::from([
            (2, vec![read("value", own(0))]),
            (3, vec![read("value2", other), write("loose", None)]),
        ]);
        let children = BTreeMap::from([(1, vec![2]), (2, vec![3])]);
        let mut ns = names(&["value", "value2", "stale", "loose", "here"]);
        let needs_it = |slot: Option<SlotRef>, _: &str| slot.is_none_or(|s| s.owner == 1);
        retain_read_slots(
            1,
            &[read("here", None)],
            &mut ns,
            &all_ir,
            &children,
            needs_it,
        );
        assert_eq!(ns, names(&["value", "loose", "here"]));
    }

    // A read stamped with a slot whose owner does not bind the name keeps
    // the declaration: it is the only binding the read has.
    #[test]
    fn an_unbound_foreign_read_keeps_it() {
        let all_ir = BTreeMap::from([(2, vec![read("x", Some(SlotRef { owner: 0, slot: 3 }))])]);
        let children = BTreeMap::from([(1, vec![2])]);
        let mut ns = names(&["x"]);
        retain_read_slots(1, &[], &mut ns, &all_ir, &children, |_, _| true);
        assert_eq!(ns, names(&["x"]));
        retain_read_slots(1, &[], &mut ns, &all_ir, &children, |_, _| false);
        assert!(ns.is_empty());
    }
}

// The parameters whose name a slot of this function holds that is another
// variable, then those a slot of the name is a copy of. Another variable: the
// body writes it before, or without, storing the parameter in it at the top
// level (css-tree's `walk(root, options)`: `let enter = noop; if
// (typeof options === "function") enter = options`, both named `fn`). A slot
// whose first write is the parameter is its copy; one the body never writes was
// filled by a store that is gone, and is left.
// Whose slot it is does not matter: the function's, a block's
// (Discord's `classifyFileName(fileName)`: `str`), or an enclosing one, which
// `separate_params_from_captures` moves the parameter for in any case.
fn params_held_by_slots(
    func_id: u32,
    params: &[String],
    body: &[Statement],
) -> (HashSet<usize>, HashSet<usize>) {
    use crate::ir::{AssignTarget, Binding, Expression, LocalRef, Value, Var, Visitor};
    struct Writes<'a>(Vec<&'a Var>);
    impl<'a> Visitor<'a> for Writes<'a> {
        fn visit_statement(&mut self, s: &'a Statement) {
            if let Statement::Let { name, value, .. } = s {
                if !matches!(
                    value,
                    Expression::Value(Value::Constant(crate::ir::Constant::Undefined))
                ) {
                    self.0.push(name);
                }
            }
            self.walk_statement(s);
        }
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                self.0.push(v);
            }
            self.walk_assign_target(t);
        }
    }
    // Reads of the parameters by identity against writes of the slots and locals
    // of their name, in statement order, a stored value before its target.
    struct Uses<'p> {
        func_id: u32,
        params: &'p [String],
        filled: HashSet<usize>,
        overwritten: HashSet<usize>,
        late: HashSet<usize>,
    }
    impl Uses<'_> {
        fn write(&mut self, v: &Var) {
            if v.slot.is_none() && v.local.is_none_or(|l| l.is_param()) {
                return;
            }
            if let Some(i) = self.params.iter().position(|p| *p == v.name) {
                // The slot's first write is the fill.
                if v.slot.is_none() || !self.filled.insert(i) {
                    self.overwritten.insert(i);
                }
            }
        }
    }
    impl<'a> Visitor<'a> for Uses<'_> {
        fn visit_statement(&mut self, s: &'a Statement) {
            match s {
                Statement::Let { name, value, .. } => {
                    self.visit_expression(value);
                    if !matches!(
                        value,
                        Expression::Value(Value::Constant(crate::ir::Constant::Undefined))
                    ) {
                        self.write(name);
                    }
                }
                Statement::Assign {
                    target: AssignTarget::Binding(Binding::Variable(v)),
                    value,
                } => {
                    self.visit_expression(value);
                    self.write(v);
                }
                _ => self.walk_statement(s),
            }
        }
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                if let (None, Some(l)) = (v.slot, v.local) {
                    if let Some(i) = l.param_index().filter(|_| l.function == self.func_id) {
                        if self.overwritten.contains(&(i as usize)) {
                            self.late.insert(i as usize);
                        }
                    }
                }
            }
            self.walk_expression(e);
        }
    }
    let mut held = HashSet::new();
    let mut copied = HashSet::new();
    let mut seen = HashSet::new();
    for s in body {
        let (target, value) = match s {
            Statement::Let { name, value, .. } => (Some(name), Some(value)),
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(v)),
                value,
            } => (Some(v), Some(value)),
            _ => (None, None),
        };
        let mut w = Writes(Vec::new());
        w.visit_statement(s);
        for v in w.0 {
            let Some(slot) = v.slot else {
                continue;
            };
            let Some(i) = params.iter().position(|p| *p == v.name) else {
                continue;
            };
            if !seen.insert((slot, i)) {
                continue;
            }
            let fill = target.is_some_and(|t| t.slot == Some(slot))
                && matches!(value, Some(Expression::Value(Value::Binding(Binding::Variable(from))))
                    if from.slot.is_none() && from.local == Some(LocalRef::param(func_id, i as u32)));
            if fill {
                copied.insert(i);
            } else {
                held.insert(i);
            }
        }
    }
    // The name given another value while the parameter is still to be read
    // (`name = name?.toLowerCase() ?? ""`, `name` captured: a register of the
    // name is set to undefined, then the parameter tested) is another variable
    // from there on, copy or not.
    let mut order = Uses {
        func_id,
        params,
        overwritten: HashSet::new(),
        late: HashSet::new(),
        filled: HashSet::new(),
    };
    for s in body {
        order.visit_statement(s);
    }
    held.extend(order.late.iter().copied().filter(|i| copied.contains(i)));
    copied.retain(|i| !held.contains(i));
    (held, copied)
}

// The parameters whose name another local of `body` holds, unless the local is
// stored straight from the parameter, which makes it its copy. W11f asks the
// same before the transforms name the last locals; here every name is final and
// each parameter read carries its identity. Slots of the function are `params_held_by_slots`.
fn params_held_by_locals(func_id: u32, params: &[String], body: &[Statement]) -> HashSet<usize> {
    use crate::ir::{AssignTarget, Binding, Expression, Identity, LocalRef, Value, Var, Visitor};
    struct Held<'p> {
        func_id: u32,
        index: HashMap<&'p str, usize>,
        others: HashSet<(usize, LocalRef)>,
        copies: HashSet<(usize, LocalRef)>,
    }
    impl Held<'_> {
        fn see(&mut self, v: &Var) {
            let Some(&i) = self.index.get(v.name.as_str()) else {
                return;
            };
            if let Some(Identity::Local(l)) = v.identity() {
                if l.param_index().is_none() {
                    self.others.insert((i, l));
                }
            }
        }
        fn store(&mut self, target: &Var, value: &Expression) {
            let Expression::Value(Value::Binding(Binding::Variable(from))) = value else {
                return;
            };
            let Some(&i) = self.index.get(target.name.as_str()) else {
                return;
            };
            if from.identity() == Some(Identity::Local(LocalRef::param(self.func_id, i as u32))) {
                self.copies.extend(target.local.map(|l| (i, l)));
            }
        }
    }
    impl<'a> Visitor<'a> for Held<'_> {
        fn visit_statement(&mut self, s: &'a Statement) {
            match s {
                Statement::Let { name, value, .. } => {
                    self.see(name);
                    self.store(name, value);
                }
                Statement::Assign {
                    target: AssignTarget::Binding(Binding::Variable(v)),
                    value,
                } => self.store(v, value),
                _ => {}
            }
            self.walk_statement(s);
        }
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                self.see(v);
            }
            self.walk_expression(e);
        }
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                self.see(v);
            }
            self.walk_assign_target(t);
        }
    }
    let mut held = Held {
        func_id,
        index: params
            .iter()
            .enumerate()
            .map(|(i, p)| (p.as_str(), i))
            .collect(),
        others: HashSet::new(),
        copies: HashSet::new(),
    };
    for s in body {
        held.visit_statement(s);
    }
    held.others
        .difference(&held.copies)
        .map(|&(i, _)| i)
        .collect()
}

#[cfg(test)]
mod params_held_by_slots_tests {
    use super::params_held_by_slots;
    use crate::ir::{
        AssignTarget, Binding, Constant, Expression, LocalRef, SlotRef, Statement, Value, Var,
    };
    use std::collections::HashSet;

    const F: u32 = 7;
    const BLOCK: u32 = 4_000_000_000;

    fn param(name: &str) -> Expression {
        let mut v = Var::from(name);
        v.local = Some(LocalRef::param(F, 1));
        Expression::Value(Value::Binding(Binding::Variable(v)))
    }

    fn store(name: &str, value: Expression) -> Statement {
        store_in(F, name, value)
    }

    fn store_in(owner: u32, name: &str, value: Expression) -> Statement {
        let mut v = Var::from(name);
        v.slot = Some(SlotRef { owner, slot: 2 });
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(v)),
            value,
        }
    }

    fn held(body: &[Statement]) -> HashSet<usize> {
        params_held_by_slots(F, &["root".to_string(), "fn".to_string()], body).0
    }

    fn other() -> Expression {
        Expression::Value(Value::Constant(Constant::Null))
    }

    #[test]
    fn a_slot_written_before_the_parameter_reaches_it_is_another_variable() {
        // `enter = noop; if (…) enter = options`
        let fill = Statement::If {
            condition: other(),
            then_body: vec![store("fn", param("fn"))],
            else_body: vec![],
        };
        assert_eq!(held(&[store("fn", other()), fill]), HashSet::from([1]));
        // `ref = useRef(null)`, never the parameter.
        assert_eq!(held(&[store("fn", other())]), HashSet::from([1]));
    }

    #[test]
    fn a_parameter_read_after_its_copy_is_overwritten_is_another_variable() {
        // `name = name?.toLowerCase() ?? ""`, `name` captured.
        let test = Statement::If {
            condition: param("fn"),
            then_body: vec![],
            else_body: vec![],
        };
        let fill = store("fn", param("fn"));
        let body = [fill.clone(), store("fn", other()), test.clone()];
        assert_eq!(held(&body), HashSet::from([1]));
        assert!(held(&[fill.clone(), test.clone(), store("fn", other())]).is_empty());
        // The value goes through a register of the name first.
        let mut reg = Var::from("fn");
        reg.local = Some(LocalRef {
            function: F,
            reg: 10004,
        });
        let through = Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(reg)),
            value: other(),
        };
        assert_eq!(held(&[fill, through, test]), HashSet::from([1]));
    }

    #[test]
    fn a_slot_of_a_block_counts() {
        assert_eq!(held(&[store_in(BLOCK, "fn", other())]), HashSet::from([1]));
        assert!(held(&[store_in(BLOCK, "fn", param("fn"))]).is_empty());
    }

    #[test]
    fn a_slot_filled_from_the_parameter_first_is_its_copy() {
        let body = [store("fn", param("fn")), store("fn", other())];
        assert!(held(&body).is_empty());
        let names = ["root".to_string(), "fn".to_string()];
        let copied = params_held_by_slots(F, &names, &body).1;
        assert_eq!(copied, HashSet::from([1]));
        assert!(held(&[]).is_empty());
    }
}

#[cfg(test)]
mod nested_capture_split_tests {
    use super::split_local_from_nested_capture;
    use crate::ir::{AssignTarget, Binding, Constant, Expression, LocalRef, Statement, Var};
    use std::collections::HashSet;

    fn assign(v: Var) -> Statement {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(v)),
            value: Expression::constant(Constant::Integer(1)),
        }
    }

    fn target(s: &Statement) -> &Var {
        match s {
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(v)),
                ..
            } => v,
            other => panic!("{other:?}"),
        }
    }

    // A nested function captures `x`; this body's own `x` (a register) takes
    // a fresh name, so declaring it cannot hide the capture (A3 step 2c).
    #[test]
    fn a_local_spelled_like_a_nested_capture_takes_a_fresh_name() {
        let own = || {
            Var::with_local(
                "x",
                LocalRef {
                    function: 5,
                    reg: 2,
                },
            )
        };
        let mut body = vec![assign(own()), assign(own())];
        let outer = HashSet::from(["x".to_string()]);
        assert_eq!(split_local_from_nested_capture(&mut body, &outer, &[]), 1);
        assert_ne!(target(&body[0]).name, "x");
        assert_eq!(target(&body[0]).name, target(&body[1]).name);

        // Not when a reference has no identity, nor for a parameter under its printed name.
        let mut mixed = vec![assign(own()), assign("x".into())];
        assert_eq!(split_local_from_nested_capture(&mut mixed, &outer, &[]), 0);
        let mut param = vec![assign(Var::with_local("x", LocalRef::param(5, 0)))];
        assert_eq!(
            split_local_from_nested_capture(&mut param, &outer, &["x".to_string()]),
            0
        );
        // Printed `arg0`: `x` is the body's own name for it.
        assert_eq!(
            split_local_from_nested_capture(&mut param, &outer, &["arg0".to_string()]),
            1
        );
        // Nor for a name only read here.
        let mut read = vec![Statement::Expr(Expression::Value(
            crate::ir::Value::Binding(Binding::Variable(own())),
        ))];
        assert_eq!(split_local_from_nested_capture(&mut read, &outer, &[]), 0);
        let mut named = vec![assign(own())];
        assert_eq!(
            split_local_from_nested_capture(&mut named, &outer, &["x".to_string()]),
            0
        );
    }
}

// Every variable assigned or declared inside a loop of `stmts` (not in the
// functions it creates).
fn written_in_loops(stmts: &[Statement]) -> HashSet<String> {
    use crate::ir::{AssignTarget, Binding, Visitor};
    struct W {
        depth: usize,
        out: HashSet<String>,
    }
    impl<'a> Visitor<'a> for W {
        fn visit_statement(&mut self, s: &'a Statement) {
            let looped = matches!(
                s,
                Statement::While { .. }
                    | Statement::DoWhile { .. }
                    | Statement::For { .. }
                    | Statement::ForOf { .. }
                    | Statement::ForIn { .. }
            );
            if self.depth > 0 {
                if let Statement::Let { name, .. } = s {
                    self.out.insert(name.name.clone());
                }
            }
            self.depth += usize::from(looped);
            self.walk_statement(s);
            self.depth -= usize::from(looped);
        }
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if self.depth > 0 {
                if let AssignTarget::Binding(Binding::Variable(v)) = t {
                    self.out.insert(v.name.clone());
                }
            }
            self.walk_assign_target(t);
        }
    }
    let mut w = W {
        depth: 0,
        out: HashSet::new(),
    };
    for s in stmts {
        w.visit_statement(s);
    }
    w.out
}

#[cfg(test)]
mod loop_slot_tests {
    use super::fresh_each_round;
    use crate::ir::{
        AssignTarget, Binding, Constant, Expression, FunctionId, Statement, Value, Var,
    };
    use std::collections::HashSet;

    fn store(name: &str, value: Expression) -> Statement {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(Var::from(name))),
            value,
        }
    }

    fn closure(id: u32) -> Expression {
        Expression::Function {
            id: FunctionId(id),
            name: None,
            is_arrow: true,
            is_async: false,
            is_generator: false,
            env: None,
        }
    }

    fn a_loop(body: Vec<Statement>) -> Statement {
        Statement::While {
            condition: Expression::Value(Value::Constant(Constant::Bool(true))),
            body,
        }
    }

    // `while (…) { slot = 1; f = () => slot }` has a slot per round; with
    // `return () => slot` after the loop, all rounds fill one variable.
    #[test]
    fn a_loop_slot_is_shared_only_when_read_after_the_loop() {
        let one = || Expression::Value(Value::Constant(Constant::Integer(1)));
        let read_by =
            crate::transforms::SlotReads::from([(7, HashSet::from(["slot".to_string()]))]);
        let inside = [a_loop(vec![store("slot", one()), store("f", closure(7))])];
        assert!(fresh_each_round(&inside, &read_by).contains("slot"));
        let after = [
            a_loop(vec![store("slot", one())]),
            Statement::Return(Some(closure(7))),
        ];
        assert!(!fresh_each_round(&after, &read_by).contains("slot"));
    }
}
