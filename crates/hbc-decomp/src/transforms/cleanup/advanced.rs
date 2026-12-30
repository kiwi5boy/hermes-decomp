// Advanced cleanup transformations.
//
// This module provides more aggressive cleanup passes to improve code quality:
// 1. **Redundant Assignment Elimination**: `x = y; x = z;` -> `x = z;` (if `x` unused in `z`).
// 2. **Inline Single-Use Temporaries**: `t = expr; use(t);` -> `use(expr);` (avoids clutter).
// 3. **Dead Assignment Elimination**: `x = expr;` where `x` is never read -> remove (if no side effects).
//
// Refactored to use Visitor pattern.

use crate::ir::{
    is_simple_value, AssignTarget, Binding, Constant, Expression, MutVisitor, Statement, Value,
    Visitor,
};
use std::collections::{BTreeMap, HashSet};

// Apply advanced cleanup transformations.
pub fn cleanup_advanced(stmts: Vec<Statement>) -> Vec<Statement> {
    let mut stmts = stmts;

    // Pass 1: Remove redundant consecutive assignments to same register
    remove_redundant_assignments(&mut stmts);

    // Pass 2: Inline single-use temporaries
    inline_single_use(&mut stmts);

    // Pass 3: Remove dead assignments (assigned but never read)
    remove_dead_assignments(&mut stmts);

    // Pass 4: Remove dead `register = undefined` GC-clears (position-aware)
    stmts = remove_dead_undefined_clears(stmts);

    stmts
}

// Remove `r = undefined` clears that Hermes emits to release a register once it
// is dead. These are safe to drop when `r` is not read in the statements that
// follow, and leaving them in is actively harmful: when register naming later
// collapses `r` and a saved copy of its value onto the same name, the clear
// shadows the live value (e.g. `tmp = sum; sum = undefined; print(tmp)` renders
// as `sum = undefined; print(sum)` → prints `undefined`). Only register targets
// holding the literal `undefined` are touched; user `x = undefined` (Variable
// target) and any register read later are preserved.
fn remove_dead_undefined_clears(stmts: Vec<Statement>) -> Vec<Statement> {
    clears_in(stmts, &HashSet::new())
}

// `live_after`: the registers read after this list ends, in the lists around it
// (and, inside a loop, by the loop itself on its next pass). Looking only at the
// rest of the list dropped a clear in a branch that the code after the branch
// reads: `if (n.done) { it = undefined; } ... if (it === undefined)`, where the
// clear is `IteratorNext`'s own write (`expand_iterator_steps`).
fn clears_in(stmts: Vec<Statement>, live_after: &HashSet<u32>) -> Vec<Statement> {
    // Walked from the end, `live` is what is read after the statement at hand.
    let mut live = live_after.clone();
    let mut kept: Vec<Statement> = Vec::with_capacity(stmts.len());
    for stmt in stmts.into_iter().rev() {
        if let Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(r)),
            value: Expression::Value(Value::Constant(Constant::Undefined)),
        } = &stmt
        {
            if !live.contains(r) {
                continue;
            }
        }
        let reads = registers_read(&stmt);
        let stmt = recurse_undefined_clears(stmt, &live, &reads);
        live.extend(reads);
        kept.push(stmt);
    }
    kept.reverse();
    kept
}

// Every register an expression in `stmt` mentions, at any depth: more than it
// reads (an assignment target's own register is not counted, but nothing else is
// told apart), which only keeps more clears.
fn registers_read(stmt: &Statement) -> HashSet<u32> {
    struct Reads(HashSet<u32>);
    impl<'a> Visitor<'a> for Reads {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(Binding::Register(r))) = e {
                self.0.insert(*r);
            }
            self.walk_expression(e);
        }
    }
    let mut reads = Reads(HashSet::new());
    reads.visit_statement(stmt);
    reads.0
}

