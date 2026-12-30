// Whose method a function that reads `super` is.
//
// hermesc looks a `super` property up from the method's home object, which the body
// names: `const p = Object.getPrototypeOf(home);`. That read is what tells a method of a
// literal from an arrow in it, whose `super` is the enclosing method's
// (`{ a: () => super.x }`) and must stay an arrow. It is worked out once, from the
// bodies, before any of them is text; what is left of the read says nothing `super`
// does not, and goes where nothing uses it.

use crate::ir::{Binding, Expression, Statement, Value, Visitor};
use std::collections::{BTreeMap, BTreeSet};

// The names a function's body has for its home object, by function.
pub type MethodHomes = BTreeMap<u32, BTreeSet<String>>;

type Bodies = BTreeMap<u32, (Vec<String>, Vec<Statement>)>;

// The variable `e` asks for the parent of.
fn parent_of(e: &Expression) -> Option<&str> {
    let Expression::Call { callee, arguments } = e else {
        return None;
    };
    let Expression::Member {
        object, property, ..
    } = callee.as_ref()
    else {
        return None;
    };
    let of_object = match object.as_ref() {
        Expression::Value(Value::Binding(Binding::Variable(v))) => v.name == "Object",
        Expression::Member {
            object, property, ..
        } => {
            matches!(object.as_ref(), Expression::Value(Value::Global))
                && property.is_named("Object")
        }
        _ => false,
    };
    match arguments.as_slice() {
        [Expression::Value(Value::Binding(Binding::Variable(v)))]
            if of_object && property.is_named("getPrototypeOf") =>
        {
            Some(&v.name)
        }
        _ => None,
    }
}

#[derive(Default)]
struct Facts {
    reads_super: bool,
    parents_of: BTreeSet<String>,
    declared: BTreeSet<String>,
    // How often each variable is read, and the functions created.
    read: BTreeMap<String, usize>,
    creates: BTreeSet<u32>,
}

impl<'a> Visitor<'a> for Facts {
    fn visit_binding_def(&mut self, name: &'a str) {
        self.declared.insert(name.to_string());
    }

    fn visit_expression(&mut self, e: &'a Expression) {
        match e {
            Expression::Value(Value::Super) => self.reads_super = true,
            Expression::Value(Value::Binding(Binding::Variable(v))) => {
                *self.read.entry(v.name.clone()).or_default() += 1;
            }
            Expression::Function { id, .. } => {
                self.creates.insert(id.0);
            }
            _ => {}
        }
        if let Some(home) = parent_of(e) {
            self.parents_of.insert(home.to_string());
        }
        self.walk_expression(e);
    }
}

fn facts(body: &[Statement]) -> Facts {
    let mut f = Facts::default();
    for s in body {
        f.visit_statement(s);
    }
    f
}

// `referenced_by`: the functions that create each function. A method whose `super` is
// only read by an arrow in it is a method of the same object: the name goes out to every
// function around, up to the one that declares it.
pub fn method_homes(bodies: &Bodies, referenced_by: &BTreeMap<u32, Vec<u32>>) -> MethodHomes {
    use rayon::prelude::*;
    let mut left: Vec<(u32, String)> = bodies
        .par_iter()
        .filter(|(_, (_, body))| reads_super(body))
        .flat_map_iter(|(&id, (_, body))| {
            facts(body)
                .parents_of
                .into_iter()
                .map(move |home| (id, home))
        })
        .collect();
    let mut homes = MethodHomes::new();
    while let Some((id, home)) = left.pop() {
        let declares = bodies.get(&id).is_some_and(|(params, body)| {
            params.contains(&home) || facts(body).declared.contains(&home)
        });
        if declares || !homes.entry(id).or_default().insert(home.clone()) {
            continue;
        }
        let around = referenced_by.get(&id).into_iter().flatten();
        left.extend(around.map(|&f| (f, home.clone())));
    }
    homes.retain(|_, names| !names.is_empty());
    homes
}

pub fn reads_super(body: &[Statement]) -> bool {
    struct S(bool);
    impl<'a> Visitor<'a> for S {
        fn visit_expression(&mut self, e: &'a Expression) {
            self.0 |= matches!(e, Expression::Value(Value::Super));
            if !self.0 {
                self.walk_expression(e);
            }
        }
    }
    let mut s = S(false);
    for stmt in body {
        s.visit_statement(stmt);
    }
    s.0
}

