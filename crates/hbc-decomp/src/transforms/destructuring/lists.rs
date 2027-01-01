// Which registers of a function hold a list.
//
// `a = x[0]; b = x[1]` may print as `[a, b] = x` only where `x` is one: the pattern asks
// `x` for its iterator, which an object with numbered keys does not have, and a text gives
// its characters where the reads give its code units. Null and undefined throw either way.

use super::utils::get_index;
use crate::ir::{
    AssignTarget, BinaryOp, Binding, Constant, Expression, PropertyKey, Statement, Value, Visitor,
};
use std::collections::{HashMap, HashSet};

// Methods whose result is a list, whatever they are called on.
const LIST_METHODS: &[&str] = &[
    "split", "match", "exec", "map", "filter", "splice", "flat", "flatMap",
];
// A list when what they are called on is one; a text has some of them too.
const SAME_KIND: &[&str] = &["slice", "concat", "sort", "reverse"];
// React's hooks that return a pair or more.
const HOOKS: &[&str] = &[
    "useState",
    "useReducer",
    "useTransition",
    "useOptimistic",
    "useActionState",
];

// For each register read at index 0 how many elements from the start are a list's:
// `usize::MAX` for a list of its own, the `n` of `_slicedToArray(x, n)` for what that gives.
#[derive(Default)]
pub struct Lists(HashMap<u32, usize>);

// What a register is given; `None` for a loop variable, a pattern's element or a caught error.
type Given<'a> = HashMap<u32, Vec<Option<&'a Expression>>>;

impl Lists {
    pub fn of(stmts: &[Statement]) -> Self {
        let mut seen = Seen::default();
        stmts.iter().for_each(|s| seen.visit_statement(s));
        let Seen { given, indexed } = seen;
        Lists(
            indexed
                .into_iter()
                .map(|r| (r, elements(r, &given)))
                .filter(|(_, n)| *n > 0)
                .collect(),
        )
    }

    // Whether the first `count` elements of `e` may be read by a pattern.
    pub fn holds(&self, e: &Expression, count: usize) -> bool {
        match e {
            Expression::Value(Value::Arguments) => true,
            Expression::Value(Value::Binding(Binding::Register(r))) => {
                self.0.get(r).is_some_and(|n| *n >= count)
            }
            _ => false,
        }
    }
}

#[derive(Default)]
struct Seen<'a> {
    given: Given<'a>,
    indexed: HashSet<u32>,
}

impl<'a> Visitor<'a> for Seen<'a> {
    fn visit_statement(&mut self, s: &'a Statement) {
        if let Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(r)),
            value,
        } = s
        {
            self.given.entry(*r).or_default().push(Some(value));
            self.visit_expression(value);
        } else {
            self.walk_statement(s);
        }
    }

    fn visit_expression(&mut self, e: &'a Expression) {
        if let Expression::Member {
            object, property, ..
        } = e
        {
            if let (Some(r), Some(0)) = (register(object), get_index(property)) {
                self.indexed.insert(r);
            }
        }
        self.walk_expression(e);
    }

    fn visit_assign_target(&mut self, target: &'a AssignTarget) {
        if let AssignTarget::Binding(Binding::Register(r)) = target {
            self.given.entry(*r).or_default().push(None);
        }
        self.walk_assign_target(target);
    }

    fn visit_binding_def(&mut self, name: &'a str) {
        if let Some(r) = name.strip_prefix('r').and_then(|n| n.parse().ok()) {
            self.given.entry(r).or_default().push(None);
        }
    }
}

fn register(e: &Expression) -> Option<u32> {
    match e {
        Expression::Value(Value::Binding(Binding::Register(r))) => Some(*r),
        _ => None,
    }
}

// The fewest elements any value that reaches `r` has for certain.
fn elements(r: u32, given: &Given) -> usize {
    let mut least = usize::MAX;
    let mut reached = HashSet::from([r]);
    let mut registers = vec![r];
    while let Some(r) = registers.pop() {
        let Some(values) = given.get(&r) else {
            return 0;
        };
        let mut values = values.clone();
        while let Some(value) = values.pop() {
            match value.map_or(Kind::Unknown, |e| kind(e, given)) {
                Kind::Unknown => return 0,
                Kind::List(n) => least = least.min(n),
                Kind::As(e) => match register(e) {
                    Some(r) => {
                        if reached.insert(r) {
                            registers.push(r);
                        }
                    }
                    None => values.push(Some(e)),
                },
                Kind::Either(a, b) => values.extend([Some(a), Some(b)]),
            }
        }
    }
    least
}

enum Kind<'a> {
    List(usize),
    As(&'a Expression),
    Either(&'a Expression, &'a Expression),
    Unknown,
}

