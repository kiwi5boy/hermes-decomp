use super::*;
use crate::ir::{Constant, VarKind};

fn null() -> Expression {
    Expression::Value(Value::Constant(Constant::Null))
}

fn themes(prop: &str) -> Expression {
    Expression::Member {
        object: Box::new(Expression::Value(Value::Binding(Binding::Variable(
            "Themes".into(),
        )))),
        property: PropertyKey::Ident(prop.into()),
        optional: false,
    }
}

fn index_assign(name: &str, slot: i32, value: Expression) -> Statement {
    Statement::Assign {
        target: AssignTarget::Index {
            object: Expression::Value(Value::Binding(Binding::Variable(name.into()))),
            key: Expression::Value(Value::Constant(Constant::Integer(slot))),
        },
        value,
    }
}

#[test]
fn folds_named_let_slot_fills() {
    let mut stmts = vec![
        Statement::Let {
            name: "obj".into(),
            value: Expression::Object {
                properties: vec![
                    ObjectProperty {
                        key: PropertyKey::Ident("default".into()),
                        value: null(),
                    },
                    ObjectProperty {
                        key: PropertyKey::Ident("active".into()),
                        value: null(),
                    },
                ],
            },
            kind: VarKind::Let,
        },
        index_assign("obj", 0, themes("DEFAULT")),
        index_assign("obj", 1, themes("ACTIVE")),
    ];
    fold_slot_index_fills(&mut stmts, &|_| false);
    assert_eq!(stmts.len(), 1, "fills should be consumed: {stmts:?}");
    match &stmts[0] {
        Statement::Let {
            value: Expression::Object { properties },
            ..
        } => {
            assert!(matches!(&properties[0].value, Expression::Member { .. }));
            assert!(matches!(&properties[1].value, Expression::Member { .. }));
        }
        other => panic!("expected folded Let object, got {other:?}"),
    }
}

#[test]
fn folds_named_member_placeholder_assigns() {
    let mut stmts = vec![
        Statement::Let {
            name: "obj1".into(),
            value: Expression::Object {
                properties: vec![
                    ObjectProperty {
                        key: PropertyKey::Ident("url".into()),
                        value: Expression::Value(Value::Binding(Binding::Variable("URL".into()))),
                    },
                    ObjectProperty {
                        key: PropertyKey::Ident("body".into()),
                        value: null(),
                    },
                ],
            },
            kind: VarKind::Let,
        },
        Statement::Assign {
            target: AssignTarget::Member {
                object: Expression::Value(Value::Binding(Binding::Variable("obj1".into()))),
                property: "body".into(),
                own: false,
            },
            value: Expression::Object {
                properties: vec![ObjectProperty {
                    key: PropertyKey::Ident("login".into()),
                    value: Expression::Value(Value::Binding(Binding::Variable("user".into()))),
                }],
            },
        },
    ];
    fold_slot_index_fills(&mut stmts, &|_| false);
    assert_eq!(stmts.len(), 1, "member fill should be consumed: {stmts:?}");
    match &stmts[0] {
        Statement::Let {
            value: Expression::Object { properties },
            ..
        } => {
            assert!(
                matches!(&properties[1].value, Expression::Object { .. }),
                "body should be the login object: {:?}",
                properties[1].value
            );
        }
        other => panic!("expected folded object, got {other:?}"),
    }
}

#[test]
fn does_not_fold_forward_referenced_value() {
    // `obj = {a: null, b: null}; config = {...}; obj[0] = config; obj[1] = Themes.ACTIVE`.
    // Slot 0's value `config` is defined AFTER the object, so folding it into the
    // literal would read it before it exists (and drops it downstream). It must stay
    // a separate fill, while slot 1 (a clean member value) still folds.
    let mut stmts = vec![
        Statement::Let {
            name: "obj".into(),
            value: Expression::Object {
                properties: vec![
                    ObjectProperty {
                        key: PropertyKey::Ident("a".into()),
                        value: null(),
                    },
                    ObjectProperty {
                        key: PropertyKey::Ident("b".into()),
                        value: null(),
                    },
                ],
            },
            kind: VarKind::Let,
        },
        Statement::Let {
            name: "config".into(),
            value: Expression::Object {
                properties: vec![ObjectProperty {
                    key: PropertyKey::Ident("k".into()),
                    value: Expression::Value(Value::Constant(Constant::Integer(1))),
                }],
            },
            kind: VarKind::Let,
        },
        index_assign(
            "obj",
            0,
            Expression::Value(Value::Binding(Binding::Variable("config".into()))),
        ),
        index_assign("obj", 1, themes("ACTIVE")),
    ];
    fold_slot_index_fills(&mut stmts, &|_| false);
    // The forward-ref fill for slot 0 stays (as `obj.a = config`, not hoisted);
    // the config def stays; slot 1 folds into the literal.
    let has_forward_fill = stmts.iter().any(|s| {
        matches!(
            s,
            Statement::Assign {
                target: AssignTarget::Member { property, .. },
                value: Expression::Value(Value::Binding(Binding::Variable(v))),
            } if property == "a" && v == "config"
        )
    });
    assert!(
        has_forward_fill,
        "forward-ref fill must be preserved: {stmts:?}"
    );
    let obj = stmts
        .iter()
        .find_map(|s| match s {
            Statement::Let {
                name,
                value: Expression::Object { properties },
                ..
            } if name == "obj" => Some(properties),
            _ => None,
        })
        .expect("obj literal present");
    assert!(
        matches!(
            &obj[0].value,
            Expression::Value(Value::Constant(Constant::Null))
        ),
        "slot 0 stays placeholder"
    );
    assert!(
        matches!(&obj[1].value, Expression::Member { .. }),
        "slot 1 clean value folds"
    );
}

