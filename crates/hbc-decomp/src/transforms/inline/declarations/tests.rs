use super::*;
use crate::ir::{Constant, Expression, Value};

#[test]
fn nested_mutation_forces_let_not_const() {
    // Parent: tmp = 0;  Child free-mutates tmp → parent must use let.
    let mut parent = vec![Statement::Assign {
        target: AssignTarget::Binding(Binding::Variable("tmp".into())),
        value: Expression::constant(Constant::Integer(0)),
    }];
    let child = vec![
        // first use is read (free), then write
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable("tmp".into())),
            value: Expression::Binary {
                op: crate::ir::BinaryOp::Add,
                left: Box::new(Expression::Value(Value::Binding(Binding::Variable(
                    "tmp".into(),
                )))),
                right: Box::new(Expression::constant(Constant::Integer(1))),
            },
        },
    ];
    let extra = extra_writes_from_nested_bodies(&[&child]);
    assert!(extra.get("tmp").copied().unwrap_or(0) >= 2);
    insert_declarations_with_extra_writes(&mut parent, &[], &extra);
    match &parent[0] {
        Statement::Let { kind, name, .. } => {
            assert_eq!(name, "tmp");
            assert_eq!(*kind, VarKind::Let, "expected let when nested writes");
        }
        other => panic!("expected Let, got {other:?}"),
    }
}

#[test]
fn no_nested_writes_keeps_const() {
    let mut parent = vec![Statement::Assign {
        target: AssignTarget::Binding(Binding::Variable("x".into())),
        value: Expression::constant(Constant::Integer(1)),
    }];
    insert_declarations_with_extra_writes(&mut parent, &[], &BTreeMap::new());
    match &parent[0] {
        Statement::Let { kind, .. } => assert_eq!(*kind, VarKind::Const),
        other => panic!("expected Let, got {other:?}"),
    }
}

#[test]
fn write_first_nested_reassign_forces_let() {
    // Parent: items = [];  Child (constructor/getter): items = [1] as first use.
    // Free-only counting used to miss this; parent must still be let.
    let mut parent = vec![Statement::Assign {
        target: AssignTarget::Binding(Binding::Variable("items".into())),
        value: Expression::Array { elements: vec![] },
    }];
    let child = vec![Statement::Assign {
        target: AssignTarget::Binding(Binding::Variable("items".into())),
        value: Expression::Array {
            elements: vec![Some(Expression::constant(Constant::Integer(1)))],
        },
    }];
    let extra = extra_writes_from_nested_bodies(&[&child]);
    assert!(
        extra.get("items").copied().unwrap_or(0) >= 1,
        "nested write-first must contribute extra writes, got {extra:?}"
    );
    insert_declarations_with_extra_writes(&mut parent, &[], &extra);
    match &parent[0] {
        Statement::Let { kind, name, .. } => {
            assert_eq!(name, "items");
            assert_eq!(
                *kind,
                VarKind::Let,
                "expected let for cross-scope reassignment"
            );
        }
        other => panic!("expected Let, got {other:?}"),
    }
}

#[test]
fn nested_local_let_does_not_force_parent_let() {
    // Child owns `items` via Let, pure shadowing, parent stays const.
    let mut parent = vec![Statement::Assign {
        target: AssignTarget::Binding(Binding::Variable("items".into())),
        value: Expression::Array { elements: vec![] },
    }];
    let child = vec![Statement::Let {
        name: "items".into(),
        value: Expression::Array { elements: vec![] },
        kind: VarKind::Let,
    }];
    let extra = extra_writes_from_nested_bodies(&[&child]);
    assert!(
        !extra.contains_key("items"),
        "explicit nested Let must not leak writes, got {extra:?}"
    );
    insert_declarations_with_extra_writes(&mut parent, &[], &extra);
    match &parent[0] {
        Statement::Let { kind, .. } => assert_eq!(*kind, VarKind::Const),
        other => panic!("expected Let, got {other:?}"),
    }
}

#[test]
fn nested_env_slot_write_stays_assign() {
    let mut child = vec![Statement::Assign {
        target: AssignTarget::Binding(Binding::Variable("closure_1".into())),
        value: Expression::Value(Value::Binding(Binding::Variable("payload".into()))),
    }];
    let mut outer = HashSet::new();
    outer.insert("closure_1".into());
    insert_declarations_with_outer(&mut child, &[], &BTreeMap::new(), &outer, true);
    match &child[0] {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(n)),
            ..
        } => assert_eq!(n, "closure_1"),
        other => panic!("expected Assign, got {other:?}"),
    }
}

