use super::*;
use crate::ir::{AssignTarget, VarKind};

#[test]
fn test_classic_jsx_element() {
    let mut expr = Expression::call(
        Expression::member(
            Expression::Value(Value::Binding(Binding::Variable("React".into()))),
            "createElement",
        ),
        vec![
            Expression::constant(Constant::String("div".to_string())),
            Expression::Object {
                properties: vec![ObjectProperty {
                    key: PropertyKey::Ident("id".to_string()),
                    value: Expression::constant(Constant::String("main".to_string())),
                }],
            },
            Expression::constant(Constant::String("Text".to_string())),
        ],
    );
    JSXReconstructor::new().visit_expression(&mut expr);
    assert!(matches!(expr, Expression::JSXElement { .. }));
}

#[test]
fn folds_assigned_props_and_keeps_the_earlier_child() {
    let tag = Expression::Value(Value::Binding(Binding::Variable("View".into())));
    let child = Expression::Value(Value::Binding(Binding::Variable("tmp3".into())));
    let stmts = vec![
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable("obj".into())),
            value: Expression::Object { properties: vec![] },
        },
        Statement::Assign {
            target: AssignTarget::Member {
                object: Expression::Value(Value::Binding(Binding::Variable("obj".into()))),
                property: "children".into(),
                own: false,
            },
            value: child,
        },
        Statement::Assign {
            target: AssignTarget::Member {
                object: Expression::Value(Value::Binding(Binding::Variable("obj".into()))),
                property: "children".into(),
                own: false,
            },
            value: Expression::call(
                Expression::Value(Value::Binding(Binding::Variable("jsx".into()))),
                vec![tag, Expression::Object { properties: vec![] }],
            ),
        },
        Statement::Return(Some(Expression::call(
            Expression::Value(Value::Binding(Binding::Variable("jsx".into()))),
            vec![
                Expression::Value(Value::Binding(Binding::Variable("Provider".into()))),
                Expression::Value(Value::Binding(Binding::Variable("obj".into()))),
            ],
        ))),
    ];
    let out = reconstruct_jsx(stmts, &|_| true);
    // The prop assigns fold into the literal, the overwrite is dropped, and
    // the object definition goes with the call that absorbed it.
    assert_eq!(out.len(), 1, "prop assigns folded, definition consumed");
    match &out[0] {
        Statement::Return(Some(Expression::JSXElement { children, .. })) => {
            assert!(!children.is_empty(), "the earlier child is kept");
        }
        other => panic!("expected jsx return, got {other:?}"),
    }
}

#[test]
fn resolves_props_variable_one_hop() {
    let stmts = vec![
        Statement::Let {
            name: "p".into(),
            value: Expression::Object {
                properties: vec![ObjectProperty {
                    key: PropertyKey::Ident("id".into()),
                    value: Expression::constant(Constant::String("x".into())),
                }],
            },
            kind: VarKind::Let,
        },
        Statement::Expr(Expression::call(
            Expression::Value(Value::Binding(Binding::Variable("_jsx".into()))),
            vec![
                Expression::constant(Constant::String("div".into())),
                Expression::Value(Value::Binding(Binding::Variable("p".into()))),
            ],
        )),
    ];
    let out = reconstruct_jsx(stmts, &|_| true);
    assert_eq!(out.len(), 1, "the props definition is consumed by the call");
    match &out[0] {
        Statement::Expr(Expression::JSXElement {
            tag, attributes, ..
        }) => {
            assert_eq!(tag.jsx_tag_text().unwrap(), "div");
            assert!(attributes.iter().any(|(k, _)| k == "id"));
        }
        other => panic!("expected jsx expr, got {other:?}"),
    }
}

