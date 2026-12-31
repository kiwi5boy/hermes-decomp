// `new C(...)` that hermesc inlined, written as the call again.
//
// hermesc inlines a constructor at a `new` whose callee it knows. What lands in
// the caller is the constructor's own lowering (`ctor_this`) on a fresh object:
//
//   if (typeof C !== "function") throw new TypeError("Trying to call a non-function");
//   o = Object.create(C.prototype);           // a derived class:
//                                             // o = Reflect.construct(Object.getPrototypeOf(C), [superArgs], C)
//   if (#K in o) { throw new TypeError("Cannot initialize private field twice."); }
//   else { o.#K = undefined; o.#f = undefined; ...body with this = o...; ...the caller's code }
//
// Outside C's class body every `o.#f` is a SyntaxError: a private name is only
// visible inside the class that declares it, and no spelling of the inlined
// body is valid there (`DOMRectReadOnly.fromRect`, a `clone` helper beside
// `DOMException`, TanStack's `export const focusManager = new FocusManager()`).
// Inside another class that declares a name of the same spelling it parses and
// reads that class's field instead. The source was `new C(args)`.
//
// The arguments are found by matching the inlined statements against C's own
// constructor, as whole-program rendering has it: `this` is `o`, a parameter
// is whichever plain value stands in its place (the same one at each use), a
// local of the constructor is a local of the caller one to one, anything else
// is itself. A copy into an unused local (`const flag = true`) is skipped on
// either side. The class is the one whose private names include `#K` and whose
// constructor matches; with none or more than one, the site is left alone.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::Value as Json;

use crate::ir::{
    AssignTarget, Binding, Constant, Expression, MethodKind, PropertyKey, Statement, Value, Visitor,
};

const DOUBLE_INIT: &str = "Cannot initialize private field twice.";
pub(super) const NOT_A_FUNCTION: &str = "Trying to call a non-function";

pub(super) struct Ctor {
    function: u32,
    pub(super) derived: bool,
    // Parameter names as the whole-program rendering prints them.
    params: Vec<Option<String>>,
    pub(super) body: Vec<Statement>,
    // Every private name the class's methods use, and its brand (`#Name`).
    pub(super) names: HashSet<String>,
    // The function that declares the class, its name there, and the
    // environment slots that hold it.
    pub(super) home: u32,
    pub(super) class: String,
    pub(super) slots: HashSet<crate::ir::SlotRef>,
}

pub fn restore_inlined_constructors(
    all_ir: &mut BTreeMap<u32, Vec<Statement>>,
    param_names: &BTreeMap<u32, Vec<Option<String>>>,
) {
    let ctors = collect_ctors(all_ir, param_names);
    log::debug!(target: "inlined_new", "{} constructors", ctors.len());
    if ctors.is_empty() {
        return;
    }
    use rayon::prelude::*;
    all_ir.par_iter_mut().for_each(|(f, body)| {
        rewrite_list(body, &ctors);
        super::inlined_derived::restore(*f, body, &ctors);
    });
}

fn collect_ctors(
    all_ir: &BTreeMap<u32, Vec<Statement>>,
    param_names: &BTreeMap<u32, Vec<Option<String>>>,
) -> Vec<Ctor> {
    let mut out = Vec::new();
    for (home, home_body) in all_ir {
        each_statement(home_body, &mut |s| {
            let Statement::Class {
                name,
                super_class,
                methods,
                ..
            } = s
            else {
                return;
            };
            let Some(fid) = methods.iter().find_map(|m| match (&m.kind, &m.value) {
                (MethodKind::Constructor, Expression::Function { id, .. }) => Some(id.0),
                _ => None,
            }) else {
                return;
            };
            let Some(body) = all_ir.get(&fid) else {
                return;
            };
            let mut names = HashSet::from([format!("#{name}")]);
            for m in methods {
                if m.key.starts_with('#') {
                    names.insert(m.key.clone());
                }
                if let Expression::Function { id, .. } = &m.value {
                    if let Some(b) = all_ir.get(&id.0) {
                        private_names(b, &mut names);
                    }
                }
            }
            out.push(Ctor {
                function: fid,
                derived: super_class.is_some(),
                params: param_names.get(&fid).cloned().unwrap_or_default(),
                body: body.clone(),
                names,
                home: *home,
                class: name.name.clone(),
                slots: slots_of(name, home_body),
            });
        });
    }
    out
}

// The slots `name` is in: its own, and those its function copies it to.
fn slots_of(name: &crate::ir::Var, home: &[Statement]) -> HashSet<crate::ir::SlotRef> {
    let mut slots: HashSet<_> = name.slot.into_iter().collect();
    each_statement(home, &mut |s| {
        if let Some((Binding::Variable(to), Expression::Value(Value::Binding(from)))) =
            definition(s)
        {
            if matches!(from, Binding::Variable(v) if v.name == name.name) {
                slots.extend(to.slot);
            }
        }
    });
    slots
}

// Every statement, nested lists included (not into class bodies or closures,
// which are bodies of their own).
pub(super) fn each_statement(stmts: &[Statement], f: &mut impl FnMut(&Statement)) {
    for s in stmts {
        f(s);
        for list in nested(s) {
            each_statement(list, f);
        }
    }
}

