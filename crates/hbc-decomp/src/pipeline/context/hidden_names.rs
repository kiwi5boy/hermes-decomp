// A local that hides the outer variable of its name (IDENTITY_PLAN.md A4b).
//
// Slot names are decided on the scopes the bytecode has. A function printed under
// another creator than the one its scopes lead to (redux-thunk's middleware, made by
// `createThunkMiddleware` and by a copy of it inlined in the module) is not seen to
// stand inside the variable it reads, and a `closure_0` of its own then hid that one:
// the extra argument printed as the action.
//
// With every body in the place it prints in, the wrong-variable check says which
// references find such a local. The local takes a name of its own, in its function
// and all it creates, and the outer variable is in sight again. Only where that is
// all it takes: the outer variable is declared, and every reference under the name
// is one of the two.
//
// Two variables of one function can share a declaration the same way (Expensify's
// loop variable and the variable it is copied to). Each but the first takes a name,
// and a `let` of its own at the top of the function if it has none in sight.

use super::PipelineContext;
use crate::analysis::closure::bindings::{self, Bodies};
use crate::ir::{
    AssignTarget, Binding, Constant, Expression, Identity, LocalRef, MutVisitor, PropertyKey,
    SlotRef, Statement, Value, Var, VarKind, Visitor,
};
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet, HashSet};

impl PipelineContext {
    // Renames in `prepared`; returns the bodies changed. `texts`: each body rendered,
    // for the name a function carries. `parents`: function -> those that create it.
    pub(super) fn name_hiding_locals(
        &self,
        prepared: &mut Bodies,
        texts: &BTreeMap<u32, crate::transforms::FunctionText>,
        parents: &BTreeMap<u32, Vec<u32>>,
    ) -> BTreeSet<u32> {
        let Some(ctx) = self.closure_ctx.as_ref() else {
            return BTreeSet::new();
        };
        let found: BTreeSet<bindings::Hidden> = {
            let program = bindings::Program {
                ctx,
                bodies: prepared,
                texts,
                unnamed: &self.unnamed_functions,
                origin: &self.variant_origin,
                stores: bindings::Stores::default(),
                module_slots: Default::default(),
                rendered: false,
            };
            let outermost: Vec<u32> = prepared
                .keys()
                .copied()
                .filter(|f| {
                    let mut by = parents.get(f).into_iter().flatten();
                    !by.any(|p| p != f && prepared.contains_key(p))
                })
                .collect();
            outermost
                .par_iter()
                .flat_map_iter(|&f| bindings::hidden_below(&program, f))
                .collect()
        };
        let mut changed = BTreeSet::new();
        let mut census: BTreeMap<&str, usize> = BTreeMap::new();
        for h in found {
            let outcome = match self.name_hiding_local(prepared, parents, &h) {
                Ok(bodies) => {
                    changed.extend(bodies);
                    "named"
                }
                Err(why) => why,
            };
            log::trace!(target: "hidden", "F{} `{}` hides an outer variable: {outcome}; {:?} {}", h.body, h.name, h.ids, h.apart.len());
            *census.entry(outcome).or_default() += 1;
        }
        log::debug!(target: "hidden", "at W17 locals hiding an outer variable: {census:?}");
        changed
    }