#[test]
fn test_modern_key_third_arg() {
    let mut expr = Expression::call(
        Expression::Value(Value::Binding(Binding::Variable("_jsx".into()))),
        vec![
            Expression::Value(Value::Binding(Binding::Variable("Foo".into()))),
            Expression::Object {
                properties: vec![ObjectProperty {
                    key: PropertyKey::Ident("title".into()),
                    value: Expression::constant(Constant::String("x".into())),
                }],
            },
            Expression::Value(Value::Binding(Binding::Variable("k".into()))),
        ],
    );
    JSXReconstructor::new().visit_expression(&mut expr);
    match expr {
        Expression::JSXElement { attributes, .. } => {
            assert!(attributes.iter().any(|(k, _)| k == "key"));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn test_fragment_empty_tag() {
    let mut expr = Expression::call(
        Expression::Value(Value::Binding(Binding::Variable("jsxs".into()))),
        vec![
            Expression::Value(Value::Binding(Binding::Variable("_Fragment".into()))),
            Expression::Object {
                properties: vec![ObjectProperty {
                    key: PropertyKey::Ident("children".into()),
                    value: Expression::Array {
                        elements: vec![Some(Expression::Value(Value::Binding(Binding::Variable(
                            "a".into(),
                        ))))],
                    },
                }],
            },
        ],
    );
    JSXReconstructor::new().visit_expression(&mut expr);
    match expr {
        Expression::JSXElement { tag, children, .. } => {
            assert_eq!(tag.jsx_tag_text().unwrap(), "");
            assert_eq!(children.len(), 1);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn test_modern_jsx_member_factory() {
    let mut expr = Expression::call(
        Expression::member(
            Expression::Value(Value::Binding(Binding::Variable("jsxProd".into()))),
            "jsxs",
        ),
        vec![
            Expression::constant(Constant::String("ul".into())),
            Expression::Object {
                properties: vec![
                    ObjectProperty {
                        key: PropertyKey::Ident("className".into()),
                        value: Expression::constant(Constant::String("x".into())),
                    },
                    ObjectProperty {
                        key: PropertyKey::Ident("children".into()),
                        value: Expression::Array {
                            elements: vec![
                                Some(Expression::Value(Value::Binding(Binding::Variable(
                                    "a".into(),
                                )))),
                                Some(Expression::Value(Value::Binding(Binding::Variable(
                                    "b".into(),
                                )))),
                            ],
                        },
                    },
                ],
            },
        ],
    );
    JSXReconstructor::new().visit_expression(&mut expr);
    match expr {
        Expression::JSXElement {
            tag,
            attributes,
            children,
        } => {
            assert_eq!(tag.jsx_tag_text().unwrap(), "ul");
            assert_eq!(attributes.len(), 1);
            assert_eq!(children.len(), 2);
        }
        other => panic!("{other:?}"),
    }
}

// Issue #24: a props object holding an element built from itself. Expanding
// it inside its own copy never ended and overflowed the stack; the expansion
// stops at the cycle and keeps the reference there.
#[test]
fn props_substitution_stops_at_a_direct_cycle() {
    let create_element = |props: Expression| {
        Expression::call(
            Expression::member(
                Expression::Value(Value::Binding(Binding::Variable("React".into()))),
                "createElement",
            ),
            vec![
                Expression::Value(Value::Binding(Binding::Variable("View".into()))),
                props,
            ],
        )
    };
    let props_ref = || Expression::Value(Value::Binding(Binding::Variable("props".into())));
    let stmts = vec![
        Statement::Let {
            name: "props".into(),
            value: Expression::Object { properties: vec![] },
            kind: VarKind::Let,
        },
        Statement::Assign {
            target: AssignTarget::Member {
                object: props_ref(),
                property: "children".into(),
                own: false,
            },
            value: create_element(props_ref()),
        },
        Statement::Return(Some(create_element(props_ref()))),
    ];
    let out = reconstruct_jsx(stmts, &|_| true);
    let text = format!("{out:?}");
    assert!(
        text.contains("props"),
        "the recursive edge stays a reference: {text}"
    );
}

// `p = { a: jsx(Inner, p) }` (object folding leaves this shape, the inner `p`
// being the pre-assignment value) used to expand into itself forever.
#[test]
fn self_referential_props_binding_terminates() {
    let jsx_call = |tag: &str, props: Expression| {
        Expression::call(
            Expression::member(
                Expression::Value(Value::Binding(Binding::Variable("_r".into()))),
                "jsx",
            ),
            vec![
                Expression::Value(Value::Binding(Binding::Variable(tag.into()))),
                props,
            ],
        )
    };
    let stmts = vec![
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable("p".into())),
            value: Expression::Object {
                properties: vec![ObjectProperty {
                    key: PropertyKey::Ident("accessory".into()),
                    value: jsx_call(
                        "Inner",
                        Expression::Value(Value::Binding(Binding::Variable("p".into()))),
                    ),
                }],
            },
        },
        Statement::Return(Some(jsx_call(
            "Outer",
            Expression::Value(Value::Binding(Binding::Variable("p".into()))),
        ))),
    ];
    let out = reconstruct_jsx(stmts, &|_| true);
    match &out[1] {
        Statement::Return(Some(Expression::JSXElement {
            tag, attributes, ..
        })) => {
            assert_eq!(tag.jsx_tag_text().unwrap(), "Outer");
            assert!(attributes.iter().any(|(k, _)| k == "accessory"));
        }
        other => panic!("expected jsx return, got {other:?}"),
    }
}

// A property write after the literal makes the recorded object stale, so it
// must not be substituted as it was (that would drop `p.b`). The fold phase
// absorbs a straight-line write into the literal first, so either way the
// element must never carry `a` without `b`.
#[test]
fn property_write_invalidates_recorded_props() {
    let stmts = vec![
        Statement::Let {
            name: "p".into(),
            value: Expression::Object {
                properties: vec![ObjectProperty {
                    key: PropertyKey::Ident("a".into()),
                    value: Expression::constant(Constant::String("x".into())),
                }],
            },
            kind: VarKind::Let,
        },
        Statement::Assign {
            target: AssignTarget::Member {
                object: Expression::Value(Value::Binding(Binding::Variable("p".into()))),
                property: "b".into(),
                own: false,
            },
            value: Expression::constant(Constant::String("y".into())),
        },
        Statement::Expr(Expression::call(
            Expression::Value(Value::Binding(Binding::Variable("_jsx".into()))),
            vec![
                Expression::constant(Constant::String("div".into())),
                Expression::Value(Value::Binding(Binding::Variable("p".into()))),
            ],
        )),
    ];
    let out = reconstruct_jsx(stmts, &|_| true);
    match out.last() {
        Some(Statement::Expr(Expression::JSXElement { attributes, .. })) => {
            let has = |key: &str| attributes.iter().any(|(k, _)| k == key);
            assert!(
                !has("a") || has("b"),
                "stale literal was inlined, dropping p.b: {attributes:?}"
            );
        }
        other => panic!("expected jsx expr, got {other:?}"),
    }
}

// A write inside a nested block is invisible to this scope's map (nested
// bodies resolve in a fresh scope), so it has to invalidate conservatively.
#[test]
fn nested_block_write_invalidates_recorded_props() {
    let props_literal = || Expression::Object {
        properties: vec![ObjectProperty {
            key: PropertyKey::Ident("a".into()),
            value: Expression::constant(Constant::String("x".into())),
        }],
    };
    let jsx_p = || {
        Statement::Expr(Expression::call(
            Expression::Value(Value::Binding(Binding::Variable("_jsx".into()))),
            vec![
                Expression::constant(Constant::String("div".into())),
                Expression::Value(Value::Binding(Binding::Variable("p".into()))),
            ],
        ))
    };
    let write = |target: AssignTarget| Statement::Assign {
        target,
        value: Expression::constant(Constant::String("y".into())),
    };
    let nested_writes = [
        // if (c) { p.b = "y"; }
        write(AssignTarget::Member {
            object: Expression::Value(Value::Binding(Binding::Variable("p".into()))),
            property: "b".into(),
            own: false,
        }),
        // if (c) { p = "y"; }
        write(AssignTarget::Binding(Binding::Variable("p".into()))),
        // if (c) { p.a.deep = "y"; }
        write(AssignTarget::Member {
            object: Expression::member(
                Expression::Value(Value::Binding(Binding::Variable("p".into()))),
                "a",
            ),
            property: "deep".into(),
            own: false,
        }),
    ];

    for inner in nested_writes {
        let stmts = vec![
            Statement::Let {
                name: "p".into(),
                value: props_literal(),
                kind: VarKind::Let,
            },
            Statement::If {
                condition: Expression::Value(Value::Binding(Binding::Variable("c".into()))),
                then_body: vec![inner.clone()],
                else_body: vec![],
            },
            jsx_p(),
        ];
        let out = reconstruct_jsx(stmts, &|_| true);
        match &out[2] {
            Statement::Expr(Expression::JSXElement { attributes, .. }) => {
                assert!(
                    attributes.iter().all(|(k, _)| k != "a"),
                    "stale literal inlined despite nested write {inner:?}: {attributes:?}"
                );
            }
            other => panic!("expected jsx expr, got {other:?}"),
        }
    }

    // Without any write the one-hop resolution still applies.
    let out = reconstruct_jsx(
        vec![
            Statement::Let {
                name: "p".into(),
                value: props_literal(),
                kind: VarKind::Let,
            },
            Statement::If {
                condition: Expression::Value(Value::Binding(Binding::Variable("c".into()))),
                then_body: vec![Statement::Break(None)],
                else_body: vec![],
            },
            jsx_p(),
        ],
        &|_| true,
    );
    // `p` feeds only the call, so its definition is consumed and dropped.
    assert_eq!(out.len(), 2, "the props definition is consumed by the call");
    match &out[1] {
        Statement::Expr(Expression::JSXElement { attributes, .. }) => {
            assert!(attributes.iter().any(|(k, _)| k == "a"));
        }
        other => panic!("expected jsx expr, got {other:?}"),
    }
}

// A tag is printed like any other reference to its variable: a slot named
// after its module (`react-native`) is bound as `react_native`.
#[test]
fn a_variable_tag_is_sanitised_like_its_binding() {
    let var = |n: &str| Expression::Value(Value::Binding(Binding::Variable(n.into())));
    let jsx = |tag| {
        let mut e = Expression::call(
            Expression::member(var("React"), "createElement"),
            vec![tag, Expression::constant(Constant::Null)],
        );
        JSXReconstructor::new().visit_expression(&mut e);
        match e {
            Expression::JSXElement { tag, .. } => tag.jsx_tag_text().unwrap(),
            other => panic!("expected JSX, got {other:?}"),
        }
    };
    assert_eq!(
        jsx(Expression::member(var("react-native"), "View")),
        "react_native.View"
    );
    assert_eq!(
        jsx(Expression::constant(Constant::String("my-element".into()))),
        "my-element"
    );
}

// A lowercase variable tag would be an intrinsic element, the string: the
// call stays a call. A keyed Fragment names itself; `<>` takes no attributes.
#[test]
fn a_lowercase_variable_stays_a_call_and_a_keyed_fragment_keeps_its_name() {
    let var = |n: &str| Expression::Value(Value::Binding(Binding::Variable(n.into())));
    let convert = |args: Vec<Expression>| {
        let mut e = Expression::call(Expression::member(var("jsxRuntime"), "jsx"), args);
        JSXReconstructor::new().visit_expression(&mut e);
        e
    };
    let props = || Expression::Object { properties: vec![] };
    let call = convert(vec![var("closure_0"), props()]);
    assert!(matches!(call, Expression::Call { .. }), "{call:?}");
    let call = convert(vec![var("react-native"), props()]);
    assert!(matches!(call, Expression::Call { .. }), "{call:?}");
    match convert(vec![var("_Fragment"), props(), var("k")]) {
        Expression::JSXElement {
            tag, attributes, ..
        } => {
            assert_eq!(tag.jsx_tag_text().unwrap(), "_Fragment");
            assert_eq!(attributes[0].0, "key");
        }
        other => panic!("expected JSX, got {other:?}"),
    }
    match convert(vec![var("_Fragment"), props()]) {
        Expression::JSXElement { tag, .. } => assert_eq!(tag.jsx_tag_text().unwrap(), ""),
        other => panic!("expected JSX, got {other:?}"),
    }
}

#[test]
fn document_create_element_stays_a_call() {
    let document = Expression::member(Expression::Value(Value::Global), "document");
    for args in [
        vec![Expression::constant(Constant::String("style".into()))],
        vec![
            Expression::constant(Constant::String("div".into())),
            Expression::constant(Constant::Null),
        ],
    ] {
        let mut expr =
            Expression::call(Expression::member(document.clone(), "createElement"), args);
        JSXReconstructor::new().visit_expression(&mut expr);
        assert!(matches!(expr, Expression::Call { .. }), "lowered: {expr}");
    }
}

#[test]
fn a_store_reading_a_later_assignment_is_not_folded_up() {
    // `obj = { value: null }; p = globalThis.Promise; obj.value = p.resolve(x)`:
    // folded, the literal read `p` before it was assigned.
    let v = |n: &str| Expression::Value(Value::Binding(Binding::Variable(n.into())));
    let stmts = vec![
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable("obj".into())),
            value: Expression::Object {
                properties: vec![ObjectProperty {
                    key: PropertyKey::Ident("value".to_string()),
                    value: Expression::constant(Constant::Null),
                }],
            },
        },
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable("p".into())),
            value: Expression::member(v("globalThis"), "Promise"),
        },
        Statement::Assign {
            target: AssignTarget::Member {
                object: v("obj"),
                property: "value".into(),
                own: false,
            },
            value: Expression::call(Expression::member(v("p"), "resolve"), vec![v("x")]),
        },
    ];
    let out = fold::fold_prop_assignments(stmts, &|_| true);
    assert_eq!(out.len(), 3, "the store stays after `p = …`: {out:?}");
}

