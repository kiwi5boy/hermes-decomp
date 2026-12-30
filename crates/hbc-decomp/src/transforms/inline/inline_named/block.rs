// One block's statements, taken in order: which values wait for their read, which are
// folded into every read, and which have to be written out after all.

use super::super::counting::{
    apply_pending_to_stmt, flush_pending, remove_used_from_pending, substitute_vars_in_expr,
};
use super::super::eval_order::{
    copy_holds, drop_held, held, is_store, mark_written_out, reads_changing, Key, Place,
};
use super::effects::{
    assigned_variable_names, expr_reads_variable, reads_property, stmt_may_write_memory,
    stmt_reads_variable, stores_captured_variable, FreshLiterals,
};
use super::{
    assign, assigned, has_nested_bodies, into_assigned, is_constant_expr, is_simple_pure_expr,
    Candidates, Role,
};
use crate::ir::{AssignTarget, Binding, Expression, Statement, Value};
use std::collections::{BTreeMap, BTreeSet};

// A definition one block folded into its reads.
struct Fold {
    var: crate::ir::Var,
    // Where in `Block::result` it was: a nested block only sees those in front of it.
    at: usize,
    // It reads a variable a call may set.
    call_may_change: bool,
    // Where in `Block::result` a statement took the value, itself or through a value
    // that waited for it.
    taken: Vec<usize>,
    // Set once the value no longer holds. Until then it is in `Block::values`.
    past: Option<Past>,
}

// A folded value stops being foldable once a statement writes what it reads: a name
// in it, for a property read any store or call, for a captured variable a call that
// may set it. `t = +n; n = t + 1; o.done = t > 1` printed `+n > 1`, reading `n` after
// the write. The writing statement still reads the old value.
enum Past {
    // Nothing has read it since. Only if something does is the assignment written
    // out, at `at`, in front of the statement that ended the value.
    Stale {
        value: Expression,
        at: usize,
        // That statement reads it too, and takes the value if nothing later does.
        read_at_end: bool,
    },
    // Written out: the reads from `until` on use the variable.
    WrittenOut {
        value: Expression,
        until: usize,
    },
}

// An assignment to write out: at `at`, or in front of the current statement.
struct WriteOut {
    name: String,
    value: Expression,
    at: Option<usize>,
}

// One block on its way through the pass.
pub(super) struct Block<'c> {
    candidates: &'c Candidates<'c>,
    result: Vec<Statement>,
    // The folded values that hold here, those of the blocks around this one included.
    values: BTreeMap<String, Expression>,
    // The definitions this block folded.
    folds: BTreeMap<String, Fold>,
    // The values waiting for their one read, and where each was assigned: its `held`
    // statement in `result`.
    pending: BTreeMap<crate::ir::Var, Expression>,
    places: BTreeMap<String, usize>,
    // The folded property reads inside a value that waits or is itself folded.
    carried: BTreeMap<String, BTreeSet<String>>,
    fresh: FreshLiterals,
}

impl<'c> Block<'c> {
    pub(super) fn new(
        candidates: &'c Candidates<'c>,
        inherited: &BTreeMap<String, Expression>,
    ) -> Self {
        Self {
            candidates,
            result: Vec::new(),
            values: inherited.clone(),
            folds: BTreeMap::new(),
            pending: BTreeMap::new(),
            places: BTreeMap::new(),
            carried: BTreeMap::new(),
            fresh: FreshLiterals::default(),
        }
    }