#[test]
fn switch_cases_declare_the_same_name_separately() {
    let mut body = vec![Statement::Switch {
        discriminant: Expression::Value(Value::Binding(Binding::Variable("kind".into()))),
        cases: vec![
            (
                Expression::constant(crate::ir::Constant::String("voice".into())),
                vec![Statement::Assign {
                    target: AssignTarget::Binding(Binding::Variable("userId".into())),
                    value: Expression::constant(crate::ir::Constant::Integer(1)),
                }],
            ),
            (
                Expression::constant(crate::ir::Constant::String("unified".into())),
                vec![Statement::Assign {
                    target: AssignTarget::Binding(Binding::Variable("userId".into())),
                    value: Expression::constant(crate::ir::Constant::Integer(2)),
                }],
            ),
        ],
        default: None,
    }];
    insert_declarations(&mut body, &[]);
    let Statement::Switch { cases, .. } = &body[0] else {
        panic!()
    };
    assert!(matches!(&cases[0].1[0], Statement::Let { name, .. } if name == "userId"));
    assert!(matches!(&cases[1].1[0], Statement::Let { name, .. } if name == "userId"));
}

#[test]
fn own_env_slot_is_declared_when_it_is_not_an_ancestor_capture() {
    // A `closure_N` written here and not listed as an ancestor slot is this
    // function's own binding. Leaving it as a bare assignment makes it an
    // implicit global. Ancestor captures stay assignments; see the test above.
    let mut child = vec![Statement::Assign {
        target: AssignTarget::Binding(Binding::Variable("closure_1_2".into())),
        value: Expression::Array { elements: vec![] },
    }];
    insert_declarations_with_outer(&mut child, &[], &BTreeMap::new(), &HashSet::new(), true);
    match &child[0] {
        Statement::Let { name, kind, .. } => {
            assert_eq!(name, "closure_1_2");
            assert_eq!(*kind, crate::ir::VarKind::Let);
        }
        other => panic!("own env slot must be declared, got {other:?}"),
    }
}

#[test]
fn factory_env_slot_still_declared() {
    let mut parent = vec![Statement::Assign {
        target: AssignTarget::Binding(Binding::Variable("closure_1".into())),
        value: Expression::Array { elements: vec![] },
    }];
    insert_declarations_with_extra_writes(&mut parent, &[], &BTreeMap::new());
    match &parent[0] {
        Statement::Let { name, .. } => assert_eq!(name, "closure_1"),
        other => panic!("factory must still declare env slot, got {other:?}"),
    }
}

#[test]
fn generic_local_declared_when_outer_is_only_env_slots() {
    // Ancestor locals like `obj` must not suppress the child's own `let obj`.
    let mut child = vec![Statement::Assign {
        target: AssignTarget::Binding(Binding::Variable("obj".into())),
        value: Expression::Object { properties: vec![] },
    }];
    let mut outer = HashSet::new();
    outer.insert("closure_1".into());
    insert_declarations_with_outer(&mut child, &[], &BTreeMap::new(), &outer, true);
    match &child[0] {
        Statement::Let { name, .. } => assert_eq!(name, "obj"),
        other => panic!("expected Let obj, got {other:?}"),
    }
}

// K4.4a: an own slot the body only reads (its closures write it) passes for a
// capture; its stamp says otherwise and it is declared at the top.
#[test]
fn an_own_slot_read_first_is_declared_by_its_stamp() {
    let read = |n: &str| Expression::Value(Value::Binding(Binding::Variable(n.into())));
    let body = || vec![Statement::Expr(read("pending"))];
    let none = HashSet::new();
    let mut unstamped = body();
    insert_declarations_with_slots(
        &mut unstamped,
        &[],
        &BTreeMap::new(),
        &none,
        &none,
        &none,
        &Default::default(),
        &Default::default(),
    );
    assert!(matches!(unstamped[0], Statement::Expr(_)), "{unstamped:?}");

    let own_used = HashSet::from(["pending".to_string()]);
    let mut stamped = body();
    insert_declarations_with_slots(
        &mut stamped,
        &[],
        &BTreeMap::new(),
        &none,
        &none,
        &own_used,
        &Default::default(),
        &Default::default(),
    );
    match &stamped[0] {
        Statement::Let { name, kind, .. } => {
            assert_eq!(name, "pending");
            assert_eq!(*kind, VarKind::Let);
        }
        other => panic!("expected a hoisted let, got {other:?}"),
    }
    assert!(matches!(stamped[1], Statement::Expr(_)), "{stamped:?}");
}