// A pass that counts reads has to see the tag, or the definition of `x` in
// `x = mod; <x.Row />` looks dead.
#[test]
fn a_tag_is_a_read_of_its_variable() {
    let var = |n: &str| Expression::Value(Value::Binding(Binding::Variable(n.into())));
    let mut e = Expression::call(
        Expression::member(var("Fragment"), "jsx"),
        vec![
            Expression::member(var("x"), "Row"),
            Expression::Object { properties: vec![] },
        ],
    );
    JSXReconstructor::new().visit_expression(&mut e);
    assert!(matches!(e, Expression::JSXElement { .. }));
    let mut uses = std::collections::BTreeMap::new();
    props::collect_variable_uses(&[Statement::Expr(e)], &mut uses);
    assert_eq!(uses.get("x"), Some(&vec![None]));
}

// A local `Fragment` beside a captured one is numbered; an outer variable that
// the app itself calls `Fragment2` is a component of its own.
#[test]
fn a_numbered_local_fragment_prints_without_a_name() {
    let tag_of = |slot| {
        let tag = crate::ir::Var {
            name: "Fragment2".into(),
            slot,
            local: None,
        };
        let var = |v| Expression::Value(Value::Binding(Binding::Variable(v)));
        let mut e = Expression::call(
            var("jsx".into()),
            vec![var(tag), Expression::Object { properties: vec![] }],
        );
        JSXReconstructor::new().visit_expression(&mut e);
        let Expression::JSXElement { tag, .. } = e else {
            panic!("not an element: {e:?}");
        };
        matches!(*tag, Expression::Value(Value::Constant(Constant::String(s))) if s.is_empty())
    };
    assert!(tag_of(None));
    assert!(!tag_of(Some(crate::ir::SlotRef { owner: 1, slot: 0 })));
}

