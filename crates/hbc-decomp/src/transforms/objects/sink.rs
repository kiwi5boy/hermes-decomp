// Move a literal down to the fills that complete it, so they can fold.
//
// From HBC 97 a props object or array is created whole, with placeholders, and
// filled by `PutOwnBySlotIdx` / `DefineOwnInDenseArray` as each value is computed:
//
//   obj = { label: null, onPress: null };   items = [, ];
//   t = f();                                 items[0] = a;
//   obj.label = t;                           o = { ... };
//   obj.onPress = g;                         items[1] = h(o);
//
// The slot fold cannot take `obj.label = t` (its value is computed after the
// literal) and the array fold only takes fills that follow the array directly,
// so both literals print with placeholders and every value as a separate store.
// The source had one literal, evaluated where the last value is ready.
//
// This pass moves the literal, together with the fills that come before the
// chosen one, down to just before that fill. The statements between keep their
// order and move up. Nothing changes meaning when:
// - no statement in between mentions the object (it is fresh: nothing else can
//   see it, so creating it later is unobservable);
// - every moved value (the literal's own and each earlier fill's) reads no
//   binding a statement in between writes;
// - the two may change places by the inliners' rule (`inline/eval_order.rs`): a
//   call passes no property read, a captured variable no call that may set it. A
//   store into a literal made in between counts for nothing;
// - a moved value that is more than a read of bindings and constants passes no
//   statement that may leave the list.
// The existing folds then take the now-adjacent fills (`fold_slot_index_fills`,
// `fold_named_placeholder_fills_here`, `fold_array_literals`).
//
// Runs per statement list and recurses into nested bodies; it is called after
// generator reconstruction (W16i), where a reordered machine body can no longer
// hide a state machine from its matcher.
//
// Cost: a move only reorders statements, it never changes one, so what each
// statement reads, writes and stores into is worked out once per list (`Info`,
// on first need) and travels with the statement. A module body of thousands of
// statements is then linear per literal, not a walk of every statement's whole
// tree per literal and per fill.

use crate::ir::{
    map_nested_bodies, AssignTarget, Binding, Constant, Expression, PropertyKey, Statement, Value,
    Visitor,
};
use crate::transforms::inline::eval_order::{nature_of, nature_of_statement, Changing, Nature};
use std::collections::HashSet;

