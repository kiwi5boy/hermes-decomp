use super::*;
use crate::analysis::structure::labels::labelled_block;
use crate::ir::{AssignTarget, Binding, Expression, Statement, Value};
use std::collections::BTreeMap;

// Variables whose first textual occurrence in the function is a READ (read
// before written), captured from an enclosing scope. Must not be declared
// here. Evaluation order: an assignment reads its value expression before
// writing its target.
pub(super) fn free_captured_vars(stmts: &[Statement]) -> std::collections::HashSet<String> {
    let mut first_seen: BTreeMap<String, bool> = BTreeMap::new(); // name -> first was a read
    scan_first_use(stmts, &mut first_seen);
    first_seen
        .into_iter()
        .filter(|(name, read_first)| {
            *read_first
                && is_valid_js_identifier(name)
                // Don't treat reserved/global builtins as free "locals" to skip,                 // they simply aren't declared; skipping is still correct.
                && !name.is_empty()
        })
        .map(|(name, _)| name)
        .collect()
}

// Record, per variable, whether its first occurrence (pre-order, value-before-
// target for assignments) is a read. Only the first occurrence is kept.
fn scan_first_use(stmts: &[Statement], first_seen: &mut BTreeMap<String, bool>) {
    for stmt in stmts {
        match stmt {
            Statement::Assign { target, value } => {
                for r in expr_var_reads(value) {
                    first_seen.entry(r).or_insert(true);
                }
                if let AssignTarget::Binding(Binding::Variable(name)) = target {
                    first_seen.entry(name.name.clone()).or_insert(false);
                } else {
                    for r in target_var_reads(target) {
                        first_seen.entry(r).or_insert(true);
                    }
                }
            }
            Statement::Let { name, value, .. } => {
                for r in expr_var_reads(value) {
                    first_seen.entry(r).or_insert(true);
                }
                first_seen.entry(name.name.clone()).or_insert(false);
            }
            Statement::Return(Some(e)) | Statement::Throw(e) | Statement::Expr(e) => {
                for r in expr_var_reads(e) {
                    first_seen.entry(r).or_insert(true);
                }
            }
            Statement::If {
                condition,
                then_body,
                else_body,
            } => {
                for r in expr_var_reads(condition) {
                    first_seen.entry(r).or_insert(true);
                }
                scan_first_use(then_body, first_seen);
                scan_first_use(else_body, first_seen);
            }
            Statement::While { condition, body } | Statement::DoWhile { body, condition } => {
                for r in expr_var_reads(condition) {
                    first_seen.entry(r).or_insert(true);
                }
                scan_first_use(body, first_seen);
            }
            Statement::For {
                init,
                condition,
                update,
                body,
            } => {
                if let Some(s) = init {
                    scan_first_use(std::slice::from_ref(s), first_seen);
                }
                if let Some(c) = condition {
                    for r in expr_var_reads(c) {
                        first_seen.entry(r).or_insert(true);
                    }
                }
                if let Some(u) = update {
                    scan_first_use(std::slice::from_ref(u), first_seen);
                }
                scan_first_use(body, first_seen);
            }
            Statement::Block(inner) => scan_first_use(inner, first_seen),
            Statement::TryCatch {
                try_body,
                catch_body,
                finally_body,
                ..
            } => {
                scan_first_use(try_body, first_seen);
                scan_first_use(catch_body, first_seen);
                scan_first_use(finally_body, first_seen);
            }
            Statement::Switch {
                discriminant,
                cases,
                default,
            } => {
                for r in expr_var_reads(discriminant) {
                    first_seen.entry(r).or_insert(true);
                }
                for (_, body) in cases {
                    scan_first_use(body, first_seen);
                }
                if let Some(d) = default {
                    scan_first_use(d, first_seen);
                }
            }
            Statement::Class {
                super_class: Some(parent),
                ..
            } => {
                for r in expr_var_reads(parent) {
                    first_seen.entry(r).or_insert(true);
                }
            }
            _ => {}
        }
    }
}

fn expr_var_reads(expr: &Expression) -> Vec<String> {
    use crate::ir::Visitor;
    struct R(Vec<String>);
    impl<'b> Visitor<'b> for R {
        fn visit_expression(&mut self, e: &'b Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(n))) = e {
                self.0.push(n.name.clone());
            }
            self.walk_expression(e);
        }
    }
    let mut r = R(Vec::new());
    r.visit_expression(expr);
    r.0
}

fn target_var_reads(target: &AssignTarget) -> Vec<String> {
    // A pattern's too: `({ year: a[k] } = date)` reads `a` and `k`.
    let mut v = Vec::new();
    crate::ir::for_each_target_expression(target, &mut |e| v.extend(expr_var_reads(e)));
    v
}

