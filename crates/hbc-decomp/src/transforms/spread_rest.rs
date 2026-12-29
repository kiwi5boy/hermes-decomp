use crate::ir::{AssignTarget, Binding, Expression, PropertyKey, Statement, Value};

mod apply;
mod named;

pub use named::fold_named_spreads;

// Reconstruct spread syntax from the Hermes spread/apply protocol.
//
// Array spread `[...a, 4, 5]` compiles to:
//   t = []                               (NewArray, size hint)
//   _ = HermesBuiltin.arraySpread(t, a, 0)
//   t[idx]   = 4                         (PutOwnByVal, idx = arraySpread's return)
//   t[idx+1] = 5
//   -> t = [...a, 4, 5]
//
// Spread call `f(...a)` compiles to a spread-built argument array passed to
//   HermesBuiltin.apply(f, args, thisArg)
//   -> f(...a)            (thisArg undefined)
//   -> f.apply(thisArg, args)  (otherwise)
pub fn transform_spread_rest(stmts: &mut Vec<Statement>) {
    use crate::ir::MutVisitor;
    // Every list, inner ones first: an array filled inside a branch is one too.
    #[derive(Default)]
    struct Lists(std::collections::HashSet<Binding>);
    impl MutVisitor for Lists {
        fn visit_statement_list(&mut self, stmts: &mut Vec<Statement>) {
            self.walk_statement_list(stmts);
            transform_list(stmts, &mut self.0);
        }
    }
    let mut lists = Lists::default();
    lists.visit_statement_list(stmts);
    drop_start_positions(stmts, lists.0);
}

// `n = 0; n = arraySpread(t, a, n)`, `n` an environment slot a generator keeps its
// registers in: with the fold nothing counts in `n` any more, and `n = 0` was left
// to print as a store into whatever variable shares the slot's name.
fn drop_start_positions(stmts: &mut Vec<Statement>, counters: std::collections::HashSet<Binding>) {
    use crate::ir::{MutVisitor, Visitor};
    if counters.is_empty() {
        return;
    }
    struct Read(std::collections::HashSet<Binding>);
    impl<'a> Visitor<'a> for Read {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(b)) = e {
                self.0.remove(b);
            }
            self.walk_expression(e);
        }
    }
    let mut unread = Read(counters);
    for s in stmts.iter() {
        unread.visit_statement(s);
    }
    struct Drop(std::collections::HashSet<Binding>);
    impl MutVisitor for Drop {
        fn visit_statement_list(&mut self, stmts: &mut Vec<Statement>) {
            self.walk_statement_list(stmts);
            stmts.retain(|s| {
                !matches!(s, Statement::Assign {
                    target: AssignTarget::Binding(b),
                    value: Expression::Value(Value::Constant(crate::ir::Constant::Integer(_))),
                } if self.0.contains(b))
            });
        }
    }
    Drop(unread.0).visit_statement_list(stmts);
}

fn transform_list(stmts: &mut Vec<Statement>, counters: &mut std::collections::HashSet<Binding>) {
    fold_array_spreads(stmts, counters);
    apply::reconstruct_apply(stmts);

    // Rest args: `r = HermesBuiltin.copyRestArgs(N)` is `arguments` from index N as
    // a real array. N == 0 -> `[...arguments]`; otherwise
    // `Array.prototype.slice.call(arguments, N)`. (A bare spread would be invalid
    // outside an array/call, e.g. `return ...arguments`.)
    for stmt in stmts.iter_mut() {
        if let Statement::Assign { value, .. } = stmt {
            if let Some(args) = is_builtin_call(value, "copyRestArgs") {
                let all_args = || Expression::Array {
                    // `Value::Arguments`, which the renderer reads: a function
                    // that uses it is not printed as an arrow, which has none.
                    elements: vec![Some(Expression::Spread(Box::new(Expression::Value(
                        Value::Arguments,
                    ))))],
                };
                // args[0] is the call's receiver slot, which W12 strips.
                let n_is_zero = matches!(
                    args.get(1),
                    Some(Expression::Value(Value::Constant(
                        crate::ir::Constant::Integer(0)
                    ))) | None
                );
                *value = if n_is_zero {
                    all_args() // [...arguments]
                } else {
                    // [...arguments].slice(N)
                    Expression::Call {
                        callee: Box::new(Expression::member(all_args(), "slice")),
                        arguments: vec![args[1].clone()],
                    }
                };
            }
        }
    }
}