pub(super) fn nested(s: &Statement) -> Vec<&Vec<Statement>> {
    match s {
        Statement::If {
            then_body,
            else_body,
            ..
        } => vec![then_body, else_body],
        Statement::While { body, .. }
        | Statement::DoWhile { body, .. }
        | Statement::For { body, .. }
        | Statement::ForOf { body, .. }
        | Statement::ForIn { body, .. }
        | Statement::Block(body) => vec![body],
        Statement::Switch { cases, default, .. } => {
            let mut v: Vec<&Vec<Statement>> = cases.iter().map(|(_, b)| b).collect();
            v.extend(default.iter());
            v
        }
        Statement::TryCatch {
            try_body,
            catch_body,
            finally_body,
            ..
        } => vec![try_body, catch_body, finally_body],
        _ => vec![],
    }
}

pub(super) fn nested_mut(s: &mut Statement) -> Vec<&mut Vec<Statement>> {
    match s {
        Statement::If {
            then_body,
            else_body,
            ..
        } => vec![then_body, else_body],
        Statement::While { body, .. }
        | Statement::DoWhile { body, .. }
        | Statement::For { body, .. }
        | Statement::ForOf { body, .. }
        | Statement::ForIn { body, .. }
        | Statement::Block(body) => vec![body],
        Statement::Switch { cases, default, .. } => {
            let mut v: Vec<&mut Vec<Statement>> = cases.iter_mut().map(|(_, b)| b).collect();
            v.extend(default.iter_mut());
            v
        }
        Statement::TryCatch {
            try_body,
            catch_body,
            finally_body,
            ..
        } => vec![try_body, catch_body, finally_body],
        _ => vec![],
    }
}

fn private_names(stmts: &[Statement], out: &mut HashSet<String>) {
    struct C<'o>(&'o mut HashSet<String>);
    impl<'a> Visitor<'a> for C<'_> {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                if v.starts_with('#') {
                    self.0.insert(v.to_string());
                }
            }
            if let Expression::Member {
                property: PropertyKey::Ident(p),
                ..
            } = e
            {
                if p.starts_with('#') {
                    self.0.insert(p.clone());
                }
            }
            self.walk_expression(e);
        }
    }
    let mut c = C(out);
    for s in stmts {
        c.visit_statement(s);
    }
}

// The bindings read anywhere in `stmts`, as `key`s.
pub(super) fn reads(stmts: &[Statement]) -> HashSet<String> {
    struct R(HashSet<String>);
    impl<'a> Visitor<'a> for R {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(b)) = e {
                self.0.insert(key(b));
            }
            self.walk_expression(e);
        }
    }
    let mut r = R(HashSet::new());
    for s in stmts {
        r.visit_statement(s);
    }
    r.0
}

pub(super) fn key(b: &Binding) -> String {
    match b {
        Binding::Register(r) => format!("R{r}"),
        Binding::Variable(v) => format!("V{}", v.as_str()),
        Binding::ClosureVar { level, slot, .. } => format!("C{level}_{slot}"),
    }
}

fn is_global(e: &Expression, name: &str) -> bool {
    match e {
        Expression::Value(Value::Binding(Binding::Variable(v))) => v.as_str() == name,
        Expression::Member {
            object,
            property: PropertyKey::Ident(p),
            ..
        } => p == name && matches!(object.as_ref(), Expression::Value(Value::Global)),
        _ => false,
    }
}

pub(super) fn method_call<'e>(
    e: &'e Expression,
    object: &str,
    method: &str,
) -> Option<&'e [Expression]> {
    let Expression::Call { callee, arguments } = e else {
        return None;
    };
    let Expression::Member {
        object: o,
        property: PropertyKey::Ident(m),
        ..
    } = callee.as_ref()
    else {
        return None;
    };
    (m == method && is_global(o, object)).then_some(arguments.as_slice())
}

// `throw new TypeError(message)`, or the error made into a local first and
// thrown from it (inlined later).
pub(super) fn throws_type_error(stmts: &[Statement], message: &str) -> bool {
    let is_error = |e: &Expression| {
        matches!(e, Expression::New { callee, arguments }
            if is_global(callee, "TypeError")
                && matches!(arguments.as_slice(),
                    [Expression::Value(Value::Constant(Constant::String(m)))] if m == message))
    };
    // Copies the cleanup drops later (`str = "Cannot initialize…"`) go first.
    let copies = stmts
        .iter()
        .take_while(|s| matches!(definition(s), Some((_, Expression::Value(_)))))
        .count();
    match &stmts[copies.min(stmts.len().saturating_sub(1))..] {
        [Statement::Throw(e)] => is_error(e),
        [made, Statement::Throw(Expression::Value(Value::Binding(t)))] => {
            matches!(definition(made), Some((b, e)) if b == *t && is_error(e))
        }
        _ => false,
    }
}

// `o = <value>` as a statement: the binding and the value.
pub(super) fn definition(s: &Statement) -> Option<(Binding, &Expression)> {
    match s {
        Statement::Let { name, value, .. } => Some((Binding::Variable(name.clone()), value)),
        Statement::Assign {
            target: AssignTarget::Binding(b),
            value,
        } => Some((b.clone(), value)),
        _ => None,
    }
}

pub(super) fn definition_value_mut(s: &mut Statement) -> Option<&mut Expression> {
    match s {
        Statement::Let { value, .. }
        | Statement::Assign {
            target: AssignTarget::Binding(_),
            value,
        } => Some(value),
        _ => None,
    }
}

struct Site {
    receiver: Binding,
    callee: Expression,
    super_args: Option<Vec<Expression>>,
    // The guard's private name: `#K`, or the local still holding it in the
    // function that minted it (named later).
    name: String,
    // Statements between the receiver and the guard: field initialisers the
    // compiler computed first (`set = new Set()` for `#listeners = new Set()`).
    between: usize,
}

