// Detect thin generator wrappers that only create/return an inner function*.
use crate::ir::Statement;

pub(super) fn generator_wrapper_target(body: &[Statement]) -> Option<u32> {
    wrapper(body).map(|(inner, _)| inner)
}

// Whether the wrapper steps its generator once (`g.next()`) before returning it.
// hermesc does that for a generator with non-simple parameters, to run their
// prologue; the generator suspends with `undefined` after it, a suspend the
// source does not have (ESTreeIRGen-func.cpp, `genGeneratorFunction`).
pub(super) fn generator_wrapper_steps_once(body: &[Statement]) -> bool {
    wrapper(body).is_some_and(|(_, kicked)| kicked)
}

// A rest parameter's value, `[...arguments]` or `[...arguments].slice(2)`. A generator with
// one steps once at the call, like one with a default.
pub(super) fn is_rest_parameter(e: &crate::ir::Expression) -> bool {
    use crate::ir::{Binding, Constant, Expression, PropertyKey, Value};
    let list = match e {
        Expression::Call { callee, arguments } => match (callee.as_ref(), arguments.as_slice()) {
            (
                Expression::Member {
                    object,
                    property: PropertyKey::Ident(p),
                    ..
                },
                [Expression::Value(Value::Constant(Constant::Integer(_)))],
            ) if p == "slice" => object.as_ref(),
            _ => return false,
        },
        e => e,
    };
    let Expression::Array { elements } = list else {
        return false;
    };
    let [Some(Expression::Spread(of))] = elements.as_slice() else {
        return false;
    };
    match of.as_ref() {
        Expression::Value(Value::Arguments) => true,
        Expression::Value(Value::Binding(Binding::Variable(v))) => v == "arguments",
        _ => false,
    }
}