// `n = {}`, a call that can see `n` (a closure capturing it is created, or it is
// passed along), then `n.default = m`: the store stays after the call, which
// may add keys first (`_interopRequireWildcard`'s `forEach`).
#[test]
fn a_store_does_not_move_above_a_call_that_sees_the_object() {
    let var = |n: &str| Expression::Value(Value::Binding(Binding::Variable(n.into())));
    let stmts = |middle: Statement| {
        vec![
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable("n".into())),
                value: Expression::Object { properties: vec![] },
            },
            middle,
            Statement::Assign {
                target: AssignTarget::Member {
                    object: var("n"),
                    property: "default".into(),
                    own: false,
                },
                value: var("m"),
            },
        ]
    };
    let sees = Statement::Expr(Expression::call(var("copy"), vec![var("n")]));
    assert_eq!(fold::fold_prop_assignments(stmts(sees), &|_| true).len(), 3);
    // A call that cannot reach `n` does not stop the fold.
    let blind = Statement::Expr(Expression::call(var("log"), vec![var("m")]));
    let out = fold::fold_prop_assignments(stmts(blind), &|_| true);
    assert_eq!(out.len(), 2, "{out:?}");
}

// `o = {}; o[k] = a; o.x = b`: `x` is added after `k`, so it stays a store.
#[test]
fn a_store_does_not_move_above_a_computed_one() {
    let var = |n: &str| Expression::Value(Value::Binding(Binding::Variable(n.into())));
    let stmts = vec![
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable("o".into())),
            value: Expression::Object { properties: vec![] },
        },
        Statement::Assign {
            target: AssignTarget::Index {
                object: var("o"),
                key: var("k"),
            },
            value: var("a"),
        },
        Statement::Assign {
            target: AssignTarget::Member {
                object: var("o"),
                property: "x".into(),
                own: false,
            },
            value: var("b"),
        },
    ];
    assert_eq!(fold::fold_prop_assignments(stmts.clone(), &|_| true), stmts);
}