// `o = Object.create(X.prototype)` or `o = Reflect.construct(Object.getPrototypeOf(Y),
// [args], X)`, then the double-initialisation guard on `o`.
// The receiver at `at`, its guard at most a few statements on.
fn site(stmts: &[Statement], at: usize) -> Option<Site> {
    const WINDOW: usize = 6;
    let (receiver, _) = definition(&stmts[at])?;
    let receiver_key = key(&receiver);
    for between in 0..WINDOW {
        let guard = stmts.get(at + 1 + between)?;
        if let Some(mut site) = site_with_guard(&stmts[at], guard) {
            site.between = between;
            return Some(site);
        }
        // Only a computation that leaves the receiver alone.
        if definition(guard).is_none() || reads(std::slice::from_ref(guard)).contains(&receiver_key)
        {
            return None;
        }
    }
    None
}

fn site_with_guard(create: &Statement, guard: &Statement) -> Option<Site> {
    let (receiver, value) = definition(create)?;
    let (callee, super_args) = if let Some([proto]) = method_call(value, "Object", "create") {
        let Expression::Member {
            object,
            property: PropertyKey::Ident(p),
            ..
        } = proto
        else {
            return None;
        };
        if p != "prototype" {
            return None;
        }
        ((**object).clone(), None)
    } else if let Some([parent, Expression::Array { elements }, new_target]) =
        method_call(value, "Reflect", "construct")
    {
        method_call(parent, "Object", "getPrototypeOf")?;
        let args: Option<Vec<Expression>> = elements.iter().cloned().collect();
        (new_target.clone(), Some(args?))
    } else {
        return None;
    };
    let Statement::If {
        condition:
            Expression::Binary {
                op: crate::ir::BinaryOp::In,
                left,
                right,
            },
        then_body,
        ..
    } = guard
    else {
        return None;
    };
    let Expression::Value(Value::Binding(name)) = left.as_ref() else {
        return None;
    };
    let is_receiver =
        matches!(right.as_ref(), Expression::Value(Value::Binding(b)) if *b == receiver);
    if !is_receiver || !throws_type_error(then_body, DOUBLE_INIT) {
        return None;
    }
    let name = match name {
        Binding::Variable(v) if v.starts_with('#') => v.to_string(),
        other => key(other),
    };
    Some(Site {
        receiver,
        callee,
        super_args,
        name,
        between: 0,
    })
}

fn rewrite_list(stmts: &mut Vec<Statement>, ctors: &[Ctor]) {
    for s in stmts.iter_mut() {
        for list in nested_mut(s) {
            rewrite_list(list, ctors);
        }
    }
    let mut i = 0;
    while i + 1 < stmts.len() {
        if let Some(site) = site(stmts, i) {
            if let Some(next) = restore(stmts, i, &site, ctors) {
                i = next;
                continue;
            }
        } else if log::log_enabled!(target: "inlined_new", log::Level::Trace) {
            if let Statement::If { then_body, .. } = &stmts[i + 1] {
                if throws_type_error(then_body, DOUBLE_INIT) {
                    log::trace!(target: "inlined_new", "unrecognised guard after {:?}", stmts[i]);
                }
            }
        }
        i += 1;
    }
}

// Rewrites the site at `at` if one class's constructor matches; the index to
// go on from.
fn restore(stmts: &mut Vec<Statement>, at: usize, site: &Site, ctors: &[Ctor]) -> Option<usize> {
    let guard_at = at + 1 + site.between;
    let Statement::If { else_body, .. } = &stmts[guard_at] else {
        return None;
    };
    let in_else = !else_body.is_empty();
    let after_guard: Vec<Statement> = if in_else {
        else_body.clone()
    } else {
        stmts[guard_at + 1..].to_vec()
    };
    let after: Vec<Statement> = if in_else {
        stmts[guard_at + 1..].to_vec()
    } else {
        vec![]
    };
    let installs = leading_installs(&after_guard, &site.receiver);
    // What the inlined constructor may have produced: the computations before
    // the guard, then the statements after the installs.
    let mut inlined: Vec<Statement> = stmts[at + 1..guard_at].to_vec();
    inlined.extend_from_slice(&after_guard[installs..]);
    // A guard on a local (the minting function) names no class: any matches.
    let named = site.name.starts_with('#');
    let mut found = None;
    for ctor in ctors.iter().filter(|c| {
        c.derived == site.super_args.is_some() && (!named || c.names.contains(&site.name))
    }) {
        if let Some(m) = match_ctor(ctor, site, &inlined, &after) {
            // Two classes alike (a module bundled twice) give the same call:
            // the callee is the site's own. Different readings leave it.
            if found.as_ref().is_some_and(|f| *f != m) {
                log::debug!(target: "inlined_new", "{}: classes match differently", site.name);
                return None;
            }
            found = Some(m);
        }
    }
    let Some((arguments, consumed)) = found else {
        log::debug!(target: "inlined_new", "{}: no constructor matches", site.name);
        return None;
    };
    // The computations before the guard are the constructor's, all of them.
    if consumed < site.between {
        return None;
    }
    let new = Expression::New {
        callee: Box::new(site.callee.clone()),
        arguments,
    };
    *definition_value_mut(&mut stmts[at])? = new;
    let rest: Vec<Statement> = inlined[consumed..].to_vec();
    if in_else {
        stmts.splice(at + 1..guard_at + 1, rest);
    } else {
        stmts.truncate(at + 1);
        stmts.extend(rest);
    }
    // The callee check `new` makes itself.
    let mut at = at;
    if at > 0 {
        if let Statement::If {
            then_body,
            else_body,
            ..
        } = &stmts[at - 1]
        {
            if else_body.is_empty() && throws_type_error(then_body, NOT_A_FUNCTION) {
                stmts.remove(at - 1);
                at -= 1;
            }
        }
    }
    Some(at + 1)
}

