// A default made in steps, `const P = m.P; const t = new T(); x = new P(t);`, as the one
// expression it is in the source.
use super::param_defaults::variable;
use crate::ir::{
    AssignTarget, BinaryOp, Expression, MutVisitor, PropertyKey, Statement, Value, Visitor,
};
use crate::transforms::{nature_of, Changing, Nature};

pub(super) fn joined(
    steps: &[Statement],
    last: &Expression,
    changing: Changing<'_>,
) -> Option<Expression> {
    let mut whole = last.clone();
    for step in steps.iter().rev() {
        let Statement::Let { name, value, .. } = step else {
            return None;
        };
        let mut reads = Count(&name.name, 0);
        reads.visit_expression(&whole);
        match reads.1 {
            // `const _Buffer = Buffer;` beside a read of `Buffer`.
            0 if matches!(value, Expression::Value(_)) || reads_again(&whole, value) => continue,
            1 => {}
            _ => return None,
        }
        let mut before = Vec::new();
        let read = |e: &Expression| variable(e) == Some(&name.name);
        leads_to(&whole, &read, &mut before)?;
        let n = nature_of(value, changing);
        if !before.iter().all(|e| n.swaps_with(nature_of(e, changing))) {
            return None;
        }
        if !stands_as_callee(&whole, &name.name, value) {
            return None;
        }
        Put(&name.name, value).visit_expression(&mut whole);
    }
    Some(whole)
}

// `const _Buffer = globalThis.Buffer;` beside another read of it.
fn reads_again(whole: &Expression, value: &Expression) -> bool {
    struct Find<'a>(&'a Expression, bool);
    impl<'b> Visitor<'b> for Find<'_> {
        fn visit_expression(&mut self, e: &'b Expression) {
            self.1 |= e == self.0;
            self.walk_expression(e);
        }
    }
    let mut find = Find(value, false);
    find.visit_expression(whole);
    is_path(value) && find.1
}

struct Count<'a>(&'a str, usize);

impl<'b> Visitor<'b> for Count<'_> {
    fn visit_expression(&mut self, e: &'b Expression) {
        self.1 += match e {
            // Its body may read the name, and later than now.
            Expression::Function { .. } => 2,
            e => usize::from(variable(e) == Some(self.0)),
        };
        self.walk_expression(e);
    }
}

struct Put<'a>(&'a str, &'a Expression);

impl MutVisitor for Put<'_> {
    fn visit_expression(&mut self, e: &mut Expression) {
        if variable(e) == Some(self.0) {
            *e = self.1.clone();
            return;
        }
        self.walk_expression(e);
    }
}

// `const f = o.m; f()` calls `f` on nothing, and `new (f())()` is not `new f()()`.
fn stands_as_callee(e: &Expression, name: &str, value: &Expression) -> bool {
    struct Called<'a>(&'a str, &'a Expression, bool);
    impl<'b> Visitor<'b> for Called<'_> {
        fn visit_expression(&mut self, e: &'b Expression) {
            self.2 &= match e {
                Expression::Call { callee, .. } if variable(callee) == Some(self.0) => {
                    !matches!(self.1, Expression::Member { .. })
                }
                Expression::New { callee, .. } if variable(callee) == Some(self.0) => {
                    is_path(self.1)
                }
                _ => true,
            };
            self.walk_expression(e);
        }
    }
    let mut called = Called(name, value, true);
    called.visit_expression(e);
    called.2
}

// `a`, or `a.b.c`.
fn is_path(e: &Expression) -> bool {
    match e {
        Expression::Value(_) => true,
        Expression::Member {
            object,
            property: PropertyKey::Ident(_),
            optional: false,
        } => is_path(object),
        _ => false,
    }
}

