// INLINED_HELPERS_PLAN.md B3a: a helper hermesc inlined into every caller and
// then dropped, built again from its copies.
//
// Without a surviving original there is nothing for B2 to call. The copies
// that are one slice up to the values their sites put in (B2's `Form`) say
// what the function was: the slice of one of them, on a scope of its own,
// with a parameter for each value that comes from the site. That function is
// then an original like any other: B2 compares every copy with it and
// replaces the ones it can.
//
// Refused: a slice that creates another closure on the creator's scopes, or
// reads something of its creator that is no plain variable (`arguments`); and
// a function fewer than two copies end up calling.

use super::super::inlined_slices::sets_out;
use super::*;
use crate::analysis::ipa::inference::is_generic_name;
use crate::ir::expr::display::is_builtin_global;
use crate::ir::{FunctionId, PropertyKey, SlotRef};

// Below the shared-body copies (`0x4000_0000`), above SC2c's factories.
pub const FIRST_HELPER_ID: u32 = 0x3800_0000;

// A copy that can stand for its group: its form with every fill an argument.
struct Member {
    g: u32,
    owner: u32,
    form: Form,
}

// Whether a variable the slice reads is seen from where the helper goes, and
// so read there as it is: a slot of a scope around every copy, or a factory
// called by its name (SC2c). Anything else is the site's: an argument.
fn is_outer(v: &Var, around: &BTreeSet<u32>) -> bool {
    match (v.slot, v.local) {
        (Some(s), _) => around.contains(&s.owner),
        (None, Some(l)) => l.is_made(),
        (None, None) => false,
    }
}

pub(super) struct ToHelper<'a> {
    pub owner: u32,
    pub helper: u32,
    pub params: &'a BTreeMap<String, u32>,
    pub fns: &'a BTreeSet<u32>,
    // The functions made on a scope around the helper, which it makes there.
    pub others: &'a BTreeSet<u32>,
    // Where the creator builds several scopes for `fns`, the environments that are
    // the copy's own. The helper has that one scope, so it cannot make a closure on
    // another: Discord's `handleLoadMessages` runs one inlined function inside itself,
    // and the inner `forEach` callback sets the inner flag.
    pub envs: Option<&'a HashSet<Option<u32>>>,
    pub refused: bool,
}

impl ToHelper<'_> {
    fn var(&self, v: &mut Var) {
        if let Some(s) = v.slot.filter(|s| s.owner == self.owner) {
            v.slot = Some(SlotRef {
                owner: self.helper,
                slot: s.slot,
            });
        }
    }
}

impl MutVisitor for ToHelper<'_> {
    fn visit_statement(&mut self, s: &mut Statement) {
        if let Statement::Let { name, .. } = s {
            self.var(name);
        }
        self.walk_statement(s);
    }
    fn visit_assign_target(&mut self, t: &mut AssignTarget) {
        if let AssignTarget::Binding(Binding::Variable(v)) = t {
            self.var(v);
        }
        self.walk_assign_target(t);
    }
    fn visit_expression(&mut self, e: &mut Expression) {
        let param = match e {
            Expression::Value(Value::Parameter(i)) => {
                let p = self.params.get(&format!("%p{i}")).copied();
                self.refused |= p.is_none();
                p
            }
            Expression::Value(Value::Binding(Binding::Variable(v))) => {
                self.var(v);
                self.params.get(&key(v)).copied()
            }
            Expression::Function { id, env, .. } => {
                if self.fns.contains(&id.0) {
                    self.refused |= self.envs.is_some_and(|own| !own.contains(env));
                    *env = Some(0);
                } else if self.others.contains(&id.0) {
                    *env = None;
                } else {
                    self.refused |= env.is_some();
                }
                return;
            }
            _ => None,
        };
        if let Some(p) = param {
            *e = Expression::Value(Value::Parameter(p));
            return;
        }
        self.walk_expression(e);
    }
}

