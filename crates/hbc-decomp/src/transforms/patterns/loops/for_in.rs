use crate::analysis::rename_registers;
use crate::ir::{
    expr_uses_register, AssignTarget, BinaryOp, Binding, Constant, Expression, PropertyKey,
    Statement, UnaryOp, Value, Visitor,
};
use std::collections::{BTreeMap, HashMap};

// Detect for-in loop patterns and rebuild them as `for (key in object)`.
//
// Hermes lowers `for (k in o)` to the property-enumeration opcodes
// (GetPNameList / GetNextPName). After IR build + structure recovery the shape is:
//
//   keys = Object.keys(o)                 // GetPNameList (our lowering)
//   if (keys === undefined) {             // JmpUndefined: no enumerable props
//   } else {
//     cur = keys[idx]                     // first GetNextPName (peeled to header)
//     while (!(cur === undefined)) {      // JmpUndefined: enumeration exhausted
//       <body using cur>                  // the back-edge re-runs GetNextPName
//     }
//   }
//
// The internal index/advance of GetNextPName has no source-level form, so we
// match this whole shape and emit `for (cur in o) { <body> }`, dropping the
// enumeration plumbing (the per-iteration fetch is implied by for-in semantics).
pub fn detect_for_in_loops(stmts: Vec<Statement>) -> Vec<Statement> {
    let stmts = recurse(stmts);
    let mut result: Vec<Statement> = Vec::new();
    let mut i = 0;
    while i < stmts.len() {
        if i + 1 < stmts.len() {
            if let Some(mut emitted) = try_match_for_in(&stmts[i], &stmts[i + 1], &stmts[i + 2..]) {
                drop_held_copies(&result, &mut emitted);
                result.extend(emitted);
                i += 2;
                continue;
            }
            if log::log_enabled!(target: "for_in", log::Level::Trace)
                && matches!(&stmts[i], Statement::Assign { value, .. } if is_object_keys_call(value).is_some())
            {
                log::trace!(target: "for_in", "unmatched:\n{}", crate::pipeline::stage_dump::render(&stmts[i..(i + 3).min(stmts.len())]));
            }
        }
        result.push(stmts[i].clone());
        i += 1;
    }
    first_key_only(&mut result);
    mark_unrecovered(&mut result);
    result
}

// The header's copies are put before the loop too, behind a test for null. One that gives
// a register what the code before it, `before`, already gave it does nothing there
// (hermesc sets both for the loop's exit), and a test with no copy left goes with them.
fn drop_held_copies(before: &[Statement], emitted: &mut Vec<Statement>) {
    let Some(at) = (emitted.iter()).position(|s| matches!(s, Statement::If { .. })) else {
        return;
    };
    let mut held = Held::default();
    for s in before.iter().chain(&emitted[..at]) {
        held.step(s);
    }
    let Statement::If { then_body, .. } = &mut emitted[at] else {
        return;
    };
    then_body.retain(|s| !held.step(s));
    if then_body.is_empty() {
        emitted.remove(at);
    }
}

// Which registers hold the same value, along a list of statements.
#[derive(Default)]
struct Held {
    of: HashMap<u32, usize>,
    constants: Vec<Constant>,
    next: usize,
}

impl Held {
    fn fresh(&mut self) -> usize {
        self.next += 1;
        // Even for a value of its own, odd for a constant.
        self.next * 2
    }

