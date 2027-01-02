// A module factory loads a dependency at every place that requires it, so the same import
// turns up many times, and several named members of one module turn up one by one. Here
// each dependency becomes one import.

use super::esm_lines::{module_mentions, Binds, Export, Import, Line};
use crate::analysis::metro::registry::LoaderKind;
use std::collections::{HashMap, HashSet};

// Drops repeated imports, and merges the named imports of one module into one. Two module
// ids are never one module, even if a heuristic gave them the same name.
pub(super) fn consolidate_imports(imports: Vec<Import>) -> Vec<Import> {
    let mut out: Vec<Import> = Vec::new();
    let mut named: HashMap<(String, Option<i64>), usize> = HashMap::new();
    let mut seen: HashSet<Import> = HashSet::new();
    for import in imports {
        let Binds::Named(specifiers) = &import.binds else {
            if seen.insert(import.clone()) {
                out.push(import);
            }
            continue;
        };
        let first = *named
            .entry((import.module.clone(), import.id))
            .or_insert(out.len());
        match out.get_mut(first).map(|i| &mut i.binds) {
            Some(Binds::Named(all)) => {
                for s in specifiers {
                    if !all.contains(s) {
                        all.push(s.clone());
                    }
                }
            }
            _ => out.push(import),
        }
    }
    out
}

// One local name for each export an import takes: the export's own name if that is among
// them, else the first. The others are renamed to it in the module's code.
pub(super) fn fold_named_aliases(imports: &mut [Import]) -> Vec<(String, String)> {
    let mut all = Vec::new();
    for import in imports {
        let Binds::Named(specifiers) = &mut import.binds else {
            continue;
        };
        let mut kept: Vec<super::esm_lines::Specifier> = Vec::new();
        for s in specifiers.iter() {
            match kept.iter_mut().find(|k| k.export == s.export) {
                None => kept.push(s.clone()),
                Some(k) if s.local == s.export => *k = s.clone(),
                Some(_) => {}
            }
        }
        let mut renames: Vec<(String, String)> = specifiers
            .iter()
            .filter_map(|s| {
                let k = kept.iter().find(|k| k.export == s.export)?;
                (k.local != s.local).then(|| (s.local.clone(), k.local.clone()))
            })
            .collect();
        renames.sort_by(|(a, _), (b, _)| b.len().cmp(&a.len()).then(a.cmp(b)));
        *specifiers = kept;
        all.extend(renames);
    }
    for (old, new) in &all {
        super::text_edits::one_import(old, new);
    }
    all
}

// One import of each whole module from each loader: `require(6159)` and `importDefault(6159)`
// are two values. Gives the other names it went by that the module's code still has, each
// with the name that is left.
pub(super) fn fold_duplicate_defaults(
    imports: &mut Vec<Import>,
    body: &[Line],
    exports: &[Export],
) -> Vec<(String, String)> {
    let mut first: HashMap<(String, Option<i64>, LoaderKind), String> = HashMap::new();
    let mut others = Vec::new();
    imports.retain(|import| {
        let Some(local) = import.whole_name() else {
            return true;
        };
        let source = (import.module.clone(), import.id, import.by);
        let Some(kept) = first.get(&source) else {
            first.insert(source, local.to_string());
            return true;
        };
        if local != kept && module_mentions(body, exports, local) {
            others.push((local.to_string(), kept.clone()));
        }
        false
    });
    others
}

#[cfg(test)]
mod tests {
    use super::super::esm_lines::rename_everywhere;
    use super::*;

    fn printed(imports: &[Import]) -> Vec<String> {
        imports.iter().map(Import::to_string).collect()
    }
    fn whole(local: &str, module: &str, id: i64) -> Import {
        Import::whole(local, module, Some(id))
    }
    fn named(export: &str, local: &str, module: &str, id: i64) -> Import {
        Import::named(export, local, module, Some(id))
    }

