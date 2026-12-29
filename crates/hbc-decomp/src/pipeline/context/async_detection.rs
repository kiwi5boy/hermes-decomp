// Async detection: Babel async-to-generator pattern detection and unwrapping.

// Maximum depth for following single-return wrapper chains to find the innermost body.
const MAX_WRAPPER_CHAIN_DEPTH: usize = 10;

use crate::analysis::ClosureContext;
use crate::file::BytecodeFile;
use crate::ir::{Binding, MutVisitor as _, Statement, Value};
use std::collections::BTreeMap;

// Detect the Babel async-to-generator pattern: `asyncGeneratorStep.default(function*() { ... })`
// or `_asyncToGenerator(function*() { ... })`. Returns the function IDs of generator functions
// that are actually async function bodies.
//
// Any call given a generator looks like one: only a generator that `spawnAsync` or a
// helper that awaits it is given (`awaited::babel_async`, from the bytecode) is one.
// Babel's `_wrapAsyncGenerator(function* () {…})` and a library's own runner take the
// generator as one, whose `yield`s are not awaits.
pub(super) fn detect_async_generator_wrappers(
    all_ir: &BTreeMap<u32, Vec<Statement>>,
    ctx: &ClosureContext,
) -> Vec<u32> {
    let mut async_func_ids = Vec::new();

    for stmts in all_ir.values() {
        for stmt in stmts {
            collect_async_generators_from_stmt(stmt, &mut async_func_ids);
        }
    }
    // `_wrapAsyncGenerator(function* () {...})` has the same shape as
    // `_asyncToGenerator`, but its body is an async generator's: `yield` is a
    // yield there, and only it delegates (`yield* _asyncGeneratorDelegate(..)`),
    // which no `await` can say. It stays a generator.
    // The generator passed is often still the thin wrapper; the yields are in
    // the inner body it creates.
    let spawned = spawned_functions(all_ir);
    async_func_ids.retain(|id| {
        if !ctx.babel_async.contains(id) && !spawned.contains(id) {
            return false;
        }
        let mut at = *id;
        for _ in 0..MAX_WRAPPER_CHAIN_DEPTH {
            let Some(body) = all_ir.get(&at) else {
                return true;
            };
            if delegates(body) {
                return false;
            }
            match super::generator_wrapper::generator_wrapper_target(body) {
                Some(inner) if inner != at => at = inner,
                _ => return true,
            }
        }
        true
    });

    async_func_ids
}

// The functions `HermesBuiltin.spawnAsync` is given.
fn spawned_functions(all_ir: &BTreeMap<u32, Vec<Statement>>) -> std::collections::HashSet<u32> {
    use crate::ir::{Expression, Visitor};
    use rayon::prelude::*;
    struct Find(Vec<u32>);
    impl<'a> Visitor<'a> for Find {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Call { callee, arguments } = e {
                if super::awaited::spawns(callee) {
                    self.0.extend(arguments.iter().filter_map(|a| match a {
                        Expression::Function { id, .. } => Some(id.0),
                        _ => None,
                    }));
                }
            }
            self.walk_expression(e);
        }
    }
    all_ir
        .par_iter()
        .flat_map_iter(|(_, body)| {
            let mut f = Find(Vec::new());
            for s in body {
                f.visit_statement(s);
            }
            f.0
        })
        .collect()
}

// The body has a `yield*` of its own (nested functions are their own bodies)
// that no `await` can stand for. One into a generator the body defines
// (Babel's loop closure, `if (yield* _loop(i)) continue`) is fine: that
// generator turns async with it, and `await _loop(i)` says the same.
pub(super) fn delegates(body: &[Statement]) -> bool {
    use crate::ir::{AssignTarget, Binding, Expression, Value, Visitor};
    #[derive(Default)]
    struct Find {
        generators: Vec<Binding>,
        operands: Vec<Expression>,
    }
    impl<'a> Visitor<'a> for Find {
        fn visit_statement(&mut self, s: &'a Statement) {
            match s {
                Statement::Assign {
                    target: AssignTarget::Binding(b),
                    value:
                        Expression::Function {
                            is_generator: true, ..
                        },
                } => self.generators.push(b.clone()),
                Statement::Let {
                    name,
                    value:
                        Expression::Function {
                            is_generator: true, ..
                        },
                    ..
                } => self.generators.push(Binding::Variable(name.clone())),
                _ => {}
            }
            self.walk_statement(s);
        }
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Yield {
                value,
                delegate: true,
            } = e
            {
                self.operands.push(value.as_ref().clone());
            }
            self.walk_expression(e);
        }
    }
    let mut f = Find::default();
    for s in body {
        f.visit_statement(s);
    }
    f.operands.iter().any(|op| {
        !matches!(op, Expression::Call { callee, .. }
            if matches!(callee.as_ref(), Expression::Value(Value::Binding(b)) if f.generators.contains(b)))
    })
}

