// SC2c (SELF_CREATING_SHARED_PLAN.md): a shared function that creates itself,
// given a factory over its creation scope.
//
// hermesc inlined a helper (`chainable(pattern)`) into a function and into its
// callers, and the helper creates the function: so the function is created by
// each caller, on a block the caller built, and by itself, on a block it
// builds. Each creation reads its own block. One declaration reads one block
// for all of them, and a copy per site needs a copy for the site inside the
// copy, without end.
//
// When only the function writes its creation block, if anything does, once the
// slots it reads are filled, the block's values are fixed at the
// creation, and the function is exactly a factory over them:
//
//     function optional_of(pattern) { return function optional() { … optional_of(obj) … }; }
//
// with every creation site, outer or inner, a call `optional_of(obj)`. The
// factory is a synthetic function (an id from `FIRST_FACTORY_ID`) whose
// parameters are the slots read; the function's reads of the slots become
// reads of those parameters. A slot it only stores, for the creator to read,
// is a parameter that stores it (`setter`), and one something else changes later is a
// parameter that reads it (`getter`). Anything else stays as it is.
//
// A function that only a callback of its own creates again is the same case: a list's item
// callback, whose nested lists go through an inlined copy of the same `map` call. Those
// wait until B2 and B3 have had their turn (`Turn::Callbacks`): put back as a function,
// the copies no longer make each other.

mod filled;
mod getter;
mod lowered;
mod setter;

use crate::analysis::ClosureContext;
use crate::ir::{
    AssignTarget, Binding, Constant, Expression, FunctionId, LocalRef, MutVisitor, SlotRef,
    Statement, Value, Var, Visitor,
};
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};

// Synthetic function ids for the factories: below the shared-body copies
// (`0x4000_0000`) and the block-scope ids at the top of the range.
pub const FIRST_FACTORY_ID: u32 = 0x3000_0000;

pub fn is_factory(id: u32) -> bool {
    (FIRST_FACTORY_ID..super::call_originals::FIRST_HELPER_ID).contains(&id)
}

// The scope a creation site of `f` in `g` creates it on.
pub(super) fn site_scope(ctx: &ClosureContext, f: u32, g: u32, env: Option<u32>) -> Option<u32> {
    let scopes = ctx.shared_creations.get(&f)?.get(&g)?;
    let owners: BTreeSet<u32> = scopes
        .iter()
        .filter_map(|r| ctx.known_scope_id(*r))
        .collect();
    if owners.len() == 1 {
        return owners.into_iter().next();
    }
    let owner = match env? {
        0 => g,
        l if l >= crate::ir::NESTED_ENV_LEVEL_BASE => *ctx.block_index.get(&(g, l))?,
        _ => return None,
    };
    owners.contains(&owner).then_some(owner)
}

// The environment each creation of `f` in `stmts` is on.
fn creation_envs(stmts: &[Statement], f: u32) -> Vec<Option<u32>> {
    struct S(u32, Vec<Option<u32>>);
    impl<'a> Visitor<'a> for S {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Function { id, env, .. } = e {
                if id.0 == self.0 {
                    self.1.push(*env);
                }
            }
            self.walk_expression(e);
        }
    }
    let mut s = S(f, Vec::new());
    for st in stmts {
        s.visit_statement(st);
    }
    s.1
}

// Every creation site of `f`: (holder, env, its top-level statement).
fn sites(all_ir: &BTreeMap<u32, Vec<Statement>>, f: u32) -> Vec<(u32, Option<u32>, usize)> {
    let mut out = Vec::new();
    for (&g, stmts) in all_ir {
        for (i, st) in stmts.iter().enumerate() {
            let envs = creation_envs(std::slice::from_ref(st), f);
            out.extend(envs.into_iter().map(|env| (g, env, i)));
        }
    }
    out
}

// What `plan_for` would otherwise look up by walking every body, per candidate
// and per slot: each candidate's creation sites, in the order `sites` finds
// them, and the functions that write each slot. Built once; the plans read
// `all_ir` and change nothing in it.
struct Lookup {
    sites: BTreeMap<u32, Vec<(u32, Option<u32>, usize)>>,
    writers: HashMap<SlotRef, BTreeSet<u32>>,
    // The functions that name each slot at all.
    users: HashMap<SlotRef, BTreeSet<u32>>,
}

impl Lookup {
    fn build(all_ir: &BTreeMap<u32, Vec<Statement>>, candidates: &BTreeSet<u32>) -> Self {
        struct S<'c>(&'c BTreeSet<u32>, Vec<(u32, Option<u32>)>);
        impl<'a> Visitor<'a> for S<'_> {
            fn visit_expression(&mut self, e: &'a Expression) {
                if let Expression::Function { id, env, .. } = e {
                    if self.0.contains(&id.0) {
                        self.1.push((id.0, *env));
                    }
                }
                self.walk_expression(e);
            }
        }
        // Per body: its creation sites, and the slots it names and writes.
        type Found = (
            Vec<(u32, Option<u32>, usize)>,
            BTreeSet<SlotRef>,
            BTreeSet<SlotRef>,
        );
        let found: Vec<(u32, Found)> = all_ir
            .par_iter()
            .map(|(&g, stmts)| {
                let mut made = Vec::new();
                for (i, st) in stmts.iter().enumerate() {
                    let mut v = S(candidates, Vec::new());
                    v.visit_statement(st);
                    made.extend(v.1.into_iter().map(|(f, env)| (f, env, i)));
                }
                let (mut named, mut written) = (BTreeSet::new(), BTreeSet::new());
                each_var(stmts, &mut |v, wr| {
                    named.extend(v.slot);
                    written.extend(v.slot.filter(|_| wr));
                });
                (g, (made, named, written))
            })
            .collect();
        let mut sites: BTreeMap<u32, Vec<(u32, Option<u32>, usize)>> = BTreeMap::new();
        let mut writers: HashMap<SlotRef, BTreeSet<u32>> = HashMap::new();
        let mut users: HashMap<SlotRef, BTreeSet<u32>> = HashMap::new();
        for (g, (made, named, written)) in found {
            for (f, env, i) in made {
                sites.entry(f).or_default().push((g, env, i));
            }
            for slot in named {
                users.entry(slot).or_default().insert(g);
            }
            for slot in written {
                writers.entry(slot).or_default().insert(g);
            }
        }
        Lookup {
            sites,
            writers,
            users,
        }
    }

    fn sites(&self, f: u32) -> Vec<(u32, Option<u32>, usize)> {
        self.sites.get(&f).cloned().unwrap_or_default()
    }
}

// Each stamped variable in `stmts`, and whether it is written.
fn vars(stmts: &[Statement]) -> Vec<(Var, bool)> {
    let mut out = Vec::new();
    each_var(stmts, &mut |v, written| out.push((v.clone(), written)));
    out
}

// Calls `f` with each variable in `stmts`, and whether it is written.
fn each_var(stmts: &[Statement], f: &mut dyn FnMut(&Var, bool)) {
    struct V<'f>(&'f mut dyn FnMut(&Var, bool));
    impl<'a> Visitor<'a> for V<'_> {
        fn visit_statement(&mut self, s: &'a Statement) {
            if let Statement::Let { name, .. } = s {
                (self.0)(name, true);
            }
            self.walk_statement(s);
        }
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                (self.0)(v, false);
            }
            self.walk_expression(e);
        }
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                (self.0)(v, true);
            }
            self.walk_assign_target(t);
        }
    }
    let mut v = V(f);
    for s in stmts {
        v.visit_statement(s);
    }
}

