use super::esm_boilerplate::Load;
use super::{indent_multiline, template_lines, Codegen, FunctionText};

// Deepest expression nesting the renderer follows before eliding the rest.
// Each level costs a few frames of `generate_expr`; the 64 MB worker stack
// holds this comfortably, the 8 MB main thread does not hold much more.
const MAX_EXPR_DEPTH: usize = 4096;

impl Codegen {
    // Generate code for an expression. Handles all types recursively so that
    // inline function bodies and import comments are applied at any nesting depth.
    //
    // Bounded: this is the real output path (the `Display` impl is the debug one),
    // and both recurse once per level of nesting. See `crate::ir::depth`.
    pub fn generate_expr(&self, expr: &crate::ir::Expression) -> String {
        let depth = self.expr_depth.get();
        if depth >= MAX_EXPR_DEPTH {
            return "/* expression nested too deep to render */ undefined".to_string();
        }
        self.expr_depth.set(depth + 1);
        let out = self.generate_expr_at_depth(expr);
        self.expr_depth.set(depth);
        out
    }

    // A function as it prints: rendered already, or with a hole for its body.
    pub(super) fn function_text(
        &self,
        expr: &crate::ir::Expression,
    ) -> Option<std::borrow::Cow<'_, FunctionText>> {
        use std::borrow::Cow;
        let crate::ir::Expression::Function {
            id,
            name,
            is_arrow,
            is_async,
            is_generator,
            ..
        } = expr
        else {
            return None;
        };
        if let Some(rendered) = self.inline_bodies.get(&id.0) {
            return Some(Cow::Borrowed(rendered));
        }
        let hole = super::body_hole(id.0);
        Some(Cow::Owned(if *is_arrow && name.is_none() {
            FunctionText::arrow(*is_async, "", Ok(&hole))
        } else {
            // Async generators (Babel pattern) render as async, not function*
            let star = *is_generator && !*is_async && !*is_arrow;
            FunctionText::function((*is_async, star), name.as_deref(), "", &hole)
        }))
    }

    // A function whose name binds nothing inside its body where it stands: the
    // caller prints a declaration (`export default function f`).
    pub(super) fn generate_function_with_name(&self, expr: &crate::ir::Expression) -> String {
        match self.function_text(expr) {
            Some(text) => text.at(&self.current_indent()),
            None => self.generate_expr(expr),
        }
    }

    // `x = <x as a number> + 1` is `x++`: (`x`, `++`). Only that spelling converts a
    // string and leaves a BigInt one.
    pub(super) fn update_of(
        &self,
        target: &crate::ir::AssignTarget,
        value: &crate::ir::Expression,
    ) -> Option<(String, &'static str)> {
        use crate::ir::{BinaryOp, Constant, Expression, UnaryOp, Value};
        let Expression::Binary { op, left, right } = value else {
            return None;
        };
        let sign = match op {
            BinaryOp::Add => "++",
            BinaryOp::Sub => "--",
            _ => return None,
        };
        let one = matches!(
            right.as_ref(),
            Expression::Value(Value::Constant(Constant::Integer(1)))
        );
        let Expression::Unary {
            op: UnaryOp::Numeric,
            operand,
        } = left.as_ref()
        else {
            return None;
        };
        let place = matches!(
            operand.as_ref(),
            Expression::Value(Value::Binding(_))
                | Expression::Member {
                    optional: false,
                    ..
                }
        );
        if !one || !place || operand.has_side_effects() {
            return None;
        }
        let name = self.generate_assign_target(target);
        (name == self.generate_expr(operand)).then_some((name, sign))
    }

    fn generate_expr_at_depth(&self, expr: &crate::ir::Expression) -> String {
        use crate::ir::{Constant, Expression, Value};

        let Some(_guard) = crate::ir::depth::DepthGuard::enter() else {
            return crate::ir::depth::TOO_DEEP_EXPR.to_string();
        };

        match expr {
            // A recovered name can be a reserved word (`return`, `function`);
            // the sanitiser gives it a leading underscore everywhere it is
            // printed, declarations included, so the references stay consistent.
            Expression::Value(Value::Binding(crate::ir::Binding::Variable(name))) => {
                crate::util::sanitize_identifier(name)
            }
            Expression::Value(v) => format!("{v}"),
            Expression::Binary { op, left, right } => {
                // `-` converts what it takes from by itself: `i--` is `i - 1`.
                let left = match left.as_ref() {
                    Expression::Unary {
                        op: crate::ir::UnaryOp::Numeric,
                        operand,
                    } if matches!(op, crate::ir::BinaryOp::Sub) => operand,
                    _ => left,
                };
                let prec = op.precedence();
                // Exponentiation (**) is right-associative: left needs higher threshold
                // All other operators are left-associative: right needs higher threshold
                let (l_prec, r_prec) = if matches!(op, crate::ir::BinaryOp::Exp) {
                    (prec + 1, prec) // right-assoc: parens on left if same prec
                } else {
                    (prec, prec + 1) // left-assoc: parens on right if same prec
                };
                // `a && b ?? c` does not parse, nor `a ?? b || c`: the grammar wants
                // the parentheses, whatever binds tighter.
                let (l_prec, r_prec) = match op {
                    crate::ir::BinaryOp::NullishCoalesce => {
                        let side = |e: &Expression, p| if is_and_or(e) { u8::MAX } else { p };
                        (side(left, l_prec), side(right, r_prec))
                    }
                    // `(a === b) === c` parses without them, but reads as a chain.
                    _ if is_equality(op) => (prec + 1, prec + 1),
                    _ => (l_prec, r_prec),
                };
                // `#f in obj` is the one place a private name stands alone.
                let private = matches!(op, crate::ir::BinaryOp::In)
                    .then(|| crate::ir::expr::display::private_field_name(left))
                    .flatten();
                let l = match private {
                    Some(name) => name.to_string(),
                    // `-a ** b` does not parse: the left of `**` cannot be a
                    // unary expression, whatever the precedence says.
                    None if matches!(op, crate::ir::BinaryOp::Exp)
                        && matches!(left.as_ref(), Expression::Unary { .. }) =>
                    {
                        format!("({})", self.generate_expr(left))
                    }
                    None => self.generate_expr_with_parens(left, l_prec),
                };
                let r = self.generate_expr_with_parens(right, r_prec);
                format!("{l} {op} {r}")
            }
            Expression::Unary { op, operand } => {
                // Optimize !comparison → negated comparison (e.g., !(x < y) → x >= y)
                if matches!(op, crate::ir::UnaryOp::Not) {
                    if let Expression::Binary {
                        op: bin_op,
                        left,
                        right,
                    } = operand.as_ref()
                    {
                        let negated = match bin_op {
                            crate::ir::BinaryOp::Eq => Some(crate::ir::BinaryOp::Neq),
                            crate::ir::BinaryOp::Neq => Some(crate::ir::BinaryOp::Eq),
                            crate::ir::BinaryOp::StrictEq => Some(crate::ir::BinaryOp::StrictNeq),
                            crate::ir::BinaryOp::StrictNeq => Some(crate::ir::BinaryOp::StrictEq),
                            // Not `<` and its kin: `!(a > b)` is true for NaN.
                            _ => None,
                        };
                        if let Some(neg_op) = negated {
                            let prec = neg_op.precedence();
                            let l = self.generate_expr_with_parens(left, prec + 1);
                            let r = self.generate_expr_with_parens(right, prec + 1);
                            return format!("{l} {neg_op} {r}");
                        }
                        // Non-comparison binary: add parens to avoid precedence issues
                        return format!("{op}({})", self.generate_expr(operand));
                    }
                }
                // `!!x`, not `!(!x)`.
                if let (
                    crate::ir::UnaryOp::Not,
                    Expression::Unary {
                        op: crate::ir::UnaryOp::Not,
                        ..
                    },
                ) = (op, operand.as_ref())
                {
                    let inner = self.generate_expr(operand);
                    if inner.starts_with('!') {
                        return format!("!{inner}");
                    }
                }
                // `void 0` is the compiler's spelling of `undefined`.
                if matches!(op, crate::ir::UnaryOp::Void) {
                    if matches!(
                        operand.as_ref(),
                        Expression::Value(Value::Constant(Constant::Integer(0)))
                            | Expression::Value(Value::Constant(Constant::Undefined))
                    ) {
                        return "undefined".to_string();
                    }
                }
                if let Some(name) = crate::ir::expr::display::global_under_typeof(*op, operand)
                    .filter(|n| self.is_plain_global(n))
                {
                    return format!("{op}{name}");
                }
                // For unary applied to non-binary expressions, check if parens needed
                match operand.as_ref() {
                    // A binary operand binds looser than the unary: `-(a ** b)`
                    // printed as `-a ** b`, which does not parse, and `-(a + b)`
                    // would read as `-a + b`.
                    Expression::Conditional { .. }
                    | Expression::Assignment { .. }
                    | Expression::Yield { .. }
                    | Expression::Binary { .. } => {
                        format!("{op}({})", self.generate_expr(operand))
                    }
                    // `+(+x)` and `-(-x)` must not print as `++x` / `--x`,
                    // and `++` on a unary result needs the grouping anyway.
                    Expression::Unary { .. } => {
                        format!("{op}({})", self.generate_expr(operand))
                    }
                    _ => {
                        let inner = self.generate_expr(operand);
                        let op_text = op.to_string();
                        let sign = |c: char| c == '+' || c == '-';
                        // Whatever the node, two signs side by side would
                        // read as an increment.
                        if op_text.ends_with(sign) && inner.starts_with(sign) {
                            format!("{op}({inner})")
                        } else {
                            format!("{op}{inner}")
                        }
                    }
                }
            }
            Expression::Conditional {
                condition,
                then_expr,
                else_expr,
            } => {
                // Ternary precedence is low; parenthesize nested ternaries on the
                // consequent, and arrows/functions/assignments in either branch
                // (`a ? (x) => x : y` is a SyntaxError without parens).
                const TERNARY_PREC: u8 = 2;
                format!(
                    "{} ? {} : {}",
                    self.generate_expr_with_parens(condition, TERNARY_PREC + 1),
                    self.generate_expr_with_parens(then_expr, TERNARY_PREC + 1),
                    self.generate_expr_with_parens(else_expr, TERNARY_PREC)
                )
            }
            Expression::Member {
                object,
                property,
                optional,
            } => {
                // Simplify _interopDefault(X).default → X, _interopRequireDefault(X).default → X
                // The interop wrapper + .default access cancel out
                if !*optional {
                    if let crate::ir::PropertyKey::Ident(prop) = property {
                        if prop == "default" {
                            if let Expression::Call {
                                callee: interop_callee,
                                arguments: interop_args,
                            } = object.as_ref()
                            {
                                if interop_args.len() == 1 {
                                    let is_interop = match interop_callee.as_ref() {
                                        Expression::Value(Value::Binding(
                                            crate::ir::Binding::Variable(n),
                                        )) => {
                                            n.contains("interop")
                                                || n == "_interopDefault"
                                                || n == "_interopRequireDefault"
                                                || n == "_interopNamespace"
                                        }
                                        _ => false,
                                    };
                                    if is_interop {
                                        return self.generate_expr(&interop_args[0]);
                                    }
                                }
                            }
                        }
                    }
                }
                // Simplify globalThis.X → X for well-known built-in globals
                if !*optional {
                    if let crate::ir::PropertyKey::Ident(name) = property {
                        let bare = matches!(&**object, Expression::Value(Value::Global));
                        if bare && self.is_plain_global(name) {
                            return name.clone();
                        }
                    }
                }
                let obj = self.generate_expr(object);
                // `function () {}.prototype` does not parse; the function
                // (or class) expression needs its parentheses as an object.
                // `0.toString()` reads the dot as a decimal point; a number
                // needs parentheses as an object too.
                let numeric = matches!(
                    object.as_ref(),
                    Expression::Value(Value::Constant(Constant::Integer(_)))
                        | Expression::Value(Value::Constant(Constant::Number(_)))
                );
                let obj = if numeric
                    || needs_parens_as_lhs(object)
                    || obj.starts_with("function")
                    || obj.starts_with("class ")
                    || obj.starts_with("async function")
                {
                    format!("({obj})")
                } else {
                    obj
                };
                let opt = if *optional { "?" } else { "" };
                // Post-render simplification: if the object rendered to "globalThis"
                // (e.g. from nested Member like scope.globalThis), also simplify builtins
                if opt.is_empty() {
                    if let crate::ir::PropertyKey::Ident(name) = property {
                        if obj == "globalThis"
                            && crate::ir::expr::display::is_standard_builtin(name)
                            && self.is_plain_global(name)
                        {
                            return name.clone();
                        }
                    }
                }
                self.format_member_access(&obj, opt, property)
            }
            Expression::Call { callee, arguments } => {
                if let Some(text) = self.dynamic_import(callee, arguments) {
                    return text;
                }
                // In ESM mode, try to resolve require calls to readable require("moduleName")
                if self.esm_mode {
                    if let Some(Load { name, id, by }) = self.resolve_load(expr) {
                        let loader = by.name();
                        // An import has its module's id beside it. So has a call
                        // whose name is another module's too: an app has one
                        // "react-native" for each platform.
                        return if self.is_shared_name(&name) {
                            format!("{loader}(\"{name}\" /* {id} */)")
                        } else {
                            format!("{loader}(\"{name}\")")
                        };
                    }
                }

                // Simplify X.apply(undefined, arguments) → X(...arguments), and
                // o.m.apply(o, arguments) → o.m(...arguments). Any other receiver
                // is one the call needs: `this.n.apply(this.s, arguments)`.
                // Hermes args can be either:
                //   3 args: [X (method this), this_value, arguments_array]
                //   2 args: [this_value, arguments_array]
                if let Expression::Member {
                    object,
                    property: crate::ir::PropertyKey::Ident(method),
                    ..
                } = callee.as_ref()
                {
                    if method == "apply" && arguments.len() >= 2 {
                        let args_obj = &arguments[arguments.len() - 1];
                        let args_str = self.generate_expr(args_obj);
                        if args_str == "arguments"
                            && crate::ir::expr::display::apply_needs_no_receiver(
                                object,
                                &arguments[arguments.len() - 2],
                            )
                        {
                            let obj_str = self.generate_expr(object);
                            return format!("{obj_str}(...arguments)");
                        }
                    }
                }

                let mut comment = String::new();
                let callee_str = if needs_parens_as_lhs(callee) {
                    format!("({})", self.generate_expr(callee))
                } else {
                    self.generate_expr(callee)
                };

                // A tagged template (`transforms::builtins`): the raw strings are the
                // template's text as written, the other arguments its values.
                if let Some(Expression::Unknown { opcode, operands }) = arguments.first() {
                    if opcode == crate::ir::TAGGED_TEMPLATE {
                        let mut out = format!("{callee_str}`");
                        for (i, raw) in operands.iter().enumerate() {
                            out.push_str(&template_lines::mark(raw));
                            if let Some(value) = arguments.get(i + 1) {
                                out.push_str(&format!("${{{}}}", self.generate_expr(value)));
                            }
                        }
                        out.push('`');
                        return out;
                    }
                }

                if callee_str == "require" {
                    if let Some(map) = &self.import_map {
                        let id_arg = if arguments.len() >= 2 {
                            if matches!(
                                &arguments[0],
                                Expression::Value(Value::Constant(Constant::Undefined))
                            ) {
                                arguments.get(1)
                            } else {
                                arguments.first()
                            }
                        } else {
                            arguments.first()
                        };
                        if let Some(Expression::Value(Value::Constant(Constant::Integer(id)))) =
                            id_arg
                        {
                            if let Some(name) = map.get(&(*id as u32)) {
                                comment = format!(" /* {name} */");
                            }
                        }
                    }
                }

                // Simplify HermesInternal.concat.call(a, b, c, ...) → a + b + c + ...
                // Also handles X.HermesInternal.concat.call(...) and HermesInternal.concat(...)
                if callee_str.ends_with("HermesInternal.concat.call")
                    || callee_str.ends_with("HermesInternal.concat")
                    || callee_str.ends_with("HermesInternal.HermesInternal.concat.call")
                    || callee_str.ends_with("HermesInternal.HermesInternal.concat")
                {
                    let is_call = callee_str.ends_with(".call");
                    // .call(thisArg, arg1, arg2, ...) → thisArg + arg1 + arg2 + ...
                    // direct(arg1, arg2, ...) → arg1 + arg2 + ...
                    //
                    // Each part is one operand of the chain, so one that binds as
                    // loosely as `+` or looser is wrapped: `${n + m}` is
                    // `concat("sum=", n + m)`, and joined bare it printed
                    // `"sum=" + n + m`, which appends the digits.
                    let parts: Vec<String> = arguments
                        .iter()
                        .map(|a| {
                            let loose = match a {
                                Expression::Binary { op, .. } => {
                                    op.precedence() <= crate::ir::BinaryOp::Add.precedence()
                                }
                                // `"a" + yield b` does not parse.
                                Expression::Yield { .. }
                                | Expression::Conditional { .. }
                                | Expression::Assignment { .. }
                                | Expression::Function { .. } => true,
                                _ => false,
                            };
                            let text = self.generate_expr(a);
                            if loose {
                                format!("({text})")
                            } else {
                                text
                            }
                        })
                        .collect();
                    if parts.is_empty() {
                        return "\"\"".to_string();
                    }
                    // For .call(), first arg is `this` (typically "" or ``). Skip
                    // it if it's an empty string/template and the next part is a
                    // string literal: that keeps the chain a string from its first
                    // `+`. Otherwise it stays, `"" + n + m`, since `n + m` alone
                    // adds (`${n}${m}`).
                    let next_is_string = matches!(
                        arguments.get(1),
                        Some(Expression::Value(Value::Constant(Constant::String(_))))
                    );
                    let start = if is_call && next_is_string {
                        let first = &parts[0];
                        if first == "\"\"" || first == "''" || first == "``" || first == "`\\``" {
                            1 // skip empty separator
                        } else {
                            0 // non-empty prefix, include it
                        }
                    } else {
                        0
                    };
                    if start >= parts.len() {
                        return "\"\"".to_string();
                    }
                    return parts[start..].join(" + ");
                }

                // Transform HermesBuiltin_* closure calls to clean JS equivalents
                // These are compiler-generated helper functions in the bytecode string table
                // Pattern 1: HermesBuiltin_X.call(thisArg, args...) → clean_name(args...)
                // Pattern 2: HermesBuiltin_X(args...) → clean_name(args...)
                if callee_str.contains("HermesBuiltin_") {
                    let is_dot_call = callee_str.ends_with(".call");
                    // Extract the builtin name (e.g., "getTemplateObject" from "HermesBuiltin_getTemplateObject.call")
                    let base = if is_dot_call {
                        callee_str.trim_end_matches(".call")
                    } else {
                        &callee_str
                    };
                    // Find the HermesBuiltin_ part and extract the suffix
                    if let Some(pos) = base.find("HermesBuiltin_") {
                        let builtin_name = &base[pos + "HermesBuiltin_".len()..];

                        // For .call(), skip first arg (thisArg)
                        let real_args: Vec<String> = if is_dot_call && arguments.len() > 1 {
                            arguments[1..]
                                .iter()
                                .map(|a| self.generate_expr(a))
                                .collect()
                        } else if is_dot_call {
                            vec![]
                        } else {
                            arguments.iter().map(|a| self.generate_expr(a)).collect()
                        };

                        // Map to clean JS equivalents
                        let clean_call = match builtin_name {
                            "copyDataProperties" => {
                                // copyDataProperties(target, source, excludes) → Object.assign(target, source)
                                format!("Object.assign({})", real_args.join(", "))
                            }
                            _ => {
                                // Strip prefix, keep as function call
                                format!("{}({})", builtin_name, real_args.join(", "))
                            }
                        };
                        return clean_call;
                    }
                }

                let text =
                    self.format_call(&callee_str, Some(callee.as_ref()), arguments, &comment);
                match arguments.as_slice() {
                    [_, _, target @ Expression::Function { .. }]
                        if callee_str.ends_with("Reflect.construct") =>
                    {
                        with_constructor_target(text, &self.generate_expr(target))
                    }
                    _ => text,
                }
            }
            Expression::New { callee, arguments } => {
                // `new f()()` calls what `new f()` built, and `new a.b().c()` news
                // `a.b`: a call anywhere in the callee's member chain would take
                // the `new`'s arguments, so the callee needs parentheses.
                let callee_str = self.generate_expr(callee);
                let callee_str = if needs_parens_as_lhs(callee) || call_in_member_chain(callee) {
                    format!("({callee_str})")
                } else {
                    callee_str
                };
                format!("new {callee_str}({})", self.join_exprs(arguments))
            }
            Expression::Array { elements } => {
                let elems: Vec<String> = elements
                    .iter()
                    .map(|e| {
                        e.as_ref()
                            .map(|x| self.generate_expr(x))
                            .unwrap_or_default()
                    })
                    .collect();
                let has_multiline = elems.iter().any(|e| e.contains('\n'));
                if has_multiline {
                    let indent = self.current_indent();
                    let inner_indent = format!("{indent}  ");
                    let items = elems
                        .iter()
                        .map(|e| indent_multiline(e, &inner_indent))
                        .collect::<Vec<_>>()
                        .join(",\n");
                    format!("[\n{items}\n{indent}]")
                } else {
                    format!("[{}]", elems.join(", "))
                }
            }
            Expression::Object { properties } => {
                if properties.is_empty() {
                    "{}".to_string()
                } else {
                    let props: Vec<String> =
                        properties.iter().map(|p| self.format_property(p)).collect();
                    let has_multiline = props.iter().any(|p| p.contains('\n'));
                    if has_multiline {
                        let indent = self.current_indent();
                        let inner_indent = format!("{indent}  ");
                        let items = props
                            .iter()
                            .map(|p| indent_multiline(p, &inner_indent))
                            .collect::<Vec<_>>()
                            .join(",\n");
                        format!("{{\n{items}\n{indent}}}")
                    } else {
                        format!("{{ {} }}", props.join(", "))
                    }
                }
            }
            Expression::Function { id, .. } => {
                let indent = self.current_indent();
                match self.function_text(expr) {
                    Some(text) if self.unnamed_functions.contains(&id.0) => {
                        text.nameless_at(&indent)
                    }
                    Some(text) => text.at(&indent),
                    None => String::new(),
                }
            }
            Expression::Assignment { target, value } => {
                if let Some((name, op)) = self.update_of(target, value) {
                    return format!("{op}{name}");
                }
                // RHS may be an arrow/function that needs parens under assignment
                // only when nested further; bare `x = (a) => a` is fine unparenthesized
                // in JS, but we still parenthesize lower-precedence forms for safety.
                format!(
                    "{} = {}",
                    self.generate_assign_target(target),
                    self.generate_expr(value)
                )
            }
            Expression::Spread(inner) => format!("...{}", self.generate_expr(inner)),
            Expression::TemplateLiteral {
                quasis,
                expressions,
            } => {
                let mut out = String::from("`");
                for (i, quasi) in quasis.iter().enumerate() {
                    // Escape raw backticks / ${ / backslashes so nested template
                    // text doesn't terminate the outer literal early.
                    out.push_str(&template_lines::mark(&escape_template_quasi(quasi)));
                    if let Some(e) = expressions.get(i) {
                        out.push_str(&format!("${{{}}}", self.generate_expr(e)));
                    }
                }
                out.push('`');
                out
            }
            Expression::RegExp { pattern, flags } => format!("/{pattern}/{flags}"),
            Expression::Yield { value, delegate } => {
                if *delegate {
                    format!("yield* {}", self.generate_expr(value))
                } else {
                    format!("yield {}", self.generate_expr(value))
                }
            }
            Expression::Await(value) => format!("await {}", self.generate_expr(value)),
            Expression::JSXElement {
                tag,
                attributes,
                children,
            } => {
                use crate::ir::{Constant, Value};
                let plain = spread_literal_props(attributes, children);
                let (attributes, children) = match &plain {
                    Some((attributes, children)) => (attributes, children),
                    None => (attributes, children),
                };
                // Named here like any other reference. Inlining can leave a tag JSX
                // cannot write (`<f() />`, or `<foo />`, an intrinsic), so that one is
                // a call.
                let Some(tag) = tag.jsx_tag_text().map(|text| match tag.as_ref() {
                    Expression::Value(Value::Constant(_)) => text,
                    t => self.generate_expr(t),
                }) else {
                    return self.jsx_as_call(tag, attributes, children);
                };
                let mut attrs = Vec::new();
                for (key, val) in attributes {
                    if key == "..." {
                        // Spread props: `{...obj}`.
                        attrs.push(format!("{{...{}}}", self.generate_expr(val)));
                    } else if let Some(s) = jsx_plain_attribute(val) {
                        // String value → `name="..."` (idiomatic JSX, not `={"..."}`).
                        attrs.push(format!("{key}=\"{s}\""));
                    } else if matches!(
                        val,
                        Expression::Value(Value::Constant(Constant::Bool(true)))
                    ) {
                        // `name={true}` → shorthand bare `name`.
                        attrs.push(key.clone());
                    } else {
                        attrs.push(format!("{}={{{}}}", key, self.generate_expr(val)));
                    }
                }
                // A Fragment carries an empty tag → `<>...</>`.
                let (open, close) = if tag.is_empty() {
                    (String::new(), String::new())
                } else {
                    (tag.clone(), tag.clone())
                };
                let attr_str = if attrs.is_empty() {
                    String::new()
                } else {
                    format!(" {}", attrs.join(" "))
                };
                if children.is_empty() {
                    if tag.is_empty() {
                        return "<></>".to_string();
                    }
                    format!("<{open}{attr_str} />")
                } else {
                    // A nested element renders inline; any other expression child
                    // (variable, call, string, ...) must be wrapped in `{ }`.
                    let child_str: Vec<String> = children
                        .iter()
                        .map(|c| match c {
                            crate::ir::Expression::JSXElement { .. } => self.generate_expr(c),
                            _ => format!("{{{}}}", self.generate_expr(c)),
                        })
                        .collect();
                    format!("<{open}{attr_str}>{}</{close}>", child_str.join(""))
                }
            }
            Expression::Unknown { opcode, operands } => {
                format!("/* {} {} */", opcode, operands.join(", "))
            }
        }
    }

    fn jsx_as_call(
        &self,
        tag: &crate::ir::Expression,
        attributes: &[(String, crate::ir::Expression)],
        children: &[crate::ir::Expression],
    ) -> String {
        let props: Vec<String> = attributes
            .iter()
            .map(|(k, v)| {
                let v = self.generate_expr(v);
                if k == "..." {
                    format!("...{v}")
                } else {
                    format!("{k:?}: {v}")
                }
            })
            .collect();
        let mut args = vec![
            self.generate_expr(tag),
            format!("{{ {} }}", props.join(", ")),
        ];
        args.extend(children.iter().map(|c| self.generate_expr(c)));
        format!("React.createElement({})", args.join(", "))
    }

    pub(super) fn generate_expr_with_parens(
        &self,
        expr: &crate::ir::Expression,
        parent_prec: u8,
    ) -> String {
        // Precedence (higher binds tighter). Forms with no rank are atomic (Value,
        // Member, Call, …) and never need parens as operands of binary ops.
        //
        // Critical case: arrow/function expressions bind *looser* than every
        // binary operator, so `x || (a) => {…}` is a SyntaxError, must emit
        // `x || ((a) => {…})`.
        let needs_parens = match expr {
            crate::ir::Expression::Binary { op, .. } => op.precedence() < parent_prec,
            crate::ir::Expression::Conditional { .. } => parent_prec > 2,
            crate::ir::Expression::Assignment { .. } => parent_prec > 1,
            crate::ir::Expression::Yield { .. } | crate::ir::Expression::Await(_) => {
                parent_prec > 2
            }
            crate::ir::Expression::Function { .. } => parent_prec > 0,
            // `!(a === b)` prints as `a !== b`, and binds as that does.
            crate::ir::Expression::Unary {
                op: crate::ir::UnaryOp::Not,
                operand,
            } if matches!(operand.as_ref(), crate::ir::Expression::Binary { op, .. } if is_equality(op)) => {
                crate::ir::BinaryOp::StrictEq.precedence() < parent_prec
            }
            crate::ir::Expression::Unary { .. } => parent_prec > 15,
            _ => false,
        };
        let s = self.generate_expr(expr);
        if needs_parens {
            format!("({s})")
        } else {
            s
        }
    }

    pub(super) fn join_exprs(&self, exprs: &[crate::ir::Expression]) -> String {
        exprs
            .iter()
            .map(|e| self.generate_expr(e))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

// `Reflect.construct(C, [], () => {})` throws, since an arrow is no constructor: Babel's
// `_isNativeReflectConstruct` then said no where the app's says yes.
fn with_constructor_target(call: String, target: &str) -> String {
    let parts = target
        .strip_prefix("() => {")
        .zip(call.strip_suffix(&format!("{target})")));
    match parts {
        Some((body, head)) => format!("{head}function() {{{body})"),
        None => call,
    }
}

// Escape a template-literal quasi so embedded `` ` `` / `${` / `\` don't break
// the surrounding backticks. A carriage return is written `\r`: the language
// reads a raw one inside a template as a line feed.
fn escape_template_quasi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                out.push('\\');
                out.push('\\');
            }
            '\r' => out.push_str("\\r"),
            '`' => {
                out.push('\\');
                out.push('`');
            }
            '$' if chars.peek() == Some(&'{') => {
                out.push('\\');
                out.push('$');
            }
            _ => out.push(c),
        }
    }
    out
}

