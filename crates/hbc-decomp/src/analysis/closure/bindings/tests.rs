// The wrong-variable check over small bodies: which references it reports, and
// which shadowings and merges it does not.

use super::*;
use crate::ir::merges::Record;
use crate::ir::{FunctionId, VarKind};

const OUTER: u32 = 7;
const INNER: u32 = 8;

fn reg(name: &str, reg: u32) -> Var {
    let function = OUTER;
    Var::with_local(name, LocalRef { function, reg })
}
fn slot(name: &str, slot: u32) -> Var {
    let owner = OUTER;
    Var::with_slot(name, Some(SlotRef { owner, slot }))
}
fn param(name: &str, function: u32, i: u32) -> Var {
    Var::with_local(name, LocalRef::param(function, i))
}
fn num(n: i32) -> Expression {
    Expression::Value(Value::Constant(Constant::Integer(n)))
}
fn read(v: &Var) -> Expression {
    Expression::Value(Value::Binding(Binding::Variable(v.clone())))
}
fn call(v: &Var) -> Statement {
    Statement::Expr(Expression::Call {
        callee: Box::new(read(v)),
        arguments: Vec::new(),
    })
}
fn declare(v: &Var, value: Expression) -> Statement {
    Statement::Let {
        name: v.clone(),
        value,
        kind: VarKind::Let,
    }
}
fn set(v: &Var, value: Expression) -> Statement {
    Statement::Assign {
        target: AssignTarget::Binding(Binding::Variable(v.clone())),
        value,
    }
}
fn function(name: Option<&str>) -> Expression {
    Expression::Function {
        id: FunctionId(INNER),
        name: name.map(str::to_string),
        is_arrow: false,
        is_async: false,
        is_generator: false,
        env: None,
    }
}

struct Case<'a> {
    params: &'a [&'a str],
    body: Vec<Statement>,
    // The nested function: its parameters, its text's head, its body.
    inner: (&'a [&'a str], &'a str, Vec<Statement>),
    record: Record,
    unnamed: BTreeSet<u32>,
    ctx: ClosureContext,
}

impl Default for Case<'_> {
    fn default() -> Self {
        Case {
            params: &[],
            body: Vec::new(),
            inner: (&[], "function() {}", Vec::new()),
            record: Record::default(),
            unnamed: BTreeSet::new(),
            ctx: ClosureContext::new(),
        }
    }
}

// The rows of function 7 printed on its own, as (name, kind).
fn rows(c: Case) -> Vec<(String, String)> {
    findings(c).rows.into_keys().collect()
}

fn findings(c: Case) -> Findings {
    let own = |p: &[&str]| p.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let ctx = c.ctx;
    let bodies: Bodies = [(INNER, (own(c.inner.0), c.inner.2))].into();
    let name = function_name_in(c.inner.1);
    let text = crate::transforms::FunctionText::function((false, false), name, "", "{}");
    let texts = BTreeMap::from([(INNER, text)]);
    let origin = BTreeMap::new();
    let all = bodies
        .iter()
        .map(|(f, (_, s))| (*f, s.as_slice()))
        .chain([(OUTER, c.body.as_slice())]);
    let program = Program {
        ctx: &ctx,
        bodies: &bodies,
        texts: &texts,
        unnamed: &c.unnamed,
        origin: &origin,
        stores: Stores::from_record(all, &origin, c.record),
        module_slots: HashMap::new(),
        rendered: true,
    };
    let params = own(c.params);
    let root = Root {
        func: OUTER,
        params: &params,
        stmts: &c.body,
        text: "function outer() {}",
        module: None,
        merged: Vec::new(),
    };
    check_root(&program, &root)
}

fn row(name: &str, kind: &str) -> Vec<(String, String)> {
    vec![(name.to_string(), kind.to_string())]
}

