// Babel's `function f(a, b = 2)` is `function f(a) { var b = arguments.length > 1 &&
// arguments[1] !== undefined ? arguments[1] : 2; }`, so the header counts what the
// source's `length` does. A test at the top of the body is written as a parameter's
// (`let b = arg1; if (arg1 === undefined) { b = 2; }`), and `param_defaults::take`
// settles whether it can stand in the parameter list. The parameters have to go on
// where the header's stop, and the first of them has a default, or `length` changes.
// `arguments` keeps what was passed: a function with a default has no mapped one.
use super::default_steps::{self, is_literal};
use super::free_names::FreeNames;
use super::param_defaults::{self, is_undefined, variable, Defaults, Uses};
use crate::ir::{
    AssignTarget, BinaryOp, Binding, Constant, Expression, MutVisitor, PropertyKey, Statement,
    UnaryOp, Value, Var, VarKind, Visitor,
};
use crate::transforms::Changing;
use std::collections::{BTreeMap, BTreeSet};

struct Site {
    // The statements it is made of: the last holds the test.
    at: Vec<usize>,
    // The local that has the value, or none where the test stands in an expression.
    local: Option<String>,
    // None for `arguments.length > 2 ? arguments[2] : undefined`.
    value: Option<Expression>,
}

pub(super) fn take(
    params: &[String],
    counted: usize,
    body: &[Statement],
    free: &FreeNames<'_>,
    changing: Changing<'_>,
) -> Option<Defaults> {
    if params.len() != counted {
        return None;
    }
    let cleared = prepared(body);
    let (body, dropped) = (cleared.as_ref()).map_or((body, false), |(b, d)| (b.as_slice(), *d));
    defaults(params, counted, body, free, changing).or_else(|| {
        dropped.then(|| Defaults {
            patterns: BTreeMap::new(),
            params: params.iter().map(|p| (p.clone(), None)).collect(),
            body: body.to_vec(),
        })
    })
}

fn defaults(
    params: &[String],
    counted: usize,
    body: &[Statement],
    free: &FreeNames<'_>,
    changing: Changing<'_>,
) -> Option<Defaults> {
    let mut sites = find(body, changing);
    if sites.is_empty() {
        return None;
    }
    // Another holder of the object could store into it.
    let whole = body.iter().position(uses_whole).unwrap_or(body.len());
    sites.retain(|_, s| s.at.iter().all(|i| *i < whole));
    sites.get(&counted)?.value.as_ref()?;
    let all: Vec<usize> = sites.keys().copied().collect();
    (1..=all.len()).rev().find_map(|n| {
        let chosen: BTreeMap<usize, &Site> = all[..n].iter().map(|i| (*i, &sites[i])).collect();
        rewritten(params, counted, body, free, changing, &chosen)
    })
}