    fn name_hiding_local(
        &self,
        prepared: &mut Bodies,
        parents: &BTreeMap<u32, Vec<u32>>,
        h: &bindings::Hidden,
    ) -> Result<Vec<u32>, &'static str> {
        let ctx = self.closure_ctx.as_ref().ok_or("no context")?;
        let name = h.name.as_str();
        let mut above: BTreeSet<u32> = BTreeSet::new();
        let mut open = vec![h.body];
        while let Some(f) = open.pop() {
            for &p in parents.get(&f).into_iter().flatten() {
                if p != h.body && above.insert(p) {
                    open.push(p);
                }
            }
        }
        let origin = |f: u32| self.variant_origin.get(&f).copied().unwrap_or(f);
        let outer: BTreeSet<Identity> = (h.ids.iter())
            .filter(|i| {
                above.iter().any(|a| {
                    prepared
                        .get(a)
                        .is_some_and(|(p, s)| declared(origin(*a), p, s, name).contains(i))
                }) || matches!(i, Identity::Slot(s) if {
                    let owner = ctx.scope_function(s.owner);
                    let named = self.slot_names.get(s).is_some_and(|n| n.all.contains(name));
                    // The factories are not among the bodies. And a `let name;` a pass
                    // put there for what is created below says no variable.
                    let bare = |a: &u32| origin(*a) == owner && prepared.get(a).is_some_and(|(_, s)| bare_let(s, name));
                    named && (self.registry.function_to_module.contains_key(&owner) || above.iter().any(bare))
                })
            })
            .copied()
            .collect();
        if outer.is_empty() {
            return Ok(self.name_sharing_locals(prepared, parents, h)?.0);
        }
        let (params, stmts) = prepared.get(&h.body).ok_or("no body")?;
        let own = declared(origin(h.body), params, stmts, name);
        if own.is_empty() || own.iter().any(|i| outer.contains(i)) {
            return Err("the local is not told from the outer one");
        }
        if self
            .copy_unset
            .get(&h.body)
            .is_some_and(|n| n.contains_key(name))
        {
            return Err("declared for a copy");
        }
        let ours = |i: &Identity| own.contains(i) || h.ids.contains(i) && !outer.contains(i);