// K4.4a: an own slot spelled like an ancestor's slot is the function's own
// variable; leaving it undeclared wrote into the ancestor's.
#[test]
fn an_own_slot_named_like_an_ancestor_slot_is_declared() {
    let body = || {
        vec![Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable("l".into())),
            value: Expression::constant(Constant::Integer(1)),
        }]
    };
    let outer = HashSet::from(["l".to_string()]);
    let none = HashSet::new();
    let mut by_name = body();
    insert_declarations_with_slots(
        &mut by_name,
        &[],
        &BTreeMap::new(),
        &outer,
        &none,
        &none,
        &Default::default(),
        &Default::default(),
    );
    assert!(
        matches!(by_name[0], Statement::Assign { .. }),
        "{by_name:?}"
    );

    let mut by_stamp = body();
    let own_used = outer.clone();
    insert_declarations_with_slots(
        &mut by_stamp,
        &[],
        &BTreeMap::new(),
        &outer,
        &none,
        &own_used,
        &Default::default(),
        &Default::default(),
    );
    assert!(
        matches!(&by_stamp[0], Statement::Let { name, .. } if name == "l"),
        "{by_stamp:?}"
    );
}

// K4.4a: an own slot first written inside a block is declared at the top when
// a closure created outside the block reads it, and at the write otherwise.
#[test]
fn an_own_slot_written_in_a_block_is_hoisted_for_a_closure_outside() {
    let body = || {
        vec![
            Statement::Expr(Expression::Function {
                id: crate::ir::FunctionId(9),
                name: None,
                is_arrow: true,
                is_async: false,
                is_generator: false,
                env: None,
            }),
            Statement::If {
                condition: Expression::constant(Constant::Bool(true)),
                then_body: vec![Statement::Assign {
                    target: AssignTarget::Binding(Binding::Variable("seen".into())),
                    value: Expression::constant(Constant::Integer(1)),
                }],
                else_body: vec![],
            },
        ]
    };
    let none = HashSet::new();
    let own_used = HashSet::from(["seen".to_string()]);
    let no_reads = SlotReads::default();

    let mut local = body();
    insert_declarations_with_slots(
        &mut local,
        &[],
        &BTreeMap::new(),
        &none,
        &none,
        &own_used,
        &Default::default(),
        &no_reads,
    );
    assert!(matches!(local[0], Statement::Expr(_)), "{local:?}");

    let read_by = SlotReads::from([(9u32, own_used.clone())]);
    let mut stmts = body();
    insert_declarations_with_slots(
        &mut stmts,
        &[],
        &BTreeMap::new(),
        &none,
        &none,
        &own_used,
        &Default::default(),
        &read_by,
    );
    assert!(
        matches!(&stmts[0], Statement::Let { name, .. } if name == "seen"),
        "{stmts:?}"
    );
    match &stmts[2] {
        Statement::If { then_body, .. } => {
            assert!(
                matches!(then_body[0], Statement::Assign { .. }),
                "{then_body:?}"
            )
        }
        other => panic!("expected the if, got {other:?}"),
    }
}

fn assign(name: &str, v: i32) -> Statement {
    Statement::Assign {
        target: AssignTarget::Binding(Binding::Variable(name.into())),
        value: Expression::constant(Constant::Integer(v)),
    }
}

fn if_else(then_body: Vec<Statement>, else_body: Vec<Statement>) -> Statement {
    Statement::If {
        condition: Expression::constant(Constant::Bool(true)),
        then_body,
        else_body,
    }
}