fn collect_async_generators_from_stmt(stmt: &Statement, results: &mut Vec<u32>) {
    match stmt {
        Statement::Assign { value, .. } | Statement::Let { value, .. } => {
            collect_async_generators_from_expr(value, results);
        }
        Statement::Expr(e) | Statement::Return(Some(e)) | Statement::Throw(e) => {
            collect_async_generators_from_expr(e, results);
        }
        Statement::If {
            condition,
            then_body,
            else_body,
        } => {
            collect_async_generators_from_expr(condition, results);
            for s in then_body {
                collect_async_generators_from_stmt(s, results);
            }
            for s in else_body {
                collect_async_generators_from_stmt(s, results);
            }
        }
        Statement::While { condition, body } | Statement::DoWhile { body, condition } => {
            collect_async_generators_from_expr(condition, results);
            for s in body {
                collect_async_generators_from_stmt(s, results);
            }
        }
        Statement::For {
            init,
            condition,
            update,
            body,
        } => {
            if let Some(s) = init {
                collect_async_generators_from_stmt(s, results);
            }
            if let Some(e) = condition {
                collect_async_generators_from_expr(e, results);
            }
            if let Some(s) = update {
                collect_async_generators_from_stmt(s, results);
            }
            for s in body {
                collect_async_generators_from_stmt(s, results);
            }
        }
        Statement::TryCatch {
            try_body,
            catch_body,
            finally_body,
            ..
        } => {
            for s in try_body {
                collect_async_generators_from_stmt(s, results);
            }
            for s in catch_body {
                collect_async_generators_from_stmt(s, results);
            }
            for s in finally_body {
                collect_async_generators_from_stmt(s, results);
            }
        }
        Statement::Block(inner) => {
            for s in inner {
                collect_async_generators_from_stmt(s, results);
            }
        }
        _ => {}
    }
}

fn collect_async_generators_from_expr(expr: &crate::ir::Expression, results: &mut Vec<u32>) {
    use crate::ir::Expression;

    match expr {
        // Pattern 1: asyncGeneratorStep.default(function*() { ... })
        // Pattern 2: _asyncToGenerator(function*() { ... })
        Expression::Call { callee, arguments } => {
            // Check for any call with a generator function as first argument
            // In Babel async, this is the _asyncToGenerator(function*() {...}) pattern
            // A native async generator's body yields, and stays a generator.
            let native = is_native_iterator_helper(callee, "_wrapAsyncGenerator");
            let helper = is_async_helper_callee(callee) && !native;
            // A method of another name (`Array.from(function* () {...}())`,
            // `sizes.of(function* () {...})`) takes the generator as one. A plain
            // name or a module's `default` may be a helper whose name is lost.
            let method = matches!(callee.as_ref(), Expression::Member {
                property: crate::ir::PropertyKey::Ident(p) | crate::ir::PropertyKey::String(p),
                ..
            } if p != "default");
            // No helper is given text or a number beside it: `run("name", function* () {…})`.
            let beside = arguments.iter().any(|a| {
                use crate::ir::Constant;
                matches!(a, Expression::Value(Value::Constant(c))
                    if !matches!(c, Constant::Undefined | Constant::Null))
            });
            // The helper is given the generator alone, past the call's `this`. TypeScript's
            // `__awaiter(this, void 0, void 0, function* () {…})` steps one itself, and an
            // `async` function in its place would crash.
            let own = match arguments.as_slice() {
                [Expression::Value(Value::Constant(crate::ir::Constant::Undefined)), rest @ ..] => {
                    rest
                }
                all => all,
            };
            if let Some(arg) = own.first() {
                if let Expression::Function {
                    id, is_generator, ..
                } = arg
                {
                    if helper || *is_generator && !method && !native && !beside {
                        results.push(id.0);
                    }
                }
            }
            // Recurse into callee and arguments
            collect_async_generators_from_expr(callee, results);
            for arg in arguments {
                collect_async_generators_from_expr(arg, results);
            }
        }
        Expression::Binary { left, right, .. } => {
            collect_async_generators_from_expr(left, results);
            collect_async_generators_from_expr(right, results);
        }
        Expression::Unary { operand, .. } => {
            collect_async_generators_from_expr(operand, results);
        }
        Expression::Conditional {
            condition,
            then_expr,
            else_expr,
        } => {
            collect_async_generators_from_expr(condition, results);
            collect_async_generators_from_expr(then_expr, results);
            collect_async_generators_from_expr(else_expr, results);
        }
        Expression::Member {
            object, property, ..
        } => {
            collect_async_generators_from_expr(object, results);
            if let Some(k) = property.computed() {
                collect_async_generators_from_expr(k, results);
            }
        }
        Expression::Assignment { target, value } => {
            crate::ir::for_each_target_expression(target, &mut |e| {
                collect_async_generators_from_expr(e, results)
            });
            collect_async_generators_from_expr(value, results);
        }
        Expression::Array { elements } => {
            for e in elements.iter().flatten() {
                collect_async_generators_from_expr(e, results);
            }
        }
        Expression::Object { properties } => {
            for p in properties {
                if let Some(k) = p.key.computed() {
                    collect_async_generators_from_expr(k, results);
                }
                collect_async_generators_from_expr(&p.value, results);
            }
        }
        Expression::Spread(inner) | Expression::Await(inner) => {
            collect_async_generators_from_expr(inner, results);
        }
        Expression::Yield { value, .. } => {
            collect_async_generators_from_expr(value, results);
        }
        Expression::New { callee, arguments } => {
            collect_async_generators_from_expr(callee, results);
            for arg in arguments {
                collect_async_generators_from_expr(arg, results);
            }
        }
        _ => {}
    }
}