fn rewritten(
    params: &[String],
    counted: usize,
    body: &[Statement],
    free: &FreeNames<'_>,
    changing: Changing<'_>,
    sites: &BTreeMap<usize, &Site>,
) -> Option<Defaults> {
    let end = *sites.keys().next_back()? + 1;
    let mut params = params.to_vec();
    params.extend((counted..end).map(|i| format!("arg{i}")));
    // An `arg1` of the body's own.
    let added: BTreeSet<String> = params[counted..].iter().cloned().collect();
    if names_any(body, &added, free) {
        return None;
    }
    let read = |i: usize| Expression::Value(Value::Parameter(i as u32));
    let test = |i: usize, name: &str, value: &Expression| Statement::If {
        condition: Expression::Binary {
            op: BinaryOp::StrictEq,
            left: Box::new(read(i)),
            right: Box::new(Expression::constant(Constant::Undefined)),
        },
        then_body: vec![Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(Var::from(name.to_string()))),
            value: value.clone(),
        }],
        else_body: vec![],
    };
    let first_value = |i: usize, name: &str| Statement::Let {
        name: Var::from(name.to_string()),
        value: read(i),
        kind: VarKind::Let,
    };
    // What goes in place of each statement, and what goes to the top. When a literal
    // is made does not show, so its test goes as far up as the ones before it let it.
    let mut placed: BTreeMap<usize, Vec<Statement>> = BTreeMap::new();
    let mut gone: BTreeSet<usize> = BTreeSet::new();
    let mut top: Vec<Statement> = Vec::new();
    let mut after: Option<usize> = None;
    for (&i, site) in sites {
        let last = *site.at.last()?;
        let new = match (&site.local, &site.value) {
            (Some(name), Some(value)) => vec![first_value(i, name), test(i, name, value)],
            (Some(name), None) => vec![first_value(i, name)],
            (None, Some(value)) => vec![test(i, &params[i], value)],
            (None, None) => vec![],
        };
        if let Some(name) = &site.local {
            // Nothing before may see the local without its value.
            let one = BTreeSet::from([name.clone()]);
            let before: Vec<Statement> = (body[..last].iter().enumerate())
                .filter(|(at, _)| !site.at.contains(at))
                .map(|(_, s)| s.clone())
                .collect();
            if seen_early(&before, &one, free) {
                return None;
            }
            gone.extend(&site.at);
        }
        if site.value.as_ref().is_some_and(|v| !is_literal(v)) {
            if after.is_some_and(|a| a > last) {
                return None;
            }
            after = Some(last);
            placed.entry(last).or_default().extend(new);
        } else {
            match after {
                Some(a) => placed.entry(a).or_default().extend(new),
                None => top.extend(new),
            }
        }
    }
    let mut out = top;
    for (at, s) in body.iter().enumerate() {
        out.extend(placed.remove(&at).into_iter().flatten());
        if !gone.contains(&at) {
            out.push(s.clone());
        }
    }
    let mut plain = Reads(sites);
    plain.visit_statement_list(&mut out);
    let mut found = param_defaults::take(&params, counted, &out, free, changing)?;
    for (&i, site) in sites {
        if site.value.is_some() {
            found.params[i].1.as_ref()?;
        } else if let Some(name) = &site.local {
            // The parameter has the local's name, unless it is still read as itself.
            let at = found.body.iter().position(|s| {
                matches!(s, Statement::Let { name: n, value, .. }
                    if n.name == *name && *value == read(i))
            });
            if let Some(at) = at.filter(|_| found.params.iter().all(|(p, _)| p != name)) {
                found.body.remove(at);
                found.params[i].0 = name.clone();
            }
        }
    }
    Some(found)
}

// Whether any of these reads the names, or runs a function that does: one made here
// reads them only once it is called.
fn seen_early(body: &[Statement], names: &BTreeSet<String>, free: &FreeNames<'_>) -> bool {
    let mut made = false;
    body.iter().any(|s| {
        let value = match s {
            Statement::Let { value, .. } => value,
            s => match assigned(s) {
                Some((_, value)) => value,
                None => return made || names_any(std::slice::from_ref(s), names, free),
            },
        };
        if let Expression::Function { id, .. } = value {
            made |= free.any(id.0, names);
            return declares(std::slice::from_ref(s), names);
        }
        made && !matches!(value, Expression::Value(_))
            || names_any(std::slice::from_ref(s), names, free)
    })
}

// The body without the tests of a default nothing reads, whose value the bytecode no
// longer has; and `on = V; if (…) { on = arguments[0]; }`, `on` no local of the body, as
// the one value it is given. With whether it had the former; None when it has neither.
fn prepared(body: &[Statement]) -> Option<(Vec<Statement>, bool)> {
    let mut out: Vec<Statement> = Vec::with_capacity(body.len());
    let (mut changed, mut dropped) = (false, false);
    for s in body {
        let Statement::If {
            condition,
            then_body,
            else_body,
        } = s
        else {
            out.push(s.clone());
            continue;
        };
        let (i, has, not) = match (present(condition), absent(condition), longer(condition)) {
            (Some(i), ..) => (i, then_body, else_body),
            (_, Some(i), _) => (i, else_body, then_body),
            (_, _, Some(i)) => (i, then_body, else_body),
            _ => {
                out.push(s.clone());
                continue;
            }
        };
        if let ([Statement::Let { value, .. }], []) = (has.as_slice(), not.as_slice()) {
            if is_argument(value, i) {
                (changed, dropped) = (true, true);
                continue;
            }
        }
        match outer(&out, condition, i, has, not) {
            Some(whole) => {
                if not.is_empty() {
                    out.pop();
                }
                out.push(whole);
                changed = true;
            }
            None => out.push(s.clone()),
        }
    }
    changed.then_some((out, dropped))
}

