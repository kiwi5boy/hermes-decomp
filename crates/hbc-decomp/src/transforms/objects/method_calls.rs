// A method read off its object before the arguments were made, back in its call:
//
//   post = http.post;
//   request = { url: urlOf(id) };
//   post.call(http, request);
//
// is `http.post({ url: urlOf(id) })`. The bytecode reads `post` first, as the call does, but
// the inliners keep a literal on its own line, and the read may not pass the call in it. With
// the values that hold the read up put where the call reads them, each in its turn, nothing
// changes places, and the read goes down to its call.
//
// A value that holds nothing up keeps its line. Nothing is done unless the whole of it can be.
//
// A module the factory itself loads, `x = require(5)`, prints as an import, at the top: it
// keeps its line too, and is in nothing's way.

use super::inner::{made_once, stays_in_order, Counts, Put};
use super::sink::{key_of, Key};
use crate::analysis::metro::registry::FactoryRoles;
use crate::ir::{
    map_nested_bodies_mut, AssignTarget, Binding, Constant, Expression, MutVisitor, PropertyKey,
    Statement, Value, Visitor,
};
use crate::transforms::inline::eval_order::{nature_of, Changing};

// How far below the read its call is looked for.
const REACH: usize = 64;

// Whether any method went back. `factory`: the statements are a module's own.
pub fn put_methods_back(
    statements: &mut Vec<Statement>,
    factory: bool,
    changing: Changing<'_>,
) -> bool {
    let mut any = Any(false);
    statements.iter().for_each(|s| any.visit_statement(s));
    if !any.0 {
        return false;
    }
    let mut counts = Counts::default();
    statements.iter().for_each(|s| counts.visit_statement(s));
    in_list(statements, factory, &counts, changing)
}

fn in_list(
    list: &mut Vec<Statement>,
    factory: bool,
    counts: &Counts,
    changing: Changing<'_>,
) -> bool {
    let mut any = false;
    for s in list.iter_mut() {
        map_nested_bodies_mut(s, |mut b| {
            any |= in_list(&mut b, false, counts, changing);
            b
        });
    }
    // From the end, so a call that is an argument of another is whole when that is looked at.
    let mut i = list.len();
    while i > 0 {
        i -= 1;
        let Some((f, read)) = method_read(&list[i], counts) else {
            continue;
        };
        let (f, read) = (f.clone(), read.clone());
        let below = &list[i + 1..list.len().min(i + 1 + REACH)];
        let Some(at) = (below.iter()).position(|s| !matches!(made(s), Some(m) if !m.reads(&f)))
        else {
            continue;
        };
        let (between, call) = (&below[..at], &below[at]);
        if !calls_method(call, &f, &read) {
            continue;
        }
        let new = [false, true]
            .into_iter()
            .find_map(|all| fold(between, call, (&f, &read), all, factory, counts, changing));
        if let Some(new) = new {
            list.splice(i..=i + 1 + at, new);
            any = true;
        }
    }
    any
}

// `f = o.p`, the one write of `f`, which is read once.
fn method_read<'a>(stmt: &'a Statement, counts: &Counts) -> Option<(&'a Binding, &'a Expression)> {
    let (f, value) = made_once(stmt, counts)?;
    matches!(value, Expression::Member { object, property: PropertyKey::Ident(_), optional: false }
        if is_plain(object))
    .then_some((f, value))
}

// A binding, a constant or a chain of names read off one: the same read twice.
fn is_plain(e: &Expression) -> bool {
    match e {
        Expression::Value(_) => true,
        Expression::Member {
            object,
            property: PropertyKey::Ident(_),
            optional: false,
        } => is_plain(object),
        _ => false,
    }
}

struct Made<'a>(&'a Binding, &'a Expression);

// `x = require(5)`, `x = require(5).default`
fn is_load(stmt: &Statement) -> bool {
    let Some(Made(_, mut value)) = made(stmt) else {
        return false;
    };
    if let Expression::Member {
        object, property, ..
    } = value
    {
        if property.is_named("default") {
            value = object;
        }
    }
    matches!(value, Expression::Call { callee, arguments }
        if matches!(arguments.as_slice(),
                [Expression::Value(Value::Constant(Constant::Integer(_)))])
            && matches!(callee.as_ref(), Expression::Value(Value::Binding(Binding::Variable(v)))
                if FactoryRoles::loader_kind(&v.name).is_some()))
}

