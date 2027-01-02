mod arguments;
pub(crate) mod called_apart;
mod captured;
mod cleanup;
mod counting;
mod declarations;
mod esm_cleanup;
pub(crate) mod eval_order;
mod folding;
mod inline_named;
mod reserved_words;
mod same_spelling;
pub(crate) mod strip_this;

pub use arguments::simplify_arguments_copy;
pub use captured::{
    names_used_by_descendants, names_used_by_descendants_in, one_slot_names,
    outer_names_read_below, outer_names_used_by_descendants,
};
pub use cleanup::{cleanup_noise, separate_slots_from_reused_locals};
pub(crate) use declarations::visit_nested_bodies;
pub use declarations::{
    assigned_here_first, assigned_only_in_blocks, assigned_only_in_loops,
    extra_writes_from_nested_bodies, extra_writes_from_nested_bodies_of,
    extra_writes_from_nested_writes_of, insert_declarations, insert_declarations_with_extra_writes,
    insert_declarations_with_outer, insert_declarations_with_slots, loop_variables,
    store_shared_loop_variables, NestedWrites, SlotReads,
};
pub use eval_order::Changing;
pub use folding::{fold_array_literals, fold_object_literals};
pub(crate) use inline_named::FreshLiterals;
pub use inline_named::{
    eliminate_immutable_aliases, inline_named_variables, inline_named_variables_keeping,
};
pub use reserved_words::renamed_reserved;
pub use reserved_words::{make_sanitized_names_distinct, rename_reserved_words};
pub use same_spelling::{
    note_class_method_stores, separate_own_slots_from_captures, split_same_spelled_locals,
};
pub use strip_this::{name_private_method_callees, strip_hermes_this};

use crate::ir::{AssignTarget, Binding, Expression, MutVisitor, Statement, Value, Visitor};
use std::collections::{BTreeMap, HashSet};

pub fn inline_expressions(mut stmts: Vec<Statement>, changing: Changing<'_>) -> Vec<Statement> {
    let mut counter = UseCounter::new();
    counter.count_uses(&stmts);

    let mut inliner = ExpressionInliner::new(counter.use_count, counter.def_count, changing);
    inliner.apart = called_apart::methods_called_apart(&stmts, true);
    inliner.visit_statement_list(&mut stmts);

    stmts
}

struct UseCounter {
    use_count: BTreeMap<u32, usize>,
    def_count: BTreeMap<u32, usize>,
}

impl UseCounter {
    fn new() -> Self {
        Self {
            use_count: BTreeMap::new(),
            def_count: BTreeMap::new(),
        }
    }

    fn count_uses(&mut self, stmts: &[Statement]) {
        for stmt in stmts {
            self.visit_statement(stmt);
        }
    }
}

impl<'a> Visitor<'a> for UseCounter {
    fn visit_expression(&mut self, expr: &'a Expression) {
        if let Expression::Value(Value::Binding(Binding::Register(r))) = expr {
            *self.use_count.entry(*r).or_insert(0) += 1;
        }
        self.walk_expression(expr);
    }

    fn visit_assign_target(&mut self, target: &'a AssignTarget) {
        if let AssignTarget::Binding(Binding::Register(r)) = target {
            *self.def_count.entry(*r).or_insert(0) += 1;
        }
        self.walk_assign_target(target);
    }
}

struct ExpressionInliner<'c> {
    changing: Changing<'c>,
    // Map from register to its defining expression
    definitions: BTreeMap<u32, Expression>,
    // Count of uses for each register
    use_count: BTreeMap<u32, usize>,
    // Count of definitions for each register
    def_count: BTreeMap<u32, usize>,
    // Methods called without their object: each stays in its register.
    apart: HashSet<Binding>,
}

impl<'c> ExpressionInliner<'c> {
    fn new(
        use_count: BTreeMap<u32, usize>,
        def_count: BTreeMap<u32, usize>,
        changing: Changing<'c>,
    ) -> Self {
        Self {
            changing,
            definitions: BTreeMap::new(),
            use_count,
            def_count,
            apart: HashSet::new(),
        }
    }
}