    // Goes past a statement; true if it gives a register the value it has.
    fn step(&mut self, s: &Statement) -> bool {
        struct Writes(Vec<u32>);
        impl<'a> Visitor<'a> for Writes {
            fn visit_assign_target(&mut self, t: &'a AssignTarget) {
                if let AssignTarget::Binding(Binding::Register(r)) = t {
                    self.0.push(*r);
                }
                self.walk_assign_target(t);
            }
        }
        if let Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(to)),
            value: Expression::Value(value),
        } = s
        {
            let value = match value {
                Value::Constant(c) => {
                    let k = self.constants.iter().position(|x| x == c);
                    k.unwrap_or_else(|| {
                        self.constants.push(c.clone());
                        self.constants.len() - 1
                    }) * 2
                        + 1
                }
                Value::Binding(Binding::Register(from)) => match self.of.get(from) {
                    Some(v) => *v,
                    None => {
                        let v = self.fresh();
                        self.of.insert(*from, v);
                        v
                    }
                },
                _ => self.fresh(),
            };
            return self.of.insert(*to, value) == Some(value);
        }
        let mut writes = Writes(Vec::new());
        writes.visit_statement(s);
        for r in writes.0 {
            self.of.remove(&r);
        }
        false
    }
}

// An enumeration that only ever takes its first key, outside any loop: an
// inlined `for (k in o) return true; return false` (`hasAny(o)`), left as
//
//   keys = <GetPNameList o>;
//   if (keys === undefined || keys[i] === undefined) { <none> } ...
//
// The first key is a loop that stops at once, and `keys === undefined` is
// `o == null` (GetPNameList's undefined is for null and undefined only):
//
//   keys = undefined; for (k in o) { keys = k; break; }
//   if (o == null || keys === undefined) { <none> } ...
fn first_key_only(stmts: &mut Vec<Statement>) {
    use crate::ir::{MutVisitor, Visitor};
    let mut i = 0;
    while i < stmts.len() {
        let found = match &stmts[i] {
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(r)),
                value,
            } => is_object_keys_call(value).map(|o| (*r, o)),
            _ => None,
        };
        let Some((keys, object)) = found else {
            i += 1;
            continue;
        };
        if !matches!(object, Expression::Value(_)) {
            i += 1;
            continue;
        }
        // Every use of `keys` after it: tests against undefined, and one
        // fetch, in no loop.
        struct Uses {
            keys: u32,
            fetches: usize,
            in_loop: bool,
            other: bool,
            depth: usize,
        }
        impl<'a> Visitor<'a> for Uses {
            fn visit_statement(&mut self, s: &'a Statement) {
                let lp = matches!(
                    s,
                    Statement::While { .. }
                        | Statement::DoWhile { .. }
                        | Statement::For { .. }
                        | Statement::ForIn { .. }
                        | Statement::ForOf { .. }
                );
                if let Statement::Assign {
                    target: AssignTarget::Binding(Binding::Register(r)),
                    ..
                } = s
                {
                    self.other |= *r == self.keys;
                }
                self.depth += lp as usize;
                self.walk_statement(s);
                self.depth -= lp as usize;
            }
            fn visit_expression(&mut self, e: &'a Expression) {
                if is_index_into(e, self.keys) {
                    self.fetches += 1;
                    self.in_loop |= self.depth > 0;
                    return;
                }
                if let Expression::Binary {
                    op: BinaryOp::StrictEq | BinaryOp::StrictNeq,
                    left,
                    right,
                } = e
                {
                    if touches_undefined(left, right, self.keys) {
                        return;
                    }
                }
                if expr_uses_register(e, self.keys)
                    && matches!(e, Expression::Value(Value::Binding(Binding::Register(_))))
                {
                    self.other = true;
                }
                self.walk_expression(e);
            }
        }
        let mut uses = Uses {
            keys,
            fetches: 0,
            in_loop: false,
            other: false,
            depth: 0,
        };
        for s in &stmts[i + 1..] {
            uses.visit_statement(s);
        }
        if uses.fetches != 1 || uses.in_loop || uses.other {
            i += 1;
            continue;
        }
        struct Rewrite<'o> {
            keys: u32,
            object: &'o Expression,
        }
        impl MutVisitor for Rewrite<'_> {
            fn visit_expression(&mut self, e: &mut Expression) {
                if is_index_into(e, self.keys) {
                    *e = Expression::Value(Value::Binding(Binding::Register(self.keys)));
                    return;
                }
                if let Expression::Binary { op, left, right } = e {
                    if matches!(op, BinaryOp::StrictEq | BinaryOp::StrictNeq)
                        && touches_undefined(left, right, self.keys)
                    {
                        let eq = matches!(op, BinaryOp::StrictEq);
                        *e = Expression::binary(
                            if eq { BinaryOp::Eq } else { BinaryOp::Neq },
                            self.object.clone(),
                            Expression::Value(Value::Constant(Constant::Null)),
                        );
                        return;
                    }
                }
                self.walk_expression(e);
            }
        }
        let mut rw = Rewrite {
            keys,
            object: &object,
        };
        for s in stmts[i + 1..].iter_mut() {
            rw.visit_statement(s);
        }
        let var = crate::ir::placeholder::loop_var("key", keys);
        let reg = |v: Expression| Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(keys)),
            value: v,
        };
        stmts.splice(
            i..=i,
            [
                reg(Expression::Value(Value::Constant(Constant::Undefined))),
                Statement::ForIn {
                    variable: var.clone(),
                    object,
                    body: vec![
                        // The loop's own variable, a binding this pass makes.
                        reg(Expression::Value(Value::Binding(Binding::Variable(
                            crate::ir::Var::with_local(
                                var.as_str(),
                                crate::ir::LocalRef::made_here(),
                            ),
                        )))),
                        Statement::Break(None),
                    ],
                },
            ],
        );
        i += 2;
    }
}