#[test]
fn does_not_fold_slot_fills_inside_switch() {
    // Nested folding is intentionally off: it rewrote generator `{value,done}`
    // objects and left raw v98 state machines in the dump.
    let inner = vec![
        Statement::Let {
            name: "obj".into(),
            value: Expression::Object {
                properties: vec![
                    ObjectProperty {
                        key: PropertyKey::Ident("notif_type".into()),
                        value: null(),
                    },
                    ObjectProperty {
                        key: PropertyKey::Ident("guild_id".into()),
                        value: null(),
                    },
                ],
            },
            kind: VarKind::Let,
        },
        index_assign(
            "obj",
            0,
            Expression::Value(Value::Binding(Binding::Variable("type".into()))),
        ),
        index_assign(
            "obj",
            1,
            Expression::Value(Value::Binding(Binding::Variable("guild_id".into()))),
        ),
    ];
    let mut stmts = vec![Statement::Switch {
        discriminant: Expression::Value(Value::Binding(Binding::Variable("type".into()))),
        cases: vec![(
            Expression::Value(Value::Constant(Constant::String("MESSAGE_CREATE".into()))),
            inner.clone(),
        )],
        default: None,
    }];
    fold_slot_index_fills(&mut stmts, &|_| false);
    match &stmts[0] {
        Statement::Switch { cases, .. } => {
            assert_eq!(
                cases[0].1.len(),
                3,
                "nested fills must stay: {:?}",
                cases[0].1
            );
        }
        other => panic!("expected switch, got {other:?}"),
    }
}

#[test]
fn rewrites_forward_ref_slot_index_to_named_member() {
    // `user_id` is defined after the literal, so the fill cannot be hoisted,
    // but `obj[1]` is still slot 1 of a named-key shape and must render as
    // `obj.guild_id`.
    let mut stmts = vec![
        Statement::Let {
            name: "obj".into(),
            value: Expression::Object {
                properties: vec![
                    ObjectProperty {
                        key: PropertyKey::Ident("notif_type".into()),
                        value: null(),
                    },
                    ObjectProperty {
                        key: PropertyKey::Ident("guild_id".into()),
                        value: null(),
                    },
                ],
            },
            kind: VarKind::Let,
        },
        Statement::Let {
            name: "user_id".into(),
            value: Expression::Value(Value::Binding(Binding::Variable("type".into()))),
            kind: VarKind::Let,
        },
        index_assign(
            "obj",
            1,
            Expression::Value(Value::Binding(Binding::Variable("user_id".into()))),
        ),
    ];
    fold_slot_index_fills(&mut stmts, &|_| false);
    assert_eq!(stmts.len(), 3, "forward-ref fill stays: {stmts:?}");
    match &stmts[2] {
        Statement::Assign {
            target: AssignTarget::Member { property, .. },
            ..
        } if property == "guild_id" => {}
        other => panic!("expected obj.guild_id = user_id, got {other:?}"),
    }
}

#[test]
fn does_not_fold_non_placeholder_numeric_key() {
    let mut stmts = vec![
        Statement::Let {
            name: "obj".into(),
            value: Expression::Object {
                properties: vec![ObjectProperty {
                    key: PropertyKey::Ident("a".into()),
                    value: Expression::Value(Value::Constant(Constant::Integer(1))),
                }],
            },
            kind: VarKind::Let,
        },
        index_assign("obj", 0, themes("DEFAULT")),
    ];
    fold_slot_index_fills(&mut stmts, &|_| false);
    assert_eq!(stmts.len(), 2, "non-placeholder must stay: {stmts:?}");
}