// A `let` in one branch does not bind in the next: each branch declares its own.
#[test]
fn sibling_branches_each_declare_their_write() {
    let mut stmts = vec![if_else(vec![assign("self2", 1)], vec![assign("self2", 2)])];
    insert_declarations(&mut stmts, &[]);
    match &stmts[0] {
        Statement::If {
            then_body,
            else_body,
            ..
        } => {
            assert!(
                matches!(then_body[0], Statement::Let { .. }),
                "{then_body:?}"
            );
            assert!(
                matches!(else_body[0], Statement::Let { .. }),
                "{else_body:?}"
            );
        }
        other => panic!("expected the if, got {other:?}"),
    }
}

// Assigned in a branch and again after it: the branch's `let` would not reach
// the later write, so the name is declared above both.
#[test]
fn a_write_after_the_branch_hoists_the_declaration() {
    let mut stmts = vec![
        if_else(vec![assign("applyResult", 1)], vec![]),
        assign("applyResult", 2),
    ];
    insert_declarations(&mut stmts, &[]);
    assert!(
        matches!(&stmts[0], Statement::Let { name, .. } if name == "applyResult"),
        "{stmts:?}"
    );
    assert!(matches!(stmts[2], Statement::Assign { .. }), "{stmts:?}");
}

// An own slot only a nested function writes is not written by this body, even
// though `extra_writes` counts that write: it is declared at the top.
#[test]
fn an_own_slot_written_only_below_is_declared() {
    let mut stmts = vec![Statement::Return(None)];
    let extra = BTreeMap::from([("cache".to_string(), 1usize)]);
    let own_slots = HashSet::from(["cache".to_string()]);
    let none = HashSet::new();
    insert_declarations_with_slots(
        &mut stmts,
        &[],
        &extra,
        &none,
        &own_slots,
        &none,
        &Default::default(),
        &Default::default(),
    );
    assert!(
        matches!(&stmts[0], Statement::Let { name, .. } if name == "cache"),
        "{stmts:?}"
    );
}

// A child's own local (a register of the child) is another variable than the
// parent's `x`: its writes leave the parent's single write a `const`. A write
// with no identity, or to a slot, still counts by name (IDENTITY_PLAN.md A3
// step 2a).
#[test]
fn a_childs_own_local_does_not_make_the_parents_const_a_let() {
    use crate::ir::{LocalRef, SlotRef, Var};
    let assign = |v: Var| Statement::Assign {
        target: AssignTarget::Binding(Binding::Variable(v)),
        value: Expression::constant(Constant::Integer(1)),
    };
    let own = || {
        Var::with_local(
            "x",
            LocalRef {
                function: 8,
                reg: 3,
            },
        )
    };
    let child = vec![assign(own()), assign(own())];
    let extra = extra_writes_from_nested_bodies_of(7, &Default::default(), &[&child]);
    assert_eq!(extra.get("x"), None, "{extra:?}");
    let mut parent = vec![assign(Var::with_local(
        "x",
        LocalRef {
            function: 7,
            reg: 1,
        },
    ))];
    insert_declarations_with_extra_writes(&mut parent, &[], &extra);
    assert!(
        matches!(
            &parent[0],
            Statement::Let {
                kind: VarKind::Const,
                ..
            }
        ),
        "{parent:?}"
    );

    // By name, or to a slot: counted.
    let unknown = vec![assign("x".into()), assign("x".into())];
    assert!(
        extra_writes_from_nested_bodies_of(7, &Default::default(), &[&unknown]).contains_key("x")
    );
    let slot = vec![assign(Var::with_slot(
        "x",
        Some(SlotRef { owner: 7, slot: 0 }),
    ))];
    assert!(extra_writes_from_nested_bodies_of(7, &Default::default(), &[&slot]).contains_key("x"));
    // A child writing it once as its own and once with no identity: counted.
    let mixed = vec![assign(own()), assign("x".into())];
    assert!(
        extra_writes_from_nested_bodies_of(7, &Default::default(), &[&mixed]).contains_key("x")
    );
}

