// A copy whose methods object is in a local of its own (`x = {…};
// return Object.assign(p, x)`) is the copy that has it in the call
// (ts-pattern's `chainable`): hermesc keeps the local where a value needed a
// register. The local is folded into the call on trial bodies, and a body in
// which no copy is replaced is put back as it was.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::super::helper_census::nested_lists;
use super::super::inlined_slices::{binding_writes, has_effect, key, reads_of};
use crate::ir::utils::map_nested_bodies_mut;

use super::super::creation_factory::is_factory;
use crate::ir::{AssignTarget, Binding, Expression, MutVisitor, Statement, Value, Var, Visitor};

fn local_of(s: &Statement) -> Option<(&Var, &Expression)> {
    let (v, value) = match s {
        Statement::Let { name, value, .. } => (name, value),
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(v)),
            value,
        } => (v, value),
        _ => return None,
    };
    v.slot.is_none().then_some((v, value))
}

// A call is a statement's whole value.
fn call_of(s: &mut Statement) -> Option<&mut Expression> {
    let value = match s {
        Statement::Return(Some(e)) | Statement::Expr(e) => e,
        Statement::Let { value, .. }
        | Statement::Assign {
            target: AssignTarget::Binding(_),
            value,
        } => value,
        _ => return None,
    };
    matches!(value, Expression::Call { .. }).then_some(value)
}

fn is_var(e: &Expression, k: &str) -> bool {
    matches!(e, Expression::Value(Value::Binding(Binding::Variable(v))) if key(v) == k)
}

fn as_stmt(e: &Expression) -> Statement {
    Statement::Expr(e.clone())
}

// The argument `k`, of the call or of a call among its arguments. `free`: the
// value may move past what the call evaluates first.
fn argument<'e>(call: &'e mut Expression, k: &str, free: bool) -> Option<&'e mut Expression> {
    let Expression::Call { callee, arguments } = call else {
        return None;
    };
    if !free && has_effect(&as_stmt(callee)) {
        return None;
    }
    for a in arguments {
        if is_var(a, k) {
            return Some(a);
        }
        if reads_of(&as_stmt(a)).contains(k) {
            return argument(a, k, free);
        }
        if !free && has_effect(&as_stmt(a)) {
            return None;
        }
    }
    None
}

// Closures, constants and locals, or a factory's closure over those: nothing
// that runs in between can change what it is, short of a store into one of
// the locals. `scopes`: the copies' own, when no closure stores into them.
fn settled(e: &Expression, scopes: &BTreeSet<u32>) -> bool {
    match e {
        Expression::Function { .. } | Expression::Value(Value::Constant(_)) => true,
        Expression::Value(Value::Binding(Binding::Variable(v))) => {
            v.slot.is_none_or(|s| scopes.contains(&s.owner))
        }
        Expression::Call { callee, arguments } => {
            matches!(&**callee, Expression::Function { id, .. } if is_factory(id.0))
                && arguments.iter().all(|a| settled(a, scopes))
        }
        Expression::Object { properties } => properties.iter().all(|p| {
            !matches!(p.key, crate::ir::PropertyKey::Computed(_)) && settled(&p.value, scopes)
        }),
        _ => false,
    }
}

// Inside its own family a factory is called by its name (SC2c): the name
// becomes the factory, as every other site has it.
struct Named<'n>(&'n HashMap<String, u32>);

impl Named<'_> {
    fn factory(&self, callee: &Expression) -> Option<(u32, String)> {
        let Expression::Value(Value::Binding(Binding::Variable(v))) = callee else {
            return None;
        };
        if v.slot.is_some() || !v.local.is_some_and(|l| l.is_made()) {
            return None;
        }
        self.0.get(v.name.as_str()).map(|&id| (id, v.name.clone()))
    }

    fn any(&self, body: &[Statement]) -> bool {
        struct A<'x, 'n>(&'x Named<'n>, bool);
        impl<'a> Visitor<'a> for A<'_, '_> {
            fn visit_expression(&mut self, e: &'a Expression) {
                if let Expression::Call { callee, .. } = e {
                    self.1 |= self.0.factory(callee).is_some();
                }
                self.walk_expression(e);
            }
        }
        let mut a = A(self, false);
        for s in body {
            a.visit_statement(s);
        }
        a.1
    }
}

