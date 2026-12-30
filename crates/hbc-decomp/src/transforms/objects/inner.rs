// A literal made for the one value that reads it, in a literal still being filled:
//
//   obj = { title: t("a"), prompt: null };
//   obj2 = { count: n };
//   obj.prompt = t("b", obj2);
//
// `obj.prompt` cannot go up into `obj` (it reads `obj2`, made after it), and `obj` cannot
// come down (its call would pass the read of `n`), so it prints with a placeholder. The
// source had `obj2` where it is read: put there, the store follows the literal and folds.
//
// Only the literal right before the store goes, so it passes nothing but what the store
// runs before it reads it, which the inliners' rule allows or not (`mark_written_out`).

use super::sink::{fill_value, key_of, literal_def, obj_key, Key, Kind, Obj};
use crate::ir::{
    map_nested_bodies_mut, AssignTarget, Binding, Expression, MutVisitor, Statement, Value, Visitor,
};
use crate::transforms::inline::eval_order::{self, mark_written_out, Changing, Place};
use std::collections::HashMap;

// Whether any literal went.
pub fn put_literals_in_fills(statements: &mut Vec<Statement>, changing: Changing<'_>) -> bool {
    let mut open = Open(false);
    open.list(statements);
    if !open.0 {
        return false;
    }
    let mut counts = Counts::default();
    for s in statements.iter() {
        counts.visit_statement(s);
    }
    in_list(statements, &counts, changing)
}

fn in_list(list: &mut Vec<Statement>, counts: &Counts, changing: Changing<'_>) -> bool {
    let mut any = false;
    for s in list.iter_mut() {
        map_nested_bodies_mut(s, |mut b| {
            any |= in_list(&mut b, counts, changing);
            b
        });
    }
    let mut open: Vec<(Obj, Kind)> = Vec::new();
    let mut out: Vec<Statement> = Vec::with_capacity(list.len());
    for mut s in std::mem::take(list) {
        if let Some(found) = literal_def(&s) {
            open.retain(|(o, _)| *o != found.0);
            open.push(found);
        } else if let Some(filled) = (open.iter())
            .find(|(o, kind)| fill_value(&s, o, *kind).is_some())
            .map(|(o, _)| obj_key(o))
        {
            while let Some(literal) = out.last().and_then(|made| {
                let (b, literal) = made_once(made, counts)?;
                (key_of(b) != filled && stays_in_order(&s, b, literal, changing))
                    .then(|| (key_of(b), literal.clone()))
            }) {
                let mut put = Put(Some(literal));
                put.visit_statement(&mut s);
                debug_assert!(put.0.is_none());
                out.pop();
                any = true;
            }
        }
        out.push(s);
    }
    *list = out;
    any
}

// The binding a statement sets to a whole literal, where that is its one write, and one
// other statement reads it, once.
fn made_once<'a>(stmt: &'a Statement, counts: &Counts) -> Option<(&'a Binding, &'a Expression)> {
    let Statement::Assign {
        target: AssignTarget::Binding(b),
        value,
    } = stmt
    else {
        return None;
    };
    let own = match b {
        Binding::Register(_) => true,
        Binding::Variable(v) => v.slot.is_none(),
        Binding::ClosureVar { .. } => false,
    };
    (own && is_whole(value) && counts.0.get(&key_of(b)) == Some(&(1, 1))).then_some((b, value))
}

// A `{ key, value }` stays: the list of a Babel class's methods is read by its entries.
fn is_whole(value: &Expression) -> bool {
    match value {
        Expression::Object { properties } => {
            let has = |name: &str| properties.iter().any(|p| p.key.is_named(name));
            !properties.is_empty() && !(has("key") && (has("value") || has("get") || has("set")))
        }
        Expression::Array { elements } => {
            !elements.is_empty() && elements.iter().all(Option::is_some)
        }
        _ => false,
    }
}

fn stays_in_order(
    stmt: &Statement,
    b: &Binding,
    literal: &Expression,
    changing: Changing<'_>,
) -> bool {
    let key = match b {
        Binding::Register(r) => eval_order::Key::Register(*r),
        Binding::Variable(v) => eval_order::Key::Name(&v.name),
        Binding::ClosureVar { .. } => return false,
    };
    let mut read = Counts::default();
    read.visit_statement(stmt);
    if read.0.get(&key_of(b)) != Some(&(1, 0)) {
        return false;
    }
    let mut out = [false];
    mark_written_out(
        stmt,
        &[(key, literal)],
        Place::default(),
        changing,
        &mut out,
    );
    !out[0]
}