// `x = value`, all that may stand between the read and the call.
fn made(stmt: &Statement) -> Option<Made<'_>> {
    match stmt {
        Statement::Assign {
            target: AssignTarget::Binding(b @ (Binding::Variable(_) | Binding::Register(_))),
            value,
        } if !matches!(b, Binding::Variable(v) if v.slot.is_some()) => Some(Made(b, value)),
        _ => None,
    }
}

impl Made<'_> {
    fn reads(&self, b: &Binding) -> bool {
        reads_in(self.1, &key_of(b)) > 0
    }
}

fn reads_in(e: &Expression, key: &Key) -> usize {
    let mut counts = Counts::default();
    counts.visit_expression(e);
    counts.0.get(key).map_or(0, |c| c.0)
}

// What a statement runs once, before any body it has.
fn head(stmt: &Statement) -> Option<Statement> {
    match stmt {
        Statement::Assign { .. }
        | Statement::Expr(_)
        | Statement::Return(Some(_))
        | Statement::Throw(_) => Some(stmt.clone()),
        Statement::If { condition: e, .. }
        | Statement::Switch {
            discriminant: e, ..
        } => Some(Statement::Expr(e.clone())),
        _ => None,
    }
}

fn set_head(stmt: &Statement, head: Statement) -> Statement {
    let mut new = stmt.clone();
    match (&mut new, head) {
        (
            Statement::If { condition: e, .. }
            | Statement::Switch {
                discriminant: e, ..
            },
            Statement::Expr(value),
        ) => *e = value,
        (new, head) => *new = head,
    }
    new
}

// `f.call(o, …)` for the `f` that is `o.p`.
fn is_its_call(e: &Expression, f: &Binding, read: &Expression) -> bool {
    let (Expression::Call { callee, arguments }, Expression::Member { object, .. }) = (e, read)
    else {
        return false;
    };
    matches!(callee.as_ref(), Expression::Member { object: m, property, .. }
        if property.is_named("call")
            && matches!(m.as_ref(), Expression::Value(Value::Binding(b)) if b == f))
        && arguments.first() == Some(object.as_ref())
}

fn calls_method(stmt: &Statement, f: &Binding, read: &Expression) -> bool {
    struct Calls<'b>(&'b Binding, &'b Expression, bool);
    impl<'a> Visitor<'a> for Calls<'_> {
        fn visit_expression(&mut self, e: &'a Expression) {
            self.2 = self.2 || is_its_call(e, self.0, self.1);
            if !self.2 {
                self.walk_expression(e);
            }
        }
    }
    let mut calls = Calls(f, read, false);
    if let Some(head) = head(stmt) {
        calls.visit_statement(&head);
    }
    calls.2
}

// The statements from the read to the call, the method in its call; `all` puts every value
// there that may go, not only those the read may not pass.
fn fold(
    between: &[Statement],
    call: &Statement,
    (f, read): (&Binding, &Expression),
    all: bool,
    factory: bool,
    counts: &Counts,
    changing: Changing<'_>,
) -> Option<Vec<Statement>> {
    let reading = nature_of(read, changing);
    let mut head = head(call)?;
    if sets_what_is_read(between, &head, read) {
        return None;
    }
    let mut kept: Vec<&Statement> = Vec::new();
    // Each value passes what stayed below it, and in the call what runs before it is read.
    let passes = |value: &Expression, kept: &[&Statement]| {
        let n = nature_of(value, changing);
        kept.iter().all(|s| {
            made(s).is_some_and(|m| {
                (factory && is_load(s) || n.swaps_with(nature_of(m.1, changing)))
                    && reads_in(value, &key_of(m.0)) == 0
            })
        })
    };
    for s in between.iter().rev() {
        let m = made(s)?;
        if factory && is_load(s) {
            kept.push(s);
            continue;
        }
        let holds_up = !reading.swaps_with(nature_of(m.1, changing));
        if (all || holds_up)
            && made_once(s, counts).is_some()
            && (m.1.jsx_tag_text().is_some() || !is_tag_in(&head, m.0))
            && passes(m.1, &kept)
            && stays_in_order(&head, m.0, m.1, changing)
        {
            Put(Some((key_of(m.0), m.1.clone()))).visit_statement(&mut head);
        } else if holds_up {
            return None;
        } else {
            kept.push(s);
        }
    }
    if !passes(read, &kept) || !stays_in_order(&head, f, read, changing) {
        return None;
    }
    Back(f, read).visit_statement(&mut head);
    let mut new: Vec<Statement> = kept.into_iter().rev().cloned().collect();
    new.push(set_head(call, head));
    Some(new)
}

