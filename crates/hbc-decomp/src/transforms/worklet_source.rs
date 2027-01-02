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

use crate::ir::{Constant, Expression, PropertyKey, Statement, Value, Visitor};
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
            Sources(&mut here).visit_statement(stmt);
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

// Any object literal with a `code: "function NAME(...){...}"` property, wherever it stands:
// `factory({ init: { code: "…" } })` too.
struct Sources<'f>(&'f mut Found);

impl<'a> Visitor<'a> for Sources<'_> {
    fn visit_expression(&mut self, e: &'a Expression) {
        if let Expression::Object { properties } = e {
            for p in properties {
                let (PropertyKey::Ident(k) | PropertyKey::String(k)) = &p.key else {
                    continue;
                };
                let Expression::Value(Value::Constant(Constant::String(src))) = &p.value else {
                    continue;
                };
                if k == "code" {
                    if let Some(name) = worklet_fn_name(src) {
                        self.0.entry(name).or_default().insert(src.clone());
                    }
                }
            }
        }
        self.walk_expression(e);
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

    // `factory({ init: { code: "…" } })`.
    #[test]
    fn a_source_inside_a_calls_arguments_is_found() {
        let Some(Statement::Assign { value, .. }) = init_data("function w1(){}").pop() else {
            unreachable!()
        };
        let call = Expression::Call {
            callee: Box::new(Expression::Value(Value::Binding(
                crate::ir::Binding::Variable("factory".into()),
            ))),
            arguments: vec![value],
        };
        let all_ir = BTreeMap::from([(3, vec![Statement::Expr(call)])]);
        let found = collect_worklet_sources(&all_ir, |_| 0);
        assert_eq!(found[&0]["w1"], "function w1(){}");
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