// `o.#f = undefined`, one per private name the class installs, the brand
// first; copies the cleanup leaves between them are passed over. The same
// run `restore_constructor_this` takes out of the constructor itself.
fn leading_installs(stmts: &[Statement], receiver: &Binding) -> usize {
    let mut n = 0;
    let mut last = 0;
    for s in stmts {
        if is_install(s, receiver) {
            n += 1;
            last = n;
        } else if matches!(definition(s), Some((_, Expression::Value(_)))) {
            n += 1;
        } else {
            break;
        }
    }
    last
}

fn is_install(s: &Statement, receiver: &Binding) -> bool {
    let Statement::Assign {
        target,
        value: Expression::Value(Value::Constant(Constant::Undefined)),
    } = s
    else {
        return false;
    };
    let on_receiver =
        |o: &Expression| matches!(o, Expression::Value(Value::Binding(b)) if b == receiver);
    match target {
        AssignTarget::Member { object, property } => {
            property.starts_with('#') && on_receiver(object)
        }
        // `o[tmp]` where the minting function still holds the name in a local.
        AssignTarget::Index { object, key } => {
            on_receiver(object) && matches!(key, Expression::Value(Value::Binding(_)))
        }
        _ => false,
    }
}

// The arguments, and how many of the inlined statements the body took.
fn match_ctor(
    ctor: &Ctor,
    site: &Site,
    inlined: &[Statement],
    after: &[Statement],
) -> Option<(Vec<Expression>, usize)> {
    if reads_arguments(&ctor.body) {
        return None;
    }
    let mut u = Unifier::new(ctor, &site.receiver);
    let mut body: &[Statement] = &ctor.body;
    if let Some(super_args) = &site.super_args {
        // `super(args)`, after the receiver's aliases.
        let at = body.iter().position(|s| !u.skip_template(s, &[]))?;
        let Statement::Expr(Expression::Call { callee, arguments }) = &body[at] else {
            return None;
        };
        if !matches!(callee.as_ref(), Expression::Value(Value::Super))
            || arguments.len() != super_args.len()
        {
            return None;
        }
        for (t, c) in arguments.iter().zip(super_args) {
            if !u.expr(t, c) {
                return None;
            }
        }
        body = &body[at + 1..];
    }
    let installs = leading_installs_this(body);
    let Some(consumed) = u.list(&body[installs..], inlined, after, false) else {
        log::trace!(target: "inlined_new", "template {:#?}\ncaller {:#?}", &body[installs..], inlined);
        return None;
    };
    // A local of the inlined body read past it would lose its definition.
    let later = reads(&[&inlined[consumed..], after].concat());
    if u.caller_locals.iter().any(|l| later.contains(l)) {
        return None;
    }
    Some((u.arguments(), consumed))
}

fn leading_installs_this(stmts: &[Statement]) -> usize {
    stmts
        .iter()
        .take_while(|s| {
            let Statement::Assign {
                target,
                value: Expression::Value(Value::Constant(Constant::Undefined)),
            } = s
            else {
                return false;
            };
            match target {
                AssignTarget::Member {
                    object: Expression::Value(Value::This),
                    property,
                } => property.starts_with('#'),
                AssignTarget::Index {
                    object: Expression::Value(Value::This),
                    key: Expression::Value(Value::Binding(Binding::Variable(v))),
                } => v.starts_with('#'),
                _ => false,
            }
        })
        .count()
}

pub(super) fn reads_arguments(stmts: &[Statement]) -> bool {
    struct A(bool);
    impl<'a> Visitor<'a> for A {
        fn visit_expression(&mut self, e: &'a Expression) {
            if matches!(e, Expression::Value(Value::Arguments)) {
                self.0 = true;
            }
            self.walk_expression(e);
        }
    }
    let mut a = A(false);
    for s in stmts {
        a.visit_statement(s);
    }
    a.0
}

#[derive(Clone)]
pub(super) struct Unifier {
    params: Vec<Option<String>>,
    receiver: String,
    // The constructor's names for `this`, and the caller's for the receiver.
    this_aliases: HashSet<String>,
    pub(super) receiver_aliases: HashSet<String>,
    // Bindings the constructor defines: those map to caller locals one to one.
    template_locals: HashSet<String>,
    map: HashMap<String, String>,
    rev: HashMap<String, String>,
    bound: BTreeMap<usize, Json>,
    pub(super) caller_locals: HashSet<String>,
    // One of them is captured: a closure reads it too.
    pub(super) captured: bool,
}

