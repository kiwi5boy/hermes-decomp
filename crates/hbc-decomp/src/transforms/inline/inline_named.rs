// Post-pipeline variable inlining.
//
// After closure resolution and naming, variables are `Variable("tmp")`, `Variable("closure_0")`, etc.
// This pass inlines variables that are assigned once and used once, eliminating temporaries.

use crate::ir::{map_nested_bodies_mut, AssignTarget, Binding, Expression, Statement, Value};
use std::collections::BTreeMap;

use super::cleanup::cleanup_noise;
use super::counting::{
    apply_pending_to_stmt, count_var_defs_uses, flush_pending, remove_used_from_pending,
    substitute_vars_in_expr,
};
use super::eval_order::{
    copy_holds, drop_held, held, is_store, mark_written_out, reads_changing, Changing, Key, Place,
};

// Inline named variables (tmp*, closure_*, etc.) that are assigned once and used once,
// AND eliminate dead assignments (assigned but never read).
// Applied late in the pipeline after all naming passes.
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

pub fn inline_named_variables(stmts: Vec<Statement>) -> Vec<Statement> {
    inline_named_variables_keeping(stmts, &std::collections::HashSet::new(), &|_| false)
}

// The same pass, with `keep` naming the variables that must stay bound
// whatever this body does with them: the slots a nested function reads or
// writes. A module storing `set = new Set()` for its exported `clear()` to
// use had the store reduced to `new Set();` because this body never read it.
pub fn inline_named_variables_keeping(
    stmts: Vec<Statement>,
    keep: &std::collections::HashSet<String>,
    changing: Changing<'_>,
) -> Vec<Statement> {
    let candidates = Candidates::of(&stmts, keep, changing);
    if candidates.is_empty() {
        return stmts;
    }
    // Clean up noise, once: it recurses into every nested body itself. Run at
    // each level of the recursion, it re-cleaned (and deep-copied) each block
    // once per enclosing block, quadratic in nesting depth: Discord's deepest
    // state machines (590 levels) took two minutes each, and this pass most of
    // the bundle's run time.
    cleanup_noise(candidates.inline(stmts, &BTreeMap::new()))
}

// The variables of a whole function that may go, by how they do. A nested block
// uses the same sets (`Candidates::of`).
struct Candidates<'c> {
    // Read once: the value waits for that read.
    once: std::collections::HashSet<String>,
    // Read several times: a value cheap enough is folded into every read.
    many: std::collections::HashSet<String>,
    // Never read: only what the value does is kept.
    dead: std::collections::HashSet<String>,
    read_in_loops: std::collections::HashSet<String>,
    changing: Changing<'c>,
}

// What becomes of a statement's own variable.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Once,
    Many,
    Dead,
    // It stays, or the statement assigns none.
    Kept,
}

impl<'c> Candidates<'c> {
    fn of(
        stmts: &[Statement],
        keep: &std::collections::HashSet<String>,
        changing: Changing<'c>,
    ) -> Self {
        // Phase 1: Count definitions and uses of all variables over the WHOLE
        // function (count_var_defs_uses recurses into nested blocks). The candidate
        // sets are derived once here and reused for nested blocks, recomputing them
        // per-block is unsound: a variable assigned inside an `if` branch but read
        // *after* the `if` has a block-local use count of 0, so it would be wrongly
        // treated as dead and its branch (then the whole `if`) eliminated.
        let mut def_count: BTreeMap<String, usize> = BTreeMap::new();
        let mut use_count: BTreeMap<String, usize> = BTreeMap::new();
        count_var_defs_uses(stmts, &mut def_count, &mut use_count);
        let read_outside = names_read_outside_their_block(stmts);
        let two_variables = names_also_read_as_a_capture(stmts);

        let once: std::collections::HashSet<String> = def_count
            .iter()
            .filter(|(name, &defs)| {
                if defs != 1
                    || !is_inlinable_name(name)
                    || keep.contains(*name)
                    || read_outside.contains(*name)
                    || two_variables.contains_key(*name)
                {
                    return false;
                }
                use_count.get(*name).copied().unwrap_or(0) == 1
            })
            .map(|(name, _)| name.clone())
            .collect();

        // A loop body is not substituted into (`inline_nested`), but a
        // multi-use definition is dropped once folded: read in a loop, the read
        // was left with nothing defining it (`Object.defineProperty(obj1, …)` in
        // the loop of a constructor whose `obj1 = this` went).
        let read_in_loops = names_read_in_loops(stmts);
        let many: std::collections::HashSet<String> = def_count
            .iter()
            .filter(|(name, &defs)| {
                if defs != 1
                    || !is_inlinable_name(name)
                    || keep.contains(*name)
                    || read_in_loops.contains(*name)
                    || read_outside.contains(*name)
                    || two_variables.contains_key(*name)
                {
                    return false;
                }
                let uses = use_count.get(*name).copied().unwrap_or(0);
                // Allow more multi-use pure inlines (cheap member chains / consts).
                uses > 1 && uses <= 48
            })
            .map(|(name, _)| name.clone())
            .collect();

        // A global loaded into a local of its name, and every read of it printed as
        // the global: the load says nothing.
        let global_loads = loads_of_its_own_global(stmts);
        let dead: std::collections::HashSet<String> = def_count
            .iter()
            .filter(|(name, &defs)| {
                defs >= 1
                    && (use_count.get(*name).copied().unwrap_or(0) == 0
                        || two_variables.get(*name) == Some(&false))
                    && (is_dead_inlinable_name(name) || global_loads.get(*name) == Some(&defs))
                    && !keep.contains(*name)
            })
            .map(|(name, _)| name.clone())
            .collect();

        Self {
            once,
            many,
            dead,
            read_in_loops,
            changing,
        }
    }