// Fold `t = []; arraySpread(t, src, _); t[..]=v; ...` into `t = [...src, v, ...]`.
// `counters`: the slots and variables the folded spreads returned their end in.
fn fold_array_spreads(
    stmts: &mut Vec<Statement>,
    counters: &mut std::collections::HashSet<Binding>,
) {
    let mut i = 0;
    while i < stmts.len() {
        let arr_reg = match array_literal_reg(&stmts[i]) {
            Some(r) => r,
            None => {
                i += 1;
                continue;
            }
        };

        // The array register may be aliased by call-frame setup `Mov`s
        // (`r9 = r6`) before the spread/put statements, interleaved with unrelated
        // pure setup (`r_src = items`, `r_zero = 0`). Track aliases, collect the
        // spread/put statements to remove, and step over pure unrelated ones.
        let mut aliases: std::collections::HashSet<u32> = std::collections::HashSet::new();
        aliases.insert(arr_reg);

        let mut elements: Vec<Option<Expression>> = existing_elements(&stmts[i]);
        let mut remove: Vec<usize> = Vec::new();
        let mut copies: Vec<usize> = Vec::new();
        let mut saw_spread = false;
        // Registers the stepped-over statements assign.
        let mut set_between: std::collections::HashSet<u32> = std::collections::HashSet::new();
        // Registers that hold a position in the array: what a spread returned, a
        // constant, or one of them plus a constant.
        let mut places: std::collections::HashSet<u32> = std::collections::HashSet::new();
        // Those of `places` that come from a spread.
        let mut ends: std::collections::HashSet<u32> = std::collections::HashSet::new();
        // Property reads stepped over: `f = o.m; spread(t, f.call(o))`.
        let mut methods: std::collections::HashMap<u32, Expression> = Default::default();
        let mut j = i + 1;
        while j < stmts.len() {
            if let Some(sources) = arr_spread_into(&stmts[j], &aliases) {
                elements.extend(sources.into_iter().map(spread));
                places.extend(assigned_register(&stmts[j]));
                ends.extend(assigned_register(&stmts[j]));
                saw_spread = true;
                remove.push(j);
            } else if let Some((sources, val)) = put_at_spread_end(&stmts[j], &aliases) {
                // `t[arraySpread(t, src, k)] = v`: the store after the spread
                // indexed by its return, folded into one statement.
                elements.extend(sources.into_iter().map(spread));
                elements.push(Some(val));
                saw_spread = true;
                remove.push(j);
            } else if let Some(val) = put_into_array(&stmts[j], &aliases, &places) {
                elements.push(Some(val));
                remove.push(j);
            } else if let Some(dst) = alias_copy(&stmts[j], &aliases) {
                // Call-frame setup, or the variable a branch leaves the array in
                // (`if (a) { t = […x]; v = t } … v`): the copy stays, and goes as
                // dead where nothing reads it.
                aliases.insert(dst);
                copies.push(j);
            } else if let Some(dst) = skippable_setup(&stmts[j], &aliases) {
                // Unrelated pure call-frame setup, leave it (becomes dead). An
                // element that reads what it overwrites was taken before it.
                let mut taken = elements.iter().flatten();
                if taken.any(|e| crate::ir::expr_uses_register(e, dst)) {
                    break;
                }
                set_between.insert(dst);
                if let Some(value @ Expression::Member { .. }) = assigned_value(&stmts[j]) {
                    methods.insert(dst, value.clone());
                }
                if matches!(&stmts[j], Statement::Assign { value, .. } if is_place(value, &places))
                {
                    // The place after an element, counted on from a spread's end:
                    // the literal needs no counting, and that end is gone.
                    let counts_on =
                        assigned_value(&stmts[j]).is_some_and(|v| reads_any_in(v, &ends));
                    if counts_on {
                        ends.insert(dst);
                        remove.push(j);
                    }
                    places.insert(dst);
                } else {
                    places.remove(&dst);
                    ends.remove(&dst);
                }
            } else {
                break;
            }
            j += 1;
        }

        if saw_spread && !end_is_read(stmts, &remove, j) {
            counters.extend(remove.iter().filter_map(|&k| match &stmts[k] {
                // A register's leftover goes with the other dead registers.
                Statement::Assign {
                    target: AssignTarget::Binding(b),
                    ..
                } if !matches!(b, Binding::Register(_)) => Some(b.clone()),
                _ => None,
            }));
            for e in elements.iter_mut().flatten() {
                put_methods_back(e, &methods);
            }
            if let Statement::Assign { target, .. } = &stmts[i] {
                let target = target.clone();
                // An element made after the empty array (`t = []; spread(t, a);
                // v = {…}; t[n] = v`) is there only where the last store was.
                let uses_later = elements.iter().flatten().any(|e| {
                    set_between
                        .iter()
                        .any(|&r| crate::ir::expr_uses_register(e, r))
                });
                let literal = Statement::Assign {
                    target,
                    value: Expression::Array { elements },
                };
                match remove.last() {
                    Some(&last) if uses_later => {
                        // The copies above the literal move below it.
                        let above = copies.iter().copied().filter(|&c| c < last);
                        let moved: Vec<Statement> =
                            above.clone().map(|c| stmts[c].clone()).collect();
                        remove.pop();
                        remove.push(i);
                        remove.extend(above);
                        remove.sort_unstable();
                        stmts.splice(last..=last, std::iter::once(literal).chain(moved));
                    }
                    _ => stmts[i] = literal,
                }
            }
            for &idx in remove.iter().rev() {
                stmts.remove(idx);
            }
        }
        i += 1;
    }
}

