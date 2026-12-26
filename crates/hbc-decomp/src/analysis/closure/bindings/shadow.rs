// The shadow allocator (IDENTITY_PLAN.md A4a): names chosen once per variable,
// after every body has printed, beside the ones the output has. Nothing it
// chooses is applied. It counts where the two differ, and why.
//
// The walk in bindings.rs says which variables each function uses, itself or in
// a function it creates. Here:
//   1. identities the output rightly prints as one declaration are one variable;
//   2. each variable is declared by the function its slot or register belongs to;
//   3. outermost first, a variable takes the best name it has evidence for that
//      no other variable used in that function, or below it, has.
//
// Scopes are functions, not blocks: two variables of one function that print
// under one name today, neither of them wrong, keep sharing it.
//
// `RUST_LOG=alloc=debug`, with `--no-cache`; `HD_ALLOC_DUMP=<path>` writes one row
// per variable that differs: `module, class, function, variable, today, chosen`.

use super::{variable_key, Ident};
use crate::analysis::closure::info::NameSource;
use crate::analysis::closure::ClosureContext;
use crate::ir::Identity;
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};

pub const TARGET: &str = "alloc";

pub fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| log::log_enabled!(target: TARGET, log::Level::Debug))
}

// How a variable's name today compares with the allocator's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Class {
    Same,
    // Another variable is read or written under its name today. A name of its
    // own is enough: it has a declaration.
    Clash,
    // The same, and nothing here declares it: a new name alone would leave it
    // undeclared (A4d).
    Homeless,
    // Some references print under a name nothing declares.
    Undeclared,
    // It prints under several names, each declared.
    Split,
    // Its slot has a name from better evidence than the one it prints under.
    Weaker,
    // None of these: another variable used in this function has the name, in a
    // block of its own. Right today; functions are the allocator's scopes.
    Taken,
    // A module factory's parameter (`require`, `exports`), or a value of its
    // body that the ESM output prints no declaration for (an import's temporary).
    Module,
    // The function it belongs to is not printed here.
    Outside,
}

