// `function f(a, b = 2)`: hermesc reads the parameter, tests it against
// `undefined` and keeps the default in a register, at the top of the body. The
// header's parameter count stops at the first default or rest parameter
// (`countExpectedArgumentsIncludingThis`), so a parameter past it that the body
// tests so has a default in the source, and one within it was tested by hand.
// Printed in the body, the function's `length` counted every parameter.
use super::default_steps;
use super::free_names::FreeNames;
use crate::ir::{
    AssignTarget, BinaryOp, Binding, Constant, Expression, MutVisitor, PropertyKey, Statement,
    UnaryOp, Value, Visitor,
};
use crate::transforms::{nature_of_statement, Changing};
use std::collections::{BTreeMap, BTreeSet};

// A parameter list with its defaults, and the body without them.
pub(super) struct Defaults {
    pub(super) params: Vec<(String, Option<Expression>)>,
    // What a parameter is taken apart into, in place of its name.
    pub(super) patterns: BTreeMap<usize, AssignTarget>,
    pub(super) body: Vec<Statement>,
}

// `counted` is how many parameters the header counts, `free` what the
// nested functions name.
pub(super) fn take(
    params: &[String],
    counted: usize,
    body: &[Statement],
    free: &FreeNames<'_>,
    changing: Changing<'_>,
) -> Option<Defaults> {
    if params.len() <= counted {
        return None;
    }
    let mut out: Vec<(String, Option<Expression>)> =
        params.iter().map(|p| (p.clone(), None)).collect();
    let mut rest = body.to_vec();
    let selves = selves(body);
    let mut last = None;
    let mut patterns: BTreeMap<usize, AssignTarget> = BTreeMap::new();
    loop {
        // One that has its default goes by the name it prints with.
        let printed: Vec<String> = out.iter().map(|(p, _)| p.clone()).collect();
        let Some(mut found) = next(&rest, &printed, counted, last, changing) else {
            break;
        };
        ReadsThis(&selves).visit_expression(&mut found.value);
        let index = found.index;
        if found.below {
            // It was made after a pattern, so that is a parameter's as well.
            let Some(taken) = taken_apart(&rest, &found, &out, &patterns, free) else {
                break;
            };
            found.crossed.clear();
            found.gone.extend(taken.gone);
            patterns.extend(taken.patterns);
        }
        let names_any = |names: &BTreeSet<String>, list: &mut dyn Iterator<Item = &Statement>| {
            let mut uses = Uses {
                names,
                index,
                free,
                found: false,
            };
            list.for_each(|s| uses.visit_statement(s));
            uses.found
        };
        // The default goes above these: they may not know the parameter by any name.
        let mut known = found.through.clone();
        known.insert(params[index].clone());
        known.extend(found.local.clone());
        if names_any(&known, &mut found.crossed.iter().map(|&i| &rest[i])) {
            break;
        }
        // `y = x;` right after: `y` is the one the body goes on with, if `x` is done.
        if let (Some((name, gone)), Some(x)) = (found.second.take(), found.local.clone()) {
            let mut others = (rest.iter().enumerate())
                .filter(|(i, _)| !found.gone.contains(i) && !gone.contains(i))
                .map(|(_, s)| s);
            if !names_any(&BTreeSet::from([x.clone()]), &mut others) {
                found.through.insert(x);
                found.gone.extend(gone);
                found.local = Some(name);
            }
        }
        let printed = found.local.clone().unwrap_or(params[index].clone());
        let left: Vec<Statement> = (rest.iter().enumerate())
            .filter(|(i, _)| !found.gone.contains(i))
            .map(|(_, s)| s.clone())
            .collect();
        if found.local.is_some() {
            // The local takes the parameter's place, and its copies' on the way: nothing
            // else may name them.
            let mut names = found.through.clone();
            names.insert(params[index].clone());
            let value = Statement::Expr(found.value.clone());
            if names_any(&names, &mut left.iter().chain([&value]))
                || out.iter().any(|(p, _)| *p == printed)
            {
                break;
            }
        }
        // Nothing of the body is in reach of a parameter list. A later parameter is, but
        // only once the call has started: for a function, not for a value.
        let declared = declared_in(&left);
        let mut later: BTreeSet<String> = params[index..].iter().cloned().collect();
        later.insert(printed.clone());
        if !reaches(&found.value, &declared, &later, index, free) {
            break;
        }
        last = Some(index);
        out[index] = (printed, Some(found.value));
        rest = left;
    }
    last?;
    Some(Defaults {
        params: out,
        patterns,
        body: rest,
    })
}