// A descendant's own local still counts against the parent when the
// descendant will not declare it: read before it is written, or captured too
// under the same spelling. Its write then lands on the parent's variable.
#[test]
fn a_childs_local_it_does_not_declare_still_counts() {
    use crate::ir::{LocalRef, SlotRef, Var};
    let own = || {
        Var::with_local(
            "x",
            LocalRef {
                function: 8,
                reg: 3,
            },
        )
    };
    let assign = |v: Var| Statement::Assign {
        target: AssignTarget::Binding(Binding::Variable(v)),
        value: Expression::constant(Constant::Integer(1)),
    };
    let read = |v: Var| Statement::Expr(Expression::Value(Value::Binding(Binding::Variable(v))));
    let read_first = vec![read(own()), assign(own())];
    assert!(
        extra_writes_from_nested_bodies_of(7, &Default::default(), &[&read_first])
            .contains_key("x")
    );
    let captured_too = vec![
        assign(own()),
        read(Var::with_slot("x", Some(SlotRef { owner: 7, slot: 0 }))),
    ];
    assert!(
        extra_writes_from_nested_bodies_of(7, &Default::default(), &[&captured_too])
            .contains_key("x")
    );
}

// A name that is one of the parent's own slots always counts: a descendant
// using it for a local of its own may still not declare it (A3 step 2a).
#[test]
fn a_write_under_the_parents_slot_name_counts() {
    use crate::ir::{LocalRef, Var};
    let assign = |v: Var| Statement::Assign {
        target: AssignTarget::Binding(Binding::Variable(v)),
        value: Expression::constant(Constant::Integer(1)),
    };
    let child = vec![assign(Var::with_local(
        "x",
        LocalRef {
            function: 8,
            reg: 3,
        },
    ))];
    let slots = std::collections::HashSet::from(["x".to_string()]);
    assert!(extra_writes_from_nested_bodies_of(7, &slots, &[&child]).contains_key("x"));
}

// if (c) { label0: { x = 1; } f = () => x; }: declared in the branch, above the
// block. Two branches that each make their own closure keep a declaration each.
#[test]
fn a_slot_a_closure_reads_after_a_nested_block_is_declared_above_it() {
    let assign = |name: &str, value: Expression| Statement::Assign {
        target: AssignTarget::Binding(Binding::Variable(name.into())),
        value,
    };
    let one = || Expression::constant(Constant::Integer(1));
    let reader = || Expression::Function {
        id: crate::ir::FunctionId(9),
        name: None,
        is_arrow: true,
        is_async: false,
        is_generator: false,
        env: None,
    };
    let branch = |then_body, else_body| {
        vec![Statement::If {
            condition: one(),
            then_body,
            else_body,
        }]
    };
    let own = HashSet::from(["x".to_string()]);
    let read_by = SlotReads::from([(9u32, own.clone())]);
    let run = |mut stmts: Vec<Statement>| {
        insert_declarations_with_slots(
            &mut stmts,
            &[],
            &Default::default(),
            &HashSet::new(),
            &own,
            &own,
            &Default::default(),
            &read_by,
        );
        stmts
    };
    let block = Statement::Block(vec![assign("x", one())]);
    let out = run(branch(vec![block, assign("f", reader())], vec![]));
    let Statement::If { then_body, .. } = &out[0] else {
        panic!("{out:?}");
    };
    assert!(matches!(&then_body[0], Statement::Let { name, .. } if name.name == "x"));
    let Statement::Block(inner) = &then_body[1] else {
        panic!("{then_body:?}");
    };
    assert!(matches!(&inner[0], Statement::Assign { .. }), "{inner:?}");

    let arm = || vec![assign("x", one()), Statement::Expr(reader())];
    let out = run(vec![Statement::Block(branch(arm(), arm()))]);
    let Statement::Block(inner) = &out[0] else {
        panic!("{out:?}");
    };
    let Statement::If {
        then_body,
        else_body,
        ..
    } = &inner[0]
    else {
        panic!("{inner:?}");
    };
    for body in [then_body, else_body] {
        assert!(matches!(&body[0], Statement::Let { name, .. } if name.name == "x"));
    }
}

// if (c) { t = a } else { t = b } for (x of t) {}
#[test]
fn a_name_read_only_by_a_for_head_is_declared_above_its_arms() {
    let var = |n: &str| Expression::Value(Value::Binding(Binding::Variable(n.into())));
    let set = |n: &str| Statement::Assign {
        target: AssignTarget::Binding(Binding::Variable("t".into())),
        value: var(n),
    };
    let mut stmts = vec![
        Statement::If {
            condition: var("c"),
            then_body: vec![set("a")],
            else_body: vec![set("b")],
        },
        Statement::ForOf {
            variable: "x".into(),
            iterable: var("t"),
            body: vec![],
        },
    ];
    insert_declarations(&mut stmts, &[]);
    assert!(
        matches!(&stmts[0], Statement::Let { name, .. } if name.name == "t"),
        "{stmts:?}"
    );
}