// The callee an enumeration the matcher could not rebuild prints with. It is not
// `Object.keys`: that skips inherited keys and runs in another order, and the
// lowering's `Object.keys(o)` lost its argument to the receiver strip and threw.
pub const UNRECOVERED_FOR_IN: &str = "__forInKeys";

// Renames what is left of `GetPNameList` after matching, so an unrecovered loop
// reads as one.
fn mark_unrecovered(stmts: &mut [Statement]) {
    use crate::ir::MutVisitor;
    struct Mark;
    impl MutVisitor for Mark {
        fn visit_expression(&mut self, e: &mut Expression) {
            self.walk_expression(e);
            if let Expression::Call { callee, arguments } = e {
                if arguments.len() == 1 && is_object_keys_callee(callee) {
                    **callee = Expression::Value(Value::Binding(Binding::Variable(
                        crate::ir::Var::free(UNRECOVERED_FOR_IN),
                    )));
                }
            }
        }
    }
    for s in stmts.iter_mut() {
        Mark.visit_statement(s);
    }
}

// Recurse into nested blocks first so inner for-in loops are rebuilt too.
fn recurse(stmts: Vec<Statement>) -> Vec<Statement> {
    stmts
        .into_iter()
        .map(|stmt| match stmt {
            Statement::While { condition, body } => Statement::While {
                condition,
                body: detect_for_in_loops(body),
            },
            Statement::DoWhile { body, condition } => Statement::DoWhile {
                body: detect_for_in_loops(body),
                condition,
            },
            Statement::If {
                condition,
                then_body,
                else_body,
            } => Statement::If {
                condition,
                then_body: detect_for_in_loops(then_body),
                else_body: detect_for_in_loops(else_body),
            },
            Statement::For {
                init,
                condition,
                update,
                body,
            } => Statement::For {
                init,
                condition,
                update,
                body: detect_for_in_loops(body),
            },
            Statement::ForIn {
                variable,
                object,
                body,
            } => Statement::ForIn {
                variable,
                object,
                body: detect_for_in_loops(body),
            },
            Statement::ForOf {
                variable,
                iterable,
                body,
            } => Statement::ForOf {
                variable,
                iterable,
                body: detect_for_in_loops(body),
            },
            Statement::Block(inner) => Statement::Block(detect_for_in_loops(inner)),
            // React's `beginWork` builds props with for-in loops in its cases.
            Statement::Switch {
                discriminant,
                cases,
                default,
            } => Statement::Switch {
                discriminant,
                cases: cases
                    .into_iter()
                    .map(|(c, b)| (c, detect_for_in_loops(b)))
                    .collect(),
                default: default.map(detect_for_in_loops),
            },
            Statement::TryCatch {
                try_body,
                catch_param,
                catch_body,
                finally_body,
            } => Statement::TryCatch {
                try_body: detect_for_in_loops(try_body),
                catch_param,
                catch_body: detect_for_in_loops(catch_body),
                finally_body: detect_for_in_loops(finally_body),
            },
            other => other,
        })
        .collect()
}

