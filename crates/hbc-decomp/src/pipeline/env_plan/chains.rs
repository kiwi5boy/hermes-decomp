// The chain of scopes above a function or a block, as the plan counts levels on it, and
// what an access some levels up it reads.

use super::{above, Creators, ScopeRef, Sites};
use crate::analysis::closure::scope_graph::Scope;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};

// What a walk up the chains reads, by reference: the plan is written meanwhile.
#[derive(Clone, Copy)]
pub(super) struct Chains<'a> {
    pub(super) shared: &'a BTreeMap<u32, Creators>,
    pub(super) parents: &'a BTreeMap<u32, ScopeRef>,
    pub(super) blocks: &'a BTreeMap<(u32, u32), ScopeRef>,
    // The functions placed with their creator: which, and how many levels above it.
    pub(super) follows: &'a HashMap<u32, (u32, u32)>,
    pub(super) built_on: &'a HashMap<ScopeRef, u32>,
}

// What a closure access the graph left unresolved reads on the installed chain, when that
// reading holds for every creator: through a shared function, the creation scope itself is
// renamed per copy, and a scope past it must be the same from every creation scope (S3.4).
// `Err(Some((g, up)))`: the creation scopes of `g` disagree `up` levels
// above them, so there is no single answer (`shared_uppers`, or an
// explicit unknown). `Err(None)`: the chain breaks
// (a link the graph does not have), and the level model's walk up the
// lexical parents stays, being right more often than not.
//
// A block the graph has no parent for was built on some level of its own
// function's chain, so the walk goes on from there (`built_on`). Round a circle it comes
// back to a question already being asked, which adds nothing to the ways out of the
// circle: regenerator's async iterator, whose callbacks create each other (CoachRX
// module 177).
pub(super) type Answer = std::result::Result<ScopeRef, Option<(u32, u32)>>;
type Question = (ScopeRef, u32);

// An answer, with what it rests on: the questions met on the way to it, and
// of those the ones already open, which gave none. Asked again, it is the
// same wherever just those are open.
#[derive(Clone)]
struct Known {
    met: BTreeSet<Question>,
    cut: BTreeSet<Question>,
    answer: Answer,
}

// The questions open, and the answers known. Creators share creators of
// their own, round circles too, and each path to one asked it again:
// fifteen Discord functions made 120 million calls.
#[derive(Default)]
pub(super) struct Asked {
    open: BTreeSet<Question>,
    known: HashMap<Question, Vec<Known>>,
    // What the question being answered has met so far.
    met: BTreeSet<Question>,
    cut: BTreeSet<Question>,
}

impl Asked {
    fn recall(&self, q: &Question) -> Option<Known> {
        self.known
            .get(q)?
            .iter()
            .find(|k| {
                k.met
                    .iter()
                    .all(|m| self.open.contains(m) == k.cut.contains(m))
            })
            .cloned()
    }
}

// What the creators of `g` say together, each asked `rest` levels up.
fn agree(from: ScopeRef, g: u32, rest: u32, each: &[(ScopeRef, Answer)]) -> Answer {
    if let Some(e) = each.iter().find_map(|(_, a)| a.err().flatten()) {
        return Err(Some(e));
    }
    let answers: Vec<ScopeRef> = each.iter().filter_map(|(_, a)| a.ok()).collect();
    let first = *answers.first().ok_or(None)?;
    if answers.iter().any(|a| *a != first) {
        if log::log_enabled!(target: "unknown_env", log::Level::Trace) {
            log::trace!(target: "unknown_env", "{from:?} via F{g} rest {rest}: {each:?}");
        }
        return Err(Some((g, rest)));
    }
    // Every creator with an answer reaches `first` at
    // level `n`: that is the read, whether or not `g`
    // keeps a parent of its own (a function that
    // creates itself keeps none).
    Ok(first)
}