// A compound statement's bodies, with what is read after it; a loop's body is
// followed by the loop again (`reads`, everything the loop mentions).
fn recurse_undefined_clears(
    stmt: Statement,
    after: &HashSet<u32>,
    reads: &HashSet<u32>,
) -> Statement {
    // Made only for a loop: most statements have no body, and the set can hold
    // every register of the function.
    let looping = std::cell::OnceCell::new();
    let in_loop = |body| {
        let looping: &HashSet<u32> = looping.get_or_init(|| after.union(reads).copied().collect());
        clears_in(body, looping)
    };
    let once = |body| clears_in(body, after);
    match stmt {
        Statement::If {
            condition,
            then_body,
            else_body,
        } => Statement::If {
            condition,
            then_body: once(then_body),
            else_body: once(else_body),
        },
        Statement::While { condition, body } => Statement::While {
            condition,
            body: in_loop(body),
        },
        Statement::DoWhile { body, condition } => Statement::DoWhile {
            body: in_loop(body),
            condition,
        },
        Statement::For {
            init,
            condition,
            update,
            body,
        } => Statement::For {
            init,
            condition,
            update,
            body: in_loop(body),
        },
        Statement::ForIn {
            variable,
            object,
            body,
        } => Statement::ForIn {
            variable,
            object,
            body: in_loop(body),
        },
        Statement::ForOf {
            variable,
            iterable,
            body,
        } => Statement::ForOf {
            variable,
            iterable,
            body: in_loop(body),
        },
        Statement::Block(inner) => Statement::Block(once(inner)),
        // A `try` can leave from any statement into the `catch` or `finally`,
        // so what those read is read after every statement of the `try`.
        Statement::TryCatch {
            try_body,
            catch_param,
            catch_body,
            finally_body,
        } => Statement::TryCatch {
            try_body: in_loop(try_body),
            catch_param,
            catch_body: once(catch_body),
            finally_body: once(finally_body),
        },
        // A case falls through into the ones after it: read as one loop body.
        Statement::Switch {
            discriminant,
            cases,
            default,
        } => Statement::Switch {
            discriminant,
            cases: cases
                .into_iter()
                .map(|(e, body)| (e, in_loop(body)))
                .collect(),
            default: default.map(in_loop),
        },
        other => other,
    }
}

// Remove redundant assignments where same target is assigned multiple times
// without the value being used in between.
fn remove_redundant_assignments(stmts: &mut Vec<Statement>) {
    // Pattern: r = x; r = y; (where r is not used in y). The first assignment is
    // dead only if its value is pure, a call/await must still run even when its
    // result is immediately overwritten (otherwise `r = print(x); r = 0` drops
    // the call). Only a variable's: a store to a property can run a setter, and the
    // second value can read it under another name (`d[31] &= 127; d[31] |= 64`).
    let dead: Vec<bool> = stmts
        .windows(2)
        .map(|pair| {
            matches!(
                (&pair[0], &pair[1]),
                (
                    Statement::Assign { target: t1 @ AssignTarget::Binding(_), value: v1 },
                    Statement::Assign { target: t2, value: v2 },
                ) if t1 == t2 && !expr_uses_target(v2, t1) && !v1.has_side_effects()
            )
        })
        .collect();
    let mut at = 0;
    stmts.retain(|_| {
        at += 1;
        !dead.get(at - 1).copied().unwrap_or(false)
    });
}

// Inline temporaries that are only used once.
fn inline_single_use(stmts: &mut Vec<Statement>) {
    // Count uses of each register
    let mut use_count: BTreeMap<u32, usize> = BTreeMap::new();
    let mut def_value: BTreeMap<u32, Expression> = BTreeMap::new();
    let mut def_index: BTreeMap<u32, usize> = BTreeMap::new();

    // Count ALL definitions across the whole function (including nested loop
    // bodies). A register defined more than once is loop-carried/reassigned, and
    // inlining one of its definitions into a use elsewhere is unsound.
    let mut def_count: BTreeMap<u32, usize> = BTreeMap::new();
    {
        let mut dc = DefCounter {
            counts: &mut def_count,
        };
        for stmt in stmts.iter() {
            dc.visit_statement(stmt);
        }
    }

    // First pass: collect definitions and count uses
    {
        let mut counter = UseCounter {
            counts: &mut use_count,
        };
        for (idx, stmt) in stmts.iter().enumerate() {
            match stmt {
                Statement::Assign {
                    target: AssignTarget::Binding(Binding::Register(r)),
                    value,
                } => {
                    def_value.insert(*r, value.clone());
                    def_index.insert(*r, idx);
                    counter.visit_expression(value);
                }
                _ => counter.visit_statement(stmt),
            }
        }
    }

    // Find registers used exactly once, defined EXACTLY once, with a simple value.
    let mut to_inline: HashSet<u32> = HashSet::new();
    for (reg, count) in &use_count {
        if *count == 1 && def_count.get(reg).copied().unwrap_or(0) == 1 {
            if let Some(value) = def_value.get(reg) {
                // Only inline simple values (not complex expressions that might have side effects)
                // AND only when every register the value reads is defined exactly
                // once. Inlining a copy of a multiply-defined register (e.g. the
                // accumulator in `tmp = sum; sum = undefined; print(tmp)`) would
                // bind `tmp` to the LATEST value of that register, not the value
                // at the copy site.
                if is_simple_value(value) && source_regs_single_def(value, &def_count) {
                    to_inline.insert(*reg);
                }
            }
        }
    }

    // Second pass: inline and mark definitions for removal
    let mut to_remove: HashSet<usize> = HashSet::new();
    for (reg, idx) in &def_index {
        if to_inline.contains(reg) {
            to_remove.insert(*idx);
        }
    }

    // Apply inlining
    {
        let mut inliner = Inliner {
            to_inline: &to_inline,
            values: &def_value,
        };
        for stmt in stmts.iter_mut() {
            inliner.visit_statement(stmt);
        }
    }

    // Remove inlined definitions
    let mut at = 0;
    stmts.retain(|_| {
        at += 1;
        !to_remove.contains(&(at - 1))
    });
}