pub fn sink_literals_to_fills(stmts: Vec<Statement>, changing: Changing<'_>) -> Vec<Statement> {
    let mut stmts: Vec<Statement> = stmts
        .into_iter()
        .map(|s| map_nested_bodies(s, |b| sink_literals_to_fills(b, changing)))
        .collect();
    let mut infos: Vec<Option<Info>> = Vec::new();
    // After a move the statements that were between come up to `i`; look at
    // `i` again, or a literal among them is never considered. Literals only
    // move down, so this ends.
    let mut i = 0;
    while i < stmts.len() {
        if infos.is_empty() && literal_def(&stmts[i]).is_some() {
            infos.resize_with(stmts.len(), || None);
        }
        if let Some(new_order) = plan(&stmts, &mut infos, i, changing) {
            // `new_order` is a permutation of `i..=t`: reorder that stretch in
            // place, leaving the tail after it where it is.
            let t = i + new_order.len() - 1;
            let mut segment: Vec<Option<Statement>> = stmts[i..=t]
                .iter_mut()
                .map(|s| Some(std::mem::replace(s, Statement::Comment(String::new()))))
                .collect();
            let mut info_segment: Vec<Option<Info>> =
                infos[i..=t].iter_mut().map(Option::take).collect();
            for (slot, &k) in new_order.iter().enumerate() {
                stmts[i + slot] = segment[k - i].take().expect("each index once");
                infos[i + slot] = info_segment[k - i].take();
            }
            continue;
        }
        i += 1;
    }
    stmts
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) enum Obj {
    Register(u32),
    Name(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Object,
    Array,
}

// The new order of `stmts[i..=t]` when the literal at `i` should move, as
// absolute indices; `None` to leave it.
fn plan(
    stmts: &[Statement],
    infos: &mut [Option<Info>],
    i: usize,
    changing: Changing<'_>,
) -> Option<Vec<usize>> {
    let (obj, kind) = literal_def(&stmts[i])?;
    let key = obj_key(&obj);
    // Scan the run of statements that leave the object alone, noting its fills.
    let mut fills: Vec<usize> = Vec::new();
    let mut end = i + 1;
    while end < stmts.len() {
        let s = &stmts[end];
        let info = infos[end].get_or_insert_with(|| Info::of(s, changing));
        if fill_value(s, &obj, kind).is_some() {
            fills.push(end);
        } else if info.mentions.contains(&key) {
            break;
        }
        end += 1;
    }
    let info = |k: usize| infos[k].as_ref().expect("scanned");
    // Candidate targets, latest first: a fill with something other than a fill
    // between it and the literal. For an object, only a fill the slot fold
    // cannot take as it stands (its value reads a binding written in between, or a
    // property with something that may store it in between), so objects it already
    // folds are left exactly as they are.
    let mut candidates: Vec<usize> = Vec::new();
    let mut written: HashSet<&Key> = HashSet::new();
    let mut next_fill = 0;
    let mut barrier = false;
    let nothing = HashSet::new();
    // Past the last fill there is no candidate; an array never asks `written`.
    let last = fills.last().map_or(i, |&f| f + 1);
    for (k, stmt) in stmts.iter().enumerate().take(last).skip(i + 1) {
        if next_fill < fills.len() && fills[next_fill] == k {
            // `next_fill` fills lie in `i + 1..k`; anything else there is not one.
            let other_between = k - (i + 1) > next_fill;
            if other_between
                && (kind == Kind::Array || {
                    let v = fill_value(stmt, &obj, kind).expect("a fill");
                    reads_any(v, &written) || (barrier && !is_plain(v))
                })
            {
                candidates.push(k);
            }
            next_fill += 1;
        } else if kind == Kind::Object {
            barrier |= info(k).is_barrier(&nothing);
        }
        if kind == Kind::Object {
            written.extend(info(k).writes.iter());
        }
    }
    let is_fill: HashSet<usize> = fills.iter().copied().collect();
    for &t in candidates.iter().rev() {
        let between: Vec<usize> = (i + 1..t).filter(|k| !is_fill.contains(k)).collect();
        let movers: Vec<usize> = std::iter::once(i)
            .chain(fills.iter().copied().filter(|&f| f < t))
            .collect();
        // A function made in between may read the object, which is made after it once moved:
        // the same, unless something runs before the object is whole. Up to its last fill, not
        // `t`: the folds put the later ones in too.
        if obj_is_capturable(&obj)
            && between.iter().any(|&k| info(k).functions)
            && (i + 1..last).any(|k| info(k).nature.1.runs_code())
        {
            continue;
        }
        let ok = movers.iter().all(|&m| {
            let crossed: Vec<&Info> = between
                .iter()
                .copied()
                .filter(|&k| k > m)
                .map(info)
                .collect();
            movable(&stmts[m], &crossed, changing)
        });
        if ok {
            let mut order = between;
            order.extend(movers);
            order.push(t);
            return Some(order);
        }
    }
    None
}

pub(super) fn literal_def(stmt: &Statement) -> Option<(Obj, Kind)> {
    let (obj, value) = match stmt {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(r)),
            value,
        } => (Obj::Register(*r), value),
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(v)),
            value,
        } => (Obj::Name(v.name.clone()), value),
        Statement::Let { name, value, .. } => (Obj::Name(name.name.clone()), value),
        _ => return None,
    };
    match value {
        Expression::Object { properties }
            if properties.iter().any(|p| is_placeholder(&p.value)) =>
        {
            Some((obj, Kind::Object))
        }
        Expression::Array { elements } if elements.iter().any(Option::is_none) => {
            Some((obj, Kind::Array))
        }
        _ => None,
    }
}

fn is_placeholder(e: &Expression) -> bool {
    matches!(
        e,
        Expression::Value(Value::Constant(Constant::Null | Constant::Undefined))
    )
}

