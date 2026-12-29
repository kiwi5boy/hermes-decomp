// A slot something else changes after the function is made (the timer an upload's error
// handler clears; RxJS's `innerComplete`, which one callback sets for another).
//
// Its value at the creation is no use, so the factory takes a function that reads it,
// `() => timeout`, made at each site on that site's own variable.

use crate::ir::{Binding, Expression, FunctionId, Statement, Value, Var};

// `() => v`, the function `id`: where it is made, and its body.
pub(super) fn getter(id: u32, v: &Var) -> (Expression, Vec<Statement>) {
    let made = Expression::Function {
        id: FunctionId(id),
        name: None,
        is_arrow: true,
        is_async: false,
        is_generator: false,
        env: None,
    };
    let read = Expression::Value(Value::Binding(Binding::Variable(v.clone())));
    (made, vec![Statement::Return(Some(read))])
}

// The parameter's name for a slot called `name`: `getTimeout`.
pub(super) fn param_name(name: &str) -> String {
    let mut c = name.chars();
    match c.next() {
        Some(first) if !crate::ir::placeholder::has_prefix(name) => {
            format!("get{}{}", first.to_ascii_uppercase(), c.as_str())
        }
        _ => "getValue".to_string(),
    }
}