    fn is_empty(&self) -> bool {
        self.once.is_empty() && self.many.is_empty() && self.dead.is_empty()
    }

    fn role(&self, stmt: &Statement) -> Role {
        let Some((name, value)) = assigned(stmt) else {
            return Role::Kept;
        };
        // A function may be read through a closure slot, so it always stays.
        if matches!(value, Expression::Function { .. }) {
            Role::Kept
        } else if self.once.contains(name.as_str())
            && !crate::transforms::builtins::is_object_rest(value)
        {
            Role::Once
        } else if self.many.contains(name.as_str()) {
            Role::Many
        } else if self.dead.contains(name.as_str()) {
            Role::Dead
        } else {
            Role::Kept
        }
    }

    // Whether the statement may leave its place, for one of its reads or for good.
    fn may_go(&self, stmt: &Statement) -> bool {
        assigned(stmt).is_some_and(|(name, value)| {
            self.once.contains(name.as_str())
                || self.dead.contains(name.as_str())
                || self.many.contains(name.as_str()) && is_simple_pure_expr(value)
        })
    }

    // One block. `inherited` holds the definitions the blocks around it folded
    // away in front of it: without them `length = arr.length` vanished from the
    // outer block while the `else if (1 === length)` chain nested inside it kept
    // reading the name.
    fn inline(
        &self,
        stmts: Vec<Statement>,
        inherited: &BTreeMap<String, Expression>,
    ) -> Vec<Statement> {
        if self.is_empty() {
            return stmts;
        }
        let mut block = Block::new(self, inherited);
        for stmt in stmts {
            block.step(stmt);
        }
        block.finish()
    }

    // The blocks inside a statement, EXCEPT loop bodies (`has_nested_bodies`).
    // Inlining inside a loop from isolated def/use counts is unsound: a
    // loop-carried variable defined in the body but read in the condition or after
    // the loop (via the back-edge) looks dead/single-use locally and would be wrongly
    // eliminated (e.g. `sum = sum + i` dropped).
    fn inline_nested(&self, stmt: &mut Statement, inherited: &BTreeMap<String, Expression>) {
        map_nested_bodies_mut(stmt, |body| self.inline(body, inherited));
    }
}

// The variable a statement assigns or declares, with its value.
fn assigned(stmt: &Statement) -> Option<(&crate::ir::Var, &Expression)> {
    match stmt {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(name)),
            value,
        }
        | Statement::Let { name, value, .. } => Some((name, value)),
        _ => None,
    }
}

fn into_assigned(stmt: Statement) -> Option<(crate::ir::Var, Expression)> {
    match stmt {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(name)),
            value,
        }
        | Statement::Let { name, value, .. } => Some((name, value)),
        _ => None,
    }
}

fn assign(name: crate::ir::Var, value: Expression) -> Statement {
    Statement::Assign {
        target: AssignTarget::Binding(Binding::Variable(name)),
        value,
    }
}

// A definition one block folded into its reads.
struct Fold {
    var: crate::ir::Var,
    // Where in `Block::result` it was: a nested block only sees those in front of it.
    at: usize,
    // It reads a variable a call may set.
    call_may_change: bool,
    // The variable the folded property read was copied to. If the read is written out
    // later all the same, it goes in front of that copy: `n = file.name; kept = n;
    // n?.trim()` read the property twice.
    copied_to: Option<String>,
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
struct Block<'c> {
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
    fresh: FreshLiterals,
}

impl<'c> Block<'c> {
    fn new(candidates: &'c Candidates<'c>, inherited: &BTreeMap<String, Expression>) -> Self {
        Self {
            candidates,
            result: Vec::new(),
            values: inherited.clone(),
            folds: BTreeMap::new(),
            pending: BTreeMap::new(),
            places: BTreeMap::new(),
            fresh: FreshLiterals::default(),
        }
    }