// The functions `stmts` create.
fn created(stmts: &[Statement]) -> BTreeSet<u32> {
    struct C(BTreeSet<u32>);
    impl<'a> Visitor<'a> for C {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Function { id, .. } = e {
                self.0.insert(id.0);
            }
            self.walk_expression(e);
        }
    }
    let mut c = C(BTreeSet::new());
    for s in stmts {
        c.visit_statement(s);
    }
    c.0
}

// Which functions a call of `make_creation_factories` is for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Turn {
    // Those that create themselves.
    Itself,
    // Those that only the functions made in them create again.
    Callbacks,
}

// The functions made in `f` alone, however deep: not itself, nor what others make too. One
// made elsewhere as well (Reanimated's `f18340`, from `isInlineStyleTransform`) is declared
// once out there, and `f` has a copy on each scope that ends at its name.
fn made_below(makers: &BTreeMap<u32, Vec<u32>>, f: u32) -> BTreeSet<u32> {
    let mut below = BTreeSet::new();
    loop {
        let more: Vec<u32> = makers
            .iter()
            .filter(|(c, by)| {
                **c != f && !below.contains(*c) && by.iter().all(|g| *g == f || below.contains(g))
            })
            .map(|(c, _)| *c)
            .collect();
        if more.is_empty() {
            return below;
        }
        below.extend(more);
    }
}

// Where a statement sits: at each level, its index and which of the
// enclosing statement's lists holds the next level (`HEAD` for the statement
// itself: its condition, its value).
type Path = Vec<(usize, usize)>;
const HEAD: usize = usize::MAX;

// The paths of the statements in `stmts` whose own expressions satisfy `hit`.
fn paths(stmts: &[Statement], hit: &dyn Fn(&Statement) -> bool) -> Vec<Path> {
    fn expr(e: &Expression) -> Statement {
        Statement::Expr(e.clone())
    }
    fn walk(
        stmts: &[Statement],
        prefix: &mut Path,
        hit: &dyn Fn(&Statement) -> bool,
        out: &mut Vec<Path>,
    ) {
        for (i, s) in stmts.iter().enumerate() {
            let (heads, lists): (Vec<Statement>, Vec<&[Statement]>) = match s {
                Statement::If {
                    condition,
                    then_body,
                    else_body,
                } => (vec![expr(condition)], vec![then_body, else_body]),
                Statement::While { condition, body } | Statement::DoWhile { body, condition } => {
                    (vec![expr(condition)], vec![body])
                }
                Statement::For {
                    init,
                    condition,
                    update,
                    body,
                } => {
                    let mut h: Vec<Statement> = init.iter().map(|b| (**b).clone()).collect();
                    h.extend(condition.iter().map(expr));
                    h.extend(update.iter().map(|b| (**b).clone()));
                    (h, vec![body])
                }
                Statement::Switch {
                    discriminant,
                    cases,
                    default,
                } => {
                    let mut h = vec![expr(discriminant)];
                    h.extend(cases.iter().map(|(c, _)| expr(c)));
                    let mut l: Vec<&[Statement]> =
                        cases.iter().map(|(_, b)| b.as_slice()).collect();
                    l.extend(default.iter().map(|b| b.as_slice()));
                    (h, l)
                }
                Statement::Block(b) => (vec![], vec![b]),
                Statement::TryCatch {
                    try_body,
                    catch_body,
                    finally_body,
                    ..
                } => (vec![], vec![try_body, catch_body, finally_body]),
                Statement::ForIn { object, body, .. } => (vec![expr(object)], vec![body]),
                Statement::ForOf { iterable, body, .. } => (vec![expr(iterable)], vec![body]),
                _ => (vec![s.clone()], vec![]),
            };
            if heads.iter().any(hit) {
                let mut p = prefix.clone();
                p.push((i, HEAD));
                out.push(p);
            }
            for (l, list) in lists.into_iter().enumerate() {
                prefix.push((i, l));
                walk(list, prefix, hit, out);
                prefix.pop();
            }
        }
    }
    let mut out = Vec::new();
    walk(stmts, &mut Vec::new(), hit, &mut out);
    out
}

// Whether the statement at `w` can only run before the one at `c`: it is ahead
// of it in the innermost list around both, or in an earlier branch of one
// statement. It need not have run (a slot filled in each branch of an `if`):
// the creation then sees what the variable holds.
fn comes_before(w: &Path, c: &Path) -> bool {
    match w.iter().zip(c).find(|(a, b)| a != b) {
        Some((&(wi, wl), &(ci, cl))) => {
            wi < ci || (wi == ci && cl != HEAD && (wl == HEAD || wl < cl))
        }
        None => false,
    }
}

// Whether `w` and `c` are in the two arms of one `if`, in no loop: only one of them runs
// (hermesc inlines a helper into both arms, each with its own environment, and the two
// are one block to the builder).
fn in_other_arm(body: &[Statement], w: &[(usize, usize)], c: &[(usize, usize)]) -> bool {
    let (Some((&(wi, wl), w)), Some((&(ci, cl), c))) = (w.split_first(), c.split_first()) else {
        return false;
    };
    if wi != ci || wl == HEAD || cl == HEAD {
        return false;
    }
    let inner = match body.get(wi) {
        Some(Statement::If { .. }) if wl != cl => return true,
        Some(Statement::If { then_body, .. }) if wl == 0 => then_body,
        Some(Statement::If { else_body, .. }) => else_body,
        Some(Statement::Block(b)) => b,
        // A labelled block: `do { … } while (!"label0")`.
        Some(Statement::DoWhile {
            body,
            condition:
                Expression::Unary {
                    op: crate::ir::UnaryOp::Not,
                    operand,
                },
        }) if matches!(&**operand, Expression::Value(Value::Constant(Constant::String(s))) if !s.is_empty()) => {
            body
        }
        _ => return false,
    };
    in_other_arm(inner, w, c)
}

#[test]
fn writes_in_the_other_arm_are_told_from_the_creations_own() {
    let text = |s: &str| Expression::constant(Constant::String(s.to_string()));
    let arms = || Statement::If {
        condition: text("c"),
        then_body: vec![Statement::Break(None)],
        else_body: vec![Statement::Break(None)],
    };
    let (then_arm, else_arm) = ([(0, 0), (0, HEAD)], [(0, 1), (0, HEAD)]);
    assert!(in_other_arm(&[arms()], &else_arm, &then_arm));
    assert!(!in_other_arm(&[arms()], &then_arm, &then_arm));
    // In a labelled block, but not in a loop: the next round may take the other arm.
    let not = |e: Expression| Expression::Unary {
        op: crate::ir::UnaryOp::Not,
        operand: Box::new(e),
    };
    let within = |condition| {
        let around = [Statement::DoWhile {
            body: vec![arms()],
            condition,
        }];
        let at = |arm: &[(usize, usize)]| [&[(0, 0)], arm].concat();
        in_other_arm(&around, &at(&else_arm), &at(&then_arm))
    };
    assert!(within(not(text("label0"))));
    assert!(!within(not(Expression::Value(Value::Binding(
        Binding::Variable("done".into())
    )))));
}