        let (change, names) = self.uses_below(prepared, parents, h, &outer, &ours)?;
        let fresh = fresh_name(name, &names).ok_or("no name")?;
        rename(prepared, &change, name, &fresh, &ours);
        Ok(change)
    }

    // The same for two slots of a module factory under one name (date-fns' setters,
    // each with Babel's `_createSuper` inlined). A factory prints from `all_ir`, so
    // the slots take their names there. Returns the bodies of `prepared` changed.
    pub(super) fn split_module_slots(
        &mut self,
        file: &crate::BytecodeFile,
        prepared: &mut Bodies,
        texts: &BTreeMap<u32, crate::transforms::FunctionText>,
        parents: &BTreeMap<u32, Vec<u32>>,
    ) -> BTreeSet<u32> {
        let mut changed = BTreeSet::new();
        let Some(ctx) = self.closure_ctx.as_ref() else {
            return changed;
        };
        let mut seen: HashSet<(u32, &str)> = HashSet::new();
        let mut twice: BTreeSet<u32> = BTreeSet::new();
        for (slot, names) in &self.slot_names {
            let owner = ctx.scope_function(slot.owner);
            if self.registry.function_to_module.contains_key(&owner)
                && names.in_owner.iter().any(|n| !seen.insert((owner, n)))
            {
                twice.insert(owner);
            }
        }
        if twice.is_empty() {
            return changed;
        }
        let mut parents = parents.clone();
        for &f in &twice {
            let Some(body) = self.prepare_factory_body(file, f) else {
                continue;
            };
            let mut refs = Vec::new();
            super::rendering::collect_function_refs(&body.1, &mut refs);
            refs.sort_unstable();
            refs.dedup();
            for child in refs {
                parents.entry(child).or_default().push(f);
            }
            prepared.insert(f, body);
        }
        let found: Vec<bindings::Hidden> = {
            let program = bindings::Program {
                ctx,
                bodies: prepared,
                texts,
                unnamed: &self.unnamed_functions,
                origin: &self.variant_origin,
                stores: bindings::Stores::default(),
                module_slots: Default::default(),
                rendered: false,
            };
            let of = |&f: &u32| bindings::hidden_below(&program, f);
            let found = twice.par_iter().flat_map_iter(of);
            found.filter(|h| twice.contains(&h.body)).collect()
        };
        let mut renames: BTreeMap<SlotRef, String> = BTreeMap::new();
        for h in found {
            let outcome = match self.name_sharing_locals(prepared, &parents, &h) {
                Ok((bodies, named)) => {
                    for (slot, fresh) in named {
                        for map in [
                            &mut self.captured_by_descendants,
                            &mut self.outer_read_below,
                        ] {
                            if let Some(n) = map.get_mut(&h.body).filter(|n| n.contains(&h.name)) {
                                n.insert(fresh.clone());
                            }
                        }
                        if let Some(n) = self.slot_names.get_mut(&slot) {
                            n.all = [fresh.clone()].into();
                            n.in_owner = [fresh.clone()].into();
                        }
                        renames.insert(slot, fresh);
                    }
                    changed.extend(bodies);
                    "named"
                }
                Err(why) => why,
            };
            log::trace!(target: "hidden", "module F{} `{}` is several slots: {outcome}; {:?}", h.body, h.name, h.ids);
        }
        for f in &twice {
            prepared.remove(f);
        }
        let mut r = super::shared_bodies::RenameStamped { renames: &renames };
        for f in &changed {
            if let Some(stmts) = self.all_ir.get_mut(f) {
                stmts.iter_mut().for_each(|s| r.visit_statement(s));
            }
        }
        changed.retain(|f| !twice.contains(f));
        changed
    }

    // The variables of `h.apart`, each under a name of its own: the bodies changed,
    // and the slots' new names.
    fn name_sharing_locals(
        &self,
        prepared: &mut Bodies,
        parents: &BTreeMap<u32, Vec<u32>>,
        h: &bindings::Hidden,
    ) -> Result<(Vec<u32>, BTreeMap<SlotRef, String>), &'static str> {
        let ctx = self.closure_ctx.as_ref().ok_or("no context")?;
        let name = h.name.as_str();
        let origin = |f: u32| self.variant_origin.get(&f).copied().unwrap_or(f);
        let body = origin(h.body);
        let elsewhere =
            |i: &Identity| matches!(i, Identity::Slot(s) if ctx.scope_function(s.owner) != body);
        if h.ids.iter().any(elsewhere) {
            return Err("the outer variable has no declaration");
        }
        if h.apart.len() < 2 {
            return Err("one stands on the other's value");
        }
        if self
            .copy_unset
            .get(&h.body)
            .is_some_and(|n| n.contains_key(name))
        {
            return Err("declared for a copy");
        }
        let all = |i: &Identity| h.ids.contains(i);
        let (_, mut names) = self.uses_below(prepared, parents, h, &BTreeSet::new(), &all)?;
        let factory = self.registry.function_to_module.contains_key(&body);
        if factory && !h.ids.iter().all(|i| matches!(i, Identity::Slot(_))) {
            return Err("a module's local, which its code does not stamp");
        }
        let mut named = BTreeMap::new();
        let mut changed = BTreeSet::new();
        for of in &h.apart[1..] {
            let ours = |i: &Identity| of.contains(i);
            let rest = h.ids.iter().filter(|i| !of.contains(i)).copied().collect();
            let (change, _) = self.uses_below(prepared, parents, h, &rest, &ours)?;
            let fresh = fresh_name(name, &names).ok_or("no name")?;
            rename(prepared, &change, name, &fresh, &ours);
            if let Some((_, stmts)) = prepared.get_mut(&h.body) {
                declare_apart(stmts, &fresh, of);
            }
            named.extend(of.iter().filter_map(|i| match i {
                Identity::Slot(s) => Some((*s, fresh.clone())),
                _ => None,
            }));
            names.insert(fresh);
            changed.extend(change);
            changed.insert(h.body);
        }
        Ok((changed.into_iter().collect(), named))
    }

    // The bodies, from `h.body` down, with a reference to one of `ours` under the
    // name, and every name in them; `others` are the variables that keep it.
    fn uses_below(
        &self,
        prepared: &Bodies,
        parents: &BTreeMap<u32, Vec<u32>>,
        h: &bindings::Hidden,
        others: &BTreeSet<Identity>,
        ours: &dyn Fn(&Identity) -> bool,
    ) -> Result<(Vec<u32>, HashSet<String>), &'static str> {
        let origin = |f: u32| self.variant_origin.get(&f).copied().unwrap_or(f);
        let name = h.name.as_str();
        // Those another block of the function declares.
        let (params, stmts) = prepared.get(&h.body).ok_or("no body")?;
        let mut blocks = declared(origin(h.body), params, stmts, name);
        blocks.retain(|i| !ours(i) && !h.ids.contains(i));
        let mut below: BTreeSet<u32> = BTreeSet::from([h.body]);
        let mut open = vec![h.body];
        while let Some(f) = open.pop() {
            let mut refs = Vec::new();
            if let Some((_, s)) = prepared.get(&f) {
                super::rendering::collect_function_refs(s, &mut refs);
            }
            open.extend(refs.into_iter().filter(|r| below.insert(*r)));
        }
        // A variable of a function in between, which declares it.
        let between = |s: &SlotRef| {
            let owner = self.closure_ctx.as_ref().map(|c| c.scope_function(s.owner));
            below.iter().any(|f| {
                *f != h.body
                    && Some(origin(*f)) == owner
                    && prepared.get(f).is_some_and(|(p, b)| {
                        bare_let(b, name)
                            || declared(origin(*f), p, b, name).contains(&Identity::Slot(*s))
                    })
            })
        };
        let mut names: HashSet<String> = HashSet::new();
        let mut change = Vec::new();
        for &f in &below {
            let Some((params, stmts)) = prepared.get(&f) else {
                continue;
            };
            let mut seen = Names::of(name, stmts, prepared);
            names.extend(params.iter().map(|p| param_name(p).to_string()));
            names.extend(std::mem::take(&mut seen.all));
            let its_own = match f == h.body {
                true => BTreeSet::new(),
                false => declared(origin(f), params, stmts, name),
            };
            let as_param = params.iter().any(|p| param_name(p) == name);
            if seen.opaque || f == h.body && as_param {
                return Err("the name is also text");
            }
            let mut hit = false;
            for i in &seen.ids {
                match i {
                    Some(i) if its_own.contains(i) || others.contains(i) || blocks.contains(i) => {}
                    Some(i) if ours(i) => hit = true,
                    Some(Identity::Slot(s)) if between(s) => {}
                    _ => {
                        log::trace!(target: "hidden", "F{f} means {i:?} by `{name}`");
                        return Err("a reference that may be either");
                    }
                }
            }
            if !hit {
                continue;
            }
            if f != h.body {
                if !its_own.is_empty() || as_param {
                    return Err("hidden again further in");
                }
                let mut by = parents.get(&f).into_iter().flatten();
                if by.any(|p| !below.contains(p)) {
                    return Err("printed elsewhere too");
                }
            }
            change.push(f);
        }
        Ok((change, names))
    }
}