    pub(super) fn step(&mut self, stmt: Statement) {
        let role = self.candidates.role(&stmt);
        self.flush_blocked_by(&stmt, role == Role::Once);
        self.fresh.step(&stmt);

        let mut out = self.take_stale_read_by(&stmt);
        let ended = self.end_values(&stmt, &mut out);
        self.write_out(out);

        let here = self.result.len();
        // The statement that ends a property read, and reads it itself, keeps the
        // variable until the end: only if nothing later reads it is it folded there.
        // `y = x && f(x); g(x)` read the property again in front of `y`.
        if !self.candidates.may_go(&stmt) {
            for name in &ended {
                if matches!(self.values.get(name), Some(Expression::Member { .. }))
                    && stmt_reads_variable(&stmt, name)
                {
                    self.set_stale(name, here, true);
                }
            }
        }
        let taken = self.taken_by(&stmt);
        self.place(stmt, role);
        // A folded assignment leaves nothing here.
        if self.result.len() > here {
            for name in &taken {
                if let Some(fold) = self.folds.get_mut(name) {
                    fold.taken.push(here);
                }
            }
        }
        for name in &ended {
            self.set_stale(name, here, false);
        }
    }

    // The stale values the statement reads: each assignment goes where it still held.
    fn take_stale_read_by(&mut self, stmt: &Statement) -> Vec<WriteOut> {
        let mut out = Vec::new();
        for (name, fold) in &mut self.folds {
            if !matches!(fold.past, Some(Past::Stale { .. })) || !stmt_reads_variable(stmt, name) {
                continue;
            }
            if let Some(Past::Stale { value, at, .. }) = fold.past.take() {
                out.push(WriteOut {
                    name: name.clone(),
                    value,
                    at: Some(at),
                });
            }
        }
        out
    }

    // The folded values that do not hold past the statement. Those it may read past
    // its own write go to `out`.
    fn end_values(&mut self, stmt: &Statement, out: &mut Vec<WriteOut>) -> Vec<String> {
        let written = assigned_variable_names(stmt);
        let writes_memory = stmt_may_write_memory(stmt);
        let mut ended: Vec<String> = Vec::new();
        if writes_memory || !written.is_empty() {
            let ends = |name: &String, value: &Expression| {
                written
                    .iter()
                    .any(|w| w != name && expr_reads_variable(value, w))
                    || (writes_memory && reads_property(value))
            };
            ended.extend(
                self.values
                    .iter()
                    .filter(|(name, value)| self.folds.contains_key(*name) && ends(name, value))
                    .map(|(name, _)| name.clone()),
            );
        }
        let mut read_late: Vec<&String> = Vec::new();
        for (name, _) in self.folds.iter().filter(|(_, f)| f.call_may_change) {
            let Some(value) = self.values.get(name) else {
                continue;
            };
            let (here, after) = copy_holds(Key::Name(name), value, stmt, self.candidates.changing);
            if !here {
                read_late.push(name);
            }
            if !(here && after) && !ended.contains(name) {
                ended.push(name.clone());
            }
        }
        // Read inside this statement's own blocks, it may be read past the write
        // there: those reads use the variable, assigned before the statement.
        let (before, after): (Vec<String>, Vec<String>) = ended.into_iter().partition(|name| {
            read_late.contains(&name) || has_nested_bodies(stmt) && stmt_reads_variable(stmt, name)
        });
        for name in before {
            if let Some(value) = self.values.remove(&name) {
                out.push(WriteOut {
                    name,
                    value,
                    at: None,
                });
            }
        }
        after
    }

    fn write_out(&mut self, out: Vec<WriteOut>) {
        let mut waiting = std::collections::VecDeque::from(out);
        while let Some(WriteOut { name, value, at }) = waiting.pop_front() {
            let Some(fold) = self.folds.get(&name) else {
                continue;
            };
            let var = fold.var.clone();
            let first = matches!(value, Expression::Member { .. })
                .then(|| self.read_variable_again(&name, &value, &var))
                .flatten();
            let at = first.or(at).unwrap_or(self.result.len());
            self.result.insert(at, assign(var, value.clone()));
            self.make_room(at);
            for later in waiting.iter_mut().filter_map(|w| w.at.as_mut()) {
                *later += usize::from(*later >= at);
            }
            if let Some(fold) = self.folds.get_mut(&name) {
                fold.past = Some(Past::WrittenOut {
                    value,
                    until: at + 1,
                });
            }
        }
    }