fn outer(
    above: &[Statement],
    condition: &Expression,
    i: usize,
    has: &[Statement],
    not: &[Statement],
) -> Option<Statement> {
    let set = |list: &[Statement]| match list {
        [Statement::Assign {
            target: target @ AssignTarget::Binding(_),
            value,
        }] => Some((target.clone(), value.clone())),
        _ => None,
    };
    let (target, value) = set(has)?;
    let given = match not {
        [] => set(above.get(above.len().checked_sub(1)?..)?)?,
        not => set(not)?,
    };
    let local = matches!(&target, AssignTarget::Binding(Binding::Variable(v))
        if above.iter().any(|s| matches!(s, Statement::Let { name, .. } if name.name == v.name)));
    let whole = present(condition).is_some() || absent(condition).is_some();
    if local || !whole || given.0 != target || !is_argument(&value, i) || !is_literal(&given.1) {
        return None;
    }
    let (then_expr, else_expr) = match present(condition) {
        Some(_) => (value, given.1),
        None => (given.1, value),
    };
    Some(Statement::Assign {
        target,
        value: Expression::Conditional {
            condition: Box::new(condition.clone()),
            then_expr: Box::new(then_expr),
            else_expr: Box::new(else_expr),
        },
    })
}

// The first test of each argument at the top of the body.
fn find(body: &[Statement], changing: Changing<'_>) -> BTreeMap<usize, Site> {
    let mut sites: BTreeMap<usize, Site> = BTreeMap::new();
    for (at, s) in body.iter().enumerate() {
        if let Some((i, site)) = statement(body, at, s, changing) {
            sites.entry(i).or_insert(site);
            continue;
        }
        let mut inside = Inside {
            found: Vec::new(),
            loops: 0,
        };
        inside.visit_statement(s);
        // Any other is made where it stands, unless nothing before it there can tell.
        let other = |e: &Expression| either(e)?.1.filter(|v| !is_literal(v));
        let first = default_steps::first_in(s, &other, changing);
        inside.found.extend(first.and_then(either));
        for (i, value) in inside.found {
            let site = Site {
                at: vec![at],
                local: None,
                value,
            };
            match sites.entry(i) {
                std::collections::btree_map::Entry::Vacant(e) => {
                    e.insert(site);
                }
                // One object made at each: they would be the same one.
                std::collections::btree_map::Entry::Occupied(mut e) => {
                    let had = e.get_mut();
                    if had.local.is_none() && (had.value != site.value || !is_same(&had.value)) {
                        had.at.push(usize::MAX);
                    }
                }
            }
        }
    }
    sites
}

fn is_same(value: &Option<Expression>) -> bool {
    matches!(value, None | Some(Expression::Value(Value::Constant(_))))
}

// A statement that gives a local the argument, or its default.
fn statement(
    body: &[Statement],
    at: usize,
    s: &Statement,
    changing: Changing<'_>,
) -> Option<(usize, Site)> {
    // `let x;` further up.
    let bare = |name: &str| {
        body[..at].iter().position(|s| {
            matches!(s, Statement::Let { name: n, value, .. }
                if n.name == name && is_undefined(value))
        })
    };
    if let Statement::Let { name, value, .. } = s {
        let (i, value) = either(value)?;
        return Some((
            i,
            Site {
                at: vec![at],
                local: Some(name.name.clone()),
                value,
            },
        ));
    }
    if let Some((name, value)) = assigned(s) {
        let (i, value) = either(value)?;
        return Some((
            i,
            Site {
                at: vec![bare(name)?, at],
                local: Some(name.to_string()),
                value,
            },
        ));
    }
    let Statement::If {
        condition,
        then_body,
        else_body,
    } = s
    else {
        return None;
    };
    let (i, has, not) = if let Some(i) = present(condition) {
        (i, then_body, else_body)
    } else if let Some(i) = absent(condition) {
        (i, else_body, then_body)
    } else {
        // `let x; if (arguments.length > 2) { x = arguments[2]; }`
        let i = longer(condition).filter(|_| else_body.is_empty())?;
        let [one] = then_body.as_slice() else {
            return None;
        };
        let (name, value) = assigned(one)?;
        let site = Site {
            at: vec![bare(name)?, at],
            local: Some(name.to_string()),
            value: None,
        };
        return is_argument(value, i).then_some((i, site));
    };
    let [one] = has.as_slice() else { return None };
    let (name, value) = assigned(one)?;
    if !is_argument(value, i) {
        return None;
    }
    let (mut at_first, value) = match not.as_slice() {
        // `let x = 2; if (…) { x = arguments[1]; }`, or `let x; x = 2; if (…) …`.
        [] => {
            let (from, value) = (body[..at].iter().enumerate().rev()).find_map(|(j, s)| {
                let value = match s {
                    Statement::Let { name: n, value, .. } if n.name == name => value,
                    s => assigned(s).filter(|(n, _)| *n == name)?.1,
                };
                Some((j, value))
            })?;
            // Read where the test is, a literal is the same.
            if from + 1 != at && !is_literal(value) || value.has_side_effects() {
                return None;
            }
            let declared = match &body[from] {
                Statement::Let { .. } => vec![],
                _ => vec![bare(name)?],
            };
            ([declared, vec![from]].concat(), value.clone())
        }
        [one] => {
            let (n, value) = assigned(one).filter(|(n, _)| *n == name)?;
            (vec![bare(n)?], value.clone())
        }
        // `const s = a.size || L; x = mod.make(s);`
        [steps @ .., one] => {
            let (_, last) = assigned(one).filter(|(n, _)| *n == name)?;
            (
                vec![bare(name)?],
                default_steps::joined(steps, last, changing)?,
            )
        }
    };
    at_first.push(at);
    let site = Site {
        at: at_first,
        local: Some(name.to_string()),
        value: Some(value),
    };
    Some((i, site))
}