// Whether what a spread among `folded` returns, or an index computed from it, is
// read from `after` on: the array is then filled further on, and needs the index.
fn end_is_read(stmts: &[Statement], folded: &[usize], after: usize) -> bool {
    use std::collections::HashSet;
    let assigned = assigned_register;
    let mut ends: HashSet<u32> = HashSet::new();
    let (Some(&first), Some(rest)) = (folded.first(), stmts.get(after..)) else {
        return false;
    };
    for (i, stmt) in stmts.iter().enumerate().take(after).skip(first) {
        let Some(r) = assigned(stmt) else { continue };
        let Statement::Assign { value, .. } = stmt else {
            continue;
        };
        let spread = is_builtin_call(value, "arraySpread").is_some() && folded.contains(&i);
        let next = ends
            .iter()
            .any(|&e| crate::ir::expr_uses_register(value, e));
        if spread || next {
            ends.insert(r);
        } else {
            ends.remove(&r);
        }
    }
    for stmt in rest {
        if ends.is_empty() {
            break;
        }
        if reads_any(stmt, &ends) {
            return true;
        }
        if let Some(r) = assigned(stmt) {
            ends.remove(&r);
        }
    }
    false
}

fn assigned_register(stmt: &Statement) -> Option<u32> {
    match stmt {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(r)),
            ..
        } => Some(*r),
        _ => None,
    }
}

// Whether `key` is a position the compiler counts while it fills a literal. Any
// other key is the source's own: `items = [...old]; items[items.findIndex(f)] =
// v` replaces an element, and as `[...old, v]` it appended one.
fn is_place(key: &Expression, places: &std::collections::HashSet<u32>) -> bool {
    match key {
        Expression::Value(Value::Binding(Binding::Register(r))) => places.contains(r),
        Expression::Value(Value::Constant(_)) => true,
        Expression::Binary {
            op: crate::ir::BinaryOp::Add,
            left,
            right,
        } => is_place(left, places) && is_place(right, places),
        Expression::Unary {
            op: crate::ir::UnaryOp::Numeric,
            operand,
        } => is_place(operand, places),
        _ => false,
    }
}

// `f(o, x)`, the first argument the call's `this`, with `f = o.m` read before the
// literal, is `o.m(o, x)` again. Two such reads side by side became `({ m, m: m2 } =
// o)`, and the calls lost their object.
fn put_methods_back(e: &mut Expression, methods: &std::collections::HashMap<u32, Expression>) {
    use crate::ir::MutVisitor;
    struct Back<'m>(&'m std::collections::HashMap<u32, Expression>);
    impl MutVisitor for Back<'_> {
        fn visit_expression(&mut self, e: &mut Expression) {
            if let Expression::Call { callee, arguments } = e {
                if let Expression::Value(Value::Binding(Binding::Register(r))) = callee.as_ref() {
                    if let Some(read @ Expression::Member { object, .. }) = self.0.get(r) {
                        if arguments.first() == Some(object.as_ref()) {
                            **callee = read.clone();
                        }
                    }
                }
            }
            self.walk_expression(e);
        }
    }
    Back(methods).visit_expression(e);
}

