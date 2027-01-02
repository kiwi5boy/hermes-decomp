use super::*;
use crate::ir::{
    AssignTarget, BinaryOp, Binding, Constant, Expression, ObjectProperty, PropertyKey, Value,
};

#[test]
fn test_simple_codegen() {
    let stmts = vec![
        Statement::let_stmt("x", Expression::constant(Constant::Integer(42))),
        Statement::Return(Some(Expression::Value(crate::ir::Value::Binding(
            crate::ir::Binding::Register(0),
        )))),
    ];

    let mut codegen = Codegen::new(CodegenOptions::new());
    let output = codegen.generate_statements(&stmts);

    assert!(output.contains("let x = 42;"));
    assert!(output.contains("return r0;"));
}

#[test]
fn test_if_codegen() {
    let stmts = vec![Statement::If {
        condition: Expression::Value(crate::ir::Value::Binding(crate::ir::Binding::Register(0))),
        then_body: vec![Statement::Return(Some(Expression::constant(
            Constant::Integer(1),
        )))],
        else_body: vec![Statement::Return(Some(Expression::constant(
            Constant::Integer(0),
        )))],
    }];

    let mut codegen = Codegen::new(CodegenOptions::new());
    let output = codegen.generate_statements(&stmts);

    assert!(output.contains("if (r0)"));
    assert!(output.contains("return 1;"));
    assert!(output.contains("return 0;"));
}
#[test]
fn test_require_import_comment() {
    // require(5) with import_map { 5 -> "react-native" } should add /* react-native */
    let mut imports = BTreeMap::new();
    imports.insert(5u32, "react-native".to_string());

    let codegen = Codegen::new(CodegenOptions::new()).with_imports(imports);
    let expr = Expression::call(
        Expression::Value(crate::ir::Value::Binding(crate::ir::Binding::Variable(
            "require".into(),
        ))),
        vec![
            Expression::constant(Constant::Undefined),
            Expression::constant(Constant::Integer(5)),
        ],
    );
    let result = codegen.generate_expr(&expr);
    assert!(
        result.contains("/* react-native */"),
        "Expected import comment, got: {}",
        result
    );
}

#[test]
fn test_for_of_uses_generate_expr() {
    let stmts = vec![Statement::ForOf {
        variable: "item".into(),
        iterable: Expression::call(
            Expression::Value(crate::ir::Value::Binding(crate::ir::Binding::Variable(
                "require".into(),
            ))),
            vec![
                Expression::constant(Constant::Undefined),
                Expression::constant(Constant::Integer(3)),
            ],
        ),
        body: vec![Statement::Comment("body".into())],
    }];

    let mut imports = BTreeMap::new();
    imports.insert(3u32, "utils".to_string());
    let mut codegen = Codegen::new(CodegenOptions::new()).with_imports(imports);
    let output = codegen.generate_statements(&stmts);
    // ForOf should use generate_expr for iterable, which injects import comments
    assert!(
        output.contains("/* utils */"),
        "ForOf should use generate_expr for iterable, got: {}",
        output
    );
}

// Two modules of one name, one for each platform, are told apart by their ids.
#[test]
fn a_require_of_a_shared_name_has_the_module_id() {
    let name = |id: u32, n: &str| (id, n.to_string());
    let imports = BTreeMap::from([
        name(5, "react-native"),
        name(6, "react-native"),
        name(7, "react"),
    ]);
    let codegen = Codegen::new(CodegenOptions::new())
        .with_imports(imports)
        .with_esm_mode(BTreeMap::new());
    let load = |id| {
        let require = crate::ir::Binding::Variable("require".into());
        codegen.generate_expr(&Expression::call(
            Expression::Value(crate::ir::Value::Binding(require)),
            vec![
                Expression::constant(Constant::Undefined),
                Expression::constant(Constant::Integer(id)),
            ],
        ))
    };
    assert_eq!(load(5), "require(\"react-native\" /* 5 */)");
    assert_eq!(load(6), "require(\"react-native\" /* 6 */)");
    assert_eq!(load(7), "require(\"react\")");
}

// `require` gives all of a module's exports, `importDefault` its default one.
#[test]
fn a_load_keeps_the_loader_the_app_calls() {
    let codegen = Codegen::new(CodegenOptions::new())
        .with_imports(BTreeMap::from([(7, "react".to_string())]))
        .with_esm_mode(BTreeMap::new());
    let load = |callee| {
        codegen.generate_expr(&Expression::call(
            Expression::Value(callee),
            vec![
                Expression::constant(Constant::Undefined),
                Expression::constant(Constant::Integer(7)),
            ],
        ))
    };
    let named = |n: &str| crate::ir::Value::Binding(crate::ir::Binding::Variable(n.into()));
    assert_eq!(load(named("require")), "require(\"react\")");
    assert_eq!(load(named("importDefault")), "importDefault(\"react\")");
    assert_eq!(load(named("importAll")), "importAll(\"react\")");
    // A parameter of a function inside the module is the function's own.
    assert_eq!(load(crate::ir::Value::Parameter(2)), "arg2(undefined, 7)");
}