    fn step(&mut self, stmt: Statement) {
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
        self.place(stmt, role);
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
            let copy = fold
                .copied_to
                .as_ref()
                .and_then(|to| copy_reads(&mut self.result, fold.at, to, &value, &var));
            let at = copy.or(at).unwrap_or(self.result.len());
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

    // A statement was inserted at `at`: every place from there on is one further.
    fn make_room(&mut self, at: usize) {
        for place in self.places.values_mut() {
            *place += usize::from(*place >= at);
        }
        for fold in self.folds.values_mut() {
            fold.at += usize::from(fold.at >= at);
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
            self.note_copy(&stmt);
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

    fn note_copy(&mut self, stmt: &Statement) {
        if let Some((name, Expression::Value(Value::Binding(Binding::Variable(v))))) =
            assigned(stmt)
        {
            if matches!(self.values.get(&v.name), Some(Expression::Member { .. })) {
                if let Some(fold) = self.folds.get_mut(&v.name) {
                    fold.copied_to = Some(name.name.clone());
                }
            }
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
            copied_to: None,
            past: None,
            var,
        };
        self.folds.insert(name.clone(), fold);
        self.values.insert(name, value);
    }

    fn finish(mut self) -> Vec<Statement> {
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

// Names `stmts` defines as a local and also reads as an environment slot it
// never writes: a capture the naming spelled like the local. The definition is
// not that read's value (webidl's `str = "is not "` beside the enclosing
// `str`, "a" or "an", printed "is not is not  Int8Array object"). Each with
// whether anything reads the local itself.
fn names_also_read_as_a_capture(stmts: &[Statement]) -> BTreeMap<String, bool> {
    use crate::ir::{Var, Visitor};
    use std::collections::HashSet;
    #[derive(Default)]
    struct Scan<'a> {
        locals: HashSet<&'a str>,
        slots_written: HashSet<&'a str>,
        slots_read: HashSet<&'a str>,
        locals_read: HashSet<&'a str>,
    }
    impl<'a> Scan<'a> {
        fn written(&mut self, v: &'a Var) {
            if v.slot.is_some() {
                self.slots_written.insert(&v.name);
            } else if v.local.is_some() {
                self.locals.insert(&v.name);
            }
        }
    }
    impl<'a> Visitor<'a> for Scan<'a> {
        fn visit_statement(&mut self, s: &'a Statement) {
            if let Some(v) = s.declared_var() {
                self.written(v);
            }
            self.walk_statement(s);
        }
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                self.written(v);
            }
            self.walk_assign_target(t);
        }
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                if v.slot.is_some() {
                    self.slots_read.insert(&v.name);
                } else {
                    self.locals_read.insert(&v.name);
                }
            }
            self.walk_expression(e);
        }
    }
    let mut scan = Scan::default();
    for s in stmts {
        scan.visit_statement(s);
    }
    scan.slots_read
        .into_iter()
        .filter(|n| scan.locals.contains(n) && !scan.slots_written.contains(n))
        .map(|n| (n.to_string(), scan.locals_read.contains(n)))
        .collect()
}

// How often each local is given the global of its own name (`define =
// globalThis.define`). Not one that is all an `if` arm holds: the app tests for
// it, and the test would go with the arm.
fn loads_of_its_own_global(stmts: &[Statement]) -> BTreeMap<String, usize> {
    use crate::ir::{PropertyKey, Visitor};
    fn loaded(s: &Statement) -> Option<&str> {
        let (Statement::Let { name, value, .. }
        | Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(name)),
            value,
        }) = s
        else {
            return None;
        };
        let Expression::Member {
            object,
            property: PropertyKey::Ident(p),
            ..
        } = value
        else {
            return None;
        };
        (name.slot.is_none()
            && *p == name.name
            && matches!(**object, Expression::Value(Value::Global)))
        .then_some(p)
    }
    #[derive(Default)]
    struct Loads {
        count: BTreeMap<String, usize>,
        whole_arm: Vec<String>,
    }
    impl<'a> Visitor<'a> for Loads {
        fn visit_statement(&mut self, s: &'a Statement) {
            if let Some(p) = loaded(s) {
                *self.count.entry(p.to_string()).or_default() += 1;
            }
            if let Statement::If {
                then_body,
                else_body,
                ..
            } = s
            {
                for arm in [then_body, else_body] {
                    if arm.iter().all(|s| loaded(s).is_some()) {
                        self.whole_arm
                            .extend(arm.iter().filter_map(loaded).map(String::from));
                    }
                }
            }
            self.walk_statement(s);
        }
    }
    let mut l = Loads::default();
    for s in stmts {
        l.visit_statement(s);
    }
    for name in &l.whole_arm {
        l.count.remove(name);
    }
    l.count
}

