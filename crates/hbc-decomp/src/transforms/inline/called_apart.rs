// Methods read off an object and called without it: `const { getState } = store; getState()`.
// The call passes no `this`. Written back into the call, the read gives it one:
// `store.getState()`.
//
// An import is called that way too, `(0, mod.fn)(x)` in Babel's output, and is meant to read
// `mod.fn(x)`: a module's functions do not ask for the module. Those still fold.

use crate::ir::{
    AssignTarget, Binding, Constant, Expression, PropertyKey, Statement, Value, Visitor,
};
use std::collections::{HashMap, HashSet};

// The bindings that hold such a method. `with_receiver`: the calls still start with the
// `this` they pass (before `strip_hermes_this`). After it, a plain call of a variable passes
// none, since a call with the object as its `this` became `f.call(object, …)`.
pub(crate) fn methods_called_apart(stmts: &[Statement], with_receiver: bool) -> HashSet<Binding> {
    let mut seen = Seen::default();
    for s in stmts {
        seen.visit_statement(s);
    }
    let Seen { mut values, calls } = seen;
    values.with_receiver = with_receiver;
    calls
        .into_iter()
        .filter(|(_, first)| !with_receiver || first.is_some_and(|e| is_undefined(e, &values)))
        .filter(|(b, _)| {
            values
                .get(b)
                .is_some_and(|v| v.iter().any(|v| is_own_read(v, &values, 0)))
        })
        .map(|(b, _)| b.clone())
        .collect()
}

#[derive(Default)]
struct Values<'a> {
    of: HashMap<&'a Binding, Vec<&'a Expression>>,
    with_receiver: bool,
    // The function is a module's: it reads its table of dependencies, `arg6[3]`.
    factory: bool,
}

impl<'a> Values<'a> {
    fn get(&self, b: &Binding) -> Option<&Vec<&'a Expression>> {
        self.of.get(b)
    }
}

#[derive(Default)]
struct Seen<'a> {
    values: Values<'a>,
    // The bindings called, with the first argument of the call.
    calls: Vec<(&'a Binding, Option<&'a Expression>)>,
}

impl<'a> Visitor<'a> for Seen<'a> {
    fn visit_statement(&mut self, s: &'a Statement) {
        if let Statement::Assign {
            target: AssignTarget::Binding(b),
            value,
        } = s
        {
            self.values.of.entry(b).or_default().push(value);
        }
        self.walk_statement(s);
    }

    fn visit_expression(&mut self, e: &'a Expression) {
        if let Expression::Member {
            object,
            property: PropertyKey::Index(_) | PropertyKey::Computed(_),
            ..
        } = e
        {
            self.values.factory |= parameter(object) == Some(DEPENDENCIES);
        }
        if let Expression::Call { callee, arguments } = e {
            if let Expression::Value(Value::Binding(b)) = callee.as_ref() {
                self.calls.push((b, arguments.first()));
            }
        }
        self.walk_expression(e);
    }
}

// The places of `exports` and the table of dependencies among a module's parameters.
const EXPORTS: u32 = 5;
const DEPENDENCIES: u32 = 6;

fn parameter(e: &Expression) -> Option<u32> {
    match e {
        Expression::Value(Value::Parameter(i)) => Some(*i),
        Expression::Value(Value::Binding(Binding::Variable(v))) => v.local?.param_index(),
        _ => None,
    }
}

fn is_undefined(e: &Expression, values: &Values<'_>) -> bool {
    let constant =
        |e: &Expression| matches!(e, Expression::Value(Value::Constant(Constant::Undefined)));
    constant(e)
        || matches!(e, Expression::Value(Value::Binding(b))
            if values.get(b).is_some_and(|v| v.iter().all(|v| constant(v))))
}

// A property of an object the function was given or made, not of a module.
fn is_own_read(e: &Expression, values: &Values<'_>, depth: u32) -> bool {
    match e {
        // An element of an imported table is a value, not a module's function.
        Expression::Member {
            property: PropertyKey::Computed(_) | PropertyKey::Index(_),
            ..
        } => true,
        Expression::Member { object, .. } => is_own(object, values, depth),
        _ => false,
    }
}

fn is_own(e: &Expression, values: &Values<'_>, depth: u32) -> bool {
    if depth > 8 {
        return false;
    }
    let own = |e: &Expression| is_own(e, values, depth + 1);
    // `(0, exports.fn)(x)`: the module itself.
    if values.factory && parameter(e) == Some(EXPORTS) {
        return false;
    }
    match e {
        Expression::Value(Value::Parameter(_) | Value::This | Value::Arguments)
        | Expression::Object { .. }
        | Expression::Array { .. }
        | Expression::New { .. } => true,
        // An environment slot, or a variable of a function around this one: a module's
        // import, nearly always.
        Expression::Value(Value::Binding(b)) => {
            // All of them: `obj && obj.__esModule ? obj : { default: obj }` is a module.
            values.get(b).is_some_and(|v| v.iter().all(|v| own(v)))
        }
        Expression::Member { .. } => is_own_read(e, values, depth + 1),
        Expression::Call { callee, arguments } => !loads_module(callee, arguments, values, depth),
        Expression::Await(e) | Expression::Yield { value: e, .. } => own(e),
        _ => false,
    }
}

// `require(dependencyMap[3])`, `require(1204)`, and a helper around one
// (`_interopRequireDefault(require(…))`).
fn loads_module(
    callee: &Expression,
    arguments: &[Expression],
    values: &Values<'_>,
    depth: u32,
) -> bool {
    if !matches!(
        callee,
        Expression::Value(Value::Binding(_) | Value::Parameter(_)) | Expression::Member { .. }
    ) {
        return false;
    }
    fn is_module(e: &Expression, values: &Values<'_>, depth: u32) -> bool {
        if depth > 8 {
            return false;
        }
        match e {
            Expression::Value(Value::Constant(Constant::Integer(_) | Constant::Number(_)))
            | Expression::Member {
                property: PropertyKey::Index(_),
                ..
            } => true,
            Expression::Value(Value::Binding(b)) => values
                .get(b)
                .is_some_and(|v| v.iter().all(|v| is_module(v, values, depth + 1))),
            Expression::Call { callee, arguments } => {
                loads_module(callee, arguments, values, depth + 1)
            }
            _ => false,
        }
    }
    arguments
        .iter()
        .skip(usize::from(values.with_receiver))
        .any(|a| is_module(a, values, depth + 1))
}