// An expression that has to be parenthesised before `.x`, `(...)` or as a `new`
// callee, because it binds more loosely than a member access or a call:
// `(a && b).c`, `(a ? f : g)(x)`, `(await f(x))()`, `(function () {})()`.
// Without them `await f(x)()` awaits the call's result instead of calling what
// was awaited.
pub(super) fn needs_parens_as_lhs(expr: &crate::ir::Expression) -> bool {
    matches!(
        expr,
        crate::ir::Expression::Binary { .. }
            | crate::ir::Expression::Conditional { .. }
            | crate::ir::Expression::Assignment { .. }
            | crate::ir::Expression::Unary { .. }
            | crate::ir::Expression::Await(_)
            | crate::ir::Expression::Yield { .. }
            | crate::ir::Expression::Function { .. }
    )
}

fn is_equality(op: &crate::ir::BinaryOp) -> bool {
    use crate::ir::BinaryOp::{Eq, Neq, StrictEq, StrictNeq};
    matches!(op, Eq | Neq | StrictEq | StrictNeq)
}

fn is_and_or(expr: &crate::ir::Expression) -> bool {
    use crate::ir::BinaryOp::{And, LogicalAnd, LogicalOr, Or};
    matches!(
        expr,
        crate::ir::Expression::Binary {
            op: And | Or | LogicalAnd | LogicalOr,
            ..
        }
    )
}