// `let onPress = 1; f = function onPress() { onPress(); }`: the call reaches
// the function expression itself, not the captured variable.
#[test]
fn a_function_expressions_own_name_hides_a_capture() {
    let v = slot("onPress", 0);
    let case = |text| Case {
        body: vec![
            declare(&v, num(1)),
            declare(&reg("props", 1), function(Some("onPress"))),
        ],
        inner: (&[], text, vec![call(&v)]),
        ..Case::default()
    };
    assert_eq!(
        rows(case("function onPress() {}")),
        row("onPress", "self<-capture")
    );
    // Printed without its name, it hides nothing.
    assert!(rows(case("function() {}")).is_empty());
    // The text has the name and codegen leaves it out.
    let unnamed = Case {
        unnamed: [INNER].into(),
        ..case("function onPress() {}")
    };
    assert!(rows(unnamed).is_empty());
}

// The variable behind a bad reference is the same whatever it prints as: hidden
// by a function's own name, under another name, or declared by nothing.
#[test]
fn a_bad_reference_keeps_its_variable_under_any_name() {
    let vars = |name: &str, declared: bool| {
        let v = slot(name, 3);
        let mut body = vec![declare(&reg("props", 1), function(Some(name)))];
        if declared {
            body.insert(0, declare(&v, num(1)));
        }
        let text = format!("function {}() {{}}", if declared { name } else { "f" });
        let found = findings(Case {
            body,
            inner: (&[], &text, vec![call(&v)]),
            ..Case::default()
        });
        found.vars.into_iter().collect::<Vec<_>>()
    };
    let one = |name: &str, how: &str| {
        let key = (name.to_string(), how.to_string(), "slot F7:3".to_string());
        vec![(key, 1)]
    };
    assert_eq!(vars("onPress", true), one("onPress", "self<-capture"));
    assert_eq!(vars("closure_3", true), one("closure_3", "self<-capture"));
    assert_eq!(vars("closure_3", false), one("closure_3", "free"));
}

