// Renaming a slot by its identity (IDENTITY_PLAN.md A3 step 5a).
//
// A naming pass decides a slot's name once; before this it then renamed each
// body by spelling (`rename_variables_in_stmts`), body by body, and the
// context separately (`update_slot_variable`). A rename that reached some
// bodies and not others gave one variable two names (I1), and one that met a
// body's own variable of the old spelling renamed that too (I2). Here the slot
// is renamed where its stamp is, in every body, and in the context with it.
//
// The new name is refused when it already means another variable anywhere the
// slot's bodies can see (I2): in a body that uses the slot or lies between a
// reader and the slot's owner, another slot, a local, a parameter or a
// declared function of that name; or a slot of an enclosing function that a
// body under the slot's owner reads under that name, which the slot would
// then shadow. The owner's own local or parameter of the name is no refusal
// when the slot is stored from it: the slot
// is named after the value stored into it, and the two print as one variable
// (an alias, as the identity checker counts it). Once parameter names are
// final (`params_settled`, W11f), a parameter the slot does not copy is
// another variable: `instrumentPageLoad = arg0.instrumentPageLoad` printed as
// a store over the parameter of that name, read afterwards as the options
// object. Before, W11f drops the parameter's name instead.

use super::ClosureContext;
use crate::ir::{
    AssignTarget, Binding, Expression, Identity, MutVisitor, SlotRef, Statement, Value,
};
use crate::ir::{Var, Visitor};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

// What renaming did: the slots renamed, the references changed, and the slots
// refused with the body where the name was taken.
#[derive(Debug, Default)]
pub struct Renamed {
    pub slots: Vec<SlotRef>,
    pub refs: usize,
    pub refused: Vec<(SlotRef, u32)>,
}

// Every name each body uses, with the identities it stands for there, and the
// bodies each slot is used in. Built once per batch and kept up to date as
// renames are accepted.
struct Index {
    names: HashMap<u32, HashMap<String, HashMap<Option<Identity>, u32>>>,
    by_name: HashMap<String, HashSet<(u32, Option<Identity>)>>,
    bodies: HashMap<SlotRef, BTreeSet<u32>>,
}

fn for_each_var(stmts: &[Statement], f: &mut dyn FnMut(&Var)) {
    struct C<'f>(&'f mut dyn FnMut(&Var));
    impl<'a> Visitor<'a> for C<'_> {
        fn visit_statement(&mut self, s: &'a Statement) {
            if let Statement::Let { name, .. } = s {
                (self.0)(name);
            }
            self.walk_statement(s);
        }
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                (self.0)(v);
            }
            self.walk_expression(e);
        }
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                (self.0)(v);
            }
            self.walk_assign_target(t);
        }
    }
    let mut c = C(f);
    for s in stmts {
        c.visit_statement(s);
    }
}

impl Index {
    fn build(all_ir: &BTreeMap<u32, Vec<Statement>>) -> Self {
        let mut index = Index {
            names: HashMap::new(),
            by_name: HashMap::new(),
            bodies: HashMap::new(),
        };
        for (&fid, stmts) in all_ir {
            let mut names: HashMap<String, HashMap<Option<Identity>, u32>> = HashMap::new();
            for_each_var(stmts, &mut |v| {
                *names
                    .entry(v.name.clone())
                    .or_default()
                    .entry(v.identity())
                    .or_default() += 1;
                if let Some(s) = v.slot {
                    index.bodies.entry(s).or_default().insert(fid);
                }
            });
            for (n, ids) in &names {
                let e = index.by_name.entry(n.clone()).or_default();
                for id in ids.keys() {
                    e.insert((fid, *id));
                }
            }
            index.names.insert(fid, names);
        }
        index
    }

    // Move `count` references of `id` in `body` from `old` to `new`.
    fn moved(&mut self, body: u32, id: Option<Identity>, old: &str, new: &str, count: u32) {
        let names = self.names.entry(body).or_default();
        if let Some(ids) = names.get_mut(old) {
            if let Some(c) = ids.get_mut(&id) {
                *c = c.saturating_sub(count);
                if *c == 0 {
                    ids.remove(&id);
                    if let Some(e) = self.by_name.get_mut(old) {
                        e.remove(&(body, id));
                    }
                }
            }
            if ids.is_empty() {
                names.remove(old);
            }
        }
        *names
            .entry(new.to_string())
            .or_default()
            .entry(id)
            .or_default() += count;
        self.by_name
            .entry(new.to_string())
            .or_default()
            .insert((body, id));
    }
}

