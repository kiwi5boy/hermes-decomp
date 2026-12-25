// Which name wins for a parameter, through the whole of `run_ipa`.

use super::*;
use crate::ir::{
    AssignTarget, Binding, Constant, Expression, ObjectProperty, PropertyKey, Statement, Value,
};

fn var(name: &str) -> Expression {
    Expression::Value(Value::Binding(Binding::Variable(name.into())))
}

fn param(i: u32) -> Expression {
    Expression::Value(Value::Parameter(i))
}

fn member(object: Expression, name: &str) -> Expression {
    Expression::Member {
        object: Box::new(object),
        property: PropertyKey::Ident(name.into()),
        optional: false,
    }
}

// `callee(undefined, ...args)`: IPA runs before the `this` slot is stripped.
fn call(callee: &str, args: Vec<Expression>) -> Statement {
    let mut arguments = vec![Expression::Value(Value::Constant(Constant::Undefined))];
    arguments.extend(args);
    Statement::Expr(Expression::Call {
        callee: Box::new(var(callee)),
        arguments,
    })
}

fn set(name: &str, value: Expression) -> Statement {
    Statement::Assign {
        target: AssignTarget::Binding(Binding::Variable(name.into())),
        value,
    }
}

fn keyed(key: &str, value: Expression) -> Statement {
    Statement::Return(Some(Expression::Object {
        properties: vec![ObjectProperty {
            key: PropertyKey::Ident(key.into()),
            value,
        }],
    }))
}

// Bodies by function name; ids follow the order given.
fn names_of(functions: Vec<(&str, Vec<Statement>)>) -> Vec<Vec<Option<String>>> {
    let mut index = FunctionNameIndex::new();
    let mut bodies = BTreeMap::new();
    let count = functions.len() as u32;
    for (id, (name, body)) in functions.into_iter().enumerate() {
        index.insert(name.to_string(), vec![id as u32]);
        bodies.insert(id as u32, body);
    }
    let mut analysis = run_ipa(&bodies, &MetroRegistry::new(), &index);
    analysis.name_by_builtins();
    (0..count)
        .map(|id| analysis.param_names.get(&id).cloned().unwrap_or_default())
        .collect()
}

fn first(names: &[Option<String>]) -> Option<&str> {
    names.first().and_then(|n| n.as_deref())
}

// Discord's `mergeVoiceState`: called with a for-of variable nothing named, and
// reading `.userId` off it. Neither is the parameter's name.
#[test]
fn neither_a_loop_placeholder_nor_a_member_names_the_parameter() {
    let names = names_of(vec![
        ("caller", vec![call("merge", vec![var("item10010")])]),
        (
            "merge",
            vec![
                call("update", vec![member(param(0), "userId")]),
                Statement::Return(Some(member(param(0), "channelId"))),
            ],
        ),
        ("update", vec![]),
    ]);
    assert_eq!(first(&names[1]), None);
    // The member itself is what `update` gets.
    assert_eq!(first(&names[2]), Some("userId"));
}

#[test]
fn a_member_read_loses_to_the_name_passed() {
    let names = names_of(vec![
        ("caller", vec![call("f", vec![var("voiceState")])]),
        (
            "f",
            vec![Statement::Return(Some(member(param(0), "userId")))],
        ),
    ]);
    assert_eq!(first(&names[1]), Some("voiceState"));
}

// `t = p.userId; g(t)`: `g` takes the member, not `p`, so `g`'s name does not
// come back to `p`.
#[test]
fn a_member_passed_on_does_not_name_its_object() {
    let names = names_of(vec![
        (
            "f",
            vec![
                set("t", member(param(0), "userId")),
                call("g", vec![var("t")]),
            ],
        ),
        ("g", vec![keyed("userId", param(0))]),
    ]);
    assert_eq!(first(&names[0]), None);
    assert_eq!(first(&names[1]), Some("userId"));
}

// The parameter itself passed on: both ends hold one value.
#[test]
fn a_key_name_reaches_the_parameter_forwarded_to_it() {
    let names = names_of(vec![
        ("f", vec![call("g", vec![param(0)])]),
        ("g", vec![keyed("guildId", param(0))]),
    ]);
    assert_eq!(first(&names[0]), Some("guildId"));
}