// x = 0; if (c) { h = a; x = a } else { h = b } reader(() => h)
#[test]
fn a_name_set_only_in_blocks_is_declared_above_them_for_a_closure() {
    let var = |n: &str| Expression::Value(Value::Binding(Binding::Variable(n.into())));
    let set = |t: &str, n: &str| Statement::Assign {
        target: AssignTarget::Binding(Binding::Variable(t.into())),
        value: var(n),
    };
    let mut stmts = vec![
        set("x", "z"),
        Statement::If {
            condition: var("c"),
            then_body: vec![set("h", "a"), set("x", "a")],
            else_body: vec![set("h", "b")],
        },
        Statement::Expr(Expression::Function {
            id: crate::ir::FunctionId(7),
            name: None,
            is_arrow: true,
            is_async: false,
            is_generator: false,
            env: None,
        }),
    ];
    let names = assigned_only_in_blocks(&stmts);
    assert_eq!(names, HashSet::from(["h".to_string()]));
    let none = HashSet::new();
    let read_by = SlotReads::from([(7, names.clone())]);
    insert_declarations_with_slots(
        &mut stmts,
        &[],
        &BTreeMap::new(),
        &none,
        &none,
        &names,
        &Default::default(),
        &read_by,
    );
    assert!(
        matches!(&stmts[0], Statement::Let { name, .. } if name.name == "h"),
        "{stmts:?}"
    );
    let Statement::If { then_body, .. } = &stmts[2] else {
        panic!("{stmts:?}");
    };
    assert!(matches!(&then_body[0], Statement::Assign { .. }));
}

// for (k of ks) { reader() } with `reader = () => k` made above the loop.
#[test]
fn a_loop_variable_a_closure_outside_reads_is_stored_for_it() {
    let var = |n: &str| Expression::Value(Value::Binding(Binding::Variable(n.into())));
    let closure = || {
        Statement::Expr(Expression::Function {
            id: crate::ir::FunctionId(7),
            name: None,
            is_arrow: true,
            is_async: false,
            is_generator: false,
            env: None,
        })
    };
    let over = |body: Vec<Statement>| Statement::ForOf {
        variable: "k".into(),
        iterable: var("ks"),
        body,
    };
    let slot = |_: &str| crate::ir::SlotRef { owner: 1, slot: 0 };
    let names = HashSet::from(["k".to_string()]);
    let read_by = SlotReads::from([(7, names.clone())]);

    let mut stmts = vec![closure(), over(vec![Statement::Expr(var("k"))])];
    let stored = store_shared_loop_variables(&mut stmts, &names, &read_by, slot);
    assert_eq!(stored, names);
    let Statement::ForOf { variable, body, .. } = &stmts[1] else {
        panic!("{stmts:?}");
    };
    assert_eq!(variable, "k_2");
    assert!(
        matches!(&body[0], Statement::Assign { target: AssignTarget::Binding(Binding::Variable(v)), .. }
            if v.name == "k" && v.slot == Some(slot("k"))),
        "{body:?}"
    );

    // Read only inside the loop: the header's own binding is enough.
    let mut stmts = vec![over(vec![closure()])];
    assert!(store_shared_loop_variables(&mut stmts, &names, &read_by, slot).is_empty());
}

// let failed; try {} catch (e) { failed = 1 } return e;
#[test]
fn an_error_read_after_its_handler_is_stored() {
    let mut e = Var::from("e");
    e.local = Some(crate::ir::LocalRef {
        function: 3,
        reg: 10005,
    });
    let read = |v: &Var| Expression::Value(Value::Binding(Binding::Variable(v.clone())));
    let handler = Statement::TryCatch {
        try_body: vec![],
        catch_param: Some("e".into()),
        catch_body: vec![Statement::Expr(read(&e))],
        finally_body: vec![],
    };
    let mut stmts = vec![handler.clone(), Statement::Return(Some(read(&e)))];
    insert_declarations(&mut stmts, &[]);
    assert!(matches!(&stmts[0], Statement::Let { name, .. } if name.name == "e"));
    let Statement::TryCatch {
        catch_param,
        catch_body,
        ..
    } = &stmts[1]
    else {
        panic!("{stmts:?}");
    };
    assert_eq!(catch_param.as_deref(), Some("e_2"));
    assert!(
        matches!(&catch_body[0], Statement::Assign { target: AssignTarget::Binding(Binding::Variable(v)), .. } if v.name == "e")
    );

    // Read only in its handler: left alone.
    let mut stmts = vec![handler.clone()];
    insert_declarations(&mut stmts, &[]);
    assert_eq!(stmts, vec![handler]);
}

