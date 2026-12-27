// Closure re-analysis + IR resolve for all functions.
use super::PipelineContext;
use crate::analysis::ClosureContext;
use crate::ir::Statement;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

// The globals a body reads that print bare (`globalThis.Promise`).
fn globals_read(body: &[Statement]) -> HashSet<String> {
    use crate::ir::{Expression, PropertyKey, Visitor};
    struct Globals(HashSet<String>);
    impl Visitor<'_> for Globals {
        fn visit_expression(&mut self, e: &Expression) {
            if let Expression::Member {
                object,
                property: PropertyKey::Ident(p),
                ..
            } = e
            {
                if crate::analysis::closure::bindings::is_global_object(object)
                    && crate::ir::expr::display::is_builtin_global(p)
                    && !self.0.contains(p)
                {
                    self.0.insert(p.clone());
                }
            }
            self.walk_expression(e);
        }
    }
    let mut globals = Globals(HashSet::new());
    for s in body {
        globals.visit_statement(s);
    }
    globals.0
}

// The names a module body gives variables that are not slots, each with the
// module's slots it is stored into as it is (`closure_3 = obj2`).
fn local_names(factory: u32, body: &[Statement]) -> HashMap<String, BTreeSet<u32>> {
    use crate::ir::{AssignTarget, Binding, Expression, Value, Var, Visitor};
    struct Names(HashMap<String, BTreeSet<u32>>, u32);
    impl Names {
        fn add(&mut self, v: &Var) {
            if v.slot.is_none() && !self.0.contains_key(&v.name) {
                self.0.insert(v.name.clone(), BTreeSet::new());
            }
        }
    }
    impl Visitor<'_> for Names {
        fn visit_statement(&mut self, s: &Statement) {
            if let Statement::Let { name, .. } | Statement::Class { name, .. } = s {
                self.add(name);
            }
            if let Statement::Assign {
                target,
                value: Expression::Value(Value::Binding(Binding::Variable(v))),
            } = s
            {
                let to = match target {
                    AssignTarget::Binding(Binding::Variable(t)) => match t.slot {
                        Some(s) => (s.owner == self.1).then_some(s.slot),
                        None => crate::ir::placeholder::parse(t)
                            .filter(|p| p.variant.is_none() && p.level == 0)
                            .map(|p| p.slot),
                    },
                    AssignTarget::Binding(Binding::ClosureVar { slot, level: 0, .. }) => {
                        Some(*slot)
                    }
                    _ => None,
                };
                if let (Some(slot), None) = (to, v.slot) {
                    self.0.entry(v.name.clone()).or_default().insert(slot);
                }
            }
            self.walk_statement(s);
        }
        fn visit_expression(&mut self, e: &Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                self.add(v);
            }
            self.walk_expression(e);
        }
        fn visit_assign_target(&mut self, t: &AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                self.add(v);
            }
            self.walk_assign_target(t);
        }
    }
    let mut names = Names(HashMap::new(), factory);
    for s in body {
        names.visit_statement(s);
    }
    names.0
}