// `obj = { children: null }; obj.children = jsx(Icon, {})`: the null is a
// placeholder of the literal, and the element is the child.
#[test]
fn an_element_fills_a_null_placeholder() {
    let var = |n: &str| Expression::Value(Value::Binding(Binding::Variable(n.into())));
    let element = Expression::call(
        var("jsx"),
        vec![var("Icon"), Expression::Object { properties: vec![] }],
    );
    let out = fold::fold_prop_assignments(
        vec![
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable("obj".into())),
                value: Expression::Object {
                    properties: vec![crate::ir::ObjectProperty {
                        key: PropertyKey::Ident("children".into()),
                        value: Expression::Value(Value::Constant(crate::ir::Constant::Null)),
                    }],
                },
            },
            Statement::Assign {
                target: AssignTarget::Member {
                    object: var("obj"),
                    property: "children".into(),
                    own: false,
                },
                value: element.clone(),
            },
        ],
        &|_| true,
    );
    let [Statement::Assign {
        value: Expression::Object { properties },
        ..
    }] = out.as_slice()
    else {
        panic!("{out:?}");
    };
    assert_eq!(properties[0].value, element);
}

// `obj = { children: "first" }; obj.children = jsx(View, {})`: the later value
// is the one the element gets, in the fold and of a literal that has both.
#[test]
fn the_later_children_are_the_elements() {
    let var = |n: &str| Expression::Value(Value::Binding(Binding::Variable(n.into())));
    let children = |value: Expression| crate::ir::ObjectProperty {
        key: PropertyKey::Ident("children".into()),
        value,
    };
    let element = Expression::call(
        var("jsx"),
        vec![var("View"), Expression::Object { properties: vec![] }],
    );
    let out = fold::fold_prop_assignments(
        vec![
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable("obj".into())),
                value: Expression::Object {
                    properties: vec![children(var("first"))],
                },
            },
            Statement::Assign {
                target: AssignTarget::Member {
                    object: var("obj"),
                    property: "children".into(),
                    own: false,
                },
                value: element.clone(),
            },
        ],
        &|_| true,
    );
    let [Statement::Assign {
        value: Expression::Object { properties },
        ..
    }] = out.as_slice()
    else {
        panic!("{out:?}");
    };
    assert_eq!(properties, &vec![children(element)]);

    let outer = |first: Expression| {
        let properties = vec![children(first), children(var("later"))];
        build_jsx_element(
            &var("jsx"),
            &[var("Outer"), Expression::Object { properties }],
        )
    };
    let Some(Expression::JSXElement { children, .. }) = outer(var("first")) else {
        panic!("no element");
    };
    assert_eq!(children, vec![var("later")]);
    assert!(outer(Expression::call(var("make"), vec![])).is_none());
}