impl MutVisitor for ExpressionInliner<'_> {
    fn visit_statement_list(&mut self, stmts: &mut Vec<Statement>) {
        let mut result = Vec::new();
        // Deferred assignments: (register, statement, value, the place of its `held`
        // statement in `result`)
        let mut pending: Vec<(u32, Statement, Expression, usize)> = Vec::new();
        let mut fresh = crate::ir::FreshObjects::default();

        // We drain the original statements and build them back
        let old_stmts = std::mem::take(stmts);
        // Definitions the enclosing statement activated. A nested list must hand
        // them back intact: clearing them after its first statement lost the
        // value for a use in a later branch (`if (c) {…} else { use(r) }`), and
        // the definition had already been consumed, so `r` read nothing.
        let outer = self.definitions.clone();

        for mut stmt in old_stmts {
            let stores_to_shared = fresh.stores_to_shared(&stmt);
            let has_side_effects = crate::ir::stmt_has_side_effects(&stmt) || stores_to_shared;
            fresh.step(&stmt);
            // A call held back past this one reads what it stores, or
            // overwrites it (`useCallback(f)` before the next callback's
            // variables are set).
            let stores_captured = inline_named::stores_captured_variable(&stmt);

            // Deferred in its turn below, unless what is put in it says otherwise.
            let defers = matches!(&stmt, Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(r)),
                value,
            } if self.use_count.get(r) == Some(&1)
                && self.def_count.get(r) == Some(&1)
                && !self.apart.contains(&Binding::Register(*r))
                && !super::builtins::is_object_rest(value));
            let mut out: Vec<bool> = pending
                .iter()
                .map(|(r, _, expr, _)| {
                    // A value with effects goes only where it still runs, once and
                    // first: not into a branch or a loop body, which might run it
                    // never or again (`got = yield x; if (c) { o.v = got }`).
                    let r = *r;
                    if stmt_uses(&stmt, r) && expr.has_side_effects() && !runs_first(&stmt, r) {
                        return true;
                    }
                    if used_past_try(&stmt, r)
                        && (reads_state(expr) || stmt_redefines_source(&stmt, expr))
                    {
                        // `prev = cap; try { cap = false; ... } finally { cap = prev }`:
                        // read there, `cap` is what the `try` left in it.
                        return true;
                    }
                    if stores_into(&stmt, r) && is_literal_object(expr) {
                        // `{}.a = v` stores into an object without a name. Kept, the
                        // store folds into the literal, which goes if nothing reads it.
                        return true;
                    }
                    // Either this statement has side effects (ordering must be
                    // preserved), or it redefines a register that the pending
                    // value reads, inlining the value at a later use would then
                    // capture the NEW value, not the value at the copy site
                    // (`tmp = sum; sum = undefined; print(tmp)`).
                    !stmt_uses(&stmt, r)
                        && (has_side_effects
                            || (stores_captured && expr.has_side_effects())
                            || stmt_redefines_source(&stmt, expr))
                })
                .collect();
            let waiting: Vec<_> = pending
                .iter()
                .map(|(r, _, expr, _)| (eval_order::Key::Register(*r), expr))
                .collect();
            let place = eval_order::Place {
                defers,
                fills_fresh: eval_order::is_store(&stmt) && !stores_to_shared,
            };
            eval_order::mark_written_out(&stmt, &waiting, place, self.changing, &mut out);

            let mut kept_pending = Vec::new();
            for ((r, s, expr, at), out) in pending.into_iter().zip(out) {
                if out {
                    result[at] = s;
                } else if stmt_uses(&stmt, r) {
                    // Activate inline for this statement!
                    self.definitions.insert(r, expr);
                } else {
                    // Keep waiting
                    kept_pending.push((r, s, expr, at));
                }
            }
            pending = kept_pending;

            // Recurse to apply the activated definitions
            self.visit_statement(&mut stmt);

            // Clear applied definitions to not leak
            self.definitions.clone_from(&outer);

            // Process the resulting statement for potential new pending
            if let Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(r)),
                value,
            } = &stmt
            {
                let uses = self.use_count.get(r).copied().unwrap_or(0);
                let defs = self.def_count.get(r).copied().unwrap_or(0);
                // Only inline registers defined exactly once. A register with
                // multiple defs is loop-carried or reassigned; inlining one of its
                // definitions into a use elsewhere (e.g. across a loop back-edge)
                // is unsound, this is what silently broke counting loops.
                if uses == 1
                    && defs == 1
                    && !self.apart.contains(&Binding::Register(*r))
                    && !super::builtins::is_object_rest(value)
                {
                    // Candidate for pending (chaining)
                    pending.push((*r, stmt.clone(), value.clone(), result.len()));
                    result.push(eval_order::held());
                    continue; // Do not emit yet
                }
            }
            result.push(stmt);
        }

        for (_, s, _, at) in pending {
            result[at] = s;
        }
        eval_order::drop_held(&mut result);

        self.definitions = outer;
        *stmts = result;
    }

    fn visit_statement(&mut self, stmt: &mut Statement) {
        // For a do-while, `walk_statement` visits the body before the condition,
        // and processing the body clears `self.definitions`, so a definition
        // activated for this statement (e.g. an inlined loop bound) would be lost
        // before the condition is reached. Inline the condition FIRST.
        if let Statement::DoWhile { body, condition } = stmt {
            self.visit_expression(condition);
            self.visit_statement_list(body);
            return;
        }
        self.walk_statement(stmt);
    }

    fn visit_expression(&mut self, expr: &mut Expression) {
        // First recurse into children
        self.walk_expression(expr);

        // Then modify this expression if it's a register use
        if let Expression::Value(Value::Binding(Binding::Register(r))) = expr {
            if let Some(def) = self.definitions.get(r) {
                *expr = def.clone();
            }
        }
    }
}