fn wrapper(body: &[Statement]) -> Option<(u32, bool)> {
    use crate::ir::{AssignTarget, Expression, Value};

    // Skip comments and generator env-slot initializers that a v98 wrapper emits
    // before returning the inner generator (`let c0 = 0`, `closure_N = 0`, …).
    let is_zero = |e: &Expression| {
        matches!(
            e,
            Expression::Value(Value::Constant(
                crate::ir::Constant::Integer(0) | crate::ir::Constant::Undefined
            ))
        )
    };
    let is_env_slot_name = |n: &str| {
        crate::ir::placeholder::has_prefix(n) || crate::ir::placeholder::is_counter_slot(n)
    };
    let is_param_value = |e: &Expression| match e {
        Expression::Value(Value::Parameter(_))
        | Expression::Value(Value::This)
        | Expression::Value(Value::Arguments) => true,
        Expression::Value(Value::Binding(crate::ir::Binding::Variable(v))) => {
            v == "self"
                || v == "arguments"
                || (v.starts_with("arg")
                    && v.as_bytes().get(3).is_some_and(|b| b.is_ascii_digit())
                    && v[3..].chars().all(|c| c.is_ascii_digit()))
        }
        e => is_rest_parameter(e),
    };
    let is_env_init = |s: &Statement| -> bool {
        match s {
            // A slot named by now (`self = this`) is still an environment
            // slot: the stamp says so where the spelling no longer does.
            Statement::Let { name, value, .. } => {
                (is_env_slot_name(name) || name.slot.is_some())
                    && (is_zero(value) || is_param_value(value))
            }
            Statement::Assign {
                target: AssignTarget::Binding(crate::ir::Binding::ClosureVar { .. }),
                value,
            } => is_zero(value) || is_param_value(value),
            Statement::Assign {
                target: AssignTarget::Binding(crate::ir::Binding::Variable(n)),
                value,
            } => {
                (is_env_slot_name(n) || n.slot.is_some())
                    && (is_zero(value) || is_param_value(value))
            }
            _ => false,
        }
    };
    let meaningful: Vec<&Statement> = body
        .iter()
        .filter(|s| !matches!(s, Statement::Comment(_)) && !is_env_init(s))
        .collect();

    // CreateGenerator is lowered either as `function*(){}` or as
    // `(function*(){})()`, both refer to the same inner function id.
    let inner_gen_id = |e: &Expression| -> Option<u32> {
        match e {
            Expression::Function {
                id,
                is_generator: true,
                ..
            } => Some(id.0),
            Expression::Call { callee, arguments }
                if arguments.is_empty()
                    || (arguments.len() == 1
                        && matches!(
                            &arguments[0],
                            Expression::Value(Value::Constant(crate::ir::Constant::Undefined))
                                | Expression::Value(Value::This)
                        )) =>
            {
                match callee.as_ref() {
                    Expression::Function {
                        id,
                        is_generator: true,
                        ..
                    } => Some(id.0),
                    _ => None,
                }
            }
            _ => None,
        }
    };

    match meaningful.as_slice() {
        // return function*() { ... }  OR  return (function*(){})()
        [Statement::Return(Some(e))] => inner_gen_id(e).map(|i| (i, false)),
        // r = function*() { ... }; return r
        // r = (function*(){})(); return r
        [Statement::Assign {
            target: AssignTarget::Binding(crate::ir::Binding::Register(r)),
            value,
        }, Statement::Return(Some(Expression::Value(Value::Binding(
            crate::ir::Binding::Register(rr),
        ))))]
            if r == rr =>
        {
            inner_gen_id(value).map(|i| (i, false))
        }
        // let/const x = function*(){}; return x  (after naming)
        [Statement::Let { name, value, .. }, Statement::Return(Some(Expression::Value(Value::Binding(
            crate::ir::Binding::Variable(v),
        ))))]
            if name == v =>
        {
            inner_gen_id(value).map(|i| (i, false))
        }
        [Statement::Assign {
            target: AssignTarget::Binding(crate::ir::Binding::Variable(name)),
            value,
        }, Statement::Return(Some(Expression::Value(Value::Binding(
            crate::ir::Binding::Variable(v),
        ))))]
            if name == v =>
        {
            inner_gen_id(value).map(|i| (i, false))
        }
        // CreateGenerator + kick: `const g = (function*(){})(); g.next(); return g`
        [Statement::Let { name, value, .. }, start, Statement::Return(Some(Expression::Value(Value::Binding(
            crate::ir::Binding::Variable(v),
        ))))]
            if name == v && is_iterator_next(start, name) =>
        {
            inner_gen_id(value).map(|i| (i, true))
        }
        [Statement::Assign {
            target: AssignTarget::Binding(crate::ir::Binding::Variable(name)),
            value,
        }, start, Statement::Return(Some(Expression::Value(Value::Binding(
            crate::ir::Binding::Variable(v),
        ))))]
            if name == v && is_iterator_next(start, name) =>
        {
            inner_gen_id(value).map(|i| (i, true))
        }
        _ => None,
    }
}

// The generator a body makes and returns after work of its own, `function f() { …;
// return (function* () {…})(); }`: v96 keeps in the function that makes the generator
// what hermesc hoists out of it (functions its first `yield` comes after).
pub(super) fn generator_made_last(body: &[Statement]) -> Option<u32> {
    use crate::ir::{AssignTarget, Binding, Expression, Value};
    let made = |e: &Expression| match e {
        Expression::Call { callee, arguments } if arguments.is_empty() => match callee.as_ref() {
            Expression::Function {
                id,
                is_generator: true,
                ..
            } => Some(id.0),
            _ => None,
        },
        _ => None,
    };
    let rest: Vec<&Statement> = body
        .iter()
        .filter(|s| !matches!(s, Statement::Comment(_)))
        .collect();
    match rest.as_slice() {
        [.., Statement::Return(Some(e @ Expression::Call { .. }))] => made(e),
        [.., Statement::Assign {
            target: AssignTarget::Binding(b),
            value,
        }, Statement::Return(Some(Expression::Value(Value::Binding(r))))]
            if b == r =>
        {
            made(value)
        }
        [.., Statement::Let { name, value, .. }, Statement::Return(Some(Expression::Value(Value::Binding(Binding::Variable(r)))))]
            if name == r =>
        {
            made(value)
        }
        _ => None,
    }
}

