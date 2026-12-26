// Closure re-analysis + IR resolve for all functions.
use super::PipelineContext;
use crate::analysis::ClosureContext;
use crate::ir::Statement;
use std::collections::{BTreeMap, HashSet};

// The names a body gives variables that are not slots.
fn local_names(body: &[Statement]) -> HashSet<String> {
    use crate::ir::{AssignTarget, Binding, Expression, Value, Var, Visitor};
    struct Names(HashSet<String>);
    impl Names {
        fn add(&mut self, v: &Var) {
            if v.slot.is_none() && !self.0.contains(&v.name) {
                self.0.insert(v.name.clone());
            }
        }
    }
    impl Visitor<'_> for Names {
        fn visit_statement(&mut self, s: &Statement) {
            if let Statement::Let { name, .. } | Statement::Class { name, .. } = s {
                self.add(name);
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
    let mut names = Names(HashSet::new());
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
        closure_ctx.module_factories = registry.function_to_module.keys().copied().collect();
        closure_ctx.module_locals = closure_ctx
            .module_factories
            .iter()
            .filter_map(|f| Some((*f, local_names(all_ir.get(f)?))))
            .collect();
        closure_ctx.allocate_slot_names();

        let mut keys: Vec<_> = all_ir.keys().copied().collect();
        keys.sort();
        let scopes = crate::analysis::closure::stamps::ScopeIndex::new(closure_ctx);
        let mut split = 0;
        for i in keys {
            let closure_info = closure_ctx.get_closure_info_for(i);
            let Some(stmts) = all_ir.get_mut(&i) else {
                continue;
            };
            let needs = !closure_info.slots.is_empty() || Self::body_has_closure_var(stmts);
            if needs {
                let old = std::mem::take(stmts);
                let (resolved, baked, owners) =
                    crate::analysis::closure::resolve_closures_with_owners(
                        old,
                        &closure_info,
                        Some((&*closure_ctx, i)),
                    );
                *stmts = resolved;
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
                // Not in a module's body: its imports are recognised by a
                // temporary and a slot of one name.
                if !registry.function_to_module.contains_key(&i) {
                    split += crate::analysis::closure::apart::split_temporaries(
                        i,
                        stmts,
                        &scopes,
                        || {
                            closure_ctx
                                .ancestors_of(i)
                                .into_iter()
                                .filter_map(|s| closure_ctx.function_closures.get(&s))
                                .flat_map(|info| {
                                    info.slots.keys().map(|&slot| info.get_slot_name(slot))
                                })
                                .collect()
                        },
                    );
                }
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
