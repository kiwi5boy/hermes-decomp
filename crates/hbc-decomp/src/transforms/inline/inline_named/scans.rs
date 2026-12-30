// What a whole function says about its names, read once before any block is touched.

use super::has_nested_bodies;
use crate::ir::{AssignTarget, Binding, Expression, Statement, Value};
use std::collections::BTreeMap;

// Names `stmts` defines as a local and also reads as an environment slot it
// never writes: a capture the naming spelled like the local. The definition is
// not that read's value (webidl's `str = "is not "` beside the enclosing
// `str`, "a" or "an", printed "is not is not  Int8Array object"). Each with
// whether anything reads the local itself.
pub(super) fn names_also_read_as_a_capture(stmts: &[Statement]) -> BTreeMap<String, bool> {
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
pub(super) fn loads_of_its_own_global(stmts: &[Statement]) -> BTreeMap<String, usize> {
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
pub(super) fn names_read_outside_their_block(
    stmts: &[Statement],
) -> std::collections::HashSet<String> {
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

// Variables read inside a loop, its header included, but not in a `while` or
// `do … while` condition: those are substituted (`apply_multi_use_to_stmt`).
pub(super) fn names_read_in_loops(stmts: &[Statement]) -> std::collections::HashSet<String> {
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