fn assigned(s: &Statement) -> Option<(&str, &Expression)> {
    match s {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(name)),
            value,
        } => Some((name.name.as_str(), value)),
        _ => None,
    }
}

// `arguments.length > 1 && arguments[1] !== undefined ? arguments[1] : V`, or
// `arguments.length > 1 ? arguments[1] : undefined`.
fn either(e: &Expression) -> Option<(usize, Option<Expression>)> {
    let Expression::Conditional {
        condition,
        then_expr,
        else_expr,
    } = e
    else {
        return None;
    };
    let (i, has, not, whole) = if let Some(i) = present(condition) {
        (i, then_expr, else_expr, true)
    } else if let Some(i) = absent(condition) {
        (i, else_expr, then_expr, true)
    } else if let Some(i) = longer(condition) {
        (i, then_expr, else_expr, false)
    } else {
        (shorter(condition)?, else_expr, then_expr, false)
    };
    if !is_argument(has, i) || !whole && !is_undefined(not) {
        return None;
    }
    Some((i, whole.then(|| not.as_ref().clone())))
}

fn present(e: &Expression) -> Option<usize> {
    if let Some(e) = negated(e) {
        return absent(e);
    }
    let (left, right) = joined(e, true)?;
    let i = longer(left)?;
    let given = compared(right, BinaryOp::StrictNeq, i)
        || negated(right).is_some_and(|r| compared(r, BinaryOp::StrictEq, i));
    given.then_some(i)
}

fn absent(e: &Expression) -> Option<usize> {
    if let Some(e) = negated(e) {
        return present(e);
    }
    let (left, right) = joined(e, false)?;
    let i = shorter(left)?;
    let given = compared(right, BinaryOp::StrictEq, i)
        || negated(right).is_some_and(|r| compared(r, BinaryOp::StrictNeq, i));
    given.then_some(i)
}

fn negated(e: &Expression) -> Option<&Expression> {
    match e {
        Expression::Unary {
            op: UnaryOp::Not,
            operand,
        } => Some(operand),
        _ => None,
    }
}

fn joined(e: &Expression, and: bool) -> Option<(&Expression, &Expression)> {
    match e {
        Expression::Binary { op, left, right } => {
            let is = if and {
                matches!(op, BinaryOp::LogicalAnd | BinaryOp::And)
            } else {
                matches!(op, BinaryOp::LogicalOr | BinaryOp::Or)
            };
            is.then_some((left.as_ref(), right.as_ref()))
        }
        _ => None,
    }
}

// `arguments[i] === undefined`
fn compared(e: &Expression, wanted: BinaryOp, i: usize) -> bool {
    matches!(e, Expression::Binary { op, left, right } if *op == wanted
        && (is_argument(left, i) && is_undefined(right)
            || is_argument(right, i) && is_undefined(left)))
}

// `arguments.length > i`
fn longer(e: &Expression) -> Option<usize> {
    if let Some(e) = negated(e) {
        return shorter(e);
    }
    length_against(e, BinaryOp::Gt, BinaryOp::Lt)
}

// `arguments.length <= i`
fn shorter(e: &Expression) -> Option<usize> {
    if let Some(e) = negated(e) {
        return longer(e);
    }
    length_against(e, BinaryOp::Le, BinaryOp::Ge)
}