// `closure_0$2`, `items2`, and after `self3`, `self4`.
fn fresh_name(name: &str, names: &HashSet<String>) -> Option<String> {
    let digits = name.len() - name.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    let (stem, from) = match crate::ir::placeholder::parse(name) {
        Some(_) if !name.contains('$') => (format!("{name}$"), 2),
        _ => {
            let (stem, last) = name.split_at(name.len() - digits);
            let next = last.parse::<u32>().map_or(2, |n| n.saturating_add(1));
            (stem.to_string(), next)
        }
    };
    (from..)
        .map(|k| format!("{stem}{k}"))
        .find(|n| !names.contains(n))
}

fn rename(
    prepared: &mut Bodies,
    bodies: &[u32],
    name: &str,
    fresh: &str,
    ours: &dyn Fn(&Identity) -> bool,
) {
    for f in bodies {
        if let Some((_, stmts)) = prepared.get_mut(f) {
            let mut r = Rename { name, fresh, ours };
            stmts.iter_mut().for_each(|s| r.visit_statement(s));
        }
    }
}

// Declares `name` for one of `ids`: the `let` it has if every use is in that one's
// sight, else one at the top, and those it has become stores.
fn declare_apart(stmts: &mut Vec<Statement>, name: &str, ids: &[Identity]) {
    // The uses outside a `let` of the name, and what comes before it in its block.
    fn loose(stmts: &[Statement], name: &str) -> bool {
        struct L<'n>(&'n str, bool);
        impl<'a> Visitor<'a> for L<'_> {
            fn visit_statement(&mut self, s: &'a Statement) {
                self.walk_statement(s);
            }
            fn visit_expression(&mut self, e: &'a Expression) {
                if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                    self.1 |= v.name == self.0;
                }
                self.walk_expression(e);
            }
            fn visit_assign_target(&mut self, t: &'a AssignTarget) {
                if let AssignTarget::Binding(Binding::Variable(v)) = t {
                    self.1 |= v.name == self.0;
                }
                self.walk_assign_target(t);
            }
        }
        let at = (stmts.iter())
            .position(|s| matches!(s, Statement::Let { name: n, .. } if n.name == name));
        let mut l = L(name, false);
        for s in &stmts[..at.unwrap_or(stmts.len())] {
            l.visit_statement(s);
        }
        l.1
    }
    struct Lets<'n>(&'n str, usize, usize);
    impl MutVisitor for Lets<'_> {
        fn visit_statement(&mut self, s: &mut Statement) {
            if let Statement::Let { name, .. } = s {
                self.1 += usize::from(name.name == self.0);
            }
            if let Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(v)),
                ..
            } = s
            {
                self.2 += usize::from(v.name == self.0);
            }
            self.walk_statement(s);
        }
    }
    struct ToStores<'n>(&'n str);
    impl MutVisitor for ToStores<'_> {
        fn visit_statement(&mut self, s: &mut Statement) {
            if let Statement::Let { name, value, .. } = s {
                if name.name == self.0 {
                    *s = Statement::Assign {
                        target: AssignTarget::Binding(Binding::Variable(name.clone())),
                        value: value.clone(),
                    };
                }
            }
            self.walk_statement(s);
        }
    }
    // A single `const` in this list, stored once and used after it, stays.
    let mut lets = Lets(name, 0, 0);
    stmts.iter_mut().for_each(|s| lets.visit_statement(s));
    let here = (stmts.iter())
        .filter(|s| matches!(s, Statement::Let { name: n, .. } if n.name == name))
        .count();
    if lets.1 == 1 && here == 1 && lets.2 == 0 && !loose(stmts, name) {
        return;
    }
    stmts
        .iter_mut()
        .for_each(|s| ToStores(name).visit_statement(s));
    let mut var = Var::new(name);
    match ids.first() {
        Some(Identity::Slot(s)) => var.slot = Some(*s),
        Some(Identity::Local(l)) => var.local = Some(*l),
        None => {}
    }
    stmts.insert(
        0,
        Statement::Let {
            name: var,
            value: Expression::Value(Value::Constant(Constant::Undefined)),
            kind: VarKind::Let,
        },
    );
}