    // The folded property reads the statement takes, itself or through a value that
    // waited for it.
    fn taken_by(&mut self, stmt: &Statement) -> BTreeSet<String> {
        let mut taken = BTreeSet::new();
        let is_member = |v: &Expression| matches!(v, Expression::Member { .. });
        if !self.values.values().any(is_member) {
            return taken;
        }
        for name in own_reads(stmt) {
            taken.extend(self.carried.get(&name).into_iter().flatten().cloned());
            if self.values.get(&name).is_some_and(is_member) {
                taken.insert(name);
            }
        }
        if let Some((name, _)) = assigned(stmt).filter(|_| !taken.is_empty()) {
            self.carried.insert(name.name.clone(), taken.clone());
        }
        taken
    }

    // The property read folded for `name` is written out after all, and what took it
    // reads the variable: `n = file.name; kept = n; n?.trim()` read the property
    // twice. A read the app makes itself stays: `id = this.next; this.next++`. Returns
    // the first place that took it, where the assignment goes.
    fn read_variable_again(
        &mut self,
        name: &str,
        value: &Expression,
        var: &crate::ir::Var,
    ) -> Option<usize> {
        let taken = &self.folds.get(name)?.taken;
        let mut first: Option<usize> = None;
        for &at in taken {
            let mut found = read_as(&mut self.result[at], value, var);
            for (waiting, v) in &mut self.pending {
                if self.places[waiting.as_str()] == at {
                    found |= read_as_in(v, value, var);
                }
            }
            if found {
                first = Some(first.map_or(at, |f| f.min(at)));
            }
        }
        first
    }

    // A statement was inserted at `at`: every place from there on is one further.
    fn make_room(&mut self, at: usize) {
        for place in self.places.values_mut() {
            *place += usize::from(*place >= at);
        }
        for fold in self.folds.values_mut() {
            fold.at += usize::from(fold.at >= at);
            for place in &mut fold.taken {
                *place += usize::from(*place >= at);
            }
            match &mut fold.past {
                Some(Past::Stale { at: end, .. }) => *end += usize::from(*end >= at),
                Some(Past::WrittenOut { until, .. }) => *until += usize::from(*until > at),
                None => {}
            }
        }
    }

    // The value held up to the statement at `at`, if it was still folded.
    fn set_stale(&mut self, name: &str, at: usize, read_at_end: bool) {
        let Some(value) = self.values.remove(name) else {
            return;
        };
        if let Some(fold) = self.folds.get_mut(name) {
            fold.past = Some(Past::Stale {
                value,
                at,
                read_at_end,
            });
        }
    }

    // The statement itself, or what is left of it.
    fn place(&mut self, stmt: Statement, role: Role) {
        if role == Role::Kept {
            self.emit(stmt);
            return;
        }
        let Some((name, value)) = into_assigned(stmt) else {
            unreachable!("only an assignment has a role");
        };
        match role {
            Role::Once => self.defer(name, value),
            Role::Many => {
                let value = self.substituted(value);
                if is_simple_pure_expr(&value) {
                    self.fold(name, value);
                } else {
                    let mut stmt = assign(name, value);
                    apply_pending_to_stmt(&mut stmt, &mut self.pending);
                    self.result.push(stmt);
                }
            }
            Role::Dead if value.has_side_effects() => {
                let value = self.substituted(value);
                self.result.push(Statement::Expr(value));
            }
            Role::Dead | Role::Kept => {}
        }
    }

    // A folded definition reaches every later use, an assignment to an ordinary
    // variable included: left out there, its definition was gone and
    // `m = _default.mark` read nothing.
    fn emit(&mut self, mut stmt: Statement) {
        apply_pending_to_stmt(&mut stmt, &mut self.pending);
        if !self.values.is_empty() {
            apply_multi_use_to_stmt(&mut stmt, &self.values);
        }
        self.result.push(stmt);
    }