impl Unifier {
    pub(super) fn new(ctor: &Ctor, receiver: &Binding) -> Self {
        let mut template_locals = HashSet::new();
        each_statement(&ctor.body, &mut |s| {
            if let Some((b, _)) = definition(s) {
                // One of a scope outside the constructor is the caller's too.
                let outer = matches!(&b, Binding::Variable(v)
                    if v.slot.is_some_and(|slot| slot.owner != ctor.function));
                if !outer {
                    template_locals.insert(key(&b));
                }
            }
            match s {
                Statement::ForOf { variable, .. } | Statement::ForIn { variable, .. } => {
                    template_locals.insert(format!("V{variable}"));
                }
                Statement::TryCatch {
                    catch_param: Some(p),
                    ..
                } => {
                    template_locals.insert(format!("V{p}"));
                }
                _ => {}
            }
        });
        Unifier {
            params: ctor.params.clone(),
            receiver: key(receiver),
            this_aliases: HashSet::new(),
            receiver_aliases: HashSet::new(),
            template_locals,
            map: HashMap::new(),
            rev: HashMap::new(),
            bound: BTreeMap::new(),
            caller_locals: HashSet::new(),
            captured: false,
        }
    }

    // The arguments found, up to the last that is not `undefined`: the
    // constructor reads no `arguments`, so the ones after it are the same as
    // none.
    pub(super) fn arguments(&self) -> Vec<Expression> {
        let is_undefined =
            |j: &Json| j.pointer("/Value/Constant").and_then(Json::as_str) == Some("Undefined");
        let count = (self.bound.iter())
            .filter(|(_, j)| !is_undefined(j))
            .map(|(i, _)| i + 1)
            .max()
            .unwrap_or(0);
        (0..count)
            .map(|i| {
                (self.bound.get(&i))
                    .and_then(|j| serde_json::from_value::<Expression>(j.clone()).ok())
                    .unwrap_or(Expression::Value(Value::Constant(Constant::Undefined)))
            })
            .collect()
    }

    fn param_index(&self, k: &str) -> Option<usize> {
        let name = k.strip_prefix('V')?;
        self.params.iter().position(|p| p.as_deref() == Some(name))
    }

    // A constructor statement with nothing in the caller: an alias of `this`
    // (remembered), or a copy into a local nothing after it reads.
    fn skip_template(&mut self, s: &Statement, rest: &[Statement]) -> bool {
        let Some((b, value)) = definition(s) else {
            return false;
        };
        let k = key(&b);
        if matches!(value, Expression::Value(Value::This)) {
            self.this_aliases.insert(k);
            return true;
        }
        let declaration_only = matches!(
            value,
            Expression::Value(Value::Constant(Constant::Undefined))
        ) && matches!(s, Statement::Let { .. });
        let captured = matches!(&b, Binding::Variable(v) if v.slot.is_some());
        !captured
            && (declaration_only
                || (matches!(value, Expression::Value(_)) && !reads(rest).contains(&k)))
    }

    // The same on the caller's side: an alias of the receiver, or a copy that
    // nothing after it, in the inlined body or past it, reads.
    fn skip_caller(&mut self, s: &Statement, rest: &[Statement], after: &[Statement]) -> bool {
        let Some((b, value)) = definition(s) else {
            return false;
        };
        let k = key(&b);
        if matches!(value, Expression::Value(Value::Binding(r)) if key(r) == self.receiver) {
            self.receiver_aliases.insert(k);
            return true;
        }
        let captured = matches!(&b, Binding::Variable(v) if v.slot.is_some());
        let read = reads(rest).contains(&k) || reads(after).contains(&k);
        !captured && matches!(value, Expression::Value(_)) && !read
    }

    // Matches all of `template` against a prefix of `caller` (all of it when
    // `full`): how much of `caller` that took.
    pub(super) fn list(
        &mut self,
        template: &[Statement],
        caller: &[Statement],
        after: &[Statement],
        full: bool,
    ) -> Option<usize> {
        let (mut i, mut j) = (0, 0);
        loop {
            if i == template.len() {
                if full {
                    while j < caller.len() && self.skip_caller(&caller[j], &caller[j + 1..], after)
                    {
                        j += 1;
                    }
                    return (j == caller.len()).then_some(j);
                }
                return Some(j);
            }
            if j < caller.len() {
                let saved = self.clone();
                if self.stmt(&template[i], &caller[j]) {
                    i += 1;
                    j += 1;
                    continue;
                }
                *self = saved;
                // A call whose result the caller kept in a local nothing reads.
                if let (Statement::Expr(te), Some((b, cv))) = (&template[i], definition(&caller[j]))
                {
                    let k = key(&b);
                    let captured = matches!(&b, Binding::Variable(v) if v.slot.is_some());
                    let dead = !captured
                        && !reads(&caller[j + 1..]).contains(&k)
                        && !reads(after).contains(&k);
                    let saved = self.clone();
                    if dead && self.expr(te, cv) {
                        i += 1;
                        j += 1;
                        continue;
                    }
                    *self = saved;
                }
                // `t = E; …t…` with the next statement the only reader: the
                // constructor computed `E` in place.
                if let Some(next) = forwarded(&caller[j..], after) {
                    let saved = self.clone();
                    if self.stmt(&template[i], &next) {
                        i += 1;
                        j += 2;
                        continue;
                    }
                    *self = saved;
                }
            }
            if self.skip_template(&template[i], &template[i + 1..]) {
                i += 1;
            } else if j < caller.len() && self.skip_caller(&caller[j], &caller[j + 1..], after) {
                j += 1;
            } else {
                return None;
            }
        }
    }

    fn name(&mut self, t: &str, c: &str) -> bool {
        self.binding_keys(format!("V{t}"), format!("V{c}"))
    }