fn call_in_member_chain(expr: &crate::ir::Expression) -> bool {
    match expr {
        crate::ir::Expression::Call { .. } => true,
        crate::ir::Expression::Member { object, .. } => call_in_member_chain(object),
        _ => false,
    }
}

// The text of a string attribute that can be printed as `name="text"`. A JSX
// attribute string has no escape sequences, only HTML entities: `{:?}` printed
// `"a\"b"`, which ends the string at the backslash. Text holding a quote, a
// backslash, an `&` or a control character goes through the JS string printer
// as `name={"..."}` instead.
fn jsx_plain_attribute(val: &crate::ir::Expression) -> Option<&str> {
    use crate::ir::{Constant, Expression, Value};
    let Expression::Value(Value::Constant(Constant::String(s))) = val else {
        return None;
    };
    let plain = !s
        .chars()
        .any(|c| matches!(c, '"' | '\\' | '&') || c.is_control());
    plain.then_some(s.as_str())
}

// `<View {...{ style, children }} />` as `<View style={style}>{children}</View>`: the element
// was made while its props were a variable, and the literal was folded into it later. `key`
// is no prop, so a literal with one stays a spread, as does one JSX cannot write.
type Props = (
    Vec<(String, crate::ir::Expression)>,
    Vec<crate::ir::Expression>,
);
fn spread_literal_props(
    attributes: &[(String, crate::ir::Expression)],
    children: &[crate::ir::Expression],
) -> Option<Props> {
    use crate::ir::{Expression, PropertyKey};
    let at = attributes.iter().position(|(k, _)| k == "...")?;
    let (_, Expression::Object { properties }) = &attributes[at] else {
        return None;
    };
    let mut out = attributes[..at].to_vec();
    let mut inner = children.to_vec();
    for (i, p) in properties.iter().enumerate() {
        let (PropertyKey::Ident(k) | PropertyKey::String(k)) = &p.key else {
            return None;
        };
        let named = k
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
            && (k.bytes()).all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
        if !named || k == "key" || k == "__proto__" || out.iter().any(|(had, _)| had == k) {
            return None;
        }
        if k != "children" {
            out.push((k.clone(), p.value.clone()));
            continue;
        }
        // Children run after the attributes, and another attribute may set them too.
        let last = (properties[i + 1..].iter()).all(|p| !p.value.has_side_effects());
        if !inner.is_empty() || !last || at + 1 != attributes.len() {
            return None;
        }
        match &p.value {
            // One child is not a list of one, and a hole or a spread is no child.
            Expression::Array { elements }
                if elements.len() > 1
                    && (elements.iter())
                        .all(|e| !matches!(e, None | Some(Expression::Spread(_)))) =>
            {
                inner.extend(elements.iter().flatten().cloned());
            }
            value => inner.push(value.clone()),
        }
    }
    out.extend_from_slice(&attributes[at + 1..]);
    Some((out, inner))
}