    #[test]
    fn collapses_exact_duplicate_default_imports() {
        let input = vec![whole("_curry2", "_curry2", 3251); 3];
        assert_eq!(
            printed(&consolidate_imports(input)),
            ["import * as _curry2 from \"_curry2\" /* 3251 */;"]
        );
    }

    #[test]
    fn merges_named_imports_of_same_module() {
        let input = vec![
            named("sendRequest", "sendRequest", "HTTPUtils", 530),
            named("healthcheck", "healthcheck", "HTTPUtils", 530),
        ];
        assert_eq!(
            printed(&consolidate_imports(input)),
            ["import { sendRequest, healthcheck } from \"HTTPUtils\" /* 530 */;"]
        );
    }

    #[test]
    fn keeps_distinct_sources_separate_and_ordered() {
        let input = vec![
            whole("a", "A", 1),
            named("x", "x", "B", 2),
            whole("a", "A", 1),
            named("y", "y", "B", 2),
        ];
        assert_eq!(
            printed(&consolidate_imports(input)),
            [
                "import * as a from \"A\" /* 1 */;",
                "import { x, y } from \"B\" /* 2 */;",
            ]
        );
    }

    // Distinct Metro ids stay distinct even when a heuristic reused the specifier.
    #[test]
    fn keeps_different_ids_separate() {
        let input = vec![
            whole("_curry2", "_curry2", 3100),
            whole("_curry2", "_curry2", 3159),
            named("x", "x", "M", 1),
            named("y", "y", "M", 2),
        ];
        assert_eq!(consolidate_imports(input.clone()), input);
    }

    #[test]
    fn keeps_distinct_bindings_of_same_module() {
        let input = vec![whole("a", "M", 1), whole("b", "M", 1)];
        assert_eq!(consolidate_imports(input.clone()), input);
    }

    #[test]
    fn keeps_comma_inside_string_export_name() {
        let input = vec![named("foo, bar", "x", "M", 1), named("y", "y", "M", 1)];
        assert_eq!(
            printed(&consolidate_imports(input)),
            ["import { \"foo, bar\" as x, y } from \"M\" /* 1 */;"]
        );
    }

    #[test]
    fn folds_same_export_aliases_and_rewrites_body() {
        let mut imports = consolidate_imports(vec![
            named("MessageType", "MessageType2", "module_1307", 1307),
            named("MessageType", "MessageType", "module_1307", 1307),
            named("MessageType", "MessageType54", "module_1307", 1307),
        ]);
        let mut body = [Line::code("use(MessageType, MessageType2, MessageType54);")];
        let renames = fold_named_aliases(&mut imports);
        rename_everywhere(&renames, &mut body, &mut []);
        assert_eq!(
            printed(&imports),
            ["import { MessageType } from \"module_1307\" /* 1307 */;"]
        );
        assert_eq!(
            body[0].text(),
            "use(MessageType, MessageType, MessageType);"
        );
    }

    #[test]
    fn folds_duplicate_default_imports_of_same_id() {
        let mut imports = vec![
            whole("extractTimestamp", "extractTimestamp", 13),
            whole("extractTimestampAll", "extractTimestamp", 13),
            whole("unread", "extractTimestamp", 13),
        ];
        let body = [Line::code("return extractTimestampAll.age(x);")];
        let others = fold_duplicate_defaults(&mut imports, &body, &[]);
        assert_eq!(
            printed(&imports),
            ["import * as extractTimestamp from \"extractTimestamp\" /* 13 */;"]
        );
        assert_eq!(
            others,
            [("extractTimestampAll".into(), "extractTimestamp".into())]
        );
    }
    // Metro can number its modules with hashes, which do not fit in 32 bits.
    #[test]
    fn two_modules_of_one_name_and_large_ids_stay_two() {
        let input = vec![
            whole("filter", "filter", 16289824355043),
            whole("filter2", "filter", 9710592532331),
        ];
        let mut imports = input.clone();
        let body = [Line::code("use(filter, filter2);")];
        assert!(fold_duplicate_defaults(&mut imports, &body, &[]).is_empty());
        assert_eq!(imports, input);
    }
}