// `GuildIcon.Sizes` and `<GuildIcon/>`: one module, from two loaders.
#[test]
fn a_module_from_two_loaders_is_two_imports() {
    let load = |name: &str, loader: &str| Statement::Let {
        name: name.into(),
        value: Expression::call(
            Expression::Value(crate::ir::Value::Binding(crate::ir::Binding::Variable(
                loader.into(),
            ))),
            vec![
                Expression::constant(Constant::Undefined),
                Expression::constant(Constant::Integer(7)),
            ],
        ),
        kind: crate::ir::VarKind::Const,
    };
    let mut codegen = Codegen::new(CodegenOptions::new())
        .with_imports(BTreeMap::from([(7, "GuildIcon".to_string())]))
        .with_esm_mode(BTreeMap::new());
    let text = codegen.generate_esm_module(
        &[
            load("GuildIcon", "require"),
            load("GuildIconDefault", "importDefault"),
        ],
        1,
        None,
    );
    assert!(text.contains("import * as GuildIcon from"), "{text}");
    assert!(text.contains("import GuildIconDefault from"), "{text}");
    assert!(!text.contains("GuildIconDefault = GuildIcon"), "{text}");
}

#[test]
fn test_switch_uses_generate_expr() {
    let stmts = vec![Statement::Switch {
        discriminant: Expression::Value(crate::ir::Value::Binding(crate::ir::Binding::Variable(
            "x".into(),
        ))),
        cases: vec![(
            Expression::constant(Constant::Integer(1)),
            vec![Statement::Return(Some(Expression::constant(
                Constant::Integer(42),
            )))],
        )],
        default: None,
    }];

    let mut codegen = Codegen::new(CodegenOptions::new());
    let output = codegen.generate_statements(&stmts);
    assert!(output.contains("switch (x)"), "got: {}", output);
    assert!(output.contains("case 1:"), "got: {}", output);
    assert!(output.contains("return 42;"), "got: {}", output);
}

#[test]
fn test_class_super_uses_generate_expr() {
    let stmts = vec![Statement::Class {
        name: "MyClass".into(),
        super_class: Some(Expression::Value(crate::ir::Value::Binding(
            crate::ir::Binding::Variable("BaseClass".into()),
        ))),
        constructor: None,
        methods: vec![],
    }];

    let mut codegen = Codegen::new(CodegenOptions::new());
    let output = codegen.generate_statements(&stmts);
    assert!(
        output.contains("class MyClass extends BaseClass"),
        "got: {}",
        output
    );
}

#[test]
fn test_assign_target_member() {
    let codegen = Codegen::new(CodegenOptions::new());
    let target = crate::ir::AssignTarget::Member {
        object: Expression::Value(crate::ir::Value::Binding(crate::ir::Binding::Variable(
            "obj".into(),
        ))),
        property: "prop".into(),
        own: false,
    };
    let result = codegen.generate_assign_target(&target);
    assert_eq!(result, "obj.prop");
}

#[test]
fn arrow_after_logical_or_is_parenthesized() {
    // `x || (arg0) => {…}` is a SyntaxError; need `x || ((arg0) => …)`.
    use crate::ir::{FunctionId, Value};
    let codegen = Codegen::new(CodegenOptions::new());
    let arrow = Expression::Function {
        id: FunctionId(99),
        name: None,
        is_arrow: true,
        is_async: false,
        is_generator: false,
        env: None,
    };
    let expr = Expression::Binary {
        op: crate::ir::BinaryOp::LogicalOr,
        left: Box::new(Expression::Value(Value::Binding(
            crate::ir::Binding::Variable("x".into()),
        ))),
        right: Box::new(arrow),
    };
    let out = codegen.generate_expr(&expr);
    assert!(
        out.contains("|| ((") || out.contains("|| (() =>"),
        "arrow RHS of || must be parenthesized, got: {out}"
    );
    // Must not be the bare invalid form `x || () =>`
    assert!(
        !out.contains("|| () =>") && !out.contains("|| (arg"),
        "unparenthesized arrow after || is invalid JS: {out}"
    );
}

#[test]
fn template_quasi_escapes_inner_backticks() {
    let codegen = Codegen::new(CodegenOptions::new());
    let expr = Expression::TemplateLiteral {
        quasis: vec!["warn: `nested` ".into(), "".into()],
        expressions: vec![Expression::Value(crate::ir::Value::Binding(
            crate::ir::Binding::Variable("x".into()),
        ))],
    };
    let out = codegen.generate_expr(&expr);
    assert!(
        out.contains("\\`nested\\`"),
        "inner backticks must be escaped, got: {out}"
    );
    assert!(out.starts_with('`') && out.ends_with('`'), "got: {out}");
    assert!(out.contains("${x}"), "got: {out}");
}

// A template's own lines keep their text at every nesting level, and a carriage
// return survives.
#[test]
fn a_template_is_not_indented_with_the_code_around_it() {
    use super::template_lines::finish;
    let template = Expression::TemplateLiteral {
        quasis: vec!["a\n  b\r\n\n".into(), "".into()],
        expressions: vec![Expression::Value(crate::ir::Value::Binding(
            crate::ir::Binding::Variable("x".into()),
        ))],
    };
    let nested = Statement::If {
        condition: Expression::Value(crate::ir::Value::Binding(crate::ir::Binding::Variable(
            "c".into(),
        ))),
        then_body: vec![Statement::Expr(Expression::Array {
            elements: vec![Some(Expression::Array {
                elements: vec![Some(template)],
            })],
        })],
        else_body: vec![],
    };
    let out = finish(Codegen::new(CodegenOptions::new()).generate_statements(&[nested]));
    assert!(out.contains("`a\n  b\\r\n\n${x}`"), "got: {out:?}");
}