// The factory declares the function where its outside sites meet, so the
// function now reads the scopes around them by their names: a slot of its own
// (or of a block it builds) under one of those names would hide the outer one
// (ts-pattern's `optional` reads the module's `closure_0`, its matcher symbol,
// and its own block's `closure_0`, the pattern). The own slot takes another
// name, in every body and in the context. Returns the new names, for what is
// still to be written into those bodies.
fn unshadow(
    all_ir: &mut BTreeMap<u32, Vec<Statement>>,
    ctx: &mut ClosureContext,
    f: u32,
    param_names: &BTreeMap<u32, Vec<Option<String>>>,
    renamer: &mut crate::analysis::closure::rename::SlotRenamer,
) -> BTreeMap<SlotRef, String> {
    let own = |o: u32| o == f || ctx.block_function.get(&o) == Some(&f);
    let mut bodies = vec![f];
    bodies.extend(all_ir.get(&f).map(|b| created(b)).unwrap_or_default());
    let mut outer: BTreeSet<String> = BTreeSet::new();
    let mut mine: BTreeMap<SlotRef, String> = BTreeMap::new();
    for b in &bodies {
        let Some(stmts) = all_ir.get(b) else { continue };
        for (v, _) in vars(stmts) {
            match v.slot {
                Some(s) if own(s.owner) => {
                    mine.insert(s, v.name.clone());
                }
                Some(_) => {
                    outer.insert(v.name.clone());
                }
                None => {}
            }
        }
    }
    let mut taken: BTreeSet<String> = outer.clone();
    taken.extend(mine.values().cloned());
    let mut renames = Vec::new();
    for (s, name) in mine {
        if !outer.contains(&name) {
            continue;
        }
        let mut k = 2u32;
        let fresh = loop {
            let c = format!("{name}${k}");
            if !taken.contains(&c) {
                break c;
            }
            k += 1;
        };
        taken.insert(fresh.clone());
        renames.push((s, fresh));
    }
    if renames.is_empty() {
        return BTreeMap::new();
    }
    let r = renamer.rename_slots(all_ir, ctx, &renames, param_names);
    log::debug!(target: "sc2c", "SC2c F{f}: unshadowed {} slots, refused {}", r.slots.len(), r.refused.len());
    renames.retain(|(s, _)| r.slots.contains(s));
    renames.into_iter().collect()
}

// Whether a family's factories can see each other where W16g declares them.
// Members that create each other, both ways round, call each other's factory
// by name, so they need one outside holder. A member that only creates
// another (`optional` of an array chainable creating `chainable`'s
// `optional`, which never creates it back) needs that one's factory declared
// where its own outside holders all sit: the place the other's holders meet.
fn family_placement(
    ctx: &ClosureContext,
    group: &BTreeSet<u32>,
    plans: &BTreeMap<u32, Result<Plan, &'static str>>,
) -> Option<&'static str> {
    let creates = |a: u32, b: u32| {
        ctx.shared_creations
            .get(&b)
            .is_some_and(|c| c.contains_key(&a))
    };
    let reach = |a: u32| {
        let mut seen = BTreeSet::from([a]);
        let mut work = vec![a];
        while let Some(x) = work.pop() {
            for &y in group {
                if creates(x, y) && seen.insert(y) {
                    work.push(y);
                }
            }
        }
        seen
    };
    let reaches: BTreeMap<u32, BTreeSet<u32>> = group.iter().map(|&m| (m, reach(m))).collect();
    let scc = |m: u32| -> BTreeSet<u32> {
        group
            .iter()
            .copied()
            .filter(|&o| reaches[&m].contains(&o) && reaches[&o].contains(&m))
            .collect()
    };
    let holders = |members: &BTreeSet<u32>| -> BTreeSet<u32> {
        members
            .iter()
            .filter_map(|m| plans[m].as_ref().ok())
            .flat_map(|p| {
                p.sites
                    .iter()
                    .map(|(g, ..)| *g)
                    .filter(|g| !p.below.contains(g))
            })
            .filter(|g| !group.contains(g))
            .collect()
    };
    // The functions every holder sits in.
    let common = |hs: &BTreeSet<u32>| -> BTreeSet<u32> {
        let mut out: Option<BTreeSet<u32>> = None;
        for &h in hs {
            let a = ancestors_of(ctx, h, &mut BTreeSet::new());
            out = Some(match out {
                None => a,
                Some(x) => x.intersection(&a).copied().collect(),
            });
        }
        out.unwrap_or_default()
    };
    for &m in group {
        let own = scc(m);
        let own_holders = holders(&own);
        if own.len() > 1 && own_holders.len() != 1 {
            return Some("its family is created in several functions");
        }
        let around = common(&own_holders);
        for &p in group {
            if own.contains(&p) || !own.iter().any(|&x| creates(x, p)) {
                continue;
            }
            let theirs = common(&holders(&scc(p)));
            // Where the other's factory goes: the deepest function all its
            // holders sit in.
            let Some(meet) = theirs
                .iter()
                .copied()
                .max_by_key(|&x| ancestors_of(ctx, x, &mut BTreeSet::new()).len())
            else {
                return Some("its family is created in several functions");
            };
            if !around.contains(&meet) {
                return Some("its family is created in several functions");
            }
        }
    }
    None
}

// The function scopes `g` sits in, itself first. A function that creates
// itself keeps no parent (`shared_parents`): it sits in what all its other
// creators sit in.
fn ancestors_of(ctx: &ClosureContext, g: u32, visiting: &mut BTreeSet<u32>) -> BTreeSet<u32> {
    if !visiting.insert(g) {
        return BTreeSet::new();
    }
    let mut out = BTreeSet::from([g]);
    let selfish = ctx
        .shared_creations
        .get(&g)
        .filter(|c| !ctx.shared_parents.contains_key(&g) && c.contains_key(&g));
    match selfish {
        Some(creators) => {
            let mut common: Option<BTreeSet<u32>> = None;
            for &c in creators.keys() {
                if c == g || visiting.contains(&c) {
                    continue;
                }
                let a = ancestors_of(ctx, c, visiting);
                common = Some(match common {
                    None => a,
                    Some(x) => x.intersection(&a).copied().collect(),
                });
            }
            out.extend(common.unwrap_or_default());
        }
        None => {
            if let Some(&p) = ctx.parent_function.get(&g) {
                out.extend(ancestors_of(ctx, p, visiting));
            }
        }
    }
    visiting.remove(&g);
    out
}

struct Plan {
    // The slot indices the function reads from its creation scope, and the
    // owner its references are stamped with.
    read_owner: u32,
    slots: Vec<u32>,
    // The functions made in it, which may read them too.
    inner: BTreeSet<u32>,
    // Each site: holder, env, the variables holding the block's slots there
    // (none for a slot nothing fills: `undefined`).
    sites: Vec<(u32, Option<u32>, Vec<Option<Var>>)>,
    // The slot that holds the function itself, no parameter.
    itself: Option<u32>,
    // The slots it only stores: their parameters store the site's variable.
    set: BTreeSet<u32>,
    // Those something else changes later: their parameters read the site's variable.
    get: BTreeSet<u32>,
    // The functions made in it alone, which name its factory: they are inside it.
    below: BTreeSet<u32>,
    // The sites whose creation moves down to its first use, past the slots
    // filled after it.
    lowered: BTreeSet<(u32, Option<u32>)>,
    name: String,
}

fn plan_for(
    all_ir: &BTreeMap<u32, Vec<Statement>>,
    ctx: &ClosureContext,
    lookup: &Lookup,
    f: u32,
    setters: bool,
    below: &BTreeSet<u32>,
) -> Result<Plan, &'static str> {
    let mut get = BTreeSet::new();
    loop {
        let mut live = None;
        let plan = plan_reading(all_ir, ctx, lookup, f, setters, below, &get, &mut live);
        match live {
            Some(k) if !below.is_empty() && plan.is_err() && get.insert(k) => {
                let why = plan.err();
                log::trace!(target: "sc2c", "SC2c F{f}: slot {k} read when used: {why:?}");
            }
            _ => return plan,
        }
    }
}