#[test]
fn a_callback_role_survives_a_member_read() {
    let f = Expression::Function {
        id: crate::ir::FunctionId(1),
        name: None,
        is_async: false,
        is_generator: false,
        is_arrow: true,
        env: None,
    };
    let names = names_of(vec![
        (
            "caller",
            vec![Statement::Expr(Expression::Call {
                callee: Box::new(member(var("users"), "map")),
                arguments: vec![var("users"), f],
            })],
        ),
        (
            "",
            vec![Statement::Return(Some(member(param(0), "guildId")))],
        ),
    ]);
    assert_eq!(first(&names[1]), Some("item"));
}

// Both parameters forwarded to one: each gets its name over its own link.
#[test]
fn two_parameters_never_share_a_name() {
    let names = names_of(vec![
        (
            "matches",
            vec![call("split", vec![param(0)]), call("split", vec![param(1)])],
        ),
        ("split", vec![keyed("path", param(0))]),
    ]);
    assert_eq!(
        names[0],
        vec![Some("path".to_string()), Some("path2".to_string())]
    );
}

// `f(Object)` says nothing of the parameter, and the name would hide the global.
#[test]
fn a_global_never_names_a_parameter() {
    let names = names_of(vec![
        ("caller", vec![call("f", vec![var("Object")])]),
        ("f", vec![]),
    ]);
    assert_eq!(first(&names[1]), None);
}

// `start(p)` and `f(ImageFilter)` call one helper: what the second passes says
// nothing of `p` (Sentry's `startProfileForSpan`). Callers that agree do.
#[test]
fn one_callers_word_does_not_reach_another_caller() {
    let helper = |passed: Vec<&str>| {
        let mut functions = vec![
            ("start", vec![call("helper", vec![param(0)])]),
            ("helper", vec![call("inner", vec![param(0)])]),
            ("inner", vec![]),
        ];
        for name in passed {
            functions.push(("f", vec![call("helper", vec![var(name)])]));
        }
        names_of(functions)
    };
    let one = helper(vec!["ImageFilter"]);
    assert_eq!(first(&one[0]), None);
    assert_eq!(first(&one[1]), Some("ImageFilter"));
    assert_eq!(first(&one[2]), Some("ImageFilter"));
    assert_eq!(first(&helper(vec!["span", "filter", "span"])[0]), None);
    assert_eq!(first(&helper(vec!["span", "span"])[0]), Some("span"));
}

// The same, where the call says the word: `useQueryClient(p)` is given a query
// client by all its callers. `getRootSpan(p)` returns the root span.
#[test]
fn one_callers_word_goes_up_where_the_called_name_has_it() {
    let caller_of = |callee: &'static str, passed: &str| {
        let names = names_of(vec![
            ("useQuery", vec![call(callee, vec![param(0)])]),
            (callee, vec![]),
            ("other", vec![call(callee, vec![var(passed)])]),
        ]);
        first(&names[0]).map(str::to_string)
    };
    assert_eq!(
        caller_of("useQueryClient", "queryClient").as_deref(),
        Some("queryClient")
    );
    assert_eq!(
        caller_of("useQueryClient", "client2").as_deref(),
        Some("client")
    );
    assert_eq!(caller_of("getRootSpan", "rootSpan"), None);
    assert_eq!(caller_of("useQueryClient", "options"), None);
}

