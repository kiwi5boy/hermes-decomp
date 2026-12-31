// Optional dependencies: modules a factory loads inside a `try`.
//
//   let Reanimated;
//   try { Reanimated = require("react-native-reanimated"); } catch (e) {}
//
// As an import the load runs before the module's code, where nothing catches
// it failing. Only the factory's own body counts: Metro's inline requires put
// ordinary imports inside the `try` of a function, and those are imports.

use std::collections::{HashMap, HashSet};

use crate::ir::{Expression, Statement, Visitor};

use super::detect::{loader_call, loader_uses};
use super::kinds::LoaderKind;

// Ids whose every load in the factory's body is in a `try` statement (its
// block, `catch` or `finally`). One also loaded outside it is not optional.
pub(super) fn loaded_in_try(
    factory: &[Statement],
    aliases: &HashMap<String, LoaderKind>,
    deps: &[u32],
) -> HashSet<u32> {
    struct C<'a> {
        aliases: &'a HashMap<String, LoaderKind>,
        deps: &'a [u32],
        tried: HashSet<u32>,
        plain: HashSet<u32>,
    }
    impl Visitor<'_> for C<'_> {
        fn visit_statement(&mut self, s: &Statement) {
            if matches!(s, Statement::TryCatch { .. }) {
                let uses = loader_uses(std::slice::from_ref(s), self.aliases, self.deps);
                self.tried.extend(uses.into_iter().map(|(id, _, _)| id));
            } else {
                self.walk_statement(s);
            }
        }
        fn visit_expression(&mut self, e: &Expression) {
            if let Some((id, _, _)) = loader_call(e, self.aliases, self.deps) {
                self.plain.insert(id);
            }
            self.walk_expression(e);
        }
    }
    let mut c = C {
        aliases,
        deps,
        tried: HashSet::new(),
        plain: HashSet::new(),
    };
    for s in factory {
        c.visit_statement(s);
    }
    &c.tried - &c.plain
}