impl MutVisitor for Named<'_> {
    fn visit_expression(&mut self, e: &mut Expression) {
        if let Expression::Call { callee, .. } = e {
            if let Some((id, name)) = self.factory(callee) {
                **callee = Expression::Function {
                    id: crate::ir::FunctionId(id),
                    name: Some(name),
                    is_arrow: false,
                    is_async: false,
                    is_generator: false,
                    env: None,
                };
            }
        }
        self.walk_expression(e);
    }
}

// How often each local is read and written in the body.
#[derive(Default)]
struct Uses(HashMap<String, (usize, usize)>);

impl<'a> Visitor<'a> for Uses {
    fn visit_statement(&mut self, s: &'a Statement) {
        if let Statement::Let { name, .. } = s {
            self.0.entry(key(name)).or_default().1 += 1;
        }
        self.walk_statement(s);
    }
    fn visit_expression(&mut self, e: &'a Expression) {
        if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
            self.0.entry(key(v)).or_default().0 += 1;
        }
        self.walk_expression(e);
    }
    fn visit_assign_target(&mut self, t: &'a AssignTarget) {
        if let AssignTarget::Binding(Binding::Variable(v)) = t {
            self.0.entry(key(v)).or_default().1 += 1;
        }
        self.walk_assign_target(t);
    }
}

fn holds_creation(s: &Statement, fns: &BTreeSet<u32>) -> bool {
    matches!(local_of(s), Some((_, Expression::Object { .. })))
        && super::super::inlined_slices::creates_on(
            s,
            &super::super::inlined_slices::Creations::any(fns),
        )
}

// (list, the local's statement, the call's statement, the local, whether it
// may move past effects).
type Fold = (usize, usize, usize, String, bool);

fn find(
    list: &[Statement],
    fns: &BTreeSet<u32>,
    scopes: &BTreeSet<u32>,
    uses: &mut dyn FnMut(&str) -> (usize, usize),
    out: &mut Vec<Fold>,
) {
    for (i, s) in list.iter().enumerate() {
        for inner in nested_lists(s) {
            find(inner, fns, scopes, uses, out);
        }
        if !holds_creation(s, fns) || has_effect(s) {
            continue;
        }
        let Some((v, value)) = local_of(s) else {
            continue;
        };
        let k = key(v);
        if uses(&k) != (1, 1) {
            continue;
        }
        let free = settled(value, scopes);
        let reads = reads_of(s);
        for (j, t) in list.iter().enumerate().skip(i + 1) {
            if reads_of(t).contains(&k) {
                let mut t = t.clone();
                if call_of(&mut t).is_some_and(|c| argument(c, &k, free).is_some()) {
                    out.push((list.as_ptr() as usize, i, j, k, free));
                }
                break;
            }
            if (!free && has_effect(t)) || binding_writes(t).iter().any(|w| reads.contains(w)) {
                break;
            }
        }
    }
}

fn apply(list: &mut Vec<Statement>, folds: &[Fold]) {
    for s in list.iter_mut() {
        map_nested_bodies_mut(s, |mut l| {
            apply(&mut l, folds);
            l
        });
    }
    let here = list.as_ptr() as usize;
    let mut gone = Vec::new();
    for (_, i, j, k, free) in folds.iter().filter(|f| f.0 == here) {
        let Some(value) = local_of(&list[*i]).map(|(_, e)| e.clone()) else {
            continue;
        };
        if let Some(a) = call_of(&mut list[*j]).and_then(|c| argument(c, k, *free)) {
            *a = value;
            gone.push(*i);
        }
    }
    gone.sort_unstable();
    for i in gone.into_iter().rev() {
        list.remove(i);
    }
}

