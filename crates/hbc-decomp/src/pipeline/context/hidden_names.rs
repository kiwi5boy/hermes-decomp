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

use super::PipelineContext;
use crate::analysis::closure::bindings::{self, Bodies};
use crate::ir::{
    AssignTarget, Binding, Expression, Identity, LocalRef, MutVisitor, PropertyKey, Statement,
    Value, Var, Visitor,
};
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet, HashSet};

impl PipelineContext {
    // Renames in `prepared`; returns the bodies changed. `texts`: each body rendered,
    // for the name a function carries. `parents`: function -> those that create it.
    pub(super) fn name_hiding_locals(
        &self,
        prepared: &mut Bodies,
        texts: &BTreeMap<u32, String>,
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
            log::trace!(target: "hidden", "F{} `{}` hides an outer variable: {outcome}; {:?}", h.body, h.name, h.ids);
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
            return Err("the outer variable has no declaration");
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

        let mut below: BTreeSet<u32> = BTreeSet::from([h.body]);
        let mut open = vec![h.body];
        while let Some(f) = open.pop() {
            let mut refs = Vec::new();
            if let Some((_, s)) = prepared.get(&f) {
                super::rendering::collect_function_refs(s, &mut refs);
            }
            open.extend(refs.into_iter().filter(|r| below.insert(*r)));
        }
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
                    Some(i) if its_own.contains(i) || outer.contains(i) => {}
                    Some(i) if ours(i) => hit = true,
                    _ => return Err("a reference that may be either"),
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
        // `closure_0$2`, `items2`, and after `self3`, `self4`.
        let digits = name.len() - name.trim_end_matches(|c: char| c.is_ascii_digit()).len();
        let (stem, from) = match crate::ir::placeholder::parse(name) {
            Some(_) if !name.contains('$') => (format!("{name}$"), 2),
            _ => {
                let (stem, last) = name.split_at(name.len() - digits);
                (
                    stem.to_string(),
                    last.parse::<u32>().map_or(2, |n| n.saturating_add(1)),
                )
            }
        };
        let fresh = (from..)
            .map(|k| format!("{stem}{k}"))
            .find(|n| !names.contains(n))
            .ok_or("no name")?;
        for f in &change {
            if let Some((_, stmts)) = prepared.get_mut(f) {
                let mut r = Rename {
                    name,
                    fresh: &fresh,
                    ours: &ours,
                };
                stmts.iter_mut().for_each(|s| r.visit_statement(s));
            }
        }
        Ok(change)
    }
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