// The part of a statement that is evaluated first each time it runs, and nothing but it
// before any `wanted` in it, whose value would be the same made first.
pub(super) fn first_in<'e>(
    s: &'e Statement,
    wanted: &dyn Fn(&Expression) -> Option<Expression>,
    changing: Changing<'_>,
) -> Option<&'e Expression> {
    let whole = match s {
        Statement::Let { value, .. }
        | Statement::Assign {
            target: AssignTarget::Binding(_),
            value,
        } => value,
        Statement::Expr(e)
        | Statement::Return(Some(e))
        | Statement::Throw(e)
        | Statement::If { condition: e, .. } => e,
        _ => return None,
    };
    let mut before = Vec::new();
    let found = leads_to(whole, &|e| wanted(e).is_some(), &mut before)?;
    let value = wanted(found)?;
    (before.iter())
        .all(|e| goes_above(&value, nature_of(e, changing), changing))
        .then_some(found)
}

// Whether a default can be made above something of this nature: neither changes what the
// other reads, and one that could throw stays below any code that runs.
pub(super) fn goes_above(value: &Expression, other: Nature, changing: Changing<'_>) -> bool {
    nature_of(value, changing).swaps_with(other)
        && (variable(value).is_some() || !other.runs_code())
}

// The `wanted` that is evaluated each time `e` is, and what is evaluated before it.
fn leads_to<'e>(
    e: &'e Expression,
    wanted: &dyn Fn(&Expression) -> bool,
    before: &mut Vec<&'e Expression>,
) -> Option<&'e Expression> {
    if wanted(e) {
        return Some(e);
    }
    let parts: Vec<&Expression> = match e {
        Expression::Member {
            object,
            property,
            optional: false,
        } => [object.as_ref()]
            .into_iter()
            .chain(property.computed())
            .collect(),
        Expression::Call { callee, arguments } | Expression::New { callee, arguments } => {
            [callee.as_ref()].into_iter().chain(arguments).collect()
        }
        // The right side may never run.
        Expression::Binary {
            op:
                BinaryOp::LogicalAnd
                | BinaryOp::LogicalOr
                | BinaryOp::And
                | BinaryOp::Or
                | BinaryOp::NullishCoalesce,
            left,
            ..
        } => vec![left],
        Expression::Binary { left, right, .. } => vec![left, right],
        Expression::Unary { operand, .. } | Expression::Await(operand) => vec![operand],
        // A part is made a string before the next is read.
        Expression::TemplateLiteral { expressions, .. } => expressions.iter().take(1).collect(),
        Expression::Conditional { condition, .. } => vec![condition],
        Expression::Array { elements } => elements.iter().flatten().collect(),
        Expression::Object { properties } => (properties.iter())
            .flat_map(|p| p.key.computed().into_iter().chain([&p.value]))
            .collect(),
        _ => return None,
    };
    for part in parts {
        let mut inside = Vec::new();
        if let Some(found) = leads_to(part, wanted, &mut inside) {
            before.extend(inside);
            return Some(found);
        }
        before.push(part);
    }
    None
}

// One whose making cannot be seen, and that reads nothing.
pub(super) fn is_literal(e: &Expression) -> bool {
    match e {
        Expression::Value(Value::Constant(_)) => true,
        Expression::Array { elements } => elements.iter().flatten().all(is_literal),
        Expression::Object { properties } => properties
            .iter()
            .all(|p| p.key.computed().is_none() && is_literal(&p.value)),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::VarKind;

    fn global(name: &str) -> Expression {
        Expression::member(Expression::Value(Value::Global), name)
    }

    // `const _Buffer = Buffer; x = Buffer.from(1);`: the copy is read by nothing.
    #[test]
    fn a_copy_of_what_is_read_again_goes() {
        let copy = |value| Statement::Let {
            name: "_Buffer".into(),
            value,
            kind: VarKind::Const,
        };
        let made = Expression::call(Expression::member(global("Buffer"), "from"), vec![]);
        let joined_with = |step| joined(&[step], &made, &|_| true);
        assert_eq!(joined_with(copy(global("Buffer"))), Some(made.clone()));
        // A read nothing repeats, and a call, may each do something.
        assert_eq!(joined_with(copy(global("Blob"))), None);
        assert_eq!(joined_with(copy(made.clone())), None);
    }
}