fn kind<'a>(e: &'a Expression, given: &Given) -> Kind<'a> {
    match e {
        Expression::Array { .. } | Expression::Value(Value::Arguments) => Kind::List(usize::MAX),
        // No pattern and no read takes an element of these.
        Expression::Value(Value::Constant(Constant::Null | Constant::Undefined)) => {
            Kind::List(usize::MAX)
        }
        Expression::Value(Value::Binding(Binding::Register(_))) => Kind::As(e),
        Expression::Conditional {
            then_expr,
            else_expr,
            ..
        } => Kind::Either(then_expr, else_expr),
        Expression::Binary {
            op: BinaryOp::LogicalOr,
            left,
            right,
        } => Kind::Either(left, right),
        Expression::New { callee, .. } | Expression::Call { callee, .. }
            if is_global(callee, "Array", given) =>
        {
            Kind::List(usize::MAX)
        }
        Expression::Call { callee, arguments } => call(callee, arguments, given),
        _ => Kind::Unknown,
    }
}

fn call<'a>(callee: &'a Expression, arguments: &[Expression], given: &Given) -> Kind<'a> {
    // Babel's `_slicedToArray(x, 2)`, known by its count: the helper is another module's
    // here, and nothing else an app calls so is read from index 0 up to that count.
    let sliced = || match arguments {
        // The first is the call's `this`.
        [_, _, n] => get_index(&PropertyKey::Computed(Box::new(n.clone())))
            .and_then(|n| usize::try_from(n).ok())
            .map_or(Kind::Unknown, Kind::List),
        _ => Kind::Unknown,
    };
    let Expression::Member {
        object, property, ..
    } = callee
    else {
        return sliced();
    };
    let PropertyKey::Ident(method) = property else {
        return Kind::Unknown;
    };
    let method = method.as_str();
    let list = LIST_METHODS.contains(&method)
        || HOOKS.contains(&method)
        || (matches!(method, "from" | "of") && is_global(object, "Array", given))
        || (matches!(method, "keys" | "values" | "entries") && is_global(object, "Object", given));
    match method {
        _ if list => Kind::List(usize::MAX),
        "default" => sliced(),
        _ if SAME_KIND.contains(&method) => Kind::As(object),
        _ => Kind::Unknown,
    }
}

// Whether `e` is the global `name`, or a register given nothing else.
fn is_global(e: &Expression, name: &str, given: &Given) -> bool {
    let e = match register(e).map(|r| given.get(&r).map(Vec::as_slice)) {
        Some(Some([Some(value)])) => value,
        Some(_) => return false,
        None => e,
    };
    match e {
        Expression::Member {
            object,
            property: PropertyKey::Ident(p),
            ..
        } => p == name && matches!(object.as_ref(), Expression::Value(Value::Global)),
        Expression::Value(Value::Binding(Binding::Variable(v))) => v == name,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reg(r: u32) -> Expression {
        Expression::Value(Value::Binding(Binding::Register(r)))
    }

    fn set(r: u32, value: Expression) -> Statement {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(r)),
            value,
        }
    }

    fn first(r: u32) -> Statement {
        Statement::Expr(Expression::Member {
            object: Box::new(reg(r)),
            property: PropertyKey::Index(0),
            optional: false,
        })
    }

    fn list() -> Expression {
        Expression::Array { elements: vec![] }
    }

    fn call(callee: Expression, arguments: Vec<Expression>) -> Expression {
        Expression::Call {
            callee: Box::new(callee),
            arguments,
        }
    }

    fn method(object: Expression, name: &str) -> Expression {
        Expression::Member {
            object: Box::new(object),
            property: PropertyKey::Ident(name.into()),
            optional: false,
        }
    }

    #[test]
    fn a_register_is_a_list_when_every_value_it_is_given_is_one() {
        // Through a copy, and round a loop.
        let both = [set(1, list()), set(2, reg(1)), set(1, reg(2)), first(2)];
        assert!(Lists::of(&both).holds(&reg(2), 3));
        let one = [set(1, list()), set(1, reg(7)), first(1)];
        assert!(!Lists::of(&one).holds(&reg(1), 1), "r7 is given nothing");
        let caught = Statement::TryCatch {
            try_body: vec![set(1, list())],
            catch_param: Some("r1".into()),
            catch_body: vec![first(1)],
            finally_body: vec![],
        };
        assert!(!Lists::of(&[caught]).holds(&reg(1), 1));
    }

    #[test]
    fn a_counted_helper_gives_as_many_as_it_was_asked_for() {
        let two = Expression::constant(Constant::Number(2.0));
        let stmts = [set(1, call(reg(5), vec![reg(7), reg(6), two])), first(1)];
        let lists = Lists::of(&stmts);
        assert!(lists.holds(&reg(1), 2));
        assert!(!lists.holds(&reg(1), 3));
    }

    #[test]
    fn a_slice_is_a_list_only_of_a_list() {
        let text = [set(1, call(method(reg(4), "slice"), vec![])), first(1)];
        assert!(!Lists::of(&text).holds(&reg(1), 1));
        let of_list = [
            set(4, call(method(reg(3), "split"), vec![])),
            set(1, call(method(reg(4), "slice"), vec![])),
            first(1),
        ];
        assert!(Lists::of(&of_list).holds(&reg(1), 1));
    }
}