fn closure(id: u32) -> Expression {
    Expression::Function {
        id: crate::ir::FunctionId(id),
        name: None,
        is_arrow: true,
        is_async: false,
        is_generator: false,
        env: None,
    }
}

fn stamped_let(name: &str, slot: u32, value: Expression) -> Statement {
    Statement::Let {
        name: crate::ir::Var {
            name: name.into(),
            slot: Some(crate::ir::SlotRef { owner: 0, slot }),
            local: None,
        },
        value,
        kind: VarKind::Const,
    }
}

fn two_placeholders() -> Statement {
    Statement::Let {
        name: "obj".into(),
        value: Expression::Object {
            properties: ["a", "b"]
                .iter()
                .map(|k| ObjectProperty {
                    key: PropertyKey::Ident((*k).into()),
                    value: null(),
                })
                .collect(),
        },
        kind: VarKind::Const,
    }
}

// An inlined factory's copies: each store fills a slot its closure captures.
// The literal moves below the stores rather than its closures above them.
#[test]
fn a_literal_of_closures_moves_below_the_stores_they_capture() {
    let s = |v: &str| Expression::Value(Value::Constant(Constant::String(v.into())));
    let mut stmts = vec![
        two_placeholders(),
        stamped_let("tagA", 0, s("A")),
        index_assign("obj", 0, closure(1)),
        stamped_let("tagB", 1, s("B")),
        index_assign("obj", 1, closure(1)),
    ];
    fold_slot_index_fills(&mut stmts, &|_| false);
    assert_eq!(stmts.len(), 3, "{stmts:?}");
    assert!(matches!(&stmts[0], Statement::Let { name, .. } if name.name == "tagA"));
    assert!(matches!(&stmts[1], Statement::Let { name, .. } if name.name == "tagB"));
    match &stmts[2] {
        Statement::Let {
            value: Expression::Object { properties },
            ..
        } => assert!(properties
            .iter()
            .all(|p| matches!(p.value, Expression::Function { .. }))),
        other => panic!("expected the folded literal last, got {other:?}"),
    }
}

// A value the literal reads directly is evaluated where the literal stands, so
// a binding between the literal and its last fill keeps it in place.
#[test]
fn a_literal_reading_a_name_bound_before_its_last_fill_stays() {
    let v = |n: &str| Expression::Value(Value::Binding(Binding::Variable(n.into())));
    let mut stmts = vec![
        two_placeholders(),
        stamped_let("tag", 0, v("x")),
        index_assign("obj", 0, v("y")),
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable("y".into())),
            value: v("z"),
        },
        index_assign("obj", 1, closure(1)),
    ];
    fold_slot_index_fills(&mut stmts, &|_| false);
    assert!(
        matches!(&stmts[0], Statement::Let { name, .. } if name.name == "obj"),
        "{stmts:?}"
    );
}

// `obj.b = xs.reduce(() => f())` after `f = ...`: the call runs the closure at
// once, so the value is folded only into a literal that moves below `f`.
#[test]
fn a_call_given_a_closure_is_not_folded_above_the_store_it_captures() {
    let v = |n: &str| Expression::Value(Value::Binding(Binding::Variable(n.into())));
    let fill = |by_name: bool| {
        let value = Expression::call(v("reduce"), vec![closure(2)]);
        if by_name {
            Statement::Assign {
                target: AssignTarget::Member {
                    object: v("obj"),
                    property: "b".into(),
                    own: false,
                },
                value,
            }
        } else {
            index_assign("obj", 1, value)
        }
    };
    for by_name in [false, true] {
        let mut stmts = vec![
            two_placeholders(),
            stamped_let("f", 0, closure(1)),
            fill(by_name),
        ];
        fold_slot_index_fills(&mut stmts, &|_| false);
        assert_eq!(stmts.len(), 2, "{stmts:?}");
        assert!(matches!(&stmts[0], Statement::Let { name, .. } if name.name == "f"));

        // The literal reads `y`, set in between: it stays, and so does the fill.
        let mut stmts = vec![
            two_placeholders(),
            index_assign("obj", 0, v("y")),
            stamped_let("f", 0, closure(1)),
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable("y".into())),
                value: v("z"),
            },
            fill(by_name),
        ];
        fold_slot_index_fills(&mut stmts, &|_| false);
        assert_eq!(stmts.len(), 4, "{stmts:?}");
        assert!(matches!(&stmts[0], Statement::Let { name, .. } if name.name == "obj"));
    }
}