// Match `keys = Object.keys(obj)` followed by the enumeration `if`. `rest` is what
// follows the `if`. Returns the statements to put in place of the two.
fn try_match_for_in(
    keys_stmt: &Statement,
    if_stmt: &Statement,
    rest: &[Statement],
) -> Option<Vec<Statement>> {
    // [0] keys_reg = Object.keys(obj)
    let (keys_reg, obj_expr) = match keys_stmt {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(r)),
            value,
        } => (*r, is_object_keys_call(value)?),
        _ => return None,
    };

    // [1] if (keys_reg === undefined) { <exit> } else { <loop> }. The exit is empty, or
    // a copy of what follows the `if`, where the loop's own exit goes (an inner loop's
    // `continue` of the outer one).
    //
    // Or the exit is code of its own: GetPNameList's and GetNextPName's
    // `JmpUndefined` both go to the loop's exit, and the structure put it in
    // the `then` branch alone (moment's `isDurationValid`, inlined, its
    // second loop). The loop then runs into it when the keys run out.
    let (else_body, exit_after) = match if_stmt {
        Statement::If {
            condition,
            then_body,
            else_body,
        } if is_undefined_check_eq(condition, keys_reg) => {
            if then_body.is_empty() || same_code(then_body, rest) {
                (else_body, None)
            } else {
                (else_body, Some(then_body.clone()))
            }
        }
        _ => return None,
    };

    // else_body: [header]; cur_reg = keys_reg[idx]; [label]; while (!(cur_reg === undefined)) { body }
    // The header is the loop header's own statements (copies of variables the body writes),
    // hoisted with the first fetch. They run before every fetch, the last one included.
    let mut idx = 0;
    let mut header: Vec<Statement> = Vec::new();
    let cur_reg = loop {
        match else_body.get(idx)? {
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(r)),
                value,
            } if is_index_into(value, keys_reg) => {
                let r = *r;
                idx += 1;
                break r;
            }
            Statement::Comment(_) => idx += 1,
            s @ Statement::Assign {
                target: AssignTarget::Binding(_),
                value,
            } if !value.has_side_effects() => {
                header.push(s.clone());
                idx += 1;
            }
            _ => return None,
        }
    };
    let touches_plumbing = |s: &Statement| {
        let Statement::Assign {
            target: AssignTarget::Binding(t),
            value,
        } = s
        else {
            return true;
        };
        matches!(t, Binding::Register(r) if *r == cur_reg || *r == keys_reg)
            || expr_uses_register(value, cur_reg)
            || expr_uses_register(value, keys_reg)
    };
    if header.iter().any(touches_plumbing) {
        return None;
    }

    // Skip a label comment between the peeled fetch and the while.
    let mut label = None;
    while let Some(Statement::Comment(text)) = else_body.get(idx) {
        if crate::transforms::codegen::loop_label(text).is_some() {
            label = else_body.get(idx).cloned();
        }
        idx += 1;
    }

    let body = match else_body.get(idx)? {
        Statement::While { condition, body } if is_undefined_check_neq(condition, cur_reg) => body,
        _ => return None,
    };
    // The loop must be the last meaningful statement of the else branch, or be
    // followed by its exit, the same code the null path runs.
    let exit = match if_stmt {
        Statement::If { then_body, .. } => then_body.as_slice(),
        _ => return None,
    };
    if !same_code(&else_body[idx + 1..], &[]) && !same_code(&else_body[idx + 1..], exit) {
        return None;
    }
    // A `break` of the loop went past the exit, as structured; whether that
    // or the exit is right cannot be told, so such a loop is left.
    if exit_after.is_some() && (!same_code(&else_body[idx + 1..], &[]) || breaks_loop(body)) {
        return None;
    }

    // Strip the enumeration back-edge fetch (`cur = keys[idx]`) and the trailing
    // `// continue`, then bind the loop variable.
    let var_name = crate::ir::placeholder::loop_var("key", cur_reg);
    let cleaned: Vec<Statement> = body
        .iter()
        .filter(|s| !matches!(s, Statement::Comment(c) if c == "continue"))
        .filter(|s| !is_assign_of_index(s, cur_reg, keys_reg))
        .cloned()
        .collect();
    let mut map = BTreeMap::new();
    map.insert(cur_reg, var_name.clone());
    let cleaned = rename_registers(cleaned, &map);

    let mut out = Vec::new();
    let mut obj_expr = obj_expr;
    let cleaned = if header.is_empty() {
        cleaned
    } else {
        // `GetPNameList` skips the loop, header and all, for null and undefined only;
        // the test reads the object twice, so anything but a plain value is kept in
        // the register the keys had (object-keys loops over `window`).
        if !matches!(obj_expr, Expression::Value(_)) {
            let held = Expression::Value(Value::Binding(Binding::Register(keys_reg)));
            out.push(Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(keys_reg)),
                value: std::mem::replace(&mut obj_expr, held),
            });
        }
        out.push(Statement::If {
            condition: Expression::binary(
                BinaryOp::Neq,
                obj_expr.clone(),
                Expression::Value(Value::Constant(Constant::Null)),
            ),
            then_body: header.clone(),
            else_body: vec![],
        });
        let label_name = label
            .as_ref()
            .and_then(|s| match s {
                Statement::Comment(t) => crate::transforms::codegen::loop_label(t),
                _ => None,
            })
            .map(str::to_string);
        let mut body = with_header_at_back_edges(cleaned, &header, label_name.as_deref(), false);
        if !always_jumps(&body) {
            body.extend(header.iter().cloned());
        }
        body
    };
    // The loop keeps its label: a `continue label1` inside names it.
    out.extend(label);
    out.push(Statement::ForIn {
        variable: var_name,
        object: obj_expr,
        body: detect_for_in_loops(cleaned),
    });
    out.extend(exit_after.map(detect_for_in_loops).unwrap_or_default());
    Some(out)
}