// obj = { a: 1 }; <call>; return jsx("Inner", obj)
#[test]
fn props_a_call_may_have_changed_stay_a_variable() {
    let var = |n: &str| Expression::Value(Value::Binding(Binding::Variable(n.into())));
    let resolved = |call: Expression| {
        let stmts = vec![
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable("obj".into())),
                value: Expression::Object {
                    properties: vec![ObjectProperty {
                        key: PropertyKey::Ident("a".to_string()),
                        value: Expression::constant(Constant::Integer(1)),
                    }],
                },
            },
            Statement::Expr(call),
            Statement::Return(Some(Expression::call(
                var("jsx"),
                vec![var("Inner"), var("obj")],
            ))),
        ];
        let out = super::props::resolve_prop_object_vars(stmts);
        !out.last().unwrap().to_string().contains("obj")
    };
    let assign = || Expression::member(var("Object"), "assign");
    assert!(!resolved(Expression::call(
        assign(),
        vec![var("obj"), var("props")]
    )));
    assert!(!resolved(Expression::call(var("fill"), vec![var("obj")])));
    assert!(!resolved(Expression::call(
        Expression::member(var("obj"), "set"),
        vec![]
    )));
    // Read by these, and by no other.
    assert!(resolved(Expression::call(
        assign(),
        vec![var("other"), var("obj")]
    )));
    assert!(resolved(Expression::call(
        var("jsx"),
        vec![var("Outer"), var("obj")]
    )));
    assert!(resolved(Expression::call(var("log"), vec![var("other")])));
}