// Collect, split by whether the statement is inside a loop body:
// - variables assigned inside any loop / outside all loops
// - variable names referenced (read or written) outside all loops
pub(super) fn collect_scope_info(
    stmts: &[Statement],
    in_loop: bool,
    assigned_in_loop: &mut std::collections::HashSet<String>,
    assigned_out_loop: &mut std::collections::HashSet<String>,
    ref_out_loop: &mut std::collections::HashSet<String>,
) {
    use crate::ir::AssignTarget;
    for stmt in stmts {
        // Record assignment targets by scope.
        if let Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(name)),
            ..
        } = stmt
        {
            if in_loop {
                assigned_in_loop.insert(name.name.clone());
            } else {
                assigned_out_loop.insert(name.name.clone());
            }
        }
        if !in_loop {
            for name in stmt_var_refs(stmt) {
                ref_out_loop.insert(name);
            }
        }
        // Recurse, entering loop scope where appropriate.
        match stmt {
            Statement::DoWhile { body, .. } if labelled_block(stmt).is_some() => {
                collect_scope_info(
                    body,
                    in_loop,
                    assigned_in_loop,
                    assigned_out_loop,
                    ref_out_loop,
                );
            }
            Statement::While { body, .. }
            | Statement::DoWhile { body, .. }
            | Statement::For { body, .. }
            | Statement::ForIn { body, .. }
            | Statement::ForOf { body, .. } => {
                collect_scope_info(
                    body,
                    true,
                    assigned_in_loop,
                    assigned_out_loop,
                    ref_out_loop,
                );
            }
            Statement::If {
                then_body,
                else_body,
                ..
            } => {
                collect_scope_info(
                    then_body,
                    in_loop,
                    assigned_in_loop,
                    assigned_out_loop,
                    ref_out_loop,
                );
                collect_scope_info(
                    else_body,
                    in_loop,
                    assigned_in_loop,
                    assigned_out_loop,
                    ref_out_loop,
                );
            }
            Statement::Block(inner) => {
                collect_scope_info(
                    inner,
                    in_loop,
                    assigned_in_loop,
                    assigned_out_loop,
                    ref_out_loop,
                );
            }
            Statement::TryCatch {
                try_body,
                catch_body,
                finally_body,
                ..
            } => {
                collect_scope_info(
                    try_body,
                    in_loop,
                    assigned_in_loop,
                    assigned_out_loop,
                    ref_out_loop,
                );
                collect_scope_info(
                    catch_body,
                    in_loop,
                    assigned_in_loop,
                    assigned_out_loop,
                    ref_out_loop,
                );
                collect_scope_info(
                    finally_body,
                    in_loop,
                    assigned_in_loop,
                    assigned_out_loop,
                    ref_out_loop,
                );
            }
            Statement::Switch { cases, default, .. } => {
                for (_, body) in cases {
                    collect_scope_info(
                        body,
                        in_loop,
                        assigned_in_loop,
                        assigned_out_loop,
                        ref_out_loop,
                    );
                }
                if let Some(d) = default {
                    collect_scope_info(
                        d,
                        in_loop,
                        assigned_in_loop,
                        assigned_out_loop,
                        ref_out_loop,
                    );
                }
            }
            _ => {}
        }
    }
}

// Variable names referenced (read or written) directly by a statement's own
// expressions/targets (NOT recursing into nested block bodies, the caller
// handles recursion with scope tracking).
fn stmt_var_refs(stmt: &Statement) -> Vec<String> {
    let mut names = Vec::new();
    match stmt {
        Statement::Assign { target, value } => {
            if let crate::ir::AssignTarget::Binding(Binding::Variable(n)) = target {
                names.push(n.name.clone());
            }
            collect_expr_vars(value, &mut names);
        }
        Statement::Let { name, value, .. } => {
            names.push(name.name.clone());
            collect_expr_vars(value, &mut names);
        }
        Statement::Expr(e) | Statement::Return(Some(e)) | Statement::Throw(e) => {
            collect_expr_vars(e, &mut names)
        }
        Statement::If { condition, .. } => collect_expr_vars(condition, &mut names),
        Statement::While { condition, .. } | Statement::DoWhile { condition, .. } => {
            collect_expr_vars(condition, &mut names)
        }
        Statement::Switch { discriminant, .. } => collect_expr_vars(discriminant, &mut names),
        // The heads: `let t` in both arms of an `if`, then `for (x of t)`.
        Statement::ForIn { object, .. } => collect_expr_vars(object, &mut names),
        Statement::ForOf { iterable, .. } => collect_expr_vars(iterable, &mut names),
        Statement::For {
            condition: Some(condition),
            ..
        } => collect_expr_vars(condition, &mut names),
        // `class X extends Y`
        Statement::Class {
            super_class: Some(parent),
            ..
        } => collect_expr_vars(parent, &mut names),
        // `let id` in both arms of an `if`, then `delete streams[id]`.
        Statement::Delete { target, .. } => collect_expr_vars(target, &mut names),
        _ => {}
    }
    names
}

