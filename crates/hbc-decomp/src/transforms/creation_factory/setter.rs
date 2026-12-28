// A slot the function only stores, for its creator to read (jQuery's
// `inspect`, inlined twice: `return !(selected = …)`, then `return selected`).
//
// The value goes out of the function, so a parameter holding it is no use. The
// factory takes a function that stores it instead, `(value) => { selected =
// value; }`, made at each site on that site's own variable.

use crate::ir::{
    AssignTarget, Binding, Expression, FunctionId, LocalRef, MutVisitor, SlotRef, Statement, Value,
    Var, Visitor,
};

// Whether `body` stores `slot`, by plain statements, and does nothing else
// with it.
pub(super) fn only_stores(body: &[Statement], slot: SlotRef) -> bool {
    struct S(SlotRef, usize);
    impl<'a> Visitor<'a> for S {
        fn visit_statement(&mut self, s: &'a Statement) {
            self.1 += usize::from(target(s, self.0));
            self.walk_statement(s);
        }
    }
    let mut stores = S(slot, 0);
    for s in body {
        stores.visit_statement(s);
    }
    let named = super::vars(body)
        .iter()
        .filter(|(v, _)| v.slot == Some(slot))
        .count();
    stores.1 > 0 && named == stores.1
}

fn target(s: &Statement, slot: SlotRef) -> bool {
    matches!(s, Statement::Assign {
        target: AssignTarget::Binding(Binding::Variable(v)),
        ..
    } if v.slot == Some(slot))
}

fn read(v: Var) -> Expression {
    Expression::Value(Value::Binding(Binding::Variable(v)))
}

// Each store of `slot`, as a call of the parameter that stores it.
pub(super) struct CallSetter<'a> {
    pub slot: SlotRef,
    pub param: &'a (LocalRef, String),
}

impl MutVisitor for CallSetter<'_> {
    fn visit_statement(&mut self, s: &mut Statement) {
        self.walk_statement(s);
        if !target(s, self.slot) {
            return;
        }
        if let Statement::Assign { value, .. } = s {
            let (local, name) = self.param;
            *s = Statement::Expr(Expression::Call {
                callee: Box::new(read(Var::with_local(name.clone(), *local))),
                arguments: vec![value.clone()],
            });
        }
    }
}

// `(value) => { v = value; }`, the function `id`: where it is made, and its body.
pub(super) fn setter(id: u32, v: &Var) -> (Expression, Vec<Statement>) {
    let made = Expression::Function {
        id: FunctionId(id),
        name: None,
        is_arrow: true,
        is_async: false,
        is_generator: false,
        env: None,
    };
    let given = Var::with_local(PARAM.to_string(), LocalRef::param(id, 0));
    let store = Statement::Assign {
        target: AssignTarget::Binding(Binding::Variable(v.clone())),
        value: read(given),
    };
    (made, vec![store])
}

pub(super) const PARAM: &str = "value";

// The parameter's name for a slot called `name`: `setSelected`.
pub(super) fn param_name(name: &str) -> String {
    let mut c = name.chars();
    match c.next() {
        Some(first) if !crate::ir::placeholder::has_prefix(name) => {
            format!("set{}{}", first.to_ascii_uppercase(), c.as_str())
        }
        _ => "setValue".to_string(),
    }
}