// The slots of `owner` the slice fills with a closure of the helper's own: one
// that reads the scope is made in the helper, not passed to it.
fn own_closures(slice: &Slice<'_>, owner: u32, on: &Creations<'_>) -> BTreeSet<u32> {
    slice
        .stmts
        .iter()
        .filter(|s| creates_on(s, on))
        .filter_map(|s| slot_of(s, owner))
        .collect()
}

// Whether the closures, or what they create, use a slot of a scope that is
// neither around the helper, nor one of the copies', nor their own.
fn reads_elsewhere(
    all_ir: &BTreeMap<u32, Vec<Statement>>,
    ctx: &ClosureContext,
    fns: &BTreeSet<u32>,
    sites: &[(u32, u32)],
    around: &BTreeSet<u32>,
) -> bool {
    struct Owners(BTreeSet<u32>);
    impl Owners {
        fn var(&mut self, v: &Var) {
            self.0.extend(v.slot.map(|s| s.owner));
        }
    }
    impl<'a> Visitor<'a> for Owners {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                self.var(v);
            }
            self.walk_expression(e);
        }
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                self.var(v);
            }
            self.walk_assign_target(t);
        }
    }
    let family = family_of(all_ir, fns);
    let mut owners = Owners(BTreeSet::new());
    for s in family.iter().filter_map(|f| all_ir.get(f)).flatten() {
        owners.visit_statement(s);
    }
    owners.0.iter().any(|o| {
        !around.contains(o)
            && !family.contains(&ctx.scope_function(*o))
            && !sites.iter().any(|(_, site)| site == o)
    })
}

// The slots of the copies' scopes the closures, or what they create, read and
// write.
pub(super) fn family_slots(
    all_ir: &BTreeMap<u32, Vec<Statement>>,
    fns: &BTreeSet<u32>,
    sites: &[(u32, u32)],
) -> (BTreeSet<u32>, BTreeSet<u32>) {
    struct S<'s>(&'s [(u32, u32)], BTreeSet<u32>, BTreeSet<u32>);
    impl S<'_> {
        fn slot(&self, v: &Var) -> Option<u32> {
            let s = v.slot?;
            self.0.iter().any(|(_, o)| *o == s.owner).then_some(s.slot)
        }
    }
    impl<'a> Visitor<'a> for S<'_> {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                self.1.extend(self.slot(v));
            }
            self.walk_expression(e);
        }
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                self.2.extend(self.slot(v));
            }
            self.walk_assign_target(t);
        }
    }
    let mut s = S(sites, BTreeSet::new(), BTreeSet::new());
    for st in family_of(all_ir, fns)
        .iter()
        .filter_map(|f| all_ir.get(f))
        .flatten()
    {
        s.visit_statement(st);
    }
    (s.1, s.2)
}