// An unlabeled `break` of this loop (not of a loop or switch inside it).
fn breaks_loop(body: &[Statement]) -> bool {
    body.iter().any(|s| match s {
        Statement::Break(None) => true,
        Statement::If {
            then_body,
            else_body,
            ..
        } => breaks_loop(then_body) || breaks_loop(else_body),
        Statement::Block(b) => breaks_loop(b),
        Statement::TryCatch {
            try_body,
            catch_body,
            finally_body,
            ..
        } => breaks_loop(try_body) || breaks_loop(catch_body) || breaks_loop(finally_body),
        _ => false,
    })
}

// The two lists run the same code, comments aside.
fn same_code(a: &[Statement], b: &[Statement]) -> bool {
    let code = |s: &[Statement]| -> Vec<Statement> {
        s.iter()
            .filter(|s| !matches!(s, Statement::Comment(_)))
            .cloned()
            .collect()
    };
    code(a) == code(b)
}

// Puts the header before every `continue` of this loop: a `continue` goes back to
// the header, which the rebuilt loop no longer has. Inside a nested loop only a
// `continue` naming this loop's label is this loop's.
fn with_header_at_back_edges(
    stmts: Vec<Statement>,
    header: &[Statement],
    label: Option<&str>,
    nested: bool,
) -> Vec<Statement> {
    let go = |b: Vec<Statement>, nested: bool| with_header_at_back_edges(b, header, label, nested);
    let mut out = Vec::with_capacity(stmts.len());
    for stmt in stmts {
        match stmt {
            Statement::Continue(ref l)
                if (l.is_none() && !nested) || (l.is_some() && l.as_deref() == label) =>
            {
                out.extend(header.iter().cloned());
                out.push(stmt);
            }
            Statement::If {
                condition,
                then_body,
                else_body,
            } => out.push(Statement::If {
                condition,
                then_body: go(then_body, nested),
                else_body: go(else_body, nested),
            }),
            Statement::Block(b) => out.push(Statement::Block(go(b, nested))),
            Statement::TryCatch {
                try_body,
                catch_param,
                catch_body,
                finally_body,
            } => out.push(Statement::TryCatch {
                try_body: go(try_body, nested),
                catch_param,
                catch_body: go(catch_body, nested),
                finally_body: go(finally_body, nested),
            }),
            Statement::Switch {
                discriminant,
                cases,
                default,
            } => out.push(Statement::Switch {
                discriminant,
                cases: cases.into_iter().map(|(c, b)| (c, go(b, nested))).collect(),
                default: default.map(|b| go(b, nested)),
            }),
            Statement::While { condition, body } => out.push(Statement::While {
                condition,
                body: go(body, true),
            }),
            Statement::DoWhile { body, condition } => out.push(Statement::DoWhile {
                body: go(body, true),
                condition,
            }),
            Statement::For {
                init,
                condition,
                update,
                body,
            } => out.push(Statement::For {
                init,
                condition,
                update,
                body: go(body, true),
            }),
            Statement::ForIn {
                variable,
                object,
                body,
            } => out.push(Statement::ForIn {
                variable,
                object,
                body: go(body, true),
            }),
            Statement::ForOf {
                variable,
                iterable,
                body,
            } => out.push(Statement::ForOf {
                variable,
                iterable,
                body: go(body, true),
            }),
            other => out.push(other),
        }
        // What follows a statement that always leaves never runs, and with the header
        // copied in front of its `continue` it would print twice.
        if always_jumps(&out) {
            break;
        }
    }
    out
}