// A helper of the engine's own (`04-AsyncIterator.js`), which hermesc writes an
// `async function*` with: `HermesAsyncIteratorsInternal._wrapAsyncGenerator(…)`.
fn is_native_iterator_helper(callee: &crate::ir::Expression, name: &str) -> bool {
    use crate::ir::{Expression, PropertyKey};
    let Expression::Member {
        object,
        property: PropertyKey::Ident(p) | PropertyKey::String(p),
        ..
    } = callee
    else {
        return false;
    };
    p == name
        && match object.as_ref() {
            Expression::Value(Value::Binding(Binding::Variable(v))) => {
                v.name == "HermesAsyncIteratorsInternal"
            }
            Expression::Member {
                property: PropertyKey::Ident(p) | PropertyKey::String(p),
                ..
            } => p == "HermesAsyncIteratorsInternal",
            _ => false,
        }
}

fn is_async_helper_callee(callee: &crate::ir::Expression) -> bool {
    use crate::ir::{Expression, PropertyKey, Value};
    match callee {
        Expression::Value(Value::Binding(crate::ir::Binding::Variable(n))) => {
            looks_like_async_helper(n)
        }
        Expression::Member {
            object,
            property: PropertyKey::Ident(p) | PropertyKey::String(p),
            ..
        } => {
            // `helper.default(...)` from a transpiled bundle, or a member whose own
            // name is the helper: HBC >=97 emits `HermesBuiltin.spawnAsync(...)` for
            // a native `async function`, so the property carries the name.
            if p == "default" {
                is_async_helper_callee(object)
            } else if p == "createGenerator" {
                // A machine that did not lift, handed to the runtime as is
                // (`keep_raw_machines`): a sync generator object, not async.
                false
            } else {
                looks_like_async_helper(p)
            }
        }
        _ => false,
    }
}

fn looks_like_async_helper(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.contains("async") || n.contains("generator") || n.contains("awaiter")
}

// `return asyncGeneratorStep(async () => { ... })()` → `return (async () => { ... })()`
// once the inner function is already async. The Babel helper is then redundant.
pub(super) fn strip_redundant_async_helpers(
    all_ir: &mut BTreeMap<u32, Vec<Statement>>,
    ctx: &crate::analysis::ClosureContext,
) {
    for body in all_ir.values_mut() {
        for stmt in body.iter_mut() {
            strip_redundant_async_helper_stmt(stmt, ctx);
        }
    }
}

fn strip_redundant_async_helper_stmt(stmt: &mut Statement, ctx: &crate::analysis::ClosureContext) {
    match stmt {
        Statement::Return(Some(e)) | Statement::Expr(e) | Statement::Throw(e) => {
            strip_redundant_async_helper_expr(e, ctx);
        }
        Statement::Let { value, .. } | Statement::Assign { value, .. } => {
            strip_redundant_async_helper_expr(value, ctx);
        }
        Statement::If {
            then_body,
            else_body,
            condition,
            ..
        } => {
            strip_redundant_async_helper_expr(condition, ctx);
            for s in then_body.iter_mut().chain(else_body.iter_mut()) {
                strip_redundant_async_helper_stmt(s, ctx);
            }
        }
        _ => {}
    }
}

fn strip_redundant_async_helper_expr(
    expr: &mut crate::ir::Expression,
    ctx: &crate::analysis::ClosureContext,
) {
    use crate::ir::{Expression, FunctionId, Value};

    if let Expression::Call { callee, arguments } = expr {
        let empty_or_undef = arguments.is_empty()
            || (arguments.len() == 1
                && matches!(
                    &arguments[0],
                    Expression::Value(Value::Constant(crate::ir::Constant::Undefined))
                ));
        if empty_or_undef {
            if let Expression::Call {
                callee: helper,
                arguments: inner_args,
            } = callee.as_ref()
            {
                if is_async_helper_callee(helper) {
                    if let Some(Expression::Function {
                        id, name, is_arrow, ..
                    }) = inner_args
                        .iter()
                        .find(|a| matches!(a, Expression::Function { .. }))
                    {
                        if ctx.is_async(id.0) {
                            *expr = Expression::Call {
                                callee: Box::new(Expression::Function {
                                    id: FunctionId(id.0),
                                    name: name.clone(),
                                    is_arrow: *is_arrow,
                                    is_async: true,
                                    is_generator: false,
                                    env: None,
                                }),
                                arguments: Vec::new(),
                            };
                            return;
                        }
                    }
                }
            }
        }
        strip_redundant_async_helper_expr(callee, ctx);
        for a in arguments.iter_mut() {
            strip_redundant_async_helper_expr(a, ctx);
        }
    }
}

// `asyncToGenerator(async () => {…})` → `async () => {…}`. The helper steps a
// generator; given the `async` function its generator prints as, it throws
// (`gen[key] is not a function`), and the function it returned is that `async`
// function. Told by what the bytecode hands over (`awaited::babel_async`), not
// by the callee's name. Returns the calls dropped.
pub(super) fn drop_babel_helpers(
    all_ir: &mut BTreeMap<u32, Vec<Statement>>,
    ctx: &crate::analysis::ClosureContext,
) -> usize {
    use crate::ir::{Constant, Expression};
    use rayon::prelude::*;
    struct Drop<'c>(&'c crate::analysis::ClosureContext, usize);
    impl Drop<'_> {
        // The function `e` hands to the helper, where `e` is such a call.
        fn given<'e>(&self, e: &'e mut Expression) -> Option<&'e mut Expression> {
            let ctx = self.0;
            let Expression::Call { arguments, .. } = e else {
                return None;
            };
            let f = match arguments.as_mut_slice() {
                [f] | [Expression::Value(Value::Constant(Constant::Undefined)), f] => f,
                _ => return None,
            };
            let Expression::Function { id, .. } = f else {
                return None;
            };
            let drop = ctx.babel_async.contains(&id.0)
                && ctx.is_async(id.0)
                && !ctx.async_generators.contains(&id.0);
            drop.then_some(f)
        }
    }
    impl crate::ir::MutVisitor for Drop<'_> {
        // Before what is inside: a call around the helper's is then given the
        // function itself, and is no helper.
        fn visit_expression(&mut self, e: &mut Expression) {
            let Some(f) = self.given(e) else {
                self.walk_expression(e);
                return;
            };
            let mut f = std::mem::replace(f, Expression::Value(Value::This));
            if let Expression::Function {
                is_async,
                is_generator,
                ..
            } = &mut f
            {
                (*is_async, *is_generator) = (true, false);
            }
            *e = f;
            self.1 += 1;
        }
    }
    if ctx.babel_async.is_empty() {
        return 0;
    }
    all_ir
        .par_iter_mut()
        .map(|(_, body)| {
            let mut d = Drop(ctx, 0);
            d.visit_statement_list(body);
            d.1
        })
        .sum()
}

