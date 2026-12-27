// Variable definition/use counting and substitution functions for named variable inlining.

use crate::ir::{AssignTarget, Binding, Expression, MutVisitor, Statement, Value, Var, Visitor};
use std::collections::BTreeMap;

// --- Counting ---

pub(super) fn count_var_defs_uses(
    stmts: &[Statement],
    defs: &mut BTreeMap<String, usize>,
    uses: &mut BTreeMap<String, usize>,
) {
    let mut counter = VarCounter { defs, uses };
    for stmt in stmts {
        counter.visit_statement(stmt);
    }
}

struct VarCounter<'c> {
    defs: &'c mut BTreeMap<String, usize>,
    uses: &'c mut BTreeMap<String, usize>,
}

impl<'a, 'c> Visitor<'a> for VarCounter<'c> {
    fn visit_statement(&mut self, stmt: &'a Statement) {
        match stmt {
            Statement::Let { name, value, .. } => {
                *self.defs.entry(name.name.clone()).or_insert(0) += 1;
                self.visit_expression(value);
            }
            _ => self.walk_statement(stmt),
        }
    }

    // Every target a statement writes, a destructured one included: with
    // `[tmp, set] = pair` uncounted, `if (tmp) tmp = obj;` was the one
    // definition of `tmp`, and folded away.
    fn visit_assign_target(&mut self, target: &'a AssignTarget) {
        if let AssignTarget::Binding(Binding::Variable(name)) = target {
            *self.defs.entry(name.name.clone()).or_insert(0) += 1;
        }
        self.walk_assign_target(target);
    }

    fn visit_expression(&mut self, expr: &'a Expression) {
        if let Expression::Value(Value::Binding(Binding::Variable(name))) = expr {
            *self.uses.entry(name.name.clone()).or_insert(0) += 1;
        }
        // Don't recurse into function bodies
        if matches!(expr, Expression::Function { .. }) {
            return;
        }
        self.walk_expression(expr);
    }
}

// --- Substitution ---

pub(super) fn substitute_vars_in_expr<K: std::borrow::Borrow<str> + Ord + KeyIdentity>(
    expr: &mut Expression,
    pending: &BTreeMap<K, Expression>,
) {
    let mut substitutor = VarSubstitutor { pending };
    substitutor.visit_expression(expr);
}

// The identity of a substitution map's key, when it has one: a pending
// definition's variable does, a name does not.
pub(super) trait KeyIdentity {
    fn key_identity(&self) -> Option<crate::ir::Identity>;
}

impl KeyIdentity for crate::ir::Var {
    fn key_identity(&self) -> Option<crate::ir::Identity> {
        self.identity()
    }
}

impl KeyIdentity for String {
    fn key_identity(&self) -> Option<crate::ir::Identity> {
        None
    }
}

impl KeyIdentity for &str {
    fn key_identity(&self) -> Option<crate::ir::Identity> {
        None
    }
}

struct VarSubstitutor<'p, K> {
    pending: &'p BTreeMap<K, Expression>,
}

impl<'p, K: std::borrow::Borrow<str> + Ord + KeyIdentity> MutVisitor for VarSubstitutor<'p, K> {
    fn visit_expression(&mut self, expr: &mut Expression) {
        self.walk_expression(expr);
        if let Expression::Value(Value::Binding(Binding::Variable(name))) = expr {
            if let Some((key, replacement)) = self.pending.get_key_value(name.as_str()) {
                if let (Some(a), Some(b)) = (key.key_identity(), name.identity()) {
                    if a != b {
                        crate::ir::identity_guard::OTHER_IDENTITY
                            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        log::trace!(target: "inline", "substituted into another identity: `{}` {a:?} into {b:?}", name.name);
                    }
                }
                *expr = replacement.clone();
            }
        }
    }
}

// --- Apply pending to statement ---

// The names a statement uses are taken before substitution: after it, the name of
// a value substituted in is gone, and that value stayed pending and was written out
// again at the end of the block, a call printed twice (`obj.value = f(x); const fResult
// = f(x);`).
pub(super) fn apply_pending_to_stmt(stmt: &mut Statement, pending: &mut BTreeMap<Var, Expression>) {
    let in_place = |e: &mut Expression, pending: &mut BTreeMap<Var, Expression>| {
        let before = e.clone();
        substitute_vars_in_expr(e, pending);
        remove_used_from_pending(&before, pending);
    };
    match stmt {
        Statement::Assign { target, value } => {
            let target_before = target.clone();
            apply_pending_to_target(target, pending);
            in_place(value, pending);
            remove_used_from_target(&target_before, pending);
        }
        Statement::Let { value, .. } => in_place(value, pending),
        Statement::Class {
            super_class: Some(sc),
            ..
        } => in_place(sc, pending),
        Statement::Expr(e) | Statement::Return(Some(e)) | Statement::Throw(e) => {
            in_place(e, pending)
        }
        Statement::Delete { target, .. } => in_place(target, pending),
        _ => {
            // For structured statements (if/while/for/etc.), flush all pending first
            // because control flow makes ordering complex
        }
    }
}

// Every expression inside the target, a destructuring pattern's included
// (`{ a: x.b } = v`): a pending definition left out here was flushed after the
// pattern that read it.
fn apply_pending_to_target(target: &mut AssignTarget, pending: &mut BTreeMap<Var, Expression>) {
    crate::ir::for_each_target_expression_mut(target, &mut |e| substitute_vars_in_expr(e, pending));
}

// Write out every deferred value, in the order they were deferred (`order`), which
// is the order they ran in. The map's own order is by name.
pub(super) fn flush_pending(
    pending: &mut BTreeMap<Var, Expression>,
    order: &BTreeMap<String, usize>,
    result: &mut Vec<Statement>,
) {
    let mut items: Vec<(Var, Expression)> = std::mem::take(pending).into_iter().collect();
    items.sort_by_key(|(name, _)| order.get(name.as_str()).copied());
    for (name, value) in items {
        result.push(Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(name)),
            value,
        });
    }
}

// Collect all variable names referenced in an expression using the Visitor trait,
// then remove them from the pending map.
pub(super) fn remove_used_from_pending(expr: &Expression, pending: &mut BTreeMap<Var, Expression>) {
    struct UsedVarCollector {
        names: Vec<String>,
    }
    impl<'a> Visitor<'a> for UsedVarCollector {
        fn visit_expression(&mut self, expr: &'a Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(name))) = expr {
                self.names.push(name.name.clone());
            }
            self.walk_expression(expr);
        }
    }
    let mut collector = UsedVarCollector { names: Vec::new() };
    collector.visit_expression(expr);
    for name in collector.names {
        pending.remove(name.as_str());
    }
}

fn remove_used_from_target(target: &AssignTarget, pending: &mut BTreeMap<Var, Expression>) {
    crate::ir::for_each_target_expression(target, &mut |e| remove_used_from_pending(e, pending));
}