pub(super) fn collect_expr_vars(expr: &Expression, out: &mut Vec<String>) {
    use crate::ir::Visitor;
    struct VarCollector<'a>(&'a mut Vec<String>);
    impl<'a, 'b> Visitor<'b> for VarCollector<'a> {
        fn visit_expression(&mut self, e: &'b Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                self.0.push(v.name.clone());
            }
            self.walk_expression(e);
        }
    }
    VarCollector(out).visit_expression(expr);
}

// Names assigned inside a nested body (a branch, a try, a switch case, a loop)
// and referenced somewhere outside that body. Declaring such a name at its
// first assignment puts the `let` inside the body, out of scope for the use
// that follows the statement, so these are declared at the function top.
pub(super) fn names_assigned_in_nested_bodies_and_used_outside(stmts: &[Statement]) -> Vec<String> {
    let mut total: BTreeMap<String, usize> = BTreeMap::new();
    count_refs(stmts, &mut total);
    // A name the function assigns at its own level before any nested body
    // does gets its declaration there, and that one is in scope for the rest
    // of the body, so it needs no hoisting.
    let mut assigned_at_top_first: std::collections::HashSet<String> =
        std::collections::HashSet::new();
    // A name the function assigns at its own level after a nested body did
    // needs the binding too: the nested body's `let` does not reach it
    // (lodash's `createWrap` assigns `applyResult` in an `if` and again after
    // it).
    let assigned_at_top: std::collections::HashSet<&str> = stmts
        .iter()
        .filter_map(|s| match s {
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(name)),
                ..
            } => Some(name.as_str()),
            _ => None,
        })
        .collect();
    let mut seen_nested: std::collections::HashSet<&str> = std::collections::HashSet::new();
    let mut listed: std::collections::HashSet<&str> = std::collections::HashSet::new();
    let mut out: Vec<String> = Vec::new();
    for stmt in stmts {
        if let Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(name)),
            ..
        } = stmt
        {
            if !seen_nested.contains(name.as_str()) {
                assigned_at_top_first.insert(name.name.clone());
            }
        }
        visit_nested_bodies(stmt, &mut |body| {
            let assigned = assigned_in(body);
            if assigned.is_empty() {
                return;
            }
            let mut inside: BTreeMap<String, usize> = BTreeMap::new();
            count_refs(body, &mut inside);
            for name in assigned {
                seen_nested.insert(name);
                if assigned_at_top_first.contains(name) {
                    continue;
                }
                let all = total.get(name).copied().unwrap_or(0);
                let here = inside.get(name).copied().unwrap_or(0);
                if (all > here || assigned_at_top.contains(name)) && listed.insert(name) {
                    out.push(name.to_string());
                }
            }
        });
    }
    out
}

// Every read of each name, anywhere in `stmts`. A write elsewhere does not
// need the name in scope, so two switch cases that each assign the same name
// still declare it separately.
fn count_refs(stmts: &[Statement], counts: &mut BTreeMap<String, usize>) {
    for stmt in stmts {
        let reads: Vec<String> = match stmt {
            Statement::Assign { target, value } => {
                let mut v = expr_var_reads(value);
                v.extend(target_var_reads(target));
                v
            }
            Statement::Let { value, .. } => expr_var_reads(value),
            _ => stmt_var_refs(stmt),
        };
        for name in reads {
            *counts.entry(name).or_insert(0) += 1;
        }
        visit_nested_bodies(stmt, &mut |body| count_refs(body, counts));
    }
}

// The variables `stmts` and the bodies nested in them assign, each once, in order.
fn assigned_in(stmts: &[Statement]) -> Vec<&str> {
    fn collect<'a>(
        stmts: &'a [Statement],
        seen: &mut std::collections::HashSet<&'a str>,
        out: &mut Vec<&'a str>,
    ) {
        for stmt in stmts {
            if let Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(name)),
                ..
            } = stmt
            {
                if seen.insert(name.as_str()) {
                    out.push(name.as_str());
                }
            }
            visit_nested_bodies(stmt, &mut |body| collect(body, seen, out));
        }
    }
    let mut out = Vec::new();
    collect(stmts, &mut std::collections::HashSet::new(), &mut out);
    out
}

