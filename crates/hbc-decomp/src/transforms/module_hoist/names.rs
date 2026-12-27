// Binding-name allocation and occupancy for hoisted module locals.

use std::collections::{HashMap, HashSet};

use crate::ir::{AssignTarget, Binding, Expression, Statement};

use super::detect::loader_call;
use super::kinds::{HoistKey, LoaderKind, RESERVED_BINDINGS};

pub(super) fn is_reserved_binding(name: &str) -> bool {
    RESERVED_BINDINGS.contains(&name) || crate::constants::is_reserved_word(name)
}

pub(super) fn allocate_binding_name(
    preferred: Option<String>,
    id: u32,
    kind: LoaderKind,
    used: &mut HashSet<String>,
) -> String {
    if let Some(base) = preferred {
        if !used.contains(&base) && !is_reserved_binding(&base) {
            used.insert(base.clone());
            return base;
        }
        let mut i = 2u32;
        loop {
            let candidate = format!("{base}{i}");
            if !used.contains(&candidate) && !is_reserved_binding(&candidate) {
                used.insert(candidate.clone());
                return candidate;
            }
            i += 1;
            if i > 10_000 {
                break;
            }
        }
    }
    let prefix = match kind {
        LoaderKind::Require => "_mod",
        LoaderKind::ImportDefault => "_modDef",
        LoaderKind::ImportAll => "_modAll",
    };
    let mut n = format!("{prefix}{id}");
    while used.contains(&n) {
        n.push('_');
    }
    used.insert(n.clone());
    n
}

pub(super) fn binding_name_value(stmt: &Statement) -> Option<(&str, &Expression)> {
    match stmt {
        Statement::Let { name, value, .. } => Some((name.as_str(), value)),
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(name)),
            value,
        } => Some((name.as_str(), value)),
        _ => None,
    }
}

// True when `stmt` is the reused module binding whose name we adopted.
pub(super) fn is_reused_binding(
    stmt: &Statement,
    existing: &HashMap<HoistKey, String>,
    aliases: &HashMap<String, LoaderKind>,
    deps: &[u32],
) -> bool {
    if let Some((name, value)) = binding_name_value(stmt) {
        if let Some((id, kind, _)) = loader_call(value, aliases, deps) {
            return existing.get(&(id, kind)).map(String::as_str) == Some(name);
        }
    }
    false
}

// Collect names bound by let/const/assign in a body (including nested blocks),
// and the names of function expressions and classes the body holds: the ESM
// renderer turns `module.exports = function Type` into `export default
// function Type`, a module-level binding, so a loader binding named after the
// module `Type` it requires bound the name twice.
pub(super) fn collect_existing_binding_names(stmts: &[Statement], out: &mut HashSet<String>) {
    use crate::ir::Visitor;
    struct Named<'a>(&'a mut HashSet<String>);
    impl<'b> Visitor<'b> for Named<'_> {
        fn visit_statement(&mut self, s: &'b Statement) {
            // The walk stops at a class's head and its methods' parameters.
            if let Statement::Class {
                constructor,
                methods,
                ..
            } = s
            {
                let bodies = methods.iter().filter_map(|m| m.body.as_ref()).flatten();
                for inner in constructor.as_deref().into_iter().chain(bodies) {
                    self.visit_statement(inner);
                }
            }
            self.walk_statement(s);
        }
        fn visit_expression(&mut self, e: &'b Expression) {
            if let Expression::Function { name: Some(n), .. } = e {
                self.0.insert(n.clone());
            }
            self.walk_expression(e);
        }
        // A pattern's elements too: `({ Tag } = require(5))` beside a hoisted
        // `import Tag` read the variable it was about to set.
        fn visit_assign_target(&mut self, t: &'b AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(name)) = t {
                self.0.insert(name.name.clone());
            }
            self.walk_assign_target(t);
        }
        fn visit_binding_def(&mut self, name: &'b str) {
            self.0.insert(name.to_string());
        }
    }
    let mut named = Named(out);
    for s in stmts {
        named.visit_statement(s);
    }
}