struct Found {
    index: usize,
    local: Option<String>,
    // A copy of the local made right after, and the statements that make it.
    second: Option<(String, Vec<usize>)>,
    // The statements before the default that do more than copy a value, and whether it
    // has to stay below them.
    crossed: Vec<usize>,
    below: bool,
    value: Expression,
    // The statements the default was made of, and the names between the parameter and
    // the local that has it: a generator's parameter goes through its wrapper's slot.
    gone: BTreeSet<usize>,
    through: BTreeSet<String>,
}

struct TakenApart {
    patterns: BTreeMap<usize, AssignTarget>,
    gone: Vec<usize>,
}

// `({ p, q } = a);`, or `const p = a.p;`, above the default of a later parameter: each
// `a` is a parameter nothing else names, taken apart in the order of the list.
fn taken_apart(
    body: &[Statement],
    found: &Found,
    params: &[(String, Option<Expression>)],
    had: &BTreeMap<usize, AssignTarget>,
    free: &FreeNames<'_>,
) -> Option<TakenApart> {
    let mut patterns: BTreeMap<usize, AssignTarget> = BTreeMap::new();
    let mut gone = found.crossed.clone();
    let whole = |e: &Expression| {
        (0..found.index).find(|&i| params[i].1.is_none() && is_param(e, &params[i].0, i))
    };
    // A default that is no literal was made before this.
    let after = (params.iter())
        .rposition(|(_, v)| v.as_ref().is_some_and(|v| !default_steps::is_literal(v)))
        .max(had.keys().next_back().copied());
    for &at in &found.crossed {
        let (i, made) = match &body[at] {
            Statement::Assign {
                target: target @ AssignTarget::DestructuringObject(_),
                value,
            } => {
                let i = whole(value)?;
                if patterns.contains_key(&i) {
                    return None;
                }
                (i, target.clone())
            }
            Statement::Let {
                name,
                value:
                    Expression::Member {
                        object,
                        property: PropertyKey::Ident(key),
                        optional: false,
                    },
                ..
            } => {
                let local = AssignTarget::Binding(Binding::Variable(name.clone()));
                let i = whole(object)?;
                let mut list = match patterns.remove(&i) {
                    Some(AssignTarget::DestructuringObject(list)) => list,
                    _ => Vec::new(),
                };
                list.push((key.clone(), local, None));
                (i, AssignTarget::DestructuringObject(list))
            }
            _ => return None,
        };
        if after.is_some_and(|a| i <= a) || patterns.keys().next_back().is_some_and(|k| *k > i) {
            return None;
        }
        patterns.insert(i, made);
    }
    let mut bound = BTreeSet::new();
    for target in patterns.values() {
        let AssignTarget::DestructuringObject(list) = target else {
            return None;
        };
        for (_, t, value) in list {
            let AssignTarget::Binding(Binding::Variable(name)) = t else {
                return None;
            };
            if !bound.insert(name.name.clone())
                || params.iter().any(|(p, _)| *p == name.name)
                || value
                    .as_ref()
                    .is_some_and(|v| !default_steps::is_literal(v))
            {
                return None;
            }
        }
    }
    // `let p;` further up.
    for (at, s) in body.iter().enumerate() {
        if matches!(s, Statement::Let { name, value, .. }
            if bound.contains(&name.name) && is_undefined(value))
        {
            gone.push(at);
        }
    }
    let others = || (body.iter().enumerate()).filter(|(i, _)| !gone.contains(i));
    let first = *found.crossed.first()?;
    for &i in patterns.keys() {
        let mut uses = Uses {
            names: &BTreeSet::from([params[i].0.clone()]),
            index: i,
            free,
            found: false,
        };
        others().for_each(|(_, s)| uses.visit_statement(s));
        if uses.found {
            return None;
        }
    }
    let mut uses = Uses {
        names: &bound,
        index: usize::MAX,
        free,
        found: false,
    };
    (others().take_while(|(i, _)| *i < first)).for_each(|(_, s)| uses.visit_statement(s));
    (!uses.found).then_some(TakenApart { patterns, gone })
}