// The copies whose slice ends in a value of its own, by their form.
fn groups(
    all_ir: &BTreeMap<u32, Vec<Statement>>,
    ctx: &ClosureContext,
    fns: &BTreeSet<u32>,
    sites: &[(u32, u32)],
    scopes_in: &dyn Fn(u32) -> usize,
) -> Vec<Vec<Member>> {
    // A family that creates itself again cannot be printed where it is
    // created (B3c): it needs a function to call, if only for the closure.
    let itself = family_of(all_ir, fns)
        .iter()
        .filter_map(|f| all_ir.get(f))
        .any(|body| !created_by(body).is_disjoint(fns));
    let mut by_shape: BTreeMap<Vec<String>, Vec<Member>> = BTreeMap::new();
    let mut by_closure: BTreeMap<Vec<String>, Vec<Member>> = BTreeMap::new();
    let mut unfolded: Vec<Member> = Vec::new();
    for &(g, owner) in sites {
        let Some(body) = all_ir.get(&g) else { continue };
        let on = Creations::of_site(ctx, g, owner, fns, body, scopes_in(g));
        let slice = match find_slice_on(body, owner, &on) {
            Ok(s) => s,
            Err(why) => {
                log::trace!(target: "planb", "B3   {fns:?} in F{g}: no slice: {why}");
                continue;
            }
        };
        let own = own_closures(&slice, owner, &on);
        if let Some(form) = form_unfolded(&slice, owner, &on, Want::Whole, &own) {
            unfolded.push(Member { g, owner, form });
        }
        if let Ok(form) = form(&slice, owner, &on, Want::Whole, &own, true, false) {
            by_shape
                .entry(form.shape.clone())
                .or_default()
                .push(Member { g, owner, form });
        }
        if itself {
            if let Ok(form) = form(&slice, owner, &on, Want::Made, &own, true, false) {
                by_closure
                    .entry(form.shape.clone())
                    .or_default()
                    .push(Member { g, owner, form });
            }
        }
    }
    // A copy with a constant folded in joins those that read the argument,
    // which come first: the helper is written from one of them.
    for m in unfolded {
        if by_shape
            .get(&m.form.shape)
            .is_some_and(|with| with.iter().all(|w| (w.g, w.owner) != (m.g, m.owner)))
        {
            for same in by_shape.values_mut() {
                same.retain(|w| (w.g, w.owner) != (m.g, m.owner));
            }
            by_shape.entry(m.form.shape.clone()).or_default().push(m);
        }
    }
    by_shape.retain(|_, m| !m.is_empty());
    let mut out: Vec<Vec<Member>> = by_shape.into_values().collect();
    out.extend(by_closure.into_values());
    // The most copies; of as many, those that leave out no argument.
    out.sort_by_key(|m| {
        let fills = m.first().map_or(0, |m| m.form.fills.len());
        std::cmp::Reverse((m.len(), if itself { fills } else { 0 }))
    });
    out
}

const NOT_ALIKE: &str = "no two copies alike";

// The function a helper for these copies goes in, and the scopes seen there.
pub(super) fn placed(
    all_ir: &BTreeMap<u32, Vec<Statement>>,
    ctx: &ClosureContext,
    fns: &BTreeSet<u32>,
    sites: &[(u32, u32)],
    members: &[(u32, u32)],
) -> Result<(u32, BTreeSet<u32>), &'static str> {
    // The closures read the scopes above the helper's as they read those above
    // each copy's.
    let tiers = |g: u32, owner: u32| -> Vec<Option<BTreeMap<u32, u32>>> {
        fns.iter()
            .map(|&f| {
                ctx.shared_tiers(f)
                    .into_iter()
                    .find(|(c, t)| *c == g && t.get(&0) == Some(&owner))
                    .map(|(_, mut t)| {
                        t.remove(&0);
                        t
                    })
            })
            .collect()
    };
    let above = tiers(members[0].0, members[0].1);
    let mut around: Option<Vec<u32>> = None;
    let mut alike = 0;
    // A copy inside the closures is inside the helper once they are, so the
    // copies outside say where that is. (Two closures that create each other
    // each have the other above them, and nothing past it.)
    let family = family_of(all_ir, fns);
    let outside = members
        .iter()
        .any(|&(g, owner)| !family.contains(&g) && tiers(g, owner) == above);
    for &(g, owner) in members {
        if tiers(g, owner) != above {
            continue;
        }
        alike += 1;
        if outside && family.contains(&g) {
            continue;
        }
        // Above the copy's scope, which need not be the creator's: a block
        // can be built on the creator's own scope, or beside it.
        let c = ctx.ancestors_of(owner);
        around = Some(match around {
            None => c,
            Some(x) => x.into_iter().filter(|a| c.contains(a)).collect(),
        });
    }
    if alike < 2 {
        log::trace!(
            target: "planb",
            "B3   {fns:?}: {} alike, above {:?}",
            members.len(),
            members.iter().map(|&(g, owner)| (g, tiers(g, owner))).collect::<Vec<_>>()
        );
        return Err(NOT_ALIKE);
    }
    let around = around.unwrap_or_default();
    let place = *around.first().ok_or("no function around the copies")?;
    let around: BTreeSet<u32> = around.into_iter().collect();
    if above
        .iter()
        .flatten()
        .flat_map(BTreeMap::values)
        .any(|s| !around.contains(s))
    {
        return Err("the closures read a scope of the creator's");
    }
    // Where the tiers are not known, the slots' own stamps say it: the `step`
    // TypeScript's `verb(n)` closes over reads the `f`, `y` and `t` of the
    // `__generator` around that copy.
    if reads_elsewhere(all_ir, ctx, fns, sites, &around) {
        return Err("the closures read a scope the helper is not in");
    }
    Ok((place, around))
}