fn assigned_value(stmt: &Statement) -> Option<&Expression> {
    match stmt {
        Statement::Assign { value, .. } => Some(value),
        _ => None,
    }
}

fn reads_any_in(e: &Expression, regs: &std::collections::HashSet<u32>) -> bool {
    regs.iter().any(|&r| crate::ir::expr_uses_register(e, r))
}

fn reads_any(stmt: &Statement, regs: &std::collections::HashSet<u32>) -> bool {
    use crate::ir::Visitor;
    struct Reads<'r>(&'r std::collections::HashSet<u32>, bool);
    impl<'a> Visitor<'a> for Reads<'_> {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(Binding::Register(r))) = e {
                self.1 |= self.0.contains(r);
            }
            self.walk_expression(e);
        }
    }
    let mut reads = Reads(regs, false);
    reads.visit_statement(stmt);
    reads.1
}

pub(super) fn resolve_array_elements(
    expr: &Expression,
    before: &[Statement],
) -> Option<Vec<Expression>> {
    if let Expression::Array { elements } = expr {
        return Some(elements.iter().flatten().cloned().collect());
    }
    if let Expression::Value(Value::Binding(Binding::Register(r))) = expr {
        for stmt in before.iter().rev() {
            if let Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(tr)),
                value,
            } = stmt
            {
                if tr == r {
                    if let Expression::Array { elements } = value {
                        return Some(elements.iter().flatten().cloned().collect());
                    }
                    return None;
                }
            }
            // `items = []; if (n) { items.push(x) } f(...items)`: the literal is
            // not what the array holds any more.
            if reads_any(stmt, &std::collections::HashSet::from([*r])) {
                return None;
            }
        }
    }
    None
}

// `reg = [..]` -> the register. An empty literal is the Hermes size hint. A
// literal that already has elements is the head of `[head, ...rest]`.
fn array_literal_reg(stmt: &Statement) -> Option<u32> {
    if let Statement::Assign {
        target: AssignTarget::Binding(Binding::Register(r)),
        value,
    } = stmt
    {
        if matches!(value, Expression::Array { .. }) {
            return Some(*r);
        }
    }
    None
}

fn existing_elements(stmt: &Statement) -> Vec<Option<Expression>> {
    if let Statement::Assign {
        value: Expression::Array { elements },
        ..
    } = stmt
    {
        // A size hint (`[,]` / holes only) is not a head. Real elements are.
        if elements.iter().any(|e| e.is_some()) {
            return elements.clone();
        }
    }
    Vec::new()
}

fn spread(source: Expression) -> Option<Expression> {
    Some(Expression::Spread(Box::new(source)))
}

// `_ = HermesBuiltin.arraySpread(arr, src, _)` targeting the array -> its source.
// `[...a, ...b]` starts the second spread where the first ended, and with the
// calls folded together the first is the second's position: `arraySpread(arr, b,
// arraySpread(arr, a, 0))` gives both, in order.
fn arr_spread_into(
    stmt: &Statement,
    arrs: &std::collections::HashSet<u32>,
) -> Option<Vec<Expression>> {
    let value = match stmt {
        Statement::Assign { value, .. } => value,
        Statement::Expr(value) => value,
        _ => return None,
    };
    let args = is_builtin_call(value, "arraySpread")?;
    // `[target, source, ...]` is the real call. CallBuiltin also keeps the
    // frame's `this` slot, so the same call can arrive as
    // `[this, target, source, ...]`. The target is whichever of the first two
    // arguments is the array being filled.
    let source_at = if reg_in(&args.first(), arrs) {
        1
    } else if args.len() >= 3 && reg_in(&args.get(1), arrs) {
        2
    } else {
        return None;
    };
    let source = args.get(source_at)?.clone();
    let mut sources = match args.get(source_at + 1) {
        Some(at) if is_builtin_call(at, "arraySpread").is_some() => {
            arr_spread_into(&Statement::Expr(at.clone()), arrs)?
        }
        Some(at) if at.has_side_effects() => return None,
        _ => Vec::new(),
    };
    sources.push(source);
    Some(sources)
}

