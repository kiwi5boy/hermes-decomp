//! A `for-in` of a generator keeps its state in environment slots.
//!
//! hermesc spills the four registers of an enumeration (the keys, the object, the
//! index, the count) and the current key around every place the body may stop:
//!
//!   keys = <GetPNameList o>
//!   if (keys === undefined) { s0 = keys; ... }          // stores alone
//!   else {
//!     s0 = keys; s1 = o; s2 = idx; <init>               // before the loop
//!     k = s0; i = s2; <header>; cur = s0[s2]            // the loop's header
//!     while (!(cur === undefined)) { s4 = cur; s0 = k; ...; <body> }
//!     s4 = cur; s0 = k; ...
//!   }
//!
//! The slots are the compiler's own. With them back in registers the loop is the one
//! `detect_for_in_loops` knows.

use super::for_in::{is_object_keys_call, is_undefined_check_eq};
use crate::ir::{
    AssignTarget, Binding, Expression, MutVisitor, PropertyKey, Statement, Value, Visitor,
};
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub(super) type Slot = (u32, u32);

pub fn unpark_for_in_state(mut stmts: Vec<Statement>) -> Vec<Statement> {
    struct Lists;
    impl MutVisitor for Lists {
        fn visit_statement_list(&mut self, stmts: &mut Vec<Statement>) {
            for s in stmts.iter_mut() {
                self.visit_statement(s);
            }
            for at in (0..stmts.len()).rev() {
                if let Some((from, to, with)) = unparked(stmts, at) {
                    stmts.splice(from..to, with);
                }
            }
        }
    }
    Lists.visit_statement_list(&mut stmts);
    stmts
}

pub(super) fn slot_of(b: &Binding) -> Option<Slot> {
    match b {
        Binding::ClosureVar { level, slot, .. } => Some((*level, *slot)),
        _ => None,
    }
}

fn read_slot(e: &Expression) -> Option<Slot> {
    match e {
        Expression::Value(Value::Binding(b)) => slot_of(b),
        _ => None,
    }
}

// `slot = <register>`.
pub(super) fn park(s: &Statement) -> Option<(Slot, &Expression)> {
    match s {
        Statement::Assign {
            target: AssignTarget::Binding(b),
            value: value @ Expression::Value(Value::Binding(Binding::Register(_))),
        } => Some((slot_of(b)?, value)),
        _ => None,
    }
}

// `register = <value>`.
pub(super) fn copy(s: &Statement) -> Option<(u32, &Expression)> {
    match s {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(r)),
            value: value @ Expression::Value(_),
        } => Some((*r, value)),
        _ => None,
    }
}

// How often each register and slot is read and written.
#[derive(Default)]
struct Uses {
    reads: HashMap<u32, usize>,
    writes: HashMap<u32, usize>,
    slots: BTreeSet<Slot>,
}

impl Uses {
    fn of<'s>(lists: impl IntoIterator<Item = &'s [Statement]>) -> Uses {
        let mut u = Uses::default();
        for s in lists.into_iter().flatten() {
            u.visit_statement(s);
        }
        u
    }

    fn reads(&self, r: u32) -> bool {
        self.reads.contains_key(&r)
    }
}

impl<'a> Visitor<'a> for Uses {
    fn visit_expression(&mut self, e: &'a Expression) {
        if let Expression::Value(Value::Binding(b)) = e {
            match b {
                Binding::Register(r) => *self.reads.entry(*r).or_default() += 1,
                b => self.slots.extend(slot_of(b)),
            }
        }
        self.walk_expression(e);
    }
    fn visit_assign_target(&mut self, t: &'a AssignTarget) {
        match t {
            AssignTarget::Binding(Binding::Register(r)) => *self.writes.entry(*r).or_default() += 1,
            AssignTarget::Binding(b) => self.slots.extend(slot_of(b)),
            _ => {}
        }
        self.walk_assign_target(t);
    }
}

struct Replace<'m>(&'m BTreeMap<u32, Expression>);
impl MutVisitor for Replace<'_> {
    fn visit_expression(&mut self, e: &mut Expression) {
        if let Expression::Value(Value::Binding(Binding::Register(r))) = e {
            if let Some(v) = self.0.get(r) {
                *e = v.clone();
            }
            return;
        }
        self.walk_expression(e);
    }
}