// Unwrap Babel async-to-generator wrapper functions.
//
// Pattern (after variable inlining):
// ```js
// function _foo(arg0) {
//   return asyncGeneratorStep.default(function*() {...})(...arguments);
// }
// ```
// or (before inlining):
// ```js
// function _foo(arg0) {
//   const defaultResult = asyncGeneratorStep.default(function*() {...});
//   return defaultResult(...arguments);
// }
// ```
//
// These wrappers are replaced with the body of the inner generator function,
// and the wrapper is marked as async. Each wrapper's own body and parameter
// names go into `originals`: an HBC >= 97 machine that later fails to lift
// puts them back (`collapse_generator_wrappers`), since an `async function`
// is only right once the machine reads as awaits.
pub(super) type Unwrapped = BTreeMap<u32, Original>;

// A wrapper's own body and parameter names, from before W15 put the innermost
// body in its place, and the scopes W15 re-owned to it doing so: the body's
// function and the block scopes it built (`rehome_block_scopes`), each with
// the function it belonged to. Restoring the body hands them back.
pub(super) struct Original {
    pub body: Vec<Statement>,
    pub params: Option<Vec<Option<String>>>,
    pub from: u32,
    pub rehomed: Vec<u32>,
}

pub(super) fn unwrap_async_wrappers(
    all_ir: &mut BTreeMap<u32, Vec<Statement>>,
    closure_ctx: &mut ClosureContext,
    param_names: &mut BTreeMap<u32, Vec<Option<String>>>,
    file: &BytecodeFile,
    originals: &mut Unwrapped,
) -> usize {
    // Step 1: Detect wrappers, collect (wrapper_id, inner_generator_id)
    let spawned = spawned_functions(all_ir);
    let mut wrappers: Vec<(u32, u32)> = Vec::new();

    let mut async_keys: Vec<_> = all_ir.keys().copied().collect();
    async_keys.sort();
    for func_id in async_keys {
        let stmts = &all_ir[&func_id];
        if let Some(inner_id) = detect_async_wrapper_pattern(stmts) {
            if closure_ctx.babel_async.contains(&inner_id) || spawned.contains(&inner_id) {
                wrappers.push((func_id, inner_id));
            }
        }
    }

    let count = wrappers.len();

    for (wrapper_id, inner_id) in wrappers {
        // Step 2: Follow the chain, if inner's body is just Return(Function{C}), use C
        let body_id = find_innermost_body(all_ir, inner_id);

        // Step 3: Copy body's IR to the wrapper function
        if let Some(body_stmts) = all_ir.get(&body_id).cloned() {
            // The body names its own function's slots, and the block scopes
            // it builds, by their stamps. Moved into the wrapper they are the
            // wrapper's now (IDENTITY_PLAN.md A3 step 4a): the function's scope
            // and its blocks are held by the wrapper (`block_function`), so
            // the slots are its own and in reach of every closure the body
            // creates. Not parked, unlike a collapsed machine's scope
            // (`adopt_collapsed_machines`): the body declares its own variables
            // as it did in its own function, where parked slots would be bound
            // up front under every name they ever had (`bind_parked_slots`).
            let mut rehomed = Vec::new();
            if body_id != wrapper_id {
                rehomed = closure_ctx.rehome_block_scopes(body_id, wrapper_id);
                closure_ctx.block_function.insert(body_id, wrapper_id);
            }
            if let Some(own) = all_ir.insert(wrapper_id, body_stmts) {
                originals.insert(
                    wrapper_id,
                    Original {
                        body: own,
                        params: param_names.get(&wrapper_id).cloned(),
                        from: body_id,
                        rehomed,
                    },
                );
            }
            crate::analysis::closure::stamps::replaced_by(wrapper_id, body_id);
        }

        // Step 4: Mark wrapper as async
        closure_ctx.mark_async(wrapper_id);

        // Step 5: Ensure wrapper has enough params to cover the body's usage.
        // The inner function may have more params than the outer wrapper
        // (e.g., generator context params). Override wrapper's param count
        // so the rendered signature includes all referenced params.
        let body_param_count = file
            .function_headers
            .get(body_id as usize)
            .map(|h| h.param_count())
            .unwrap_or(0) as usize;
        let wrapper_param_count = file
            .function_headers
            .get(wrapper_id as usize)
            .map(|h| h.param_count())
            .unwrap_or(0) as usize;

        if body_param_count > wrapper_param_count {
            // Copy inner function's IPA names if available, otherwise generate defaults
            let names: Vec<Option<String>> = (0..body_param_count)
                .map(|i| {
                    param_names
                        .get(&body_id)
                        .and_then(|n| n.get(i).cloned())
                        .flatten()
                })
                .collect();
            param_names.insert(wrapper_id, names);
        }
    }

    count
}

