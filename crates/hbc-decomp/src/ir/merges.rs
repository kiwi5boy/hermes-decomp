// Which variables were merged under one name: the pairs whose store `x = x`
// a pass or codegen dropped (`drop_census::record`), kept for the
// wrong-variable check (analysis/closure/bindings.rs) while it is on.
//
// A dropped pair says the store between the two is not printed, not that
// printing them as one is right. Three rules say when it is, each from
// evidence: `one_value`, `safe` and `same_fixed` here; a fourth, for a store
// whose value is written once, follows the function's statements
// (bindings/flow.rs, `Copies`). What none of them covers is reported.

use super::{Identity, Var};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Mutex;

// (target, value) of a store between two variables.
pub type Pair = (Identity, Identity);

// Dropped pairs, and the verdicts on pairs of one spelling.
#[derive(Debug, Default)]
pub struct Record {
    pub dropped: Vec<Pair>,
    pub judged: HashMap<Pair, bool>,
    // A name a pass reads a function by without a declaration of its own: the
    // function (creation_factory.rs, a factory called from inside itself).
    pub functions: HashMap<Identity, u32>,
    // And one it reads a module by: the hoist (module_hoist/hoist.rs) reuses a
    // binding the factory has, by its name, where no `let` says which variable
    // that is.
    pub modules: HashMap<Identity, Fixed>,
    // The creators of a shared function, as `ClosureContext::shared_creations`
    // had them before the pass gave it one factory; under the factory too.
    pub creators: HashMap<u32, Creators>,
}

pub type Creators = BTreeMap<u32, BTreeSet<(u32, Option<u32>)>>;

static RECORD: Mutex<Option<Record>> = Mutex::new(None);

thread_local! {
    // The pairs dropped while one top-level function renders, which happens on
    // one thread: another function's are not its business, and reading them
    // would depend on which rendered first.
    static HERE: RefCell<Option<Vec<Pair>>> = const { RefCell::new(None) };
}

fn with(f: impl FnOnce(&mut Record)) {
    if let Ok(mut r) = RECORD.lock() {
        f(r.get_or_insert_with(Record::default));
    }
}

// A store between two variables of one spelling is being dropped.
pub fn dropped(target: &Var, value: &Var) {
    let (Some(a), Some(b)) = (target.identity(), value.identity()) else {
        return;
    };
    if a == b {
        return;
    }
    let here = HERE.with(|h| match h.borrow_mut().as_mut() {
        Some(h) => {
            h.push((a, b));
            true
        }
        None => false,
    });
    if !here {
        with(|r| r.dropped.push((a, b)));
    }
}

// Whether printing the pair as one reads the same as the bytecode in the body
// that stores one into the other (`same_spelling::Uses::merge_is_safe`), asked with
// the store still in place. One no wins over any yes: a body is asked about
// as it changes.
pub fn judged(pair: Pair, safe: bool) {
    with(|r| {
        r.judged
            .entry(pair)
            .and_modify(|s| *s &= safe)
            .or_insert(safe);
    });
}

pub fn names_function(v: &Var, function: u32) {
    if let Some(id) = v.identity() {
        with(|r| {
            r.functions.insert(id, function);
        });
    }
}

pub fn names_module(v: &Var, loader: &str, module: u32) {
    if let Some(id) = v.identity() {
        with(|r| {
            r.modules
                .insert(id, Fixed::Module(loader.to_string(), i64::from(module)));
        });
    }
}

pub fn had_creators(function: u32, factory: u32, creators: Creators) {
    with(|r| {
        r.creators.insert(factory, creators.clone());
        r.creators.insert(function, creators);
    });
}

pub fn start_here() {
    HERE.with(|h| *h.borrow_mut() = Some(Vec::new()));
}

pub fn take_here() -> Vec<Pair> {
    HERE.with(|h| h.borrow_mut().take()).unwrap_or_default()
}

pub fn take() -> Record {
    RECORD
        .lock()
        .ok()
        .and_then(|mut r| r.take())
        .unwrap_or_default()
}

// A value that is the same whenever it is read, by what makes it: `this` of a
// function, a module's exports through one loader.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Fixed {
    This(u32),
    Module(String, i64),
    // What a variable written once holds: a copy of it.
    Of(Identity),
}

// What the program writes into each variable.
#[derive(Debug, Default)]
pub struct Writes {
    // Every write but a copy between two variables: those are `copies`.
    pub count: HashMap<Identity, u32>,
    pub copies: Vec<Pair>,
    // The functions writing it.
    pub by: HashMap<Identity, HashSet<u32>>,
    // The values, `None` one that is not fixed.
    pub fixed: HashMap<Identity, HashSet<Option<Fixed>>>,
}