    fn stmt(&mut self, t: &Statement, c: &Statement) -> bool {
        match (t, c) {
            (
                Statement::Let {
                    name: tn,
                    value: tv,
                    kind: tk,
                },
                Statement::Let {
                    name: cn,
                    value: cv,
                    kind: ck,
                },
            ) => tk == ck && self.name(tn, cn) && self.expr(tv, cv),
            (
                Statement::If {
                    condition: a,
                    then_body: at,
                    else_body: ae,
                },
                Statement::If {
                    condition: b,
                    then_body: bt,
                    else_body: be,
                },
            ) => self.expr(a, b) && self.whole(at, bt) && self.whole(ae, be),
            (
                Statement::While {
                    condition: a,
                    body: ab,
                },
                Statement::While {
                    condition: b,
                    body: bb,
                },
            )
            | (
                Statement::DoWhile {
                    condition: a,
                    body: ab,
                },
                Statement::DoWhile {
                    condition: b,
                    body: bb,
                },
            ) => self.expr(a, b) && self.whole(ab, bb),
            (
                Statement::For {
                    init: ai,
                    condition: ac,
                    update: au,
                    body: ab,
                },
                Statement::For {
                    init: bi,
                    condition: bc,
                    update: bu,
                    body: bb,
                },
            ) => {
                let boxed = |u: &mut Self,
                             a: &Option<Box<Statement>>,
                             b: &Option<Box<Statement>>| match (a, b) {
                    (None, None) => true,
                    (Some(a), Some(b)) => u.stmt(a, b),
                    _ => false,
                };
                let cond = match (ac, bc) {
                    (None, None) => true,
                    (Some(a), Some(b)) => self.expr(a, b),
                    _ => false,
                };
                cond && boxed(self, ai, bi) && boxed(self, au, bu) && self.whole(ab, bb)
            }
            (
                Statement::ForOf {
                    variable: av,
                    iterable: ai,
                    body: ab,
                },
                Statement::ForOf {
                    variable: bv,
                    iterable: bi,
                    body: bb,
                },
            )
            | (
                Statement::ForIn {
                    variable: av,
                    object: ai,
                    body: ab,
                },
                Statement::ForIn {
                    variable: bv,
                    object: bi,
                    body: bb,
                },
            ) => self.name(av, bv) && self.expr(ai, bi) && self.whole(ab, bb),
            (
                Statement::TryCatch {
                    try_body: at,
                    catch_param: ap,
                    catch_body: ac,
                    finally_body: af,
                },
                Statement::TryCatch {
                    try_body: bt,
                    catch_param: bp,
                    catch_body: bc,
                    finally_body: bf,
                },
            ) => {
                let param = match (ap, bp) {
                    (None, None) => true,
                    (Some(a), Some(b)) => self.name(a, b),
                    _ => false,
                };
                param && self.whole(at, bt) && self.whole(ac, bc) && self.whole(af, bf)
            }
            (Statement::Block(a), Statement::Block(b)) => self.whole(a, b),
            (
                Statement::Switch {
                    discriminant: ad,
                    cases: ac,
                    default: adf,
                },
                Statement::Switch {
                    discriminant: bd,
                    cases: bc,
                    default: bdf,
                },
            ) => {
                if ac.len() != bc.len() || !self.expr(ad, bd) {
                    return false;
                }
                for ((at, ab), (bt, bb)) in ac.iter().zip(bc) {
                    if !self.expr(at, bt) || !self.whole(ab, bb) {
                        return false;
                    }
                }
                match (adf, bdf) {
                    (None, None) => true,
                    (Some(a), Some(b)) => self.whole(a, b),
                    _ => false,
                }
            }
            (Statement::Class { .. }, _) | (_, Statement::Class { .. }) => false,
            _ if nested(t).is_empty() && nested(c).is_empty() => {
                let (Some(a), Some(b)) = (json(t), json(c)) else {
                    return false;
                };
                self.json(&a, &b)
            }
            _ => false,
        }
    }

    fn whole(&mut self, t: &[Statement], c: &[Statement]) -> bool {
        self.list(t, c, &[], true).is_some()
    }

    pub(super) fn expr(&mut self, t: &Expression, c: &Expression) -> bool {
        let (Some(a), Some(b)) = (json(t), json(c)) else {
            return false;
        };
        self.json(&a, &b)
    }

    fn is_receiver(&self, c: &Json) -> bool {
        let Some(k) = c
            .get("Value")
            .and_then(|v| v.get("Binding"))
            .and_then(binding_key)
        else {
            return false;
        };
        k == self.receiver || self.receiver_aliases.contains(&k)
    }