// Names defined inside a nested block and read outside the statement holding it.
// A block folds its definitions for itself and what it nests, so nothing defined
// such a read once the definition went (`if (c) { tmp = 5; } f(tmp, tmp)`).
fn names_read_outside_their_block(stmts: &[Statement]) -> std::collections::HashSet<String> {
    use crate::ir::Visitor;
    use std::collections::HashMap;
    #[derive(Default)]
    struct Scan<'a> {
        at: usize,
        // The statements with nested bodies around this point, and where each
        // of all those met starts and ends.
        around: Vec<usize>,
        spans: Vec<(usize, usize)>,
        defs: Vec<(&'a str, usize)>,
        // First and last read of each name.
        reads: HashMap<&'a str, (usize, usize)>,
    }
    impl<'a> Scan<'a> {
        fn def(&mut self, name: &'a str) {
            if let Some(&block) = self.around.last() {
                self.defs.push((name, block));
            }
        }
    }
    impl<'a> Visitor<'a> for Scan<'a> {
        fn visit_statement(&mut self, s: &'a Statement) {
            self.at += 1;
            if let Statement::Let { name, .. } = s {
                self.def(&name.name);
            }
            if has_nested_bodies(s) {
                let id = self.spans.len();
                self.spans.push((self.at, usize::MAX));
                self.around.push(id);
                self.walk_statement(s);
                self.around.pop();
                self.spans[id].1 = self.at;
            } else {
                self.walk_statement(s);
            }
        }
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                self.def(&v.name);
            }
            self.walk_assign_target(t);
        }
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                let at = self.at;
                let r = self.reads.entry(v.name.as_str()).or_insert((at, at));
                r.1 = at;
            }
            if !matches!(e, Expression::Function { .. }) {
                self.walk_expression(e);
            }
        }
    }
    let mut scan = Scan::default();
    for s in stmts {
        scan.visit_statement(s);
    }
    scan.defs
        .iter()
        .filter(|(name, block)| {
            let (start, end) = scan.spans[*block];
            scan.reads
                .get(name)
                .is_some_and(|&(first, last)| first < start || last > end)
        })
        .map(|(name, _)| (*name).to_string())
        .collect()
}

fn has_nested_bodies(stmt: &Statement) -> bool {
    matches!(
        stmt,
        Statement::If { .. }
            | Statement::TryCatch { .. }
            | Statement::Switch { .. }
            | Statement::Block(_)
    )
}

// Check if an expression is a simple constant (integer, string, bool, null, undefined).
fn is_constant_expr(expr: &Expression) -> bool {
    matches!(expr, Expression::Value(Value::Constant(_)))
}

// Whether a flat statement can change what a property read evaluates to: it
// calls something, constructs something, stores into a property or index,
// deletes one, or suspends. An array or object literal with no call inside
// does none of that, even though it counts as an effect elsewhere.
fn stmt_may_write_memory(stmt: &Statement) -> bool {
    use crate::ir::Visitor;
    if matches!(stmt, Statement::Delete { .. }) {
        return true;
    }
    let mut c = MayWrite(false);
    c.visit_statement(stmt);
    c.0
}

struct MayWrite(bool);
impl<'a> crate::ir::Visitor<'a> for MayWrite {
    fn visit_expression(&mut self, e: &'a Expression) {
        if matches!(
            e,
            Expression::Call { .. }
                | Expression::New { .. }
                | Expression::Assignment { .. }
                | Expression::Await(_)
                | Expression::Yield { .. }
                | Expression::Unknown { .. }
                | Expression::Unary {
                    op: crate::ir::UnaryOp::Delete,
                    ..
                }
        ) {
            self.0 = true;
        }
        self.walk_expression(e);
    }
    fn visit_assign_target(&mut self, target: &'a AssignTarget) {
        if !matches!(target, AssignTarget::Binding(_)) {
            self.0 = true;
        }
        self.walk_assign_target(target);
    }
}

fn assigned_variable_names(stmt: &Statement) -> Vec<String> {
    use crate::ir::Visitor;
    struct C(Vec<String>);
    impl<'a> Visitor<'a> for C {
        fn visit_assign_target(&mut self, target: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(name)) = target {
                self.0.push(name.name.clone());
            }
            self.walk_assign_target(target);
        }
        fn visit_binding_def(&mut self, name: &'a str) {
            self.0.push(name.to_string());
        }
    }
    let mut c = C(Vec::new());
    c.visit_statement(stmt);
    c.0
}

// Variables holding an object or array literal that nothing else has seen yet
// (`crate::ir::FreshObjects`, for names).
#[derive(Default)]
pub(crate) struct FreshLiterals(std::collections::HashSet<String>);

impl FreshLiterals {
    pub(crate) fn stores_to_shared(&self, stmt: &Statement) -> bool {
        let Statement::Assign {
            target: AssignTarget::Member { object, .. } | AssignTarget::Index { object, .. },
            ..
        } = stmt
        else {
            return matches!(stmt, Statement::Delete { .. });
        };
        !matches!(object, Expression::Value(Value::Binding(Binding::Variable(v))) if self.0.contains(&v.name))
    }