struct Copy {
    index: usize,
    of: Option<String>,
    at: usize,
    // `let x;` further up.
    bare: Option<usize>,
}

// The next default, past statements that only copy a value.
fn next(
    body: &[Statement],
    params: &[String],
    counted: usize,
    last: Option<usize>,
    changing: Changing<'_>,
) -> Option<Found> {
    let mut copies: BTreeMap<String, Copy> = BTreeMap::new();
    // A copy of something a default could change by being evaluated before it.
    let mut reads_out = false;
    let mut crossed: Vec<usize> = Vec::new();
    for (at, s) in body.iter().enumerate() {
        let source = |e: &Expression, copies: &BTreeMap<String, Copy>| {
            if let Some(i) = (0..params.len()).find(|&i| is_param(e, &params[i], i)) {
                return Some((i, None));
            }
            let name = variable(e)?;
            copies.get(name).map(|c| (c.index, Some(name.to_string())))
        };
        if let Some((tested, target, value)) = test(s, changing) {
            let (index, by) = source(tested, &copies)?;
            if index < counted || last.is_some_and(|l| index <= l) {
                return None;
            }
            if reads_out && value.has_side_effects() {
                return None;
            }
            // Nothing sees when a literal is made.
            let below = !default_steps::is_literal(&value)
                && crossed.iter().any(|&c| {
                    !matches!(body[c], Statement::Let { .. } | Statement::Assign { .. })
                        || !default_steps::goes_above(
                            &value,
                            nature_of_statement(&body[c], changing).1,
                            changing,
                        )
                });
            let mut found = Found {
                index,
                local: None,
                second: None,
                crossed: crossed.clone(),
                below,
                value,
                gone: BTreeSet::from([at]),
                through: BTreeSet::new(),
            };
            // `if (p === undefined) { p = V; }`
            let Some(target) = target.filter(|t| *t != params[index]) else {
                return by.is_none().then_some(found);
            };
            // `let x = p; if (p === undefined) { x = V; }`, `x` read by no copy before it
            // has its value.
            if copies.values().any(|c| c.of.as_deref() == Some(target)) {
                return None;
            }
            let mut tests_the_chain = by.is_none();
            let mut name = Some(target.to_string());
            while let Some(n) = name {
                let copy = copies.get(&n).filter(|c| c.index == index)?;
                found.gone.insert(copy.at);
                found.gone.extend(copy.bare);
                tests_the_chain |= by.as_ref() == Some(&n);
                name = copy.of.clone();
                found.through.insert(n);
            }
            if !tests_the_chain {
                return None;
            }
            if let Some((name, value, bare)) = body.get(at + 1).and_then(|s| set(s, body, at)) {
                if variable(value) == Some(target) && !copies.contains_key(name) {
                    let gone = [at + 1].into_iter().chain(bare).collect();
                    found.second = Some((name.to_string(), gone));
                }
            }
            found.through.remove(target);
            found.local = Some(target.to_string());
            return Some(found);
        }
        // `on = p; if (p === undefined) { on = V; }`, `on` no local of the body.
        if let (None, Statement::Assign { target, value }) = (set(s, body, at), s) {
            let given = |last: &Statement| {
                matches!(last, Statement::Assign { target: t, value: v }
                    if t == target && default_steps::is_literal(v))
            };
            let after = body.get(at + 1).and_then(|s| match s {
                Statement::If { then_body, .. } if matches!(then_body.as_slice(), [l] if given(l)) => {
                    test(s, changing)
                }
                _ => None,
            });
            if let Some((tested, _, default)) = after {
                let index = (0..params.len()).find(|&i| is_param(tested, &params[i], i));
                if let Some(index) = index
                    .filter(|i| value == tested && *i >= counted && last.is_none_or(|l| *i > l))
                {
                    return Some(Found {
                        index,
                        local: None,
                        second: None,
                        crossed: crossed.clone(),
                        below: false,
                        value: default,
                        gone: BTreeSet::from([at + 1]),
                        through: BTreeSet::new(),
                    });
                }
            }
        }
        match s {
            Statement::Comment(_) => continue,
            Statement::Let { .. } | Statement::Assign { .. } => {}
            _ => {
                crossed.push(at);
                continue;
            }
        }
        // An assignment to anything but a local is seen from outside.
        let Some((name, value, bare)) = set(s, body, at) else {
            crossed.push(at);
            continue;
        };
        if let Some((index, of)) = source(value, &copies) {
            copies.insert(
                name.to_string(),
                Copy {
                    index,
                    of,
                    at,
                    bare,
                },
            );
            continue;
        }
        match value {
            Expression::Value(Value::Constant(_) | Value::This) | Expression::Function { .. } => {}
            Expression::Value(_) => reads_out = true,
            // A constructor's `new.target.prototype`.
            Expression::Member { object, .. }
                if matches!(object.as_ref(), Expression::Value(Value::NewTarget)) =>
            {
                reads_out = true;
            }
            _ => crossed.push(at),
        }
    }
    None
}