// Whether a body reads its call's arguments or `this`.
pub(super) fn reads_its_call(body: &[Statement]) -> bool {
    use crate::ir::{Binding, Expression, Value, Visitor};
    struct Reads(bool);
    impl<'a> Visitor<'a> for Reads {
        fn visit_expression(&mut self, e: &'a Expression) {
            self.0 |= match e {
                Expression::Value(Value::Parameter(_) | Value::This | Value::Arguments) => true,
                Expression::Value(Value::Binding(Binding::Variable(v))) => {
                    v.local.is_some_and(|l| l.is_param())
                }
                _ => false,
            };
            self.walk_expression(e);
        }
    }
    let mut r = Reads(false);
    for s in body {
        r.visit_statement(s);
    }
    r.0
}

fn is_iterator_next(stmt: &Statement, name: &str) -> bool {
    use crate::ir::{Expression, PropertyKey, Value};
    let Expression::Call { callee, arguments } = (match stmt {
        Statement::Expr(e) => e,
        // Before the cleanup, with its result in a register nothing reads.
        Statement::Assign {
            target: crate::ir::AssignTarget::Binding(b),
            value,
        } if !matches!(b, crate::ir::Binding::Variable(v) if v == name) => value,
        _ => return false,
    }) else {
        return false;
    };
    let empty_or_undef = arguments.is_empty()
        || (arguments.len() == 1
            && matches!(
                &arguments[0],
                Expression::Value(Value::Constant(crate::ir::Constant::Undefined))
                    | Expression::Value(Value::Constant(crate::ir::Constant::Integer(0)))
            ))
        // This early the call still leads with its `this`.
        || matches!(
            arguments.as_slice(),
            [Expression::Value(Value::Binding(crate::ir::Binding::Variable(v)))] if v == name
        );
    if !empty_or_undef {
        return false;
    }
    matches!(
        callee.as_ref(),
        Expression::Member {
            object,
            property: PropertyKey::Ident(p) | PropertyKey::String(p),
            ..
        } if p == "next"
            && matches!(object.as_ref(), Expression::Value(Value::Binding(crate::ir::Binding::Variable(v))) if v == name)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{AssignTarget, Expression, FunctionId, Statement, Value, VarKind};

    fn gen_call() -> Expression {
        Expression::Call {
            callee: Box::new(Expression::Function {
                id: FunctionId(9),
                name: None,
                is_arrow: false,
                is_async: false,
                is_generator: true,
                env: None,
            }),
            arguments: vec![],
        }
    }

    fn next_stmt(name: &str) -> Statement {
        Statement::Expr(Expression::Call {
            callee: Box::new(Expression::Member {
                object: Box::new(Expression::Value(Value::Binding(
                    crate::ir::Binding::Variable(name.into()),
                ))),
                property: crate::ir::PropertyKey::Ident("next".into()),
                optional: false,
            }),
            arguments: vec![],
        })
    }

    #[test]
    fn collapses_create_generator_plus_next() {
        let body = vec![
            Statement::Assign {
                target: AssignTarget::Binding(crate::ir::Binding::Variable("c7".into())),
                value: Expression::Value(Value::Constant(crate::ir::Constant::Integer(0))),
            },
            Statement::Assign {
                target: AssignTarget::Binding(crate::ir::Binding::Variable("closure_0".into())),
                value: Expression::Value(Value::Parameter(0)),
            },
            Statement::Let {
                name: "iter".into(),
                value: gen_call(),
                kind: VarKind::Const,
            },
            next_stmt("iter"),
            Statement::Return(Some(Expression::Value(Value::Binding(
                crate::ir::Binding::Variable("iter".into()),
            )))),
        ];
        assert_eq!(generator_wrapper_target(&body), Some(9));
        assert!(generator_wrapper_steps_once(&body));
    }

    // Without the `.next()` the generator's first suspend is the source's.
    #[test]
    fn a_plain_wrapper_does_not_step() {
        let body = vec![Statement::Return(Some(gen_call()))];
        assert_eq!(generator_wrapper_target(&body), Some(9));
        assert!(!generator_wrapper_steps_once(&body));
    }
}
