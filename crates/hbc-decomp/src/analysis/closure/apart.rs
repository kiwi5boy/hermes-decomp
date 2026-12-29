// A function's own temporary spelled like a slot the function owns.
//
// Slots get their names after the registers did (W6 on), so a slot can land on
// a name the owner's body already uses for a temporary. d3's diverging scale
// keeps a factor its closures read and a sign of its own, both `num`: the sign
// `num = -1` overwrote the factor, and the factor was stored as the sign. The
// temporary takes a fresh name.
//
// Every reference to such a temporary carries its register, so all of them
// move and the text means what the bytecode does whichever pair is split. A
// temporary the slot is stored from, or that was loaded from it, is left with
// the name while the two hold one value wherever either is read (`together`): the
// copy reads as one variable. That goes for the slots of enclosing scopes too.

mod together;

use crate::analysis::closure::stamps::ScopeIndex;
use crate::ir::{AssignTarget, Binding, Expression, MutVisitor, Statement, Value, Var, Visitor};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
struct Names {
    // name -> (references that are no slot's, of which a local's)
    unstamped: HashMap<String, (usize, usize)>,
    own_slot: HashSet<String>,
    // Slot and temporary of the name are copied one to the other.
    copied: HashSet<String>,
    // A function of that name is given to the temporary, and the slot is this function's.
    makes: HashSet<String>,
    // The ones whose slot a call may store.
    changing: HashSet<String>,
    // Names held as plain text (a `catch` parameter, a loop variable, a class).
    text: HashSet<String>,
}

struct Scan<'s> {
    own: &'s HashSet<u32>,
    changing: &'s dyn Fn(&Binding) -> bool,
    names: Names,
}

impl Scan<'_> {
    fn see(&mut self, v: &Var) {
        match v.slot {
            Some(s) => {
                if self.own.contains(&s.owner) {
                    self.names.own_slot.insert(v.name.clone());
                }
                if !self.names.changing.contains(&v.name)
                    && (self.changing)(&Binding::Variable(v.clone()))
                {
                    self.names.changing.insert(v.name.clone());
                }
            }
            None => {
                let e = self.names.unstamped.entry(v.name.clone()).or_default();
                e.0 += 1;
                e.1 += usize::from(v.local.is_some_and(|l| !l.is_param()));
            }
        }
    }

    fn copy(&mut self, to: &Var, value: &Expression) {
        if let Expression::Function { name: Some(n), .. } = value {
            if *n == to.name && to.slot.is_none() {
                self.names.makes.insert(n.clone());
            }
        }
        if let Expression::Value(Value::Binding(Binding::Variable(from))) = value {
            if from.name == to.name && from.slot.is_some() != to.slot.is_some() {
                self.names.copied.insert(to.name.clone());
            }
        }
    }
}

impl<'a> Visitor<'a> for Scan<'_> {
    fn visit_statement(&mut self, s: &'a Statement) {
        if let Some(v) = s.declared_var() {
            self.see(v);
        }
        match s {
            Statement::Let { name, value, .. } => self.copy(name, value),
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(v)),
                value,
            } => self.copy(v, value),
            Statement::TryCatch {
                catch_param: Some(p),
                ..
            } => {
                self.names.text.insert(p.clone());
            }
            Statement::ForOf { variable, .. } | Statement::ForIn { variable, .. } => {
                self.names.text.insert(variable.clone());
            }
            Statement::Class { name, .. } => {
                self.names.text.insert(name.to_string());
            }
            _ => {}
        }
        self.walk_statement(s);
    }
    fn visit_expression(&mut self, e: &'a Expression) {
        if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
            self.see(v);
        }
        self.walk_expression(e);
    }
    fn visit_assign_target(&mut self, t: &'a AssignTarget) {
        if let AssignTarget::Binding(Binding::Variable(v)) = t {
            self.see(v);
        }
        self.walk_assign_target(t);
    }
}

struct Rename(HashMap<String, String>);

impl Rename {
    fn var(&self, v: &mut Var) {
        if v.slot.is_none() {
            if let Some(new) = self.0.get(&v.name) {
                v.name = new.clone();
            }
        }
    }
}

