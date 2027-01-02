// Where an export prints. Export lines go below the module's code, out of its way, but
// `exports.X` used by code that runs while the module loads (`exports.setTyped(on)`, a pattern
// built from `exports.UNITS`, `exports.IS_NEW = true` in a `try` over the default) needs the
// export where the app stores it: below, a read finds nothing and a write is undone. So does
// a value that runs code, `exports.status = add(a, b); merge(c)`, over code that does too.
// But `exports.f = (() => { later })()` over `let later` stays below: in place the read would
// throw, where the app's finds `undefined`.
// Such an export leaves a mark in the body, which its line replaces once the lines are final.

use super::esm_gen::export_write;
use super::esm_lines::{Export, Line};
use super::NestedFacts;
use crate::ir::{AssignTarget, Expression, PropertyKey, Statement, Visitor};
use crate::transforms::inline::eval_order::{nature_of, nature_of_statement};
use std::collections::HashSet;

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
        if let AssignTarget::Member {
            object, property, ..
        } = t
        {
            if super::is_exports_like(&object.to_string()) {
                self.written.insert(property.clone());
            }
        }
        self.walk_assign_target(t);
    }
}

// Whether a statement of the body runs code there. A load is an import above all of it, and
// `Object.defineProperty(exports, …)` is an export line or nothing.
fn runs(stmt: &Statement) -> bool {
    let (Statement::Let { value, .. } | Statement::Assign { value, .. } | Statement::Expr(value)) =
        stmt
    else {
        return nature_of_statement(stmt, &|_| true).1.runs_code();
    };
    let declared = matches!(value, Expression::Call { callee, arguments }
        if super::Codegen::loader_of(callee).is_some()
            || arguments.iter().any(|a| super::is_exports_like(&a.to_string())));
    !declared && nature_of_statement(stmt, &|_| true).1.runs_code()
}

// Whether `value` is a function called where it stands that has one of `names` in it.
fn reads_in_place(value: &Expression, names: &HashSet<&str>, nested: &NestedFacts) -> bool {
    let Expression::Call { callee, arguments } = value else {
        return false;
    };
    if names.is_empty() || !arguments.is_empty() || !matches!(**callee, Expression::Function { .. })
    {
        return false;
    }
    let inside = nested.names_of_value(callee);
    names.iter().any(|n| inside.may_have(n))
}

// The exports that stay in place: the statement of each, its name, and whether code below
// writes it again.
pub(super) struct Placed(Vec<(usize, String, bool)>);

impl Placed {
    // `last` says whether a statement is the one an export line is made of.
    pub(super) fn find(
        statements: &[Statement],
        nested: &NestedFacts,
        last: impl Fn(usize, &str) -> bool,
    ) -> Self {
        let mut placed = Vec::new();
        let (mut read, mut written) = (HashSet::new(), HashSet::new());
        let mut runs_below = false;
        let mut declared_below = HashSet::new();
        for (i, stmt) in statements.iter().enumerate().rev() {
            let export = export_write(stmt).filter(|(name, _)| last(i, name));
            let value_runs =
                (export.as_ref()).is_some_and(|(_, value)| nature_of(value, &|_| true).runs_code());
            let early = (export.as_ref()).is_some_and(|(_, value)| {
                value_runs && reads_in_place(value, &declared_below, nested)
            });
            let export = export.map(|(name, _)| name);
            if let Some(name) = &export {
                let again = written.contains(name);
                // Below, between other exports, it is above whatever they read.
                if !again && !read.contains(name) && !(value_runs && runs_below && !early) {
                    continue;
                }
                placed.push((i, name.clone(), again));
            }
            runs_below |= runs(stmt);
            if let Statement::Let { name, .. } = stmt {
                declared_below.insert(name.name.as_str());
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
    pub(super) fn mark(&self, i: usize) -> Option<Line> {
        let at = self.0.iter().position(|(at, ..)| *at == i)?;
        Some(Line::Export(at))
    }

    // Puts each export in the place of its mark.
    pub(super) fn put(&self, body: &mut [Line], exports: &mut Vec<Export>) {
        for line in body {
            let Line::Export(at) = *line else { continue };
            let (_, name, again) = &self.0[at];
            let Some(at) = exports.iter().position(|e| e.name() == Some(name)) else {
                continue;
            };
            let export = exports.remove(at);
            let text = match again {
                true => export.to_writable_string(),
                false => export.to_string(),
            };
            *line = Line::code(text + "\n");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_marked_export_goes_where_its_mark_is() {
        let placed = Placed(vec![(0, "on".into(), true), (1, "sha".into(), false)]);
        let mut body = [
            Line::Export(0),
            Line::Export(1),
            Line::code("exports.on = exports.sha.ok;\n"),
        ];
        let constant = |name: &str, value: &str| Export::Const {
            name: name.into(),
            value: value.into(),
        };
        let mut exports = vec![
            constant("other", "1"),
            constant("on", "false"),
            Export::PrivateConst {
                local: "sha_export".into(),
                value: "make()".into(),
                name: "sha".into(),
            },
        ];
        placed.put(&mut body, &mut exports);
        assert_eq!(
            body.iter().map(|l| l.text()).collect::<String>(),
            "export let on = false;\nconst sha_export = make();\nexport { sha_export as sha };\n\
             exports.on = exports.sha.ok;\n"
        );
        assert_eq!(exports, [constant("other", "1")]);
    }
}