// The plan with the slots of `get` read when they are used. Where a slot not in it stands in
// the way by changing after a creation, `live` says which.
#[allow(clippy::too_many_arguments)]
fn plan_reading(
    all_ir: &BTreeMap<u32, Vec<Statement>>,
    ctx: &ClosureContext,
    lookup: &Lookup,
    f: u32,
    setters: bool,
    below: &BTreeSet<u32>,
    get: &BTreeSet<u32>,
    live: &mut Option<u32>,
) -> Result<Plan, &'static str> {
    let body = all_ir.get(&f).ok_or("no body")?;
    let creators = ctx.shared_creations.get(&f).ok_or("not shared")?;
    if !creators.keys().any(|g| *g == f || below.contains(g)) {
        return Err("does not create itself");
    }
    // A creator it creates in turn, which does not create itself, would put
    // the factory inside the function it makes: a cycle with no family to
    // name it by.
    let made = created(body);
    if creators.keys().any(|&g| {
        g != f
            && made.contains(&g)
            && !below.contains(&g)
            && !ctx
                .shared_creations
                .get(&g)
                .is_some_and(|c| c.contains_key(&g))
    }) {
        return Err("a creator it creates does not create itself");
    }
    // The function's own scopes: itself and the blocks it builds.
    let own = |o: u32| o == f || ctx.block_function.get(&o) == Some(&f);
    // A function scope every outside creator sits in (the module's): the
    // factory, declared where the creators meet, reads and writes it as
    // the function did. Only the creation block becomes parameters.
    let ancestors = |g: u32| ancestors_of(ctx, g, &mut BTreeSet::new());
    // A creator outside the function's family: not itself, and not one it
    // creates in turn (`select`, which `optional` creates and which creates
    // `optional`): those sit below it, and their chain is its own.
    let outside_creator = |g: u32| {
        g != f
            && !below.contains(&g)
            && !ctx
                .shared_creations
                .get(&g)
                .is_some_and(|c| c.contains_key(&f))
            && !made.contains(&g)
    };
    let outside: Vec<BTreeSet<u32>> = creators
        .keys()
        .filter(|g| outside_creator(**g))
        .map(|g| ancestors(*g))
        .collect();
    // A scope some site creates the function on is a creation scope, even
    // when it is also a creator's own (`let tag = "a"; … ok`).
    let created_on: BTreeSet<u32> = lookup
        .sites(f)
        .into_iter()
        .filter_map(|(g, env, _)| site_scope(ctx, f, g, env))
        .collect();
    // A read stamped with a creator's own function scope is an outer
    // variable only when that creator keeps it (its body writes the slot):
    // one it never touches is the creation scope seen through an imprecise
    // stamp (`optional` reading `pattern` on each inlined call's block). A
    // scope above every creator is outer whoever writes it.
    let kept = |s: SlotRef| {
        all_ir
            .get(&s.owner)
            .is_some_and(|b| vars(b).iter().any(|(v, w)| *w && v.slot == Some(s)))
    };
    // The blocks on an outside creator's chain of scopes (`run`'s block
    // holding `limit`, which the retry starter `start` was created on): a
    // block every outside creator sits in is outer too, as a function scope
    // is.
    let chain_blocks = |g: u32| {
        let mut out = BTreeSet::new();
        let mut cur = ctx
            .scope_parents
            .get(&g)
            .or(ctx.shared_parents.get(&g))
            .copied();
        for _ in 0..64 {
            let Some(r) = cur else { break };
            match r.1 {
                Some(site) => {
                    if let Some(id) = ctx.known_scope_id(r) {
                        if !out.insert(id) {
                            break;
                        }
                    }
                    cur = ctx
                        .block_parents
                        .get(&(r.0, site))
                        .copied()
                        .or(Some((r.0, None)));
                }
                None => {
                    cur = ctx
                        .scope_parents
                        .get(&r.0)
                        .or(ctx.shared_parents.get(&r.0))
                        .copied()
                }
            }
        }
        out
    };
    let outside_blocks: Vec<BTreeSet<u32>> = creators
        .keys()
        .filter(|g| outside_creator(**g))
        .map(|g| chain_blocks(*g))
        .collect();
    // A scope read through another closure's environment (hermesc inlined a
    // call to it) is no scope of a creation's, wherever the function sits.
    let through_a_closure = |o: u32| {
        !created_on.contains(&o)
            && ctx
                .off_chain_reads
                .get(&f)
                .is_some_and(|r| r.contains(&ctx.scope_ref(o)))
    };
    let outer = |s: SlotRef| {
        let o = s.owner;
        if through_a_closure(o) {
            return true;
        }
        if created_on.contains(&o) || outside.is_empty() {
            return false;
        }
        match ctx.block_function.get(&o) {
            Some(bf) => !creators.contains_key(bf) && outside_blocks.iter().all(|a| a.contains(&o)),
            None => {
                (!creators.contains_key(&o) || kept(s)) && outside.iter().all(|a| a.contains(&o))
            }
        }
    };
    let mut read_owner = None;
    let mut slots = BTreeSet::new();
    // The slots the function stores into itself (lodash's
    // `stack || (stack = new Stack)`): its own variables, as a parameter is,
    // when nothing else names them after a creation.
    let mut stored = BTreeSet::new();
    for (v, written) in vars(body) {
        let Some(s) = v.slot else { continue };
        if own(s.owner) || outer(s) {
            continue;
        }
        if written {
            stored.insert(s.slot);
        }
        if read_owner.is_some_and(|o| o != s.owner) {
            log::trace!(target: "sc2c", "SC2c F{f}: reads {:?} and {s:?} ({:?}, `{}`); creators {:?}", read_owner, ctx.scope_ref(s.owner), v.name, creators.keys().collect::<Vec<_>>());
        }
        if read_owner.replace(s.owner).is_some_and(|o| o != s.owner) {
            return Err("reads several scopes");
        }
        slots.insert(s.slot);
    }
    // It may read nothing itself, and only make functions that do (d3's
    // `interval.filter`, whose two functions call the interval's `floori`).
    if read_owner.is_none() {
        let mut below = BTreeSet::new();
        let mut work: Vec<u32> = made.iter().copied().collect();
        while let Some(c) = work.pop() {
            if c == f || ctx.shared_creations.contains_key(&c) || !below.insert(c) {
                continue;
            }
            work.extend(all_ir.get(&c).map(|b| created(b)).unwrap_or_default());
        }
        let theirs = |o: u32| {
            below.contains(&o)
                || ctx
                    .block_function
                    .get(&o)
                    .is_some_and(|g| below.contains(g))
        };
        for c in &below {
            let Some(b) = all_ir.get(c) else { continue };
            for (v, _) in vars(b) {
                let Some(s) = v.slot else { continue };
                if own(s.owner) || theirs(s.owner) || outer(s) {
                    continue;
                }
                if read_owner.replace(s.owner).is_some_and(|o| o != s.owner) {
                    return Err("the functions it creates read several scopes");
                }
            }
        }
    }
    let read_owner = read_owner.ok_or(READS_NOTHING)?;
    // Under such a stamp a function made in it names that scope as its own, not the one the
    // function was made on.
    if below.contains(&ctx.scope_function(read_owner)) {
        return Err("reads by a scope below it");
    }
    // Made elsewhere as well, and by those below it only on scopes of theirs (the upload's
    // timer, which each retry sets again): what it names is there.
    let made_on_below = |c: u32| {
        !below.is_empty()
            && !below.contains(&c)
            && std::iter::once(&f).chain(below).all(|g| {
                all_ir.get(g).is_none_or(|b| {
                    creation_envs(b, c).into_iter().all(|env| {
                        env.is_some_and(|l| l == 0 || l >= crate::ir::NESTED_ENV_LEVEL_BASE)
                    })
                })
            })
    };
    // The functions made in it alone read the factory's parameters as it does
    // (gesture-handler's `(item) => items.push(item)`).
    let mut inner = BTreeSet::new();
    let mut work: Vec<u32> = made.iter().copied().collect();
    while let Some(c) = work.pop() {
        // A shared function it creates gets a copy for each creation scope
        // at codegen, its own block's here (`shared_bodies`).
        if c == f
            || ctx
                .shared_creations
                .get(&c)
                .is_some_and(|cr| cr.contains_key(&f))
            || made_on_below(c)
        {
            continue;
        }
        let Some(b) = all_ir.get(&c) else { continue };
        if inner.contains(&c) {
            continue;
        }
        for (v, written) in vars(b) {
            let Some(s) = v.slot.filter(|s| s.owner == read_owner) else {
                continue;
            };
            if ctx.shared_creations.contains_key(&c) {
                return Err("a shared function it creates reads the scope");
            }
            if written {
                return Err("a function it creates writes the scope");
            }
            slots.insert(s.slot);
        }
        inner.insert(c);
        work.extend(created(b));
    }
    let mut slots: Vec<u32> = slots.into_iter().collect();
    let set: BTreeSet<u32> = stored
        .iter()
        .copied()
        .filter(|&k| {
            let slot = SlotRef {
                owner: read_owner,
                slot: k,
            };
            let inside = |c: &u32| vars(&all_ir[c]).iter().any(|(v, _)| v.slot == Some(slot));
            setters && setter::only_stores(body, slot) && !inner.iter().any(inside)
        })
        .collect();
    stored.retain(|k| !set.contains(k));
    let mut out = Vec::new();
    let mut itself: Option<Option<u32>> = None;
    let mut moved = BTreeSet::new();
    // The holders' creation sites, by path, in the order `sites` finds them.
    let mut site_paths: BTreeMap<u32, std::vec::IntoIter<Path>> = BTreeMap::new();
    for (g, env, _) in lookup.sites(f) {
        let scope = site_scope(ctx, f, g, env).ok_or("a site's scope is unknown")?;
        let holder = &all_ir[&g];
        let at = site_paths
            .entry(g)
            .or_insert_with(|| {
                paths(holder, &|s| {
                    !sites(&BTreeMap::from([(0, vec![s.clone()])]), f).is_empty()
                })
                .into_iter()
            })
            .next()
            .ok_or("a site has no path")?;
        let at_first = at.clone();
        // Made ahead of a slot it reads: it is as if made where it is first
        // used, unless something in between could call it. A slot given the
        // function holds the function itself.
        let filled_at = |k: u32| {
            let slot = SlotRef {
                owner: scope,
                slot: k,
            };
            paths(holder, &|s| {
                vars(std::slice::from_ref(s))
                    .iter()
                    .any(|(v, wr)| *wr && v.slot == Some(slot))
            })
            .into_iter()
            .filter(|w| comes_before(w, &at_first) || !in_other_arm(holder, w, &at_first))
            .collect::<Vec<Path>>()
        };
        let mut at = at;
        let mut me = None;
        let late = slots
            .iter()
            .filter(|k| !set.contains(k) && !get.contains(k))
            .find(|k| filled_at(**k).iter().any(|w| !comes_before(w, &at)));
        if let Some(&late) = late {
            let Some((to, given)) = lowered::lowered(holder, &at, f, env) else {
                if !stored.contains(&late) {
                    *live = Some(late);
                }
                return Err("a slot is not filled before the site");
            };
            me = given.iter().find_map(|(p, v)| {
                v.slot
                    .filter(|s| s.owner == scope && slots.contains(&s.slot))
                    .map(|s| s.slot)
                    .filter(|k| filled_at(*k) == std::slice::from_ref(p))
            });
            if !stored.is_empty() {
                return Err("made before its slots, and writes one");
            }
            moved.insert((g, env));
            at = to;
        }
        if itself.replace(me).is_some_and(|other| other != me) {
            return Err("holds itself at some sites only");
        }
        let mut held = Vec::new();
        for &k in &slots {
            let slot = SlotRef {
                owner: scope,
                slot: k,
            };
            if set.contains(&k) || get.contains(&k) {
                let mut var = vars(holder).into_iter().map(|(v, _)| v);
                let var = var.find(|v| v.slot == Some(slot));
                held.push(Some(var.ok_or("the holder never names a slot")?));
                continue;
            }
            // Filled before the creation, and by the holder only. More than
            // once is as good: hermesc clears a `var` of an inlined helper
            // first (`closure_10 = undefined; … closure_10 = scale`), and the
            // creation sees what the last store left.
            let w = filled_at(k);
            if me == Some(k) {
                if lookup
                    .writers
                    .get(&slot)
                    .is_some_and(|w| w.iter().any(|&h| h != g))
                {
                    return Err("another function writes a slot");
                }
                continue;
            }
            if w.is_empty() && ctx.unfilled.contains(&(f, ctx.scope_ref(scope), k)) {
                let named = lookup.users.get(&slot);
                if named.is_some_and(|u| u.iter().any(|h| *h != f && !inner.contains(h))) {
                    return Err("a slot nothing fills is named by something else");
                }
                held.push(None);
                continue;
            }
            // The holder's own block, whose slot the function alone fills in: it
            // starts `undefined`, as a parameter given nothing does.
            let holders = scope == g || ctx.block_function.get(&scope) == Some(&g);
            if w.is_empty()
                && holders
                && stored.contains(&k)
                && lookup
                    .users
                    .get(&slot)
                    .is_none_or(|u| u.iter().all(|h| *h == f && g != f || inner.contains(h)))
                && filled::made_once(holder, f, env)
            {
                held.push(None);
                continue;
            }
            if w.is_empty() || !w.iter().all(|w| comes_before(w, &at)) {
                log::trace!(target: "sc2c", "SC2c F{f} site in F{g} env {env:?}: slot {slot:?} written at {w:?}, created at {at:?}");
                return Err("a slot is not filled before the site");
            }
            let mine = stored.contains(&k);
            if lookup
                .writers
                .get(&slot)
                .is_some_and(|w| w.iter().any(|&h| h != g && !(mine && h == f)))
            {
                if !mine {
                    *live = Some(k);
                }
                return Err("another function writes a slot");
            }
            if mine {
                let elsewhere = lookup
                    .users
                    .get(&slot)
                    .is_some_and(|u| u.iter().any(|h| *h != g && *h != f && !inner.contains(h)));
                let after = paths(holder, &|s| {
                    vars(std::slice::from_ref(s))
                        .iter()
                        .any(|(v, _)| v.slot == Some(slot))
                })
                .iter()
                .any(|u| *u != at && !comes_before(u, &at));
                // Read again after an inner creation (`stack.delete(value)`), it is
                // still one variable where the function made never writes it.
                let kept = || {
                    let own = SlotRef {
                        owner: read_owner,
                        slot: k,
                    };
                    vars(holder)
                        .iter()
                        .find(|(v, w)| *w && v.slot == Some(slot))
                        .is_some_and(|(v, _)| {
                            filled::Filling::new(holder, own).handed_over_full(v, &at)
                        })
                };
                if elsewhere
                    || (g != f && after)
                    || (g == f && scope != read_owner && after && !kept())
                {
                    return Err(READ_ELSEWHERE);
                }
            }
            let var = vars(holder)
                .into_iter()
                .find(|(v, _)| v.slot == Some(slot))
                .map(|(v, _)| v)
                .ok_or("the holder never names a slot")?;
            held.push(Some(fill_source(holder, slot, &w, &at).unwrap_or(var)));
        }
        out.push((g, env, held));
    }
    if !out.iter().any(|(g, ..)| *g != f && !below.contains(g)) {
        return Err("no outside site");
    }
    let name = ctx
        .get_function_name(f)
        .map(str::to_string)
        .unwrap_or_else(|| format!("fn{f}"));
    let itself = itself.flatten();
    slots.retain(|k| Some(*k) != itself);
    Ok(Plan {
        read_owner,
        slots,
        inner,
        sites: out,
        itself,
        set,
        get: get.clone(),
        below: below.clone(),
        lowered: moved,
        name,
    })
}