    fn json(&mut self, t: &Json, c: &Json) -> bool {
        if let Some(tv) = single(t, "Value") {
            if tv == "This" {
                return self.is_receiver(c);
            }
            if let Some(i) = tv.get("Parameter").and_then(Json::as_u64) {
                return self.bind(i as usize, c);
            }
            if let Some(tb) = tv.get("Binding") {
                let Some(tk) = binding_key(tb) else {
                    return false;
                };
                if self.this_aliases.contains(&tk) {
                    return self.is_receiver(c);
                }
                if let Some(i) = self.param_index(&tk) {
                    return self.bind(i, c);
                }
                let Some(cb) = single(c, "Value").and_then(|v| v.get("Binding")) else {
                    return false;
                };
                let Some(ck) = binding_key(cb) else {
                    return false;
                };
                let slot = |b: &Json| {
                    let slot = single(b, "Variable")?.get("slot")?;
                    (!slot.is_null()).then(|| slot.clone())
                };
                let own = self.template_locals.contains(&tk);
                self.captured |= own && slot(cb).is_some();
                // Two scopes' variables can have one name.
                if !own && slot(tb).zip(slot(cb)).is_some_and(|(a, b)| a != b) {
                    return false;
                }
                return self.binding_keys(tk, ck);
            }
        }
        // hermesc folds arithmetic on an argument it knows at the inlined `new`:
        // `this.#scale = a * 10` with `a = 4` lands as `40`.
        if t.get("Binary").is_some() {
            if let (Some(tn), Some(cn)) = (self.fold_number(t), number(c)) {
                return tn == cn;
            }
        }
        if let (Some(tk), Some(ck)) = (binding_key(t), binding_key(c)) {
            if self.this_aliases.contains(&tk) || self.param_index(&tk).is_some() {
                return false;
            }
            let stored = single(c, "Variable").and_then(|v| v.get("slot"));
            self.captured |=
                self.template_locals.contains(&tk) && stored.is_some_and(|s| !s.is_null());
            return self.binding_keys(tk, ck);
        }
        match (t, c) {
            (Json::Object(a), Json::Object(b)) => {
                if a.len() != b.len() {
                    return false;
                }
                for (k, av) in a {
                    let Some(bv) = b.get(k) else {
                        return false;
                    };
                    if !self.json(av, bv) {
                        return false;
                    }
                }
                true
            }
            (Json::Array(a), Json::Array(b)) => {
                a.len() == b.len() && a.iter().zip(b).all(|(x, y)| self.json(x, y))
            }
            _ => t == c,
        }
    }

    // The number a template expression comes to with the parameters bound so
    // far: constants, bound parameters and `+ - * /` on them.
    fn fold_number(&self, t: &Json) -> Option<f64> {
        if let Some(n) = number(t) {
            return Some(n);
        }
        if let Some(tv) = single(t, "Value") {
            let i = match tv.get("Parameter").and_then(Json::as_u64) {
                Some(i) => i as usize,
                None => self.param_index(&binding_key(tv.get("Binding")?)?)?,
            };
            return number(self.bound.get(&i)?);
        }
        let b = single(t, "Binary")?;
        let (l, r) = (
            self.fold_number(b.get("left")?)?,
            self.fold_number(b.get("right")?)?,
        );
        let v = match b.get("op")?.as_str()? {
            "Add" => l + r,
            "Sub" => l - r,
            "Mul" => l * r,
            "Div" => l / r,
            _ => return None,
        };
        v.is_finite().then_some(v)
    }

    // A parameter stands for one plain value of the caller's, the same at
    // each use.
    fn bind(&mut self, i: usize, c: &Json) -> bool {
        if single(c, "Value").is_none() || self.is_receiver(c) {
            return false;
        }
        match self.bound.get(&i) {
            Some(b) => b == c,
            None => {
                self.bound.insert(i, c.clone());
                true
            }
        }
    }

    fn binding_keys(&mut self, tk: String, ck: String) -> bool {
        if ck == self.receiver || self.receiver_aliases.contains(&ck) {
            return false;
        }
        // A private name is the caller's `#name`, or the local the minting
        // function still holds it in.
        let private = tk.starts_with("V#") && !ck.starts_with("V#");
        if !self.template_locals.contains(&tk) && !private {
            // Not the constructor's own: the same binding on both sides.
            return tk == ck;
        }
        match (self.map.get(&tk), self.rev.get(&ck)) {
            (Some(m), _) if *m != ck => false,
            (_, Some(r)) if *r != tk => false,
            _ => {
                self.map.insert(tk.clone(), ck.clone());
                self.rev.insert(ck.clone(), tk);
                if !private {
                    self.caller_locals.insert(ck);
                }
                true
            }
        }
    }
}

// `caller[1]` with the temporary `caller[0]` defines put in place of its one
// read, when nothing else reads it.
fn forwarded(caller: &[Statement], after: &[Statement]) -> Option<Statement> {
    let [first, next, rest @ ..] = caller else {
        return None;
    };
    let (b, value) = definition(first)?;
    if matches!(&b, Binding::Variable(v) if v.slot.is_some()) {
        return None;
    }
    let k = key(&b);
    if count_reads(std::slice::from_ref(next), &k) != 1
        || reads(rest).contains(&k)
        || reads(after).contains(&k)
    {
        return None;
    }
    struct Put<'a>(&'a str, &'a Expression);
    impl crate::ir::MutVisitor for Put<'_> {
        fn visit_expression(&mut self, e: &mut Expression) {
            if matches!(e, Expression::Value(Value::Binding(b)) if key(b) == self.0) {
                *e = self.1.clone();
                return;
            }
            self.walk_expression(e);
        }
    }
    let mut next = next.clone();
    crate::ir::MutVisitor::visit_statement(&mut Put(&k, value), &mut next);
    Some(next)
}

pub(super) fn count_reads(stmts: &[Statement], k: &str) -> usize {
    struct N<'k>(&'k str, usize);
    impl<'a> Visitor<'a> for N<'_> {
        fn visit_expression(&mut self, e: &'a Expression) {
            if matches!(e, Expression::Value(Value::Binding(b)) if key(b) == self.0) {
                self.1 += 1;
            }
            self.walk_expression(e);
        }
    }
    let mut n = N(k, 0);
    for s in stmts {
        n.visit_statement(s);
    }
    n.1
}

// A numeric constant: `{"Value":{"Constant":{"Integer":4}}}` or `{"Number":4.5}`.
fn number(j: &Json) -> Option<f64> {
    let c = single(single(j, "Value")?, "Constant")?;
    single(c, "Integer")
        .or_else(|| single(c, "Number"))
        .and_then(Json::as_f64)
}

