use crate::ir::{
    for_each_nested_body, AssignTarget, Binding, Expression, Statement, Value, Visitor,
};
use std::collections::{BTreeMap, HashSet};

pub fn is_chain_candidate(expr: &Expression) -> bool {
    matches!(expr, Expression::Member { .. })
}

// Count register definitions (assignment targets) across a statement AND all its
// nested bodies (if/while/for/...). A register defined at the top level but
// reassigned inside a branch is multi-def and must not be inlined from its
// top-level definition, counting only top-level defs would miss the nested one.
pub(crate) fn count_register_defs(stmt: &Statement, counts: &mut BTreeMap<u32, usize>) {
    let mut counter = DefCounter { counts };
    counter.visit_statement(stmt);
}

struct DefCounter<'c> {
    counts: &'c mut BTreeMap<u32, usize>,
}

impl<'a, 'c> Visitor<'a> for DefCounter<'c> {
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

// Count register uses in a single statement using the Visitor trait.
pub fn count_register_uses(stmt: &Statement, counts: &mut BTreeMap<u32, usize>) {
    let mut counter = RegisterCounter { counts };
    counter.visit_statement(stmt);
}

struct RegisterCounter<'c> {
    counts: &'c mut BTreeMap<u32, usize>,
}

impl<'a, 'c> Visitor<'a> for RegisterCounter<'c> {
    fn visit_expression(&mut self, expr: &'a Expression) {
        if let Expression::Value(Value::Binding(Binding::Register(r))) = expr {
            *self.counts.entry(*r).or_insert(0) += 1;
        }
        self.walk_expression(expr);
    }
}

// The registers some read may find holding a value set in a nested body that does
// not contain the read.
pub fn read_after_their_body(stmts: &[Statement]) -> HashSet<u32> {
    let mut found = HashSet::new();
    walk_reads(stmts, HashSet::new(), &mut found);
    found
}

// `nested` holds the registers a body other than this one, or one around it, may
// have set last.
fn walk_reads(stmts: &[Statement], mut nested: HashSet<u32>, found: &mut HashSet<u32>) {
    for stmt in stmts {
        let mut uses = BTreeMap::new();
        count_register_uses(stmt, &mut uses);
        let mut in_bodies = BTreeMap::new();
        let mut defs = BTreeMap::new();
        for_each_nested_body(stmt, &mut |body| {
            for s in body {
                count_register_uses(s, &mut in_bodies);
                count_register_defs(s, &mut defs);
            }
        });
        // One arm of an `if` never runs after the other. A loop's body runs after
        // itself, a `catch` after its `try`, a case after the one above it.
        if !matches!(stmt, Statement::If { .. }) {
            nested.extend(defs.keys());
        }
        found.extend(
            uses.iter()
                .filter(|(r, n)| in_bodies.get(r).copied().unwrap_or(0) < **n && nested.contains(r))
                .map(|(r, _)| *r),
        );
        for_each_nested_body(stmt, &mut |body| walk_reads(body, nested.clone(), found));
        nested.extend(defs.keys());
        if let Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(r)),
            ..
        } = stmt
        {
            nested.remove(r);
        }
    }
}
