// A Metro factory may return early; the module it prints as may not: `return` outside
// a function is a syntax error. Each one here goes to the end of the module instead.
use crate::analysis::structure::labels::{labelled_block, runs_once};
use crate::ir::{
    map_nested_bodies_mut, AssignTarget, Binding, Expression, Statement, Value, Var, Visitor,
};
use crate::transforms::inline::visit_nested_bodies;

struct Seen {
    returns: bool,
    // The first `labelN` no block here has.
    free: u32,
}

impl<'a> Visitor<'a> for Seen {
    fn visit_statement(&mut self, s: &'a Statement) {
        self.returns |= matches!(s, Statement::Return(_));
        let label = match s {
            Statement::Comment(text) => super::loop_label(text),
            _ => labelled_block(s).map(|(label, _)| label),
        };
        if let Some(n) = label.and_then(|l| l.strip_prefix("label")?.parse::<u32>().ok()) {
            self.free = self.free.max(n + 1);
        }
        self.walk_statement(s);
    }
}

// The steps after the first statement that returns move into a block with it, all but
// those each `return` has just before it too: a block at the end of the factory is
// printed on every path into it, and one copy, after the block, does for all
// (`exports.default = size; return;`). A load of a module goes ahead of the block: an ES
// module's own loads run before it does, and in the block only one path would reach it
// (`loads`: an expression that is one).
pub fn end_module_without_return(
    statements: &mut Vec<Statement>,
    loads: &dyn Fn(&Expression) -> bool,
) {
    let mut seen = Seen {
        returns: false,
        free: 0,
    };
    let Some(first) = statements.iter().position(|s| {
        if !matches!(s, Statement::Return(_)) {
            seen.visit_statement(s);
        }
        seen.returns
    }) else {
        return;
    };
    let mut rest = statements.split_off(first);
    // What follows a `return` at this level does not run.
    if let Some(at) = rest.iter().position(|s| matches!(s, Statement::Return(_))) {
        rest.truncate(at + 1);
    }
    rest.iter().for_each(|s| seen.visit_statement(s));
    match rest.pop() {
        Some(Statement::Return(value)) => {
            rest.extend(value.filter(|e| e.has_side_effects()).map(Statement::Expr))
        }
        last => rest.extend(last),
    }
    let mut at = 1;
    while at < rest.len() {
        let load = matches!(
            &rest[at],
            Statement::Assign { target: AssignTarget::Binding(Binding::Variable(name)), value }
                if loads(value) && writes(&rest, name) == 1
        );
        if load {
            statements.push(rest.remove(at));
        } else {
            at += 1;
        }
    }

    let mut shared = rest.len() - 1;
    shared_ending(&rest[..1], &rest[1..], &mut shared);
    rest[1..].iter().enumerate().for_each(|(i, s)| {
        // A step that returns itself is no part of the ending.
        let mut inside = Seen {
            returns: false,
            free: 0,
        };
        inside.visit_statement(s);
        if inside.returns {
            shared = shared.min(rest.len() - i - 2);
        }
    });
    shared_ending(&rest[1..], &rest[1..], &mut shared);

    // In a block a binding would be out of the functions' reach.
    let binds = |s: &Statement| matches!(s, Statement::Let { .. } | Statement::Class { .. });
    if rest[1..rest.len() - shared].iter().any(binds) {
        statements.extend(rest);
        return;
    }

    let own = format!("label{}", seen.free);
    let ending = rest.split_off(rest.len() - shared);
    let mut end = End {
        own: &own,
        used: false,
        ending: &ending,
    };
    let body = end.of_list(rest, None, true);
    if end.used {
        statements.push(Statement::DoWhile {
            body,
            condition: runs_once(&own),
        });
    } else {
        statements.extend(body);
    }
    statements.extend(ending);
}

// How often `list` gives `name` a value.
fn writes(list: &[Statement], name: &Var) -> usize {
    struct Count<'n>(&'n Var, usize);
    impl<'a> Visitor<'a> for Count<'_> {
        fn visit_statement(&mut self, s: &'a Statement) {
            self.1 += usize::from(match s {
                Statement::Let { name, .. } => name == self.0,
                Statement::ForOf { variable, .. } | Statement::ForIn { variable, .. } => {
                    *variable == self.0.name
                }
                _ => false,
            });
            self.walk_statement(s);
        }
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            self.1 += usize::from(matches!(
                t, AssignTarget::Binding(Binding::Variable(v)) if v == self.0
            ));
            self.walk_assign_target(t);
        }
    }
    let mut count = Count(name, 0);
    list.iter().for_each(|s| count.visit_statement(s));
    count.1
}

// How many of the last of `ending` stand before every `return` in `list`.
fn shared_ending(list: &[Statement], ending: &[Statement], shared: &mut usize) {
    for (i, s) in list.iter().enumerate() {
        if let Statement::Return(value) = s {
            let effect = value.as_ref().is_some_and(|e| e.has_side_effects());
            let most = if effect { 0 } else { *shared };
            *shared = same_ending(&list[..i], ending, most).0;
        }
        visit_nested_bodies(s, &mut |body| shared_ending(body, ending, shared));
    }
}

// How many of the last of `ending`, `most` at most, `list` ends with too, and in how
// many statements: `obj = { … }; module.exports = obj` is `module.exports = { … }`.
fn same_ending(list: &[Statement], ending: &[Statement], most: usize) -> (usize, usize) {
    let mut left = list;
    let mut same = 0;
    for step in ending.iter().rev().take(most) {
        left = match left {
            [before @ .., s] if s == step => before,
            [before @ .., made, s] if in_two(made, s, step) => before,
            _ => break,
        };
        same += 1;
    }
    (same, list.len() - left.len())
}