// Calls `f` on each body a statement nests, one level down.
pub(crate) fn visit_nested_bodies<'a>(stmt: &'a Statement, f: &mut dyn FnMut(&'a [Statement])) {
    match stmt {
        Statement::If {
            then_body,
            else_body,
            ..
        } => {
            f(then_body);
            f(else_body);
        }
        Statement::While { body, .. }
        | Statement::DoWhile { body, .. }
        | Statement::ForIn { body, .. }
        | Statement::ForOf { body, .. } => f(body),
        Statement::For {
            init, update, body, ..
        } => {
            if let Some(s) = init {
                f(std::slice::from_ref(s));
            }
            if let Some(u) = update {
                f(std::slice::from_ref(u));
            }
            f(body);
        }
        Statement::Block(inner) => f(inner),
        Statement::TryCatch {
            try_body,
            catch_body,
            finally_body,
            ..
        } => {
            f(try_body);
            f(catch_body);
            f(finally_body);
        }
        Statement::Switch { cases, default, .. } => {
            for (_, body) in cases {
                f(body);
            }
            if let Some(d) = default {
                f(d);
            }
        }
        _ => {}
    }
}

// The own slots (K4.4a) a nested body assigns that are used outside it, where
// creating a closure counts as a use of every slot its functions read
// (`read_by`): a `let` at that write would not reach them.
// Mirrors `names_assigned_in_nested_bodies_and_used_outside`, which cannot see
// a read that happens inside a closure body.
pub(super) fn own_slots_escaping_their_block(
    stmts: &[Statement],
    names: &std::collections::HashSet<String>,
    fresh: &std::collections::HashSet<String>,
    read_by: &SlotReads,
) -> Vec<String> {
    let mut out = escaping_a_body(stmts, names, read_by);
    let mut shared = std::collections::HashSet::new();
    shared_across_iterations(stmts, names, read_by, &mut shared);
    out.extend(shared.into_iter().filter(|n| !fresh.contains(*n)));
    let mut out: Vec<String> = out.into_iter().map(str::to_string).collect();
    out.sort();
    out
}

// Those of `names` a body of one of `stmts` assigns, with a use outside that body.
fn escaping_a_body<'a>(
    stmts: &'a [Statement],
    names: &std::collections::HashSet<String>,
    read_by: &'a SlotReads,
) -> std::collections::HashSet<&'a str> {
    let mut out = std::collections::HashSet::new();
    let all = slot_uses_of(stmts, names, read_by);
    for stmt in stmts {
        visit_nested_bodies(stmt, &mut |body| {
            let mut assigned = assigned_in(body);
            assigned.retain(|n| names.contains(*n) && !out.contains(n));
            if assigned.is_empty() {
                return;
            }
            let inside = slot_uses_of(body, names, read_by);
            out.extend(assigned.into_iter().filter(|n| inside.get(n) < all.get(n)));
        });
    }
    out
}

// The variables whose first assignment among `stmts` is at this level: the `let` there
// is in scope for the rest.
pub fn assigned_here_first(stmts: &[Statement]) -> std::collections::HashSet<&str> {
    let mut seen = std::collections::HashSet::new();
    let mut here = std::collections::HashSet::new();
    for stmt in stmts {
        if let Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(v)),
            ..
        } = stmt
        {
            if seen.insert(v.as_str()) {
                here.insert(v.as_str());
            }
        }
        visit_nested_bodies(stmt, &mut |body| seen.extend(assigned_in(body)));
    }
    here
}

// The variables the `for (x of …)` and `for (x in …)` loops of `stmts` bind.
pub fn loop_variables(stmts: &[Statement]) -> std::collections::HashSet<String> {
    let mut out = std::collections::HashSet::new();
    for stmt in stmts {
        if let Statement::ForOf { variable, .. } | Statement::ForIn { variable, .. } = stmt {
            out.insert(variable.clone());
        }
        visit_nested_bodies(stmt, &mut |body| out.extend(loop_variables(body)));
    }
    out
}

// The loop variables among `names`, the function's own slots, that something
// outside their loops reads (a helper declared above the loop, Babel's
// `_loop`): `for (const x of …)` binds another `x` that helper never sees. The
// loop takes a variable of its own and stores it into the slot. Returns the
// names now stored that way.
pub fn store_shared_loop_variables(
    stmts: &mut [Statement],
    names: &std::collections::HashSet<String>,
    read_by: &SlotReads,
    slot_of: impl Fn(&str) -> crate::ir::SlotRef,
) -> std::collections::HashSet<String> {
    let shared: std::collections::HashSet<String> = names
        .iter()
        .filter(|n| slot_uses(stmts, n, read_by) > uses_inside_loops_of(stmts, n, read_by))
        .cloned()
        .collect();
    if shared.is_empty() {
        return shared;
    }
    let mut in_use: std::collections::HashSet<String> =
        crate::analysis::closure::stamps::var_refs(stmts)
            .into_iter()
            .map(|(n, _)| n.to_string())
            .collect();
    in_use.extend(loop_variables(stmts));
    store_loop_variables(stmts, &shared, &mut in_use, &slot_of);
    shared
}

