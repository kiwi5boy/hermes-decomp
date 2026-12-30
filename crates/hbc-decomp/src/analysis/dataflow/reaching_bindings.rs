// Reaching definitions over the structured IR, keyed by binding.
//
// The question a caller asks is "at this point, what is this name defined as".
// The answer is only usable when exactly one definition reaches, so the lattice
// carries that distinction directly: a name reached by two different definitions
// becomes `Many` and the caller is told it does not know, rather than being handed
// whichever one a tree walk happened to visit last.
//
// A write whose value cannot be summarised also lands on `Many`. That is the point
// of doing this over the flow: `x = require(4)` inside a loop that later does
// `x = something_else` must not leave `x` looking like module 4.

use super::{Analysis, Fact};
use crate::ir::Statement;
use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reach<P> {
    // Exactly one definition reaches this point.
    One(P),
    // Two or more definitions reach, or one whose value could not be summarised.
    Many,
}

// The definitions by name, in shards that copies share until one of them writes there.
// An `if` copies the whole fact twice and joins the copies: in a function with
// thousands of names and of branches, whole maps never finished. Joining skips the
// shards neither branch wrote.
#[derive(Debug, Clone)]
pub struct Defs<P> {
    // A power of two of them, more as the names grow.
    shards: Vec<Rc<Shard<P>>>,
    len: usize,
}

type Shard<P> = BTreeMap<String, Reach<P>>;

const NAMES_PER_SHARD: usize = 32;

impl<P> Default for Defs<P> {
    fn default() -> Self {
        Defs {
            shards: vec![Rc::new(BTreeMap::new())],
            len: 0,
        }
    }
}

impl<P: Clone + PartialEq> Defs<P> {
    pub fn new() -> Self {
        Self::default()
    }

    fn shard_of(&self, key: &str) -> usize {
        if self.shards.len() == 1 {
            return 0;
        }
        let mut hasher = DefaultHasher::new();
        key.hash(&mut hasher);
        hasher.finish() as usize & (self.shards.len() - 1)
    }

    fn spread_to(&mut self, shards: usize) {
        let empty = std::iter::repeat_with(Rc::default).take(shards).collect();
        let old = std::mem::replace(&mut self.shards, empty);
        for shard in old {
            for (key, reach) in Rc::unwrap_or_clone(shard) {
                let at = self.shard_of(&key);
                Rc::make_mut(&mut self.shards[at]).insert(key, reach);
            }
        }
    }

    // What reaches here under `key`, ambiguous or not.
    pub fn reach(&self, key: &str) -> Option<&Reach<P>> {
        self.shards[self.shard_of(key)].get(key)
    }

    pub fn insert(&mut self, key: String, reach: Reach<P>) {
        if self.len >= NAMES_PER_SHARD * self.shards.len() {
            self.spread_to(self.shards.len() * 4);
        }
        let at = self.shard_of(&key);
        if Rc::make_mut(&mut self.shards[at])
            .insert(key, reach)
            .is_none()
        {
            self.len += 1;
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = (&String, &Reach<P>)> {
        self.shards.iter().flat_map(|shard| shard.iter())
    }

    // The single definition of `key` reaching here, or `None` when the name is
    // undefined at this point or carries more than one definition.
    pub fn get(&self, key: &str) -> Option<&P> {
        match self.reach(key) {
            Some(Reach::One(p)) => Some(p),
            _ => None,
        }
    }

    pub fn is_ambiguous(&self, key: &str) -> bool {
        matches!(self.reach(key), Some(Reach::Many))
    }

    fn define(&mut self, key: String, payload: Option<P>) {
        let entry = match payload {
            Some(p) => Reach::One(p),
            None => Reach::Many,
        };
        self.insert(key, entry);
    }
}

impl<P: Clone + PartialEq> Fact for Defs<P> {
    // The question this domain answers is "of the definitions that can reach this
    // point, is there exactly one". A path that defines nothing contributes no
    // definition, so it neither supplies nor destroys one: an entry present on one
    // side and absent on the other survives. Only two different definitions
    // actually reaching the same point make the answer `Many`.
    //
    // That is deliberately a may-reach domain rather than a must-be-defined one.
    // Asking whether a name is definitely bound is a different question, and
    // answering it here would report every branch local definition as unknown and
    // cost the call graph most of its edges.
    fn join(&mut self, other: &Self) -> bool {
        let mut changed = false;
        for (at, shard) in other.shards.iter().enumerate() {
            let shared =
                self.shards.len() == other.shards.len() && Rc::ptr_eq(&self.shards[at], shard);
            if shared {
                continue;
            }
            for (key, theirs) in shard.iter() {
                match self.reach(key) {
                    Some(ours) if ours == theirs => {}
                    Some(Reach::Many) => {}
                    Some(Reach::One(_)) => {
                        self.insert(key.clone(), Reach::Many);
                        changed = true;
                    }
                    None => {
                        self.insert(key.clone(), theirs.clone());
                        changed = true;
                    }
                }
            }
        }
        changed
    }
}

// What a statement does to the set of definitions. `Some((key, Some(payload)))`
// records a definition the caller could summarise, `Some((key, None))` a write it
// could not, and `None` a statement that defines nothing.
//
// The extractor is handed the definitions in force at that point, because a
// summary usually depends on them: `y = x.default` only means a module when `x`
// is already known to be one.
pub type Extract<P> = dyn Fn(&Statement, &Defs<P>) -> Option<(String, Option<P>)>;

pub struct ReachingDefinitions<'e, P> {
    extract: &'e Extract<P>,
}

impl<'e, P> ReachingDefinitions<'e, P> {
    pub fn new(extract: &'e Extract<P>) -> Self {
        ReachingDefinitions { extract }
    }
}

impl<P: Clone + PartialEq> Analysis for ReachingDefinitions<'_, P> {
    type Fact = Defs<P>;

    fn transfer(&self, stmt: &Statement, fact: &mut Self::Fact) {
        if let Some((key, payload)) = (self.extract)(stmt, fact) {
            fact.define(key, payload);
        }
    }

    // A loop or catch head binds its name to a value this analysis cannot see, so
    // it is known to exist and known not to be summarisable.
    fn declare(&self, name: &str, fact: &mut Self::Fact) {
        fact.define(name.to_string(), None);
    }
}
