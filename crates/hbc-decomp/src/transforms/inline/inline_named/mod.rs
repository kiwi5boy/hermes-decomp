// Post-pipeline variable inlining.
//
// After closure resolution and naming, variables are `Variable("tmp")`, `Variable("closure_0")`, etc.
// This pass inlines variables that are assigned once and used once, folds cheap values into
// several reads, and drops assignments nothing reads. Applied late, after all naming passes.
//
// `Candidates` holds what may go, counted over the whole function; `Block` (block.rs) takes
// one block's statements through it.

mod aliases;
mod block;
mod effects;
mod names;
mod scans;

pub use aliases::eliminate_immutable_aliases;
pub(crate) use effects::{stores_captured_variable, FreshLiterals};
pub(crate) use names::is_inlinable_name;

use super::called_apart::methods_called_apart;
use super::cleanup::cleanup_noise;
use super::counting::count_var_defs_uses;
use super::eval_order::Changing;
use crate::ir::{map_nested_bodies_mut, AssignTarget, Binding, Expression, Statement, Value};
use block::Block;
use names::is_dead_inlinable_name;
use scans::{
    loads_of_its_own_global, names_also_read_as_a_capture, names_read_in_loops,
    names_read_outside_their_block,
};
use std::collections::BTreeMap;

pub fn inline_named_variables(stmts: Vec<Statement>) -> Vec<Statement> {
    inline_named_variables_keeping(stmts, &std::collections::HashSet::new(), &|_| false)
}

// The same pass, with `keep` naming the variables that must stay bound
// whatever this body does with them: the slots a nested function reads or
// writes. A module storing `set = new Set()` for its exported `clear()` to
// use had the store reduced to `new Set();` because this body never read it.
pub fn inline_named_variables_keeping(
    stmts: Vec<Statement>,
    keep: &std::collections::HashSet<String>,
    changing: Changing<'_>,
) -> Vec<Statement> {
    let candidates = Candidates::of(&stmts, keep, changing);
    if candidates.is_empty() {
        return stmts;
    }
    // Clean up noise, once: it recurses into every nested body itself. Run at
    // each level of the recursion, it re-cleaned (and deep-copied) each block
    // once per enclosing block, quadratic in nesting depth: Discord's deepest
    // state machines (590 levels) took two minutes each, and this pass most of
    // the bundle's run time.
    cleanup_noise(candidates.inline(stmts, &BTreeMap::new()))
}

// The variables of a whole function that may go, by how they do. A nested block
// uses the same sets (`Candidates::of`).
struct Candidates<'c> {
    // Read once: the value waits for that read.
    once: std::collections::HashSet<String>,
    // Read several times: a value free to repeat is folded into every read.
    many: std::collections::HashSet<String>,
    // Never read: only what the value does is kept.
    dead: std::collections::HashSet<String>,
    read_in_loops: std::collections::HashSet<String>,
    changing: Changing<'c>,
}

// What becomes of a statement's own variable.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Once,
    Many,
    Dead,
    // It stays, or the statement assigns none.
    Kept,
}