impl Chains<'_> {
    // The scope one level up.
    pub(super) fn above(&self, at: ScopeRef) -> Option<ScopeRef> {
        above(self.parents, self.blocks, at)
    }

    // The scope `n` levels up.
    pub(super) fn walk(&self, from: ScopeRef, n: u32) -> Option<ScopeRef> {
        (0..n).try_fold(from, |at, _| self.above(at))
    }

    // The level that reaches `s` from `f`: its own scopes directly, anything
    // else as the hops up its chain -- the chain of parents installed here,
    // which is the one `slot_owner` will walk, not the graph's own: a level
    // every creator of a shared function reaches the same way is one answer
    // to the graph and none to a single parent link.
    pub(super) fn level_for(&self, sites: &Sites, f: u32, s: Scope) -> Option<u32> {
        match s {
            Scope::Fn(g) if g == f => return Some(0),
            Scope::Created(g, site) if g == f => return sites.level(f, site),
            _ => {}
        }
        let want = sites.scope_ref(s)?;
        let mut cur: ScopeRef = (f, None);
        for k in 1..=64u32 {
            cur = self.above(cur)?;
            if cur == want {
                return Some(k);
            }
        }
        None
    }

    pub(super) fn answer(&self, from: ScopeRef, n: u32, asked: &mut Asked) -> Answer {
        let mut cur = from;
        // How far `cur` is from the end, which a function placed with its
        // creator moves: its level 1 is a level of the creator's.
        let mut n = n;
        let mut k = 0;
        while k < n {
            if let Some(&m) = self.built_on.get(&cur) {
                cur = (cur.0, None);
                n += m - 1;
                if n > 64 {
                    return Err(None);
                }
                continue;
            }
            if let (g, None) = cur {
                if let Some(&(creator, level)) = self.follows.get(&g) {
                    cur = (creator, None);
                    n += level - 1;
                    if n > 64 {
                        return Err(None);
                    }
                    continue;
                }
                let rest = n - k - 1;
                if let Some(creators) = self.shared.get(&g).filter(|_| rest > 0) {
                    return self.ask_creators(from, g, rest, creators, asked);
                }
            }
            cur = self.above(cur).ok_or(None)?;
            k += 1;
        }
        Ok(cur)
    }

    // What is `rest` levels above every creation scope of the shared function `g`.
    //
    // A creator whose scope the walk cannot leave is
    // a copy hermesc inlined: the callee's scope made
    // again in the caller (`startUploadTask` inlined in
    // its caller, or a recursive `onTTFB` helper into
    // itself), its parent the closure's environment or
    // a level the graph leaves unresolved. Above the
    // copy, the closure reads the scopes the callee's
    // own creation reaches, so the creators with an
    // answer decide; they still have to agree.
    fn ask_creators(
        &self,
        from: ScopeRef,
        g: u32,
        rest: u32,
        creators: &Creators,
        asked: &mut Asked,
    ) -> Answer {
        let q = ((g, None), rest);
        if asked.open.contains(&q) {
            asked.met.insert(q);
            asked.cut.insert(q);
            return Err(None);
        }
        if let Some(known) = asked.recall(&q) {
            asked.met.extend(known.met);
            asked.cut.extend(known.cut);
            return known.answer;
        }
        let met = std::mem::replace(&mut asked.met, [q].into());
        let cut = std::mem::take(&mut asked.cut);
        asked.open.insert(q);
        let mut each = Vec::new();
        for &s in creators.values().flatten() {
            each.push((s, self.answer(s, rest, asked)));
        }
        asked.open.remove(&q);
        // Open for what it asked, whoever asks it.
        asked.cut.remove(&q);
        let known = Known {
            met: std::mem::replace(&mut asked.met, met),
            cut: std::mem::replace(&mut asked.cut, cut),
            answer: agree(from, g, rest, &each),
        };
        asked.met.extend(known.met.iter().copied());
        asked.cut.extend(known.cut.iter().copied());
        let agreed = known.answer;
        asked.known.entry(q).or_default().push(known);
        agreed
    }

    // `answer` as one scope: not the scope a shared function was created with,
    // which each creator's copy reads for itself.
    pub(super) fn one_scope(
        &self,
        mut f: u32,
        mut n: u32,
        asked: &RefCell<Asked>,
    ) -> Option<ScopeRef> {
        let ask = |f: u32, n: u32| self.answer((f, None), n, &mut asked.borrow_mut()).ok();
        loop {
            let inner = ask(f, n.checked_sub(1)?)?;
            if inner.1.is_none() {
                if self.shared.contains_key(&inner.0) {
                    return None;
                }
                if let Some(&(creator, level)) = self.follows.get(&inner.0) {
                    (f, n) = (creator, level);
                    continue;
                }
            }
            return ask(f, n);
        }
    }

    // `up` levels above each creation scope of `g`, where every one has its
    // own answer there, and never a scope `g` is itself created on. Not past
    // another shared function on the way, whose first creator would speak for
    // the rest; up to the scope that one was created on is fine, which its own
    // copies rename in this body too.
    pub(super) fn uppers_of(&self, g: u32, up: u32) -> Option<BTreeMap<ScopeRef, ScopeRef>> {
        self.parents.get(&g)?;
        let creators = self.shared.get(&g)?;
        let mut out = BTreeMap::new();
        for &s in creators.values().flatten() {
            out.insert(s, self.upper(s, up)?);
        }
        let created: BTreeSet<_> = creators.values().flatten().collect();
        (!out.values().any(|at| created.contains(at))).then_some(out)
    }

    // Every one of `creators`' scopes has a scope `up` levels above, as in `uppers_of`.
    pub(super) fn own_uppers(&self, creators: &Creators, up: u32) -> bool {
        let made: BTreeSet<_> = creators.values().flatten().collect();
        made.iter()
            .all(|&&s| self.upper(s, up).is_some_and(|at| !made.contains(&at)))
    }

    // The scope `up` levels above `from`, not past a shared function or one placed with
    // its creator.
    pub(super) fn upper(&self, from: ScopeRef, up: u32) -> Option<ScopeRef> {
        let mut at = from;
        for hop in 1..=up {
            if hop < up
                && at.1.is_none()
                && (self.shared.contains_key(&at.0) || self.follows.contains_key(&at.0))
            {
                return None;
            }
            at = self.above(at)?;
        }
        Some(at)
    }
}