// obj = { user: item.user, cutout: obj }; return jsx("Image", obj): the `obj`
// inside is a captured one, so the definition goes with its one read.
#[test]
fn props_named_like_a_value_inside_them_are_not_left_behind() {
    let var = |n: &str| Expression::Value(Value::Binding(Binding::Variable(n.into())));
    let property = |name: &str, value: Expression| ObjectProperty {
        key: PropertyKey::Ident(name.to_string()),
        value,
    };
    let mut slot = crate::ir::Var::free("obj".to_string());
    slot.slot = Some(crate::ir::SlotRef { owner: 1, slot: 23 });
    let captured = Expression::Value(Value::Binding(Binding::Variable(slot)));
    let definition = Statement::Assign {
        target: AssignTarget::Binding(Binding::Variable("obj".into())),
        value: Expression::Object {
            properties: vec![
                property("user", Expression::member(var("item"), "user")),
                property("cutout", captured.clone()),
            ],
        },
    };
    let element = || Expression::call(var("jsx"), vec![var("Image"), var("obj")]);
    let once = vec![definition.clone(), Statement::Return(Some(element()))];
    let out = super::props::resolve_prop_object_vars(once);
    assert_eq!(out.len(), 1, "{out:?}");
    // Read again after the call: it stays.
    let twice = vec![
        definition,
        Statement::Expr(element()),
        Statement::Return(Some(var("obj"))),
    ];
    assert_eq!(super::props::resolve_prop_object_vars(twice).len(), 3);
}

// tmp = obj[k]; obj = { size: "xs", label: f(k) }; return jsx(tmp, obj): the `obj`
// indexed first is a captured one. Counted as a read of the props, it left them
// behind, and `f` ran twice.
#[test]
fn props_named_like_a_captured_variable_are_not_left_behind() {
    let var = |n: &str| Expression::Value(Value::Binding(Binding::Variable(n.into())));
    let mut slot = crate::ir::Var::free("obj".to_string());
    slot.slot = Some(crate::ir::SlotRef { owner: 1, slot: 5 });
    let captured = Expression::Value(Value::Binding(Binding::Variable(slot)));
    let assign = |name: &str, value: Expression| Statement::Assign {
        target: AssignTarget::Binding(Binding::Variable(name.into())),
        value,
    };
    let definition = assign(
        "obj",
        Expression::Object {
            properties: vec![ObjectProperty {
                key: PropertyKey::Ident("label".to_string()),
                value: Expression::call(var("f"), vec![var("k")]),
            }],
        },
    );
    let element = |props: Expression| {
        Statement::Return(Some(Expression::call(var("jsx"), vec![var("tmp"), props])))
    };
    let table = assign("tmp", Expression::member(captured.clone(), "k"));
    let out = super::props::resolve_prop_object_vars(vec![
        table,
        definition.clone(),
        element(var("obj")),
    ]);
    assert_eq!(out.len(), 2, "{out:?}");
    // The captured one handed over as props is not the object defined here.
    let given = vec![definition, element(captured)];
    assert_eq!(super::props::resolve_prop_object_vars(given.clone()), given);
}