// Whether an element's tag reads it: `<x.Row />`. Only a name or a path can be written there.
fn is_tag_in(head: &Statement, b: &Binding) -> bool {
    struct Tags(Key, bool);
    impl<'a> Visitor<'a> for Tags {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::JSXElement { tag, .. } = e {
                self.1 |= reads_in(tag, &self.0) > 0;
            }
            self.walk_expression(e);
        }
    }
    let mut tags = Tags(key_of(b), false);
    tags.visit_statement(head);
    tags.1
}

// Whether an assignment inside one of the values, or before the call, sets a variable that
// the read or a value reads: the order rule asks about objects and captured variables only.
fn sets_what_is_read(between: &[Statement], head: &Statement, read: &Expression) -> bool {
    struct Sets(Vec<Key>);
    impl<'a> Visitor<'a> for Sets {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Assignment { target, .. } = e {
                let mut set = Counts::default();
                set.visit_assign_target(target);
                self.0
                    .extend(set.0.into_iter().filter(|(_, n)| n.1 > 0).map(|(k, _)| k));
            }
            self.walk_expression(e);
        }
    }
    let mut sets = Sets(Vec::new());
    between.iter().for_each(|s| sets.visit_statement(s));
    sets.visit_statement(head);
    !sets.0.is_empty() && {
        let mut reads = Counts::default();
        between.iter().for_each(|s| reads.visit_statement(s));
        reads.visit_expression(read);
        sets.0
            .iter()
            .any(|k| reads.0.get(k).is_some_and(|n| n.0 > 0))
    }
}

struct Back<'b>(&'b Binding, &'b Expression);

impl MutVisitor for Back<'_> {
    fn visit_expression(&mut self, e: &mut Expression) {
        if is_its_call(e, self.0, self.1) {
            if let Expression::Call { callee, arguments } = e {
                **callee = self.1.clone();
                arguments.remove(0);
            }
            return;
        }
        self.walk_expression(e);
    }
}

// Whether a method is called with `.call` anywhere: most bodies have none.
struct Any(bool);

impl<'a> Visitor<'a> for Any {
    fn visit_expression(&mut self, e: &'a Expression) {
        self.0 = self.0
            || matches!(e, Expression::Call { callee, .. }
                if matches!(callee.as_ref(), Expression::Member { object, property, .. }
                    if property.is_named("call")
                        && matches!(object.as_ref(), Expression::Value(Value::Binding(_)))));
        if !self.0 {
            self.walk_expression(e);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(n: &str) -> Expression {
        Expression::Value(Value::Binding(Binding::Variable(n.into())))
    }
    fn set(n: &str, value: Expression) -> Statement {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(n.into())),
            value,
        }
    }
    fn call(f: &str, arguments: Vec<Expression>) -> Expression {
        Expression::call(name(f), arguments)
    }
    fn array(elements: Vec<Expression>) -> Expression {
        Expression::Array {
            elements: elements.into_iter().map(Some).collect(),
        }
    }
    fn dot_call(f: &str, mut arguments: Vec<Expression>) -> Expression {
        arguments.insert(0, name("o"));
        Expression::call(Expression::member(name(f), "call"), arguments)
    }
    fn method(arguments: Vec<Expression>) -> Expression {
        Expression::call(Expression::member(name("o"), "m"), arguments)
    }
    // `f = o.m; <between>; return f.call(o, …)`
    fn back(between: Vec<Statement>, arguments: Vec<Expression>) -> Option<Vec<Statement>> {
        let mut stmts = vec![set("f", Expression::member(name("o"), "m"))];
        stmts.extend(between);
        stmts.push(Statement::Return(Some(dot_call("f", arguments))));
        put_methods_back(&mut stmts, false, &|_| true).then_some(stmts)
    }