// The functions on the way from each body using `slot` up to the function that
// holds it, both ends included.
fn chain_of(ctx: &ClosureContext, slot: SlotRef, readers: &BTreeSet<u32>) -> BTreeSet<u32> {
    let home = ctx.scope_function(slot.owner);
    let mut out = BTreeSet::from([home]);
    for &r in readers {
        out.insert(r);
        let mut seen = HashSet::from([r]);
        let mut g = r;
        while let Some(&p) = ctx.parent_function.get(&g) {
            let f = ctx.scope_function(p);
            if g == home || f == home || !seen.insert(p) {
                break;
            }
            out.insert(f);
            g = p;
        }
    }
    out
}

// The functions enclosing `body`, block scopes mapped to theirs, `body` included.
fn enclosing(ctx: &ClosureContext, body: u32) -> HashSet<u32> {
    let mut out: HashSet<u32> = ctx
        .ancestors_of(body)
        .into_iter()
        .map(|s| ctx.scope_function(s))
        .collect();
    out.insert(body);
    out
}

// Whether the body stores parameter `index` into `slot`, as itself or through
// the local it was baked into.
fn stores_param(stmts: Option<&Vec<Statement>>, slot: SlotRef, index: u32) -> bool {
    stores(stmts, slot, &|value| match value {
        Expression::Value(Value::Parameter(i)) => *i == index,
        Expression::Value(Value::Binding(Binding::Variable(v))) => {
            v.slot.is_none() && v.local.and_then(|l| l.param_index()) == Some(index)
        }
        _ => false,
    })
}

// Whether the body stores the local `local` into `slot`.
fn stores_local(stmts: Option<&Vec<Statement>>, slot: SlotRef, local: crate::ir::LocalRef) -> bool {
    stores(stmts, slot, &|value| {
        matches!(value, Expression::Value(Value::Binding(Binding::Variable(v)))
            if v.slot.is_none() && v.local == Some(local))
    })
}

fn stores(
    stmts: Option<&Vec<Statement>>,
    slot: SlotRef,
    value_is: &dyn Fn(&Expression) -> bool,
) -> bool {
    struct S<'f>(SlotRef, &'f dyn Fn(&Expression) -> bool, bool);
    impl<'a> Visitor<'a> for S<'_> {
        fn visit_statement(&mut self, s: &'a Statement) {
            let (target, value) = match s {
                Statement::Assign {
                    target: AssignTarget::Binding(Binding::Variable(v)),
                    value,
                } => (v, value),
                Statement::Let { name, value, .. } => (name, value),
                _ => return self.walk_statement(s),
            };
            if target.slot == Some(self.0) {
                self.2 |= (self.1)(value);
            }
            self.walk_statement(s);
        }
    }
    let mut v = S(slot, value_is, false);
    for s in stmts.into_iter().flatten() {
        v.visit_statement(s);
    }
    v.2
}