    pub(crate) fn step(&mut self, stmt: &Statement) {
        use crate::ir::Visitor;
        struct Escapes<'f>(&'f mut std::collections::HashSet<String>);
        impl<'a> Visitor<'a> for Escapes<'_> {
            fn visit_expression(&mut self, e: &'a Expression) {
                if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                    self.0.remove(&v.name);
                }
                self.walk_expression(e);
            }
            fn visit_assign_target(&mut self, target: &'a AssignTarget) {
                if let AssignTarget::Binding(Binding::Variable(v)) = target {
                    self.0.remove(&v.name);
                }
                self.walk_assign_target(target);
            }
        }
        let (name, value) = match stmt {
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(v)),
                value,
            } => (v, value),
            Statement::Let { name, value, .. } => (name, value),
            Statement::Assign { target, value } if !self.stores_to_shared(stmt) => {
                let mut escapes = Escapes(&mut self.0);
                escapes.visit_expression(value);
                if let AssignTarget::Index { key, .. } = target {
                    escapes.visit_expression(key);
                }
                return;
            }
            other => return Escapes(&mut self.0).visit_statement(other),
        };
        Escapes(&mut self.0).visit_expression(value);
        let literal = matches!(value, Expression::Object { .. } | Expression::Array { .. });
        if literal && name.slot.is_none() {
            self.0.insert(name.name.clone());
        } else {
            self.0.remove(&name.name);
        }
    }
}

// Whether a statement assigns a variable that closures share: any call may
// read or write it.
pub(super) fn stores_captured_variable(stmt: &Statement) -> bool {
    use crate::ir::Visitor;
    struct C(bool);
    impl<'a> Visitor<'a> for C {
        fn visit_assign_target(&mut self, target: &'a AssignTarget) {
            if let AssignTarget::Binding(b) = target {
                self.0 |= match b {
                    Binding::Variable(v) => v.slot.is_some(),
                    Binding::ClosureVar { .. } => true,
                    Binding::Register(_) => false,
                };
            }
            self.walk_assign_target(target);
        }
    }
    let mut c = C(matches!(stmt, Statement::Let { name, .. } if name.slot.is_some()));
    c.visit_statement(stmt);
    c.0
}

fn stmt_reads_variable(stmt: &Statement, name: &str) -> bool {
    use crate::ir::Visitor;
    struct C<'n>(&'n str, bool);
    impl<'a> Visitor<'a> for C<'_> {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(n))) = e {
                if n == self.0 {
                    self.1 = true;
                }
            }
            self.walk_expression(e);
        }
    }
    let mut c = C(name, false);
    c.visit_statement(stmt);
    c.1
}

fn reads_property(expr: &Expression) -> bool {
    use crate::ir::Visitor;
    struct C(bool);
    impl<'a> Visitor<'a> for C {
        fn visit_expression(&mut self, e: &'a Expression) {
            if matches!(e, Expression::Member { .. }) {
                self.0 = true;
            }
            self.walk_expression(e);
        }
    }
    let mut c = C(false);
    c.visit_expression(expr);
    c.0
}

fn expr_reads_variable(expr: &Expression, name: &str) -> bool {
    use crate::ir::Visitor;
    struct C<'n>(&'n str, bool);
    impl<'a> Visitor<'a> for C<'_> {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(n))) = e {
                if n == self.0 {
                    self.1 = true;
                }
            }
            self.walk_expression(e);
        }
    }
    let mut c = C(name, false);
    c.visit_expression(expr);
    c.1
}

// The variable `to`, given the property read folded for `name`, reads `name` instead.
// Returns where: `name` is assigned in front of it.
fn copy_reads(
    result: &mut [Statement],
    from: usize,
    to: &str,
    value: &Expression,
    name: &crate::ir::Var,
) -> Option<usize> {
    let at = (from..result.len()).find(|i| match &result[*i] {
        Statement::Let {
            name: n, value: v, ..
        }
        | Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(n)),
            value: v,
        } => n == to && v == value,
        _ => false,
    })?;
    if let Statement::Let { value: v, .. } | Statement::Assign { value: v, .. } = &mut result[at] {
        *v = Expression::Value(Value::Binding(Binding::Variable(name.clone())));
    }
    Some(at)
}