// The list never runs off its end: its last statement leaves, or branches that all do.
fn always_jumps(stmts: &[Statement]) -> bool {
    match stmts
        .iter()
        .rev()
        .find(|s| !matches!(s, Statement::Comment(_)))
    {
        Some(
            Statement::Continue(_)
            | Statement::Break(_)
            | Statement::Return(_)
            | Statement::Throw(_),
        ) => true,
        Some(Statement::If {
            then_body,
            else_body,
            ..
        }) => !else_body.is_empty() && always_jumps(then_body) && always_jumps(else_body),
        _ => false,
    }
}

// `Object.keys(obj)` -> Some(obj)
// The lowering's call has one argument; a call written in the source still has its
// receiver at this stage, so it has two.
pub(crate) fn is_object_keys_call(expr: &Expression) -> Option<Expression> {
    match expr {
        Expression::Call { callee, arguments }
            if arguments.len() == 1 && is_object_keys_callee(callee) =>
        {
            Some(arguments[0].clone())
        }
        _ => None,
    }
}

fn is_object_keys_callee(callee: &Expression) -> bool {
    matches!(
        callee,
        Expression::Member { object, property: PropertyKey::Ident(prop), .. }
            if prop == "keys"
                && matches!(object.as_ref(),
                    Expression::Value(Value::Binding(Binding::Variable(name))) if name == "Object")
    )
}