// hermesc writes `async function* f(a) {…}` as
//
//     function f() {
//       const g = HermesAsyncIteratorsInternal._wrapAsyncGenerator(function* (a) {…});
//       return g.apply(this, arguments);
//     }
//
// with `yield _awaitAsyncGenerator(x)` for `await x`, and `yield*
// _asyncGeneratorDelegate(x)` for `yield* x` (`lib/AST/AsyncGenerator.cpp`). The body
// takes the wrapper's place, as an async function's does (W15). One whose machine did
// not lift (`raw`) stays as it is.
pub(super) fn fold_async_generators(
    all_ir: &mut BTreeMap<u32, Vec<Statement>>,
    ctx: &mut ClosureContext,
    param_names: &mut BTreeMap<u32, Vec<Option<String>>>,
    raw: &std::collections::HashSet<u32>,
) {
    let wrappers: Vec<(u32, u32)> = all_ir
        .iter()
        .filter_map(|(&f, body)| Some((f, async_generator_body(body)?)))
        .filter(|(_, g)| ctx.is_generator(*g) && !raw.contains(g) && all_ir.contains_key(g))
        .collect();
    for (wrapper, body) in wrappers {
        let mut stmts = all_ir[&body].clone();
        NativeSteps.visit_statement_list(&mut stmts);
        ctx.rehome_block_scopes(body, wrapper);
        ctx.block_function.insert(body, wrapper);
        crate::analysis::closure::stamps::replaced_by(wrapper, body);
        all_ir.insert(wrapper, stmts);
        if let Some(names) = param_names.get(&body).cloned() {
            param_names.insert(wrapper, names);
        }
        ctx.mark_async(wrapper);
        ctx.async_generators.insert(wrapper);
    }
}

fn async_generator_body(stmts: &[Statement]) -> Option<u32> {
    use crate::ir::{AssignTarget, Expression, PropertyKey};
    let wrapped = |e: &Expression| match e {
        Expression::Call { callee, arguments }
            if is_native_iterator_helper(callee, "_wrapAsyncGenerator") =>
        {
            match arguments.as_slice() {
                [Expression::Function { id, .. }] => Some(id.0),
                _ => None,
            }
        }
        _ => None,
    };
    let mut held: Option<(Binding, u32)> = None;
    let mut rest = stmts.iter().filter(|s| !matches!(s, Statement::Comment(_)));
    let mut last = rest.next()?;
    let first = match last {
        Statement::Let { name, value, .. } => Some((Binding::Variable(name.clone()), value)),
        Statement::Assign {
            target: AssignTarget::Binding(b),
            value,
        } => Some((b.clone(), value)),
        _ => None,
    };
    if let Some((name, value)) = first {
        held = Some((name, wrapped(value)?));
        last = rest.next()?;
    }
    let Statement::Return(Some(Expression::Call { callee, arguments })) = last else {
        return None;
    };
    let Expression::Member {
        object,
        property: PropertyKey::Ident(p),
        ..
    } = callee.as_ref()
    else {
        return None;
    };
    let forwards = matches!(
        arguments.as_slice(),
        [
            Expression::Value(Value::This),
            Expression::Value(Value::Arguments)
        ]
    );
    if p != "apply" || !forwards || rest.next().is_some() {
        return None;
    }
    match (object.as_ref(), held) {
        (Expression::Value(Value::Binding(b)), Some((name, id))) if *b == name => Some(id),
        (e, None) => wrapped(e),
        _ => None,
    }
}

// `HermesBuiltin.awaitAsyncGenerator`.
fn is_builtin_await(callee: &crate::ir::Expression) -> bool {
    use crate::ir::{Expression, PropertyKey};
    let Expression::Member {
        object,
        property: PropertyKey::Ident(p),
        ..
    } = callee
    else {
        return false;
    };
    p == "awaitAsyncGenerator"
        && match object.as_ref() {
            Expression::Value(Value::Binding(Binding::Variable(v))) => v.name == "HermesBuiltin",
            Expression::Member {
                object,
                property: PropertyKey::Ident(h),
                ..
            } => {
                h == "HermesBuiltin" && matches!(object.as_ref(), Expression::Value(Value::Global))
            }
            _ => false,
        }
}

// The suspends of an async generator, as its source writes them.
struct NativeSteps;

impl crate::ir::MutVisitor for NativeSteps {
    fn visit_expression(&mut self, e: &mut crate::ir::Expression) {
        use crate::ir::Expression;
        self.walk_expression(e);
        let Expression::Yield { value, delegate } = e else {
            return;
        };
        let Expression::Call { callee, arguments } = value.as_mut() else {
            return;
        };
        let helper = if *delegate {
            "_asyncGeneratorDelegate"
        } else {
            "_awaitAsyncGenerator"
        };
        // A `for await` inside one waits through the engine's own.
        let known =
            is_native_iterator_helper(callee, helper) || !*delegate && is_builtin_await(callee);
        if arguments.len() != 1 || !known {
            return;
        }
        let of = arguments.remove(0);
        if *delegate {
            **value = of;
        } else {
            *e = Expression::Await(Box::new(of));
        }
    }
}