    // The value with what waits for it and what is folded written in.
    fn substituted(&mut self, mut value: Expression) -> Expression {
        let consumed = value.clone();
        substitute_vars_in_expr(&mut value, &self.pending);
        remove_used_from_pending(&consumed, &mut self.pending);
        substitute_vars_in_expr(&mut value, &self.values);
        value
    }

    // A value read once waits for that read.
    fn defer(&mut self, name: crate::ir::Var, value: Expression) {
        let value = self.substituted(value);
        if is_constant_expr(&value) {
            // A constant is folded, so that it reaches nested blocks, but no loop
            // body is substituted into.
            if self.candidates.read_in_loops.contains(name.as_str()) {
                self.result
                    .push(assign(crate::ir::Var::new(name.name), value));
            } else {
                self.fold(name, value);
            }
            return;
        }
        // So is another variable's name, as one read twice is: waiting for its read, it
        // was written out before the first `if` in between.
        let is_name = matches!(
            value,
            Expression::Value(Value::Binding(Binding::Variable(_)))
        );
        if is_name && !self.candidates.read_in_loops.contains(name.as_str()) {
            self.fold(name, value);
            return;
        }
        if value.has_side_effects() && self.pending.values().any(|e| e.has_side_effects()) {
            flush_pending(&mut self.pending, &self.places, &mut self.result);
        }
        self.places.insert(name.name.clone(), self.result.len());
        self.result.push(held());
        self.pending.insert(name, value);
    }

    // The assignment goes: the value is written in at every read.
    fn fold(&mut self, var: crate::ir::Var, value: Expression) {
        let name = var.name.clone();
        let fold = Fold {
            at: self.result.len(),
            call_may_change: reads_changing(&value, self.candidates.changing),
            taken: Vec::new(),
            past: None,
            var,
        };
        self.folds.insert(name.clone(), fold);
        self.values.insert(name, value);
    }

    pub(super) fn finish(mut self) -> Vec<Statement> {
        for (name, fold) in &self.folds {
            if let Some(Past::Stale {
                value,
                at,
                read_at_end: true,
            }) = &fold.past
            {
                let value = BTreeMap::from([(name.clone(), value.clone())]);
                apply_multi_use_to_stmt(&mut self.result[*at], &value);
            }
        }
        flush_pending(&mut self.pending, &self.places, &mut self.result);

        let mut result = std::mem::take(&mut self.result);
        for (i, stmt) in result.iter_mut().enumerate() {
            if has_nested_bodies(stmt) {
                self.candidates.inline_nested(stmt, &self.values_at(i));
            }
        }
        drop_held(&mut result);
        result
    }

    // The folded values a block nested in statement `i` may read.
    fn values_at(&self, i: usize) -> BTreeMap<String, Expression> {
        let current = self
            .values
            .iter()
            .filter(|(name, _)| self.folds.get(*name).is_none_or(|f| f.at <= i));
        let past = self
            .folds
            .iter()
            .filter(|(_, f)| f.at <= i)
            .filter_map(|(name, f)| match f.past.as_ref()? {
                Past::Stale { value, at, .. } => (i < *at).then_some((name, value)),
                Past::WrittenOut { value, until } => (i + 1 < *until).then_some((name, value)),
            });
        current
            .chain(past)
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect()
    }