// The local the holder fills `slot` from (`closure_130_0 = obj`), when that
// local is written once: the site passes it rather than the slot. The slot
// is the block's, and the holder's render may drop the copy into it and name
// the slot as another local (`obj2`), where the local is what it held. Only the
// store the creation always sees: the last of those at `stores`, in no branch
// the creation at `at` is not in (a slot filled in each branch of an `if` holds
// what that branch stored: React Navigation's group `options`).
fn fill_source(holder: &[Statement], slot: SlotRef, stores: &[Path], at: &Path) -> Option<Var> {
    let found = std::cell::RefCell::new(None);
    let from = paths(holder, &|s| {
        if let Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(t)),
            value: Expression::Value(Value::Binding(Binding::Variable(x))),
        } = s
        {
            if t.slot == Some(slot) && x.slot.is_none() && x.local.is_some() {
                *found.borrow_mut() = Some(x.clone());
                return true;
            }
        }
        false
    });
    let last = from.last()?;
    let (own, around) = last.split_last()?;
    let always = at.len() > around.len() && at.starts_with(around) && own.0 <= at[around.len()].0;
    if !always || stores.iter().any(|w| w != last && !comes_before(w, last)) {
        return None;
    }
    let x = found.into_inner()?;
    let writes = vars(holder)
        .iter()
        .filter(|(v, w)| *w && v.slot.is_none() && v.local == x.local)
        .count();
    (writes == 1).then_some(x)
}