fn reg_in(expr: &Option<&Expression>, arrs: &std::collections::HashSet<u32>) -> bool {
    match expr {
        Some(Expression::Value(Value::Binding(Binding::Register(r)))) => arrs.contains(r),
        _ => false,
    }
}

// `arr[..] = val` targeting the array -> Some(val).
fn put_into_array(
    stmt: &Statement,
    arrs: &std::collections::HashSet<u32>,
    places: &std::collections::HashSet<u32>,
) -> Option<Expression> {
    if let Statement::Assign {
        target: AssignTarget::Index { object, key },
        value,
    } = stmt
    {
        if !is_place(key, places) {
            return None;
        }
        if let Expression::Value(Value::Binding(Binding::Register(r))) = object {
            if arrs.contains(r) {
                return Some(value.clone());
            }
        }
    }
    None
}

// `arr[HermesBuiltin.arraySpread(arr, src, _)] = val` -> Some((sources, val)): the
// element after a spread, stored at the index the spread returns
// (`[0, ...s, 5]`).
fn put_at_spread_end(
    stmt: &Statement,
    arrs: &std::collections::HashSet<u32>,
) -> Option<(Vec<Expression>, Expression)> {
    let Statement::Assign {
        target: AssignTarget::Index { object, key },
        value,
    } = stmt
    else {
        return None;
    };
    if !reg_in(&Some(object), arrs) {
        return None;
    }
    let src = arr_spread_into(&Statement::Expr(key.clone()), arrs)?;
    Some((src, value.clone()))
}

// The register of a pure assignment that does not reference the array, safe to step
// over while scanning for the array's spread/put statements (e.g. the source
// register and zero index loaded into the arraySpread call frame).
fn skippable_setup(stmt: &Statement, arrs: &std::collections::HashSet<u32>) -> Option<u32> {
    if let Statement::Assign {
        target: AssignTarget::Binding(Binding::Register(dst)),
        value,
    } = stmt
    {
        // Don't step over a statement that reads the array (it might consume it
        // in a way we don't model).
        let skips = !arrs.contains(dst)
            && !value.has_side_effects()
            && !arrs
                .iter()
                .any(|&r| crate::ir::expr_uses_register(value, r));
        return skips.then_some(*dst);
    }
    None
}

// `dst = <array-alias>` (register copy) -> Some(dst).
fn alias_copy(stmt: &Statement, arrs: &std::collections::HashSet<u32>) -> Option<u32> {
    if let Statement::Assign {
        target: AssignTarget::Binding(Binding::Register(dst)),
        value: Expression::Value(Value::Binding(Binding::Register(src))),
    } = stmt
    {
        if arrs.contains(src) {
            return Some(*dst);
        }
    }
    None
}

// If `value` is a call to `HermesBuiltin.<name>(...)`, return its arguments. The
// callee object is lowered as `globalThis.HermesBuiltin` (Member on Global) or a
// bare `HermesBuiltin` variable.
pub(super) fn is_builtin_call(value: &Expression, name: &str) -> Option<Vec<Expression>> {
    if let Expression::Call { callee, arguments } = value {
        if let Expression::Member {
            object,
            property: PropertyKey::Ident(p),
            ..
        } = &**callee
        {
            if p == name && is_hermes_builtin_obj(object) {
                return Some(arguments.clone());
            }
        }
    }
    None
}