fn length_against(e: &Expression, first: BinaryOp, second: BinaryOp) -> Option<usize> {
    match e {
        Expression::Binary { op, left, right } if *op == first && is_length(left) => index(right),
        Expression::Binary { op, left, right } if *op == second && is_length(right) => index(left),
        _ => None,
    }
}

fn is_arguments(e: &Expression) -> bool {
    matches!(e, Expression::Value(Value::Arguments)) || variable(e) == Some("arguments")
}

fn is_length(e: &Expression) -> bool {
    matches!(e, Expression::Member { object, property: PropertyKey::Ident(p), .. }
        if p == "length" && is_arguments(object))
}

fn is_argument(e: &Expression, i: usize) -> bool {
    match e {
        Expression::Member {
            object, property, ..
        } if is_arguments(object) => match property {
            PropertyKey::Index(n) => *n == i as i64,
            PropertyKey::Computed(k) => index(k) == Some(i),
            _ => false,
        },
        _ => false,
    }
}

fn index(e: &Expression) -> Option<usize> {
    match e {
        Expression::Value(Value::Constant(Constant::Integer(n))) => usize::try_from(*n).ok(),
        Expression::Value(Value::Constant(Constant::Number(n)))
            if n.fract() == 0.0 && (0.0..256.0).contains(n) =>
        {
            Some(*n as usize)
        }
        _ => None,
    }
}

// Uses in an expression, outside a loop: `(… ? arguments[1] : {}).name`. Only a
// literal can be made elsewhere.
struct Inside {
    found: Vec<(usize, Option<Expression>)>,
    loops: usize,
}

impl<'b> Visitor<'b> for Inside {
    fn visit_statement(&mut self, s: &'b Statement) {
        let is_loop = matches!(
            s,
            Statement::While { .. }
                | Statement::DoWhile { .. }
                | Statement::For { .. }
                | Statement::ForOf { .. }
                | Statement::ForIn { .. }
        );
        self.loops += usize::from(is_loop);
        self.walk_statement(s);
        self.loops -= usize::from(is_loop);
    }
    fn visit_expression(&mut self, e: &'b Expression) {
        if let Some((i, value)) = either(e) {
            if self.loops == 0 && value.as_ref().is_none_or(is_literal) {
                self.found.push((i, value));
                return;
            }
        }
        self.walk_expression(e);
    }
}

// Reads each chosen test left in an expression as the parameter.
struct Reads<'a>(&'a BTreeMap<usize, &'a Site>);

impl MutVisitor for Reads<'_> {
    fn visit_expression(&mut self, e: &mut Expression) {
        if let Some((i, value)) = either(e) {
            if (self.0.get(&i)).is_some_and(|s| s.local.is_none() && s.value == value) {
                *e = Expression::Value(Value::Parameter(i as u32));
                return;
            }
        }
        self.walk_expression(e);
    }
}

fn names_any(body: &[Statement], names: &BTreeSet<String>, free: &FreeNames<'_>) -> bool {
    let mut uses = Uses {
        names,
        index: usize::MAX,
        free,
        found: false,
    };
    body.iter().for_each(|s| uses.visit_statement(s));
    uses.found || declares(body, names)
}

fn declares(body: &[Statement], names: &BTreeSet<String>) -> bool {
    param_defaults::declared_in(body)
        .iter()
        .any(|n| names.contains(n))
}

// Whether a statement does anything with `arguments` but read its length or one of it.
fn uses_whole(s: &Statement) -> bool {
    struct Whole(bool);
    impl<'b> Visitor<'b> for Whole {
        fn visit_expression(&mut self, e: &'b Expression) {
            match e {
                Expression::Member {
                    object, property, ..
                } if is_arguments(object) => {
                    if let Some(k) = property.computed() {
                        self.visit_expression(k);
                    }
                }
                e => {
                    self.0 |= is_arguments(e);
                    self.walk_expression(e);
                }
            }
        }
        // `arguments[1] = x`, and `arguments[i]++`.
        fn visit_assign_target(&mut self, t: &'b AssignTarget) {
            self.0 |= match t {
                AssignTarget::Member { object, .. } | AssignTarget::Index { object, .. } => {
                    is_arguments(object)
                }
                _ => false,
            };
            self.walk_assign_target(t);
        }
    }
    let mut whole = Whole(false);
    whole.visit_statement(s);
    whole.0
}
