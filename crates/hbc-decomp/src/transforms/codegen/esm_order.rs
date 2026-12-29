// Where an export prints. Export lines go below the module's code, out of its way, but
// `exports.X` used by code that runs while the module loads (`exports.setTyped(on)`, a pattern
// built from `exports.UNITS`, `exports.IS_NEW = true` in a `try` over the default) needs the
// export where the app stores it: below, a read finds nothing and a write is undone. Such an
// export leaves a mark in the body, which its line replaces once the lines are final.

use super::esm_gen::{export_write, exported_names};
use crate::ir::{AssignTarget, Expression, PropertyKey, Statement, Visitor};
use std::collections::HashSet;

const MARK: &str = "//@export ";

// What a statement does to the module's own exports as it runs. Function bodies are text by
// now, so nothing in them counts.
#[derive(Default)]
struct Uses {
    read: HashSet<String>,
    written: HashSet<String>,
}

fn exports_member(object: &Expression, property: &PropertyKey) -> Option<String> {
    let name = match property {
        PropertyKey::Ident(n) | PropertyKey::String(n) => n,
        _ => return None,
    };
    super::is_exports_like(&object.to_string()).then(|| name.clone())
}

impl<'a> Visitor<'a> for Uses {
    fn visit_expression(&mut self, e: &'a Expression) {
        if let Expression::Member {
            object, property, ..
        } = e
        {
            self.read.extend(exports_member(object, property));
        }
        self.walk_expression(e);
    }
    fn visit_assign_target(&mut self, t: &'a AssignTarget) {
        if let AssignTarget::Member { object, property } = t {
            if super::is_exports_like(&object.to_string()) {
                self.written.insert(property.clone());
            }
        }
        self.walk_assign_target(t);
    }
}

// The exports that stay in place: the statement of each, its name, and whether code below
// writes it again.
pub(super) struct Placed(Vec<(usize, String, bool)>);

impl Placed {
    // `last` says whether a statement is the one an export line is made of.
    pub(super) fn find(statements: &[Statement], last: impl Fn(usize, &str) -> bool) -> Self {
        let mut placed = Vec::new();
        let (mut read, mut written) = (HashSet::new(), HashSet::new());
        for (i, stmt) in statements.iter().enumerate().rev() {
            let export = export_write(stmt)
                .map(|(name, _)| name)
                .filter(|name| last(i, name));
            if let Some(name) = &export {
                let again = written.contains(name);
                // Below, between other exports, it is above whatever they read.
                if !again && !read.contains(name) {
                    continue;
                }
                placed.push((i, name.clone(), again));
            }
            let mut uses = Uses::default();
            uses.visit_statement(stmt);
            if let Some(name) = export {
                uses.written.remove(&name);
            }
            read.extend(uses.read);
            written.extend(uses.written);
        }
        Placed(placed)
    }

    // The line that stands for statement `i`'s export in the body.
    pub(super) fn mark(&self, i: usize) -> Option<String> {
        let at = self.0.iter().position(|(at, ..)| *at == i)?;
        Some(format!("{MARK}{at}\n"))
    }

    // Puts each export in the place of its mark.
    pub(super) fn put(&self, body: &mut Vec<String>, exports: &mut Vec<String>) {
        beside_their_exports(body, exports);
        for (at, (_, name, again)) in self.0.iter().enumerate() {
            let mark = format!("{MARK}{at}\n");
            let Some(place) = body.iter().position(|b| *b == mark) else {
                continue;
            };
            body[place] = String::new();
            // The line may stand below its own `const X_export = …;`.
            let gives = |e: &String| e.lines().any(|l| exported_names(l).any(|n| n == name));
            let Some(line) = exports.iter().position(gives) else {
                continue;
            };
            let mut line = exports.remove(line);
            if *again {
                line = line.replacen("const ", "let ", 1);
            }
            body[place] = format!("{line}\n");
        }
    }
}

// `const sha1_export = exports.sha.sha1;`, which only its `export { sha1_export as sha1 }`
// names, goes in front of it: the exports it reads print among the others.
fn beside_their_exports(body: &mut Vec<String>, exports: &mut [String]) {
    for export in exports.iter_mut() {
        let local = (export.strip_prefix("export { ")).and_then(|r| r.split_once(" as "));
        let Some((local, _)) = local.filter(|(l, _)| l.contains("_export")) else {
            continue;
        };
        let head = format!("const {local} = ");
        if let Some(at) = body.iter().position(|b| b.starts_with(&head)) {
            let line = body.remove(at);
            *export = format!("{line}{export}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_marked_export_goes_where_its_mark_is() {
        let lines = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let placed = Placed(vec![(0, "on".into(), true), (1, "sha".into(), false)]);
        let mut body = lines(&[
            "//@export 0\n",
            "//@export 1\n",
            "exports.on = exports.sha.ok;\n",
            "const sha_export = make();\n",
        ]);
        let mut exports = lines(&[
            "export const other = 1;",
            "export const on = false;",
            "export { sha_export as sha };",
        ]);
        placed.put(&mut body, &mut exports);
        assert_eq!(
            body.concat(),
            "export let on = false;\nconst sha_export = make();\nexport { sha_export as sha };\n\
             exports.on = exports.sha.ok;\n"
        );
        assert_eq!(exports, ["export const other = 1;"]);
    }
}