fn is_hermes_builtin_obj(expr: &Expression) -> bool {
    // Modern bytecode names the internal-builtin object `HermesBuiltin`; legacy
    // (HBC < 74) names it `HermesInternal`.
    fn is_name(n: &str) -> bool {
        n == "HermesBuiltin" || n == "HermesInternal"
    }
    match expr {
        // bare `HermesBuiltin` / `HermesInternal`
        Expression::Value(Value::Binding(Binding::Variable(n))) => is_name(n),
        // `globalThis.HermesBuiltin`
        Expression::Member {
            object,
            property: PropertyKey::Ident(p),
            ..
        } => is_name(p) && matches!(object.as_ref(), Expression::Value(Value::Global)),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::Constant;

    fn reg(r: u32) -> Expression {
        Expression::Value(Value::Binding(Binding::Register(r)))
    }
    fn put(key: Expression, value: Expression) -> Statement {
        Statement::Assign {
            target: AssignTarget::Index {
                object: reg(0),
                key,
            },
            value,
        }
    }
    // r0 = []; r1 = HermesBuiltin.arraySpread(r0, r9, 0);
    fn spread() -> Vec<Statement> {
        let builtin = Expression::Value(Value::Binding(Binding::Variable("HermesBuiltin".into())));
        vec![
            Statement::assign_reg(0, Expression::Array { elements: vec![] }),
            Statement::assign_reg(
                1,
                Expression::Call {
                    callee: Box::new(Expression::member(builtin, "arraySpread")),
                    arguments: vec![
                        reg(0),
                        reg(9),
                        Expression::Value(Value::Constant(Constant::Integer(0))),
                    ],
                },
            ),
        ]
    }

    #[test]
    fn elements_stored_after_a_spread_fold_into_the_literal() {
        let mut stmts = spread();
        stmts.push(put(reg(1), reg(8)));
        stmts.push(Statement::Return(Some(reg(0))));
        transform_spread_rest(&mut stmts);
        assert_eq!(stmts.len(), 2, "{stmts:?}");
    }

    fn call_spread(source: u32, at: Expression) -> Expression {
        let builtin = Expression::Value(Value::Binding(Binding::Variable("HermesBuiltin".into())));
        Expression::Call {
            callee: Box::new(Expression::member(builtin, "arraySpread")),
            arguments: vec![reg(0), reg(source), at],
        }
    }

    // r0 = []; r1 = arraySpread(r0, r9, arraySpread(r0, r8, 0)): [...r8, ...r9]
    #[test]
    fn a_spread_that_starts_where_another_ends_keeps_both() {
        let zero = Expression::Value(Value::Constant(Constant::Integer(0)));
        let mut stmts = vec![
            Statement::assign_reg(0, Expression::Array { elements: vec![] }),
            Statement::assign_reg(1, call_spread(9, call_spread(8, zero))),
        ];
        transform_spread_rest(&mut stmts);
        let elements = [8, 9].map(|r| Some(Expression::Spread(Box::new(reg(r)))));
        assert_eq!(
            stmts,
            vec![Statement::assign_reg(
                0,
                Expression::Array {
                    elements: elements.to_vec()
                }
            )]
        );
    }

    // r7 = {}; r0[r1] = r7: the literal reads r7, so it comes after it.
    #[test]
    fn an_element_made_after_the_empty_array_comes_before_the_literal() {
        let mut stmts = spread();
        let made = Statement::assign_reg(7, Expression::Object { properties: vec![] });
        stmts.push(made.clone());
        stmts.push(put(reg(1), reg(7)));
        transform_spread_rest(&mut stmts);
        assert_eq!(stmts.len(), 2, "{stmts:?}");
        assert_eq!(stmts[0], made);
    }

    // r0 = [...r9]; r0[r5] = r8, r5 not a place in the literal: a replacement.
    #[test]
    fn a_store_at_an_index_of_its_own_is_no_element() {
        let mut stmts = spread();
        stmts.push(put(reg(5), reg(8)));
        transform_spread_rest(&mut stmts);
        assert_eq!(stmts.len(), 2, "{stmts:?}");
        assert_eq!(stmts[1], put(reg(5), reg(8)));
    }

    // The literal reads r7 inside a spread, and is filled inside a branch.
    #[test]
    fn a_source_made_after_the_empty_array_comes_before_the_literal() {
        let made = Statement::assign_reg(7, Expression::Array { elements: vec![] });
        let mut then_body = spread();
        then_body.push(made.clone());
        then_body.push(Statement::assign_reg(2, call_spread(7, reg(1))));
        let mut stmts = vec![Statement::If {
            condition: reg(5),
            then_body,
            else_body: vec![],
        }];
        transform_spread_rest(&mut stmts);
        let Statement::If { then_body, .. } = &stmts[0] else {
            panic!("{stmts:?}");
        };
        assert_eq!(then_body.len(), 2, "{then_body:?}");
        assert_eq!(then_body[0], made);
    }

    // r0 = []; r7 = r5.m; arraySpread(r0, r7(r5), 0): [...r5.m(r5)]
    #[test]
    fn a_method_read_before_the_spread_stays_with_its_object() {
        let read = Expression::member(reg(5), "m");
        let mut into = call_spread(9, Expression::Value(Value::Constant(Constant::Integer(0))));
        if let Expression::Call { arguments, .. } = &mut into {
            arguments[1] = Expression::call(reg(7), vec![reg(5)]);
        }
        let mut stmts = vec![
            Statement::assign_reg(0, Expression::Array { elements: vec![] }),
            Statement::assign_reg(7, read.clone()),
            Statement::assign_reg(1, into),
        ];
        transform_spread_rest(&mut stmts);
        let call = Expression::call(read, vec![reg(5)]);
        assert_eq!(
            stmts.first(),
            Some(&Statement::assign_reg(
                0,
                Expression::Array {
                    elements: vec![Some(Expression::Spread(Box::new(call)))]
                }
            ))
        );
    }

    // n = 0; r0 = []; n = arraySpread(r0, r9, n)
    #[test]
    fn a_counter_kept_in_a_slot_goes_with_the_spread() {
        let slot = || Binding::ClosureVar {
            level: 1,
            slot: 1,
            scope: Default::default(),
        };
        let n = || Expression::Value(Value::Binding(slot()));
        let to_n = |value| Statement::Assign {
            target: AssignTarget::Binding(slot()),
            value,
        };
        let zero = Expression::Value(Value::Constant(Constant::Integer(0)));
        let mut stmts = vec![
            to_n(zero.clone()),
            Statement::assign_reg(0, Expression::Array { elements: vec![] }),
            to_n(call_spread(9, n())),
        ];
        let mut read_later = stmts.clone();
        transform_spread_rest(&mut stmts);
        assert_eq!(stmts.len(), 1, "{stmts:?}");
        read_later.push(Statement::Return(Some(n())));
        transform_spread_rest(&mut read_later);
        assert_eq!(read_later[0], to_n(zero), "{read_later:?}");
    }

    // r0 = []; r1 = arraySpread(r0, r9, 0); r0[r1] = r8; r2 = r1 + 1
    #[test]
    fn the_place_after_the_last_element_goes_with_the_spread() {
        let mut stmts = spread();
        stmts.push(put(reg(1), reg(8)));
        stmts.push(Statement::assign_reg(
            2,
            Expression::Binary {
                op: crate::ir::BinaryOp::Add,
                left: Box::new(reg(1)),
                right: Box::new(Expression::Value(Value::Constant(Constant::Integer(1)))),
            },
        ));
        transform_spread_rest(&mut stmts);
        assert_eq!(stmts.len(), 1, "{stmts:?}");
    }

    // r0 = []; if (r5) { r0[0] = r8 } f(...r0)
    #[test]
    fn an_array_filled_since_is_not_its_literal() {
        let filled = Statement::If {
            condition: reg(5),
            then_body: vec![put(
                Expression::Value(Value::Constant(Constant::Integer(0))),
                reg(8),
            )],
            else_body: vec![],
        };
        let empty = Statement::assign_reg(0, Expression::Array { elements: vec![] });
        assert!(resolve_array_elements(&reg(0), &[empty.clone(), filled]).is_none());
        assert_eq!(resolve_array_elements(&reg(0), &[empty]), Some(vec![]));
    }

    // if (r5) { r0 = [...r9]; r6 = r0 } return r6
    #[test]
    fn a_copy_of_the_array_read_after_the_branch_stays() {
        let mut then_body = spread();
        let copy = Statement::assign_reg(6, reg(0));
        then_body.push(copy.clone());
        let mut stmts = vec![
            Statement::If {
                condition: reg(5),
                then_body,
                else_body: vec![],
            },
            Statement::Return(Some(reg(6))),
        ];
        transform_spread_rest(&mut stmts);
        let Statement::If { then_body, .. } = &stmts[0] else {
            panic!("{stmts:?}");
        };
        assert_eq!(then_body.last(), Some(&copy), "{then_body:?}");
    }

    // r7 = f(); r0[r1] = r7: the call stops the fold, and the store needs r1.
    #[test]
    fn a_spread_whose_end_is_read_further_on_stays() {
        let mut stmts = spread();
        let call = Expression::call(reg(6), vec![]);
        stmts.push(Statement::assign_reg(7, call));
        stmts.push(put(reg(1), reg(7)));
        let before = stmts.clone();
        transform_spread_rest(&mut stmts);
        assert_eq!(stmts, before);
    }
}