// A `let` of `name` that says no variable, or one a pass made.
fn bare_let(stmts: &[Statement], name: &str) -> bool {
    let bare = |v: &Var| match v.identity() {
        Some(Identity::Local(l)) => l.is_made(),
        Some(_) => false,
        None => true,
    };
    stmts
        .iter()
        .any(|s| matches!(s, Statement::Let { name: n, .. } if n.name == name && bare(n)))
}

fn param_name(p: &str) -> &str {
    let p = p.trim_start_matches("...");
    p.split([' ', '=']).next().unwrap_or(p)
}

// The variables a function's parameters and `let`s of `name` declare.
fn declared(f: u32, params: &[String], stmts: &[Statement], name: &str) -> BTreeSet<Identity> {
    struct D<'n>(&'n str, BTreeSet<Identity>);
    impl<'a> Visitor<'a> for D<'_> {
        fn visit_statement(&mut self, s: &'a Statement) {
            if let Statement::Let { name, .. } | Statement::Class { name, .. } = s {
                if name.name == self.0 {
                    self.1.extend(name.identity());
                }
            }
            self.walk_statement(s);
        }
        fn visit_expression(&mut self, _: &'a Expression) {}
    }
    let mut d = D(name, BTreeSet::new());
    for (i, p) in params.iter().enumerate() {
        if param_name(p) == name {
            d.1.insert(Identity::Local(LocalRef::param(f, i as u32)));
        }
    }
    stmts.iter().for_each(|s| d.visit_statement(s));
    d.1
}

// Every name a body has, and the variables of one of them.
struct Names<'n> {
    name: &'n str,
    all: HashSet<String>,
    ids: BTreeSet<Option<Identity>>,
    // The name is somewhere no identity goes: a loop's head, a key kept as text,
    // a method's own body.
    opaque: bool,
    // A method among these is read there, not in the copy its class keeps.
    bodies: &'n Bodies,
}

impl<'n> Names<'n> {
    fn of(name: &'n str, stmts: &[Statement], bodies: &'n Bodies) -> Self {
        let mut n = Names {
            name,
            all: HashSet::new(),
            ids: BTreeSet::new(),
            opaque: false,
            bodies,
        };
        stmts.iter().for_each(|s| n.visit_statement(s));
        n
    }

    fn var(&mut self, v: &Var) {
        if v.name == self.name {
            self.ids.insert(v.identity());
        }
        if !self.all.contains(&v.name) {
            self.all.insert(v.name.clone());
        }
    }
}