fn in_two(made: &Statement, s: &Statement, step: &Statement) -> bool {
    let (
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(name)),
            value: made,
        }
        | Statement::Let {
            name, value: made, ..
        },
        Statement::Assign {
            target,
            value: Expression::Value(Value::Binding(Binding::Variable(v))),
        },
        Statement::Assign {
            target: to,
            value: whole,
        },
    ) = (made, s, step)
    else {
        return false;
    };
    name == v && v.slot.is_none() && target == to && made == whole
}

struct End<'a> {
    own: &'a str,
    used: bool,
    // What each `return` has before it is printed after the block instead.
    ending: &'a [Statement],
}

impl End<'_> {
    // `label`: the outermost block whose end is the module's. `tail`: the end of the
    // list is, too.
    fn of_list(&mut self, list: Vec<Statement>, label: Option<&str>, tail: bool) -> Vec<Statement> {
        let last = list.len().wrapping_sub(1);
        let mut out = Vec::with_capacity(list.len());
        for (i, mut stmt) in list.into_iter().enumerate() {
            let tail = tail && i == last;
            if let Statement::Return(value) = stmt {
                let (_, taken) = same_ending(&out, self.ending, self.ending.len());
                out.truncate(out.len() - taken);
                out.extend(value.filter(|e| e.has_side_effects()).map(Statement::Expr));
                if !tail || out.is_empty() {
                    self.used |= label.is_none();
                    let to = label.unwrap_or(self.own).to_string();
                    out.push(Statement::Break(Some(to)));
                }
                continue;
            }
            let block = labelled_block(&stmt).map(|(name, _)| name.to_string());
            let label = label.or(block.as_deref().filter(|_| tail));
            let inner = tail
                && (block.is_some()
                    || match &stmt {
                        Statement::If { .. } | Statement::Block(_) => true,
                        // A `return` in a `finally` drops what was thrown; falling
                        // out of it does not.
                        Statement::TryCatch { finally_body, .. } => finally_body.is_empty(),
                        _ => false,
                    });
            map_nested_bodies_mut(&mut stmt, |body| self.of_list(body, label, inner));
            out.push(stmt);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::Constant;

    fn yes() -> Expression {
        Expression::Value(Value::Constant(Constant::Bool(true)))
    }
    fn when(then_body: Vec<Statement>) -> Statement {
        Statement::If {
            condition: yes(),
            then_body,
            else_body: vec![],
        }
    }
    fn block(label: &str, body: Vec<Statement>) -> Statement {
        Statement::DoWhile {
            body,
            condition: runs_once(label),
        }
    }
    fn work() -> Statement {
        Statement::Expr(yes())
    }
    fn ended(mut s: Vec<Statement>) -> Vec<Statement> {
        end_module_without_return(&mut s, &|e| {
            matches!(e, Expression::Value(Value::Constant(Constant::Integer(_))))
        });
        s
    }

    #[test]
    fn a_load_after_the_return_runs_on_every_path() {
        let set = |name: &str, value| Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(name.into())),
            value: Expression::Value(Value::Constant(value)),
        };
        let load = || set("a", Constant::Integer(4));
        let gone = || when(vec![work(), Statement::Return(None)]);
        assert_eq!(ended(vec![gone(), load()]), [load(), when(vec![work()])]);
        // Another value of the name is read before it.
        let other = || set("a", Constant::Bool(true));
        assert_eq!(
            ended(vec![gone(), other(), load()]).last(),
            Some(&block(
                "label0",
                vec![
                    when(vec![work(), Statement::Break(Some("label0".into()))]),
                    other(),
                    load()
                ]
            ))
        );
    }

    #[test]
    fn the_last_step_of_a_branch_falls_out() {
        assert_eq!(
            ended(vec![when(vec![work(), Statement::Return(None)])]),
            [when(vec![work()])]
        );
    }

    #[test]
    fn one_inside_leaves_the_outermost_block_at_the_end() {
        let inner = |s| {
            when(vec![block(
                "label0",
                vec![block("label1", vec![when(vec![s])]), work()],
            )])
        };
        assert_eq!(
            ended(vec![inner(Statement::Return(None))]),
            [inner(Statement::Break(Some("label0".into())))]
        );
    }

    #[test]
    fn one_in_a_loop_gets_a_block_of_its_own() {
        let looped = |s| Statement::While {
            condition: yes(),
            body: vec![when(vec![block("label0", vec![work()]), s])],
        };
        assert_eq!(
            ended(vec![work(), looped(Statement::Return(None))]),
            [
                work(),
                block(
                    "label1",
                    vec![looped(Statement::Break(Some("label1".into())))]
                )
            ]
        );
    }

    #[test]
    fn a_throw_after_it_is_left_out_too() {
        let thrown = || Statement::Throw(yes());
        assert_eq!(
            ended(vec![when(vec![work(), Statement::Return(None)]), thrown()]),
            [block(
                "label0",
                vec![
                    when(vec![work(), Statement::Break(Some("label0".into()))]),
                    thrown()
                ]
            )]
        );
    }

    #[test]
    fn an_ending_every_path_has_is_printed_once_after_the_block() {
        let stop = || Statement::Throw(yes());
        let read = |n: f64| Statement::Expr(Expression::constant(Constant::Number(n)));
        assert_eq!(
            ended(vec![
                when(vec![read(1.0), work(), Statement::Return(None)]),
                read(2.0),
                when(vec![stop()]),
                work(),
            ]),
            [
                block(
                    "label0",
                    vec![
                        when(vec![read(1.0), Statement::Break(Some("label0".into()))]),
                        read(2.0),
                        when(vec![stop()]),
                    ]
                ),
                work(),
            ]
        );
    }
}