// The locals that are `this`, and are never anything else.
fn selves(body: &[Statement]) -> BTreeSet<String> {
    struct Set(BTreeSet<String>);
    impl<'b> Visitor<'b> for Set {
        fn visit_assign_target(&mut self, t: &'b AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                self.0.insert(v.name.clone());
            }
            self.walk_assign_target(t);
        }
    }
    let mut set = Set(BTreeSet::new());
    body.iter().for_each(|s| set.visit_statement(s));
    (body.iter())
        .filter_map(|s| match s {
            Statement::Let { name, value, .. } if *value == Expression::Value(Value::This) => {
                Some(name.name.clone())
            }
            _ => None,
        })
        .filter(|n| !set.0.contains(n))
        .collect()
}

struct ReadsThis<'a>(&'a BTreeSet<String>);

impl MutVisitor for ReadsThis<'_> {
    fn visit_expression(&mut self, e: &mut Expression) {
        if variable(e).is_some_and(|v| self.0.contains(v)) {
            *e = Expression::Value(Value::This);
        }
        self.walk_expression(e);
    }
}

// The local a statement gives its first value: `let x = V`, or `x = V` after `let x;`.
fn set<'b>(
    s: &'b Statement,
    body: &[Statement],
    before: usize,
) -> Option<(&'b str, &'b Expression, Option<usize>)> {
    match s {
        Statement::Let { name, value, .. } => Some((name.name.as_str(), value, None)),
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(name)),
            value,
        } => {
            let bare = body[..before].iter().position(|s| {
                matches!(s, Statement::Let { name: n, value, .. }
                    if n.name == name.name && is_undefined(value))
            })?;
            Some((name.name.as_str(), value, Some(bare)))
        }
        _ => None,
    }
}

// `if (tested === undefined) { target = value; }`; no target where only the value is left.
fn test<'b>(
    s: &'b Statement,
    changing: Changing<'_>,
) -> Option<(&'b Expression, Option<&'b str>, Expression)> {
    let Statement::If {
        condition,
        then_body,
        else_body,
    } = s
    else {
        return None;
    };
    // `!(tested !== undefined)`, printed the same.
    let (equal, wanted) = match condition {
        Expression::Unary {
            op: UnaryOp::Not,
            operand,
        } => (operand.as_ref(), BinaryOp::StrictNeq),
        e => (e, BinaryOp::StrictEq),
    };
    let Expression::Binary { op, left, right } = equal else {
        return None;
    };
    let (last, steps) = then_body.split_last()?;
    // `function f(a, b = o.x)` with `b` never read: only the default's read is left.
    if let (Statement::Expr(value), []) = (last, steps) {
        let default = *op == wanted && else_body.is_empty() && is_undefined(right);
        return default.then(|| (left.as_ref(), None, value.clone()));
    }
    let Statement::Assign {
        target: AssignTarget::Binding(Binding::Variable(target)),
        value,
    } = last
    else {
        return None;
    };
    if *op != wanted || !else_body.is_empty() || !is_undefined(right) {
        return None;
    }
    let value = default_steps::joined(steps, value, changing)?;
    Some((left, Some(target.name.as_str()), value))
}

