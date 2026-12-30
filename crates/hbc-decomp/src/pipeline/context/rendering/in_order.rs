// Every nested function printed once: those that make none first, then each when all it
// makes are printed, so what stands in its text is final.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use rayon::prelude::*;

use super::{missing, PipelineContext};
use crate::analysis::closure::bindings::Bodies;
use crate::file::BytecodeFile;
use crate::transforms::FunctionText;

// Upper bound on the total text held in memory across all bodies. A whole-bundle
// output is about 130 MB; ten times that is far past what any nesting needs, and
// the machine that runs this has 16 GB.
const MAX_TEXT: usize = 1_200_000_000;
// The largest text one function may reach. A real one is far smaller; anything past
// this is nesting that repeats.
const MAX_BODY: usize = 32_000_000;

impl PipelineContext {
    // `built`: those of `bodies` rebuilt from bytecode (`missing.rs`).
    pub(super) fn print_bodies(
        &self,
        file: &BytecodeFile,
        bodies: &Bodies,
        built: &BTreeSet<u32>,
        imports: &Arc<BTreeMap<u32, String>>,
    ) -> BTreeMap<u32, FunctionText> {
        let mut order = Order::of(bodies);
        let mut printed = Arc::new(BTreeMap::new());
        let nothing = Arc::new(BTreeMap::new());
        let mut size = 0usize;
        while let Some(ready) = order.next() {
            let within = if size > MAX_TEXT { &nothing } else { &printed };
            let texts: Vec<(u32, FunctionText)> = ready
                .par_iter()
                .map(|&id| {
                    let body = &bodies[&id];
                    let print = |within| {
                        let body = (body.0.as_slice(), body.1.as_slice());
                        self.render_one_body(file, id, body, bodies, within, Some(imports))
                    };
                    let text = print(within);
                    if text.as_str().len() > MAX_BODY {
                        log::debug!("[pipeline] inline bodies: F{id} is over the size cap");
                        return (id, print(&nothing));
                    }
                    (id, text)
                })
                .collect();
            let printed = Arc::make_mut(&mut printed);
            for (id, text) in texts {
                if !built.contains(&id) || missing::worth_keeping(&text) {
                    size += text.as_str().len();
                    printed.insert(id, text);
                }
            }
        }
        Arc::unwrap_or_clone(printed)
    }
}

// Which functions can print next.
struct Order {
    makes: BTreeMap<u32, Vec<u32>>,
    makers: BTreeMap<u32, Vec<u32>>,
    // How many of those it makes each has to wait for.
    waiting: BTreeMap<u32, usize>,
    ready: Vec<u32>,
}

impl Order {
    fn of(bodies: &Bodies) -> Self {
        let makes: BTreeMap<u32, Vec<u32>> = bodies
            .par_iter()
            .map(|(&id, (_, body))| {
                let mut made = Vec::new();
                super::collect_function_refs(body, &mut made);
                // One that makes itself has a hole there.
                made.retain(|m| *m != id && bodies.contains_key(m));
                made.sort_unstable();
                made.dedup();
                (id, made)
            })
            .collect();
        let mut makers: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        for (&id, made) in &makes {
            for &m in made {
                makers.entry(m).or_default().push(id);
            }
        }
        let (ready, waiting) = makes
            .iter()
            .map(|(&id, m)| (id, m.len()))
            .partition::<Vec<_>, _>(|w| w.1 == 0);
        Order {
            makes,
            makers,
            waiting: waiting.into_iter().collect(),
            ready: ready.into_iter().map(|w| w.0).collect(),
        }
    }

    // The ones ready now; those before are printed. `None` when all are.
    fn next(&mut self) -> Option<Vec<u32>> {
        let mut ready = std::mem::take(&mut self.ready);
        if ready.is_empty() {
            let id = self.in_a_circle()?;
            log::debug!("[pipeline] inline bodies: F{id} makes itself through another");
            self.waiting.remove(&id);
            ready.push(id);
        }
        for id in &ready {
            for by in self.makers.get(id).into_iter().flatten() {
                if let Some(left) = self.waiting.get_mut(by) {
                    *left -= 1;
                    if *left == 0 {
                        self.waiting.remove(by);
                        self.ready.push(*by);
                    }
                }
            }
        }
        Some(ready)
    }

    // One of those left that waits for itself: it prints with a hole for what it makes.
    fn in_a_circle(&self) -> Option<u32> {
        let mut at = *self.waiting.keys().next()?;
        let mut seen = BTreeSet::new();
        while seen.insert(at) {
            at = *(self.makes[&at].iter()).find(|m| self.waiting.contains_key(m))?;
        }
        Some(at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{Expression, FunctionId, Statement};

    fn waves(makes: &[(u32, &[u32])]) -> Vec<Vec<u32>> {
        let function = |&id: &u32| {
            Statement::Expr(Expression::Function {
                id: FunctionId(id),
                name: None,
                is_arrow: false,
                is_async: false,
                is_generator: false,
                env: None,
            })
        };
        let body = |made: &[u32]| (Vec::new(), made.iter().map(function).collect());
        let bodies: Bodies = makes.iter().map(|(id, made)| (*id, body(made))).collect();
        let mut order = Order::of(&bodies);
        std::iter::from_fn(|| order.next()).collect()
    }

    #[test]
    fn a_function_waits_for_those_it_makes() {
        // 9 has no body, 4 is made twice.
        let makes: &[(u32, &[u32])] = &[(1, &[2, 4]), (2, &[4, 9]), (3, &[]), (4, &[]), (5, &[5])];
        assert_eq!(waves(makes), [vec![3, 4, 5], vec![2], vec![1]]);
    }

    #[test]
    fn a_circle_is_entered_once() {
        let makes: &[(u32, &[u32])] = &[(1, &[2]), (2, &[3]), (3, &[2, 4]), (4, &[])];
        assert_eq!(waves(makes), [vec![4], vec![2], vec![1, 3]]);
    }
}