impl PipelineContext {
    /// Resolve `ClosureVar` nodes using the closure context slot maps.
    ///
    /// `reanalyze`: when true, rebuild slot maps + parent edges from the current
    /// IR (must still contain `Binding::ClosureVar` targets / raw env stores).
    /// Use this on the **first** resolve pass only. A second pass after variables are
    /// already renamed must set `reanalyze: false` — re-scanning then would drop
    /// env-slot stores (they became plain `Variable` names) and wipe parent maps.
    pub(super) fn resolve_all_closures(
        all_ir: &mut BTreeMap<u32, Vec<Statement>>,
        closure_ctx: &mut ClosureContext,
        registry: &crate::analysis::metro::MetroRegistry,
        reanalyze: bool,
        prepare: impl FnOnce(&mut ClosureContext),
    ) {
        if reanalyze {
            closure_ctx.reanalyze_all(all_ir);
        }
        prepare(closure_ctx);
        if reanalyze {
            // Metro/IPA may have renamed factory slots after reanalyze.
            closure_ctx.enrich_function_slot_names();
        }
        // Names are final for this pass now: decide them so no function sees
        // two variables under one name.
        use rayon::prelude::*;
        closure_ctx.module_factories = registry.function_to_module.keys().copied().collect();
        closure_ctx.module_locals = closure_ctx
            .module_factories
            .par_iter()
            .filter_map(|f| Some((*f, local_names(*f, all_ir.get(f)?))))
            .collect();
        closure_ctx.globals_read = all_ir
            .par_iter()
            .map(|(f, body)| (*f, globals_read(body)))
            .filter(|(_, names)| !names.is_empty())
            .collect();
        closure_ctx.allocate_slot_names();

        // Each body is resolved against the context as it is now; what the
        // bakes record is added to it after.
        let ctx = &*closure_ctx;
        let scopes = crate::analysis::closure::stamps::ScopeIndex::new(ctx);
        let resolved: Vec<_> = all_ir
            .par_iter_mut()
            .filter_map(|(&i, stmts)| {
                let closure_info = ctx.get_closure_info_for(i);
                if closure_info.slots.is_empty() && !Self::body_has_closure_var(stmts) {
                    return None;
                }
                let old = std::mem::take(stmts);
                let (resolved, baked, owners) =
                    crate::analysis::closure::resolve_closures_with_owners(
                        old,
                        &closure_info,
                        Some((ctx, i)),
                    );
                *stmts = resolved;
                let mut split = 0;
                // Not in a module's body: its imports are recognised by a
                // temporary and a slot of one name.
                if !registry.function_to_module.contains_key(&i) {
                    let names_of = |owners: Vec<u32>| -> HashSet<String> {
                        (owners.into_iter())
                            .filter_map(|s| ctx.function_closures.get(&s))
                            .flat_map(|info| {
                                info.slots.keys().map(|&slot| info.get_slot_name(slot))
                            })
                            .collect()
                    };
                    split = crate::analysis::closure::apart::split_temporaries(
                        i,
                        stmts,
                        &scopes,
                        names_of(vec![i]),
                        || names_of(ctx.ancestors_of(i)),
                    );
                }
                Some((i, baked, owners, split))
            })
            .collect();
        let mut split = 0;
        for (i, baked, owners, n) in resolved {
            split += n;
            if !baked.is_empty() {
                closure_ctx
                    .baked_captures
                    .entry(i)
                    .or_default()
                    .extend(baked);
            }
            if !owners.is_empty() {
                closure_ctx
                    .baked_owners
                    .entry(i)
                    .or_default()
                    .extend(owners);
            }
        }
        log::debug!("[pipeline] temporaries split from own slots: {split}");
    }

    pub(super) fn body_has_closure_var(stmts: &[Statement]) -> bool {
        use crate::ir::{AssignTarget, Binding, Visitor};
        struct HasClosure(bool);
        impl Visitor<'_> for HasClosure {
            fn visit_expression(&mut self, e: &crate::ir::Expression) {
                if matches!(
                    e,
                    crate::ir::Expression::Value(crate::ir::Value::Binding(
                        Binding::ClosureVar { .. }
                    ))
                ) {
                    self.0 = true;
                    return;
                }
                if !self.0 {
                    self.walk_expression(e);
                }
            }
            fn visit_assign_target(&mut self, t: &AssignTarget) {
                if matches!(t, AssignTarget::Binding(Binding::ClosureVar { .. })) {
                    self.0 = true;
                    return;
                }
                if !self.0 {
                    self.walk_assign_target(t);
                }
            }
        }
        let mut v = HasClosure(false);
        for s in stmts {
            v.visit_statement(s);
            if v.0 {
                return true;
            }
        }
        false
    }
}