    // A deferred value only moves past a statement that cannot change what it
    // evaluates to. Before a statement with effects (a call, a store, any nested
    // control flow), everything but a plain constant or name read is written out
    // where it was. A name read is written out before a statement that writes
    // that name anywhere inside it. `r = f.call(x)` was carried across a whole
    // try/catch this way and came out after it.
    fn flush_blocked_by(&mut self, stmt: &Statement, defers: bool) {
        if self.pending.is_empty() {
            return;
        }
        // `apply_pending_to_stmt` substitutes into flat statements only, so a
        // structured statement is where every deferred value gets written out.
        let structured = !matches!(
            stmt,
            Statement::Assign { .. }
                | Statement::Let { .. }
                | Statement::Expr(_)
                | Statement::Return(_)
                | Statement::Throw(_)
                | Statement::Delete { .. }
                | Statement::Comment(_)
        );
        let effects = crate::ir::stmt_has_side_effects(stmt);
        let writes_memory = stmt_may_write_memory(stmt);
        let written = assigned_variable_names(stmt);
        // `currentHook = 1` before `useReducer(...)`: a call carried past the store
        // of a captured variable reads the new value, or overwrites it. The store
        // that takes the call's own result (`seen = new Set()`) runs it first. A
        // property is as open to the call, unless its object is a literal still
        // being filled in: `p.x = x` before `lineTo(p.x, x)`.
        let stores_shared = stores_captured_variable(stmt) || self.fresh.stores_to_shared(stmt);
        let blocked: Vec<crate::ir::Var> = self
            .pending
            .iter()
            .filter(|(name, value)| {
                if structured || written.iter().any(|w| expr_reads_variable(value, w)) {
                    return true;
                }
                if matches!(value, Expression::Value(_)) {
                    return false;
                }
                // A value that runs code keeps its place among the other effects. A
                // value that only reads memory (`a.b.c`) may cross a literal or a
                // plain copy, but not a call or a store, which could change it.
                if value.has_side_effects() {
                    effects || (stores_shared && !stmt_reads_variable(stmt, name.as_str()))
                } else {
                    writes_memory
                }
            })
            .map(|(name, _)| name.clone())
            .collect();
        let mut waiting: Vec<(&crate::ir::Var, &Expression)> = self.pending.iter().collect();
        waiting.sort_by_key(|(name, _)| self.places.get(name.as_str()).copied());
        let mut out: Vec<bool> = waiting.iter().map(|(n, _)| blocked.contains(n)).collect();
        let values: Vec<_> = waiting
            .iter()
            .map(|(n, e)| (Key::Name(n.as_str()), *e))
            .collect();
        let place = Place {
            defers,
            fills_fresh: is_store(stmt) && !self.fresh.stores_to_shared(stmt),
        };
        mark_written_out(stmt, &values, place, self.candidates.changing, &mut out);
        let blocked: Vec<crate::ir::Var> = waiting
            .iter()
            .zip(&out)
            .filter(|(_, out)| **out)
            .map(|((name, _), _)| (*name).clone())
            .collect();
        for name in blocked {
            if let Some((name, value)) = self.pending.remove_entry(name.as_str()) {
                let at = self.places[name.as_str()];
                self.result[at] = assign(name, value);
            }
        }
    }
}

// The variables the statement itself reads, its blocks not included.
fn own_reads(stmt: &Statement) -> BTreeSet<String> {
    let mut reads = BTreeSet::new();
    match stmt {
        Statement::Assign { target, value } => {
            crate::ir::for_each_target_expression(target, &mut |e| add_reads(e, &mut reads));
            add_reads(value, &mut reads);
        }
        Statement::Let { value: e, .. }
        | Statement::Expr(e)
        | Statement::Return(Some(e))
        | Statement::Throw(e)
        | Statement::If { condition: e, .. }
        | Statement::Switch {
            discriminant: e, ..
        }
        | Statement::Delete { target: e, .. } => add_reads(e, &mut reads),
        _ => {}
    }
    reads
}

fn add_reads(expr: &Expression, reads: &mut BTreeSet<String>) {
    use crate::ir::Visitor;
    struct Reads<'r>(&'r mut BTreeSet<String>);
    impl<'a> Visitor<'a> for Reads<'_> {
        fn visit_expression(&mut self, e: &'a Expression) {
            match e {
                Expression::Value(Value::Binding(Binding::Variable(v))) => {
                    self.0.insert(v.name.clone());
                }
                Expression::Function { .. } => {}
                _ => self.walk_expression(e),
            }
        }
    }
    Reads(reads).visit_expression(expr);
}