// A computed key prints like any other expression.
#[test]
fn a_call_in_a_computed_key_prints_as_code() {
    let var = |n: &str| {
        Expression::Value(crate::ir::Value::Binding(crate::ir::Binding::Variable(
            n.into(),
        )))
    };
    let object = Expression::Object {
        properties: vec![crate::ir::ObjectProperty {
            key: crate::ir::PropertyKey::Computed(Box::new(Expression::call(
                Expression::member(var("s"), "split"),
                vec![var("x")],
            ))),
            value: var("v"),
        }],
    };
    let out = Codegen::new(CodegenOptions::new()).generate_expr(&object);
    assert_eq!(out, "{ [s.split(x)]: v }");
}

#[test]
fn test_assign_target_destructuring_array() {
    let codegen = Codegen::new(CodegenOptions::new());
    let target = crate::ir::AssignTarget::DestructuringArray(vec![
        Some((
            crate::ir::AssignTarget::Binding(crate::ir::Binding::Variable("a".into())),
            None,
        )),
        None,
        Some((
            crate::ir::AssignTarget::Binding(crate::ir::Binding::Variable("b".into())),
            None,
        )),
    ]);
    let result = codegen.generate_assign_target(&target);
    assert_eq!(result, "[a, , b]");
}

#[test]
fn test_esm_import_from_require() {
    // let x = require(0) with absolute module id 0 → import from import_map name
    let stmts = vec![Statement::let_stmt(
        "React",
        Expression::call(
            Expression::Value(crate::ir::Value::Binding(crate::ir::Binding::Variable(
                "require".into(),
            ))),
            vec![
                Expression::constant(Constant::Undefined),
                Expression::constant(Constant::Integer(0)),
            ],
        ),
    )];

    let mut import_map = BTreeMap::new();
    import_map.insert(0u32, "react".to_string());
    // dep_names alone must not rename absolute ids (indices ≠ module ids).
    let mut dep_names = BTreeMap::new();
    dep_names.insert(0u32, "wrong-if-used".to_string());

    let mut codegen = Codegen::new(CodegenOptions::new())
        .with_imports(import_map)
        .with_esm_mode(dep_names);
    let output = codegen.generate_esm_module(&stmts, 42, Some("my-module"));
    assert!(
        output.contains("import * as React from \"react\""),
        "Expected import, got: {}",
        output
    );
    assert!(
        output.contains("// Module 42 (my-module)"),
        "Expected header, got: {}",
        output
    );
}

#[test]
fn test_esm_renames_array_result_import_binding() {
    let req = |id: i32| {
        Expression::call(
            Expression::Value(crate::ir::Value::Binding(crate::ir::Binding::Variable(
                "require".into(),
            ))),
            vec![
                Expression::constant(Constant::Undefined),
                Expression::constant(Constant::Integer(id)),
            ],
        )
    };
    let stmts = vec![
        Statement::let_stmt("ArrayResult", req(4)),
        Statement::let_stmt("ArrayResult1", req(3)),
    ];
    let mut import_map = BTreeMap::new();
    import_map.insert(4u32, "logger/Logger".to_string());
    import_map.insert(3u32, "Logger".to_string());
    let mut codegen = Codegen::new(CodegenOptions::new())
        .with_imports(import_map)
        .with_esm_mode(BTreeMap::new());
    let output = codegen.generate_esm_module(&stmts, 1, Some("GiftCodeUtils"));
    assert!(
        output.contains("import * as Logger from \"logger/Logger\""),
        "Expected Logger binding from path specifier, got: {output}"
    );
    assert!(
        output.contains("import * as Logger2 from \"Logger\"")
            || output.contains("import * as Logger from \"Logger\""),
        "Expected second Logger module binding, got: {output}"
    );
    assert!(
        !output.contains("ArrayResult"),
        "placeholder binding should be replaced, got: {output}"
    );
}

#[test]
fn test_esm_export_from_assign() {
    // exports.default = value should become `export default value`
    let stmts = vec![Statement::Assign {
        target: crate::ir::AssignTarget::Member {
            object: Expression::Value(crate::ir::Value::Binding(crate::ir::Binding::Variable(
                "exports".into(),
            ))),
            property: "default".into(),
            own: false,
        },
        value: Expression::Value(crate::ir::Value::Binding(crate::ir::Binding::Variable(
            "MyComponent".into(),
        ))),
    }];

    let mut codegen = Codegen::new(CodegenOptions::new()).with_esm_mode(BTreeMap::new());
    let output = codegen.generate_esm_module(&stmts, 10, Some("my-component"));
    assert!(
        output.contains("export default MyComponent"),
        "Expected export, got: {}",
        output
    );
}

#[test]
fn test_esm_skip_esmodule_boilerplate() {
    // Assignments containing __esModule should be skipped
    let stmts = vec![
        Statement::Assign {
            target: crate::ir::AssignTarget::Member {
                object: Expression::Value(crate::ir::Value::Binding(crate::ir::Binding::Variable(
                    "exports".into(),
                ))),
                property: "__esModule".into(),
                own: false,
            },
            value: Expression::constant(Constant::Bool(true)),
        },
        Statement::Return(None),
    ];

    let mut codegen = Codegen::new(CodegenOptions::new()).with_esm_mode(BTreeMap::new());
    let output = codegen.generate_esm_module(&stmts, 1, None);
    // Should NOT contain __esModule or return
    assert!(
        !output.contains("__esModule"),
        "Expected skip, got: {}",
        output
    );
    assert!(
        !output.contains("return"),
        "Expected skip return, got: {}",
        output
    );
}

