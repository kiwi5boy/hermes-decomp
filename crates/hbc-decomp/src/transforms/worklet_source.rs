// Recover original worklet sources embedded by the Reanimated Babel plugin.
//
// For every worklet, the plugin emits an `__initData` object literal whose
// `code` property is the ORIGINAL source string, e.g.
//   { code: "function fooWorklet(x){const{a,b}=this.__closure; ...}", location, sourceMap }
// Hermes compiles that string as an ordinary string constant, so it survives
// verbatim in the `.hbc` string table, names and all. The compiled worklet
// carries the same function name in the bytecode name table, so we can join the
// recovered source to its function by module and name and emit the real source
// instead of our (lossy, sometimes mis-structured) decompilation. The name alone
// is not enough: the plugin numbers worklets per file, so every `index.tsx` has
// an `indexTsx1`. Pure blackbox: both the string and the name come from the binary.

use crate::ir::{Constant, Expression, PropertyKey, Statement, Value};
use std::collections::{BTreeMap, BTreeSet};

/// Function name -> original source (`function NAME(...){...}`), per module.
pub type WorkletSources = BTreeMap<u32, BTreeMap<String, String>>;

/// The worklet sources of each module, keyed by what `module_root` gives for the
/// function that holds them. A name with two different sources in one module says
/// nothing about which is whose, so it is left out.
pub fn collect_worklet_sources(
    all_ir: &BTreeMap<u32, Vec<Statement>>,
    module_root: impl Fn(u32) -> u32,
) -> WorkletSources {
    let mut found: BTreeMap<u32, Found> = BTreeMap::new();
    for (&id, stmts) in all_ir {
        let mut here = Found::new();
        for stmt in stmts {
            collect_in_stmt(stmt, &mut here);
        }
        if !here.is_empty() {
            let module = found.entry(module_root(id)).or_default();
            for (name, sources) in here {
                module.entry(name).or_default().extend(sources);
            }
        }
    }
    found
        .into_iter()
        .map(|(module, names)| {
            let one = |(name, mut sources): (String, BTreeSet<String>)| {
                let source = sources.pop_first()?;
                sources.is_empty().then_some((name, source))
            };
            (module, names.into_iter().filter_map(one).collect())
        })
        .collect()
}

type Found = BTreeMap<String, BTreeSet<String>>;

fn collect_in_stmt(stmt: &Statement, out: &mut Found) {
    // Any object literal with a `code: "function NAME(...){...}"` property.
    match stmt {
        Statement::Assign { value, .. } | Statement::Let { value, .. } | Statement::Expr(value) => {
            collect_in_expr(value, out)
        }
        _ => {}
    }
    // Recurse into nested bodies.
    match stmt {
        Statement::If {
            then_body,
            else_body,
            ..
        } => {
            then_body.iter().for_each(|s| collect_in_stmt(s, out));
            else_body.iter().for_each(|s| collect_in_stmt(s, out));
        }
        Statement::While { body, .. }
        | Statement::DoWhile { body, .. }
        | Statement::For { body, .. }
        | Statement::ForIn { body, .. }
        | Statement::ForOf { body, .. } => body.iter().for_each(|s| collect_in_stmt(s, out)),
        Statement::Block(inner) => inner.iter().for_each(|s| collect_in_stmt(s, out)),
        Statement::TryCatch {
            try_body,
            catch_body,
            finally_body,
            ..
        } => {
            try_body.iter().for_each(|s| collect_in_stmt(s, out));
            catch_body.iter().for_each(|s| collect_in_stmt(s, out));
            finally_body.iter().for_each(|s| collect_in_stmt(s, out));
        }
        Statement::Switch { cases, default, .. } => {
            for (_, body) in cases {
                body.iter().for_each(|s| collect_in_stmt(s, out));
            }
            if let Some(d) = default {
                d.iter().for_each(|s| collect_in_stmt(s, out));
            }
        }
        _ => {}
    }
}

fn collect_in_expr(expr: &Expression, out: &mut Found) {
    if let Expression::Object { properties } = expr {
        for p in properties {
            let is_code =
                matches!(&p.key, PropertyKey::Ident(k) | PropertyKey::String(k) if k == "code");
            if is_code {
                if let Expression::Value(Value::Constant(Constant::String(src))) = &p.value {
                    if let Some(name) = worklet_fn_name(src) {
                        out.entry(name).or_default().insert(src.clone());
                    }
                }
            }
            collect_in_expr(&p.value, out);
        }
    }
    // Recurse into nested object/array values that might hold initData.
    match expr {
        Expression::Array { elements } => {
            for e in elements.iter().flatten() {
                collect_in_expr(e, out);
            }
        }
        Expression::Assignment { value, .. } => collect_in_expr(value, out),
        _ => {}
    }
}

// If `src` is a worklet source (`function NAME(...) {...}`), return NAME.
fn worklet_fn_name(src: &str) -> Option<String> {
    let rest = src.strip_prefix("function ")?;
    let name: String = rest
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '$')
        .collect();
    // Must be followed by `(` and look like a real worklet (captures or a body).
    let after = &rest[name.len()..];
    if name.is_empty() || !after.starts_with('(') {
        return None;
    }
    Some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_name() {
        assert_eq!(
            worklet_fn_name("function fooWorklet(x){const{a}=this.__closure;return a;}"),
            Some("fooWorklet".to_string())
        );
        assert_eq!(
            worklet_fn_name("function Abc123(){}"),
            Some("Abc123".to_string())
        );
        assert_eq!(worklet_fn_name("not a function"), None);
        assert_eq!(worklet_fn_name("function (){}"), None); // anonymous
    }

    fn init_data(source: &str) -> Vec<Statement> {
        vec![Statement::Assign {
            target: crate::ir::AssignTarget::Binding(crate::ir::Binding::Variable("d".into())),
            value: Expression::Object {
                properties: vec![crate::ir::ObjectProperty {
                    key: PropertyKey::Ident("code".to_string()),
                    value: Expression::Value(Value::Constant(Constant::String(source.to_string()))),
                }],
            },
        }]
    }

    #[test]
    fn a_name_two_modules_share_keeps_both_sources() {
        let (a, b) = ("function w1(p){return p;}", "function w1(q){return -q;}");
        let all = BTreeMap::from([(10, init_data(a)), (21, init_data(b))]);
        let map = collect_worklet_sources(&all, |f| f / 10);
        assert_eq!(map[&1]["w1"], a);
        assert_eq!(map[&2]["w1"], b);
    }

    #[test]
    fn a_name_with_two_sources_in_one_module_has_none() {
        let (a, b) = ("function w1(p){return p;}", "function w1(q){return -q;}");
        let all = BTreeMap::from([(10, init_data(a)), (11, init_data(b)), (12, init_data(a))]);
        let map = collect_worklet_sources(&all, |f| f / 10);
        assert!(!map[&1].contains_key("w1"));
    }
}
