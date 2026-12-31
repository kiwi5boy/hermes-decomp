// Modules a factory may not load: in a `try`, or behind a branch.
//
//   let Reanimated;
//   try { Reanimated = require("react-native-reanimated"); } catch (e) {}
//
//   if (process.env.NODE_ENV === "production") module.exports = require("./prod");
//   else module.exports = require("./dev");
//
// As an import the load runs always and before the module's code: nothing
// catches it failing, and both files of a pair run. Only the factory's own body
// counts: Metro's inline requires put ordinary imports at their use in a
// function, and those are imports. It does the same to the factory's own `if`,
// and the bytecode does not say which was which: there the load stays where the
// app has it.

use std::collections::{HashMap, HashSet};

use crate::ir::{BinaryOp, Expression, Statement, Visitor};

use super::detect::{loader_call, loader_uses};
use super::kinds::LoaderKind;

// Ids the factory's body loads, but never at a place every run gets to.
pub(super) fn loaded_sometimes(
    factory: &[Statement],
    aliases: &HashMap<String, LoaderKind>,
    deps: &[u32],
) -> HashSet<u32> {
    let mut always = Always {
        aliases,
        deps,
        ids: HashSet::new(),
    };
    for s in factory {
        always.visit_statement(s);
    }
    loader_uses(factory, aliases, deps)
        .into_iter()
        .map(|(id, _, _)| id)
        .filter(|id| !always.ids.contains(id))
        .collect()
}

// The loads outside every `try`, branch and loop body.
struct Always<'a> {
    aliases: &'a HashMap<String, LoaderKind>,
    deps: &'a [u32],
    ids: HashSet<u32>,
}

impl Visitor<'_> for Always<'_> {
    fn visit_statement(&mut self, s: &Statement) {
        match s {
            Statement::TryCatch { .. } => {}
            Statement::If { condition, .. } | Statement::While { condition, .. } => {
                self.visit_expression(condition);
            }
            Statement::For {
                init, condition, ..
            } => {
                if let Some(init) = init {
                    self.visit_statement(init);
                }
                if let Some(condition) = condition {
                    self.visit_expression(condition);
                }
            }
            Statement::ForOf { iterable: e, .. }
            | Statement::ForIn { object: e, .. }
            | Statement::Switch {
                discriminant: e, ..
            } => self.visit_expression(e),
            _ => self.walk_statement(s),
        }
    }

    fn visit_expression(&mut self, e: &Expression) {
        if let Some((id, _, _)) = loader_call(e, self.aliases, self.deps) {
            self.ids.insert(id);
        }
        match e {
            Expression::Conditional { condition, .. } => self.visit_expression(condition),
            Expression::Binary { op, left, .. } if skips_its_right(*op) => {
                self.visit_expression(left);
            }
            _ => self.walk_expression(e),
        }
    }
}

fn skips_its_right(op: BinaryOp) -> bool {
    use BinaryOp::{And, LogicalAnd, LogicalOr, NullishCoalesce, Or};
    matches!(op, And | Or | LogicalAnd | LogicalOr | NullishCoalesce)
}