#[test]
fn test_esm_named_export() {
    // exports.foo = bar -> export const foo = bar
    let stmts = vec![Statement::Assign {
        target: crate::ir::AssignTarget::Member {
            object: Expression::Value(crate::ir::Value::Binding(crate::ir::Binding::Variable(
                "exports".into(),
            ))),
            property: "loginWithToken".into(),
            own: false,
        },
        value: Expression::Value(crate::ir::Value::Binding(crate::ir::Binding::Variable(
            "fn42".into(),
        ))),
    }];

    let mut codegen = Codegen::new(CodegenOptions::new()).with_esm_mode(BTreeMap::new());
    let output = codegen.generate_esm_module(&stmts, 5, Some("auth"));
    assert!(
        output.contains("export const loginWithToken = fn42"),
        "Expected named export, got: {}",
        output
    );
}

// A module factory's own IR is only its top level: the functions rendered inside
// it are inlined as strings by the time ESM generation runs. Their writes still
// land on the module's bindings, and an ESM import binding cannot be written to,
// so the pipeline hands those write counts over and they must invalidate the
// import exactly like a top-level write does.
mod nested_write_import_tests {
    use super::super::{Codegen, CodegenOptions};
    use crate::ir::{Binding, Constant, Expression, Statement, Value};
    use std::collections::BTreeMap;

    fn require_module(id: i32) -> Expression {
        Expression::call(
            Expression::Value(Value::Binding(Binding::Variable("require".into()))),
            vec![
                Expression::constant(Constant::Undefined),
                Expression::constant(Constant::Integer(id)),
            ],
        )
    }

    fn generate(nested: &[(&str, usize)]) -> String {
        generate_from(
            vec![Statement::let_stmt("React", require_module(0))],
            nested,
        )
    }

    fn generate_from(stmts: Vec<Statement>, nested: &[(&str, usize)]) -> String {
        let mut import_map = BTreeMap::new();
        import_map.insert(0u32, "react".to_string());
        import_map.insert(1u32, "preact".to_string());
        let mut writes = BTreeMap::new();
        for (name, count) in nested {
            writes.insert((*name).to_string(), *count);
        }
        Codegen::new(CodegenOptions::new())
            .with_imports(import_map)
            .with_esm_mode(BTreeMap::new())
            .with_nested_writes(writes)
            .generate_esm_module(&stmts, 7, Some("m"))
    }

    #[test]
    fn a_name_no_nested_body_writes_stays_a_plain_import() {
        let out = generate(&[]);
        assert!(
            out.contains("import * as React from \"react\""),
            "expected a plain import, got: {out}"
        );
        assert!(
            !out.contains("React_mod"),
            "nothing forced an alias, got: {out}"
        );
    }

    fn load_again(id: i32) -> Statement {
        Statement::Assign {
            target: crate::ir::AssignTarget::Binding(Binding::Variable("React".into())),
            value: require_module(id),
        }
    }

    // The app loads a dependency again wherever it uses it. A local for the import
    // is declared at the first load, below what a function called above it reads.
    #[test]
    fn a_module_loaded_again_into_its_name_stays_a_plain_import() {
        let first = Statement::let_stmt("React", require_module(0));
        let out = generate_from(vec![first, load_again(0), load_again(0)], &[]);
        assert_eq!(
            out.matches("import * as React from \"react\"").count(),
            1,
            "{out}"
        );
        assert!(!out.contains("React_mod"), "{out}");
    }

    #[test]
    fn another_module_loaded_into_the_name_still_gets_its_own_binding() {
        let first = Statement::let_stmt("React", require_module(0));
        let out = generate_from(vec![first, load_again(1)], &[]);
        assert!(
            out.contains("import * as React_mod2 from \"preact\""),
            "{out}"
        );
        assert!(
            out.contains("let React = React_mod;\nReact = React_mod2;"),
            "{out}"
        );
    }

    // What the name holds before its first load is another value.
    #[test]
    fn a_name_declared_before_its_loads_still_gets_its_own_binding() {
        let bare = Statement::let_stmt("React", Expression::constant(Constant::Undefined));
        let out = generate_from(vec![bare, load_again(0), load_again(0)], &[]);
        assert!(out.contains("React_mod"), "{out}");
    }

    #[test]
    fn a_name_written_by_an_inlined_body_gets_its_own_binding() {
        let out = generate(&[("React", 1)]);
        assert!(
            out.contains("import * as React_mod from \"react\""),
            "expected the import to move to its own binding, got: {out}"
        );
        assert!(
            out.contains("let React = React_mod;"),
            "expected a writable local alias, got: {out}"
        );
    }

    #[test]
    fn a_nested_write_to_another_name_leaves_the_import_alone() {
        let out = generate(&[("somethingElse", 4)]);
        assert!(
            out.contains("import * as React from \"react\""),
            "an unrelated name must not disturb the import, got: {out}"
        );
    }
}

#[test]
fn jsx_attribute_strings_print_without_escapes() {
    let element = |value: &str| Expression::JSXElement {
        tag: Box::new(crate::ir::Expression::constant(
            crate::ir::Constant::String("View".to_string()),
        )),
        attributes: vec![(
            "label".to_string(),
            Expression::constant(Constant::String(value.to_string())),
        )],
        children: vec![],
    };
    let codegen = Codegen::new(CodegenOptions::new());
    assert_eq!(
        codegen.generate_expr(&element("plain")),
        "<View label=\"plain\" />"
    );
    assert_eq!(
        codegen.generate_expr(&element("a\"b\nc")),
        r#"<View label={"a\"b\nc"} />"#
    );
}