// Drops the parent reads nothing uses from the functions that read `super`.
pub fn drop_parent_reads(bodies: &mut Bodies, homes: &MethodHomes) {
    for id in homes.keys() {
        let Some((_, body)) = bodies.get(id) else {
            continue;
        };
        let own = facts(body);
        if own.parents_of.is_empty() {
            continue;
        }
        // A function created here may read the name too.
        let mut read = own.read;
        let mut seen = BTreeSet::from([*id]);
        let mut below: Vec<u32> = own.creates.into_iter().collect();
        while let Some(f) = below.pop() {
            if !seen.insert(f) {
                continue;
            }
            if let Some((_, body)) = bodies.get(&f) {
                let f = facts(body);
                below.extend(f.creates);
                for (name, n) in f.read {
                    *read.entry(name).or_default() += n;
                }
            }
        }
        if let Some((_, body)) = bodies.get_mut(id) {
            drop_unused(body, &read);
        }
    }
}

fn drop_unused(body: &mut Vec<Statement>, read: &BTreeMap<String, usize>) {
    body.retain(|s| {
        !matches!(s, Statement::Let { name, value, .. }
            if parent_of(value).is_some() && !read.contains_key(&name.name))
    });
    for s in body {
        crate::ir::map_nested_bodies_mut(s, |mut b| {
            drop_unused(&mut b, read);
            b
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{Var, VarKind};

    fn var(n: &str) -> Expression {
        Expression::Value(Value::Binding(Binding::Variable(Var::free(n))))
    }
    fn parent_read(of: Expression) -> Statement {
        Statement::Let {
            name: "p".into(),
            value: Expression::call(
                Expression::member(var("Object"), "getPrototypeOf"),
                vec![of],
            ),
            kind: VarKind::Const,
        }
    }
    fn super_call() -> Statement {
        let greet = Expression::member(Expression::Value(Value::Super), "greet");
        Statement::Expr(Expression::call(greet, vec![]))
    }
    fn bodies(list: Vec<(u32, Vec<Statement>)>) -> Bodies {
        list.into_iter().map(|(id, b)| (id, (vec![], b))).collect()
    }

    // An arrow's `super` belongs to the method around the literal.
    #[test]
    fn only_a_read_through_the_home_object_makes_a_method() {
        let of = |b| method_homes(&bodies(vec![(1, b)]), &BTreeMap::new());
        let homes = of(vec![parent_read(var("obj3")), super_call()]);
        assert_eq!(
            homes,
            BTreeMap::from([(1, BTreeSet::from(["obj3".into()]))])
        );
        assert!(of(vec![super_call()]).is_empty());
        assert!(of(vec![parent_read(var("obj3"))]).is_empty());
    }

    // `make() { const obj3 = { greet() { return () => super.greet(); } }; }`
    #[test]
    fn the_home_goes_out_to_the_function_that_declares_it() {
        let object = Statement::Let {
            name: "obj3".into(),
            value: Expression::Object { properties: vec![] },
            kind: VarKind::Const,
        };
        let list = bodies(vec![
            (1, vec![parent_read(var("obj3")), super_call()]),
            (2, vec![]),
            (3, vec![object]),
            (4, vec![]),
        ]);
        let around = BTreeMap::from([(1, vec![2]), (2, vec![3]), (3, vec![4])]);
        let homes = method_homes(&list, &around);
        assert_eq!(homes.keys().copied().collect::<Vec<_>>(), [1, 2]);
    }

    #[test]
    fn a_parent_read_goes_only_when_nothing_uses_it() {
        let left = |body: Vec<Statement>| {
            let mut list = bodies(vec![(1, body)]);
            let homes = MethodHomes::from([(1, BTreeSet::from(["obj3".to_string()]))]);
            drop_parent_reads(&mut list, &homes);
            list[&1].1.len()
        };
        assert_eq!(left(vec![parent_read(var("obj3")), super_call()]), 1);
        let uses = Statement::Expr(Expression::call(var("f"), vec![var("p")]));
        assert_eq!(left(vec![parent_read(var("obj3")), super_call(), uses]), 3);
        let of_a_call = parent_read(Expression::call(var("f"), vec![]));
        assert_eq!(left(vec![of_a_call, super_call()]), 2);
    }
}