// The factories a body calls by their names.
pub(super) fn named_in(
    body: &[Statement],
    factories: &HashMap<String, u32>,
    out: &mut HashMap<String, u32>,
) {
    struct C<'x, 'n>(Named<'n>, &'x mut HashMap<String, u32>);
    impl<'a> Visitor<'a> for C<'_, '_> {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Call { callee, .. } = e {
                self.1
                    .extend(self.0.factory(callee).map(|(id, name)| (name, id)));
            }
            self.walk_expression(e);
        }
    }
    let mut c = C(Named(factories), out);
    for s in body {
        c.visit_statement(s);
    }
}

// Makes every call of these factories by name one of the factory itself. A
// name is in scope while the factory is on a cycle and declared once (W16g);
// a call that replaced a copy can take it off the cycle, and it is then
// printed where it is created, out of reach of the names left (ts-pattern's
// array `optional`, still named in `select`).
pub(super) fn by_function(
    all_ir: &mut BTreeMap<u32, Vec<Statement>>,
    factories: &HashMap<String, u32>,
) {
    if factories.is_empty() {
        return;
    }
    let mut named = Named(factories);
    for body in all_ir.values_mut() {
        if named.any(body) {
            for s in body.iter_mut() {
                named.visit_statement(s);
            }
        }
    }
}

// Folds in each creator's body; returns the bodies it changed, as they were.
pub(super) fn fold(
    all_ir: &mut BTreeMap<u32, Vec<Statement>>,
    factories: &HashMap<String, u32>,
    fns: &BTreeSet<u32>,
    sites: &[(u32, u32)],
) -> BTreeMap<u32, Vec<Statement>> {
    let mut before = BTreeMap::new();
    let (_, writes) = super::made::family_slots(all_ir, fns, sites);
    let scopes: BTreeSet<u32> = if writes.is_empty() {
        sites.iter().map(|&(_, owner)| owner).collect()
    } else {
        BTreeSet::new()
    };
    let creators: BTreeSet<u32> = sites.iter().map(|&(g, _)| g).collect();
    for g in creators {
        let Some(body) = all_ir.get_mut(&g) else {
            continue;
        };
        let mut named = Named(factories);
        if !factories.is_empty() && named.any(body) {
            before.insert(g, body.clone());
            for s in body.iter_mut() {
                named.visit_statement(s);
            }
        }
        let mut folds = Vec::new();
        let mut counted: Option<Uses> = None;
        find(
            body,
            fns,
            &scopes,
            &mut |k| {
                let uses = counted.get_or_insert_with(|| {
                    let mut u = Uses::default();
                    for s in body.iter() {
                        u.visit_statement(s);
                    }
                    u
                });
                uses.0.get(k).copied().unwrap_or_default()
            },
            &mut folds,
        );
        if !folds.is_empty() {
            before.entry(g).or_insert_with(|| body.clone());
            apply(body, &folds);
        }
    }
    before
}

// A slot filled from an outer variable the copy also reads through a local
// taken from it just before (`obj = closure_1; … s1 = closure_1; obj.get(…)`)
// is filled from the local: the copy then reads one value, as the copy that
// holds it in a local alone does.
fn fill_from_local(
    list: &mut [Statement],
    owners: &BTreeSet<u32>,
    uses: &HashMap<String, (usize, usize)>,
) -> bool {
    let mut hit = false;
    for i in 0..list.len() {
        map_nested_bodies_mut(&mut list[i], |mut l| {
            hit |= fill_from_local(&mut l, owners, uses);
            l
        });
        let Some(k) = filled_from(&list[i], owners) else {
            continue;
        };
        let mut found = None;
        for t in list[..i].iter().rev() {
            if let Some((v, Expression::Value(Value::Binding(Binding::Variable(x))))) = local_of(t)
            {
                if key(x) == k && uses.get(&key(v)).is_some_and(|&(r, w)| w == 1 && r > 0) {
                    found = Some(v.clone());
                    break;
                }
            }
            if has_effect(t) || binding_writes(t).contains(&k) {
                break;
            }
        }
        let read_later = |v: &Var| list[i + 1..].iter().any(|t| reads_of(t).contains(&key(v)));
        if let Some(v) = found.filter(read_later) {
            if let Statement::Assign { value, .. } = &mut list[i] {
                *value = Expression::Value(Value::Binding(Binding::Variable(v)));
                hit = true;
            }
        }
    }
    hit
}

