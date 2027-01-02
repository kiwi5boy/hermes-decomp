// HBC 96 and older make a literal with its leading constants and add the other
// properties one by one:
//
//   obj = { a: 1 };            // NewObjectWithBuffer
//   t = f();
//   obj.b = t;                 // PutNewOwnById: only a literal's property
//   obj.c = 2;                 // PutById: any assignment
//
// From HBC 97 the literal is whole from the start, `{ a: 1, b: null }`, and its
// passes (`sink.rs`, `slot_fills.rs`) put the values in. `open_own_stores` gives an
// older literal the same form, a `null` for each property of its own, and
// `close_own_stores` takes back the ones that are still stored below.

use super::slot_fills::{
    is_placeholder, obj_of_literal, object_properties_mut, ObjRef, Reassigned,
};
use crate::ir::{
    AssignTarget, Binding, Constant, Expression, ObjectProperty, PropertyKey, Statement, Value,
};
use std::collections::HashMap;

pub fn open_own_stores(statements: &mut [Statement]) {
    each_list(statements, &mut |list| {
        for (literal, keys) in own_stores(list) {
            let Some(properties) = object_properties_mut(&mut list[literal]) else {
                continue;
            };
            for key in keys {
                // A computed key may be the same property.
                if properties.iter().any(|p| p.key.is_named(&key)) {
                    continue;
                }
                properties.push(ObjectProperty {
                    key: PropertyKey::Ident(key),
                    value: Expression::constant(Constant::Null),
                });
            }
        }
    });
}

// A `null` before a property that has its value keeps its place, as the order of the
// keys is the source's.
pub fn close_own_stores(statements: &mut [Statement]) {
    each_list(statements, &mut |list| {
        for (literal, keys) in own_stores(list) {
            let Some(properties) = object_properties_mut(&mut list[literal]) else {
                continue;
            };
            while properties.last().is_some_and(|p| {
                is_placeholder(&p.value) && keys.iter().any(|key| p.key.is_named(key))
            }) {
                properties.pop();
            }
        }
    });
}

fn each_list(statements: &mut [Statement], f: &mut impl FnMut(&mut [Statement])) {
    for s in statements.iter_mut() {
        crate::ir::map_nested_bodies_mut(s, |mut body| {
            each_list(&mut body, f);
            body
        });
    }
    f(statements);
}

// Each literal of the list that stores below it add to, and the keys, in order.
fn own_stores(list: &[Statement]) -> Vec<(usize, Vec<String>)> {
    let mut literals: HashMap<ObjRef, usize> = HashMap::new();
    let mut found: HashMap<usize, Vec<String>> = HashMap::new();
    for (i, s) in list.iter().enumerate() {
        if let Some(obj) = obj_of_literal(s) {
            literals.insert(obj, i);
            continue;
        }
        if let Statement::Assign {
            target:
                target @ AssignTarget::Member {
                    object: Expression::Value(Value::Binding(object)),
                    property,
                    own: true,
                },
            ..
        } = s
        {
            let obj = match object {
                Binding::Register(r) => ObjRef::Register(*r),
                Binding::Variable(v) => ObjRef::Name(v.name.clone()),
                Binding::ClosureVar { .. } => continue,
            };
            if let Some(&literal) = literals.get(&obj) {
                if !super::stores_elsewhere(&list[literal], target) {
                    found.entry(literal).or_default().push(property.clone());
                }
            }
            continue;
        }
        if !literals.is_empty() {
            let set = Reassigned::of(s);
            literals.retain(|obj, _| !set.contains(obj));
        }
    }
    let mut found: Vec<_> = found.into_iter().collect();
    found.sort_by_key(|(literal, _)| *literal);
    found
}