fn uses_inside_loops_of(stmts: &[Statement], name: &str, read_by: &SlotReads) -> usize {
    let mut n = 0;
    for stmt in stmts {
        match stmt {
            Statement::ForOf { variable, body, .. } | Statement::ForIn { variable, body, .. }
                if variable == name =>
            {
                n += slot_uses(body, name, read_by);
            }
            _ => visit_nested_bodies(stmt, &mut |body| {
                n += uses_inside_loops_of(body, name, read_by);
            }),
        }
    }
    n
}

// Renames the local `name` of a body, a slot of the name aside. False when there is
// none.
fn rename_local(body: &mut [Statement], name: &str, to: &str) -> bool {
    struct R<'n>(&'n str, &'n str, bool);
    impl R<'_> {
        fn var(&mut self, v: &mut crate::ir::Var) {
            if v.name == self.0 && v.slot.is_none() && v.local.is_some() {
                v.name = self.1.to_string();
                self.2 = true;
            }
        }
    }
    impl crate::ir::MutVisitor for R<'_> {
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
    let mut r = R(name, to, false);
    for s in body {
        crate::ir::MutVisitor::visit_statement(&mut r, s);
    }
    r.2
}

fn store_loop_variables(
    stmts: &mut [Statement],
    shared: &std::collections::HashSet<String>,
    in_use: &mut std::collections::HashSet<String>,
    slot_of: &dyn Fn(&str) -> crate::ir::SlotRef,
) {
    struct Loops<'a> {
        slot_of: &'a dyn Fn(&str) -> crate::ir::SlotRef,
        shared: &'a std::collections::HashSet<String>,
        in_use: &'a mut std::collections::HashSet<String>,
    }
    impl crate::ir::MutVisitor for Loops<'_> {
        fn visit_statement(&mut self, s: &mut Statement) {
            if let Statement::ForOf { variable, body, .. }
            | Statement::ForIn { variable, body, .. } = s
            {
                if self.shared.contains(variable.as_str()) {
                    let own = own_name(variable, self.in_use);
                    // A register's, read as one, of the slot's name: nothing in
                    // the bytecode stores it there.
                    if rename_local(body, variable, &own) {
                        *variable = own;
                        return self.walk_statement(s);
                    }
                    let name = std::mem::replace(variable, own.clone());
                    let slot = crate::ir::Var {
                        slot: Some((self.slot_of)(&name)),
                        local: None,
                        name,
                    };
                    body.insert(
                        0,
                        Statement::Assign {
                            target: AssignTarget::Binding(Binding::Variable(slot)),
                            value: Expression::Value(Value::Binding(Binding::Variable(own.into()))),
                        },
                    );
                }
            }
            self.walk_statement(s);
        }
    }
    use crate::ir::MutVisitor;
    let mut loops = Loops {
        slot_of,
        shared,
        in_use,
    };
    for s in stmts {
        loops.visit_statement(s);
    }
}

// `catch (e) { failed = true } if (failed) throw e;`: the register the handler
// catches into is the function's, and read after the handler, but a `catch`
// parameter ends with it and the read was `undefined`. Such a handler takes a
// parameter of its own and stores it. Only for a local nothing else gives a
// value: the handlers are then all it can hold.
pub(super) fn store_catch_params_read_outside(
    stmts: &mut [Statement],
    skip: &dyn Fn(&str) -> bool,
) {
    use crate::ir::{Constant, MutVisitor, Var, Visitor};
    use std::collections::{HashMap, HashSet};
    #[derive(Default)]
    struct Scan {
        // The parameters of the handlers around this point.
        inside: Vec<String>,
        params: HashSet<String>,
        written: HashSet<String>,
        outside: HashMap<String, Var>,
        in_use: HashSet<String>,
    }
    impl<'a> Visitor<'a> for Scan {
        fn visit_statement(&mut self, s: &'a Statement) {
            if let Some(v) = s.declared_var() {
                self.in_use.insert(v.name.clone());
                let empty = matches!(
                    s,
                    Statement::Let {
                        value: Expression::Value(Value::Constant(Constant::Undefined)),
                        ..
                    }
                );
                if !empty {
                    self.written.insert(v.name.clone());
                }
            }
            if let Statement::ForOf { variable, .. } | Statement::ForIn { variable, .. } = s {
                self.written.insert(variable.clone());
            }
            // `let e; e = undefined;`: the register before any handler ran.
            if let Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(v)),
                value: Expression::Value(Value::Constant(Constant::Undefined)),
            } = s
            {
                self.in_use.insert(v.name.clone());
                return;
            }
            if let Statement::TryCatch {
                try_body,
                catch_param: Some(param),
                catch_body,
                finally_body,
            } = s
            {
                self.params.insert(param.clone());
                self.in_use.insert(param.clone());
                for s in try_body {
                    self.visit_statement(s);
                }
                self.inside.push(param.clone());
                for s in catch_body {
                    self.visit_statement(s);
                }
                self.inside.pop();
                for s in finally_body {
                    self.visit_statement(s);
                }
                return;
            }
            self.walk_statement(s);
        }
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                self.in_use.insert(v.name.clone());
                self.written.insert(v.name.clone());
            }
            self.walk_assign_target(t);
        }
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                self.in_use.insert(v.name.clone());
                if v.slot.is_some() {
                    self.written.insert(v.name.clone());
                } else if v.local.is_some() && !self.inside.contains(&v.name) {
                    self.outside.insert(v.name.clone(), v.clone());
                }
            }
            self.walk_expression(e);
        }
    }
    let mut scan = Scan::default();
    for s in stmts.iter() {
        scan.visit_statement(s);
    }
    let Scan {
        params,
        written,
        mut outside,
        mut in_use,
        ..
    } = scan;
    outside.retain(|n, _| params.contains(n) && !written.contains(n) && !skip(n));
    if outside.is_empty() {
        return;
    }
    struct Store<'a> {
        outside: &'a HashMap<String, Var>,
        in_use: &'a mut HashSet<String>,
    }
    impl MutVisitor for Store<'_> {
        fn visit_statement(&mut self, s: &mut Statement) {
            if let Statement::TryCatch {
                catch_param: Some(param),
                catch_body,
                ..
            } = s
            {
                if let Some(var) = self.outside.get(param.as_str()) {
                    let own = own_name(param, self.in_use);
                    *param = own.clone();
                    catch_body.insert(
                        0,
                        Statement::Assign {
                            target: AssignTarget::Binding(Binding::Variable(var.clone())),
                            value: Expression::Value(Value::Binding(Binding::Variable(own.into()))),
                        },
                    );
                }
            }
            self.walk_statement(s);
        }
    }
    let mut store = Store {
        outside: &outside,
        in_use: &mut in_use,
    };
    for s in stmts {
        store.visit_statement(s);
    }
}