impl Class {
    pub fn label(self) -> &'static str {
        match self {
            Class::Same => "same",
            Class::Clash => "clash",
            Class::Homeless => "homeless",
            Class::Undeclared => "undeclared",
            Class::Split => "split",
            Class::Weaker => "weaker",
            Class::Taken => "taken",
            Class::Module => "module",
            Class::Outside => "outside",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Row {
    pub class: Class,
    pub function: u32,
    pub variable: String,
    pub today: String,
    pub chosen: String,
}

// One root's comparison.
#[derive(Debug, Default)]
pub struct Outcome {
    pub counts: BTreeMap<Class, u64>,
    pub rows: Vec<Row>,
    // Names chosen for two variables one function uses: 0 if the allocator works.
    pub left: u64,
    // Variables used outside the function that declares them.
    pub misplaced: u64,
    // References without a variable: the allocator can only keep their names.
    pub bare: u64,
}

// The run's, by module.
#[derive(Debug, Default)]
pub struct Report {
    counts: BTreeMap<Class, u64>,
    rows: Vec<(String, Row)>,
    left: u64,
    misplaced: u64,
    bare: u64,
}

impl Report {
    pub fn add(&mut self, module: &str, o: Outcome) {
        for (class, n) in o.counts {
            *self.counts.entry(class).or_default() += n;
        }
        self.left += o.left;
        self.misplaced += o.misplaced;
        self.bare += o.bare;
        let rows = o.rows.into_iter().map(|r| (module.to_string(), r));
        self.rows.extend(rows);
    }

    pub fn log(&mut self) {
        if !enabled() {
            return;
        }
        let all: u64 = self.counts.values().sum();
        log::debug!(
            target: TARGET,
            "{all} variables, {} names still clash, {} used out of scope, {} references to no variable",
            self.left,
            self.misplaced,
            self.bare
        );
        for (class, n) in &self.counts {
            log::debug!(target: TARGET, "  {:<10} {n:>8}", class.label());
        }
        let Ok(path) = std::env::var("HD_ALLOC_DUMP") else {
            return;
        };
        self.rows.sort();
        let row = |(m, r): &(String, Row)| {
            let class = r.class.label();
            format!(
                "{m}\t{class}\tF{}\t{}\t{}\t{}\n",
                r.function, r.variable, r.today, r.chosen
            )
        };
        let text: String = self.rows.iter().map(row).collect();
        if let Err(e) = std::fs::write(&path, text) {
            log::warn!(target: TARGET, "cannot write {path}: {e}");
        }
    }
}

// What the walk of one root saw.
#[derive(Debug, Default)]
pub struct Seen {
    // Function -> the variables used in it or below, by the name each prints
    // under there, with how many references.
    uses: BTreeMap<u32, BTreeMap<Identity, BTreeMap<String, u64>>>,
    // Function -> names used in it or below that stand for no variable.
    fixed: BTreeMap<u32, BTreeSet<String>>,
    // Function -> the functions it is printed in.
    parents: BTreeMap<u32, BTreeSet<u32>>,
    // Functions, outermost first.
    order: Vec<u32>,
    // The root is a module factory.
    module: bool,
    // References that found another variable: where they stopped looking.
    wrong: BTreeSet<(u32, Identity)>,
    // References nothing declares.
    free: BTreeSet<Identity>,
    // Variables with a declaration of their own.
    declared: BTreeSet<Identity>,
    // Identities printed as one declaration and rightly so.
    one: Vec<Vec<Identity>>,
    // References without a variable.
    bare: u64,
}

impl Seen {
    pub fn new(module: bool) -> Self {
        Seen {
            module,
            ..Seen::default()
        }
    }

    pub fn enter(&mut self, function: u32, within: Option<u32>) {
        if let Entry::Vacant(e) = self.uses.entry(function) {
            e.insert(BTreeMap::new());
            self.order.push(function);
        }
        if let Some(p) = within.filter(|p| *p != function) {
            self.parents.entry(function).or_default().insert(p);
        }
    }

    pub fn used(&mut self, function: u32, id: &Ident, name: &str, n: u64) {
        match id.identity() {
            Some(i) => {
                let names = self.uses.entry(function).or_default().entry(i).or_default();
                match names.get_mut(name) {
                    Some(c) => *c += n,
                    None => {
                        names.insert(name.to_string(), n);
                    }
                }
            }
            None => {
                self.bare += u64::from(!id.global) * n;
                let fixed = self.fixed.entry(function).or_default();
                if !fixed.contains(name) {
                    fixed.insert(name.to_string());
                }
            }
        }
    }

    pub fn wrong(&mut self, function: u32, id: &Ident) {
        self.wrong.extend(id.identity().map(|i| (function, i)));
    }

    pub fn free(&mut self, id: &Ident) {
        self.free.extend(id.identity());
    }

    pub fn declared(&mut self, ids: impl Iterator<Item = Identity>) {
        self.declared.extend(ids);
    }

    pub fn one(&mut self, ids: impl Iterator<Item = Identity>) {
        let ids: Vec<Identity> = ids.collect();
        if ids.len() > 1 {
            self.one.push(ids);
        }
    }

    // The names chosen, against today's.
    pub fn compare(&self, ctx: &ClosureContext) -> Outcome {
        let group = self.groups();
        let of = |i: &Identity| group.get(i).copied().unwrap_or(*i);
        let mut members: BTreeMap<Identity, BTreeSet<Identity>> = BTreeMap::new();
        for i in self.uses.values().flat_map(|m| m.keys()) {
            members.entry(of(i)).or_default().insert(*i);
        }
        let home = |v: &Identity| {
            let mut slots = members[v].iter().filter_map(|i| match i {
                Identity::Slot(s) => Some(ctx.scope_function(s.owner)),
                Identity::Local(_) => None,
            });
            let mut locals = members[v].iter().filter_map(|i| match i {
                Identity::Local(l) => Some(l.function),
                Identity::Slot(_) => None,
            });
            // An async body prints in its wrapper: its variables are declared by
            // the outermost function that uses them.
            let outermost = || {
                let top = self.order.iter().find(|f| {
                    let uses = &self.uses[*f];
                    members[v].iter().any(|i| uses.contains_key(i))
                });
                top.copied()
                    .filter(|_| members[v].iter().all(|i| !self.free.contains(i)))
            };
            slots
                .find(|f| self.uses.contains_key(f))
                .or_else(|| locals.find(|f| self.uses.contains_key(f)))
                .or_else(outermost)
        };

        // The variables each function needs: one used below it and declared at it
        // or above is, whatever a reference found on the way.
        let mut needed: BTreeMap<u32, BTreeSet<Identity>> = self
            .uses
            .iter()
            .map(|(f, m)| (*f, m.keys().map(of).collect()))
            .collect();
        let mut homes: BTreeMap<Identity, Option<u32>> = BTreeMap::new();
        for v in members.keys() {
            homes.insert(*v, home(v));
        }
        let mut open: Vec<(u32, Identity)> = needed
            .iter()
            .flat_map(|(f, vs)| vs.iter().map(|v| (*f, *v)))
            .collect();
        while let Some((f, v)) = open.pop() {
            let Some(end) = homes[&v].filter(|end| *end != f) else {
                continue;
            };
            for p in self.parents.get(&f).into_iter().flatten() {
                // A function printed in two places climbs only the way that
                // leads to its variable.
                if self.within(*p, end) && needed.entry(*p).or_default().insert(v) {
                    open.push((*p, v));
                }
            }
        }

        // Today's names of each variable, most references first.
        let mut today: BTreeMap<Identity, BTreeMap<&str, u64>> = BTreeMap::new();
        for (i, names) in self.uses.values().flatten() {
            let t = today.entry(of(i)).or_default();
            for (n, c) in names {
                *t.entry(n).or_default() += c;
            }
        }
        let wrong: BTreeSet<Identity> = self.wrong.iter().map(|(_, i)| of(i)).collect();
        let free: BTreeSet<Identity> = self.free.iter().map(of).collect();

        let mut chosen: BTreeMap<Identity, String> = BTreeMap::new();
        let mut counts: BTreeMap<Class, u64> = BTreeMap::new();
        let mut rows = Vec::new();
        let mut add = |class: Class, function: u32, v: &Identity, today: String, name: &str| {
            *counts.entry(class).or_default() += 1;
            if class != Class::Same {
                rows.push(Row {
                    class,
                    function,
                    variable: variable_key(&ident(*v), ctx),
                    today,
                    chosen: name.to_string(),
                });
            }
        };
        let spelled = |v: &Identity| {
            let mut names: Vec<(&str, u64)> = today[v].iter().map(|(n, c)| (*n, *c)).collect();
            names.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
            names.into_iter().map(|(n, _)| n).collect::<Vec<_>>()
        };
        // Not declared by anything printed here: the name stays.
        for (v, h) in &homes {
            if h.is_none() {
                let names = spelled(v);
                chosen.insert(*v, names[0].to_string());
                add(Class::Outside, 0, v, names.join(" "), names[0]);
            }
        }
        for f in &self.order {
            let here = &needed[f];
            let mut taken: BTreeMap<String, Option<Identity>> = BTreeMap::new();
            for n in self.fixed.get(f).into_iter().flatten() {
                taken.insert(n.clone(), None);
            }
            let (mut own, outer): (Vec<&Identity>, Vec<&Identity>) =
                here.iter().partition(|v| homes[v] == Some(*f));
            for v in outer {
                if let Some(n) = chosen.get(v) {
                    taken.insert(n.clone(), None);
                }
            }
            // Parameters keep their place in the signature, then slots, which
            // more functions see, then locals.
            own.sort_by_key(|v| {
                let ids = &members[*v];
                let param = |i: &Identity| matches!(i, Identity::Local(l) if l.is_param());
                let slot = |i: &Identity| matches!(i, Identity::Slot(_));
                (!ids.iter().any(param), !ids.iter().any(slot), **v)
            });
            for v in own {
                let names = spelled(v);
                let better = members[v]
                    .iter()
                    .filter_map(|i| slot_evidence(i, ctx))
                    .min()
                    .filter(|(s, n)| *s <= NameSource::Variable && !names.contains(&n.as_str()));
                // What it is named today says nothing when it is a number on a
                // generated name; otherwise today's passes had more evidence
                // than the slot's value.
                let weak = crate::ir::placeholder::parse(names[0]).is_some();
                let base = match &better {
                    Some((_, n)) if weak => n.as_str(),
                    _ => names[0],
                };
                let shares = |by: &Option<Identity>| {
                    by.is_some_and(|o| {
                        !wrong.contains(&o)
                            && !wrong.contains(v)
                            && today[&o].contains_key(base)
                            && today[v].contains_key(base)
                    })
                };
                let name = match taken.get(base) {
                    Some(by) if !shares(by) => (2u32..)
                        .map(|k| format!("{base}{k}"))
                        .find(|n| !taken.contains_key(n))
                        .unwrap_or_default(),
                    _ => base.to_string(),
                };
                let class = if wrong.contains(v) {
                    match members[v].iter().any(|i| self.declared.contains(i)) {
                        true => Class::Clash,
                        false => Class::Homeless,
                    }
                } else if free.contains(v) && self.module && Some(f) == self.order.first() {
                    Class::Module
                } else if free.contains(v) {
                    Class::Undeclared
                } else if names.len() > 1 {
                    Class::Split
                } else if names[0] == name {
                    Class::Same
                } else if base != names[0] {
                    Class::Weaker
                } else {
                    Class::Taken
                };
                add(class, *f, v, names.join(" "), &name);
                taken.insert(name.clone(), Some(*v));
                chosen.insert(*v, name);
            }
        }
        rows.sort();
        // Two variables a function uses under one chosen name, where today's
        // sharing does not already read right.
        let (mut left, mut misplaced) = (0, BTreeSet::new());
        for (f, vars) in &needed {
            let mut by: BTreeMap<&str, Vec<&Identity>> = BTreeMap::new();
            for v in vars {
                // No name helps a function that uses a variable of one it is not
                // printed in: the declaration has to move (A4d).
                if homes[v].is_some_and(|h| !self.within(*f, h)) {
                    misplaced.insert(*v);
                    continue;
                }
                if let Some(n) = chosen.get(v) {
                    by.entry(n).or_default().push(v);
                }
            }
            for (n, vs) in by {
                // Fine where today's sharing already reads right, and where no
                // place the function is printed in has both variables.
                let apart = |a: &Identity, b: &Identity| {
                    let shared = !wrong.contains(a)
                        && !wrong.contains(b)
                        && today[a].contains_key(n)
                        && today[b].contains_key(n);
                    let nested = match (homes[a], homes[b]) {
                        (Some(x), Some(y)) => self.within(x, y) || self.within(y, x),
                        _ => true,
                    };
                    shared || !nested
                };
                let clash = (1..vs.len()).any(|i| vs[..i].iter().any(|a| !apart(a, vs[i])));
                if clash {
                    left += 1;
                    let one = |v: &&Identity| {
                        let key = variable_key(&ident(**v), ctx);
                        format!("{key} of {:?}", homes.get(*v).copied().flatten())
                    };
                    let all: Vec<String> = vs.iter().map(one).collect();
                    log::trace!(target: TARGET, "F{f}: {n} is {}", all.join(", "));
                }
            }
        }
        Outcome {
            counts,
            rows,
            left,
            misplaced: misplaced.len() as u64,
            bare: self.bare,
        }
    }

    // Whether `f` is `top` or printed, at any depth, in it.
    fn within(&self, f: u32, top: u32) -> bool {
        let (mut open, mut met) = (vec![f], BTreeSet::new());
        while let Some(at) = open.pop() {
            if at == top {
                return true;
            }
            if met.insert(at) {
                open.extend(self.parents.get(&at).into_iter().flatten());
            }
        }
        false
    }

    // Identity -> the least identity of its variable.
    fn groups(&self) -> BTreeMap<Identity, Identity> {
        let mut up: BTreeMap<Identity, Identity> = BTreeMap::new();
        fn root(up: &BTreeMap<Identity, Identity>, mut i: Identity) -> Identity {
            while let Some(&p) = up.get(&i) {
                if p == i {
                    break;
                }
                i = p;
            }
            i
        }
        for ids in &self.one {
            for i in ids {
                let (a, b) = (root(&up, ids[0]), root(&up, *i));
                let (low, high) = (a.min(b), a.max(b));
                up.insert(high, low);
                up.entry(low).or_insert(low);
            }
        }
        let keys: Vec<Identity> = up.keys().copied().collect();
        keys.into_iter().map(|i| (i, root(&up, i))).collect()
    }
}

fn ident(i: Identity) -> Ident {
    match i {
        Identity::Slot(s) => Ident {
            slot: Some(s),
            ..Ident::default()
        },
        Identity::Local(l) => Ident::local(l),
    }
}

// The name a slot's value suggests, and how good the evidence is.
fn slot_evidence(i: &Identity, ctx: &ClosureContext) -> Option<(NameSource, String)> {
    let Identity::Slot(s) = i else { return None };
    let info = ctx.function_closures.get(&s.owner)?;
    info.slots.get(&s.slot)?;
    let n = info.derived_slot_name(s.slot);
    Some((n.source, n.text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{LocalRef, SlotRef};

    const OUTER: u32 = 7;
    const INNER: u32 = 8;

    fn slot(owner: u32, slot: u32) -> Ident {
        ident(Identity::Slot(SlotRef { owner, slot }))
    }
    fn reg(function: u32, reg: u32) -> Ident {
        Ident::local(LocalRef { function, reg })
    }
    // OUTER, and INNER printed in it.
    fn seen(uses: &[(u32, Ident, &str)]) -> Seen {
        let mut s = Seen::new(false);
        s.enter(OUTER, None);
        s.enter(INNER, Some(OUTER));
        for (f, id, name) in uses {
            s.used(*f, id, name, 1);
        }
        s
    }
    fn rows(s: &Seen) -> Vec<(Class, String, String)> {
        let o = s.compare(&ClosureContext::new());
        assert_eq!(o.left, 0);
        let row = |r: Row| (r.class, r.variable, r.chosen);
        o.rows.into_iter().map(row).collect()
    }
    fn row(class: Class, variable: &str, chosen: &str) -> (Class, String, String) {
        (class, variable.to_string(), chosen.to_string())
    }

    // INNER's `x` hides the captured `x` it also reads: one of them moves over.
    #[test]
    fn a_local_that_hides_a_capture_gets_a_name_of_its_own() {
        let (outer, inner) = (slot(OUTER, 0), reg(INNER, 1));
        let mut s = seen(&[
            (OUTER, outer, "x"),
            (INNER, outer, "x"),
            (INNER, inner, "x"),
        ]);
        s.wrong(INNER, &outer);
        s.declared(outer.identity().into_iter());
        let clash = |v, n| row(Class::Clash, v, n);
        assert_eq!(
            rows(&s),
            vec![clash("slot F7:0", "x")]
                .into_iter()
                .chain([row(Class::Taken, "reg F8:1", "x2"),])
                .collect::<Vec<_>>()
        );
    }

    // Read only below: the reference stopped at INNER's `x`, so nothing said
    // OUTER needs its own `x`.
    #[test]
    fn a_variable_is_needed_up_to_the_function_that_declares_it() {
        let (outer, inner) = (slot(OUTER, 0), reg(INNER, 1));
        let mut s = seen(&[(INNER, outer, "x"), (INNER, inner, "x")]);
        s.used(OUTER, &reg(OUTER, 2), "x", 1);
        s.wrong(INNER, &outer);
        let chosen: Vec<String> = rows(&s).into_iter().map(|r| r.2).collect();
        // INNER does not see OUTER's register, so both may be `x2`.
        assert_eq!(chosen, vec!["x", "x2", "x2"]);
    }

    // Two registers of one printed declaration are one variable, and two that
    // share a name in separate blocks keep it.
    #[test]
    fn what_reads_right_today_is_left_alone() {
        let (a, b) = (reg(OUTER, 1), reg(OUTER, 2));
        let uses = [(OUTER, a, "x"), (OUTER, b, "x")];
        let mut s = seen(&uses);
        assert!(rows(&s).is_empty());
        s.one([a, b].iter().filter_map(Ident::identity));
        assert!(rows(&s).is_empty());
    }

    // Nothing declares it, so a name of its own does not help it.
    #[test]
    fn a_clash_without_a_declaration_is_counted_apart() {
        let outer = slot(OUTER, 0);
        let mut s = seen(&[(INNER, outer, "x"), (INNER, reg(INNER, 1), "x")]);
        s.wrong(INNER, &outer);
        assert_eq!(rows(&s)[0], row(Class::Homeless, "slot F7:0", "x"));
    }

    // A name that stands for no variable (a global) is not given to one.
    #[test]
    fn a_global_keeps_its_name() {
        let x = reg(INNER, 1);
        let global = Ident {
            global: true,
            ..Ident::default()
        };
        let s = seen(&[(INNER, x, "Promise"), (INNER, global, "Promise")]);
        assert_eq!(rows(&s), vec![row(Class::Taken, "reg F8:1", "Promise2")]);
    }
}