// `reg[<anything>]`, the GetNextPName lowering (property at the internal index).
// The index is a register GetPNameList writes without the IR knowing, so a
// constant the register held before can be propagated into it: `keys[1]`,
// an index key (React's `createElement`, its `defaultProps` loop).
pub(crate) fn is_index_into(expr: &Expression, base_reg: u32) -> bool {
    if let Expression::Member {
        object,
        property: PropertyKey::Computed(_) | PropertyKey::Index(_),
        ..
    } = expr
    {
        if let Expression::Value(Value::Binding(Binding::Register(r))) = object.as_ref() {
            return *r == base_reg;
        }
    }
    false
}

fn is_assign_of_index(stmt: &Statement, dst_reg: u32, base_reg: u32) -> bool {
    if let Statement::Assign {
        target: AssignTarget::Binding(Binding::Register(r)),
        value,
    } = stmt
    {
        return *r == dst_reg && is_index_into(value, base_reg);
    }
    false
}

// `reg === undefined`
pub(super) fn is_undefined_check_eq(expr: &Expression, reg: u32) -> bool {
    if let Expression::Binary {
        op: BinaryOp::StrictEq,
        left,
        right,
    } = expr
    {
        return touches_undefined(left, right, reg);
    }
    false
}

// `reg !== undefined` or `!(reg === undefined)`
fn is_undefined_check_neq(expr: &Expression, reg: u32) -> bool {
    match expr {
        Expression::Binary {
            op: BinaryOp::StrictNeq,
            left,
            right,
        } => touches_undefined(left, right, reg),
        Expression::Unary {
            op: UnaryOp::Not,
            operand,
        } => is_undefined_check_eq(operand, reg),
        _ => false,
    }
}