impl<'c> Candidates<'c> {
    fn of(
        stmts: &[Statement],
        keep: &std::collections::HashSet<String>,
        changing: Changing<'c>,
    ) -> Self {
        // Phase 1: Count definitions and uses of all variables over the WHOLE
        // function (count_var_defs_uses recurses into nested blocks). The candidate
        // sets are derived once here and reused for nested blocks, recomputing them
        // per-block is unsound: a variable assigned inside an `if` branch but read
        // *after* the `if` has a block-local use count of 0, so it would be wrongly
        // treated as dead and its branch (then the whole `if`) eliminated.
        let mut def_count: BTreeMap<String, usize> = BTreeMap::new();
        let mut use_count: BTreeMap<String, usize> = BTreeMap::new();
        count_var_defs_uses(stmts, &mut def_count, &mut use_count);
        let read_outside = names_read_outside_their_block(stmts);
        let two_variables = names_also_read_as_a_capture(stmts);
        let apart: std::collections::HashSet<String> = methods_called_apart(stmts, false)
            .into_iter()
            .filter_map(|b| match b {
                Binding::Variable(v) => Some(v.name),
                _ => None,
            })
            .collect();

        let once: std::collections::HashSet<String> = def_count
            .iter()
            .filter(|(name, &defs)| {
                if defs != 1
                    || !is_inlinable_name(name)
                    || keep.contains(*name)
                    || apart.contains(*name)
                    || read_outside.contains(*name)
                    || two_variables.contains_key(*name)
                {
                    return false;
                }
                use_count.get(*name).copied().unwrap_or(0) == 1
            })
            .map(|(name, _)| name.clone())
            .collect();

        // A loop body is not substituted into (`inline_nested`), but a
        // multi-use definition is dropped once folded: read in a loop, the read
        // was left with nothing defining it (`Object.defineProperty(obj1, …)` in
        // the loop of a constructor whose `obj1 = this` went).
        let read_in_loops = names_read_in_loops(stmts);
        let many: std::collections::HashSet<String> = def_count
            .iter()
            .filter(|(name, &defs)| {
                if defs != 1
                    || !is_inlinable_name(name)
                    || keep.contains(*name)
                    || apart.contains(*name)
                    || read_in_loops.contains(*name)
                    || read_outside.contains(*name)
                    || two_variables.contains_key(*name)
                {
                    return false;
                }
                let uses = use_count.get(*name).copied().unwrap_or(0);
                uses > 1 && uses <= 48
            })
            .map(|(name, _)| name.clone())
            .collect();

        // A global loaded into a local of its name, and every read of it printed as
        // the global: the load says nothing.
        let global_loads = loads_of_its_own_global(stmts);
        let dead: std::collections::HashSet<String> = def_count
            .iter()
            .filter(|(name, &defs)| {
                defs >= 1
                    && (use_count.get(*name).copied().unwrap_or(0) == 0
                        || two_variables.get(*name) == Some(&false))
                    && (is_dead_inlinable_name(name) || global_loads.get(*name) == Some(&defs))
                    && !keep.contains(*name)
            })
            .map(|(name, _)| name.clone())
            .collect();

        Self {
            once,
            many,
            dead,
            read_in_loops,
            changing,
        }
    }

    fn is_empty(&self) -> bool {
        self.once.is_empty() && self.many.is_empty() && self.dead.is_empty()
    }

    fn role(&self, stmt: &Statement) -> Role {
        let Some((name, value)) = assigned(stmt) else {
            return Role::Kept;
        };
        // A function may be read through a closure slot, so it always stays.
        if matches!(value, Expression::Function { .. }) {
            Role::Kept
        } else if self.once.contains(name.as_str())
            && !crate::transforms::builtins::is_object_rest(value)
        {
            Role::Once
        } else if self.many.contains(name.as_str()) {
            Role::Many
        } else if self.dead.contains(name.as_str()) {
            Role::Dead
        } else {
            Role::Kept
        }
    }

    // One block. `inherited` holds the definitions the blocks around it folded
    // away in front of it: without them `length = arr.length` vanished from the
    // outer block while the `else if (1 === length)` chain nested inside it kept
    // reading the name.
    fn inline(
        &self,
        stmts: Vec<Statement>,
        inherited: &BTreeMap<String, Expression>,
    ) -> Vec<Statement> {
        if self.is_empty() {
            return stmts;
        }
        let mut block = Block::new(self, inherited);
        for stmt in stmts {
            block.step(stmt);
        }
        block.finish()
    }

    // The blocks inside a statement, EXCEPT loop bodies (`has_nested_bodies`).
    // Inlining inside a loop from isolated def/use counts is unsound: a
    // loop-carried variable defined in the body but read in the condition or after
    // the loop (via the back-edge) looks dead/single-use locally and would be wrongly
    // eliminated (e.g. `sum = sum + i` dropped).
    fn inline_nested(&self, stmt: &mut Statement, inherited: &BTreeMap<String, Expression>) {
        map_nested_bodies_mut(stmt, |body| self.inline(body, inherited));
    }
}

// The variable a statement assigns or declares, with its value.
fn assigned(stmt: &Statement) -> Option<(&crate::ir::Var, &Expression)> {
    match stmt {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(name)),
            value,
        }
        | Statement::Let { name, value, .. } => Some((name, value)),
        _ => None,
    }
}

fn into_assigned(stmt: Statement) -> Option<(crate::ir::Var, Expression)> {
    match stmt {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(name)),
            value,
        }
        | Statement::Let { name, value, .. } => Some((name, value)),
        _ => None,
    }
}

fn assign(name: crate::ir::Var, value: Expression) -> Statement {
    Statement::Assign {
        target: AssignTarget::Binding(Binding::Variable(name)),
        value,
    }
}