// `name_2`, `name_3`, …: the first not in `in_use`, which it joins.
fn own_name(name: &str, in_use: &mut std::collections::HashSet<String>) -> String {
    let own = (2..)
        .map(|k| format!("{name}_{k}"))
        .find(|n| !in_use.contains(n))
        .expect("unbounded");
    in_use.insert(own.clone());
    own
}

// The names a body nested in `stmts` assigns and `stmts` itself does not.
pub fn assigned_only_in_blocks(stmts: &[Statement]) -> std::collections::HashSet<String> {
    let mut inside: std::collections::HashSet<&str> = std::collections::HashSet::new();
    for stmt in stmts {
        visit_nested_bodies(stmt, &mut |body| inside.extend(assigned_in(body)));
    }
    for stmt in stmts {
        if let Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(name)),
            ..
        } = stmt
        {
            inside.remove(name.as_str());
        }
    }
    inside.into_iter().map(str::to_string).collect()
}

// The own slots a closure made in this block reads that some nested body of it
// assigns, with a use outside those bodies: declared at the top of the block.
pub(super) fn own_slots_escaping_a_body(
    stmts: &[Statement],
    names: &std::collections::HashSet<String>,
    read_by: &SlotReads,
) -> Vec<String> {
    // Two bodies that each use what they assign (one function's block, inlined twice)
    // need no shared declaration, and may hold two variables of one name.
    let mut inside: BTreeMap<&str, usize> = BTreeMap::new();
    for stmt in stmts {
        visit_nested_bodies(stmt, &mut |body| {
            let mut assigned = assigned_in(body);
            assigned.retain(|n| names.contains(*n));
            if assigned.is_empty() {
                return;
            }
            let uses = slot_uses_of(body, names, read_by);
            for n in assigned {
                *inside.entry(n).or_default() += uses.get(n).copied().unwrap_or(0);
            }
        });
    }
    if inside.is_empty() {
        return Vec::new();
    }
    let here_first = assigned_here_first(stmts);
    let all = slot_uses_of(stmts, names, read_by);
    (inside.into_iter())
        .filter(|(n, inside)| !here_first.contains(n) && *inside < all.get(n).copied().unwrap_or(0))
        .map(|(n, _)| n.to_string())
        .collect()
}