// The outer variable that fills a slot of one of the copies' scopes.
fn filled_from(s: &Statement, owners: &BTreeSet<u32>) -> Option<String> {
    let Statement::Assign {
        target: AssignTarget::Binding(Binding::Variable(t)),
        value: Expression::Value(Value::Binding(Binding::Variable(x))),
    } = s
    else {
        return None;
    };
    let from = x.slot?.owner;
    (owners.contains(&t.slot?.owner) && t.slot?.owner != from).then(|| key(x))
}

fn any_fill(list: &[Statement], owners: &BTreeSet<u32>) -> bool {
    list.iter().any(|s| {
        filled_from(s, owners).is_some() || nested_lists(s).iter().any(|l| any_fill(l, owners))
    })
}

// `slot = bind(x); if (typeof f !== "function") throw …;` is `v = bind(x); if (…)
// throw …; slot = v;`: the value is computed before the check on the function
// called, as a call's argument is, and the scope is not built yet (zustand's
// `toThenable(storage.getItem.bind(storage))(name)`).
pub(super) fn fills_after_guards(
    all_ir: &mut BTreeMap<u32, Vec<Statement>>,
    sites: &[(u32, u32)],
    before: &mut BTreeMap<u32, Vec<Statement>>,
) {
    fn go(mut list: Vec<Statement>, owners: &BTreeSet<u32>, hit: &mut bool) -> Vec<Statement> {
        for s in &mut list {
            map_nested_bodies_mut(s, |l| go(l, owners, hit));
        }
        let mut i = 0;
        while i + 1 < list.len() {
            let fill = match &list[i] {
                Statement::Assign {
                    target: AssignTarget::Binding(Binding::Variable(v)),
                    ..
                } => v
                    .slot
                    .filter(|s| owners.contains(&s.owner))
                    .map(|_| v.clone()),
                _ => None,
            };
            let moves = |v: &Var| {
                has_effect(&list[i])
                    && super::is_inlined_call_guard(&list[i + 1])
                    && !reads_of(&list[i + 1]).contains(&key(v))
            };
            if let Some(slot) = fill.filter(moves) {
                let value = Var::new(&slot.name);
                let stored = Statement::Assign {
                    target: AssignTarget::Binding(Binding::Variable(slot)),
                    value: Expression::Value(Value::Binding(Binding::Variable(value.clone()))),
                };
                if let Statement::Assign { target, .. } = &mut list[i] {
                    *target = AssignTarget::Binding(Binding::Variable(value));
                }
                list.insert(i + 2, stored);
                *hit = true;
                i += 2;
            }
            i += 1;
        }
        list
    }
    let owners: BTreeSet<u32> = sites.iter().map(|&(_, o)| o).collect();
    let creators: BTreeSet<u32> = sites.iter().map(|&(g, _)| g).collect();
    for g in creators {
        let Some(body) = all_ir.get_mut(&g) else {
            continue;
        };
        let mut hit = false;
        let moved = go(body.clone(), &owners, &mut hit);
        if hit {
            let whole = std::mem::replace(body, moved);
            before.entry(g).or_insert(whole);
        }
    }
}

pub(super) fn fills_from_locals(
    all_ir: &mut BTreeMap<u32, Vec<Statement>>,
    sites: &[(u32, u32)],
    before: &mut BTreeMap<u32, Vec<Statement>>,
) {
    let owners: BTreeSet<u32> = sites.iter().map(|&(_, o)| o).collect();
    let creators: BTreeSet<u32> = sites.iter().map(|&(g, _)| g).collect();
    for g in creators {
        let Some(body) = all_ir.get_mut(&g).filter(|b| any_fill(b, &owners)) else {
            continue;
        };
        let mut uses = Uses::default();
        for s in body.iter() {
            uses.visit_statement(s);
        }
        let whole = body.clone();
        if fill_from_local(body, &owners, &uses.0) {
            before.entry(g).or_insert(whole);
        }
    }
}