fn has_nested_bodies(stmt: &Statement) -> bool {
    matches!(
        stmt,
        Statement::If { .. }
            | Statement::TryCatch { .. }
            | Statement::Switch { .. }
            | Statement::Block(_)
    )
}

// Check if an expression is a simple constant (integer, string, bool, null, undefined).
fn is_constant_expr(expr: &Expression) -> bool {
    matches!(expr, Expression::Value(Value::Constant(_)))
}

// Whether a value may be written at each of several reads. A name, a constant, or a test of
// those asks no object for anything, and `method === "GET"` or `!found` says more in each
// place than the name of a variable would. A property read or a call the app did once stays
// in its variable: `if (undefined !== props.ref) ref = props.ref` read it twice.
fn is_free_to_repeat(expr: &Expression) -> bool {
    use crate::ir::{BinaryOp, PropertyKey, UnaryOp};
    match expr {
        Expression::Value(Value::Binding(b)) => matches!(b, Binding::Variable(_)),
        Expression::Value(v) => !matches!(v, Value::Arguments),
        // `Math`, which is as good as a name.
        Expression::Member {
            object,
            property: PropertyKey::Ident(name),
            ..
        } => {
            matches!(object.as_ref(), Expression::Value(Value::Global))
                && crate::ir::expr::display::is_builtin_global(name)
        }
        // `+n` is what `n++` reads.
        Expression::Unary {
            op: UnaryOp::Not | UnaryOp::TypeOf | UnaryOp::Plus | UnaryOp::Numeric,
            operand,
        } => is_free_to_repeat(operand),
        // `-1`. Any other operator is work, which the app did once and every read of the
        // variable would do again: `sum = lo + x >>> 0`.
        Expression::Unary { op, operand } => {
            *op != UnaryOp::Delete
                && matches!(operand.as_ref(), Expression::Value(Value::Constant(_)))
        }
        Expression::Binary {
            op: BinaryOp::StrictEq | BinaryOp::StrictNeq | BinaryOp::Eq | BinaryOp::Neq,
            left,
            right,
        } => is_free_to_repeat(left) && is_free_to_repeat(right),
        _ => false,
    }
}

#[cfg(test)]
mod pending_order_tests {
    use super::inline_named_variables;
    use crate::ir::{AssignTarget, Binding, Constant, Expression, Statement, Value};

    fn var(name: &str) -> Expression {
        Expression::Value(Value::Binding(Binding::Variable(name.into())))
    }

    fn assign(name: &str, value: Expression) -> Statement {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(name.into())),
            value,
        }
    }

    fn call(callee: &str) -> Expression {
        Expression::Call {
            callee: Box::new(var(callee)),
            arguments: vec![],
        }
    }

    // An unread load of a global goes, but not when an `if` tests for it alone.
    #[test]
    fn an_unread_global_load_goes_unless_it_is_a_whole_arm() {
        let load = || {
            assign(
                "define",
                Expression::Member {
                    object: Box::new(Expression::Value(Value::Global)),
                    property: crate::ir::PropertyKey::Ident("define".into()),
                    optional: false,
                },
            )
        };
        assert!(inline_named_variables(vec![load()]).is_empty());
        let tested = vec![Statement::If {
            condition: var("a"),
            then_body: vec![load()],
            else_body: vec![],
        }];
        assert_eq!(inline_named_variables(tested.clone()), tested);
    }

    #[test]
    fn a_call_is_not_carried_across_a_try() {
        // tmp = f(); try { g() } catch {}; if (tmp) {}
        let stmts = vec![
            assign("tmp", call("f")),
            Statement::TryCatch {
                try_body: vec![Statement::Expr(call("g"))],
                catch_param: None,
                catch_body: vec![],
                finally_body: vec![],
            },
            Statement::If {
                condition: var("tmp"),
                then_body: vec![],
                else_body: vec![],
            },
        ];
        let out = inline_named_variables(stmts);
        assert!(
            matches!(&out[0], Statement::Assign { value, .. } if *value == call("f")),
            "the call stays before the try: {out:?}"
        );
        assert!(matches!(&out[1], Statement::TryCatch { .. }));
    }

    #[test]
    fn a_value_folded_into_another_deferred_value_is_emitted_once() {
        // tmp = f(); tmp2 = tmp + 1; return tmp2
        let stmts = vec![
            assign("tmp", call("f")),
            assign(
                "tmp2",
                Expression::binary(
                    crate::ir::BinaryOp::Add,
                    var("tmp"),
                    Expression::constant(Constant::Integer(1)),
                ),
            ),
            Statement::Return(Some(var("tmp2"))),
        ];
        let out = inline_named_variables(stmts);
        let rendered: Vec<String> = out.iter().map(|s| s.to_string()).collect();
        let calls = rendered.iter().filter(|s| s.contains("f()")).count();
        assert_eq!(calls, 1, "f() rendered once: {rendered:?}");
    }
}