pub(super) fn is_undefined(e: &Expression) -> bool {
    matches!(e, Expression::Value(Value::Constant(Constant::Undefined)))
}

pub(super) fn variable(e: &Expression) -> Option<&str> {
    match e {
        Expression::Value(Value::Binding(Binding::Variable(v))) => Some(v.name.as_str()),
        _ => None,
    }
}

fn is_param(e: &Expression, name: &str, index: usize) -> bool {
    variable(e) == Some(name)
        || matches!(e, Expression::Value(Value::Parameter(i)) if *i as usize == index)
}

// Whether any of the names, or the parameter, is named anywhere, written and in a nested
// function included.
pub(super) struct Uses<'a> {
    pub(super) names: &'a BTreeSet<String>,
    pub(super) index: usize,
    pub(super) free: &'a FreeNames<'a>,
    pub(super) found: bool,
}

impl<'b> Visitor<'b> for Uses<'_> {
    fn visit_expression(&mut self, e: &'b Expression) {
        self.found |= match e {
            Expression::Value(Value::Parameter(i)) => *i as usize == self.index,
            Expression::Function { id, .. } => self.free.any(id.0, self.names),
            e => variable(e).is_some_and(|v| self.names.contains(v)),
        };
        self.walk_expression(e);
    }
    fn visit_assign_target(&mut self, t: &'b AssignTarget) {
        self.found |= matches!(t, AssignTarget::Binding(Binding::Variable(v))
            if self.names.contains(&v.name));
        self.walk_assign_target(t);
    }
}

// Every name the body declares, at any depth.
pub(super) fn declared_in(body: &[Statement]) -> BTreeSet<String> {
    struct Names(BTreeSet<String>);
    impl<'b> Visitor<'b> for Names {
        fn visit_binding_def(&mut self, name: &'b str) {
            self.0.insert(name.to_string());
        }
        fn visit_statement(&mut self, s: &'b Statement) {
            if let Statement::Class { name, .. } = s {
                self.0.insert(name.to_string());
            }
            self.walk_statement(s);
        }
    }
    let mut names = Names(BTreeSet::new());
    body.iter().for_each(|s| names.visit_statement(s));
    names.0
}

// Whether a default can be evaluated in the parameter list as it was in the body.
fn reaches(
    value: &Expression,
    declared: &BTreeSet<String>,
    later: &BTreeSet<String>,
    index: usize,
    free: &FreeNames<'_>,
) -> bool {
    struct Reads<'a> {
        declared: &'a BTreeSet<String>,
        later: &'a BTreeSet<String>,
        index: usize,
        free: &'a FreeNames<'a>,
        ok: bool,
    }
    impl<'b> Visitor<'b> for Reads<'_> {
        fn visit_expression(&mut self, e: &'b Expression) {
            match e {
                Expression::Value(Value::Binding(Binding::Variable(v))) => {
                    self.ok &= !self.declared.contains(&v.name) && !self.later.contains(&v.name);
                }
                Expression::Value(Value::Binding(_)) => self.ok = false,
                Expression::Value(Value::Parameter(i)) => self.ok &= (*i as usize) < self.index,
                Expression::Yield { .. } | Expression::Await(_) => self.ok = false,
                // Any of the body's variables it captures is out of reach.
                Expression::Function { id, .. } => {
                    self.ok &= !self.free.any(id.0, self.declared);
                }
                _ => {}
            }
            self.walk_expression(e);
        }
    }
    let mut reads = Reads {
        declared,
        later,
        index,
        free,
        ok: true,
    };
    reads.visit_expression(value);
    reads.ok
}