#[test]
fn loose_callees_and_member_objects_keep_their_parentheses() {
    let var = |n: &str| {
        Expression::Value(crate::ir::Value::Binding(crate::ir::Binding::Variable(
            n.into(),
        )))
    };
    let codegen = Codegen::new(CodegenOptions::new());
    let awaited = Expression::Await(Box::new(Expression::call(var("f"), vec![var("x")])));
    assert_eq!(
        codegen.generate_expr(&Expression::call(awaited.clone(), vec![])),
        "(await f(x))()"
    );
    assert_eq!(
        codegen.generate_expr(&Expression::member(awaited, "y")),
        "(await f(x)).y"
    );
    let made = Expression::New {
        callee: Box::new(Expression::call(Expression::member(var("a"), "b"), vec![])),
        arguments: vec![],
    };
    assert_eq!(codegen.generate_expr(&made), "new (a.b())()");
}

#[test]
fn test_esm_keeps_a_local_interop_helper_still_called() {
    let var = |n: &str| {
        Expression::Value(crate::ir::Value::Binding(crate::ir::Binding::Variable(
            n.into(),
        )))
    };
    let helper = || {
        Statement::let_stmt(
            "_interopRequireDefault",
            Expression::Function {
                id: crate::ir::FunctionId(7),
                name: Some("_interopRequireDefault".into()),
                is_arrow: false,
                is_async: false,
                is_generator: false,
                env: None,
            },
        )
    };
    let render = |stmts: Vec<Statement>| {
        let mut codegen = Codegen::new(CodegenOptions::new()).with_esm_mode(BTreeMap::new());
        codegen.generate_esm_module(&stmts, 1, None)
    };
    // The call stays (its argument is no `require`), so the helper does too.
    let kept = render(vec![
        helper(),
        Statement::let_stmt(
            "devAssert",
            Expression::call(var("_interopRequireDefault"), vec![var("devAssert2")]),
        ),
    ]);
    assert!(
        kept.matches("_interopRequireDefault").count() >= 2,
        "the helper's definition was dropped: {kept}"
    );
    // Nothing calls it: still skipped.
    let dropped = render(vec![helper()]);
    assert!(
        !dropped.contains("_interopRequireDefault"),
        "an unused helper was kept: {dropped}"
    );
}

// `HermesInternal.concat.call(this, parts...)` for a template literal: each part
// is one operand of the printed `+` chain.
fn concat_of(parts: Vec<Expression>) -> String {
    let var = |n: &str| {
        Expression::Value(crate::ir::Value::Binding(crate::ir::Binding::Variable(
            n.into(),
        )))
    };
    let callee = Expression::member(Expression::member(var("HermesInternal"), "concat"), "call");
    let stmt = Statement::Expr(Expression::Call {
        callee: Box::new(callee),
        arguments: parts,
    });
    Codegen::new(CodegenOptions::new()).generate_statements(&[stmt])
}

fn var(n: &str) -> Expression {
    Expression::Value(crate::ir::Value::Binding(crate::ir::Binding::Variable(
        n.into(),
    )))
}

fn string(s: &str) -> Expression {
    Expression::constant(Constant::String(s.into()))
}

