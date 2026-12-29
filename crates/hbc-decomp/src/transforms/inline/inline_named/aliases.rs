// Aliases of variables nothing changes: `tmp = require` goes, and its reads name `require`.

use super::super::cleanup::cleanup_noise;
use super::super::counting::count_var_defs_uses;
use super::names::is_inlinable_name;
use crate::ir::{AssignTarget, Binding, Expression, Statement, Value};
use std::collections::BTreeMap;

const MAX_ALIAS_PASSES: usize = 8;

// Eliminate pure aliases of immutable bindings.
//
// A statement `X = V` where X has a generic inlinable name, is assigned exactly
// once in the function, and V is a variable that is never assigned anywhere in the
// function, is a pure alias of an immutable binding (a parameter, an import, a
// module capture). Replace X by V everywhere, INCLUDING loop bodies, which is safe
// because V never changes, and drop the alias definition. Applied to a fixed point
// so chains (`a = b; b = require`) collapse. This removes the `tmp = require`,
// `obj = x` aliases that the use-count inliner leaves inside loops.
pub fn eliminate_immutable_aliases(mut stmts: Vec<Statement>) -> Vec<Statement> {
    for _ in 0..MAX_ALIAS_PASSES {
        let mut def_count: BTreeMap<String, usize> = BTreeMap::new();
        let mut use_count: BTreeMap<String, usize> = BTreeMap::new();
        count_var_defs_uses(&stmts, &mut def_count, &mut use_count);

        let mut sources: BTreeMap<String, crate::ir::Var> = BTreeMap::new();
        collect_immutable_aliases(&stmts, &def_count, &mut sources);
        if sources.is_empty() {
            break;
        }
        resolve_transitive_sources(&mut sources);
        // Substitute X -> V (values and targets); the alias definition then becomes
        // `V = V` and is removed by the self-assignment cleanup. Each reference
        // takes V's variable whole, its identity with it (IDENTITY_PLAN.md A3
        // step 3a): renamed through `name`, a read spelled V kept X's register
        // and passed for a local of the body under V's spelling.
        replace_alias_vars(&mut stmts, &sources);
        let renames: BTreeMap<String, String> = sources
            .iter()
            .map(|(x, v)| (x.clone(), v.name.clone()))
            .collect();
        crate::analysis::naming::rename_variables_in_stmts(&mut stmts, &renames);
        stmts = cleanup_noise(stmts);
    }
    stmts
}

fn collect_immutable_aliases(
    stmts: &[Statement],
    def_count: &BTreeMap<String, usize>,
    out: &mut BTreeMap<String, crate::ir::Var>,
) {
    use crate::ir::Visitor;
    struct C<'a> {
        def_count: &'a BTreeMap<String, usize>,
        out: &'a mut BTreeMap<String, crate::ir::Var>,
    }
    impl<'b> Visitor<'b> for C<'_> {
        fn visit_statement(&mut self, s: &'b Statement) {
            let alias = match s {
                Statement::Let { name, value, .. } => Some((name, value)),
                Statement::Assign {
                    target: AssignTarget::Binding(Binding::Variable(name)),
                    value,
                } => Some((name, value)),
                _ => None,
            };
            if let Some((name, Expression::Value(Value::Binding(Binding::Variable(v))))) = alias {
                if v != name
                    && is_inlinable_name(name)
                    && self.def_count.get(name.as_str()).copied() == Some(1)
                    && self.def_count.get(v.as_str()).copied().unwrap_or(0) == 0
                    && !self.out.contains_key(name.as_str())
                {
                    self.out.insert(name.name.clone(), v.clone());
                }
            }
            self.walk_statement(s);
        }
    }
    let mut c = C { def_count, out };
    for s in stmts {
        c.visit_statement(s);
    }
}

// Collapse alias chains so `X -> Y` becomes `X -> Z` when `Y -> Z` also holds.
fn resolve_transitive_sources(sources: &mut BTreeMap<String, crate::ir::Var>) {
    let snapshot = sources.clone();
    for target in sources.values_mut() {
        let mut cur = target.clone();
        let mut hops = 0;
        while let Some(next) = snapshot.get(cur.name.as_str()) {
            if next.name == cur.name || hops > 32 {
                break;
            }
            cur = next.clone();
            hops += 1;
        }
        *target = cur;
    }
}

// Every variable reference spelled like an alias becomes its source's variable.
fn replace_alias_vars(stmts: &mut [Statement], sources: &BTreeMap<String, crate::ir::Var>) {
    use crate::ir::MutVisitor;
    struct R<'a>(&'a BTreeMap<String, crate::ir::Var>);
    impl R<'_> {
        fn var(&self, v: &mut crate::ir::Var) {
            if let Some(src) = self.0.get(v.name.as_str()) {
                *v = src.clone();
            }
        }
    }
    impl MutVisitor for R<'_> {
        fn visit_statement(&mut self, s: &mut Statement) {
            if let Statement::Let { name, .. } = s {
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
    let mut r = R(sources);
    for s in stmts.iter_mut() {
        r.visit_statement(s);
    }
}