// Adds the function to the program and returns it as an original, with what
// to put back if too few copies call it.
#[allow(clippy::too_many_arguments)]
pub(super) fn from_copies(
    all_ir: &mut BTreeMap<u32, Vec<Statement>>,
    ctx: &mut ClosureContext,
    param_names: &mut BTreeMap<u32, Vec<Option<String>>>,
    fns: &BTreeSet<u32>,
    sites: &[(u32, u32)],
    scopes_in: &dyn Fn(u32) -> usize,
    helper: u32,
    names: &mut HashSet<String>,
) -> Result<Original, &'static str> {
    let groups = groups(all_ir, ctx, fns, sites, scopes_in);
    let group = groups.into_iter().next().ok_or("no copy ends in a value")?;
    let rep = &group[0];
    let members: Vec<(u32, u32)> = group.iter().map(|m| (m.g, m.owner)).collect();
    let placed = placed(all_ir, ctx, fns, sites, &members);
    if let (Err(NOT_ALIKE), [m]) = (&placed, group.as_slice()) {
        log::trace!(target: "planb", "B3 shape of F{}\n{}", m.g, m.form.shape.join("\n"));
    }
    let (place, around) = placed?;

    // A slot every copy fills with the same constant is the helper's own.
    let own: BTreeSet<u32> = rep
        .form
        .fills
        .iter()
        .filter(|(k, v)| {
            is_constant_literal(v) && group.iter().all(|m| m.form.fills.get(k) == Some(v))
        })
        .map(|(k, _)| *k)
        .collect();
    // The parameters: the slots the sites fill, then what else is theirs. A
    // variable that also fills a slot is that slot's parameter.
    let mut slot_param: BTreeMap<u32, u32> = BTreeMap::new();
    let mut params: BTreeMap<String, u32> = BTreeMap::new();
    let mut wanted: Vec<String> = Vec::new();
    for (&k, v) in rep.form.fills.iter().filter(|(k, _)| !own.contains(k)) {
        let var = match v {
            Expression::Value(Value::Binding(Binding::Variable(v))) => Some(key(v)),
            Expression::Value(Value::Parameter(i)) => Some(format!("%p{i}")),
            _ => None,
        };
        let i = match var.as_ref().and_then(|v| params.get(v)) {
            Some(&i) => i,
            None => {
                wanted.push(match v {
                    Expression::Value(Value::Binding(Binding::Variable(v))) => v.name.clone(),
                    _ => String::new(),
                });
                wanted.len() as u32 - 1
            }
        };
        slot_param.insert(k, i);
        if let Some(v) = var {
            params.insert(v, i);
        }
    }
    for (k, v) in &rep.form.inputs {
        if !is_outer(v, &around) && !params.contains_key(k) {
            params.insert(k.clone(), wanted.len() as u32);
            wanted.push(v.name.clone());
        }
    }

    let body = &all_ir[&rep.g];
    let on = Creations::of_site(ctx, rep.g, rep.owner, fns, body, scopes_in(rep.g));
    let slice = find_slice_on(body, rep.owner, &on)?;
    // A slot the creator fills elsewhere (a class's own scope, whose
    // constructor is no part of d3's `cardinal` copy) would be a variable of
    // the helper's that nothing sets, and hide the one that is.
    let (reads, writes) = family_slots(all_ir, fns, sites);
    let filled: BTreeSet<u32> = slice
        .stmts
        .iter()
        .filter_map(|s| slot_of(s, rep.owner))
        .collect();
    if on
        .stored
        .iter()
        .flatten()
        .any(|k| reads.contains(k) && !writes.contains(k) && !filled.contains(k))
    {
        return Err("the closures read a slot filled outside the copy");
    }
    let mut to = ToHelper {
        owner: rep.owner,
        helper,
        params: &params,
        fns,
        others: &BTreeSet::new(),
        envs: on.envs.as_ref(),
        refused: false,
    };
    let mut made: Vec<Statement> = Vec::new();
    for &i in &rep.form.removed {
        let mut s = slice.stmts[i].clone();
        if i == rep.form.last && rep.form.result_at > 0 {
            let value = expr_at(&s, rep.form.result_at).ok_or("the result is no value")?;
            s = Statement::Return(Some(value));
        }
        match slot_of(&s, rep.owner).and_then(|k| slot_param.get(&k)) {
            Some(&p) => {
                if let Statement::Assign { value, target } = &mut s {
                    *value = Expression::Value(Value::Parameter(p));
                    to.visit_assign_target(target);
                }
            }
            None => to.visit_statement(&mut s),
        }
        if i == rep.form.last {
            let (Statement::Let { value, .. }
            | Statement::Assign { value, .. }
            | Statement::Return(Some(value))) = s
            else {
                return Err("the result is no value");
            };
            // A joined result keeps its statement: it is what marks the
            // helper's own copy (`joined.rs`, which takes it out again).
            if sets_out(&slice.stmts[i], rep.owner) {
                let (set, out) = super::joined::result(helper, value);
                made.push(set);
                s = Statement::Return(Some(out));
            } else {
                s = Statement::Return(Some(value));
            }
        }
        made.push(s);
    }
    if to.refused {
        return Err("creates a closure on another scope of the creator's");
    }

    let shape = register(
        all_ir,
        ctx,
        param_names,
        fns,
        (helper, made),
        wanted,
        (rep.owner, place),
        names,
    );
    let created = HashMap::from([(helper, (1, place, shape))]);
    let orig = original_for(all_ir, ctx, &created, helper, helper, fns, false);
    if orig.is_err() {
        forget(all_ir, ctx, param_names, fns, helper);
    }
    orig
}