// Variables read inside a loop, its header included, but not in a `while` or
// `do … while` condition: those are substituted (`apply_multi_use_to_stmt`).
fn names_read_in_loops(stmts: &[Statement]) -> std::collections::HashSet<String> {
    struct Reads<'o>(&'o mut std::collections::HashSet<String>);
    impl<'a> crate::ir::Visitor<'a> for Reads<'_> {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(n))) = e {
                self.0.insert(n.name.clone());
            }
            self.walk_expression(e);
        }
    }
    fn walk(stmts: &[Statement], out: &mut std::collections::HashSet<String>) {
        for s in stmts {
            match s {
                Statement::While { body, .. } | Statement::DoWhile { body, .. } => {
                    for b in body {
                        crate::ir::Visitor::visit_statement(&mut Reads(out), b);
                    }
                }
                Statement::For { .. } | Statement::ForIn { .. } | Statement::ForOf { .. } => {
                    crate::ir::Visitor::visit_statement(&mut Reads(out), s);
                }
                _ => crate::ir::for_each_nested_body(s, &mut |b| walk(b, out)),
            }
        }
    }
    let mut out = std::collections::HashSet::new();
    walk(stmts, &mut out);
    out
}

// Check if an expression is simple and pure (safe to duplicate for multi-use inlining).
fn is_simple_pure_expr(expr: &Expression) -> bool {
    is_simple_pure_expr_depth(expr, 0) || is_test_of_locals(expr)
}

// `method === "GET"`, `!found`, `typeof f`: it asks no object for anything, and says more
// in each place it is read than the name of a variable would.
fn is_test_of_locals(expr: &Expression) -> bool {
    use crate::ir::{BinaryOp, UnaryOp};
    match expr {
        Expression::Value(
            Value::Binding(Binding::Variable(_)) | Value::Parameter(_) | Value::Constant(_),
        ) => true,
        Expression::Unary {
            op: UnaryOp::Not | UnaryOp::TypeOf,
            operand,
        } => is_test_of_locals(operand),
        Expression::Binary {
            op: BinaryOp::StrictEq | BinaryOp::StrictNeq | BinaryOp::Eq | BinaryOp::Neq,
            left,
            right,
        } => is_test_of_locals(left) && is_test_of_locals(right),
        _ => false,
    }
}

fn is_simple_pure_expr_depth(expr: &Expression, depth: u8) -> bool {
    if depth > 4 {
        return false;
    }
    match expr {
        Expression::Value(Value::Binding(Binding::Variable(_)))
        | Expression::Value(Value::Parameter(_))
        | Expression::Value(Value::Constant(_))
        | Expression::Value(Value::Global)
        | Expression::Value(Value::This)
        | Expression::Value(Value::NewTarget)
        | Expression::Value(Value::Super) => true,
        // Member / index chains: a.b.c, a[0]
        Expression::Member {
            object, property, ..
        } => {
            is_simple_pure_expr_depth(object, depth + 1)
                && match property {
                    crate::ir::PropertyKey::Computed(k) => is_simple_pure_expr_depth(k, depth + 1),
                    _ => true,
                }
        }
        // `-1`, `!0`. Any other operator is work, which the app did once and every read of
        // the variable would do again: `h = o["a" + k]`, `sum = lo + x >>> 0`. `+n` is what
        // `n++` reads.
        Expression::Unary { op, operand } => {
            *op != crate::ir::UnaryOp::Delete
                && (matches!(operand.as_ref(), Expression::Value(Value::Constant(_)))
                    || matches!(op, crate::ir::UnaryOp::Plus | crate::ir::UnaryOp::Numeric)
                        && is_simple_pure_expr_depth(operand, depth + 1))
        }
        _ => false,
    }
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

// Shared list of generic register role prefixes (from register naming analysis).
// A name matching "prefix" or "prefixN" (e.g., "obj", "obj2") is generic.
const GENERIC_ROLE_PREFIXES: &[&str] = &[
    "num", "str", "obj", "fn", "arr", "bool", "length", "iter", "promise", "date", "err", "map",
    "set", "key", "val", "idx", "ref", "flag",
];

// Prefixes for intermediate wrapper variables generated by Babel/bundlers.
const WRAPPER_PREFIXES: &[&str] = &["_default", "_interop", "_extends"];

// Suffixes for intermediate computed values.
const INTERMEDIATE_SUFFIXES: &[&str] = &[
    "Result", "Return", "Promise", "Callback", "Handler", "Wrapper",
];

fn is_tmp_or_register(name: &str) -> bool {
    // tmp, tmp2, tmp3, ...
    if name == "tmp"
        || name
            .strip_prefix("tmp")
            .is_some_and(|s| s.chars().all(|c| c.is_ascii_digit()))
    {
        return true;
    }
    // r0, r1, ...
    if name
        .strip_prefix('r')
        .is_some_and(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()))
    {
        return true;
    }
    false
}

fn is_generic_role_name(name: &str) -> bool {
    for prefix in GENERIC_ROLE_PREFIXES {
        if name == *prefix
            || name
                .strip_prefix(prefix)
                .is_some_and(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()))
        {
            return true;
        }
    }
    false
}

fn is_wrapper_or_intermediate(name: &str) -> bool {
    if WRAPPER_PREFIXES.iter().any(|p| name.starts_with(p)) {
        return true;
    }
    for suffix in INTERMEDIATE_SUFFIXES {
        if name.ends_with(suffix) || name.contains(suffix) {
            return true;
        }
    }
    false
}