impl MutVisitor for Rename {
    fn visit_statement(&mut self, s: &mut Statement) {
        if let Some(v) = s.declared_var_mut() {
            self.var(v);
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

// Splits the temporaries of `func`'s body from the slots of its own they are
// spelled like. Returns how many names were split. `owned` are the names of all
// its own slots: one only a nested function stores is not in the body, and is
// declared in it all the same. `above` gives the names of
// the slots the enclosing scopes own, asked only when something is split: a
// fresh name must not hide one from a function nested here, nor meet one when
// this body is inlined into its parent.
//
// In a module's body (`module`) an import is recognised by a temporary and a
// slot of one name, so a name the body gives a slot is left alone. A slot it
// never mentions is no import: React's stack-frame `prefix`, stored by the one
// function that reads it, was `str3` like a temporary of the module's, taken
// for declared, and had no declaration.
pub fn split_temporaries(
    func: u32,
    stmts: &mut [Statement],
    scopes: &ScopeIndex,
    owned: HashSet<String>,
    module: bool,
    above: impl FnOnce() -> HashSet<String>,
    changing: &dyn Fn(&Binding) -> bool,
) -> usize {
    let own = scopes.own_scopes(func);
    let mut scan = Scan {
        own: &own,
        changing,
        names: Names::default(),
    };
    for s in stmts.iter() {
        scan.visit_statement(s);
    }
    let mut names = scan.names;
    if module {
        let mentioned = std::mem::take(&mut names.own_slot);
        names.own_slot = owned.difference(&mentioned).cloned().collect();
    } else {
        names.own_slot.extend(owned);
    }
    names.makes.retain(|n| names.own_slot.contains(n));
    let temporary = |n: &String| {
        let refs = names.unstamped.get(n);
        refs.is_some_and(|(all, local)| all == local) && !names.text.contains(n)
    };
    let mut clash: Vec<&String> = names
        .own_slot
        .iter()
        .filter(|n| temporary(n) && !names.copied.contains(*n))
        .collect();
    if !module {
        let copied: Vec<&str> = (names.copied.iter())
            // `self` is the temporary's by right, and a function made here keeps its name:
            // the slot is renamed.
            .filter(|n| temporary(n) && *n != "self" && !names.makes.contains(*n))
            .map(String::as_str)
            .collect();
        if !copied.is_empty() {
            let apart = together::apart(
                stmts,
                &copied,
                |n| names.changing.contains(n),
                |n| names.own_slot.contains(n),
            );
            clash.extend(names.copied.iter().filter(|n| apart.contains(&n.as_str())));
        }
    }
    if clash.is_empty() {
        return 0;
    }
    clash.sort();
    let mut taken: HashSet<String> = crate::analysis::closure::stamps::var_refs(stmts)
        .into_iter()
        .map(|(n, _)| n.to_string())
        .collect();
    taken.extend(names.text.iter().cloned());
    taken.extend(above());
    let mut renames = HashMap::new();
    for n in clash {
        let sep = if n.ends_with(|c: char| c.is_ascii_digit()) {
            "_"
        } else {
            ""
        };
        let fresh = (2u32..)
            .map(|k| format!("{n}{sep}{k}"))
            .find(|c| !taken.contains(c))
            .expect("unbounded");
        taken.insert(fresh.clone());
        renames.insert(n.clone(), fresh);
    }
    let split = renames.len();
    let mut rename = Rename(renames);
    for s in stmts.iter_mut() {
        rename.visit_statement(s);
    }
    split
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::closure::context::ClosureContext;
    use crate::ir::{Constant, LocalRef, SlotRef};

    fn local(name: &str) -> Var {
        let mut v = Var::from(name);
        v.local = Some(LocalRef {
            function: 7,
            reg: 3,
        });
        v
    }
    fn slot(name: &str) -> Var {
        let mut v = Var::from(name);
        v.slot = Some(SlotRef { owner: 7, slot: 1 });
        v
    }
    fn read(v: Var) -> Expression {
        Expression::Value(Value::Binding(Binding::Variable(v)))
    }
    fn set(v: Var, value: Expression) -> Statement {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(v)),
            value,
        }
    }
    fn one() -> Expression {
        Expression::constant(Constant::Integer(1))
    }
    fn split(stmts: &mut [Statement]) -> usize {
        split_in(stmts, false)
    }
    fn split_in(stmts: &mut [Statement], module: bool) -> usize {
        split_temporaries(
            7,
            stmts,
            &ScopeIndex::new(&ClosureContext::default()),
            HashSet::from(["push".to_string()]),
            module,
            || HashSet::from(["obj2".to_string()]),
            &|_| false,
        )
    }

    // num(slot) = 1; num(temporary) = 1; return num(temporary)
    #[test]
    fn a_temporary_spelled_like_an_own_slot_takes_another_name() {
        let mut stmts = vec![
            set(slot("num"), one()),
            set(local("num"), one()),
            Statement::Return(Some(read(local("num")))),
        ];
        assert_eq!(split(&mut stmts), 1);
        assert_eq!(
            stmts,
            vec![
                set(slot("num"), one()),
                set(local("num2"), one()),
                Statement::Return(Some(read(local("num2")))),
            ]
        );
    }

    // Only a nested function stores the slot `push`.
    #[test]
    fn a_slot_the_body_does_not_mention_keeps_its_name_too() {
        let mut stmts = vec![set(local("push"), one())];
        assert_eq!(split(&mut stmts), 1);
        assert_eq!(stmts[0], set(local("push2"), one()));
    }

    // An import is a temporary and a slot of one name; `push` is none.
    #[test]
    fn a_module_body_splits_only_from_slots_it_does_not_mention() {
        let mut stmts = vec![
            set(slot("num"), one()),
            set(local("num"), one()),
            set(local("push"), one()),
        ];
        assert_eq!(split_in(&mut stmts, true), 1);
        assert_eq!(stmts[1], set(local("num"), one()));
        assert_eq!(stmts[2], set(local("push2"), one()));
    }

    // `obj2` is a variable of an enclosing function.
    #[test]
    fn a_fresh_name_is_none_an_enclosing_scope_owns() {
        let mut stmts = vec![set(slot("obj"), one()), set(local("obj"), one())];
        assert_eq!(split(&mut stmts), 1);
        assert_eq!(stmts[1], set(local("obj3"), one()));
    }

    // num(temporary) = 1; num(slot) = num(temporary): one variable.
    #[test]
    fn a_temporary_stored_into_the_slot_keeps_the_name() {
        let mut stmts = vec![
            set(local("num"), one()),
            set(slot("num"), read(local("num"))),
        ];
        let before = stmts.clone();
        assert_eq!(split(&mut stmts), 0);
        assert_eq!(stmts, before);
    }
}