struct Put(Option<(Key, Expression)>);

impl MutVisitor for Put {
    fn visit_expression(&mut self, e: &mut Expression) {
        if let Expression::Value(Value::Binding(b)) = e {
            if self.0.as_ref().is_some_and(|(k, _)| *k == key_of(b)) {
                if let Some((_, literal)) = self.0.take() {
                    *e = literal;
                }
                return;
            }
        }
        self.walk_expression(e);
    }
}

// How often each binding is read, and written.
#[derive(Default)]
struct Counts(HashMap<Key, (usize, usize)>);

impl<'a> Visitor<'a> for Counts {
    fn visit_expression(&mut self, e: &'a Expression) {
        if let Expression::Value(Value::Binding(b)) = e {
            self.0.entry(key_of(b)).or_default().0 += 1;
        }
        self.walk_expression(e);
    }
    fn visit_assign_target(&mut self, t: &'a AssignTarget) {
        if let AssignTarget::Binding(b) = t {
            self.0.entry(key_of(b)).or_default().1 += 1;
        }
        self.walk_assign_target(t);
    }
    fn visit_binding_def(&mut self, name: &'a str) {
        self.0.entry(Key::Name(name.to_string())).or_default().1 += 1;
    }
}

// Whether a literal still waits for a value, anywhere in the list: most bodies have none.
struct Open(bool);

impl Open {
    fn list(&mut self, list: &[Statement]) {
        for s in list {
            self.visit_statement(s);
        }
    }
}

impl<'a> Visitor<'a> for Open {
    fn visit_statement(&mut self, s: &'a Statement) {
        self.0 = self.0 || literal_def(s).is_some();
        if !self.0 {
            self.walk_statement(s);
        }
    }
    fn visit_expression(&mut self, _: &'a Expression) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{Constant, ObjectProperty, PropertyKey};

    fn reg(r: u32) -> Expression {
        Expression::Value(Value::Binding(Binding::Register(r)))
    }
    fn object(properties: Vec<(&str, Expression)>) -> Expression {
        Expression::Object {
            properties: (properties.into_iter())
                .map(|(key, value)| ObjectProperty {
                    key: PropertyKey::Ident(key.into()),
                    value,
                })
                .collect(),
        }
    }
    // `r1 = { p: null }; r2 = <literal>; r1.p = <value>`
    fn list(literal: Expression, value: Expression) -> Vec<Statement> {
        let null = Expression::Value(Value::Constant(Constant::Null));
        vec![
            Statement::assign_reg(1, object(vec![("p", null)])),
            Statement::assign_reg(2, literal),
            Statement::Assign {
                target: AssignTarget::Member {
                    object: reg(1),
                    property: "p".into(),
                },
                value,
            },
        ]
    }
    fn put(mut stmts: Vec<Statement>) -> Option<String> {
        put_literals_in_fills(&mut stmts, &|_| true).then(|| stmts[1].to_string())
    }

    #[test]
    fn a_literal_goes_where_the_store_reads_it() {
        let call = Expression::call(reg(8), vec![reg(2)]);
        let want = Expression::call(reg(8), vec![object(vec![("a", reg(5))])]);
        let mut out = list(object(vec![("a", reg(5))]), call);
        assert!(put_literals_in_fills(&mut out, &|_| true));
        assert_eq!(out.len(), 2);
        assert!(matches!(&out[1], Statement::Assign { value, .. } if *value == want));
    }

    #[test]
    fn one_read_twice_or_after_a_call_it_cannot_pass_stays() {
        let twice = Expression::call(reg(8), vec![reg(2), reg(2)]);
        assert_eq!(put(list(object(vec![("a", reg(5))]), twice)), None);
        // `{ a: r5.x }` would read `x` after `r7()`.
        let read = object(vec![("a", Expression::member(reg(5), "x"))]);
        let first = Expression::call(reg(7), vec![]);
        let later = Expression::call(reg(8), vec![first, reg(2)]);
        assert_eq!(put(list(read, later)), None);
    }

    // The entry of a class's method list.
    #[test]
    fn a_key_and_value_stays() {
        let entry = object(vec![("key", reg(5)), ("value", reg(6))]);
        assert_eq!(put(list(entry, reg(2))), None);
    }
}