#[cfg(test)]
mod folded_definitions {
    use super::*;
    use crate::ir::{Binding, Value, Visitor};

    fn v(n: &str) -> Expression {
        Expression::Value(Value::Binding(Binding::Variable(n.into())))
    }

    fn set(n: &str, e: Expression) -> Statement {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(n.into())),
            value: e,
        }
    }

    #[test]
    fn a_folded_definition_reaches_an_ordinary_assignment() {
        // `_default` is folded into its two uses; `m` and `r` are ordinary
        // variables. The fold reached neither, and the definition was gone.
        let stmts = vec![
            set("_default", v("N")),
            set("m", Expression::member(v("_default"), "mark")),
            set(
                "r",
                Expression::Call {
                    callee: Box::new(Expression::member(v("m"), "call")),
                    arguments: vec![v("_default"), v("x")],
                },
            ),
            Statement::Return(Some(v("r"))),
        ];
        let out = inline_named_variables_keeping(stmts, &Default::default(), &|_| false);
        struct Reads(bool);
        impl<'a> Visitor<'a> for Reads {
            fn visit_expression(&mut self, e: &'a Expression) {
                if matches!(e, Expression::Value(Value::Binding(Binding::Variable(n))) if n.name == "_default")
                {
                    self.0 = true;
                }
                self.walk_expression(e);
            }
        }
        let mut reads = Reads(false);
        for s in &out {
            reads.visit_statement(s);
        }
        assert!(!reads.0, "a use of the folded `_default` is left: {out:?}");
    }

    #[test]
    fn a_folded_definition_reaches_a_destructuring_target() {
        // `({ ruleId: constructResult.ruleId } = arg0)` after
        // `constructResult = this`.
        let stmts = vec![
            set("constructResult", Expression::Value(Value::This)),
            Statement::Assign {
                target: AssignTarget::DestructuringObject(vec![(
                    "ruleId".to_string(),
                    AssignTarget::Member {
                        object: v("constructResult"),
                        property: "ruleId".into(),
                        own: false,
                    },
                    None,
                )]),
                value: v("arg0"),
            },
            Statement::Expr(v("constructResult")),
        ];
        let out = inline_named_variables_keeping(stmts, &Default::default(), &|_| false);
        let text: Vec<String> = out.iter().map(|s| s.to_string()).collect();
        assert!(
            out.iter().any(|s| matches!(
                s,
                Statement::Assign {
                    target: AssignTarget::Binding(_),
                    ..
                }
            )) || !text.iter().any(|t| t.contains("constructResult")),
            "constructResult read without its definition: {text:?}"
        );
    }

    #[test]
    fn a_definition_a_loop_reads_stays() {
        // `obj1 = this; f(obj1); do { g(obj1); } while (c); obj1.x = 1;`
        let call = |f: &str| {
            Statement::Expr(Expression::Call {
                callee: Box::new(v(f)),
                arguments: vec![v("obj1")],
            })
        };
        let stmts = vec![
            set("obj1", Expression::Value(Value::This)),
            call("f"),
            Statement::DoWhile {
                body: vec![call("g")],
                condition: v("c"),
            },
            call("h"),
        ];
        let out = inline_named_variables_keeping(stmts, &Default::default(), &|_| false);
        let text: Vec<String> = out.iter().map(|s| s.to_string()).collect();
        let defined = out.iter().any(|s| {
            matches!(s, Statement::Assign { target: AssignTarget::Binding(Binding::Variable(n)), .. }
                if n.as_str() == "obj1")
        });
        assert!(
            defined,
            "obj1 read in the loop without its definition: {text:?}"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::Constant;

    fn var(n: &str) -> Expression {
        Expression::Value(Value::Binding(Binding::Variable(n.into())))
    }
    fn set(n: &str, value: Expression) -> Statement {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(n.into())),
            value,
        }
    }
    fn when(c: &str, then_body: Vec<Statement>) -> Statement {
        Statement::If {
            condition: var(c),
            then_body,
            else_body: vec![],
        }
    }

    // [tmp5, closure_5] = pair; if (tmp5) { tmp5 = obj; } o = tmp5
    #[test]
    fn a_destructured_target_is_a_definition() {
        let target = |n: &str| Some((AssignTarget::Binding(Binding::Variable(n.into())), None));
        let stmts = vec![
            Statement::Assign {
                target: AssignTarget::DestructuringArray(vec![target("tmp5"), target("other")]),
                value: var("pair"),
            },
            when("tmp5", vec![set("tmp5", var("obj"))]),
            Statement::Return(Some(var("tmp5"))),
        ];
        assert_eq!(inline_named_variables(stmts.clone()), stmts);
    }

    // if (c) { tmp = 5; } return tmp
    #[test]
    fn a_definition_read_past_its_block_stays() {
        let five = Expression::constant(Constant::Integer(5));
        let stmts = vec![
            when("c", vec![set("tmp", five)]),
            Statement::Return(Some(var("tmp"))),
        ];
        assert_eq!(inline_named_variables(stmts.clone()), stmts);
    }

    // tmp(local) = 5; return tmp(slot of an enclosing function)
    #[test]
    fn a_local_is_not_inlined_into_a_capture_of_its_name() {
        let five = Expression::constant(Constant::Integer(5));
        let mut local = crate::ir::Var::from("tmp");
        local.local = Some(crate::ir::LocalRef {
            function: 3,
            reg: 10005,
        });
        let mut capture = crate::ir::Var::from("tmp");
        capture.slot = Some(crate::ir::SlotRef { owner: 1, slot: 0 });
        let stmts = vec![
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(local)),
                value: five,
            },
            Statement::Return(Some(Expression::Value(Value::Binding(Binding::Variable(
                capture,
            ))))),
        ];
        // Nothing reads the local: it goes, and the capture stays.
        assert_eq!(inline_named_variables(stmts.clone()), stmts[1..]);
    }
    // tmp = Made; if (c) { text = f(); } return tmp
    #[test]
    fn a_name_read_once_past_an_if_is_read_by_its_own_name() {
        let call = Expression::call(var("f"), vec![]);
        let when_c = when("c", vec![set("text", call)]);
        let stmts = vec![
            set("tmp", var("Made")),
            when_c.clone(),
            Statement::Return(Some(var("tmp"))),
        ];
        assert_eq!(
            inline_named_variables(stmts),
            [when_c, Statement::Return(Some(var("Made")))]
        );
        // Not where the variable is written in between.
        let stmts = vec![
            set("tmp", var("n")),
            when("c", vec![set("n", Expression::call(var("f"), vec![]))]),
            Statement::Return(Some(var("tmp"))),
        ];
        assert_eq!(inline_named_variables(stmts.clone()), stmts);
    }

    // ref = props.ref; if (undefined !== ref) { out = ref }: the app read it once.
    #[test]
    fn a_property_read_twice_stays_in_its_variable() {
        let read_twice = |value: Expression| {
            vec![
                set("ref", value),
                Statement::Expr(Expression::call(var("f"), vec![var("ref")])),
                Statement::Return(Some(var("ref"))),
            ]
        };
        let property = read_twice(Expression::member(var("props"), "ref"));
        assert_eq!(inline_named_variables(property.clone()), property);
        let global = |n: &str| Expression::member(Expression::Value(Value::Global), n);
        for free in [var("other"), global("Math")] {
            let out = inline_named_variables(read_twice(free.clone()));
            assert_eq!(out.len(), 2, "{free}");
        }
    }

    // tmp = box.item; kept = tmp; easing = tmp.easing; f(); return tmp
    #[test]
    fn a_property_read_written_out_late_is_made_once() {
        let of = |object: Expression, property: &str| Expression::member(object, property);
        let stmts = vec![
            set("tmp", of(var("box"), "item")),
            set("kept", var("tmp")),
            set("easing", of(var("tmp"), "easing")),
            Statement::Expr(Expression::call(var("f"), vec![])),
            Statement::Return(Some(var("tmp"))),
        ];
        assert_eq!(inline_named_variables(stmts.clone()), stmts);
    }
}