// Replaces each creation of `f` (with an env among `envs`) by `make(env)`.
struct ReplaceSites<'a> {
    f: u32,
    make: &'a dyn Fn(Option<u32>) -> Option<Expression>,
    n: usize,
}

impl MutVisitor for ReplaceSites<'_> {
    fn visit_expression(&mut self, e: &mut Expression) {
        if let Expression::Function { id, env, .. } = e {
            if id.0 == self.f {
                if let Some(new) = (self.make)(*env) {
                    *e = new;
                    self.n += 1;
                    return;
                }
            }
        }
        self.walk_expression(e);
    }
}

// The function's uses of its creation scope, as uses of the factory's
// parameters.
struct ReadParams<'a> {
    owner: u32,
    get: &'a BTreeSet<u32>,
    params: &'a BTreeMap<u32, (LocalRef, String)>,
}

impl ReadParams<'_> {
    fn point(&self, v: &mut Var) {
        if let Some(s) = v.slot.filter(|s| s.owner == self.owner) {
            if let Some((local, name)) = self.params.get(&s.slot) {
                *v = Var::with_local(name.clone(), *local);
            }
        }
    }
}

impl MutVisitor for ReadParams<'_> {
    fn visit_expression(&mut self, e: &mut Expression) {
        if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
            let slot = v.slot.filter(|s| s.owner == self.owner).map(|s| s.slot);
            self.point(v);
            if slot.is_some_and(|k| self.get.contains(&k)) {
                *e = Expression::Call {
                    callee: Box::new(e.clone()),
                    arguments: Vec::new(),
                };
                return;
            }
        }
        self.walk_expression(e);
    }
    fn visit_assign_target(&mut self, t: &mut AssignTarget) {
        if let AssignTarget::Binding(Binding::Variable(v)) = t {
            self.point(v);
        }
        self.walk_assign_target(t);
    }
}

#[derive(Debug, Default)]
pub struct Census {
    pub made: usize,
    pub refused: BTreeMap<&'static str, usize>,
    // Each candidate's outcome: "factory", or why it was refused
    // (INLINED_HELPERS_PLAN.md B0c reads it).
    pub outcome: BTreeMap<u32, &'static str>,
}

// It stores a slot that is read outside it: a parameter that stores it may do.
const READ_ELSEWHERE: &str = "writes a slot something else reads";

// Why a function gets no factory when one declaration of it does everywhere.
// It reads nothing captured, or is made on one scope at every site.
const READS_NOTHING: &str = "reads no captured slot";

// What makes a function again: the functions made in it alone, and those that make any
// function of its circle from outside.
#[derive(Default)]
struct Around {
    below: BTreeSet<u32>,
    entries: BTreeSet<u32>,
}

// The shared functions that do not create themselves, but for the functions made in them
// alone.
fn through_callbacks(
    all_ir: &BTreeMap<u32, Vec<Statement>>,
    ctx: &ClosureContext,
) -> BTreeMap<u32, Around> {
    let makes: BTreeMap<u32, BTreeSet<u32>> =
        all_ir.iter().map(|(&g, b)| (g, created(b))).collect();
    let mut out = BTreeMap::new();
    for (&f, creators) in &ctx.shared_creations {
        if creators.contains_key(&f) {
            continue;
        }
        // What it reaches; only those, so `made_below` need not look at the program.
        let mut reached = BTreeSet::new();
        let mut work = vec![f];
        while let Some(g) = work.pop() {
            for &c in makes.get(&g).into_iter().flatten() {
                if reached.insert(c) {
                    work.push(c);
                }
            }
        }
        if !reached.contains(&f) {
            continue;
        }
        let mut makers: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        for (&g, made) in &makes {
            for c in made.iter().filter(|c| reached.contains(c)) {
                makers.entry(*c).or_default().push(g);
            }
        }
        let below = made_below(&makers, f);
        let by = &makers[&f];
        if !by.iter().any(|g| below.contains(g)) || by.iter().all(|g| below.contains(g)) {
            continue;
        }
        let mut circle = BTreeSet::from([f]);
        let mut work = vec![f];
        while let Some(c) = work.pop() {
            for &g in &makers[&c] {
                if reached.contains(&g) && circle.insert(g) {
                    work.push(g);
                }
            }
        }
        let entries = circle.iter().flat_map(|c| &makers[c]);
        let entries = entries.filter(|g| !circle.contains(g)).copied().collect();
        out.insert(f, Around { below, entries });
    }
    out
}

