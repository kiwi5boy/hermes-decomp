use crate::ir::{Expression, PropertyKey, Value};
use std::collections::BTreeMap;
use std::collections::HashMap;

use super::rank::{HintSite, ParamHint, ParamSource};

// The name of each parameter, from the hints of every call site and of the body.
//
// The strongest source wins (`ParamSource`); among names of one source the most
// frequent, then the first in spelling order. Placeholders and generic names
// (`p`, `arg0`, `item10010`) are not candidates.
pub fn vote_on_names(sites: &[HintSite]) -> HintSite {
    let max_args = sites.iter().map(|s| s.len()).max().unwrap_or(0);
    let mut used_names: HashMap<String, usize> = HashMap::new();
    let mut final_names = vec![None; max_args];

    for (arg_idx, final_name) in final_names.iter_mut().enumerate() {
        let mut votes: BTreeMap<(ParamSource, &str), usize> = BTreeMap::new();
        for hint in sites.iter().filter_map(|s| s.get(arg_idx)?.as_ref()) {
            if !is_generic_name(&hint.name) {
                *votes.entry((hint.weight(), &hint.name)).or_insert(0) += 1;
            }
        }
        // Stored under two keys, the parameter is named by neither.
        let is_key = |(source, _): &(ParamSource, &str)| *source == ParamSource::Key;
        if votes.keys().filter(|k| is_key(k)).count() > 1 {
            votes = votes
                .into_iter()
                .map(|(k, n)| match is_key(&k) {
                    true => ((ParamSource::VagueKey, k.1), n),
                    false => (k, n),
                })
                .collect();
        }
        let best = votes
            .iter()
            .max_by(|((s1, n1), c1), ((s2, n2), c2)| s1.cmp(s2).then(c1.cmp(c2)).then(n2.cmp(n1)));
        if let Some((&(source, name), _)) = best {
            let seen = used_names.entry(name.to_string()).or_insert(0);
            *seen += 1;
            let chosen = match *seen {
                1 => name.to_string(),
                n => format!("{name}{n}"),
            };
            // Callers that agree say what the parameter is; one, or one among
            // others that differ, says what it passes.
            let mut callers = sites
                .iter()
                .filter_map(|s| s.get(arg_idx)?.as_ref())
                .filter(|h| h.source.is_callers() && !is_generic_name(&h.name))
                .map(|h| h.name.as_str());
            let own = sites
                .iter()
                .filter_map(|s| s.get(arg_idx)?.as_ref())
                .any(|h| h.name == name && !h.source.is_callers());
            let agreed = callers.clone().count() > 1 && callers.all(|n| n == name);
            *final_name = Some(ParamHint {
                from_one_caller: !own && !agreed,
                ..ParamHint::new(chosen, source)
            });
        }
    }
    final_names
}

// Recursively walks an expression to find parameter name hints.
//
// - Object literals: `{ email: arg0 }` -> arg0 should be named "email"
// - Anything the parameter goes through on the way to the key gives no hint:
//   `{ id: arg0.id }`, `{ children: [arg0] }`, `{ off: !arg0 }`
pub fn collect_param_names_from_expr(
    expr: &Expression,
    owner_id: u32,
    self_param_names: &mut BTreeMap<u32, Vec<HintSite>>,
) {
    let mut site_results = Vec::new();
    walk_expr_for_params(expr, None, &mut site_results);

    if !site_results.is_empty() {
        // Flatten the results into a single "site" vector for voting
        let max_idx = (site_results.iter().map(|(idx, _)| *idx).max().unwrap_or(0) as usize)
            .min(super::MAX_PARAM_SLOTS);
        let mut site = vec![None; max_idx + 1];
        for (idx, name) in site_results {
            let idx = idx as usize;
            if idx < site.len() && site[idx].is_none() {
                site[idx] = Some(name);
            }
        }
        self_param_names.entry(owner_id).or_default().push(site);
    }
}

fn walk_expr_for_params(
    expr: &Expression,
    current_suggestion: Option<(&str, ParamSource)>,
    results: &mut Vec<(u32, ParamHint)>,
) {
    match expr {
        Expression::Value(Value::Parameter(idx)) => {
            if let Some((name, source)) = current_suggestion {
                results.push((*idx, ParamHint::new(name, source)));
            }
        }
        Expression::Object { properties } => {
            for prop in properties {
                if let PropertyKey::Ident(name) = &prop.key {
                    walk_expr_for_params(&prop.value, Some((name, ParamSource::Key)), results);
                } else {
                    walk_expr_for_params(&prop.value, None, results);
                }
            }
        }
        Expression::Array { elements } => {
            for e in elements.iter().flatten() {
                walk_expr_for_params(e, None, results);
            }
        }
        Expression::Binary { left, right, .. } => {
            walk_expr_for_params(left, None, results);
            walk_expr_for_params(right, None, results);
        }
        Expression::Unary { operand, .. } => {
            walk_expr_for_params(operand, None, results);
        }
        Expression::Member { object, .. } => {
            walk_expr_for_params(object, None, results);
        }
        Expression::Call { callee, arguments } | Expression::New { callee, arguments } => {
            walk_expr_for_params(callee, None, results);
            for arg in arguments {
                walk_expr_for_params(arg, None, results);
            }
        }
        Expression::Assignment { value, .. } => {
            walk_expr_for_params(value, current_suggestion, results);
        }
        Expression::Conditional {
            condition,
            then_expr,
            else_expr,
        } => {
            walk_expr_for_params(condition, None, results);
            walk_expr_for_params(then_expr, current_suggestion, results);
            walk_expr_for_params(else_expr, current_suggestion, results);
        }
        Expression::Spread(inner) => {
            walk_expr_for_params(inner, None, results);
        }
        _ => {}
    }
}