// Adds the function to the program, in `place`, on a scope like the copy's
// `like`, and returns its creation. `wanted`: its parameters' names.
#[allow(clippy::too_many_arguments)]
pub(super) fn register(
    all_ir: &mut BTreeMap<u32, Vec<Statement>>,
    ctx: &mut ClosureContext,
    param_names: &mut BTreeMap<u32, Vec<Option<String>>>,
    fns: &BTreeSet<u32>,
    (helper, made): (u32, Vec<Statement>),
    wanted: Vec<String>,
    (like, place): (u32, u32),
    names: &mut HashSet<String>,
) -> Expression {
    let base = base_name(&made, fns, ctx);
    let name = std::iter::once(base.clone())
        .chain((2u32..).map(|k| format!("{base}{k}")))
        .find(|n| names.insert(n.clone()))
        .unwrap_or(base);

    let info = ctx.function_closures.get(&like).cloned();
    let rep_ref = ctx.scope_ref(like);
    let here = ctx.scope_ref(helper);
    let mut used: HashSet<String> = HashSet::new();
    let args = wanted
        .into_iter()
        .map(|n| {
            (crate::util::is_valid_identifier(&n)
                && !crate::ir::placeholder::is_slot_placeholder(&n)
                && !crate::ir::placeholder::has_prefix(&n)
                && used.insert(n.clone()))
            .then_some(n)
        })
        .collect();
    param_names.insert(helper, args);
    all_ir.insert(helper, made);
    if let Some(info) = info {
        ctx.function_closures.insert(helper, info);
    }
    if let Some(&n) = ctx.scope_sizes.get(&rep_ref) {
        ctx.scope_sizes.insert(here, n);
    }
    ctx.parent_function.insert(helper, place);
    ctx.function_names.insert(helper, name.clone());
    for f in fns {
        ctx.shared_creations
            .entry(*f)
            .or_default()
            .insert(helper, BTreeSet::from([here]));
        if let Some(u) = ctx.shared_uppers.get_mut(f) {
            if let Some(up) = u.get(&rep_ref).cloned() {
                u.insert(here, up);
            }
        }
    }
    Expression::Function {
        id: FunctionId(helper),
        name: Some(name),
        is_arrow: false,
        is_async: false,
        is_generator: false,
        env: None,
    }
}

