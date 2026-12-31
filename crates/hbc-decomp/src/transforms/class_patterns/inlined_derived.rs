// `new C(...)` of a subclass that hermesc inlined, where nothing private marks
// the place (`inlined_new` finds those by their guard):
//
//   items = [{ no: 1 }];                       // C's work before `super`
//   o = Reflect.construct(Object.getPrototypeOf(C), ["Stamp", items], C);
//   o.label = "wide";                          // C's work after it
//
// The class is the one `C` names there. The site is `new C(args)` only if all
// of C's constructor is there, around the `super` call and in order: with a
// statement left over, `new C()` would run it twice. None of the copy's locals
// may be read outside the copy.

use std::collections::HashSet;

use crate::ir::{Binding, Expression, Statement, Value};

use super::inlined_new::{
    count_reads, definition, definition_value_mut, method_call, nested, nested_mut,
    reads_arguments, throws_type_error, Ctor, Unifier, NOT_A_FUNCTION,
};

// How many statements before the `super` call are tried as the constructor's.
const MOST_BEFORE: usize = 12;

pub(super) fn restore(function: u32, body: &mut Vec<Statement>, ctors: &[Ctor]) {
    let mut places = Vec::new();
    collect(body, &mut vec![], &mut places);
    // From the last: an edit moves only what comes after it in its list.
    for place in places.iter().rev() {
        if let Some(edit) = edit_at(function, body, place, ctors) {
            apply(body, place, edit);
        }
    }
}

// A site: the way to its list (statement, then which of its lists), its index
// there, and the variable it makes.
struct Place {
    path: Vec<(usize, usize)>,
    at: usize,
    receiver: Binding,
}

struct Site<'a> {
    receiver: Binding,
    callee: &'a Expression,
    class: &'a crate::ir::Var,
    super_args: Vec<&'a Expression>,
}

struct Edit {
    before: usize,
    after: usize,
    new: Expression,
}

fn edit_at(function: u32, body: &[Statement], place: &Place, ctors: &[Ctor]) -> Option<Edit> {
    let mut list = body;
    for (at, n) in &place.path {
        list = nested(list.get(*at)?).get(*n)?;
    }
    let at = place.at;
    // An edit further on may have taken this statement as part of its copy.
    let site = site(list.get(at)?).filter(|s| s.receiver == place.receiver)?;
    let (new, before, after, locals) = one_match(function, list, at, &site, ctors)?;
    let copy = &list[at - before..=at + after];
    let own = |k: &String| count_reads(copy, k) == count_reads(body, k);
    locals
        .iter()
        .all(own)
        .then_some(Edit { before, after, new })
}

fn collect(list: &[Statement], path: &mut Vec<(usize, usize)>, out: &mut Vec<Place>) {
    for (at, s) in list.iter().enumerate() {
        if let Some(site) = site(s) {
            out.push(Place {
                path: path.clone(),
                at,
                receiver: site.receiver,
            });
        }
        for (n, inner) in nested(s).into_iter().enumerate() {
            path.push((at, n));
            collect(inner, path, out);
            path.pop();
        }
    }
}

// `o = Reflect.construct(Object.getPrototypeOf(D), [args], C)`, C a variable.
fn site(s: &Statement) -> Option<Site<'_>> {
    let (receiver, value) = definition(s)?;
    let [parent, Expression::Array { elements }, callee] =
        method_call(value, "Reflect", "construct")?
    else {
        return None;
    };
    method_call(parent, "Object", "getPrototypeOf")?;
    let Expression::Value(Value::Binding(Binding::Variable(class))) = callee else {
        return None;
    };
    Some(Site {
        receiver,
        callee,
        class,
        super_args: elements.iter().map(Option::as_ref).collect::<Option<_>>()?,
    })
}

type Match = (Expression, usize, usize, HashSet<String>);

// What the one class `C` names makes of the site.
fn one_match(
    function: u32,
    list: &[Statement],
    at: usize,
    site: &Site<'_>,
    ctors: &[Ctor],
) -> Option<Match> {
    let is_named = |c: &&Ctor| {
        (site.class.slot).is_some_and(|slot| c.slots.contains(&slot))
            || (c.home == function && c.class == site.class.name)
    };
    let mut named = ctors.iter().filter(is_named);
    let (Some(ctor), None) = (named.next(), named.next()) else {
        log::debug!(target: "inlined_new", "F{function} {}: no one class", site.class.name);
        return None;
    };
    // The brand is there for every class; a name more is a private field.
    if !ctor.derived || ctor.names.len() > 1 || reads_arguments(&ctor.body) {
        return None;
    }
    let found = match_around(ctor, list, at, site);
    if found.is_none() {
        log::debug!(target: "inlined_new", "F{function} {}: not its constructor", site.class.name);
    }
    found
}

fn match_around(ctor: &Ctor, list: &[Statement], at: usize, site: &Site<'_>) -> Option<Match> {
    let is_super = |s: &Statement| {
        matches!(s, Statement::Expr(Expression::Call { callee, .. })
            if matches!(callee.as_ref(), Expression::Value(Value::Super)))
    };
    let call = ctor.body.iter().position(is_super)?;
    let Statement::Expr(Expression::Call { arguments, .. }) = &ctor.body[call] else {
        return None;
    };
    let arguments = without_receiver(arguments);
    if arguments.len() != site.super_args.len() {
        return None;
    }
    (0..=at.min(MOST_BEFORE)).find_map(|before| {
        let mut u = Unifier::new(ctor, &site.receiver);
        let copied = &list[at - before..at];
        u.list(&ctor.body[..call], copied, &list[at..], true)?;
        if !(arguments.iter().zip(&site.super_args)).all(|(t, c)| u.expr(t, c)) {
            return None;
        }
        let after = u.list(&ctor.body[call + 1..], &list[at + 1..], &[], false)?;
        if u.captured {
            return None;
        }
        let new = Expression::New {
            callee: Box::new(site.callee.clone()),
            arguments: u.arguments(),
        };
        let mut locals = std::mem::take(&mut u.caller_locals);
        locals.extend(u.receiver_aliases.drain());
        Some((new, before, after, locals))
    })
}

// `super(this, a)` as the builder writes it, without the receiver.
fn without_receiver(arguments: &[Expression]) -> &[Expression] {
    match arguments {
        [Expression::Value(Value::This), rest @ ..] => rest,
        all => all,
    }
}

fn apply(body: &mut Vec<Statement>, place: &Place, edit: Edit) {
    let mut list = body;
    for (at, n) in &place.path {
        list = nested_mut(&mut list[*at]).swap_remove(*n);
    }
    if let Some(value) = definition_value_mut(&mut list[place.at]) {
        *value = edit.new;
    }
    list.drain(place.at + 1..place.at + 1 + edit.after);
    list.drain(place.at - edit.before..place.at);
    // The callee check `new` makes itself.
    let at = place.at - edit.before;
    let checked = at > 0
        && matches!(&list[at - 1], Statement::If { then_body, else_body, .. }
            if else_body.is_empty() && throws_type_error(then_body, NOT_A_FUNCTION));
    if checked {
        list.remove(at - 1);
    }
}