// Follow the chain of single-return-function bodies to find the innermost real body.
// B's body might be just `Return(Function{C})`, and C has the actual code.
fn find_innermost_body(all_ir: &BTreeMap<u32, Vec<Statement>>, start_id: u32) -> u32 {
    let mut current = start_id;
    for _ in 0..MAX_WRAPPER_CHAIN_DEPTH {
        if let Some(stmts) = all_ir.get(&current) {
            if let Some(inner) = extract_single_return_function_id(stmts) {
                current = inner;
                continue;
            }
        }
        break;
    }
    current
}

// Detect the async wrapper pattern in a function body.
// Returns the inner generator function ID if the pattern matches.
fn detect_async_wrapper_pattern(stmts: &[Statement]) -> Option<u32> {
    use crate::ir::AssignTarget;

    // Case 1: Single statement (after variable inlining)
    // return CALL(..., Function{B})(..arguments)
    if stmts.len() == 1 {
        if let Statement::Return(Some(outer_call)) = &stmts[0] {
            if let Some(id) = extract_wrapper_from_nested_call(outer_call) {
                return Some(id);
            }
            if let Some(id) = extract_spawn_async_body(outer_call) {
                return Some(id);
            }
        }
    }

    // Case 2: Two+ statements (before inlining)
    // let/assign X = CALL(..., Function{B, is_generator: true})
    // return X(...arguments) or return X.apply(this, arguments)
    if stmts.len() >= 2 && stmts.len() <= 4 {
        let (var_name, inner_id) = match &stmts[0] {
            Statement::Let { name, value, .. } => {
                extract_generator_from_call(value).map(|id| (name.clone(), id))?
            }
            Statement::Assign {
                target: AssignTarget::Binding(crate::ir::Binding::Variable(name)),
                value,
            } => extract_generator_from_call(value).map(|id| (name.clone(), id))?,
            _ => return None,
        };

        // Check remaining statements for the return with arguments forwarding
        for stmt in &stmts[1..] {
            if let Statement::Return(Some(expr)) = stmt {
                if is_arguments_forward_call(expr, &var_name) {
                    return Some(inner_id);
                }
            }
        }
    }

    // Case 3: Hermes `_asyncToGenerator(fn).apply(this, arguments)` with a
    // typeof-apply / applyArguments fallback, plus env-slot stores of the
    // helper result. `_resolveGiftCode` is this shape (6+ statements).
    detect_apply_forwarded_async_helper(stmts)
}

// `return HermesBuiltin.spawnAsync(function body, this, arguments)`, the shape a
// native `async function` compiles to from HBC 97 on. The older shapes all pass
// `arguments` spread or through `.apply`, so none of them match this one: here
// `this` and `arguments` are plain positional arguments of the builtin. Without
// this case the wrapper stayed in the output and the reconstructed body was
// rendered nested inside it instead of becoming the function itself.
fn extract_spawn_async_body(expr: &crate::ir::Expression) -> Option<u32> {
    use crate::ir::{Expression, Value};

    let Expression::Call { callee, arguments } = expr else {
        return None;
    };
    if !is_async_helper_callee(callee) {
        return None;
    }
    // The builtin takes the body first, then the receiver and the argument list.
    let forwards_arguments = arguments
        .iter()
        .any(|a| matches!(a, Expression::Value(Value::Arguments)));
    if !forwards_arguments {
        return None;
    }
    arguments.iter().find_map(|a| match a {
        Expression::Function { id, .. } => Some(id.0),
        _ => None,
    })
}

fn detect_apply_forwarded_async_helper(stmts: &[Statement]) -> Option<u32> {
    let mut helper_var: Option<String> = None;
    let mut inner_id: Option<u32> = None;
    for stmt in stmts {
        if let Some((name, id)) = async_helper_assignment(stmt) {
            if helper_var.is_some() {
                return None;
            }
            helper_var = Some(name);
            inner_id = Some(id);
        }
    }
    let var = helper_var?;
    let id = inner_id?;
    if stmts
        .iter()
        .all(|s| async_helper_assignment(s).is_some() || is_apply_forward_boilerplate(s, &var))
    {
        Some(id)
    } else {
        None
    }
}

fn async_helper_assignment(stmt: &Statement) -> Option<(String, u32)> {
    use crate::ir::AssignTarget;
    match stmt {
        Statement::Let { name, value, .. } => {
            extract_function_from_async_helper_call(value).map(|id| (name.name.clone(), id))
        }
        Statement::Assign {
            target: AssignTarget::Binding(crate::ir::Binding::Variable(name)),
            value,
        } => extract_function_from_async_helper_call(value).map(|id| (name.name.clone(), id)),
        _ => None,
    }
}

fn extract_function_from_async_helper_call(expr: &crate::ir::Expression) -> Option<u32> {
    use crate::ir::Expression;
    let Expression::Call { callee, arguments } = expr else {
        return extract_generator_from_call(expr);
    };
    if !is_async_helper_callee(callee) {
        return extract_generator_from_call(expr);
    }
    for arg in arguments {
        if let Expression::Function { id, .. } = arg {
            return Some(id.0);
        }
    }
    None
}

