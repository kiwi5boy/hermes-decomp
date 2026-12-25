use std::collections::BTreeMap;
use std::collections::HashSet;

// A link between two function parameters, used for cross-function name propagation.
// When function A passes its parameter `src_param` to function B's parameter `dst_param`,
// the name inferred for one can propagate to the other.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct ParamLink {
    pub src_func: u32,
    pub src_param: u32,
    pub dst_func: u32,
    pub dst_param: u32,
    // The name the call goes by, where it can say what it is given
    // (`callee_words`).
    #[serde(skip)]
    pub callee: Option<String>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct GlobalAnalysis {
    pub param_names: BTreeMap<u32, Vec<Option<String>>>, // FunctionID -> [Param Names]
    pub param_links: Vec<ParamLink>,
    pub graph: crate::analysis::ipa::graph::CallGraph,
    pub dead_code: HashSet<u32>,
    // What a builtin calls the parameter passed to it (`builtin_signatures`), for
    // `name_by_builtins`.
    #[serde(skip)]
    pub builtin_names: BTreeMap<(u32, u32), &'static str>,
}

impl Default for GlobalAnalysis {
    fn default() -> Self {
        Self::new()
    }
}

impl GlobalAnalysis {
    pub fn new() -> Self {
        Self {
            param_names: BTreeMap::new(),
            param_links: Vec::new(),
            graph: crate::analysis::ipa::graph::CallGraph::new(),
            dead_code: HashSet::new(),
            builtin_names: BTreeMap::new(),
        }
    }

    /// Name the parameters nothing else named after the builtin they are passed
    /// to. For the end of naming: any other name knows more of the value, and an
    /// object key in a nested function (`{ canvas }`) only names a parameter that
    /// has none. Returns how many it named.
    pub fn name_by_builtins(&mut self) -> usize {
        let mut named = 0;
        for (&(func_id, idx), base) in &self.builtin_names {
            let idx = idx as usize;
            let entry = self.param_names.entry(func_id).or_default();
            if entry.len() <= idx {
                entry.resize(idx + 1, None);
            }
            if entry[idx].is_none() {
                let used = entry.iter().flatten().cloned().collect();
                entry[idx] = Some(super::unused_name(base, &used));
                named += 1;
            }
        }
        named
    }
}