fn is_obj(e: &Expression, obj: &Obj) -> bool {
    match (e, obj) {
        (Expression::Value(Value::Binding(Binding::Register(r))), Obj::Register(o)) => r == o,
        (Expression::Value(Value::Binding(Binding::Variable(v))), Obj::Name(n)) => v.name == *n,
        _ => false,
    }
}

// `obj[N] = v` (constant N), or for an object `obj.key = v`: the value.
pub(super) fn fill_value<'a>(stmt: &'a Statement, obj: &Obj, kind: Kind) -> Option<&'a Expression> {
    let Statement::Assign { target, value } = stmt else {
        return None;
    };
    match target {
        AssignTarget::Index { object, key } if is_obj(object, obj) => match key {
            Expression::Value(Value::Constant(Constant::Integer(n))) if *n >= 0 => {
                (!mentions_expr(value, obj)).then_some(value)
            }
            _ => None,
        },
        AssignTarget::Member { object, .. } if kind == Kind::Object && is_obj(object, obj) => {
            (!mentions_expr(value, obj)).then_some(value)
        }
        _ => None,
    }
}

// A binding as this pass compares them: register, variable name, or env slot.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub(super) enum Key {
    Reg(u32),
    Name(String),
    Slot(u32, u32),
}

pub(super) fn key_of(b: &Binding) -> Key {
    match b {
        Binding::Register(r) => Key::Reg(*r),
        Binding::Variable(v) => Key::Name(v.name.clone()),
        Binding::ClosureVar { level, slot, .. } => Key::Slot(*level, *slot),
    }
}

pub(super) fn obj_key(obj: &Obj) -> Key {
    match obj {
        Obj::Register(r) => Key::Reg(*r),
        Obj::Name(n) => Key::Name(n.clone()),
    }
}

// Every binding a statement reads or writes, at any depth.
#[derive(Default)]
struct Refs {
    reads: Vec<Key>,
    writes: Vec<Key>,
    functions: bool,
    elements: bool,
}

impl<'a> Visitor<'a> for Refs {
    fn visit_expression(&mut self, e: &'a Expression) {
        match e {
            Expression::Value(Value::Binding(b)) => self.reads.push(key_of(b)),
            Expression::Function { .. } => self.functions = true,
            Expression::JSXElement { .. } => self.elements = true,
            _ => {}
        }
        self.walk_expression(e);
    }
    fn visit_assign_target(&mut self, t: &'a AssignTarget) {
        if let AssignTarget::Binding(b) = t {
            self.writes.push(key_of(b));
        }
        self.walk_assign_target(t);
    }
    fn visit_binding_def(&mut self, name: &'a str) {
        self.writes.push(Key::Name(name.to_string()));
    }
}

// What the planner asks of one statement, worked out once.
struct Info {
    // Every binding it reads or writes, at any depth.
    mentions: HashSet<Key>,
    // Every binding it writes, at any depth.
    writes: HashSet<Key>,
    // Whether it creates a function.
    functions: bool,
    // What it does, without its own store into an object, and with it.
    nature: (Nature, Nature),
    // `is_barrier`, against the literals made in between.
    barrier: Barrier,
    // It may leave the list.
    leaves: bool,
    // Neither a store, a declaration nor a comment.
    block: bool,
    // It creates an element, or calls something.
    creates: bool,
    // The binding it sets to a new literal, if it does (`fresh_literals`).
    fresh: Option<Key>,
}

enum Barrier {
    Never,
    Always,
    // A store into this object (when it is a binding): a barrier unless the
    // object is fresh and the value has no effect.
    Store { object: Option<Key>, effects: bool },
}

impl Info {
    fn of(stmt: &Statement, changing: Changing<'_>) -> Info {
        let mut r = Refs::default();
        r.visit_statement(stmt);
        let writes: HashSet<Key> = r.writes.into_iter().collect();
        let mut mentions: HashSet<Key> = r.reads.into_iter().collect();
        mentions.extend(writes.iter().cloned());
        let nature = nature_of_statement(stmt, changing);
        Info {
            mentions,
            writes,
            functions: r.functions,
            nature,
            block: !matches!(
                stmt,
                Statement::Assign { .. } | Statement::Let { .. } | Statement::Comment(_)
            ),
            creates: r.elements || nature.1.runs_code(),
            barrier: barrier_of(stmt),
            leaves: leaves(stmt, Inside::default()),
            fresh: fresh_of(stmt),
        }
    }