// More restrictive than `is_inlinable_name` -- excludes closure_* since they are
// accessed from other scopes via the closure environment.
pub fn is_dead_inlinable_name(name: &str) -> bool {
    is_tmp_or_register(name) || is_generic_role_name(name) || is_wrapper_or_intermediate(name)
    // Do NOT include closure_* -- they may be read from other function scopes
}

// Check if a variable name is a candidate for inlining (temporary/generic names only).
pub(super) fn is_inlinable_name(name: &str) -> bool {
    // NOTE: `closure_N` is deliberately excluded (as in `is_dead_inlinable_name`).
    // A resolved closure variable is shared with other function scopes; inlining
    // its value within one scope drops the binding the other scope still reads
    // (e.g. a captured counter `closure_0 += 1` mutated inside a returned closure).
    is_tmp_or_register(name) || is_generic_role_name(name) || is_wrapper_or_intermediate(name)
}

#[cfg(test)]
mod pending_order_tests {
    use super::inline_named_variables;
    use crate::ir::{AssignTarget, Binding, Constant, Expression, Statement, Value};

    fn var(name: &str) -> Expression {
        Expression::Value(Value::Binding(Binding::Variable(name.into())))
    }

    fn assign(name: &str, value: Expression) -> Statement {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(name.into())),
            value,
        }
    }

    fn call(callee: &str) -> Expression {
        Expression::Call {
            callee: Box::new(var(callee)),
            arguments: vec![],
        }
    }

    // An unread load of a global goes, but not when an `if` tests for it alone.
    #[test]
    fn an_unread_global_load_goes_unless_it_is_a_whole_arm() {
        let load = || {
            assign(
                "define",
                Expression::Member {
                    object: Box::new(Expression::Value(Value::Global)),
                    property: crate::ir::PropertyKey::Ident("define".into()),
                    optional: false,
                },
            )
        };
        assert!(inline_named_variables(vec![load()]).is_empty());
        let tested = vec![Statement::If {
            condition: var("a"),
            then_body: vec![load()],
            else_body: vec![],
        }];
        assert_eq!(inline_named_variables(tested.clone()), tested);
    }

    #[test]
    fn a_call_is_not_carried_across_a_try() {
        // tmp = f(); try { g() } catch {}; if (tmp) {}
        let stmts = vec![
            assign("tmp", call("f")),
            Statement::TryCatch {
                try_body: vec![Statement::Expr(call("g"))],
                catch_param: None,
                catch_body: vec![],
                finally_body: vec![],
            },
            Statement::If {
                condition: var("tmp"),
                then_body: vec![],
                else_body: vec![],
            },
        ];
        let out = inline_named_variables(stmts);
        assert!(
            matches!(&out[0], Statement::Assign { value, .. } if *value == call("f")),
            "the call stays before the try: {out:?}"
        );
        assert!(matches!(&out[1], Statement::TryCatch { .. }));
    }

    #[test]
    fn a_value_folded_into_another_deferred_value_is_emitted_once() {
        // tmp = f(); tmp2 = tmp + 1; return tmp2
        let stmts = vec![
            assign("tmp", call("f")),
            assign(
                "tmp2",
                Expression::binary(
                    crate::ir::BinaryOp::Add,
                    var("tmp"),
                    Expression::constant(Constant::Integer(1)),
                ),
            ),
            Statement::Return(Some(var("tmp2"))),
        ];
        let out = inline_named_variables(stmts);
        let rendered: Vec<String> = out.iter().map(|s| s.to_string()).collect();
        let calls = rendered.iter().filter(|s| s.contains("f()")).count();
        assert_eq!(calls, 1, "f() rendered once: {rendered:?}");
    }
}

#[cfg(test)]
mod folded_definitions {
    use super::*;
    use crate::ir::{Binding, Value, Visitor};

    fn v(n: &str) -> Expression {
        Expression::Value(Value::Binding(Binding::Variable(n.into())))
    }