// `obj = { channelId: null, threads: null }; ({ channel_id: obj.channelId,
// threads } = arg0); obj.threads = threads.map(f)`: the destructuring binds
// `threads` and stores into `obj`, so the last store cannot move above it
// (Discord FORUM_UNREADS read `threads` before it was set).
#[test]
fn a_fill_does_not_move_above_a_destructuring_that_binds_what_it_reads() {
    let var = |n: &str| Expression::Value(Value::Binding(Binding::Variable(n.into())));
    let mut stmts = vec![
        Statement::Let {
            name: "obj".into(),
            value: Expression::Object {
                properties: vec![
                    ObjectProperty {
                        key: PropertyKey::Ident("channelId".into()),
                        value: null(),
                    },
                    ObjectProperty {
                        key: PropertyKey::Ident("threads".into()),
                        value: null(),
                    },
                ],
            },
            kind: VarKind::Const,
        },
        Statement::Assign {
            target: AssignTarget::DestructuringObject(vec![
                (
                    "channel_id".into(),
                    AssignTarget::Member {
                        object: var("obj"),
                        property: "channelId".into(),
                        own: false,
                    },
                    None,
                ),
                (
                    "threads".into(),
                    AssignTarget::Binding(Binding::Variable("threads".into())),
                    None,
                ),
            ]),
            value: var("arg0"),
        },
        Statement::Assign {
            target: AssignTarget::Member {
                object: var("obj"),
                property: "threads".into(),
                own: false,
            },
            value: Expression::Member {
                object: Box::new(var("threads")),
                property: PropertyKey::Ident("length".into()),
                optional: false,
            },
        },
    ];
    let before = stmts.clone();
    fold_slot_index_fills(&mut stmts, &|_| false);
    assert_eq!(stmts, before);
}

// `return { OperationDefinition: { enter() {} } }` is built outer-first. The
// inner literal holds a function, so it is not inlined here, and the outer one
// must not end up above it (graphql's validation rules lost `enter` and `leave`).
#[test]
fn an_outer_literal_does_not_read_an_inner_one_above_its_definition() {
    let new = |r: u32| Statement::Assign {
        target: AssignTarget::Binding(Binding::Register(r)),
        value: Expression::Object { properties: vec![] },
    };
    let put = |r: u32, name: &str, value: Expression| Statement::Assign {
        target: AssignTarget::Member {
            object: Expression::Value(Value::Binding(Binding::Register(r))),
            property: name.into(),
            own: false,
        },
        value,
    };
    let reg = |r: u32| Expression::Value(Value::Binding(Binding::Register(r)));
    let mut stmts = vec![
        new(1),
        new(2),
        new(3),
        put(3, "enter", closure(7)),
        put(2, "inner", reg(3)),
        put(1, "outer", reg(2)),
        Statement::Return(Some(reg(1))),
    ];
    transform_object_literals(&mut stmts, &|_| false);
    let mut set = Vec::new();
    for stmt in &stmts {
        for r in 1..=3 {
            if is_reg_used(stmt, r) {
                assert!(set.contains(&r), "r{r} is read before it is set: {stmts:?}");
            }
        }
        if let Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(r)),
            ..
        } = stmt
        {
            set.push(*r);
        }
    }
    assert!(format!("{stmts:?}").contains("enter"), "{stmts:?}");
}

// `obj = {}; k = E.UP; obj[k] = 1`: folded, `{ [k]: 1 }` read `k` above the line
// that sets it.
#[test]
fn a_literal_does_not_read_a_key_above_its_definition() {
    let reg = |r| Expression::Value(Value::Binding(Binding::Register(r)));
    let set = |r, value| Statement::Assign {
        target: AssignTarget::Binding(Binding::Register(r)),
        value,
    };
    let stmts = vec![
        set(1, Expression::Object { properties: vec![] }),
        set(2, themes("UP")),
        Statement::Assign {
            target: AssignTarget::Index {
                object: reg(1),
                key: reg(2),
            },
            value: null(),
        },
        Statement::Return(Some(reg(1))),
    ];
    let mut folded = stmts.clone();
    transform_object_literals(&mut folded, &|_| false);
    assert_eq!(folded, stmts);
}

// c = {}; if (s) { c = { x } } f(c)  passes the branch's object.
#[test]
fn a_literal_a_branch_replaces_is_not_inlined() {
    let reg = |r| Expression::Value(Value::Binding(Binding::Register(r)));
    let set = |r, value| Statement::Assign {
        target: AssignTarget::Binding(Binding::Register(r)),
        value,
    };
    let mut stmts = vec![
        set(1, Expression::Object { properties: vec![] }),
        Statement::If {
            condition: reg(9),
            then_body: vec![set(1, reg(8))],
            else_body: vec![],
        },
        Statement::Expr(Expression::call(reg(7), vec![reg(1)])),
    ];
    let before = stmts.clone();
    transform_object_literals(&mut stmts, &|_| false);
    assert_eq!(stmts, before);
}