// Remove assignments where the value is never used.
fn remove_dead_assignments(stmts: &mut Vec<Statement>) {
    // Collect all used registers
    let mut used: HashSet<u32> = HashSet::new();
    {
        let mut collector = UseCollector { used: &mut used };
        for stmt in stmts.iter() {
            collector.visit_statement(stmt);
        }
    }

    // Remove assignments to unused registers (but keep side-effectful expressions)
    stmts.retain(|stmt| {
        if let Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(r)),
            value,
        } = stmt
        {
            if !used.contains(r) && !value.has_side_effects() {
                return false;
            }
        }
        true
    });
}

// -- Visitors --

struct UseCounter<'a> {
    counts: &'a mut BTreeMap<u32, usize>,
}

impl<'a> Visitor<'a> for UseCounter<'a> {
    fn visit_expression(&mut self, expr: &'a Expression) {
        if let Expression::Value(Value::Binding(Binding::Register(r))) = expr {
            *self.counts.entry(*r).or_insert(0) += 1;
        }
        self.walk_expression(expr);
    }
}

struct DefCounter<'a> {
    counts: &'a mut BTreeMap<u32, usize>,
}

impl<'a> Visitor<'a> for DefCounter<'a> {
    fn visit_assign_target(&mut self, target: &'a AssignTarget) {
        if let AssignTarget::Binding(Binding::Register(r)) = target {
            *self.counts.entry(*r).or_insert(0) += 1;
        }
        self.walk_assign_target(target);
    }
    fn visit_expression(&mut self, expr: &'a Expression) {
        self.walk_expression(expr);
    }
}

struct UseCollector<'a> {
    used: &'a mut HashSet<u32>,
}

impl<'a> Visitor<'a> for UseCollector<'a> {
    fn visit_expression(&mut self, expr: &'a Expression) {
        if let Expression::Value(Value::Binding(Binding::Register(r))) = expr {
            self.used.insert(*r);
        }
        self.walk_expression(expr);
    }
}

struct Inliner<'a> {
    to_inline: &'a HashSet<u32>,
    values: &'a BTreeMap<u32, Expression>,
}

impl<'a> MutVisitor for Inliner<'a> {
    fn visit_expression(&mut self, expr: &mut Expression) {
        if let Expression::Value(Value::Binding(Binding::Register(r))) = expr {
            if self.to_inline.contains(r) {
                if let Some(val) = self.values.get(r) {
                    *expr = val.clone();
                    return;
                }
            }
        }
        self.walk_expression(expr);
    }
}

// -- Helpers --

// True if every register read by `value` is defined exactly once across the
// function (so inlining the value cannot capture a later redefinition).
fn source_regs_single_def(value: &Expression, def_count: &BTreeMap<u32, usize>) -> bool {
    let mut regs: HashSet<u32> = HashSet::new();
    let mut collector = UseCollector { used: &mut regs };
    collector.visit_expression(value);
    regs.iter()
        .all(|r| def_count.get(r).copied().unwrap_or(0) <= 1)
}

fn expr_uses_target(expr: &Expression, target: &AssignTarget) -> bool {
    let mut checker = TargetUseChecker {
        target,
        found: false,
    };
    checker.visit_expression(expr);
    checker.found
}

struct TargetUseChecker<'a> {
    target: &'a AssignTarget,
    found: bool,
}

impl<'a> Visitor<'a> for TargetUseChecker<'a> {
    fn visit_expression(&mut self, expr: &'a Expression) {
        if self.found {
            return;
        }

        match (expr, self.target) {
            (
                Expression::Value(Value::Binding(Binding::Register(r1))),
                AssignTarget::Binding(Binding::Register(r2)),
            ) if r1 == r2 => self.found = true,
            (
                Expression::Value(Value::Binding(Binding::Variable(v1))),
                AssignTarget::Binding(Binding::Variable(v2)),
            ) if v1 == v2 => self.found = true,
            _ => self.walk_expression(expr),
        }
    }
}