// Where `name` already means another variable for `slot`'s bodies, if it does.
fn taken_at(
    all_ir: &BTreeMap<u32, Vec<Statement>>,
    ctx: &ClosureContext,
    index: &Index,
    slot: SlotRef,
    name: &str,
    params: &BTreeMap<u32, Vec<Option<String>>>,
    declared: &mut HashMap<u32, HashSet<String>>,
) -> Option<u32> {
    let none = BTreeSet::new();
    let readers = index.bodies.get(&slot).unwrap_or(&none);
    let chain = chain_of(ctx, slot, readers);
    let me = Some(Identity::Slot(slot));
    let home = ctx.scope_function(slot.owner);
    for &b in &chain {
        let alias = |id: &Option<Identity>| match id {
            Some(Identity::Local(l)) => b == home && stores_local(all_ir.get(&b), slot, *l),
            _ => false,
        };
        let other = index
            .names
            .get(&b)
            .and_then(|n| n.get(name))
            .is_some_and(|ids| ids.keys().any(|id| *id != me && !alias(id)));
        let param = params.get(&b).is_some_and(|ps| {
            ps.iter().enumerate().any(|(i, p)| {
                p.as_deref() == Some(name)
                    && (b != home
                        || ctx.params_settled && !stores_param(all_ir.get(&b), slot, i as u32))
            })
        });
        let function = declared
            .entry(b)
            .or_insert_with(|| ctx.declared_function_names(b))
            .contains(name);
        if other || param || function {
            return Some(b);
        }
    }
    // A body under the slot's owner reading an enclosing function's slot of
    // this name: the slot's binding would shadow it there.
    let above = enclosing(ctx, home);
    for &(b, id) in index.by_name.get(name).into_iter().flatten() {
        let Some(Identity::Slot(t)) = id else {
            continue;
        };
        let t_home = ctx.scope_function(t.owner);
        if t != slot
            && t_home != home
            && above.contains(&t_home)
            && enclosing(ctx, b).contains(&home)
        {
            return Some(b);
        }
    }
    None
}

// Rename each slot to its name in every body and in the context, in order,
// refusing a name another variable holds where the slot is seen.
pub fn rename_slots(
    all_ir: &mut BTreeMap<u32, Vec<Statement>>,
    ctx: &mut ClosureContext,
    renames: &[(SlotRef, String)],
    params: &BTreeMap<u32, Vec<Option<String>>>,
) -> Renamed {
    let mut out = Renamed::default();
    if renames.is_empty() {
        return out;
    }
    let mut index = Index::build(all_ir);
    let mut declared: HashMap<u32, HashSet<String>> = HashMap::new();
    for (slot, name) in renames {
        if let Some(b) = taken_at(all_ir, ctx, &index, *slot, name, params, &mut declared) {
            out.refused.push((*slot, b));
            continue;
        }
        let bodies: Vec<u32> = index
            .bodies
            .get(slot)
            .map(|b| b.iter().copied().collect())
            .unwrap_or_default();
        for b in bodies {
            let Some(stmts) = all_ir.get_mut(&b) else {
                continue;
            };
            let mut olds: BTreeMap<String, u32> = BTreeMap::new();
            rename_slot_in(stmts, *slot, name, &mut olds);
            for (old, count) in olds {
                out.refs += count as usize;
                index.moved(b, Some(Identity::Slot(*slot)), &old, name, count);
            }
        }
        ctx.update_slot_variable(slot.owner, slot.slot, name.clone());
        out.slots.push(*slot);
    }
    out
}

// The variables other than `except` that `name` stands for in `body`.
pub fn others_named(
    all_ir: &BTreeMap<u32, Vec<Statement>>,
    body: u32,
    name: &str,
    except: Identity,
) -> Vec<Option<Identity>> {
    let mut out: Vec<Option<Identity>> = Vec::new();
    if let Some(stmts) = all_ir.get(&body) {
        for_each_var(stmts, &mut |v| {
            if v.name == name && v.identity() != Some(except) && !out.contains(&v.identity()) {
                out.push(v.identity());
            }
        });
    }
    out
}

// Every name used in these bodies.
pub fn names_in_bodies<'a>(
    all_ir: &'a BTreeMap<u32, Vec<Statement>>,
    bodies: impl IntoIterator<Item = &'a u32>,
) -> HashSet<String> {
    let mut out = HashSet::new();
    for b in bodies {
        if let Some(stmts) = all_ir.get(b) {
            for_each_var(stmts, &mut |v| {
                out.insert(v.name.clone());
            });
        }
    }
    out
}