// `const f = function f() { f(); }`: the variable holds that function.
#[test]
fn a_recursive_function_by_its_own_name_is_right() {
    let v = slot("f", 0);
    let g = reg("g", 1);
    let body = vec![
        set(&v, function(Some("f"))),
        declare(&g, function(Some("f"))),
        call(&v),
    ];
    let found = rows(Case {
        body: [
            vec![declare(
                &v,
                Expression::Value(Value::Constant(Constant::Undefined)),
            )],
            body,
        ]
        .concat(),
        inner: (&[], "function f() {}", vec![call(&v)]),
        ..Case::default()
    });
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn an_inner_local_or_parameter_hides_a_capture() {
    let v = slot("x", 0);
    let own = Var::with_local(
        "x",
        LocalRef {
            function: INNER,
            reg: 3,
        },
    );
    let local = rows(Case {
        body: vec![declare(&v, num(1)), Statement::Expr(function(None))],
        inner: (&[], "function() {}", vec![declare(&own, num(2)), call(&v)]),
        ..Case::default()
    });
    assert_eq!(local, row("x", "local<-capture"));
    let param = rows(Case {
        body: vec![declare(&v, num(1)), Statement::Expr(function(None))],
        inner: (&["x"], "function(x) {}", vec![call(&v)]),
        ..Case::default()
    });
    assert_eq!(param, row("x", "param<-capture"));
}

// `let x = 1; x = 2; f(<the first x>)`: the first value is gone.
#[test]
fn two_locals_of_one_spelling_in_one_scope() {
    let (a, b) = (reg("x", 1), reg("x", 2));
    let found = rows(Case {
        body: vec![declare(&a, num(1)), set(&b, num(2)), call(&a)],
        ..Case::default()
    });
    assert_eq!(found, row("x", "local<-local"));
    // One after the other: nothing reads the first once the second is written.
    let found = rows(Case {
        body: vec![declare(&a, num(1)), call(&a), set(&b, num(2)), call(&b)],
        ..Case::default()
    });
    assert!(found.is_empty(), "{found:?}");
    // In a loop the first is read again after the second is written.
    let found = rows(Case {
        body: vec![
            declare(&a, num(1)),
            Statement::While {
                condition: num(1),
                body: vec![call(&a), set(&b, num(2)), call(&b)],
            },
        ],
        ..Case::default()
    });
    assert_eq!(found, row("x", "local<-local"));
}

// A labelled block runs once, unlike the loop it is stored as, and a `break` to it
// takes what the place holds to the end of the block.
#[test]
fn a_labelled_block_is_no_loop() {
    let (a, b) = (reg("x", 1), reg("x", 2));
    let block = |body| Statement::DoWhile {
        body,
        condition: Expression::unary(
            crate::ir::UnaryOp::Not,
            Expression::Value(Value::Constant(Constant::String("label0".into()))),
        ),
    };
    let found = rows(Case {
        body: vec![
            declare(&a, num(1)),
            block(vec![call(&a), set(&b, num(2)), call(&b)]),
        ],
        ..Case::default()
    });
    assert!(found.is_empty(), "{found:?}");
    let leave = |v: &Var| Statement::If {
        condition: num(1),
        then_body: vec![set(v, num(2)), Statement::Break(Some("label0".into()))],
        else_body: vec![],
    };
    let found = rows(Case {
        body: vec![
            declare(&a, num(1)),
            block(vec![leave(&b), call(&a)]),
            call(&a),
        ],
        ..Case::default()
    });
    assert_eq!(found, row("x", "local<-local"));
}

// Two parameters named alike: the second prints as `x2` in the signature and as
// `x` in the body.
#[test]
fn two_parameters_of_one_spelling() {
    let found = rows(Case {
        params: &["x", "x2"],
        body: vec![call(&param("x", OUTER, 0)), call(&param("x", OUTER, 1))],
        ..Case::default()
    });
    assert_eq!(found, row("x", "param<-param"));
}

// `let x = 1; { let x = 2; f(x); } f(x)`: each reads its own.
#[test]
fn a_block_that_shadows_correctly_is_not_reported() {
    let (a, b) = (reg("x", 1), reg("x", 2));
    let found = rows(Case {
        body: vec![
            declare(&a, num(1)),
            Statement::Block(vec![declare(&b, num(2)), call(&b)]),
            call(&a),
        ],
        ..Case::default()
    });
    assert!(found.is_empty(), "{found:?}");
    let found = rows(Case {
        body: vec![
            declare(&a, num(1)),
            Statement::Block(vec![declare(&b, num(2)), call(&a)]),
        ],
        ..Case::default()
    });
    assert_eq!(found, row("x", "local<-local"));
}

// `<slot x> = x` for a parameter `x`, dropped because the slot took the
// parameter's name: a closure reads the slot and finds the parameter.
#[test]
fn a_parameter_merged_with_its_slot() {
    let (s, p) = (slot("x", 0), param("x", OUTER, 0));
    let case = |record, more: Vec<Statement>| Case {
        params: &["x"],
        body: [vec![Statement::Expr(function(None))], more].concat(),
        inner: (&[], "function() {}", vec![call(&s)]),
        record,
        ..Case::default()
    };
    let dropped = || Record {
        dropped: vec![(s.identity().unwrap(), p.identity().unwrap())],
        ..Record::default()
    };
    let found = rows(case(dropped(), Vec::new()));
    assert!(found.is_empty(), "{found:?}");
    // No store between the two was dropped: nothing says they are one.
    assert_eq!(
        rows(case(Record::default(), Vec::new())),
        row("x", "param<-slot")
    );
    // The parameter moves on after the store: the slot keeps the old value.
    assert_eq!(
        rows(case(dropped(), vec![set(&p, num(3))])),
        row("x", "param<-slot")
    );
}

// Two variables that both hold `this`.
#[test]
fn two_variables_with_one_fixed_value() {
    let (a, b) = (reg("self", 1), slot("self", 0));
    let this = || Expression::Value(Value::This);
    let found = rows(Case {
        body: vec![declare(&a, this()), set(&b, this()), call(&a), call(&b)],
        ..Case::default()
    });
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn a_reference_without_identity_is_counted() {
    let v = Var::from("x");
    let ctx = ClosureContext::new();
    let (bodies, texts, origin, unnamed) = Default::default();
    let program = Program {
        ctx: &ctx,
        bodies: &bodies,
        texts: &texts,
        unnamed: &unnamed,
        origin: &origin,
        stores: Stores::default(),
        module_slots: HashMap::new(),
        rendered: true,
    };
    let found = check_root(
        &program,
        &Root {
            func: OUTER,
            params: &["x".to_string()],
            stmts: &[call(&v)],
            text: "",
            module: None,
            merged: Vec::new(),
        },
    );
    assert!(found.rows.is_empty());
    assert_eq!((found.coverage.bare_refs, found.coverage.resolved), (1, 1));
}

// One body created by two functions carries the first creator's slots. Here it
// runs on this function's scope, so its slot 0 is this function's slot 0, and
// a parameter of the same name still hides it.
#[test]
fn a_shared_body_reads_the_scope_of_the_creator_printing_it() {
    const OTHER: u32 = 9;
    let stamped = Var::with_slot(
        "navigation",
        Some(SlotRef {
            owner: OTHER,
            slot: 0,
        }),
    );
    let case = |shared: bool, n: u32, params| {
        let mut ctx = ClosureContext::new();
        if shared {
            let creators = [OTHER, OUTER].map(|g| (g, [(g, None)].into()));
            ctx.shared_creations.insert(INNER, creators.into());
        }
        Case {
            body: vec![
                declare(&slot("navigation", n), num(1)),
                declare(&reg("render", 1), function(None)),
            ],
            inner: (params, "function() {}", vec![call(&stamped)]),
            ctx,
            ..Case::default()
        }
    };
    assert!(rows(case(true, 0, &[])).is_empty());
    assert_eq!(rows(case(true, 1, &[])), row("navigation", "local<-slot"));
    assert_eq!(
        rows(case(false, 0, &[])),
        row("navigation", "local<-capture")
    );
    let hidden = rows(case(true, 0, &["navigation"]));
    assert_eq!(hidden, row("navigation", "param<-capture"));
}

// A helper is counted under the function it makes, whatever number it got.
#[test]
fn a_helper_has_the_same_key_under_another_number() {
    let key = |helper: u32| {
        let mut ctx = ClosureContext::default();
        for f in [INNER, INNER + 1] {
            let made = ctx.shared_creations.entry(f).or_default();
            made.insert(helper, Default::default());
        }
        let v = Var::with_slot(
            "x",
            Some(SlotRef {
                owner: helper,
                slot: 3,
            }),
        );
        variable_key(&Ident::of(&v), &ctx)
    };
    assert_eq!(key(0x3800_0000), "slot around F8:3");
    assert_eq!(key(0x3800_0007), "slot around F8:3");
}

// Two variables under one `let`, a read of the first after the second is stored.
// Each reads its own stores, so each can have a name. One that is never stored
// here stands on the other's value: its store was dropped as `x = x`.
#[test]
fn variables_that_stand_alone_come_apart() {
    let (a, b) = (reg("x", 1), reg("x", 2));
    let apart = |body| {
        let mut found = findings(Case {
            body,
            ..Case::default()
        });
        assert_eq!(found.hidden.len(), 1, "{:?}", found.hidden);
        found.hidden.remove(0).apart
    };
    let ids = |v: &Var| vec![v.identity().unwrap()];
    assert_eq!(
        apart(vec![
            declare(&a, num(1)),
            set(&b, num(2)),
            call(&b),
            call(&a)
        ]),
        [ids(&a), ids(&b)]
    );
    assert!(apart(vec![declare(&a, num(1)), call(&a), call(&b)]).is_empty());
}

// `let x; if (1) { x = 1; f(() => x()); } x(other) = 2; x(other)()`: the closure is
// made with its own variable there. That the `if` can be passed by says nothing of it.
#[test]
fn a_closure_made_in_a_branch_stands_on_its_own_value() {
    let (a, b) = (slot("x", 1), slot("x", 2));
    let undefined = Expression::Value(Value::Constant(Constant::Undefined));
    let mut found = findings(Case {
        body: vec![
            declare(&Var::from("x"), undefined),
            Statement::If {
                condition: num(1),
                then_body: vec![set(&a, num(1)), Statement::Expr(function(None))],
                else_body: Vec::new(),
            },
            set(&b, num(2)),
            call(&b),
        ],
        inner: (&[], "function() {}", vec![call(&a)]),
        ..Case::default()
    });
    assert_eq!(found.hidden.len(), 1, "{:?}", found.hidden);
    let ids = |v: &Var| vec![v.identity().unwrap()];
    assert_eq!(found.hidden.remove(0).apart, [ids(&a), ids(&b)]);
}