    fn nature(&self, fresh: &HashSet<&Key>) -> Nature {
        match &self.barrier {
            Barrier::Store {
                object: Some(k), ..
            } if fresh.contains(k) => self.nature.0,
            _ => self.nature.1,
        }
    }

    fn is_barrier(&self, fresh: &HashSet<&Key>) -> bool {
        match &self.barrier {
            Barrier::Never => false,
            Barrier::Always => true,
            Barrier::Store { object, effects } => {
                let into_fresh = object.as_ref().is_some_and(|k| fresh.contains(k));
                !into_fresh || *effects
            }
        }
    }
}

// What a jump inside a statement can end there.
#[derive(Clone, Copy, Default)]
struct Inside {
    looped: bool,
    switched: bool,
}

// Whether what follows `stmt` may not run after it: a jump out of it. One to a label may go
// anywhere.
fn leaves(stmt: &Statement, inside: Inside) -> bool {
    let any = |body: &[Statement], inside| body.iter().any(|s| leaves(s, inside));
    let looped = Inside {
        looped: true,
        ..inside
    };
    match stmt {
        Statement::Return(_)
        | Statement::Throw(_)
        | Statement::Goto(_)
        | Statement::CondGoto { .. }
        | Statement::Break(Some(_))
        | Statement::Continue(Some(_)) => true,
        Statement::Break(None) => !inside.looped && !inside.switched,
        Statement::Continue(None) => !inside.looped,
        Statement::If {
            then_body,
            else_body,
            ..
        } => any(then_body, inside) || any(else_body, inside),
        Statement::Block(body) => any(body, inside),
        Statement::TryCatch {
            try_body,
            catch_body,
            finally_body,
            ..
        } => [try_body, catch_body, finally_body]
            .iter()
            .any(|body| any(body, inside)),
        Statement::Switch { cases, default, .. } => {
            let switched = Inside {
                switched: true,
                ..inside
            };
            (cases.iter().map(|(_, body)| body).chain(default)).any(|body| any(body, switched))
        }
        Statement::While { body, .. }
        | Statement::DoWhile { body, .. }
        | Statement::For { body, .. }
        | Statement::ForOf { body, .. }
        | Statement::ForIn { body, .. } => any(body, looped),
        Statement::Expr(_)
        | Statement::Let { .. }
        | Statement::Assign { .. }
        | Statement::Delete { .. }
        | Statement::Debugger
        | Statement::Comment(_)
        | Statement::Class { .. } => false,
    }
}

fn barrier_of(stmt: &Statement) -> Barrier {
    match stmt {
        Statement::Assign {
            target: AssignTarget::Member { object, .. } | AssignTarget::Index { object, .. },
            value,
        } => Barrier::Store {
            object: match object {
                Expression::Value(Value::Binding(b)) => Some(key_of(b)),
                _ => None,
            },
            effects: value.has_side_effects(),
        },
        Statement::Assign { value, .. } | Statement::Let { value, .. } => {
            if value.has_side_effects() {
                Barrier::Always
            } else {
                Barrier::Never
            }
        }
        Statement::Comment(_) => Barrier::Never,
        _ => Barrier::Always,
    }
}

// The register or name a statement binds to a new literal: a store into one
// of those changes nothing another read could see.
fn fresh_of(stmt: &Statement) -> Option<Key> {
    match stmt {
        Statement::Assign {
            target: AssignTarget::Binding(b),
            value: Expression::Object { .. } | Expression::Array { .. },
        } => Some(key_of(b)),
        Statement::Let {
            name,
            value: Expression::Object { .. } | Expression::Array { .. },
            ..
        } => Some(Key::Name(name.name.clone())),
        _ => None,
    }
}

fn mentions_expr(e: &Expression, obj: &Obj) -> bool {
    let mut r = Refs::default();
    r.visit_expression(e);
    r.reads.contains(&obj_key(obj))
}