    fn set(n: &str, e: Expression) -> Statement {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(n.into())),
            value: e,
        }
    }

    #[test]
    fn a_folded_definition_reaches_an_ordinary_assignment() {
        // `_default` is folded into its two uses; `m` and `r` are ordinary
        // variables. The fold reached neither, and the definition was gone.
        let stmts = vec![
            set("_default", Expression::member(v("N"), "default")),
            set("m", Expression::member(v("_default"), "mark")),
            set(
                "r",
                Expression::Call {
                    callee: Box::new(Expression::member(v("m"), "call")),
                    arguments: vec![v("_default"), v("x")],
                },
            ),
            Statement::Return(Some(v("r"))),
        ];
        let out = inline_named_variables_keeping(stmts, &Default::default(), &|_| false);
        struct Reads(bool);
        impl<'a> Visitor<'a> for Reads {
            fn visit_expression(&mut self, e: &'a Expression) {
                if matches!(e, Expression::Value(Value::Binding(Binding::Variable(n))) if n.name == "_default")
                {
                    self.0 = true;
                }
                self.walk_expression(e);
            }
        }
        let mut reads = Reads(false);
        for s in &out {
            reads.visit_statement(s);
        }
        assert!(!reads.0, "a use of the folded `_default` is left: {out:?}");
    }

    #[test]
    fn a_folded_definition_reaches_a_destructuring_target() {
        // `({ ruleId: constructResult.ruleId } = arg0)` after
        // `constructResult = this`.
        let stmts = vec![
            set("constructResult", Expression::Value(Value::This)),
            Statement::Assign {
                target: AssignTarget::DestructuringObject(vec![(
                    "ruleId".to_string(),
                    AssignTarget::Member {
                        object: v("constructResult"),
                        property: "ruleId".into(),
                    },
                    None,
                )]),
                value: v("arg0"),
            },
            Statement::Expr(v("constructResult")),
        ];
        let out = inline_named_variables_keeping(stmts, &Default::default(), &|_| false);
        let text: Vec<String> = out.iter().map(|s| s.to_string()).collect();
        assert!(
            out.iter().any(|s| matches!(
                s,
                Statement::Assign {
                    target: AssignTarget::Binding(_),
                    ..
                }
            )) || !text.iter().any(|t| t.contains("constructResult")),
            "constructResult read without its definition: {text:?}"
        );
    }

    #[test]
    fn a_definition_a_loop_reads_stays() {
        // `obj1 = this; f(obj1); do { g(obj1); } while (c); obj1.x = 1;`
        let call = |f: &str| {
            Statement::Expr(Expression::Call {
                callee: Box::new(v(f)),
                arguments: vec![v("obj1")],
            })
        };
        let stmts = vec![
            set("obj1", Expression::Value(Value::This)),
            call("f"),
            Statement::DoWhile {
                body: vec![call("g")],
                condition: v("c"),
            },
            call("h"),
        ];
        let out = inline_named_variables_keeping(stmts, &Default::default(), &|_| false);
        let text: Vec<String> = out.iter().map(|s| s.to_string()).collect();
        let defined = out.iter().any(|s| {
            matches!(s, Statement::Assign { target: AssignTarget::Binding(Binding::Variable(n)), .. }
                if n.as_str() == "obj1")
        });
        assert!(
            defined,
            "obj1 read in the loop without its definition: {text:?}"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::Constant;

    fn var(n: &str) -> Expression {
        Expression::Value(Value::Binding(Binding::Variable(n.into())))
    }
    fn set(n: &str, value: Expression) -> Statement {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(n.into())),
            value,
        }
    }
    fn when(c: &str, then_body: Vec<Statement>) -> Statement {
        Statement::If {
            condition: var(c),
            then_body,
            else_body: vec![],
        }
    }

    // [tmp5, closure_5] = pair; if (tmp5) { tmp5 = obj; } o = tmp5
    #[test]
    fn a_destructured_target_is_a_definition() {
        let target = |n: &str| Some((AssignTarget::Binding(Binding::Variable(n.into())), None));
        let stmts = vec![
            Statement::Assign {
                target: AssignTarget::DestructuringArray(vec![target("tmp5"), target("other")]),
                value: var("pair"),
            },
            when("tmp5", vec![set("tmp5", var("obj"))]),
            Statement::Return(Some(var("tmp5"))),
        ];
        assert_eq!(inline_named_variables(stmts.clone()), stmts);
    }

    // if (c) { tmp = 5; } return tmp
    #[test]
    fn a_definition_read_past_its_block_stays() {
        let five = Expression::constant(Constant::Integer(5));
        let stmts = vec![
            when("c", vec![set("tmp", five)]),
            Statement::Return(Some(var("tmp"))),
        ];
        assert_eq!(inline_named_variables(stmts.clone()), stmts);
    }

    // tmp(local) = 5; return tmp(slot of an enclosing function)
    #[test]
    fn a_local_is_not_inlined_into_a_capture_of_its_name() {
        let five = Expression::constant(Constant::Integer(5));
        let mut local = crate::ir::Var::from("tmp");
        local.local = Some(crate::ir::LocalRef {
            function: 3,
            reg: 10005,
        });
        let mut capture = crate::ir::Var::from("tmp");
        capture.slot = Some(crate::ir::SlotRef { owner: 1, slot: 0 });
        let stmts = vec![
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(local)),
                value: five,
            },
            Statement::Return(Some(Expression::Value(Value::Binding(Binding::Variable(
                capture,
            ))))),
        ];
        // Nothing reads the local: it goes, and the capture stays.
        assert_eq!(inline_named_variables(stmts.clone()), stmts[1..]);
    }
}