// `Object.keys(o).forEach((p) => Object.defineProperty(exports, p, ...))`: the
// builtin says more than the callback's role, and less than any other name.
#[test]
fn a_builtin_names_what_nothing_else_does() {
    let builtin = |path: &[&str], args: Vec<Expression>| {
        let callee = path.iter().fold(Expression::Value(Value::Global), |e, n| {
            Expression::member(e, n)
        });
        let mut arguments = vec![Expression::Value(Value::Constant(Constant::Undefined))];
        arguments.extend(args);
        Statement::Expr(Expression::Call {
            callee: Box::new(callee),
            arguments,
        })
    };
    let timer = || builtin(&["setTimeout"], vec![param(0), param(1)]);
    let later = |body: Vec<Statement>| names_of(vec![("later", body)]).remove(0);
    let some = |n: &str| Some(n.to_string());
    assert_eq!(later(vec![timer()]), [some("callback"), some("delay")]);
    // Another name stays.
    assert_eq!(
        later(vec![timer(), keyed("onClose", param(0))]),
        [some("onClose"), some("delay")]
    );
    // Two builtins that differ.
    assert_eq!(
        later(vec![timer(), builtin(&["JSON", "parse"], vec![param(0)])]),
        [None, some("delay")]
    );
    // The function reads a global of the name.
    let read = Expression::member(Expression::Value(Value::Global), "delay");
    let names = later(vec![timer(), Statement::Expr(read)]);
    assert_eq!(names.get(1).cloned().flatten(), None);

    let f = Expression::Function {
        id: crate::ir::FunctionId(1),
        name: None,
        is_async: false,
        is_generator: false,
        is_arrow: true,
        env: None,
    };
    let names = names_of(vec![
        (
            "caller",
            vec![Statement::Expr(Expression::Call {
                callee: Box::new(member(var("keys"), "forEach")),
                arguments: vec![var("keys"), f],
            })],
        ),
        (
            "",
            vec![builtin(
                &["Object", "defineProperty"],
                vec![var("exports"), param(0)],
            )],
        ),
    ]);
    assert_eq!(first(&names[1]), Some("key"));
}

// A bundle with functions called `defineProperty`, `split`, `parseInt` and `load`:
// which of `callee`'s calls reaches one, by the name its parameter takes.
fn links_to(body: Vec<Statement>, target: &str) -> bool {
    let names = names_of(vec![("caller", body), (target, vec![])]);
    first(&names[1]) == Some("wanted")
}

fn method_call(callee: Expression) -> Statement {
    let undefined = Expression::Value(Value::Constant(Constant::Undefined));
    Statement::Expr(Expression::Call {
        callee: Box::new(callee),
        arguments: vec![undefined, member(var("source"), "wanted")],
    })
}

#[test]
fn a_call_to_a_builtin_is_not_one_to_the_bundles_function_of_its_name() {
    let global = |name: &str| member(Expression::Value(Value::Global), name);
    let object = || member(global("Object"), "defineProperty");
    assert!(!links_to(vec![method_call(object())], "defineProperty"));
    // Through a local that holds the builtin, or its object.
    let held = vec![
        set("defineProperty", object()),
        method_call(var("defineProperty")),
    ];
    assert!(!links_to(held, "defineProperty"));
    let base = vec![
        set("base", global("Object")),
        method_call(member(var("base"), "defineProperty")),
    ];
    assert!(!links_to(base, "defineProperty"));
    // A method of any string, and a global function.
    let split = |on: Expression| vec![method_call(member(on, "split"))];
    assert!(!links_to(split(var("text")), "split"));
    assert!(!links_to(vec![method_call(global("parseInt"))], "parseInt"));
}

#[test]
fn a_call_that_may_be_the_bundles_own_still_links() {
    let global = |name: &str| member(Expression::Value(Value::Global), name);
    let own = |on: Expression, name: &str| links_to(vec![method_call(member(on, name))], name);
    assert!(own(var("helpers"), "defineProperty"));
    assert!(own(var("router"), "push"));
    assert!(own(Expression::Value(Value::This), "split"));
    // React Native defines this one, and a polyfill is the bundle's function.
    let handler = member(global("ErrorUtils"), "setGlobalHandler");
    assert!(links_to(vec![method_call(handler)], "setGlobalHandler"));
    assert!(links_to(vec![method_call(global("fetch"))], "fetch"));
    assert!(links_to(
        vec![method_call(var("defineProperty"))],
        "defineProperty"
    ));
}

#[test]
fn a_number_in_a_string_names_nothing() {
    let passed = |text: &str| {
        let text = Expression::Value(Value::Constant(Constant::String(text.into())));
        first(&names_of(vec![("caller", vec![call("f", vec![text])]), ("f", vec![])])[1])
            .map(str::to_string)
    };
    assert_eq!(passed("0b1"), None);
    assert_eq!(passed("purchase"), Some("purchase".into()));
}