fn reads_any(e: &Expression, keys: &HashSet<&Key>) -> bool {
    let mut r = Refs::default();
    r.visit_expression(e);
    r.reads.iter().any(|k| keys.contains(k))
}

// A register cannot be captured by a closure; a name might be.
fn obj_is_capturable(obj: &Obj) -> bool {
    matches!(obj, Obj::Name(_))
}

// The expressions a moved statement evaluates: a literal's values, a fill's value.
fn evaluated(stmt: &Statement) -> Vec<&Expression> {
    match stmt {
        Statement::Assign { target, value } => {
            let mut v = vec![value];
            if let AssignTarget::Index { key, .. } = target {
                v.push(key);
            }
            v
        }
        Statement::Let { value, .. } => vec![value],
        _ => Vec::new(),
    }
}

// Whether the statement `m` can be evaluated after `crossed` instead of before.
fn movable(m: &Statement, crossed: &[&Info], changing: Changing<'_>) -> bool {
    let written: HashSet<&Key> = crossed.iter().flat_map(|c| c.writes.iter()).collect();
    let fresh: HashSet<&Key> = crossed.iter().filter_map(|c| c.fresh.as_ref()).collect();
    for e in evaluated(m) {
        let mut r = Refs::default();
        r.visit_expression(e);
        if r.reads.iter().any(|k| written.contains(k)) {
            return false;
        }
        if !is_plain(e) && crossed.iter().any(|c| c.leaves) {
            return false;
        }
        // An element is a call in the app. It runs nothing a program can tell, so the rule
        // lets it by, but a block with one of its own keeps its place.
        if r.elements && crossed.iter().any(|c| c.block && c.creates) {
            return false;
        }
        let value = nature_of(e, changing);
        if crossed.iter().any(|c| !value.swaps_with(c.nature(&fresh))) {
            return false;
        }
    }
    true
}