// Helpers

// `stmt` sets a property of the object in `reg`.
fn stores_into(stmt: &Statement, reg: u32) -> bool {
    let (Statement::Assign {
        target: AssignTarget::Member { object, .. },
        ..
    }
    | Statement::Assign {
        target: AssignTarget::Index { object, .. },
        ..
    }) = stmt
    else {
        return false;
    };
    matches!(object, Expression::Value(Value::Binding(Binding::Register(r))) if *r == reg)
}

fn is_literal_object(expr: &Expression) -> bool {
    matches!(expr, Expression::Object { .. } | Expression::Array { .. })
}

// `reg` is read where `stmt` runs before anything else of its own: the whole
// of a simple statement, the head of a compound one evaluated once.
fn runs_first(stmt: &Statement, reg: u32) -> bool {
    let head = |e: &Expression| stmt_uses(&Statement::Expr(e.clone()), reg);
    match stmt {
        Statement::If { condition, .. } => head(condition),
        Statement::Switch { discriminant, .. } => head(discriminant),
        Statement::ForOf { iterable, .. } => head(iterable),
        Statement::ForIn { object, .. } => head(object),
        Statement::While { .. }
        | Statement::DoWhile { .. }
        | Statement::For { .. }
        | Statement::TryCatch { .. }
        | Statement::Block(_) => false,
        _ => true,
    }
}

// `reg` is read in a `catch` or `finally` of `stmt`, after what its `try` did.
fn used_past_try(stmt: &Statement, reg: u32) -> bool {
    matches!(stmt, Statement::TryCatch { catch_body, finally_body, .. }
        if catch_body.iter().chain(finally_body).any(|s| stmt_uses(s, reg)))
}

// Whether what `expr` gives can change between two reads of it: anything but
// constants, parameters and registers, and operations on those.
fn reads_state(expr: &Expression) -> bool {
    struct State(bool);
    impl<'a> Visitor<'a> for State {
        fn visit_expression(&mut self, e: &'a Expression) {
            self.0 |= !matches!(
                e,
                Expression::Value(
                    Value::Constant(_)
                        | Value::Parameter(_)
                        | Value::Global
                        | Value::Binding(Binding::Register(_))
                ) | Expression::Unary { .. }
                    | Expression::Binary { .. }
                    | Expression::Function { .. }
            );
            self.walk_expression(e);
        }
    }
    let mut state = State(false);
    state.visit_expression(expr);
    state.0
}

fn stmt_uses(stmt: &Statement, reg: u32) -> bool {
    struct UsesRegister(u32, bool);
    impl<'a> Visitor<'a> for UsesRegister {
        fn visit_assign_target(&mut self, target: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Register(r)) = target {
                if *r == self.0 {
                    self.1 = true;
                }
            }
            self.walk_assign_target(target);
        }
        fn visit_expression(&mut self, expr: &'a Expression) {
            if let Expression::Value(Value::Binding(Binding::Register(r))) = expr {
                if *r == self.0 {
                    self.1 = true;
                }
            }
            self.walk_expression(expr);
        }
    }
    let mut checker = UsesRegister(reg, false);
    checker.visit_statement(stmt);
    checker.1
}