// `${n + m}` stays one operand: bare, `"sum=" + n + m` appends the digits.
#[test]
fn a_concat_part_that_adds_is_grouped() {
    let sum = Expression::binary(crate::ir::BinaryOp::Add, var("n"), var("m"));
    let out = concat_of(vec![string("sum="), sum]);
    assert!(out.contains(r#""sum=" + (n + m)"#), "{out}");
}

// `${n}${m}`: the empty prefix stays, else `n + m` adds.
#[test]
fn an_empty_prefix_stays_before_a_value() {
    let out = concat_of(vec![string(""), var("n"), var("m")]);
    assert!(out.contains(r#""" + n + m"#), "{out}");
}

// Before a string literal the empty prefix is noise, and goes.
#[test]
fn an_empty_prefix_goes_before_a_string() {
    let out = concat_of(vec![string(""), string("a"), var("n")]);
    assert!(
        out.contains(r#""a" + n"#) && !out.contains(r#""" + "#),
        "{out}"
    );
}

#[test]
fn and_or_beside_a_nullish_coalesce_is_parenthesized() {
    use crate::ir::BinaryOp::{LogicalAnd, LogicalOr, NullishCoalesce};
    let var = |n: &str| {
        Expression::Value(crate::ir::Value::Binding(crate::ir::Binding::Variable(
            n.into(),
        )))
    };
    let binary = |op, left, right| Expression::Binary {
        op,
        left: Box::new(left),
        right: Box::new(right),
    };
    let codegen = Codegen::new(CodegenOptions::new());
    let and = binary(LogicalAnd, var("a"), var("b"));
    let or = binary(LogicalOr, var("a"), var("b"));
    let coalesce = binary(NullishCoalesce, var("a"), var("b"));
    for (e, text) in [
        (binary(NullishCoalesce, and, var("c")), "(a && b) ?? c"),
        (binary(NullishCoalesce, var("c"), or), "c ?? (a || b)"),
        (binary(LogicalOr, coalesce, var("c")), "(a ?? b) || c"),
    ] {
        assert_eq!(codegen.generate_expr(&e), text);
    }
}

// `m = require(0); m = Object.keys(m); m.forEach(cb)` and what else a module may do.
fn reexport_module(callback: &str, rest: Vec<Statement>) -> String {
    let var = |n: &str| {
        Expression::Value(crate::ir::Value::Binding(crate::ir::Binding::Variable(
            n.into(),
        )))
    };
    let load = Expression::call(
        var("require"),
        vec![
            Expression::constant(Constant::Undefined),
            Expression::constant(Constant::Integer(0)),
        ],
    );
    let keys = Expression::call(
        Expression::member(var("Object"), "keys"),
        vec![var("scale")],
    );
    let each = Expression::call(
        Expression::member(var("keys"), "forEach"),
        vec![Expression::Function {
            id: crate::ir::FunctionId(7),
            name: None,
            is_arrow: true,
            is_async: false,
            is_generator: false,
            env: None,
        }],
    );
    let mut stmts = vec![
        Statement::let_stmt("scale", load),
        Statement::let_stmt("keys", keys),
        Statement::Expr(each),
    ];
    stmts.extend(rest);
    let mut codegen = Codegen::new(CodegenOptions::new())
        .with_imports(BTreeMap::from([(0u32, "scale".to_string())]))
        .with_esm_mode(BTreeMap::new());
    codegen.inline_bodies = std::sync::Arc::new(BTreeMap::from([(
        7u32,
        FunctionText::foreign(callback.to_string()),
    )]));
    // The callback's body: the key it leaves out, if any.
    let left_out = callback.contains("default").then(|| {
        let key = Expression::constant(Constant::String("default".to_string()));
        Statement::Expr(Expression::binary(BinaryOp::StrictNeq, var("key"), key))
    });
    let bodies = BTreeMap::from([(
        7u32,
        (vec!["key".to_string()], left_out.into_iter().collect()),
    )]);
    codegen = codegen.with_nested_facts(std::sync::Arc::new(NestedFacts::of(
        bodies.iter(),
        |_| None,
        |_| None,
    )));
    codegen.generate_esm_module(&stmts, 42, None)
}

const COPY: &str =
    "(key) => {\n  if (key !== \"default\") {\n    exports[key] = scale[key];\n  }\n}";

#[test]
fn a_module_that_only_copies_another_is_one_export_star() {
    let out = reexport_module(COPY, vec![]);
    assert!(out.contains("export * from \"scale\";"), "{out}");
    assert!(!out.contains("import"), "{out}");
}

#[test]
fn an_export_star_leaves_the_rest_of_its_module() {
    let var = |n: &str| {
        Expression::Value(crate::ir::Value::Binding(crate::ir::Binding::Variable(
            n.into(),
        )))
    };
    let out = reexport_module(
        COPY,
        vec![Statement::Expr(Expression::call(
            var("create"),
            vec![
                Expression::constant(Constant::Undefined),
                Expression::member(var("scale"), "vertical"),
            ],
        ))],
    );
    assert!(out.contains("export * from \"scale\";"), "{out}");
    assert!(
        out.contains("scale.vertical"),
        "the call was dropped: {out}"
    );
    assert!(
        out.contains("import * as scale from"),
        "scale is not bound: {out}"
    );
}

#[test]
fn a_loop_over_a_modules_keys_is_no_export_star() {
    let out = reexport_module("(key) => {\n  table[key] = {};\n}", vec![]);
    assert!(!out.contains("export *"), "{out}");
    assert!(out.contains("forEach"), "{out}");
}

// esbuild's `__toModule` marks the namespace it builds; only the mark on the
// module's own exports is boilerplate.
#[test]
fn a_marked_object_that_is_not_the_exports_is_kept() {
    let mark = |target: &str| {
        Expression::call(
            var("defineProperty"),
            vec![
                var(target),
                Expression::Value(Value::Constant(Constant::String("__esModule".into()))),
                var("yes"),
            ],
        )
    };
    let render = |target: &str| {
        let set = Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable("redux".into())),
            value: mark(target),
        };
        Codegen::new(CodegenOptions::new())
            .with_esm_mode(BTreeMap::new())
            .generate_esm_module(&[set, Statement::Expr(mark(target))], 1, None)
    };
    let text = render("copy");
    assert!(text.contains("redux = defineProperty(copy"), "{text}");
    assert_eq!(text.matches("defineProperty(copy").count(), 2, "{text}");
    assert!(!render("exports").contains("__esModule"));
}

#[test]
fn what_a_module_still_reads_from_metro_has_a_value() {
    let read = |n: &str| Expression::call(var("use"), vec![var(n)]);
    let render = |stmts: Vec<Statement>, list: Option<&str>| {
        Codegen::new(CodegenOptions::new())
            .with_esm_mode(BTreeMap::new())
            .with_dependency_list(list.map(str::to_string))
            .with_module_slot_names(
                ["dependencyMap", "importDefault"]
                    .iter()
                    .map(|s| s.to_string())
                    .collect(),
            )
            .generate_esm_module(&stmts, 1, None)
    };
    let reads = || {
        vec![
            Statement::Expr(read("dependencyMap")),
            Statement::Expr(read("importDefault")),
        ]
    };
    let text = render(reads(), Some("[4, null]"));
    assert!(text.contains("const dependencyMap = [4, null];"), "{text}");
    assert!(
        text.contains("const importDefault = globalThis.__r.importDefault;"),
        "{text}"
    );
    // Read by the module's own code alone, in no closure's slot.
    let text = Codegen::new(CodegenOptions::new())
        .with_esm_mode(BTreeMap::new())
        .with_dependency_list(Some("[null]".to_string()))
        .generate_esm_module(&reads(), 1, None);
    assert!(text.contains("const dependencyMap = [null];"), "{text}");
    // A list that could not be read stays unset rather than wrong.
    let text = render(reads(), None);
    assert!(text.contains("let dependencyMap;"), "{text}");
}

// A parameter set again, whose declaration is not on the line of its name, and `require` in a
// string: the text looks like an unbound name and a call of the loader, and the code has neither.
#[test]
fn a_module_declares_no_name_only_its_text_seems_to_need() {
    let set = |name: &str| Statement::Assign {
        target: AssignTarget::Binding(Binding::Variable(name.into())),
        value: Expression::Value(Value::Constant(Constant::Null)),
    };
    let string = Expression::Value(Value::Constant(Constant::String("require(1)".into())));
    let render = |params: Vec<String>| {
        let bodies = BTreeMap::from([(1, (params, vec![set("color")]))]);
        let facts = NestedFacts::of(bodies.iter(), |_| None, |_| None);
        let printed = FunctionText::arrow(
            false,
            "{ size = () => {\n  }, color }",
            Ok("{\n  color = null;\n}"),
        );
        let make = Expression::Function {
            id: crate::ir::FunctionId(1),
            name: None,
            is_arrow: true,
            is_async: false,
            is_generator: false,
            env: None,
        };
        Codegen::new(CodegenOptions::new())
            .with_esm_mode(BTreeMap::new())
            .with_inline_bodies(Arc::new([(1, printed)].into()))
            .with_nested_facts(Arc::new(facts))
            .generate_esm_module(
                &[Statement::Expr(Expression::call(
                    var("use"),
                    vec![make, string.clone()],
                ))],
                1,
                None,
            )
    };
    let text = render(vec!["color".to_string()]);
    assert!(text.contains("color = null;"), "{text}");
    assert!(!text.contains("let color;"), "{text}");
    assert!(!text.contains("globalThis.__r"), "{text}");
    assert!(render(Vec::new()).contains("let color;"));
}

// A module id past u32 is filed under a number of ours; what prints is the bundle's.
#[test]
fn a_wide_module_id_prints_as_the_bundle_writes_it() {
    let filed = 0xF000_0000u32;
    let wide = BTreeMap::from([(filed, 4_739_766_416i64)]);
    let codegen = Codegen::new(CodegenOptions::new()).with_wide_ids(Arc::new(wide));
    assert_eq!(
        codegen.lookup_module_name(filed, true).as_deref(),
        Some("module_4739766416")
    );
    assert_eq!(
        codegen.lookup_module_name(7, true).as_deref(),
        Some("module_7")
    );
}

#[test]
fn a_loose_parent_class_is_parenthesized() {
    let name = |n: &str| {
        Box::new(Expression::Value(Value::Binding(Binding::Variable(
            n.into(),
        ))))
    };
    let stmts = vec![Statement::Class {
        name: "X".into(),
        super_class: Some(Expression::Conditional {
            condition: name("a"),
            then_expr: name("b"),
            else_expr: name("c"),
        }),
        constructor: None,
        methods: vec![],
    }];
    let output = Codegen::new(CodegenOptions::new()).generate_statements(&stmts);
    assert!(output.contains("class X extends (a ? b : c) {"), "{output}");
}

#[test]
fn an_export_written_twice_is_exported_once() {
    use crate::ir::{AssignTarget, Constant, Expression, Value};
    let var = |n: &str| Expression::Value(Value::Binding(crate::ir::Binding::Variable(n.into())));
    let set = |object: &str, name: &str, value: Expression| Statement::Assign {
        target: AssignTarget::Member {
            object: var(object),
            property: name.into(),
            own: false,
        },
        value,
    };
    let undefined = || Expression::Value(Value::Constant(Constant::Undefined));
    let print = |stmts: &[Statement]| {
        let mut codegen = Codegen::new(CodegenOptions::new()).with_esm_mode(BTreeMap::new());
        codegen.generate_esm_module(stmts, 1, None)
    };
    // rxjs: `exports.async = exports.asyncScheduler = new …`.
    let output = print(&[
        set("exports", "async", undefined()),
        set("exports", "async", var("scheduler")),
    ]);
    assert_eq!(output.matches("export const async").count(), 1, "{output}");
    assert!(
        output.contains("export const async = scheduler;"),
        "{output}"
    );
    // realm: the class, then the namespace that takes its place.
    let output = print(&[
        set("exports", "Realm", var("first")),
        set("exports", "Realm", var("last")),
    ]);
    assert!(output.contains("exports.Realm = first;"), "{output}");
    assert!(output.contains("export const Realm = last;"), "{output}");
    assert_eq!(output.matches("export const").count(), 1, "{output}");
    // ajv: the object the placeholders are on is not the module's.
    let output = print(&[
        set("exports", "nil", undefined()),
        set("module", "exports", var("Ajv")),
    ]);
    assert!(!output.contains("nil"), "{output}");
}

#[test]
fn an_export_left_undefined_is_printed() {
    use crate::ir::{AssignTarget, Constant, Expression, Value};
    let set = |name: &str, value: Constant| Statement::Assign {
        target: AssignTarget::Member {
            object: Expression::Value(Value::Binding(crate::ir::Binding::Variable(
                "exports".into(),
            ))),
            property: name.into(),
            own: false,
        },
        value: Expression::Value(Value::Constant(value)),
    };
    // Babel sets every export to `undefined` before its value; `none` gets no other.
    let stmts = vec![
        set("some", Constant::Undefined),
        set("none", Constant::Undefined),
        set("some", Constant::Integer(3)),
        // A name no `const` can have: `const undefined_export = 4; export { … }`.
        set("undefined", Constant::Undefined),
        set("undefined", Constant::Integer(4)),
    ];
    let mut codegen = Codegen::new(CodegenOptions::new()).with_esm_mode(BTreeMap::new());
    let output = codegen.generate_esm_module(&stmts, 1, None);
    assert!(output.contains("export const some = 3;"), "{output}");
    assert!(
        output.contains("export const none = undefined;"),
        "{output}"
    );
    assert!(!output.contains("some = undefined"), "{output}");
    assert_eq!(
        output.matches("const undefined_export").count(),
        1,
        "{output}"
    );
}

// A register the naming left prints by the head's name, wherever the body has it, and a
// string or a property of that spelling stays.
#[test]
fn a_register_in_a_loop_or_catch_head_is_named_in_its_body() {
    let r = || Expression::Value(Value::Binding(Binding::Register(5)));
    let body = vec![
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(5)),
            value: Expression::member(var("r5"), "r5"),
        },
        Statement::Expr(Expression::call(
            var("use"),
            vec![r(), Expression::constant(Constant::String("r5".into()))],
        )),
    ];
    let print = |s: Statement| Codegen::new(CodegenOptions::new()).generate_statements(&[s]);
    let text = print(Statement::ForOf {
        variable: "r5".into(),
        iterable: var("list"),
        body: body.clone(),
    });
    let named = |n: &str| format!("  {n} = {n}.r5;\n  use({n}, \"r5\");\n}}\n");
    assert_eq!(
        text,
        format!("for (let item of list) {{\n{}", named("item"))
    );
    let text = print(Statement::TryCatch {
        try_body: vec![],
        catch_param: Some("r5".into()),
        catch_body: body,
        finally_body: vec![],
    });
    assert!(
        text.ends_with(&format!("catch (err) {{\n{}", named("err"))),
        "{text}"
    );
}

// What a function is, its printed form says: the statement that makes it may not know.
#[test]
fn a_literals_async_function_of_its_keys_name_is_a_method() {
    let function = |id: u32| Expression::Function {
        id: crate::ir::FunctionId(id),
        name: Some("push".into()),
        is_arrow: false,
        is_async: false,
        is_generator: false,
        env: None,
    };
    let property = |id: u32| crate::ir::ObjectProperty {
        key: crate::ir::PropertyKey::Ident("push".into()),
        value: function(id),
    };
    let bodies = BTreeMap::from([
        (
            1,
            FunctionText::function((true, false), Some("push"), "a", "{\n}"),
        ),
        (2, FunctionText::function((false, false), None, "a", "{\n}")),
    ]);
    let codegen = Codegen::new(CodegenOptions::new()).with_inline_bodies(bodies.into());
    let text = codegen.format_property(&property(1));
    assert_eq!(text, "async push(a) {\n}");
    let text = codegen.format_property(&property(2));
    assert_eq!(text, "push: function(a) {\n}");
}

// `a !== (b === c)` printed as `a !== b === c`, which compares `a !== b` with `c`.
#[test]
fn a_comparison_of_a_comparison_is_parenthesized() {
    use crate::ir::BinaryOp::{Add, StrictEq, StrictNeq};
    use crate::ir::UnaryOp::Not;
    let var = |n: &str| {
        Expression::Value(crate::ir::Value::Binding(crate::ir::Binding::Variable(
            n.into(),
        )))
    };
    let binary = |op, left, right| Expression::Binary {
        op,
        left: Box::new(left),
        right: Box::new(right),
    };
    let not = |e| Expression::Unary {
        op: Not,
        operand: Box::new(e),
    };
    let same = || binary(StrictEq, var("b"), var("c"));
    let codegen = Codegen::new(CodegenOptions::new());
    for (e, text) in [
        (not(binary(StrictEq, var("a"), same())), "a !== (b === c)"),
        (binary(StrictNeq, var("a"), same()), "a !== (b === c)"),
        (binary(StrictEq, var("a"), not(same())), "a === (b !== c)"),
        (binary(StrictEq, same(), var("a")), "(b === c) === a"),
        (not(binary(StrictEq, same(), var("a"))), "(b === c) !== a"),
        (binary(Add, not(same()), var("a")), "(b !== c) + a"),
        (not(same()), "b !== c"),
    ] {
        assert_eq!(codegen.generate_expr(&e), text);
    }
}

#[test]
fn a_literal_folded_into_an_element_is_its_attributes() {
    let prop = |key: &str, value: Expression| ObjectProperty {
        key: PropertyKey::Ident(key.into()),
        value,
    };
    let list = |n: usize| Expression::Array {
        elements: (0..n).map(|_| Some(var("x"))).collect(),
    };
    let element = |properties: Vec<ObjectProperty>| Expression::JSXElement {
        tag: Box::new(var("View")),
        attributes: vec![("...".into(), Expression::Object { properties })],
        children: vec![],
    };
    let print = |e: Expression| Codegen::new(CodegenOptions::new()).generate_expr(&e);
    assert_eq!(
        print(element(vec![
            prop("style", var("s")),
            prop("children", list(2))
        ])),
        "<View style={s}>{x}{x}</View>"
    );
    // A list of one is not its child, `key` is no prop, and `f()` runs after the children.
    assert_eq!(
        print(element(vec![prop("children", list(1))])),
        "<View>{[x]}</View>"
    );
    let call = Expression::Call {
        callee: Box::new(var("f")),
        arguments: vec![],
    };
    for kept in [
        vec![prop("key", var("k"))],
        vec![prop("children", list(2)), prop("style", call)],
    ] {
        assert!(print(element(kept)).starts_with("<View {...{"));
    }
}