// B3b: a helper is named for the closure it makes, or for what it hands that
// closure to (`list.map(...)`, `new Promise(...)`). Babel's import wrapper is
// known by the flag it tests and the property it sets.
fn base_name(body: &[Statement], fns: &BTreeSet<u32>, ctx: &ClosureContext) -> String {
    #[derive(Default)]
    struct Uses<'a> {
        fns: Option<&'a BTreeSet<u32>>,
        // Locals and slots that hold one of the closures.
        held: BTreeSet<&'a str>,
        taken_by: Option<&'a str>,
        tests_es_module: bool,
        sets_default: bool,
    }
    fn called(e: &Expression) -> Option<&str> {
        match e {
            Expression::Member {
                object,
                property: PropertyKey::Ident(p),
                ..
            } if p == "call" || p == "apply" => called(object),
            Expression::Member {
                property: PropertyKey::Ident(p),
                ..
            } => Some(p),
            // A property's name is the source's; a variable's can be made up.
            Expression::Value(Value::Binding(Binding::Variable(v))) => {
                Some(v.name.as_str()).filter(|n| is_builtin_global(n) || !is_generic_name(n))
            }
            _ => None,
        }
    }
    impl<'a> Uses<'a> {
        fn is_closure(&self, e: &Expression) -> bool {
            match e {
                Expression::Function { id, .. } => self.fns.is_some_and(|f| f.contains(&id.0)),
                Expression::Value(Value::Binding(Binding::Variable(v))) => {
                    self.held.contains(v.name.as_str())
                }
                _ => false,
            }
        }
    }
    impl<'a> Visitor<'a> for Uses<'a> {
        fn visit_statement(&mut self, s: &'a Statement) {
            match s {
                Statement::Let { name: v, value, .. }
                | Statement::Assign {
                    target: AssignTarget::Binding(Binding::Variable(v)),
                    value,
                } if self.is_closure(value) => {
                    self.held.insert(&v.name);
                }
                Statement::Assign {
                    target: AssignTarget::Member { property: p, .. },
                    ..
                } => self.sets_default |= p == "default",
                _ => {}
            }
            self.walk_statement(s);
        }
        fn visit_expression(&mut self, e: &'a Expression) {
            match e {
                Expression::Member {
                    property: PropertyKey::Ident(p),
                    ..
                } => self.tests_es_module |= p == "__esModule",
                Expression::Call { callee, arguments } | Expression::New { callee, arguments }
                    if self.taken_by.is_none() && arguments.iter().any(|a| self.is_closure(a)) =>
                {
                    self.taken_by = called(callee).filter(|n| crate::util::is_valid_identifier(n));
                }
                _ => {}
            }
            self.walk_expression(e);
        }
    }
    let named = fns.iter().find_map(|f| ctx.function_names.get(f));
    if let Some(n) = named.filter(|n| crate::util::is_valid_identifier(n)) {
        return format!("{n}_helper");
    }
    let mut uses = Uses {
        fns: Some(fns),
        ..Uses::default()
    };
    for s in body {
        uses.visit_statement(s);
    }
    if uses.tests_es_module && uses.sets_default {
        return "interopRequireWildcard".to_string();
    }
    format!("{}_helper", uses.taken_by.unwrap_or("make"))
}