fn is_apply_forward_boilerplate(stmt: &Statement, helper_var: &str) -> bool {
    use crate::ir::{AssignTarget, Expression, Value};
    match stmt {
        Statement::Comment(_) => true,
        Statement::Let { name, value, .. } => is_apply_forward_value(name, value, helper_var),
        Statement::Assign {
            target: AssignTarget::Binding(crate::ir::Binding::Variable(name)),
            value,
        } => is_apply_forward_value(name, value, helper_var),
        Statement::If {
            condition,
            then_body,
            else_body,
        } => {
            is_typeof_apply_check(condition)
                && then_body
                    .iter()
                    .all(|s| is_apply_forward_boilerplate(s, helper_var))
                && else_body
                    .iter()
                    .all(|s| is_apply_forward_boilerplate(s, helper_var))
        }
        Statement::Return(Some(e)) => {
            is_arguments_forward_call(e, helper_var)
                || matches!(e, Expression::Value(Value::Binding(crate::ir::Binding::Variable(n))) if n == helper_var || n == "applyArgumentsResult" || n == "apply")
                || is_apply_or_apply_arguments_call(e, helper_var)
        }
        Statement::Expr(e) => is_apply_or_apply_arguments_call(e, helper_var),
        _ => false,
    }
}

fn is_apply_forward_value(name: &str, value: &crate::ir::Expression, helper_var: &str) -> bool {
    use crate::ir::{Expression, PropertyKey, Value};
    if matches!(value, Expression::Value(Value::This)) {
        return true;
    }
    if is_env_slot_name(name)
        && matches!(value, Expression::Value(Value::Binding(crate::ir::Binding::Variable(v))) if v == helper_var)
    {
        return true;
    }
    if is_env_slot_name(name)
        && matches!(
            value,
            Expression::Value(Value::Constant(
                crate::ir::Constant::Integer(0) | crate::ir::Constant::Undefined
            ))
        )
    {
        return true;
    }
    if matches!(
        value,
        Expression::Member {
            object,
            property: PropertyKey::Ident(p) | PropertyKey::String(p),
            ..
        } if p == "apply"
            && matches!(object.as_ref(), Expression::Value(Value::Binding(crate::ir::Binding::Variable(v))) if v == helper_var)
    ) {
        return true;
    }
    is_apply_or_apply_arguments_call(value, helper_var)
}

fn is_env_slot_name(name: &str) -> bool {
    crate::ir::placeholder::has_prefix(name) || crate::ir::placeholder::is_counter_slot(name)
}

fn is_typeof_apply_check(expr: &crate::ir::Expression) -> bool {
    use crate::ir::{BinaryOp, Constant, Expression, UnaryOp, Value};
    let Expression::Binary {
        op: BinaryOp::Eq | BinaryOp::StrictEq | BinaryOp::Neq | BinaryOp::StrictNeq,
        left,
        right,
    } = expr
    else {
        return false;
    };
    let is_unknown = |e: &Expression| {
        matches!(
            e,
            Expression::Value(Value::Constant(Constant::String(s)))
                if s == "unknown" || s == "undefined" || s == "function"
        )
    };
    let is_typeof = |e: &Expression| {
        matches!(
            e,
            Expression::Unary {
                op: UnaryOp::TypeOf,
                ..
            }
        )
    };
    (is_typeof(left) && is_unknown(right)) || (is_typeof(right) && is_unknown(left))
}

fn is_apply_or_apply_arguments_call(expr: &crate::ir::Expression, helper_var: &str) -> bool {
    use crate::ir::{Expression, PropertyKey, Value};
    let Expression::Call { callee, arguments } = expr else {
        return false;
    };
    if is_arguments_forward_call(expr, helper_var) {
        return true;
    }
    match callee.as_ref() {
        Expression::Value(Value::Binding(crate::ir::Binding::Variable(n)))
            if n == "apply" || n == helper_var =>
        {
            arguments.iter().any(|a| match a {
                Expression::Value(Value::Arguments) => true,
                Expression::Spread(inner) => {
                    matches!(&**inner, Expression::Value(Value::Arguments))
                }
                _ => false,
            })
        }
        Expression::Member {
            property: PropertyKey::Ident(p) | PropertyKey::String(p),
            ..
        } if p == "applyArguments" || p == "apply" => true,
        _ => false,
    }
}

// Extract generator function ID from a nested call pattern (after inlining):
// `CALL(..., Function{B})(..arguments)` → B's ID
fn extract_wrapper_from_nested_call(expr: &crate::ir::Expression) -> Option<u32> {
    use crate::ir::{Expression, Value};

    if let Expression::Call { callee, arguments } = expr {
        // Outer call must forward arguments via spread
        let has_arg_spread = arguments.iter().any(|a| {
            matches!(
                a,
                Expression::Spread(inner) if matches!(&**inner, Expression::Value(Value::Arguments))
            )
        });
        if !has_arg_spread {
            return None;
        }

        // The callee should be a Call with a generator Function argument
        if let Expression::Call {
            arguments: inner_args,
            ..
        } = &**callee
        {
            for arg in inner_args {
                if let Expression::Function {
                    id,
                    is_generator: true,
                    ..
                } = arg
                {
                    return Some(id.0);
                }
            }
        }
    }
    None
}

// Extract a generator function ID from a Call expression that has a Function{is_generator: true} argument.
fn extract_generator_from_call(expr: &crate::ir::Expression) -> Option<u32> {
    use crate::ir::Expression;

    if let Expression::Call { arguments, .. } = expr {
        for arg in arguments {
            if let Expression::Function {
                id,
                is_generator: true,
                ..
            } = arg
            {
                return Some(id.0);
            }
        }
    }
    None
}