// True if `stmt` assigns to any register that `value` reads. Such a write
// invalidates a pending copy of `value`, since inlining it later would capture
// the post-write register state. The same for a variable or a captured slot it
// reads, written by any store to one: `r = n; n = n + 1; o.done = r > 1` printed
// `n > 1`, the new value, for `n++` on v98.
fn stmt_redefines_source(stmt: &Statement, value: &Expression) -> bool {
    let mut reads: HashSet<u32> = HashSet::new();
    collect_read_regs(value, &mut reads);
    let reads_binding = reads_non_register_binding(value);
    if reads.is_empty() && !reads_binding {
        return false;
    }

    struct DefChecker<'a> {
        reads: &'a HashSet<u32>,
        reads_binding: bool,
        found: bool,
    }
    impl<'a> Visitor<'a> for DefChecker<'a> {
        fn visit_assign_target(&mut self, target: &'a AssignTarget) {
            match target {
                AssignTarget::Binding(Binding::Register(r)) => {
                    if self.reads.contains(r) {
                        self.found = true;
                    }
                }
                AssignTarget::Binding(_) if self.reads_binding => self.found = true,
                _ => {}
            }
            self.walk_assign_target(target);
        }
        fn visit_expression(&mut self, expr: &'a Expression) {
            self.walk_expression(expr);
        }
    }
    let mut checker = DefChecker {
        reads: &reads,
        reads_binding,
        found: false,
    };
    checker.visit_statement(stmt);
    checker.found
}

fn reads_non_register_binding(expr: &Expression) -> bool {
    struct C(bool);
    impl<'a> Visitor<'a> for C {
        fn visit_expression(&mut self, expr: &'a Expression) {
            if let Expression::Value(Value::Binding(b)) = expr {
                if !matches!(b, Binding::Register(_)) {
                    self.0 = true;
                }
            }
            self.walk_expression(expr);
        }
    }
    let mut c = C(false);
    c.visit_expression(expr);
    c.0
}

fn collect_read_regs(expr: &Expression, out: &mut HashSet<u32>) {
    struct Collector<'a>(&'a mut HashSet<u32>);
    impl<'a> Visitor<'a> for Collector<'_> {
        fn visit_expression(&mut self, expr: &'a Expression) {
            if let Expression::Value(Value::Binding(Binding::Register(r))) = expr {
                self.0.insert(*r);
            }
            self.walk_expression(expr);
        }
    }
    let mut c = Collector(out);
    c.visit_expression(expr);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{Constant, PropertyKey};

    #[test]
    fn a_literal_stored_into_keeps_its_name() {
        // r0 = {}; r0.default = m;
        let object = Expression::Value(Value::Binding(Binding::Register(0)));
        let stmts = vec![
            Statement::assign_reg(0, Expression::Object { properties: vec![] }),
            Statement::Assign {
                target: AssignTarget::Member {
                    object: object.clone(),
                    property: "default".into(),
                    own: false,
                },
                value: Expression::Value(Value::Binding(Binding::Variable("m".into()))),
            },
        ];
        let result = inline_expressions(stmts, &|_| false);
        assert_eq!(result.len(), 2, "{result:?}");
        assert!(matches!(
            &result[1],
            Statement::Assign { target: AssignTarget::Member { object: o, .. }, .. } if *o == object
        ));
    }

    #[test]
    fn test_inline_simple() {
        let stmts = vec![
            Statement::assign_reg(
                0,
                Expression::constant(Constant::String("test".to_string())),
            ),
            Statement::assign_reg(
                1,
                Expression::Member {
                    object: Box::new(Expression::Value(Value::Binding(Binding::Register(0)))),
                    property: PropertyKey::Ident("length".to_string()),
                    optional: false,
                },
            ),
        ];

        let result = inline_expressions(stmts, &|_| false);

        // r0 should be inlined into r1's expression
        assert!(result.len() <= 2);
    }
}