pub fn is_generic_name(name: &str) -> bool {
    // Diagnostic capture names leaking into call-site hints (`forgotPassword(closure_1_6)`).
    // These are not ground-truth parameter names.
    if crate::ir::placeholder::has_prefix(name) || name.starts_with("outer") {
        return true;
    }
    // A constant slot's placeholder (`_setReadyState(c7)`): once the slot is
    // named (`DONE`), a parameter left `c7` names nothing.
    if crate::ir::placeholder::is_counter_slot(name) {
        return true;
    }

    // A loop variable nothing named (`item10010`).
    if crate::ir::placeholder::is_loop_var(name) {
        return true;
    }

    // A builtin of the language: as a parameter it would hide the builtin from the
    // body (`valueUnpacker(Object)`). The lowercase ones (`location`, `self`) are
    // host names that variables take too.
    if name.starts_with(|c: char| c.is_ascii_uppercase())
        && crate::ir::expr::display::is_builtin_global(name)
    {
        return true;
    }

    // Check for generic prefixes like r0, arg1, var2, etc.
    let prefixes = ["r", "t", "arg", "var", "val", "tmp", "obj", "str", "num"];
    for &prefix in &prefixes {
        if let Some(rest) = name.strip_prefix(prefix) {
            if rest.is_empty() {
                return true;
            } // e.g. "arg"
            if rest.chars().all(|c| c.is_ascii_digit()) {
                return true;
            }
        }
    }

    // Names that are too short/generic for parameter inference
    let generic_vars = [
        "_", "__", "$$", "e", "a", "b", "c", "i", "j", "k", "n", "x", "y", "z", "tmp", "temp",
    ];
    if generic_vars.contains(&name) {
        return true;
    }

    // Positional-index guesses (`arr[0]` -> "first"). Fine as a local variable
    // name, but a positional guess must never seed or propagate a parameter name
    // across functions: `first.join("")` fed to a callee is the joined value, not
    // the array, so the callee's parameter is not "first". Treat these as generic
    // so cross-function param inference rejects them (an honest argN beats a wrong
    // "first").
    let positional = ["first", "second", "third", "fourth", "last"];
    if positional.contains(&name) {
        return true;
    }

    // Check for JS reserved keywords
    let reserved = [
        "default",
        "this",
        "super",
        "class",
        "extends",
        "const",
        "let",
        "var",
        "function",
        "return",
        "if",
        "else",
        "for",
        "while",
        "do",
        "switch",
        "case",
        "break",
        "continue",
        "throw",
        "try",
        "catch",
        "finally",
        "new",
        "delete",
        "typeof",
        "void",
        "in",
        "instanceof",
        "of",
        "true",
        "false",
        "null",
        "undefined",
        "NaN",
        "Infinity",
        "async",
        "await",
        "yield",
        "import",
        "export",
        "from",
        "as",
        "with",
        "debugger",
        "enum",
        "implements",
        "interface",
        "package",
        "private",
        "protected",
        "public",
        "static",
    ];
    if reserved.contains(&name) {
        return true;
    }

    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hint(name: &str) -> Option<ParamHint> {
        Some(ParamHint::new(name, ParamSource::CallArg))
    }

    #[test]
    fn test_vote_on_names_basic() {
        let sites = vec![
            vec![hint("email"), hint("password")],
            vec![hint("email"), hint("pass")],
        ];
        let result = vote_on_names(&sites);
        assert_eq!(result.len(), 2);
        assert_eq!(result[0], hint("email"));
        // "password" and "pass" each appear once, either is acceptable
        assert!(result[1].is_some());
    }

    #[test]
    fn test_vote_on_names_ignores_generic() {
        let sites = vec![vec![hint("arg0")], vec![hint("email")]];
        let result = vote_on_names(&sites);
        // One caller's word: it goes down, not back up.
        assert_eq!(
            result[0],
            Some(ParamHint::new("email", ParamSource::CallArg).passed_down())
        );
    }

    #[test]
    fn test_vote_on_names_empty() {
        let sites: Vec<HintSite> = vec![];
        let result = vote_on_names(&sites);
        assert!(result.is_empty());
    }

    #[test]
    fn test_is_generic_name() {
        assert!(is_generic_name("arg0"));
        assert!(is_generic_name("tmp"));
        assert!(is_generic_name("obj"));
        assert!(is_generic_name("r123"));
        assert!(is_generic_name("e"));
        assert!(is_generic_name("i"));
        assert!(!is_generic_name("email"));
        assert!(!is_generic_name("response"));
        assert!(!is_generic_name("user"));
        assert!(!is_generic_name("login"));
        assert!(is_generic_name("closure_1_6"));
        assert!(is_generic_name("closure_0"));
        assert!(is_generic_name("first"));
    }

    #[test]
    fn test_is_generic_name_reserved() {
        assert!(is_generic_name("default"));
        assert!(is_generic_name("this"));
        assert!(is_generic_name("undefined"));
    }
}