// The slots were named before the helper was made, for scopes elsewhere: one
// that has the name of another slot the helper's closures use (their own
// `closure_0 = [...arguments]`, or one further out) gets a name nothing in
// them has.
pub(super) fn name_apart(
    all_ir: &mut BTreeMap<u32, Vec<Statement>>,
    ctx: &mut ClosureContext,
    helper: u32,
) {
    struct Names<F>(F);
    impl<F: FnMut(&mut Var)> MutVisitor for Names<F> {
        fn visit_statement(&mut self, s: &mut Statement) {
            if let Statement::Let { name, .. } = s {
                (self.0)(name);
            }
            self.walk_statement(s);
        }
        fn visit_expression(&mut self, e: &mut Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                (self.0)(v);
            }
            self.walk_expression(e);
        }
        fn visit_assign_target(&mut self, t: &mut AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                (self.0)(v);
            }
            self.walk_assign_target(t);
        }
    }
    let family = family_of(all_ir, &BTreeSet::from([helper]));
    let mut mine: BTreeMap<u32, String> = BTreeMap::new();
    let mut slots: HashSet<String> = HashSet::new();
    let mut all: HashSet<String> = HashSet::new();
    let mut collect = Names(|v: &mut Var| {
        all.insert(v.name.clone());
        match v.slot {
            Some(s) if s.owner == helper => {
                mine.entry(s.slot).or_insert_with(|| v.name.clone());
            }
            Some(_) => {
                slots.insert(v.name.clone());
            }
            None => {}
        }
    });
    for f in &family {
        if let Some(body) = all_ir.get_mut(f) {
            collect.visit_statement_list(body);
        }
    }
    let mut to: BTreeMap<u32, String> = BTreeMap::new();
    for (slot, name) in mine.into_iter().filter(|(_, n)| slots.contains(n)) {
        let base = name.split('$').next().filter(|b| !b.is_empty());
        let base = base.unwrap_or(&name);
        let new = (2u32..)
            .map(|k| format!("{base}${k}"))
            .find(|n| !all.contains(n));
        if let Some(new) = new {
            all.insert(new.clone());
            to.insert(slot, new);
        }
    }
    if to.is_empty() {
        return;
    }
    let mut rename = Names(|v: &mut Var| {
        if let Some(n) = v.slot.filter(|s| s.owner == helper) {
            if let Some(n) = to.get(&n.slot) {
                v.name = n.clone();
            }
        }
    });
    for f in &family {
        if let Some(body) = all_ir.get_mut(f) {
            rename.visit_statement_list(body);
        }
    }
    if let Some(info) = ctx.function_closures.get_mut(&helper) {
        info.names.extend(to);
    }
}

// Takes the function out of the program again.
pub(super) fn forget(
    all_ir: &mut BTreeMap<u32, Vec<Statement>>,
    ctx: &mut ClosureContext,
    param_names: &mut BTreeMap<u32, Vec<Option<String>>>,
    fns: &BTreeSet<u32>,
    helper: u32,
) {
    let here = ctx.scope_ref(helper);
    all_ir.remove(&helper);
    param_names.remove(&helper);
    ctx.function_closures.remove(&helper);
    ctx.scope_sizes.remove(&here);
    ctx.parent_function.remove(&helper);
    ctx.function_names.remove(&helper);
    for f in fns {
        if let Some(c) = ctx.shared_creations.get_mut(f) {
            c.remove(&helper);
        }
        if let Some(u) = ctx.shared_uppers.get_mut(f) {
            u.remove(&here);
        }
    }
}