// Reads of bindings and constants, and literals and closures built from them:
// nothing a statement in between can change except by writing a binding.
pub(super) fn is_plain(e: &Expression) -> bool {
    match e {
        Expression::Value(_) => true,
        Expression::Unary { operand, .. } => is_plain(operand),
        Expression::Binary { left, right, .. } => is_plain(left) && is_plain(right),
        Expression::Array { elements } => elements.iter().flatten().all(is_plain),
        Expression::Object { properties } => properties
            .iter()
            .all(|p| is_plain(&p.value) && !matches!(p.key, PropertyKey::Computed(_))),
        Expression::Function { .. } => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reg(r: u32) -> Expression {
        Expression::Value(Value::Binding(Binding::Register(r)))
    }
    fn int(n: i32) -> Expression {
        Expression::Value(Value::Constant(Constant::Integer(n)))
    }
    fn set(r: u32, value: Expression) -> Statement {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(r)),
            value,
        }
    }
    fn index(r: u32, n: i32, value: Expression) -> Statement {
        Statement::Assign {
            target: AssignTarget::Index {
                object: reg(r),
                key: int(n),
            },
            value,
        }
    }
    fn call(f: u32) -> Expression {
        Expression::Call {
            callee: Box::new(reg(f)),
            arguments: vec![],
        }
    }
    fn order(stmts: &[Statement]) -> Vec<String> {
        stmts.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn an_array_moves_down_to_its_last_fill() {
        // r1 = [, ]; r1[0] = r2; r3 = f(); r1[1] = r3;
        let stmts = vec![
            set(
                1,
                Expression::Array {
                    elements: vec![None, None],
                },
            ),
            index(1, 0, reg(2)),
            set(3, call(9)),
            index(1, 1, reg(3)),
        ];
        let out = sink_literals_to_fills(stmts.clone(), &|_| true);
        let want = vec![
            stmts[2].clone(),
            stmts[0].clone(),
            stmts[1].clone(),
            stmts[3].clone(),
        ];
        assert_eq!(order(&out), order(&want));
    }

    #[test]
    fn a_moved_value_never_crosses_a_write_of_what_it_reads() {
        // r1 = [, ]; r1[0] = r2; r2 = f(); r1[1] = r2;  -- r1[0] must read the old r2
        let stmts = vec![
            set(
                1,
                Expression::Array {
                    elements: vec![None, None],
                },
            ),
            index(1, 0, reg(2)),
            set(2, call(9)),
            index(1, 1, reg(2)),
        ];
        let out = sink_literals_to_fills(stmts.clone(), &|_| true);
        assert_eq!(order(&out), order(&stmts));
    }

    #[test]
    fn a_call_is_never_moved_past_another_effect() {
        // r1 = [, ]; r1[0] = f(); r3 = g(); r1[1] = r3;
        let stmts = vec![
            set(
                1,
                Expression::Array {
                    elements: vec![None, None],
                },
            ),
            index(1, 0, call(8)),
            set(3, call(9)),
            index(1, 1, reg(3)),
        ];
        let out = sink_literals_to_fills(stmts.clone(), &|_| true);
        assert_eq!(order(&out), order(&stmts));
    }

    #[test]
    fn a_literal_moved_up_by_another_move_is_still_considered() {
        // r1 = [, ]; r1[0] = r2; r3 = {a: null}; r4 = f(); r3[0] = r4; r1[1] = r3;
        let obj = Expression::Object {
            properties: vec![crate::ir::ObjectProperty {
                key: PropertyKey::Ident("a".into()),
                value: Expression::Value(Value::Constant(Constant::Null)),
            }],
        };
        let stmts = vec![
            set(
                1,
                Expression::Array {
                    elements: vec![None, None],
                },
            ),
            index(1, 0, reg(2)),
            set(3, obj),
            set(4, call(9)),
            index(3, 0, reg(4)),
            index(1, 1, reg(3)),
        ];
        let out = sink_literals_to_fills(stmts.clone(), &|_| true);
        let want = vec![
            stmts[3].clone(),
            stmts[2].clone(),
            stmts[4].clone(),
            stmts[0].clone(),
            stmts[1].clone(),
            stmts[5].clone(),
        ];
        assert_eq!(order(&out), order(&want));
    }

    #[test]
    fn a_call_is_never_moved_past_a_property_read() {
        // r1 = [, ]; r1[0] = f(); r3 = r4.p; r1[1] = r3;
        let read = Expression::Member {
            object: Box::new(reg(4)),
            property: PropertyKey::Ident("p".into()),
            optional: false,
        };
        let stmts = vec![
            set(
                1,
                Expression::Array {
                    elements: vec![None, None],
                },
            ),
            index(1, 0, call(9)),
            set(3, read),
            index(1, 1, reg(3)),
        ];
        let out = sink_literals_to_fills(stmts.clone(), &|_| true);
        assert_eq!(order(&out), order(&stmts));
    }

    #[test]
    fn an_object_used_in_between_stays() {
        // r1 = {a: null}; r2 = r1; r3 = f(); r1[0] = r3;
        let obj = Expression::Object {
            properties: vec![crate::ir::ObjectProperty {
                key: PropertyKey::Ident("a".into()),
                value: Expression::Value(Value::Constant(Constant::Null)),
            }],
        };
        let stmts = vec![
            set(1, obj),
            set(2, reg(1)),
            set(3, call(9)),
            index(1, 0, reg(3)),
        ];
        let out = sink_literals_to_fills(stmts.clone(), &|_| true);
        assert_eq!(order(&out), order(&stmts));
    }

    #[test]
    fn an_object_moves_to_a_fill_whose_value_comes_later() {
        // r1 = {a: null}; r3 = f(); r1[0] = r3;
        let obj = Expression::Object {
            properties: vec![crate::ir::ObjectProperty {
                key: PropertyKey::Ident("a".into()),
                value: Expression::Value(Value::Constant(Constant::Null)),
            }],
        };
        let stmts = vec![set(1, obj), set(3, call(9)), index(1, 0, reg(3))];
        let out = sink_literals_to_fills(stmts.clone(), &|_| true);
        let want = vec![stmts[1].clone(), stmts[0].clone(), stmts[2].clone()];
        assert_eq!(order(&out), order(&want));
    }
}