impl<'a> Visitor<'a> for Names<'_> {
    fn visit_statement(&mut self, s: &'a Statement) {
        match s {
            Statement::Let { name, value, .. } => {
                self.var(name);
                return self.visit_expression(value);
            }
            Statement::Class { name, methods, .. } => {
                self.opaque |= name.name == self.name;
                let copies = methods.iter().filter(|m| {
                    !matches!(&m.value, Expression::Function { id, .. } if self.bodies.contains_key(&id.0))
                });
                for m in copies.filter_map(|m| m.body.as_ref()) {
                    let inner = Names::of(self.name, m, self.bodies);
                    self.opaque |= inner.opaque || !inner.ids.is_empty();
                    self.all.extend(inner.all);
                }
            }
            _ => {}
        }
        self.walk_statement(s);
    }
    fn visit_binding_def(&mut self, name: &'a str) {
        self.opaque |= name == self.name;
        self.all.insert(name.to_string());
    }
    fn visit_expression(&mut self, e: &'a Expression) {
        match e {
            Expression::Value(Value::Binding(Binding::Variable(v))) => self.var(v),
            Expression::Object { properties } => {
                for p in properties {
                    if let PropertyKey::Ident(k) | PropertyKey::String(k) = &p.key {
                        self.opaque |= k.starts_with('[') && k.contains(self.name);
                    }
                }
            }
            Expression::Member {
                object,
                property: PropertyKey::Ident(p) | PropertyKey::String(p),
                ..
            } if bindings::is_global_object(object) => {
                // `globalThis.fetch` prints as `fetch`.
                self.all.insert(p.clone());
            }
            _ => {}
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

struct Rename<'n> {
    name: &'n str,
    fresh: &'n str,
    ours: &'n dyn Fn(&Identity) -> bool,
}

impl Rename<'_> {
    fn var(&self, v: &mut Var) {
        if v.name == self.name && v.identity().is_some_and(|i| (self.ours)(&i)) {
            v.name = self.fresh.to_string();
        }
    }
}

impl MutVisitor for Rename<'_> {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn var(n: &str, reg: u32) -> Var {
        Var::with_local(n.to_string(), LocalRef { function: 1, reg })
    }

    fn set(v: &Var) -> Statement {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(v.clone())),
            value: Expression::Value(Value::This),
        }
    }

    fn declare(v: &Var) -> Statement {
        Statement::Let {
            name: v.clone(),
            value: Expression::Value(Value::This),
            kind: VarKind::Const,
        }
    }

    fn read(v: &Var) -> Statement {
        Statement::Expr(Expression::Value(Value::Binding(Binding::Variable(
            v.clone(),
        ))))
    }

    fn within(body: Vec<Statement>) -> Statement {
        Statement::Block(body)
    }

    #[test]
    fn a_let_in_sight_of_every_use_stays() {
        let v = var("x2", 2);
        let mut body = vec![declare(&v), read(&v)];
        let before = body.clone();
        declare_apart(&mut body, "x2", &[v.identity().unwrap()]);
        assert_eq!(body, before);
    }

    #[test]
    fn a_variable_with_no_let_in_sight_gets_one_at_the_top() {
        let v = var("x2", 2);
        let empty = Statement::Let {
            name: v.clone(),
            value: Expression::Value(Value::Constant(Constant::Undefined)),
            kind: VarKind::Let,
        };
        let ids = [v.identity().unwrap()];
        let mut body = vec![set(&v), read(&v)];
        declare_apart(&mut body, "x2", &ids);
        assert_eq!(body, [empty.clone(), set(&v), read(&v)]);
        // Its `let` is in a block and a use is not.
        let mut body = vec![within(vec![declare(&v)]), read(&v)];
        declare_apart(&mut body, "x2", &ids);
        assert_eq!(body, [empty, within(vec![set(&v)]), read(&v)]);
    }

    #[test]
    fn fresh_names_follow_the_name() {
        let used = |n: &[&str]| n.iter().map(|s| s.to_string()).collect();
        assert_eq!(fresh_name("items", &used(&["items"])).unwrap(), "items2");
        assert_eq!(fresh_name("self3", &used(&["self4"])).unwrap(), "self5");
        assert_eq!(fresh_name("closure_0", &used(&[])).unwrap(), "closure_0$2");
        assert_eq!(
            fresh_name("closure_0$2", &used(&[])).unwrap(),
            "closure_0$3"
        );
    }
}