// The merged variables in classes, and how often each class is written.
#[derive(Debug, Default)]
pub struct Merges {
    parent: HashMap<Identity, Identity>,
    count: HashMap<Identity, u32>,
    pairs: HashSet<Pair>,
    judged: HashMap<Pair, bool>,
    by: HashMap<Identity, HashSet<u32>>,
    fixed: HashMap<Identity, HashSet<Option<Fixed>>>,
    // Written once, not by a copy.
    once: HashSet<Identity>,
}

impl Merges {
    pub fn new(record: Record, writes: Writes) -> Self {
        let copied: HashSet<Identity> = writes.copies.iter().map(|(t, _)| *t).collect();
        let once = (writes.count.iter())
            .filter(|(i, n)| **n == 1 && !copied.contains(i))
            .map(|(i, _)| *i)
            .collect();
        let mut m = Merges {
            once,
            pairs: record.dropped.iter().copied().collect(),
            judged: record.judged,
            by: writes.by,
            fixed: writes.fixed,
            ..Merges::default()
        };
        for (id, module) in record.modules {
            m.fixed.entry(id).or_default().insert(Some(module));
        }
        for &(a, b) in &record.dropped {
            m.union(a, b);
        }
        for (&id, &n) in &writes.count {
            *m.count.entry(m.find(id)).or_default() += n;
        }
        for &(t, v) in &writes.copies {
            let (t, v) = (m.find(t), m.find(v));
            if t != v {
                *m.count.entry(t).or_default() += 1;
            }
        }
        m
    }

    fn find(&self, mut id: Identity) -> Identity {
        while let Some(&p) = self.parent.get(&id) {
            id = p;
        }
        id
    }

    fn union(&mut self, a: Identity, b: Identity) {
        let (a, b) = (self.find(a), self.find(b));
        if a != b {
            self.parent.insert(a, b);
        }
    }

    // Whether the store `target = value` was dropped, anywhere or (`also`) as
    // the function at hand rendered.
    pub fn copied(&self, target: Identity, value: Identity, also: &[Pair]) -> bool {
        self.pairs.contains(&(target, value)) || also.contains(&(target, value))
    }

    // Whether `a` and `b`, joined by dropped stores (`also` adds the ones of
    // the function being rendered), hold one value: the variables of their
    // class are given a value once between them, a parameter's being the one
    // its caller passes. Each dropped store then copied that value, so
    // whichever of them a name is read as, it reads the same. (A read before
    // the store runs is `undefined` in the bytecode and may not be as printed:
    // that is an order of statements, which this does not judge.)
    pub fn one_value(&self, a: Identity, b: Identity, also: &[Pair]) -> bool {
        let mut class = vec![self.find(a)];
        let mut i = 0;
        while i < class.len() {
            for &(x, y) in also {
                let (x, y) = (self.find(x), self.find(y));
                for (from, to) in [(x, y), (y, x)] {
                    if from == class[i] && !class.contains(&to) {
                        class.push(to);
                    }
                }
            }
            i += 1;
        }
        class.contains(&self.find(b))
            && class
                .iter()
                .map(|c| self.count.get(c).copied().unwrap_or(0))
                .sum::<u32>()
                <= 1
    }

    // Whether the body storing one into the other was judged, with the store
    // still there, to read the same with the two printed as one. The verdict
    // is about that body's own statements, so it holds only when no other
    // function writes either.
    pub fn safe(&self, a: Identity, b: Identity) -> bool {
        let verdicts = [self.judged.get(&(a, b)), self.judged.get(&(b, a))];
        let writers: HashSet<u32> = [a, b]
            .iter()
            .filter_map(|i| self.by.get(i))
            .flatten()
            .copied()
            .collect();
        verdicts.iter().flatten().count() > 0
            && verdicts.iter().flatten().all(|v| **v)
            && writers.len() <= 1
    }

    // Whether every write of either gives it one same fixed value: `this`, a
    // module, or a copy of one variable that is itself written once.
    pub fn same_fixed(&self, a: Identity, b: Identity) -> bool {
        let a = self.value_of(a, 0);
        a.is_some() && a == self.value_of(b, 0)
    }

    fn value_of(&self, i: Identity, depth: u32) -> Option<Fixed> {
        let none = HashSet::new();
        let values = self.fixed.get(&i).unwrap_or(&none);
        let mut values = values.iter();
        match (values.next(), values.next()) {
            // A parameter nothing here writes.
            (None, _) => matches!(i, Identity::Local(l) if l.is_param()).then_some(Fixed::Of(i)),
            (Some(Some(Fixed::Of(j))), None) if depth < 8 => self.value_of(*j, depth + 1),
            (Some(Some(Fixed::Of(_))), None) => None,
            (Some(Some(v)), None) => Some(v.clone()),
            (Some(None), None) if self.once.contains(&i) => Some(Fixed::Of(i)),
            _ => None,
        }
    }
}
