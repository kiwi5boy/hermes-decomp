// A function made ahead of the slots it reads (`function wrapper() {}` in
// lodash's `createHybrid`, hoisted above `isAry = bitmask & 128, …`).
//
// A factory takes the slots' values, so it is called once they are filled. The
// creation can move down to the first statement that uses the function when
// nothing on the way runs any code: no call can reach it, and what is made on
// the way reads its slots when it is called, after them.

use super::{
    filled::{same, stored},
    vars, Path, HEAD,
};
use crate::ir::{
    AssignTarget, Binding, Expression, FunctionId, LocalRef, Statement, Value, Var, VarKind,
    Visitor,
};

// The variable a statement gives the function `f`, made on `env`.
fn made_in(s: &Statement, f: u32, env: Option<u32>) -> Option<&Var> {
    let (target, value) = stored(s)?;
    matches!(value, Expression::Function { id, env: e, .. } if id.0 == f && *e == env)
        .then_some(target)
}

fn runs_code(s: &Statement) -> bool {
    struct R(bool);
    impl<'a> Visitor<'a> for R {
        fn visit_statement(&mut self, s: &'a Statement) {
            self.0 |= !matches!(
                s,
                Statement::Let { .. }
                    | Statement::Assign {
                        target: AssignTarget::Binding(_),
                        ..
                    }
                    | Statement::If { .. }
                    | Statement::Block(_)
                    | Statement::Comment(_)
            );
            self.walk_statement(s);
        }
        fn visit_expression(&mut self, e: &'a Expression) {
            self.0 |= matches!(
                e,
                Expression::Call { .. }
                    | Expression::New { .. }
                    | Expression::Member { .. }
                    | Expression::Spread(_)
                    | Expression::Yield { .. }
                    | Expression::Await(_)
                    | Expression::TemplateLiteral { .. }
                    | Expression::JSXElement { .. }
                    | Expression::Unknown { .. }
            );
            self.walk_expression(e);
        }
    }
    let mut r = R(false);
    r.visit_statement(s);
    r.0
}

// A creation that can move down: the first statement that uses the function,
// and each statement that gives a variable it, the creation first, then plain
// copies (`r4 = function …; wrapper = r4`), which move along.
struct Moves {
    to: usize,
    given: Vec<(usize, Var)>,
}

fn moves(list: &[Statement], i: usize, v: &Var) -> Option<Moves> {
    let mut given = vec![(i, v.clone())];
    for (j, s) in list.iter().enumerate().skip(i + 1) {
        let used = vars(std::slice::from_ref(s));
        if used
            .iter()
            .any(|(u, _)| given.iter().any(|(_, v)| same(u, v)))
        {
            let copy = stored(s)
                .filter(|(_, x)| {
                    matches!(x, Expression::Value(Value::Binding(Binding::Variable(x)))
                        if given.iter().any(|(_, v)| same(x, v)))
                })
                .filter(|(t, _)| !given.iter().any(|(_, v)| same(t, v)));
            match copy {
                Some((t, _)) => given.push((j, t.clone())),
                None => return Some(Moves { to: j, given }),
            }
        } else if runs_code(s) {
            return None;
        }
    }
    None
}

fn list_at<'a>(body: &'a [Statement], path: &[(usize, usize)]) -> Option<&'a [Statement]> {
    let Some((&(i, l), rest)) = path.split_first() else {
        return Some(body);
    };
    let inner: &[Statement] = match (body.get(i)?, l) {
        (Statement::If { then_body, .. }, 0) => then_body,
        (Statement::If { else_body, .. }, 1) => else_body,
        (Statement::Block(b), 0) => b,
        _ => return None,
    };
    list_at(inner, rest)
}

// Where the creation at `at` ends up when it is moved down to its first use,
// and the variables given it, with where.
pub(super) fn lowered(
    holder: &[Statement],
    at: &Path,
    f: u32,
    env: Option<u32>,
) -> Option<(Path, Vec<(Path, Var)>)> {
    let (&(i, _), around) = at.split_last()?;
    let list = list_at(holder, around)?;
    let v = made_in(list.get(i)?, f, env)?;
    let m = moves(list, i, v)?;
    let path = |k: usize| {
        let mut p = around.to_vec();
        p.push((k, HEAD));
        p
    };
    let given = m.given.into_iter().map(|(k, v)| (path(k), v)).collect();
    Some((path(m.to), given))
}

// Moves each creation of `f` on `env` down to its first use.
pub(super) fn lower(list: &mut [Statement], f: u32, env: Option<u32>) {
    for i in (0..list.len()).rev() {
        if let Some(v) = made_in(&list[i], f, env).cloned() {
            if let Some(m) = moves(list, i, &v) {
                // From the last: each then lands ahead of the ones after it.
                for (n, (k, _)) in m.given.iter().rev().enumerate() {
                    list[*k..m.to - n].rotate_left(1);
                }
            }
        }
    }
    for s in list.iter_mut() {
        match s {
            Statement::If {
                then_body,
                else_body,
                ..
            } => {
                lower(then_body, f, env);
                lower(else_body, f, env);
            }
            Statement::Block(b) => lower(b, f, env),
            _ => {}
        }
    }
}

// The factory's body for a function that reads the slot holding itself:
// `const wrapper = function () { … wrapper … }; return wrapper;`.
pub(super) fn named_body(f: u32, function: &str, name: &str, local: LocalRef) -> Vec<Statement> {
    let me = Var::with_local(name.to_string(), local);
    vec![
        Statement::Let {
            name: me.clone(),
            value: Expression::Function {
                id: FunctionId(f),
                name: Some(function.to_string()),
                is_arrow: false,
                is_async: false,
                is_generator: false,
                env: None,
            },
            kind: VarKind::Const,
        },
        Statement::Return(Some(Expression::Value(Value::Binding(Binding::Variable(
            me,
        ))))),
    ]
}
