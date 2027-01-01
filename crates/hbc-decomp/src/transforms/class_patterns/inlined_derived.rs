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
// may be read outside the copy, by this function or by another it makes.

use std::collections::{HashMap, HashSet};

use crate::analysis::closure::stamps::var_refs;
use crate::ir::{is_undefined_expr, Binding, Expression, Statement, Value, Var, Visitor};

use super::inlined_around::{shapes, Around, Shape};
use super::inlined_new::{
    count_reads, definition, definition_value_mut, key, method_call, nested, nested_mut,
    reads_arguments, returns, throws_type_error, Ctor, Unifier, NOT_A_FUNCTION,
};

// How many statements before the `super` call are tried as the constructor's.
const MOST_BEFORE: usize = 12;

pub(super) fn restore(
    function: u32,
    body: &[Statement],
    ctors: &[Ctor],
    around: &Around,
) -> Option<Vec<Statement>> {
    let mut places = Vec::new();
    collect(body, &mut vec![], &mut places);
    if places.is_empty() {
        return None;
    }
    let caller = Caller {
        function,
        aliases: around.aliases(body, ctors),
        ctors,
        around,
    };
    let mut body = body.to_vec();
    // From the last: an edit moves only what comes after it in its list.
    for place in places.iter().rev() {
        if let Some(edit) = edit_at(&caller, &body, place) {
            apply(&mut body, place, edit);
        }
    }
    Some(body)
}

struct Caller<'a> {
    function: u32,
    aliases: HashMap<String, Var>,
    ctors: &'a [Ctor],
    around: &'a Around<'a>,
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
    // The copy held the caller's `return o`.
    returned: bool,
}

fn edit_at(caller: &Caller, body: &[Statement], place: &Place) -> Option<Edit> {
    let mut list = body;
    for (at, n) in &place.path {
        list = nested(list.get(*at)?).get(*n)?;
    }
    let at = place.at;
    // An edit further on may have taken this statement as part of its copy.
    let site = site(list.get(at)?).filter(|s| s.receiver == place.receiver)?;
    let (mut edit, locals) = one_match(caller, list, at, &site)?;
    // What the slots of its captured variables start as is part of the copy.
    let starts = |s: &Statement| {
        matches!(definition(s), Some((b @ Binding::Variable(_), e))
            if is_undefined_expr(e) && locals.contains(&key(&b)))
    };
    while at > edit.before && starts(&list[at - edit.before - 1]) {
        edit.before += 1;
    }
    stays_inside(caller, body, place, &edit, &locals).then_some(edit)
}

// Nothing but the copy reads its locals. One that is captured is this function's,
// and nothing but the copy and the functions it makes names it.
fn stays_inside(
    caller: &Caller,
    body: &[Statement],
    place: &Place,
    edit: &Edit,
    locals: &HashSet<String>,
) -> bool {
    let mut rest = body.to_vec();
    let mut list = &mut rest;
    for (at, n) in &place.path {
        list = nested_mut(&mut list[*at]).swap_remove(*n);
    }
    let copy: Vec<_> = (list.drain(place.at - edit.before..=place.at + edit.after)).collect();
    let captured: HashSet<_> = (var_refs(&copy).into_iter())
        .filter(|(name, _)| locals.contains(&format!("V{name}")))
        .filter_map(|(_, slot)| slot)
        .collect();
    // A declaration may be left, with no value.
    let declared = |s: &Statement| {
        matches!(s, Statement::Let { name, value, .. }
            if name.slot.is_some_and(|slot| captured.contains(&slot))
                && is_undefined_expr(value))
    };
    remove_all(&mut rest, &declared);
    // Another variable can have the name, in a slot of its own.
    let other = |b: &Binding| {
        matches!(b, Binding::Variable(v)
            if v.slot.is_some_and(|slot| !captured.contains(&slot)))
    };
    !reads_any(&rest, &|b| !other(b) && locals.contains(&key(b)))
        && !var_refs(&rest)
            .iter()
            .any(|(_, slot)| slot.is_some_and(|s| captured.contains(&s)))
        && captured.iter().all(|slot| {
            caller.around.function_of(*slot) == caller.function
                && !(caller.around).is_named_outside(caller.function, &copy, *slot)
        })
}