fn is_loop(s: &Statement) -> bool {
    matches!(s, Statement::While { .. })
}

// The enumeration at `stmts[at]` with its state in registers: the range it takes up,
// and what goes there.
fn unparked(stmts: &[Statement], at: usize) -> Option<(usize, usize, Vec<Statement>)> {
    let Statement::Assign {
        target: AssignTarget::Binding(Binding::Register(keys)),
        value,
    } = &stmts[at]
    else {
        return None;
    };
    let object = is_object_keys_call(value)?;
    // Loads of other slots may stand between the two.
    let mut next = at + 1;
    while copy(stmts.get(next)?).is_some() {
        next += 1;
    }
    let Statement::If {
        condition,
        then_body,
        else_body,
    } = &stmts[next]
    else {
        return None;
    };
    if !is_undefined_check_eq(condition, *keys) {
        return None;
    }
    let rest = &stmts[next + 1..];

    // Up to the first reload is what runs before the loop.
    let mut held: BTreeMap<Slot, Expression> = BTreeMap::new();
    let mut state: BTreeSet<Slot> = BTreeSet::new();
    let mut init: Vec<Statement> = Vec::new();
    let mut header: Vec<Statement> = Vec::new();
    let mut known: BTreeMap<u32, Expression> = BTreeMap::new();
    let mut unset: Vec<u32> = Vec::new();
    let looped = else_body.iter().position(is_loop)?;
    let mut fetch = None;
    for s in &else_body[..looped] {
        if let Some((slot, value)) = park(s) {
            if !state.is_empty() || fetch.is_some() {
                return None;
            }
            held.insert(slot, value.clone());
        } else if let Some((r, slot)) = copy(s).and_then(|(r, v)| Some((r, read_slot(v)?))) {
            match held.get(&slot) {
                Some(value) => {
                    known.insert(r, value.clone());
                    state.insert(slot);
                }
                // The key's own slot, read before the first is there.
                None if !state.is_empty() => {
                    unset.push(r);
                    state.insert(slot);
                }
                None => init.push(s.clone()),
            }
        } else if let Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(cur)),
            value:
                Expression::Member {
                    object: list,
                    property: PropertyKey::Computed(index),
                    ..
                },
        } = s
        {
            if read_slot(list).and_then(|s| held.get(&s))
                != Some(&Expression::Value(Value::Binding(Binding::Register(*keys))))
            {
                return None;
            }
            let index = read_slot(index).and_then(|s| held.get(&s))?;
            fetch = Some((*cur, index.clone()));
        } else if matches!(s, Statement::Comment(_)) {
            header.push(s.clone());
        } else if state.is_empty() {
            copy(s)?;
            init.push(s.clone());
        } else {
            copy(s)?;
            header.push(s.clone());
        }
    }
    let (cur, index) = fetch?;
    let Statement::While { condition, body } = &else_body[looped] else {
        return None;
    };
    let labels: Vec<Statement> = header
        .extract_if(.., |s| matches!(s, Statement::Comment(_)))
        .collect();

    // Without the stores of the state, nothing may be left that knows its slots.
    let bare = |list: &[Statement]| -> Vec<Statement> {
        list.iter()
            .filter(|s| park(s).is_none_or(|(slot, _)| !state.contains(&slot)))
            .cloned()
            .collect()
    };
    let mut none = bare(then_body);
    none.retain(|s| !matches!(s, Statement::Comment(_)));
    let mut body = bare(body);
    let after = bare(&else_body[looped + 1..]);
    if after.iter().any(|s| !matches!(s, Statement::Comment(_))) {
        return None;
    }
    let left = Uses::of([&init[..], &header, &body, &none]);
    if state.iter().any(|s| left.slots.contains(s)) || unset.iter().any(|r| left.reads(*r)) {
        return None;
    }

    // A copy made before the loop of what nothing changes in it is that value.
    let written = Uses::of([&body[..], &header]).writes;
    let outside = Uses::of([rest]);
    init.retain(|s| {
        let Some((r, v)) = copy(s) else {
            return true;
        };
        let steady = match v {
            Expression::Value(Value::Constant(_)) => true,
            Expression::Value(Value::Binding(Binding::Register(from))) => {
                !written.contains_key(from)
            }
            _ => false,
        };
        let plain = steady && !written.contains_key(&r) && !outside.reads(r);
        if plain {
            let mut v = v.clone();
            Replace(&known).visit_expression(&mut v);
            known.insert(r, v);
        }
        !plain
    });
    // A reload may name a copy found just now.
    for _ in 0..known.len() {
        let before = known.clone();
        for v in known.values_mut() {
            Replace(&before).visit_expression(v);
        }
        if known == before {
            break;
        }
    }
    for s in header.iter_mut().chain(&mut body).chain(&mut init) {
        Replace(&known).visit_statement(s);
    }
    // The copies the stores were made from.
    let used = Uses::of([&init[..], &header, &body, &none, rest]);
    let machinery = |v: &Expression| {
        matches!(v, Expression::Value(Value::Binding(Binding::Register(r)))
            if *r == *keys || *r == cur || held.values().any(|h| h == v))
    };
    body.retain(|s| copy(s).is_none_or(|(r, v)| used.reads(r) || !machinery(v)));
    init.retain(|s| copy(s).is_none_or(|(r, _)| used.reads(r) || written.contains_key(&r)));

    // What is left runs above the loop, on both paths: `init` sets nothing the path
    // without a loop still reads, and what that path sets the header sets again.
    let sets = |list: &[Statement]| -> Option<BTreeSet<u32>> {
        list.iter().map(|s| Some(copy(s)?.0)).collect()
    };
    let (init_sets, none_sets, header_sets) = (sets(&init)?, sets(&none)?, sets(&header)?);
    let none_reads = Uses::of([&none[..]]);
    let early = Uses::of([&init[..], &header]);
    if init_sets
        .iter()
        .any(|r| outside.reads(*r) || none_reads.reads(*r) || none_sets.contains(r))
        || none_sets
            .iter()
            .any(|r| !header_sets.contains(r) || early.reads(*r))
        || init.iter().any(|s| {
            // The header's, moved above the reloads: run each round.
            copy(s).is_some_and(|(_, v)| {
                matches!(v, Expression::Value(Value::Binding(Binding::Register(r)))
                    if written.contains_key(r))
            })
        })
        || init_sets
            .iter()
            .chain(&none_sets)
            .any(|r| crate::ir::expr_uses_register(&object, *r))
    {
        return None;
    }

    let mut inner = header;
    inner.push(Statement::Assign {
        target: AssignTarget::Binding(Binding::Register(cur)),
        value: Expression::Member {
            object: Box::new(Expression::Value(Value::Binding(Binding::Register(*keys)))),
            property: PropertyKey::Computed(Box::new(index)),
            optional: false,
        },
    });
    inner.extend(labels);
    inner.push(Statement::While {
        condition: condition.clone(),
        body,
    });
    let mut out: Vec<Statement> = stmts[at + 1..next].to_vec();
    out.extend(init);
    out.extend(none);
    out.push(stmts[at].clone());
    let Statement::If { condition, .. } = &stmts[next] else {
        return None;
    };
    out.push(Statement::If {
        condition: condition.clone(),
        then_body: vec![],
        else_body: inner,
    });
    Some((at, next + 1, out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{BinaryOp, Constant, UnaryOp};

    const KEYS: u32 = 1;
    const OBJECT: u32 = 2;
    const INDEX: u32 = 3;
    const CUR: u32 = 4;

    fn reg(r: u32) -> Expression {
        Expression::Value(Value::Binding(Binding::Register(r)))
    }
    fn slot(slot: u32) -> Binding {
        Binding::ClosureVar {
            level: 1,
            slot,
            scope: Default::default(),
        }
    }
    fn load(n: u32) -> Expression {
        Expression::Value(Value::Binding(slot(n)))
    }
    fn set(r: u32, value: Expression) -> Statement {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(r)),
            value,
        }
    }
    fn store(n: u32, r: u32) -> Statement {
        Statement::Assign {
            target: AssignTarget::Binding(slot(n)),
            value: reg(r),
        }
    }
    fn is_unset(r: u32) -> Expression {
        Expression::binary(
            BinaryOp::StrictEq,
            reg(r),
            Expression::Value(Value::Constant(Constant::Undefined)),
        )
    }

    // The loop of a generator over `r2`: `init` before it, `header` in its header,
    // `none` on the path with no keys, `body` in it.
    fn enumeration(
        init: Vec<Statement>,
        header: Vec<Statement>,
        none: Vec<Statement>,
        body: Vec<Statement>,
    ) -> Vec<Statement> {
        let parks = || vec![store(0, KEYS), store(1, OBJECT), store(2, INDEX)];
        let mut before = parks();
        before.extend(init);
        before.extend([set(10, load(0)), set(11, load(1)), set(12, load(2))]);
        before.extend(header);
        before.push(set(
            CUR,
            Expression::Member {
                object: Box::new(load(0)),
                property: PropertyKey::Computed(Box::new(load(2))),
                optional: false,
            },
        ));
        let mut round = vec![store(0, 10), store(1, 11), store(2, 12)];
        round.extend(body);
        before.push(Statement::While {
            condition: Expression::Unary {
                op: UnaryOp::Not,
                operand: Box::new(is_unset(CUR)),
            },
            body: round,
        });
        before.extend(parks());
        let mut exit = parks();
        exit.extend(none);
        vec![
            set(
                KEYS,
                Expression::Call {
                    callee: Box::new(Expression::member(
                        Expression::Value(Value::Binding(Binding::Variable("Object".into()))),
                        "keys",
                    )),
                    arguments: vec![reg(OBJECT)],
                },
            ),
            Statement::If {
                condition: is_unset(KEYS),
                then_body: exit,
                else_body: before,
            },
        ]
    }

    fn rebuilt(stmts: Vec<Statement>) -> Vec<Statement> {
        super::super::detect_for_in_loops(unpark_for_in_state(stmts))
    }

    #[test]
    fn state_in_slots_goes_back_to_registers() {
        let out = rebuilt(enumeration(
            vec![],
            vec![],
            vec![],
            vec![Statement::Expr(reg(CUR))],
        ));
        assert!(
            matches!(&out[..], [Statement::ForIn { object, body, .. }]
                if *object == reg(OBJECT) && body.len() == 1),
            "{out:?}"
        );
    }

    // `r20` holds a flag through the loop: set before it, copied to `r21` in the
    // header, and `r21` is what follows reads, on either path.
    #[test]
    fn a_flag_carried_by_the_loop_is_set_on_both_paths() {
        let flag = Expression::Value(Value::Constant(Constant::Bool(true)));
        let mut stmts = enumeration(
            vec![set(20, reg(19))],
            vec![set(21, reg(20))],
            vec![set(21, reg(19))],
            vec![set(20, flag)],
        );
        stmts.push(Statement::Return(Some(reg(21))));
        let out = rebuilt(stmts);
        assert_eq!(out[0], set(20, reg(19)), "{out:?}");
        assert_eq!(out[1], set(21, reg(19)));
        let Some(Statement::ForIn { body, .. }) =
            out.iter().find(|s| matches!(s, Statement::ForIn { .. }))
        else {
            panic!("{out:?}");
        };
        assert_eq!(body.last(), Some(&set(21, reg(20))));
    }

    // The body reads a slot of the state: it is some variable, and the loop stays.
    #[test]
    fn a_slot_the_body_reads_is_left() {
        let stmts = enumeration(vec![], vec![], vec![], vec![Statement::Expr(load(1))]);
        assert_eq!(unpark_for_in_state(stmts.clone()), stmts);
    }

    // The path with no keys sets what the loop does not set again.
    #[test]
    fn an_exit_of_its_own_is_left() {
        let stmts = enumeration(vec![], vec![], vec![set(21, reg(19))], vec![]);
        assert_eq!(unpark_for_in_state(stmts.clone()), stmts);
    }
}