// A captured `parseInt` nothing writes is the builtin; any other such name is
// declared.
#[test]
fn a_saved_builtin_with_no_write_left_is_not_declared() {
    let own: HashSet<String> = ["parseInt".to_string(), "cache".to_string()].into();
    let none = HashSet::new();
    let mut stmts = vec![Statement::Return(None)];
    insert_declarations_with_slots(
        &mut stmts,
        &[],
        &BTreeMap::new(),
        &none,
        &own,
        &none,
        &Default::default(),
        &Default::default(),
    );
    let names: Vec<&str> = stmts
        .iter()
        .filter_map(|s| s.declared_var())
        .map(|v| v.name.as_str())
        .collect();
    assert_eq!(names, ["cache"]);
}

// `if (c) { k = 0; } else { k = 1; } ({ year: a[k] } = date)`: the pattern
// reads `k`, so the arms do not each declare one (moment's `checkWeek`).
#[test]
fn a_key_in_a_pattern_is_a_read() {
    let var = |n: &str| Expression::Value(Value::Binding(Binding::Variable(n.into())));
    let set = |n: i32| {
        vec![Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable("k".into())),
            value: Expression::constant(Constant::Integer(n)),
        }]
    };
    let arms = Statement::If {
        condition: var("c"),
        then_body: set(0),
        else_body: set(1),
    };
    let mut stmts = vec![
        arms.clone(),
        Statement::Assign {
            target: AssignTarget::DestructuringObject(vec![(
                "year".into(),
                AssignTarget::Index {
                    object: var("a"),
                    key: var("k"),
                },
                None,
            )]),
            value: var("date"),
        },
    ];
    insert_declarations(&mut stmts, &["a".into(), "c".into(), "date".into()]);
    assert_eq!(stmts[0].declared_var().map(|v| v.name.as_str()), Some("k"));
    assert_eq!(stmts[1], arms);
}

// `if (!tmp) { class e {} tmp = e; } e = tmp;`: the class binds `e` in its branch only.
#[test]
fn a_class_in_a_branch_does_not_declare_the_name_after_it() {
    let class = || Statement::Class {
        name: "e".into(),
        super_class: None,
        constructor: None,
        methods: vec![],
    };
    let store = || Statement::Assign {
        target: AssignTarget::Binding(Binding::Variable("e".into())),
        value: Expression::constant(crate::ir::Constant::Integer(1)),
    };
    let branch = |body| Statement::If {
        condition: Expression::constant(crate::ir::Constant::Bool(true)),
        then_body: body,
        else_body: vec![],
    };
    assert!(declaration_names(&[branch(vec![class()]), store()]).is_empty());
    assert!(declaration_names(&[branch(vec![class(), store()])]).contains("e"));
    assert!(declaration_names(&[class(), branch(vec![store()])]).contains("e"));
}

// `if (a) { p = 1; } else { p = 2; } class X extends p {}`
#[test]
fn a_parent_class_set_in_a_branch_is_declared_above_it() {
    let var = || Expression::Value(Value::Binding(Binding::Variable("p".into())));
    let store = |n| Statement::Assign {
        target: AssignTarget::Binding(Binding::Variable("p".into())),
        value: Expression::constant(Constant::Integer(n)),
    };
    let mut stmts = vec![
        Statement::If {
            condition: Expression::Value(Value::Parameter(0)),
            then_body: vec![store(1)],
            else_body: vec![store(2)],
        },
        Statement::Class {
            name: "X".into(),
            super_class: Some(var()),
            constructor: None,
            methods: vec![],
        },
    ];
    insert_declarations(&mut stmts, &[]);
    assert_eq!(stmts[0].declared_var().map(|v| v.name.as_str()), Some("p"));
}