// The property read `value`, wherever the statement itself makes it (its blocks not
// included), is `var` instead. Returns whether there was one.
fn read_as(stmt: &mut Statement, value: &Expression, var: &crate::ir::Var) -> bool {
    match stmt {
        Statement::Assign { target, value: v } => {
            let mut found = false;
            crate::ir::for_each_target_expression_mut(target, &mut |e| {
                found |= read_as_in(e, value, var);
            });
            read_as_in(v, value, var) || found
        }
        Statement::Let { value: e, .. }
        | Statement::Expr(e)
        | Statement::Return(Some(e))
        | Statement::Throw(e)
        | Statement::If { condition: e, .. }
        | Statement::Switch {
            discriminant: e, ..
        } => read_as_in(e, value, var),
        // `delete a.b` is no read of `a.b`.
        Statement::Delete { target, .. } if target != value => read_as_in(target, value, var),
        _ => false,
    }
}

fn read_as_in(expr: &mut Expression, value: &Expression, var: &crate::ir::Var) -> bool {
    use crate::ir::MutVisitor;
    struct ReadAs<'v> {
        value: &'v Expression,
        var: &'v crate::ir::Var,
        found: bool,
    }
    impl MutVisitor for ReadAs<'_> {
        fn visit_expression(&mut self, e: &mut Expression) {
            if e == self.value {
                *e = Expression::Value(Value::Binding(Binding::Variable(self.var.clone())));
                self.found = true;
                return;
            }
            match e {
                Expression::Function { .. } => {}
                // `a.b(x)` hands `a` to the call, `v(x)` does not.
                Expression::Call { callee, arguments } if **callee == *self.value => {
                    for a in arguments {
                        self.visit_expression(a);
                    }
                }
                _ => self.walk_expression(e),
            }
        }
    }
    let mut r = ReadAs {
        value,
        var,
        found: false,
    };
    r.visit_expression(expr);
    r.found
}

fn apply_multi_use_to_stmt(stmt: &mut Statement, defs: &BTreeMap<String, Expression>) {
    match stmt {
        Statement::Assign { target, value } => {
            apply_multi_use_to_target(target, defs);
            substitute_vars_in_expr(value, defs);
        }
        Statement::Let { value, .. } => {
            substitute_vars_in_expr(value, defs);
        }
        Statement::Expr(e) => substitute_vars_in_expr(e, defs),
        Statement::Return(Some(e)) | Statement::Throw(e) => substitute_vars_in_expr(e, defs),
        // Loop/branch conditions: substitute (safe, these defs are constants /
        // simple pure values). Bodies are handled by the recursion, but loop
        // bodies are intentionally skipped, so doing the condition here ensures a
        // hoisted constant (e.g. a loop bound) still reaches `while (i < 5)`.
        Statement::While { condition, .. } | Statement::DoWhile { condition, .. } => {
            substitute_vars_in_expr(condition, defs);
        }
        Statement::If { condition, .. } => substitute_vars_in_expr(condition, defs),
        Statement::Switch { discriminant, .. } => substitute_vars_in_expr(discriminant, defs),
        Statement::Delete { target, .. } => substitute_vars_in_expr(target, defs),
        _ => {}
    }
}

// Every expression inside the target, a destructuring pattern's included: a
// derived constructor's `const constructResult = this` was folded away while
// `({ ruleId: constructResult.ruleId } = arg0)` kept reading it (516 on
// Discord).
fn apply_multi_use_to_target(target: &mut AssignTarget, defs: &BTreeMap<String, Expression>) {
    crate::ir::for_each_target_expression_mut(target, &mut |e| substitute_vars_in_expr(e, defs));
}