fn touches_undefined(left: &Expression, right: &Expression, reg: u32) -> bool {
    let is_reg = |e: &Expression| matches!(e, Expression::Value(Value::Binding(Binding::Register(r))) if *r == reg);
    let is_undef =
        |e: &Expression| matches!(e, Expression::Value(Value::Constant(Constant::Undefined)));
    (is_reg(left) && is_undef(right)) || (is_reg(right) && is_undef(left))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reg(r: u32) -> Expression {
        Expression::Value(Value::Binding(Binding::Register(r)))
    }
    fn set(r: u32, v: Expression) -> Statement {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(r)),
            value: v,
        }
    }
    fn undef() -> Expression {
        Expression::Value(Value::Constant(Constant::Undefined))
    }
    fn keys_of(o: u32) -> Expression {
        Expression::Call {
            callee: Box::new(Expression::member(
                Expression::Value(Value::Binding(Binding::Variable("Object".into()))),
                "keys",
            )),
            arguments: vec![reg(o)],
        }
    }
    // `keys[<index>]`, the fetch.
    fn fetch(keys: u32, index: PropertyKey) -> Expression {
        Expression::Member {
            object: Box::new(reg(keys)),
            property: index,
            optional: false,
        }
    }
    fn is_undef(r: u32) -> Expression {
        Expression::binary(BinaryOp::StrictEq, reg(r), undef())
    }
    // keys = <enumerate o>; if (keys === undefined) { exit } else { cur = keys[i];
    // while (!(cur === undefined)) { use(cur); continue; } }
    fn lowered(index: PropertyKey, exit: Vec<Statement>) -> Vec<Statement> {
        vec![
            set(2, keys_of(1)),
            Statement::If {
                condition: is_undef(2),
                then_body: exit,
                else_body: vec![
                    set(3, fetch(2, index)),
                    Statement::While {
                        condition: Expression::Unary {
                            op: UnaryOp::Not,
                            operand: Box::new(is_undef(3)),
                        },
                        body: vec![
                            Statement::Expr(Expression::call(reg(9), vec![reg(3)])),
                            Statement::Continue(None),
                        ],
                    },
                ],
            },
        ]
    }

    // `d = s` in the loop's header, with `before` in front of the loop: whether the test for
    // null that guards the copy is left.
    fn guarded(before: Vec<Statement>) -> bool {
        let mut list = lowered(PropertyKey::Index(1), vec![]);
        let Statement::If { else_body, .. } = &mut list[1] else {
            panic!("the test");
        };
        else_body.insert(0, set(7, reg(8)));
        let out = detect_for_in_loops(before.into_iter().chain(list).collect());
        assert!(out.iter().any(|s| matches!(s, Statement::ForIn { .. })));
        out.iter().any(|s| matches!(s, Statement::If { .. }))
    }

    #[test]
    fn a_header_copy_of_a_value_already_there_needs_no_test() {
        let truth = |b| Expression::Value(Value::Constant(Constant::Bool(b)));
        assert!(!guarded(vec![set(8, truth(true)), set(7, truth(true))]));
        assert!(!guarded(vec![set(7, reg(8))]));
        assert!(!guarded(vec![set(7, reg(4)), set(8, reg(4))]));
    }

    #[test]
    fn a_header_copy_that_changes_something_keeps_it() {
        let truth = |b| Expression::Value(Value::Constant(Constant::Bool(b)));
        assert!(guarded(vec![]));
        assert!(guarded(vec![set(8, truth(true)), set(7, truth(false))]));
        // Set again since: on its own, in a branch, or the register it was copied from.
        let branch = Statement::If {
            condition: reg(5),
            then_body: vec![set(8, truth(false))],
            else_body: vec![],
        };
        assert!(guarded(vec![set(7, reg(8)), branch]));
        assert!(guarded(vec![set(7, reg(8)), set(8, truth(false))]));
        assert!(guarded(vec![
            set(7, reg(4)),
            set(4, truth(true)),
            set(8, reg(4))
        ]));
    }

    // The index register holds a constant propagated into it: `keys[1]`.
    #[test]
    fn a_constant_index_is_still_the_fetch() {
        let out = detect_for_in_loops(lowered(PropertyKey::Index(1), vec![]));
        assert!(matches!(&out[..], [Statement::ForIn { .. }]), "{out:?}");
    }

    // In a `switch` case.
    #[test]
    fn a_loop_in_a_switch_case_is_rebuilt() {
        let out = detect_for_in_loops(vec![Statement::Switch {
            discriminant: reg(0),
            cases: vec![(
                Expression::Value(Value::Constant(Constant::Integer(1))),
                lowered(PropertyKey::Computed(Box::new(reg(4))), vec![]),
            )],
            default: None,
        }]);
        let Statement::Switch { cases, .. } = &out[0] else {
            panic!()
        };
        assert!(
            matches!(&cases[0].1[..], [Statement::ForIn { .. }]),
            "{cases:?}"
        );
    }

    // The exit is in the `then` branch alone: the loop runs into it.
    #[test]
    fn an_exit_of_its_own_follows_the_loop() {
        let exit = vec![Statement::Expr(Expression::call(reg(8), vec![]))];
        let out = detect_for_in_loops(lowered(PropertyKey::Index(1), exit.clone()));
        assert!(
            matches!(&out[..], [Statement::ForIn { .. }, e] if *e == exit[0]),
            "{out:?}"
        );
    }

    // `for (k in o) return true; return false`, inlined: one fetch, no loop.
    #[test]
    fn a_first_key_test_is_a_loop_that_stops() {
        let out = detect_for_in_loops(vec![
            set(2, keys_of(1)),
            Statement::If {
                condition: Expression::binary(
                    BinaryOp::Or,
                    is_undef(2),
                    Expression::binary(
                        BinaryOp::StrictEq,
                        fetch(2, PropertyKey::Index(0)),
                        undef(),
                    ),
                ),
                then_body: vec![Statement::Return(Some(undef()))],
                else_body: vec![],
            },
        ]);
        assert!(
            matches!(&out[1], Statement::ForIn { body, .. } if matches!(body.last(), Some(Statement::Break(None)))),
            "{out:?}"
        );
        let text = format!("{:?}", out[2]);
        assert!(
            !text.contains("Index(0)") && text.contains("Null"),
            "{text}"
        );
    }
}