fn single<'j>(j: &'j Json, k: &str) -> Option<&'j Json> {
    match j {
        Json::Object(m) if m.len() == 1 => m.get(k),
        _ => None,
    }
}

fn binding_key(j: &Json) -> Option<String> {
    let Json::Object(m) = j else {
        return None;
    };
    if m.len() != 1 {
        return None;
    }
    let (k, v) = m.iter().next()?;
    match k.as_str() {
        "Register" => Some(format!("R{}", v.as_u64()?)),
        "Variable" => Some(format!("V{}", v.get("name")?.as_str()?)),
        "ClosureVar" => Some(format!(
            "C{}_{}",
            v.get("level")?.as_u64()?,
            v.get("slot")?.as_u64()?
        )),
        _ => None,
    }
}

// The serde form with what does not make two copies different taken out: a
// closure is its shape (two inlined copies of one function are two compiled
// functions), an environment slot has no scope tag. A variable stays whole, so
// a bound value reads back as an `Expression`; bindings compare by `binding_key`.
fn json<T: serde::Serialize>(x: &T) -> Option<Json> {
    serde_json::to_value(x).ok().map(normalize)
}

fn normalize(j: Json) -> Json {
    match j {
        Json::Object(mut m) => {
            m.remove("scope");
            if let Some(Json::Object(f)) = m.get_mut("Function") {
                f.remove("id");
                f.remove("env");
            }
            Json::Object(m.into_iter().map(|(k, v)| (k, normalize(v))).collect())
        }
        Json::Array(a) => Json::Array(a.into_iter().map(normalize).collect()),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{ClassMethod, FunctionId, VarKind};

    fn v(n: &str) -> Expression {
        Expression::Value(Value::Binding(Binding::Variable(n.into())))
    }

    fn global(n: &str) -> Expression {
        Expression::member(Expression::Value(Value::Global), n)
    }

    fn int(i: i32) -> Expression {
        Expression::Value(Value::Constant(Constant::Integer(i)))
    }

    fn store(object: Expression, name: &str, value: Expression) -> Statement {
        Statement::Assign {
            target: AssignTarget::Index {
                object,
                key: v(name),
            },
            value,
        }
    }

    fn undefined() -> Expression {
        Expression::Value(Value::Constant(Constant::Undefined))
    }

    // `class Box { #v; constructor(x) { this.#v = x; } }` as function 1, made
    // in function 0.
    fn program(site: Vec<Statement>) -> BTreeMap<u32, Vec<Statement>> {
        let ctor = Expression::Function {
            id: FunctionId(1),
            name: Some("Box".into()),
            is_arrow: false,
            is_async: false,
            is_generator: false,
            env: None,
        };
        let class = Statement::Class {
            name: "Box".into(),
            super_class: None,
            constructor: None,
            methods: vec![ClassMethod {
                key: "constructor".into(),
                value: ctor,
                body: None,
                is_static: false,
                kind: MethodKind::Constructor,
                params: vec!["x".into()],
            }],
        };
        BTreeMap::from([
            (0, vec![class]),
            (1, vec![store(Expression::Value(Value::This), "#v", v("x"))]),
            (2, site),
        ])
    }

    fn guard(receiver: &str, name: &str, else_body: Vec<Statement>) -> Statement {
        Statement::If {
            condition: Expression::binary(crate::ir::BinaryOp::In, v(name), v(receiver)),
            then_body: vec![Statement::Throw(Expression::New {
                callee: Box::new(global("TypeError")),
                arguments: vec![Expression::Value(Value::Constant(Constant::String(
                    DOUBLE_INIT.into(),
                )))],
            })],
            else_body,
        }
    }

    fn create(receiver: &str, class: &str) -> Statement {
        Statement::Let {
            name: receiver.into(),
            value: Expression::Call {
                callee: Box::new(Expression::member(global("Object"), "create")),
                arguments: vec![Expression::member(v(class), "prototype")],
            },
            kind: VarKind::Const,
        }
    }

    fn params() -> BTreeMap<u32, Vec<Option<String>>> {
        BTreeMap::from([(1, vec![Some("x".to_string())])])
    }

    #[test]
    fn an_inlined_constructor_is_a_new_again() {
        let mut all_ir = program(vec![
            create("o", "Box"),
            guard(
                "o",
                "#v",
                vec![
                    store(v("o"), "#v", undefined()),
                    store(v("o"), "#v", int(7)),
                    Statement::Return(Some(v("o"))),
                ],
            ),
        ]);
        restore_inlined_constructors(&mut all_ir, &params());
        let body = &all_ir[&2];
        assert_eq!(body.len(), 2, "{body:?}");
        let Statement::Let { value, .. } = &body[0] else {
            panic!("{body:?}")
        };
        assert_eq!(
            *value,
            Expression::New {
                callee: Box::new(v("Box")),
                arguments: vec![int(7)],
            }
        );
        assert_eq!(body[1], Statement::Return(Some(v("o"))));
    }

    #[test]
    fn a_body_that_is_not_the_constructor_is_left() {
        let site = vec![
            create("o", "Box"),
            guard(
                "o",
                "#v",
                vec![
                    store(v("o"), "#v", undefined()),
                    store(v("o"), "#w", int(7)),
                ],
            ),
        ];
        let mut all_ir = program(site.clone());
        restore_inlined_constructors(&mut all_ir, &params());
        assert_eq!(all_ir[&2], site);
    }
}
