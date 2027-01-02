// The functions of an object literal that are not methods: `{ P: function (t) { … } }`.
// `{ P(t) { … } }` reads better, but a method has no `prototype` and `new` throws on it.
// The header tells the two apart (a method prohibits `new`). Bundles compiled to ES5 have
// no methods at all, so such a function prints as one unless something may construct it:
// its name starts with a capital, or `new x.init()` or `x.init.prototype` is in the bundle.
use crate::file::BytecodeFile;
use crate::ir::{
    AssignTarget, Binding, Constant, Expression, PropertyKey, Statement, Value, Visitor,
};
use std::collections::{BTreeMap, BTreeSet, HashSet};

pub(super) fn constructed_functions(
    file: &BytecodeFile,
    prepared: &BTreeMap<u32, (Vec<String>, Vec<Statement>)>,
    origin: impl Fn(u32) -> u32,
    named: impl Fn(u32) -> Option<String>,
) -> BTreeSet<u32> {
    use rayon::prelude::*;
    let names: HashSet<&str> = prepared
        .par_iter()
        .map(|(_, (_, body))| {
            let mut found = Constructed::default();
            body.iter().for_each(|s| found.visit_statement(s));
            let of_property = found.variables.intersection(&found.read).copied();
            found.members.extend(of_property);
            found.members
        })
        .reduce(HashSet::new, |mut a, b| {
            a.extend(b);
            a
        });
    (prepared.keys().copied())
        .filter(|&f| {
            let header = file.function_headers.get(origin(f) as usize);
            header.is_some_and(|h| !h.prohibit_construct() && !h.prohibit_call())
                && named(origin(f)).is_some_and(|n| {
                    let first = n.trim_start_matches(['_', '$']).chars().next();
                    first.is_some_and(char::is_uppercase) || names.contains(n.as_str())
                })
        })
        .collect()
}

// What a body calls `new` on or takes the `prototype` of. A variable says something about
// a property only where the body also reads one of that name (`init = x.init`): a
// parameter called `value` does not.
#[derive(Default)]
struct Constructed<'b> {
    members: HashSet<&'b str>,
    variables: HashSet<&'b str>,
    read: HashSet<&'b str>,
}

impl<'b> Constructed<'b> {
    fn add(&mut self, e: &'b Expression) {
        match e {
            Expression::Value(Value::Binding(Binding::Variable(v))) => {
                self.variables.insert(v.name.as_str());
            }
            Expression::Member { property, .. } => self.members.extend(name_of(property)),
            _ => {}
        }
    }
}

fn name_of(key: &PropertyKey) -> Option<&str> {
    match key {
        PropertyKey::Ident(n) | PropertyKey::String(n) => Some(n),
        PropertyKey::Computed(e) => match e.as_ref() {
            Expression::Value(Value::Constant(Constant::String(n))) => Some(n),
            _ => None,
        },
        PropertyKey::Index(_) => None,
    }
}

impl<'b> Visitor<'b> for Constructed<'b> {
    fn visit_expression(&mut self, e: &'b Expression) {
        match e {
            Expression::New { callee, .. } => self.add(callee),
            Expression::Member {
                object, property, ..
            } => match name_of(property) {
                Some("prototype") => self.add(object),
                name => self.read.extend(name),
            },
            _ => {}
        }
        self.walk_expression(e);
    }
    fn visit_assign_target(&mut self, t: &'b AssignTarget) {
        match t {
            AssignTarget::Member {
                object, property, ..
            } if property == "prototype" => {
                self.add(object);
            }
            AssignTarget::DestructuringObject(properties)
            | AssignTarget::DestructuringObjectRest { properties, .. } => {
                (self.read).extend(properties.iter().map(|(key, ..)| key.as_str()));
            }
            _ => {}
        }
        self.walk_assign_target(t);
    }
}