    #[test]
    fn a_value_that_holds_the_read_up_goes_into_the_call() {
        let made = vec![set("xs", array(vec![call("g", vec![])]))];
        let want = method(vec![array(vec![call("g", vec![])])]);
        assert_eq!(
            back(made, vec![name("xs")]),
            Some(vec![Statement::Return(Some(want))])
        );
    }

    #[test]
    fn one_that_does_not_keeps_its_line() {
        let xs = set("xs", array(vec![name("a")]));
        let want = vec![
            xs.clone(),
            Statement::Return(Some(method(vec![name("xs")]))),
        ];
        assert_eq!(back(vec![xs], vec![name("xs")]), Some(want));
    }

    #[test]
    fn values_read_in_another_order_or_twice_stay() {
        let two = || vec![set("a", call("g", vec![])), set("b", call("h", vec![]))];
        assert!(back(two(), vec![name("a"), name("b")]).is_some());
        assert_eq!(back(two(), vec![name("b"), name("a")]), None);
        let one = vec![set("a", call("g", vec![]))];
        assert_eq!(back(one, vec![name("a"), name("a")]), None);
    }

    #[test]
    fn a_method_of_another_object_or_one_a_statement_runs_over_stays() {
        let mut stmts = vec![
            set("f", Expression::member(name("p"), "m")),
            Statement::Expr(dot_call("f", vec![])),
        ];
        assert!(!put_methods_back(&mut stmts, false, &|_| true));
        let mut stmts = vec![
            set("f", Expression::member(name("o"), "m")),
            Statement::Expr(call("g", vec![])),
            Statement::Expr(dot_call("f", vec![])),
        ];
        assert!(!put_methods_back(&mut stmts, false, &|_| true));
    }

    // `x = g().Blur; o.m(<x />)`: a call cannot be a tag, and would print as
    // `React.createElement`, which nothing declares.
    #[test]
    fn one_a_tag_is_read_from_keeps_its_line() {
        let element = |tag| Expression::JSXElement {
            tag: Box::new(tag),
            attributes: Vec::new(),
            children: Vec::new(),
        };
        let member = |object| Expression::Member {
            object: Box::new(object),
            property: PropertyKey::Ident("Blur".into()),
            optional: false,
        };
        let held_up = vec![set("Tag", member(call("g", Vec::new())))];
        assert!(back(held_up, vec![element(name("Tag"))]).is_none());
    }

    #[test]
    fn a_module_the_factory_loads_keeps_its_line() {
        let five = Expression::Value(Value::Constant(Constant::Integer(5)));
        let stmts = || {
            vec![
                set("f", Expression::member(name("o"), "m")),
                set("x", call("require", vec![five.clone()])),
                Statement::Expr(dot_call("f", vec![name("x")])),
            ]
        };
        let mut own = stmts();
        assert!(put_methods_back(&mut own, true, &|_| true));
        assert_eq!(own[0], stmts()[1]);
        assert_eq!(own[1], Statement::Expr(method(vec![name("x")])));
        let mut other = stmts();
        assert!(put_methods_back(&mut other, false, &|_| true));
        assert_eq!(other.len(), 1);
    }

    #[test]
    fn one_whose_object_an_argument_sets_stays() {
        let sets = Expression::Assignment {
            target: Box::new(AssignTarget::Binding(Binding::Variable("o".into()))),
            value: Box::new(call("g", vec![])),
        };
        assert_eq!(back(vec![], vec![sets]), None);
    }

    #[test]
    fn a_call_inside_a_call_goes_back_with_it() {
        // `f = o.m; k = o.n; x = k.call(o, g()); return f.call(o, x)`
        let between = vec![
            set("k", Expression::member(name("o"), "n")),
            set("x", dot_call("k", vec![call("g", vec![])])),
        ];
        let inner = Expression::call(Expression::member(name("o"), "n"), vec![call("g", vec![])]);
        assert_eq!(
            back(between, vec![name("x")]),
            Some(vec![Statement::Return(Some(method(vec![inner])))])
        );
    }
}