// A loop body assigns the slot and creates a closure that reads it. The slot
// is the function's (a block scope's slot has another owner, and hermesc
// gives such a scope a fresh environment each time it is entered), so every
// iteration and every closure share one binding; a `let` at the write would
// give each iteration its own (block_scopes: `() => tag + i + "/" + sq`
// printed `t20/0` where the bytecode prints `t22/1`). Not where the function's
// environment is itself built in the loop (`fresh` in the caller).
fn shared_across_iterations<'a>(
    stmts: &'a [Statement],
    names: &std::collections::HashSet<String>,
    read_by: &'a SlotReads,
    out: &mut std::collections::HashSet<&'a str>,
) {
    for stmt in stmts {
        let body = match stmt {
            _ if labelled_block(stmt).is_some() => None,
            Statement::While { body, .. }
            | Statement::DoWhile { body, .. }
            | Statement::ForIn { body, .. }
            | Statement::ForOf { body, .. }
            | Statement::For { body, .. } => Some(body),
            _ => None,
        };
        if let Some(body) = body {
            let mut assigned = assigned_in(body);
            assigned.retain(|n| names.contains(*n) && !out.contains(n));
            if !assigned.is_empty() {
                let read = SlotUses::of(body, names, read_by).by_closures;
                out.extend(assigned.into_iter().filter(|n| read.contains(n)));
            }
        }
        visit_nested_bodies(stmt, &mut |b| {
            shared_across_iterations(b, names, read_by, out);
        });
    }
}

// Reads of each of `names` in `stmts`, counting each closure created there whose
// functions read it. All of them in one walk: a function can have thousands.
struct SlotUses<'a, 'n> {
    names: &'n std::collections::HashSet<String>,
    read_by: &'a SlotReads,
    n: std::collections::HashMap<&'a str, usize>,
    // The ones a closure created there reads.
    by_closures: std::collections::HashSet<&'a str>,
}

impl<'a, 'n> SlotUses<'a, 'n> {
    fn of(
        stmts: &'a [Statement],
        names: &'n std::collections::HashSet<String>,
        read_by: &'a SlotReads,
    ) -> Self {
        use crate::ir::Visitor;
        let mut uses = SlotUses {
            names,
            read_by,
            n: std::collections::HashMap::new(),
            by_closures: std::collections::HashSet::new(),
        };
        for s in stmts {
            uses.visit_statement(s);
        }
        uses
    }
}

impl<'a> crate::ir::Visitor<'a> for SlotUses<'a, '_> {
    fn visit_expression(&mut self, e: &'a Expression) {
        match e {
            Expression::Value(Value::Binding(Binding::Variable(v)))
                if self.names.contains(&v.name) =>
            {
                *self.n.entry(&v.name).or_default() += 1;
            }
            Expression::Function { id, env, .. } => {
                let read = self.read_by.at(id.0, *env);
                for name in read.into_iter().flatten() {
                    if self.names.contains(name) {
                        *self.n.entry(name).or_default() += 1;
                        self.by_closures.insert(name);
                    }
                }
            }
            _ => {}
        }
        self.walk_expression(e);
    }
    // Creating a class creates its methods.
    fn visit_statement(&mut self, s: &'a Statement) {
        if let Statement::Class { methods, .. } = s {
            for m in methods {
                self.visit_expression(&m.value);
            }
        }
        self.walk_statement(s);
    }
}

fn slot_uses_of<'a>(
    stmts: &'a [Statement],
    names: &std::collections::HashSet<String>,
    read_by: &'a SlotReads,
) -> std::collections::HashMap<&'a str, usize> {
    SlotUses::of(stmts, names, read_by).n
}

// Reads of `name` in `stmts`, counting each closure created there whose
// functions read it.
fn slot_uses(stmts: &[Statement], name: &str, read_by: &SlotReads) -> usize {
    use crate::ir::Visitor;
    struct U<'n> {
        name: &'n str,
        read_by: &'n SlotReads,
        n: usize,
    }
    impl<'a> Visitor<'a> for U<'_> {
        fn visit_expression(&mut self, e: &'a Expression) {
            match e {
                Expression::Value(Value::Binding(Binding::Variable(v))) if v.name == self.name => {
                    self.n += 1
                }
                Expression::Function { id, env, .. }
                    if self
                        .read_by
                        .at(id.0, *env)
                        .is_some_and(|r| r.contains(self.name)) =>
                {
                    self.n += 1
                }
                _ => {}
            }
            self.walk_expression(e);
        }
        // Creating a class creates its methods.
        fn visit_statement(&mut self, s: &'a Statement) {
            if let Statement::Class { methods, .. } = s {
                for m in methods {
                    self.visit_expression(&m.value);
                }
            }
            self.walk_statement(s);
        }
    }
    let mut u = U {
        name,
        read_by,
        n: 0,
    };
    for s in stmts {
        u.visit_statement(s);
    }
    u.n
}

// The own slots a closure may touch before this body first stores them: one called by
// its name (itself, or by another that is), or handed to a call. The bytecode reads
// `undefined` there, where a `let` or `const` at the store throws. A closure given to the
// very call whose result is stored (`const sub = on(() => sub.remove())`) is taken to run
// later, as the source has it.
#[derive(Default)]
pub(super) struct EarlyReads {
    pub called: std::collections::BTreeSet<String>,
    pub handed_on: std::collections::BTreeSet<String>,
}