// Check if an expression calls a variable with `...arguments` forwarding.
// Matches `VAR(...arguments)` or `VAR.apply(this, arguments)`.
fn is_arguments_forward_call(expr: &crate::ir::Expression, var_name: &str) -> bool {
    use crate::ir::{Expression, PropertyKey, Value};

    if let Expression::Call { callee, arguments } = expr {
        match &**callee {
            // Pattern 1: VAR(...arguments)
            Expression::Value(Value::Binding(crate::ir::Binding::Variable(name)))
                if name == var_name =>
            {
                return arguments.iter().any(|a| {
                    matches!(
                        a,
                        Expression::Spread(inner)
                            if matches!(&**inner, Expression::Value(Value::Arguments))
                    )
                });
            }
            // Pattern 2: VAR.apply(this, arguments)
            Expression::Member {
                object,
                property: PropertyKey::Ident(prop),
                ..
            } if prop == "apply" => {
                if let Expression::Value(Value::Binding(crate::ir::Binding::Variable(name))) =
                    &**object
                {
                    if name == var_name {
                        return arguments
                            .iter()
                            .any(|a| matches!(a, Expression::Value(Value::Arguments)));
                    }
                }
            }
            _ => {}
        }
    }
    false
}

// If a function body is just `Return(Function { id: C })`, extract C's ID.
// Handles both direct returns and assign-then-return patterns.
fn extract_single_return_function_id(stmts: &[Statement]) -> Option<u32> {
    use crate::ir::{AssignTarget, Expression, Value};

    // Filter out comments
    let meaningful: Vec<_> = stmts
        .iter()
        .filter(|s| !matches!(s, Statement::Comment(_)))
        .collect();

    // Single return of a function expression
    if meaningful.len() == 1 {
        if let Statement::Return(Some(Expression::Function { id, .. })) = meaningful[0] {
            return Some(id.0);
        }
    }

    // Assign to register, then return that register
    if meaningful.len() == 2 {
        if let Statement::Assign {
            target: AssignTarget::Binding(crate::ir::Binding::Register(r)),
            value: Expression::Function { id, .. },
        } = meaningful[0]
        {
            if let Statement::Return(Some(Expression::Value(Value::Binding(
                crate::ir::Binding::Register(r2),
            )))) = meaningful[1]
            {
                if *r == *r2 {
                    return Some(id.0);
                }
            }
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{
        AssignTarget, BinaryOp, Constant, Expression, FunctionId, PropertyKey, Statement, UnaryOp,
        Value, VarKind,
    };

    fn async_helper_call(inner: u32) -> Expression {
        Expression::Call {
            callee: Box::new(Expression::Value(Value::Binding(
                crate::ir::Binding::Variable("asyncGeneratorStep".into()),
            ))),
            arguments: vec![Expression::Function {
                id: FunctionId(inner),
                name: None,
                is_arrow: true,
                is_async: true,
                is_generator: false,
                env: None,
            }],
        }
    }

    #[test]
    fn detects_hermes_apply_forward_wrapper() {
        let apply_member = Expression::Member {
            object: Box::new(Expression::Value(Value::Binding(
                crate::ir::Binding::Variable("tmp".into()),
            ))),
            property: PropertyKey::Ident("apply".into()),
            optional: false,
        };
        let typeof_apply = Expression::Unary {
            op: UnaryOp::TypeOf,
            operand: Box::new(Expression::Value(Value::Binding(
                crate::ir::Binding::Variable("apply".into()),
            ))),
        };
        let stmts = vec![
            Statement::Assign {
                target: AssignTarget::Binding(crate::ir::Binding::Variable("self".into())),
                value: Expression::Value(Value::This),
            },
            Statement::Let {
                name: "tmp".into(),
                value: async_helper_call(42),
                kind: VarKind::Const,
            },
            Statement::Assign {
                target: AssignTarget::Binding(crate::ir::Binding::Variable("closure_18".into())),
                value: Expression::Value(Value::Binding(crate::ir::Binding::Variable(
                    "tmp".into(),
                ))),
            },
            Statement::Let {
                name: "apply".into(),
                value: apply_member,
                kind: VarKind::Const,
            },
            Statement::If {
                condition: Expression::Binary {
                    op: BinaryOp::StrictEq,
                    left: Box::new(typeof_apply),
                    right: Box::new(Expression::Value(Value::Constant(Constant::String(
                        "unknown".into(),
                    )))),
                },
                then_body: vec![Statement::Let {
                    name: "applyArgumentsResult".into(),
                    value: Expression::Call {
                        callee: Box::new(Expression::Member {
                            object: Box::new(Expression::Value(Value::Binding(
                                crate::ir::Binding::Variable("HermesBuiltin".into()),
                            ))),
                            property: PropertyKey::Ident("applyArguments".into()),
                            optional: false,
                        }),
                        arguments: vec![Expression::Value(Value::Binding(
                            crate::ir::Binding::Variable("self".into()),
                        ))],
                    },
                    kind: VarKind::Let,
                }],
                else_body: vec![Statement::Assign {
                    target: AssignTarget::Binding(crate::ir::Binding::Variable(
                        "applyArgumentsResult".into(),
                    )),
                    value: Expression::Call {
                        callee: Box::new(Expression::Value(Value::Binding(
                            crate::ir::Binding::Variable("apply".into()),
                        ))),
                        arguments: vec![
                            Expression::Value(Value::Binding(crate::ir::Binding::Variable(
                                "self".into(),
                            ))),
                            Expression::Value(Value::Arguments),
                        ],
                    },
                }],
            },
            Statement::Return(Some(Expression::Value(Value::Binding(
                crate::ir::Binding::Variable("applyArgumentsResult".into()),
            )))),
        ];
        assert_eq!(detect_async_wrapper_pattern(&stmts), Some(42));
    }
}
