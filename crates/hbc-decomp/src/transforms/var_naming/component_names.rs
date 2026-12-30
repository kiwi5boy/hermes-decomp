// Names for variables used as JSX tags. A lowercase tag is an intrinsic, the string and
// not the variable, so an element whose tag is a lowercase name cannot be written as
// JSX: the source's variable was capitalised. Two shapes lose the capital:
//
// - a slot filled from the component, through a register (`tmp = Screen; closure_0 =
//   tmp`) or, once that copy is folded, directly. A shared body reads it, printed
//   under each creator's own slot, so it is the store that is looked at, not the tag;
// - a local named after the call it came from (`rNSentryOnDrawReporter =
//   getRNSentryOnDrawReporter()`).

use crate::analysis::closure::rename::{names_in_bodies, rename_local, rename_slots};
use crate::analysis::ClosureContext;
use crate::ir::{
    AssignTarget, Binding, Constant, Expression, LocalRef, SlotRef, Statement, Value, Var, Visitor,
};
use std::collections::{BTreeMap, BTreeSet, HashMap};

// How many numbers to try after a component's name before leaving a slot as it is.
const TRIES: u32 = 9;

fn variable(e: &Expression) -> Option<&Var> {
    match e {
        Expression::Value(Value::Binding(Binding::Variable(v))) => Some(v),
        _ => None,
    }
}

fn capitalised(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_uppercase())
        && name.contains(|c: char| c.is_ascii_lowercase())
}

// What each slot and local is written, `None` once it has a second value or one that
// is no plain variable; and the lowercase locals that are tags.
#[derive(Default)]
struct Found {
    slots: BTreeMap<SlotRef, Option<Var>>,
    locals: HashMap<LocalRef, Option<Var>>,
    tags: BTreeMap<LocalRef, String>,
}

impl Found {
    fn write(&mut self, to: &Var, value: Option<&Expression>) {
        let value = value.and_then(variable).cloned();
        match (to.slot, to.local) {
            (Some(s), _) => {
                self.slots
                    .entry(s)
                    .and_modify(|v| *v = None)
                    .or_insert(value);
            }
            (None, Some(l)) => {
                self.locals
                    .entry(l)
                    .and_modify(|v| *v = None)
                    .or_insert(value);
            }
            _ => {}
        }
    }
}

impl<'a> Visitor<'a> for Found {
    fn visit_statement(&mut self, s: &'a Statement) {
        match s {
            Statement::Let { name, value, .. }
                if !matches!(
                    value,
                    Expression::Value(Value::Constant(Constant::Undefined))
                ) =>
            {
                self.write(name, Some(value));
            }
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(v)),
                value,
            } => {
                self.write(v, Some(value));
                self.visit_expression(value);
                return;
            }
            _ => {}
        }
        self.walk_statement(s);
    }
    fn visit_expression(&mut self, e: &'a Expression) {
        if let Expression::JSXElement { tag, .. } = e {
            if let Some(v) = variable(tag).filter(|_| tag.jsx_tag_text().is_none()) {
                if let (None, Some(l)) = (v.slot, v.local.filter(|l| !l.is_param())) {
                    self.tags.insert(l, v.name.clone());
                }
            }
        }
        self.walk_expression(e);
    }
    // Any other target: a destructuring, a loop's variable.
    fn visit_assign_target(&mut self, t: &'a AssignTarget) {
        if let AssignTarget::Binding(Binding::Variable(v)) = t {
            self.write(v, None);
        }
        self.walk_assign_target(t);
    }
}

