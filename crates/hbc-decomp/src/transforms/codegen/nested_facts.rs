// What a module or a class asks about the functions in it, worked out from their bodies
// before they print: the module may be printed from the cache, which has only their text.
use crate::ir::{Binding, Constant, Expression, PropertyKey, Statement, Value, Visitor};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct NestedFacts {
    // Functions named `get` or nothing, without parameters: what a descriptor's
    // getter does.
    pub(super) getters: BTreeMap<u32, Vec<Statement>>,
    // The private names (`#field`) each function and those in it use.
    pub(super) private: BTreeMap<u32, BTreeSet<String>>,
    // Those that say `"default"`, themselves or in a function they make.
    pub(super) says_default: BTreeSet<u32>,
}

type Body = (Vec<String>, Vec<Statement>);

impl NestedFacts {
    // `named`: the name a function prints with.
    pub fn of<'b>(
        bodies: impl Iterator<Item = (&'b u32, &'b Body)>,
        named: impl Fn(u32) -> Option<String> + Sync,
    ) -> Self {
        use rayon::prelude::*;
        let bodies: Vec<(&u32, &Body)> = bodies.collect();
        let said: Vec<(u32, Said)> = (bodies.par_iter())
            .map(|(&id, (_, body))| (id, Said::of(body)))
            .collect();
        let mut makers: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        for (id, said) in &said {
            for &made in &said.makes {
                makers.entry(made).or_default().push(*id);
            }
        }
        let mut facts = NestedFacts::default();
        let mut todo: Vec<(u32, BTreeSet<String>, bool)> = (said.into_iter())
            .filter(|(_, s)| s.default || !s.private.is_empty())
            .map(|(id, s)| (id, s.private, s.default))
            .collect();
        while let Some((id, private, default)) = todo.pop() {
            let mut new = default && facts.says_default.insert(id);
            if !private.is_empty() {
                let known = facts.private.entry(id).or_default();
                let before = known.len();
                known.extend(private.iter().cloned());
                new |= known.len() > before;
            }
            if new {
                for &by in makers.get(&id).into_iter().flatten() {
                    todo.push((by, private.clone(), default));
                }
            }
        }
        facts.getters = (bodies.par_iter())
            .filter(|(&id, (params, body))| {
                params.is_empty() && returns(body) && named(id).is_none_or(|n| n == "get")
            })
            .map(|(&id, (_, body))| (id, body.clone()))
            .collect();
        facts
    }
}

fn returns(body: &[Statement]) -> bool {
    struct R(bool);
    impl<'b> Visitor<'b> for R {
        fn visit_statement(&mut self, s: &'b Statement) {
            self.0 |= matches!(s, Statement::Return(Some(_)));
            self.walk_statement(s);
        }
    }
    let mut r = R(false);
    body.iter().for_each(|s| r.visit_statement(s));
    r.0
}

// What one body says itself.
#[derive(Default)]
pub(super) struct Said {
    pub(super) private: BTreeSet<String>,
    pub(super) makes: BTreeSet<u32>,
    default: bool,
}

impl Said {
    pub(super) fn of(body: &[Statement]) -> Self {
        let mut said = Said::default();
        body.iter().for_each(|s| said.visit_statement(s));
        said
    }
}

impl<'b> Visitor<'b> for Said {
    fn visit_statement(&mut self, s: &'b Statement) {
        // The walk leaves a class's bodies out.
        if let Statement::Class {
            constructor,
            methods,
            ..
        } = s
        {
            constructor.iter().for_each(|c| self.visit_statement(c));
            for m in methods {
                self.visit_expression(&m.value);
                m.body
                    .iter()
                    .flatten()
                    .for_each(|s| self.visit_statement(s));
            }
        }
        self.walk_statement(s);
    }
    fn visit_expression(&mut self, e: &'b Expression) {
        match e {
            Expression::Value(Value::Binding(Binding::Variable(v))) if v.name.starts_with('#') => {
                self.private.insert(v.name.clone());
            }
            Expression::Value(Value::Constant(Constant::String(s))) => {
                self.default |= s == "default";
            }
            Expression::Member {
                property: PropertyKey::String(s),
                ..
            } => self.default |= s == "default",
            Expression::Function { id, .. } => {
                self.makes.insert(id.0);
            }
            _ => {}
        }
        self.walk_expression(e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{FunctionId, Var};

    fn body(e: Expression) -> Body {
        (Vec::new(), vec![Statement::Return(Some(e))])
    }
    fn private(name: &str) -> Expression {
        let key = Expression::Value(Value::Binding(Binding::Variable(Var::from(
            name.to_string(),
        ))));
        Expression::Member {
            object: Box::new(Expression::Value(Value::This)),
            property: PropertyKey::Computed(Box::new(key)),
            optional: false,
        }
    }
    fn makes(id: u32) -> Expression {
        Expression::Function {
            id: FunctionId(id),
            name: None,
            is_arrow: false,
            is_async: false,
            is_generator: false,
            env: None,
        }
    }

    #[test]
    fn a_function_has_what_those_in_it_say() {
        let text = |s: &str| Expression::constant(Constant::String(s.to_string()));
        let bodies = BTreeMap::from([
            (1, body(makes(2))),
            (
                2,
                body(Expression::Array {
                    elements: vec![Some(makes(3)), Some(private("#r")), Some(makes(1))],
                }),
            ),
            (3, body(text("default"))),
            (4, body(text("#no default"))),
        ]);
        let facts = NestedFacts::of(bodies.iter(), |f| (f == 4).then(|| "named".to_string()));
        assert_eq!(facts.private.keys().copied().collect::<Vec<_>>(), [1, 2]);
        assert!(facts.private[&1].contains("#r"));
        assert_eq!(facts.says_default, BTreeSet::from([1, 2, 3]));
        assert_eq!(facts.getters.keys().copied().collect::<Vec<_>>(), [1, 2, 3]);
    }
}