fn reads_any(stmts: &[Statement], which: &dyn Fn(&Binding) -> bool) -> bool {
    struct R<'w>(&'w dyn Fn(&Binding) -> bool, bool);
    impl<'a> Visitor<'a> for R<'_> {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(b)) = e {
                self.1 |= (self.0)(b);
            }
            self.walk_expression(e);
        }
    }
    let mut r = R(which, false);
    for s in stmts {
        r.visit_statement(s);
    }
    r.1
}

fn remove_all(list: &mut Vec<Statement>, which: &dyn Fn(&Statement) -> bool) {
    list.retain(|s| !which(s));
    for s in list {
        for inner in nested_mut(s) {
            remove_all(inner, which);
        }
    }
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

type Match = (Edit, HashSet<String>);

// What the one class `C` names makes of the site.
fn one_match(caller: &Caller, list: &[Statement], at: usize, site: &Site<'_>) -> Option<Match> {
    let function = caller.function;
    let class = (caller.aliases.get(&site.class.name)).unwrap_or(site.class);
    let is_named = |c: &&Ctor| {
        (class.slot).is_some_and(|slot| c.slots.contains(&slot))
            || (c.home == function && c.class == class.name)
    };
    let mut named = caller.ctors.iter().filter(is_named);
    let (Some(ctor), None) = (named.next(), named.next()) else {
        log::debug!(target: "inlined_new", "F{function} {}: no one class", site.class.name);
        return None;
    };
    // The brand is there for every class; a name more is a private field.
    if !ctor.derived || ctor.names.len() > 1 || reads_arguments(&ctor.body) {
        return None;
    }
    let found = shapes(ctor)
        .iter()
        .find_map(|shape| match_around(caller, ctor, shape, list, at, site));
    if found.is_none() {
        log::debug!(target: "inlined_new", "F{function} {}: not its constructor", site.class.name);
    }
    found
}

fn match_around(
    caller: &Caller,
    ctor: &Ctor,
    shape: &Shape,
    list: &[Statement],
    at: usize,
    site: &Site<'_>,
) -> Option<Match> {
    let is_super = |s: &Statement| {
        matches!(s, Statement::Expr(Expression::Call { callee, .. })
            if matches!(callee.as_ref(), Expression::Value(Value::Super)))
    };
    let call = shape.body.iter().position(is_super)?;
    let Statement::Expr(Expression::Call { arguments, .. }) = &shape.body[call] else {
        return None;
    };
    let arguments = without_receiver(arguments);
    if arguments.len() != site.super_args.len() {
        return None;
    }
    (0..=at.min(MOST_BEFORE)).find_map(|before| {
        let mut u = Unifier::new(ctor, &site.receiver, caller.around).with(shape, &caller.aliases);
        let copied = &list[at - before..at];
        u.list(&shape.body[..call], copied, &list[at..], true)?;
        if !(arguments.iter().zip(&site.super_args)).all(|(t, c)| u.expr(t, c)) {
            return None;
        }
        let after = u.list(&shape.body[call + 1..], &list[at + 1..], &[], false)?;
        let end = at + 1 + after;
        if !u.same_functions(&list[at - before..end], caller.around) {
            return None;
        }
        let returned = u.returned_by(&list[at + 1..end], list.get(end))?;
        let arguments = u.arguments()?;
        let mut locals = std::mem::take(&mut u.caller_locals);
        locals.extend(u.receiver_aliases.drain());
        let new = Expression::New {
            callee: Box::new(site.callee.clone()),
            arguments,
        };
        // An argument the copy computed is not there before it.
        let made = [Statement::Expr(new)];
        if locals.iter().any(|l| count_reads(&made, l) != 0) {
            return None;
        }
        let [Statement::Expr(new)] = made else {
            return None;
        };
        let edit = Edit {
            before,
            after,
            new,
            returned,
        };
        Some((edit, locals))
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
    let returned = edit.returned.then(|| returns(&place.receiver));
    list.splice(place.at + 1..place.at + 1 + edit.after, returned);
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