pub fn name_components(
    all_ir: &mut BTreeMap<u32, Vec<Statement>>,
    ctx: &mut ClosureContext,
    params: &BTreeMap<u32, Vec<Option<String>>>,
) -> usize {
    let mut found = Found::default();
    for s in all_ir.values().flatten() {
        found.visit_statement(s);
    }
    let mut wanted: Vec<(SlotRef, String)> = Vec::new();
    for (slot, value) in &found.slots {
        if !crate::ir::placeholder::is_slot_placeholder(&ctx.own_slot_name(slot.owner, slot.slot)) {
            continue;
        }
        let Some(value) = value.as_ref() else {
            continue;
        };
        let copied = value
            .local
            .filter(|_| value.slot.is_none())
            .and_then(|l| found.locals.get(&l)?.as_ref());
        let component = [Some(value), copied]
            .into_iter()
            .flatten()
            .find(|v| capitalised(&v.name));
        if let Some(c) = component {
            wanted.push((*slot, c.name.clone()));
        }
    }
    let mut done = 0;
    for number in 2..2 + TRIES {
        let asked: Vec<(SlotRef, String)> = wanted
            .iter()
            .map(|(s, name)| (*s, format!("{name}{number}")))
            .collect();
        let renamed = rename_slots(all_ir, ctx, &asked, params);
        done += renamed.slots.len();
        let left: BTreeSet<SlotRef> = renamed.refused.iter().map(|r| r.0).collect();
        wanted.retain(|(s, _)| left.contains(s));
        if wanted.is_empty() {
            break;
        }
    }
    if !found.tags.is_empty() {
        let bodies: Vec<u32> = all_ir.keys().copied().collect();
        let mut used = names_in_bodies(all_ir, &bodies);
        for (local, name) in found.tags {
            let mut rest = name.chars();
            let first = rest.next().unwrap_or('C').to_ascii_uppercase();
            let name = format!("{first}{}", rest.as_str());
            if used.insert(name.clone()) {
                done += usize::from(rename_local(all_ir, local, &name) > 0);
            }
        }
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(to: Var, value: Expression) -> Statement {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(to)),
            value,
        }
    }
    fn read(v: Var) -> Expression {
        Expression::Value(Value::Binding(Binding::Variable(v)))
    }
    fn local(name: &str, reg: u32) -> Var {
        Var::with_local(name, LocalRef { function: 1, reg })
    }
    fn slot() -> Var {
        Var::with_slot("closure_0", Some(SlotRef { owner: 1, slot: 0 }))
    }

    #[test]
    fn a_slot_filled_through_a_copy_of_a_component_is_named_after_it() {
        let body = |second: Option<Statement>| {
            let mut b = vec![
                set(local("tmp4", 4), read("Screen".into())),
                set(slot(), read(local("tmp4", 4))),
            ];
            b.extend(second);
            BTreeMap::from([(1, b), (2, vec![Statement::Expr(read(slot()))])])
        };
        let mut ctx = ClosureContext::default();
        ctx.parent_function.insert(2, 1);
        let mut ir = body(None);
        let run = |ir: &mut _| name_components(ir, &mut ctx.clone(), &BTreeMap::new());
        assert_eq!(run(&mut ir), 1);
        assert_eq!(ir[&2][0].to_string(), "Screen2;");
        // The copy folded, the slot is filled from the component itself.
        let mut ir = BTreeMap::from([
            (1, vec![set(slot(), read("Screen".into()))]),
            (2, vec![Statement::Expr(read(slot()))]),
        ]);
        assert_eq!(run(&mut ir), 1);
        assert_eq!(ir[&2][0].to_string(), "Screen2;");
        // Not once it holds something else too.
        let mut ir = body(Some(set(slot(), Expression::constant(Constant::Null))));
        assert_eq!(run(&mut ir), 0);
    }

    #[test]
    fn a_lowercase_local_used_as_a_tag_is_capitalised() {
        let element = Expression::JSXElement {
            tag: Box::new(read(local("reporter", 3))),
            attributes: vec![],
            children: vec![],
        };
        let mut ir = BTreeMap::from([(1, vec![Statement::Return(Some(element))])]);
        let mut ctx = ClosureContext::default();
        assert_eq!(name_components(&mut ir, &mut ctx, &BTreeMap::new()), 1);
        assert!(ir[&1][0].to_string().contains("<Reporter"));
    }
}