// Gives each self-creating shared function that qualifies its factory.
pub fn make_creation_factories(
    all_ir: &mut BTreeMap<u32, Vec<Statement>>,
    ctx: &mut ClosureContext,
    param_names: &mut BTreeMap<u32, Vec<Option<String>>>,
    turn: Turn,
) -> Census {
    let mut census = Census::default();
    let candidates: BTreeMap<u32, Around> = match turn {
        Turn::Itself => ctx
            .shared_creations
            .iter()
            .filter(|(f, c)| c.contains_key(f))
            .map(|(f, _)| (*f, Around::default()))
            .collect(),
        Turn::Callbacks => through_callbacks(all_ir, ctx),
    };
    if candidates.is_empty() {
        return census;
    }
    let around = candidates;
    let candidates: Vec<u32> = around.keys().copied().collect();
    // SC3: functions that create each other (`optional` creating `and`,
    // which creates `optional`) are one family. Each gets its factory, or
    // none does: a member's factory would otherwise create the member whose
    // own factory it is inside, a cycle W16g takes apart. Within the family
    // a site calls the partner's factory by name.
    use crate::pipeline::timing;
    let tt = timing::start("SC2c/ plans");
    let lookup = Lookup::build(all_ir, &candidates.iter().copied().collect());
    let mut plans: BTreeMap<u32, Result<Plan, &'static str>> = candidates
        .iter()
        .map(|&f| {
            // Every site on one scope: what it reads there is one variable.
            let below = &around[&f].below;
            let plan = match plan_for(all_ir, ctx, &lookup, f, false, below) {
                Err(READ_ELSEWHERE) => plan_for(all_ir, ctx, &lookup, f, true, below),
                plan => plan,
            };
            let plan = plan.map_err(|why| {
                let scopes: BTreeSet<Option<u32>> = lookup
                    .sites(f)
                    .into_iter()
                    .map(|(g, env, _)| site_scope(ctx, f, g, env))
                    .collect();
                match scopes.first() {
                    Some(Some(_)) if scopes.len() == 1 => READS_NOTHING,
                    _ => why,
                }
            });
            (f, plan)
        })
        .collect();
    tt.end();
    log::debug!(target: "timing", "[timing] SC2c: {} candidates", candidates.len());
    let tt = timing::start("SC2c/ families");
    let mut group_of: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
    for &f in &candidates {
        let mut group = BTreeSet::from([f]);
        let mut work = vec![f];
        while let Some(a) = work.pop() {
            for (&b, cr) in &ctx.shared_creations {
                let linked = candidates.contains(&b)
                    && (cr.contains_key(&a)
                        || ctx
                            .shared_creations
                            .get(&a)
                            .is_some_and(|ca| ca.contains_key(&b)));
                if linked && group.insert(b) {
                    work.push(b);
                }
            }
        }
        group_of.insert(f, group);
    }
    for (&f, group) in &group_of {
        if group.len() < 2 || plans[&f].is_err() {
            continue;
        }
        // A member that reads nothing needs none, and stands in no other's way
        // (`stringifyErrors`' array callback, which makes the key callback).
        let group: &BTreeSet<u32> = &group
            .iter()
            .copied()
            .filter(|m| !matches!(plans.get(m), Some(Err(READS_NOTHING))))
            .collect();
        let why = if group
            .iter()
            .any(|m| plans.get(m).is_none_or(|p| p.is_err()))
        {
            Some("a function it creates each other with is refused")
        } else {
            family_placement(ctx, group, &plans)
        };
        if let Some(why) = why {
            plans.insert(f, Err(why));
        }
    }
    tt.end();
    let tt = timing::start("SC2c/ make factories");
    crate::analysis::closure::rename::take_times();
    // Per step: naming the parameters, the sites, the reads, the placement,
    // unshadowing.
    let mut steps = [std::time::Duration::ZERO; 5];
    let mut lap = |i: usize, at: &mut std::time::Instant| {
        steps[i] += at.elapsed();
        *at = std::time::Instant::now();
    };
    // One index for every factory's unshadowing, the bodies each factory
    // changes indexed again before the next renames.
    let mut renamer = crate::analysis::closure::rename::SlotRenamer::default();
    // Past the factories of an earlier turn, and distinct from their names.
    let made = all_ir.range(FIRST_FACTORY_ID..super::call_originals::FIRST_HELPER_ID);
    let made: Vec<u32> = made.map(|(&id, _)| id).collect();
    let mut next = made.last().map_or(FIRST_FACTORY_ID, |id| id + 1);
    let mut factory_names: BTreeSet<String> = made
        .iter()
        .filter_map(|id| ctx.get_function_name(*id).map(str::to_string))
        .collect();
    for f in candidates {
        let group = &group_of[&f];
        let plan = match plans.remove(&f).unwrap() {
            Ok(p) => p,
            Err(why) => {
                log::debug!(target: "sc2c", "SC2c F{f}: {why}");
                *census.refused.entry(why).or_default() += 1;
                census.outcome.insert(f, why);
                continue;
            }
        };
        let mut at = std::time::Instant::now();
        let fac = next;
        next += 1;
        // Distinct from every other factory: a family member calls a
        // partner's factory by name, and two `optional`s (ts-pattern's
        // chainable and array chainable) would make one hide the other.
        let mut fac_name = format!("{}_of", plan.name);
        let mut k = 2;
        while !factory_names.insert(fac_name.clone()) {
            fac_name = format!("{}_of{k}", plan.name);
            k += 1;
        }
        // The parameters: one per slot read, named as the first outside site
        // calls the slot.
        // A name the function's body already uses would be that variable
        // inside it: the function's own name for the slot first, then the
        // outside site's, then a fresh one.
        let inside = |g: &u32| group.contains(g) || plan.below.contains(g);
        if !plan.sites.iter().any(|(g, ..)| !inside(g)) {
            *census
                .refused
                .entry("no site outside its family")
                .or_default() += 1;
            census.outcome.insert(f, "no site outside its family");
            continue;
        }
        let mut used: BTreeSet<String> = std::iter::once(&f)
            .chain(&plan.inner)
            .flat_map(|g| &all_ir[g])
            .flat_map(|s| vars(std::slice::from_ref(s)))
            .filter(|(v, _)| v.slot.is_none_or(|s| s.owner != plan.read_owner))
            .map(|(v, _)| v.name)
            .collect();
        used.insert(fac_name.clone());
        // Its parameters, as the renderer will name them.
        for g in std::iter::once(&f).chain(&plan.inner) {
            let declared = param_names.get(g).cloned().unwrap_or_default();
            for i in 0..declared.len().max(8) {
                match declared.get(i).cloned().flatten() {
                    Some(n) => used.insert(n),
                    None => used.insert(format!("arg{i}")),
                };
            }
        }
        let own_name = |k: u32| {
            vars(&all_ir[&f])
                .into_iter()
                .find(|(v, _)| {
                    v.slot
                        == Some(SlotRef {
                            owner: plan.read_owner,
                            slot: k,
                        })
                })
                .map(|(v, _)| v.name)
        };
        let mut params: BTreeMap<u32, (LocalRef, String)> = BTreeMap::new();
        for (i, k) in plan.slots.iter().copied().chain(plan.itself).enumerate() {
            let outside_name = plan
                .sites
                .iter()
                .filter(|(g, ..)| !inside(g))
                .find_map(|(_, _, held)| held.get(i)?.as_ref())
                .map_or_else(|| format!("closure_{k}"), |v| v.name.clone());
            let set = |n: String| match plan.set.contains(&k) {
                true => setter::param_name(&n),
                false if plan.get.contains(&k) => getter::param_name(&n),
                false => n,
            };
            let outside_name = set(outside_name);
            let name = [own_name(k).map(set), Some(outside_name.clone())]
                .into_iter()
                .flatten()
                // A placeholder (`closure_0`) is no parameter name: the
                // renderer drops it for `arg0`, and the reads kept the
                // placeholder, an outer variable's.
                .filter(|n| {
                    !crate::ir::placeholder::is_slot_placeholder(n)
                        && !crate::ir::placeholder::has_prefix(n)
                })
                .find(|n| crate::util::is_valid_identifier(n) && !used.contains(n))
                .unwrap_or_else(|| {
                    let base = if crate::ir::placeholder::is_slot_placeholder(&outside_name)
                        || crate::ir::placeholder::has_prefix(&outside_name)
                    {
                        format!("{}Env", plan.name)
                    } else {
                        outside_name.clone()
                    };
                    std::iter::once(base.clone())
                        .chain((2u32..).map(|j| format!("{base}{j}")))
                        .find(|c| !used.contains(c))
                        .unwrap()
                });
            used.insert(name.clone());
            let local = if plan.itself == Some(k) {
                LocalRef::made(fac)
            } else {
                LocalRef::param(fac, i as u32)
            };
            params.insert(k, (local, name));
        }
        param_names.insert(
            fac,
            plan.slots
                .iter()
                .map(|k| Some(params[k].1.clone()))
                .collect(),
        );
        let shape = |id: u32, name: &str| Expression::Function {
            id: FunctionId(id),
            name: Some(name.to_string()),
            is_arrow: false,
            is_async: false,
            is_generator: false,
            env: None,
        };
        // The factory: `return function f() { … }`, created afresh per call.
        let body = match plan.itself.map(|k| &params[&k]) {
            Some((local, name)) => lowered::named_body(f, &plan.name, name, *local),
            None => vec![Statement::Return(Some(shape(f, &plan.name)))],
        };
        all_ir.insert(fac, body);
        renamer.changed(fac);
        renamer.changed(f);
        let call = |callee: Expression, args: &[Option<Expression>]| Expression::Call {
            callee: Box::new(callee),
            arguments: args[..args.iter().rposition(Option::is_some).map_or(0, |i| i + 1)]
                .iter()
                .map(|v| match v {
                    Some(v) => v.clone(),
                    None => Expression::constant(Constant::Undefined),
                })
                .collect(),
        };
        lap(0, &mut at);
        // Each site calls the factory: outside, as the function expression
        // itself (W16g declares it once where the sites meet); inside the
        // function, by its name, in scope there.
        for (g, env, held) in &plan.sites {
            let mut setters: Vec<(u32, Option<SlotRef>, Vec<Statement>)> = Vec::new();
            let held: Vec<Option<Expression>> = held
                .iter()
                .zip(&plan.slots)
                .map(|(v, k)| {
                    let v = v.as_ref()?;
                    if plan.get.contains(k) {
                        let (made, body) = getter::getter(next, v);
                        ctx.function_names.insert(next, params[k].1.clone());
                        setters.push((next, v.slot, body));
                        next += 1;
                        return Some(made);
                    }
                    if !plan.set.contains(k) {
                        return Some(Expression::Value(Value::Binding(Binding::Variable(
                            v.clone(),
                        ))));
                    }
                    let (made, body) = setter::setter(next, v);
                    setters.push((next, v.slot, body));
                    next += 1;
                    Some(made)
                })
                .collect();
            let held = held.as_slice();
            let make = |e: Option<u32>| -> Option<Expression> {
                (e == *env).then(|| {
                    if inside(g) {
                        let me = Var::with_local(fac_name.clone(), LocalRef::made(*g));
                        if crate::analysis::closure::bindings::enabled() {
                            crate::ir::merges::names_function(&me, fac);
                        }
                        call(
                            Expression::Value(Value::Binding(Binding::Variable(me))),
                            held,
                        )
                    } else {
                        call(shape(fac, &fac_name), held)
                    }
                })
            };
            renamer.changed(*g);
            if let Some(stmts) = all_ir.get_mut(g) {
                if plan.lowered.contains(&(*g, *env)) {
                    lowered::lower(stmts, f, *env);
                }
                let mut r = ReplaceSites {
                    f,
                    make: &make,
                    n: 0,
                };
                r.visit_statement_list(stmts);
                if r.n == 0 {
                    continue;
                }
            }
            for (id, slot, body) in setters {
                if !matches!(body[..], [Statement::Return(_)]) {
                    param_names.insert(id, vec![Some(setter::PARAM.to_string())]);
                }
                all_ir.insert(id, body);
                renamer.changed(id);
                // On the scope whose slot it stores, a block of the holder's.
                ctx.parent_function.insert(id, slot.map_or(*g, |s| s.owner));
                if let Some(s) = slot {
                    ctx.scope_parents.insert(id, ctx.scope_ref(s.owner));
                }
            }
        }
        lap(1, &mut at);
        for k in &plan.set {
            if let Some(stmts) = all_ir.get_mut(&f) {
                let mut r = setter::CallSetter {
                    slot: SlotRef {
                        owner: plan.read_owner,
                        slot: *k,
                    },
                    param: &params[k],
                };
                r.visit_statement_list(stmts);
            }
        }
        for g in std::iter::once(&f).chain(&plan.inner) {
            renamer.changed(*g);
            if let Some(stmts) = all_ir.get_mut(g) {
                let mut r = ReadParams {
                    owner: plan.read_owner,
                    get: &plan.get,
                    params: &params,
                };
                r.visit_statement_list(stmts);
            }
        }
        lap(2, &mut at);
        // The tree: the factory sits where the function did; the function
        // in the factory, created there only.
        // W16g declares the factory where its outside sites meet: the
        // deepest function every outside holder sits in. A function that
        // creates itself has no parent of its own to inherit.
        // Through callbacks, that is where its circle is entered: another member can
        // close over a scope further out (RxJS's `onNext`, over `mergeInternals`').
        let mut meet: Option<BTreeSet<u32>> = None;
        let entries = &around[&f].entries;
        let outside = plan.sites.iter().map(|(g, ..)| g).filter(|g| !inside(g));
        let outside: Vec<u32> = match entries.is_empty() {
            true => outside.copied().collect(),
            false => entries.iter().copied().collect(),
        };
        for g in outside {
            let a = ancestors_of(ctx, g, &mut BTreeSet::new());
            meet = Some(match meet {
                None => a,
                Some(x) => x.intersection(&a).copied().collect(),
            });
        }
        let meet = meet.and_then(|m| {
            m.iter()
                .copied()
                .max_by_key(|&x| ancestors_of(ctx, x, &mut BTreeSet::new()).len())
        });
        if let Some(p) = meet.or_else(|| ctx.parent_function.get(&f).copied()) {
            ctx.parent_function.insert(fac, p);
        }
        ctx.parent_function.insert(f, fac);
        ctx.function_names.insert(fac, fac_name.clone());
        let creators = ctx.shared_creations.remove(&f);
        if crate::analysis::closure::bindings::enabled() {
            crate::ir::merges::had_creators(f, fac, creators.unwrap_or_default());
        }
        census.made += 1;
        census.outcome.insert(f, "factory");
        lap(3, &mut at);
        // A partner's sites in this body are written later, with the variables
        // their plans hold.
        let renamed = unshadow(all_ir, ctx, f, param_names, &mut renamer);
        for plan in plans.values_mut().flatten() {
            for v in plan
                .sites
                .iter_mut()
                .flat_map(|(_, _, held)| held.iter_mut().flatten())
            {
                if let Some(name) = v.slot.and_then(|s| renamed.get(&s)) {
                    v.name = name.clone();
                }
            }
        }
        lap(4, &mut at);
        log::debug!(target: "sc2c", "SC2c F{f}: factory F{fac} `{fac_name}` over {} slots, {} sites", plan.slots.len(), plan.sites.len());
    }
    tt.end();
    for (i, step) in ["parameters", "sites", "reads", "placement", "unshadow"]
        .iter()
        .enumerate()
    {
        timing::record(&format!("SC2c/ make factories: {step}"), steps[i]);
    }
    let [build, taken, walk, other, declared, shadow] =
        crate::analysis::closure::rename::take_times();
    timing::record("SC2c/ make factories: unshadow index", build);
    timing::record("SC2c/ make factories: unshadow taken_at", taken);
    timing::record("SC2c/ make factories: unshadow walks", walk);
    timing::record("SC2c/ make factories: unshadow taken_at other/param", other);
    timing::record("SC2c/ make factories: unshadow taken_at declared", declared);
    timing::record("SC2c/ make factories: unshadow taken_at shadow", shadow);
    census
}