// Give a function's local (a register it was named from) `name` wherever it
// is referenced.
pub fn rename_local(
    all_ir: &mut BTreeMap<u32, Vec<Statement>>,
    local: crate::ir::LocalRef,
    name: &str,
) -> usize {
    struct R<'a>(crate::ir::LocalRef, &'a str, usize);
    impl R<'_> {
        fn var(&mut self, v: &mut Var) {
            if v.slot.is_none() && v.local == Some(self.0) && v.name != self.1 {
                v.name = self.1.to_string();
                self.2 += 1;
            }
        }
    }
    impl MutVisitor for R<'_> {
        fn visit_statement(&mut self, s: &mut Statement) {
            if let Statement::Let { name, .. } = s {
                self.var(name);
            }
            self.walk_statement(s);
        }
        fn visit_expression(&mut self, e: &mut Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                self.var(v);
            }
            self.walk_expression(e);
        }
        fn visit_assign_target(&mut self, t: &mut AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                self.var(v);
            }
            self.walk_assign_target(t);
        }
    }
    let mut r = R(local, name, 0);
    for stmts in all_ir.values_mut() {
        for s in stmts.iter_mut() {
            r.visit_statement(s);
        }
    }
    r.2
}

// Give every reference stamped `slot` in these statements `name`, counting the
// names it had.
pub fn rename_slot_in(
    stmts: &mut [Statement],
    slot: SlotRef,
    name: &str,
    olds: &mut BTreeMap<String, u32>,
) {
    struct R<'a> {
        slot: SlotRef,
        name: &'a str,
        olds: &'a mut BTreeMap<String, u32>,
    }
    impl R<'_> {
        fn var(&mut self, v: &mut Var) {
            if v.slot == Some(self.slot) && v.name != self.name {
                *self.olds.entry(std::mem::take(&mut v.name)).or_default() += 1;
                v.name = self.name.to_string();
            }
        }
    }
    impl MutVisitor for R<'_> {
        fn visit_statement(&mut self, s: &mut Statement) {
            if let Statement::Let { name, .. } = s {
                self.var(name);
            }
            self.walk_statement(s);
        }
        fn visit_expression(&mut self, e: &mut Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                self.var(v);
            }
            self.walk_expression(e);
        }
        fn visit_assign_target(&mut self, t: &mut AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                self.var(v);
            }
            self.walk_assign_target(t);
        }
    }
    let mut r = R { slot, name, olds };
    for s in stmts {
        r.visit_statement(s);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn var(name: &str, slot: Option<SlotRef>) -> Expression {
        Expression::Value(Value::Binding(Binding::Variable(Var::with_slot(
            name, slot,
        ))))
    }

    fn ctx() -> ClosureContext {
        // 1 holds the slot, 2 reads it, 3 is 2's sibling.
        let mut ctx = ClosureContext::default();
        ctx.parent_function.insert(2, 1);
        ctx.parent_function.insert(3, 1);
        ctx
    }

    #[test]
    fn a_slot_is_renamed_in_every_body_and_a_local_of_its_old_name_stays() {
        let s = SlotRef { owner: 1, slot: 0 };
        let mut all_ir = BTreeMap::new();
        all_ir.insert(1, vec![Statement::Expr(var("closure_0", Some(s)))]);
        let local = Expression::Value(Value::Binding(Binding::Variable(Var::with_local(
            "closure_0",
            crate::ir::LocalRef {
                function: 2,
                reg: 4,
            },
        ))));
        all_ir.insert(
            2,
            vec![
                Statement::Expr(var("closure_0", Some(s))),
                Statement::Expr(local.clone()),
            ],
        );
        let mut ctx = ctx();
        let done = rename_slots(
            &mut all_ir,
            &mut ctx,
            &[(s, "items".into())],
            &BTreeMap::new(),
        );
        assert_eq!(done.slots, vec![s]);
        assert_eq!(done.refs, 2);
        assert_eq!(all_ir[&1], vec![Statement::Expr(var("items", Some(s)))]);
        assert_eq!(all_ir[&2][1], Statement::Expr(local));
    }

    #[test]
    fn a_name_another_variable_holds_where_the_slot_is_seen_is_refused() {
        let s = SlotRef { owner: 1, slot: 0 };
        let t = SlotRef { owner: 1, slot: 1 };
        let mut all_ir = BTreeMap::new();
        all_ir.insert(1, vec![Statement::Expr(var("closure_0", Some(s)))]);
        all_ir.insert(
            2,
            vec![
                Statement::Expr(var("closure_0", Some(s))),
                Statement::Expr(var("items", Some(t))),
            ],
        );
        let mut ctx = ctx();
        let done = rename_slots(
            &mut all_ir,
            &mut ctx,
            &[(s, "items".into())],
            &BTreeMap::new(),
        );
        assert_eq!(done.refused, vec![(s, 2)]);
        assert_eq!(all_ir[&1], vec![Statement::Expr(var("closure_0", Some(s)))]);
        // A parameter of a reader holds it too.
        let params = BTreeMap::from([(2, vec![Some("value".to_string())])]);
        let done = rename_slots(&mut all_ir, &mut ctx, &[(s, "value".into())], &params);
        assert_eq!(done.refused, vec![(s, 2)]);
    }

    // The owner's parameter of the name is an alias only when the slot copies it.
    #[test]
    fn the_owners_parameter_is_an_alias_only_when_the_slot_copies_it() {
        let s = SlotRef { owner: 1, slot: 0 };
        let store = |value: Expression| Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(Var::with_slot("closure_0", Some(s)))),
            value,
        };
        let params = BTreeMap::from([(1, vec![Some("load".to_string())])]);
        let member = Expression::member(Expression::Value(Value::Parameter(0)), "load");
        let mut all_ir = BTreeMap::from([(1, vec![store(member)])]);
        let mut ctx = ctx();
        ctx.params_settled = true;
        let done = rename_slots(&mut all_ir, &mut ctx, &[(s, "load".into())], &params);
        assert_eq!(done.refused, vec![(s, 1)]);
        let mut all_ir = BTreeMap::from([(1, vec![store(Expression::Value(Value::Parameter(0)))])]);
        let done = rename_slots(&mut all_ir, &mut ctx, &[(s, "load".into())], &params);
        assert_eq!(done.slots, vec![s]);
    }

    // So is the owner's local: `closure_0 = arg0` beside a local
    // `instrumentPageLoad = arg0.instrumentPageLoad` cannot take its name.
    #[test]
    fn the_owners_local_is_an_alias_only_when_the_slot_copies_it() {
        let s = SlotRef { owner: 1, slot: 0 };
        let l = crate::ir::LocalRef {
            function: 1,
            reg: 3,
        };
        let local = || {
            Expression::Value(Value::Binding(Binding::Variable(Var::with_local(
                "load", l,
            ))))
        };
        let store = |value: Expression| Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(Var::with_slot("closure_0", Some(s)))),
            value,
        };
        let body = |value: Expression| vec![store(value), Statement::Expr(local())];
        let mut ctx = ctx();
        let mut all_ir = BTreeMap::from([(1, body(Expression::Value(Value::Parameter(0))))]);
        let done = rename_slots(
            &mut all_ir,
            &mut ctx,
            &[(s, "load".into())],
            &BTreeMap::new(),
        );
        assert_eq!(done.refused, vec![(s, 1)]);
        let mut all_ir = BTreeMap::from([(1, body(local()))]);
        let done = rename_slots(
            &mut all_ir,
            &mut ctx,
            &[(s, "load".into())],
            &BTreeMap::new(),
        );
        assert_eq!(done.slots, vec![s]);
    }

    #[test]
    fn a_name_that_would_shadow_an_enclosing_slot_is_refused() {
        // 0 holds `t`, which 2 (under 1) reads as `items`; 1's slot cannot take it.
        let s = SlotRef { owner: 1, slot: 0 };
        let t = SlotRef { owner: 0, slot: 0 };
        let mut all_ir = BTreeMap::new();
        all_ir.insert(0, vec![Statement::Expr(var("items", Some(t)))]);
        all_ir.insert(1, vec![Statement::Expr(var("closure_0", Some(s)))]);
        all_ir.insert(3, vec![Statement::Expr(var("items", Some(t)))]);
        let mut ctx = ctx();
        ctx.parent_function.insert(1, 0);
        let done = rename_slots(
            &mut all_ir,
            &mut ctx,
            &[(s, "items".into())],
            &BTreeMap::new(),
        );
        assert_eq!(done.refused, vec![(s, 3)]);
    }
}