pub(super) fn own_slots_touched_before_their_store(
    stmts: &[Statement],
    names: &std::collections::HashSet<String>,
    read_by: &SlotReads,
) -> EarlyReads {
    use crate::ir::Visitor;
    use std::collections::{HashMap, HashSet};
    fn reads_of(e: &Expression, read_by: &SlotReads) -> Option<HashSet<String>> {
        match e {
            Expression::Function {
                id,
                env,
                is_generator: false,
                ..
            } => Some(read_by.touched(id.0, *env)),
            _ => None,
        }
    }
    // The variables bound to a closure, with what it reads.
    struct Bound<'r>(HashMap<String, HashSet<String>>, &'r SlotReads);
    impl<'a> Visitor<'a> for Bound<'_> {
        fn visit_statement(&mut self, s: &'a Statement) {
            if let Statement::Let { name, value, .. }
            | Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(name)),
                value,
            } = s
            {
                if let Some(reads) = reads_of(value, self.1) {
                    self.0.insert(name.name.clone(), reads);
                }
            }
            self.walk_statement(s);
        }
    }
    let mut bound = Bound(HashMap::new(), read_by);
    stmts.iter().for_each(|s| bound.visit_statement(s));

    struct Early<'r> {
        names: &'r HashSet<String>,
        read_by: &'r SlotReads,
        bound: HashMap<String, HashSet<String>>,
        stored: HashSet<String>,
        // The variable the statement being walked stores.
        storing: Option<String>,
        out: EarlyReads,
    }
    impl Early<'_> {
        fn reads(&self, e: &Expression) -> Option<HashSet<String>> {
            match e {
                Expression::Value(Value::Binding(Binding::Variable(v))) => {
                    self.bound.get(&v.name).cloned()
                }
                e => reads_of(e, self.read_by),
            }
        }
        fn run(&mut self, reads: Option<HashSet<String>>, called: bool) {
            let mut open: Vec<&HashSet<String>> = reads.iter().collect();
            let mut seen = HashSet::new();
            while let Some(reads) = open.pop() {
                for n in reads {
                    if !seen.insert(n.clone()) {
                        continue;
                    }
                    open.extend(self.bound.get(n));
                    if self.names.contains(n)
                        && !self.stored.contains(n)
                        && !self.bound.contains_key(n)
                        && (called || self.storing.as_ref() != Some(n))
                    {
                        let to = if called {
                            &mut self.out.called
                        } else {
                            &mut self.out.handed_on
                        };
                        to.insert(n.clone());
                    }
                }
            }
        }
    }
    impl<'a> Visitor<'a> for Early<'_> {
        fn visit_statement(&mut self, s: &'a Statement) {
            let stored = match s {
                Statement::Let { name, value, .. } if !is_unset(value) => Some(name),
                Statement::Assign {
                    target: AssignTarget::Binding(Binding::Variable(v)),
                    ..
                } => Some(v),
                _ => None,
            };
            let stored = stored.map(|v| v.name.clone());
            let before = std::mem::replace(&mut self.storing, stored.clone());
            self.walk_statement(s);
            self.storing = before;
            self.stored.extend(stored);
        }
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Call { callee, arguments } | Expression::New { callee, arguments } =
                e
            {
                self.run(self.reads(callee), true);
                if !runs_its_arguments_later(callee) {
                    for a in arguments {
                        self.run(self.reads(a), false);
                    }
                }
            }
            self.walk_expression(e);
        }
    }
    let mut early = Early {
        names,
        read_by,
        bound: bound.0,
        stored: HashSet::new(),
        storing: None,
        out: EarlyReads::default(),
    };
    stmts.iter().for_each(|s| early.visit_statement(s));
    early.out
}

// Timers, promise reactions, and React's hooks and wrappers that keep a function.
fn runs_its_arguments_later(callee: &Expression) -> bool {
    let name = match callee {
        Expression::Member {
            property: crate::ir::PropertyKey::Ident(name),
            ..
        } => name,
        Expression::Value(Value::Binding(Binding::Variable(v))) => &v.name,
        _ => return false,
    };
    matches!(
        name.trim_end_matches(|c: char| c.is_ascii_digit()),
        "setTimeout"
            | "setInterval"
            | "setImmediate"
            | "requestAnimationFrame"
            | "requestIdleCallback"
            | "queueMicrotask"
            | "nextTick"
            | "then"
            | "catch"
            | "finally"
            | "useCallback"
            | "useEffect"
            | "useLayoutEffect"
            | "useInsertionEffect"
            | "useImperativeHandle"
            | "useRef"
            | "memo"
            | "forwardRef"
            | "createElement"
            | "jsx"
            | "jsxs"
    )
}

fn is_unset(e: &Expression) -> bool {
    matches!(
        e,
        Expression::Value(Value::Constant(crate::ir::Constant::Undefined))
    )
}
