// Babel's ES5 classes, printed as the classes they were:
//
//   class X { constructor() { _classCallCheck(this, X); return _callSuper(this, X, args); } }
//   _inherits(X, Parent);
//   return _createClass(X, [{ key: "m", value: function m() {} }], [statics]);
//
// becomes `class X extends Parent { constructor() { return super(...args); } m() {} }`.
// Under a `class X` the calls do not run: `_inherits` replaces the constructor's
// `prototype`, which is read-only on a class. A helper is known by its body, however the
// module reaches it. A class is rebuilt whole or left as it is, with the reason logged
// (`classes=debug`).
use crate::ir::{
    AssignTarget, Binding, ClassMethod, Constant, Expression, LocalRef, MethodKind, MutVisitor,
    PropertyKey, SlotRef, Statement, Value, Var, VarKind, Visitor,
};
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};

type Bodies = BTreeMap<u32, Vec<Statement>>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Helper {
    ClassCallCheck,
    Inherits,
    CreateClass,
    CallSuper,
    CreateSuper,
    PossibleReturn,
    GetPrototypeOf,
}

// What an expression is, as far as finding a helper needs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Means {
    Function(u32),
    Module(u32),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Key {
    Slot(SlotRef),
    Local(LocalRef),
}

fn key(v: &Var) -> Option<Key> {
    v.slot.map(Key::Slot).or(v.local.map(Key::Local))
}

struct Index {
    helpers: BTreeMap<u32, Helper>,
    // Functions that read `__esModule`: `_interopRequireDefault` and its like.
    interop: BTreeSet<u32>,
    // What a variable stored once was stored from; `None` once it is stored again.
    stores: HashMap<Key, Option<Expression>>,
    // `module.exports` of each module, by module id.
    exports: BTreeMap<u32, Expression>,
    // `exports.name` of each, with the factory.
    named: HashMap<(u32, String), (u32, Expression)>,
    // The arguments of a function called where it is made, with the function around.
    given: HashMap<u32, (u32, Vec<Expression>)>,
}

struct Facts {
    text: BTreeSet<&'static str>,
    returns_first: bool,
}

const MARKS: [&str; 10] = [
    "Cannot call a class as a function",
    "Super expression must either be null or a function",
    "__esModule",
    "defineProperty",
    "prototype",
    "writable",
    "construct",
    "apply",
    "Derived constructors may only return object or undefined",
    "getPrototypeOf",
];

fn facts(body: &[Statement]) -> Facts {
    struct Find<'a>(&'a mut BTreeSet<&'static str>);
    impl Find<'_> {
        fn note(&mut self, s: &str) {
            self.0.extend(MARKS.iter().find(|m| **m == s));
        }
    }
    impl<'b> Visitor<'b> for Find<'_> {
        fn visit_expression(&mut self, e: &'b Expression) {
            match e {
                Expression::Value(Value::Constant(Constant::String(s))) => self.note(s),
                Expression::Member {
                    property: PropertyKey::Ident(p) | PropertyKey::String(p),
                    ..
                } => self.note(p),
                Expression::Object { properties } => {
                    for p in properties {
                        if let PropertyKey::Ident(k) | PropertyKey::String(k) = &p.key {
                            self.note(k);
                        }
                    }
                }
                _ => {}
            }
            self.walk_expression(e);
        }
    }
    let mut text = BTreeSet::new();
    body.iter().for_each(|s| Find(&mut text).visit_statement(s));
    let first = |e: &Expression| match e {
        Expression::Value(Value::Parameter(0)) => true,
        Expression::Value(Value::Binding(Binding::Variable(v))) => {
            v.local.is_some_and(|l| l.param_index() == Some(0))
        }
        _ => false,
    };
    let returns_first = match body.last() {
        Some(Statement::Return(Some(e))) => {
            first(e)
                || matches!(e, Expression::Call { arguments, .. } if arguments.first().is_some_and(first))
        }
        _ => false,
    };
    Facts {
        text,
        returns_first,
    }
}

// `_possibleConstructorReturn` before Babel 7.9: the second argument when it is an object
// or a function, else the first, once `_assertThisInitialized` or its text has checked it.
fn older_possible_return(body: &[Statement], returns_first: bool) -> bool {
    #[derive(Default)]
    struct Find {
        object: bool,
        function: bool,
        unset: bool,
        checks_first: bool,
        returns_second: bool,
    }
    let is = |e: &Expression, i: u32| match e {
        Expression::Value(Value::Parameter(p)) => *p == i,
        e => variable(e).is_some_and(|v| v.local.is_some_and(|l| l.param_index() == Some(i))),
    };
    struct Walk<'f>(Find, &'f dyn Fn(&Expression, u32) -> bool);
    impl<'b> Visitor<'b> for Walk<'_> {
        fn visit_statement(&mut self, s: &'b Statement) {
            if let Statement::Return(Some(e)) = s {
                self.0.returns_second |= (self.1)(e, 1);
            }
            self.walk_statement(s);
        }
        fn visit_expression(&mut self, e: &'b Expression) {
            match e {
                Expression::Value(Value::Constant(Constant::String(s))) => match s.as_str() {
                    "object" => self.0.object = true,
                    "function" => self.0.function = true,
                    s => self.0.unset |= s.starts_with("this hasn't been initialised"),
                },
                Expression::Call { arguments, .. } => {
                    self.0.checks_first |= matches!(arguments.as_slice(), [a] if (self.1)(a, 0));
                }
                _ => {}
            }
            self.walk_expression(e);
        }
    }
    let mut walk = Walk(Find::default(), &is);
    body.iter().for_each(|s| walk.visit_statement(s));
    let f = walk.0;
    f.object && f.function && (f.unset || f.checks_first && f.returns_second && returns_first)
}

fn helper_of(body: &[Statement]) -> (Option<Helper>, bool) {
    let f = facts(body);
    let has = |m: &str| f.text.contains(m);
    let helper = if has(MARKS[0]) {
        Some(Helper::ClassCallCheck)
    } else if has(MARKS[1]) {
        Some(Helper::Inherits)
    } else if has("construct") && has("apply") && f.returns_first {
        Some(Helper::CallSuper)
    } else if has(MARKS[8]) || older_possible_return(body, f.returns_first) {
        Some(Helper::PossibleReturn)
    } else if has("getPrototypeOf") && !has("defineProperty") && !has("construct") {
        Some(Helper::GetPrototypeOf)
    } else if has("defineProperty") && has("prototype") && has("writable") && f.returns_first {
        Some(Helper::CreateClass)
    } else {
        None
    };
    (helper, has("__esModule"))
}

impl Index {
    fn new(all_ir: &Bodies, factories: &BTreeMap<u32, u32>) -> Self {
        let mut index = Index {
            helpers: BTreeMap::new(),
            interop: BTreeSet::new(),
            stores: HashMap::new(),
            exports: BTreeMap::new(),
            named: HashMap::new(),
            given: HashMap::new(),
        };
        // A helper is a few statements; a body that merely holds one's text is longer.
        let helpers: Vec<_> = all_ir
            .par_iter()
            .filter(|(f, body)| body.len() <= 12 && !factories.contains_key(f))
            .map(|(&f, body)| (f, helper_of(body)))
            .collect();
        for (f, (helper, interop)) in helpers {
            if let Some(h) = helper {
                index.helpers.insert(f, h);
            }
            if interop {
                index.interop.insert(f);
            }
        }
        // `_createSuper(X)`, Babel 7.9 to 7.22, returns the function that calls the parent.
        let makers: Vec<u32> = (all_ir.par_iter())
            .filter(|(f, body)| body.len() <= 6 && !index.helpers.contains_key(f))
            .filter(|(_, body)| {
                let Some(Statement::Return(Some(Expression::Function { id, .. }))) = body.last()
                else {
                    return false;
                };
                all_ir.get(&id.0).is_some_and(|inner| {
                    let text = facts(inner).text;
                    inner.len() <= 12 && text.contains("construct") && text.contains("apply")
                })
            })
            .map(|(&f, _)| f)
            .collect();
        for f in makers {
            index.helpers.insert(f, Helper::CreateSuper);
        }
        struct Stores<'a>(&'a mut HashMap<Key, Option<Expression>>);
        impl Stores<'_> {
            fn note(&mut self, v: &Var, value: &Expression) {
                let Some(k) = key(v) else { return };
                // `let x;` ahead of the store that fills it.
                if matches!(
                    value,
                    Expression::Value(Value::Constant(Constant::Undefined))
                ) {
                    return;
                }
                self.0
                    .entry(k)
                    .and_modify(|e| {
                        if e.as_ref() != Some(value) {
                            *e = None;
                        }
                    })
                    .or_insert_with(|| Some(value.clone()));
            }
        }
        impl<'b> Visitor<'b> for Stores<'_> {
            fn visit_statement(&mut self, s: &'b Statement) {
                match s {
                    Statement::Let { name, value, .. } => self.note(name, value),
                    Statement::Assign {
                        target: AssignTarget::Binding(Binding::Variable(v)),
                        value,
                    } => self.note(v, value),
                    _ => {}
                }
                self.walk_statement(s);
            }
        }
        struct Given<'a>(u32, &'a mut HashMap<u32, (u32, Vec<Expression>)>);
        impl<'b> Visitor<'b> for Given<'_> {
            fn visit_expression(&mut self, e: &'b Expression) {
                if let Expression::Call { callee, arguments } = e {
                    if let Expression::Function { id, .. } = callee.as_ref() {
                        self.1.insert(id.0, (self.0, arguments.clone()));
                    }
                }
                self.walk_expression(e);
            }
        }
        let found: Vec<_> = all_ir
            .par_iter()
            .map(|(&f, body)| {
                let (mut given, mut stores) = (HashMap::new(), HashMap::new());
                let mut v = Given(f, &mut given);
                body.iter().for_each(|s| v.visit_statement(s));
                let mut v = Stores(&mut stores);
                body.iter().for_each(|s| v.visit_statement(s));
                (f, given, stores)
            })
            .collect();
        for (f, given, stores) in found {
            index.given.extend(given);
            for (k, value) in stores {
                // A helper that replaces itself when first called (`_getPrototypeOf`)
                // with one that does the same.
                if matches!(index.stores.get(&k), Some(Some(Expression::Function { id, .. })) if id.0 == f)
                {
                    continue;
                }
                (index.stores.entry(k))
                    .and_modify(|e| {
                        if *e != value {
                            *e = None;
                        }
                    })
                    .or_insert(value);
            }
        }
        for (f, body) in all_ir {
            if let Some(&module) = factories.get(f) {
                for s in body {
                    if let Statement::Assign {
                        target: AssignTarget::Member { property, .. },
                        value,
                    } = s
                    {
                        if property == "exports" {
                            index.exports.insert(module, value.clone());
                        } else {
                            (index.named).insert((module, property.clone()), (*f, value.clone()));
                        }
                    }
                }
            }
        }
        index
    }

    fn means(&self, e: &Expression, depth: u32) -> Option<Means> {
        if depth > 12 {
            return None;
        }
        match e {
            Expression::Function { id, .. } => Some(Means::Function(id.0)),
            Expression::Value(Value::Binding(Binding::Variable(v))) => {
                let value = self.stores.get(&key(v)?)?.as_ref()?;
                self.means(value, depth + 1)
            }
            Expression::Member {
                object,
                property: PropertyKey::Ident(p),
                ..
            } if p == "default" || p == "exports" => self.means(object, depth + 1),
            Expression::Call { callee, arguments } => match arguments.as_slice() {
                [Expression::Value(Value::Constant(Constant::Integer(id)))]
                    if is_require(callee) =>
                {
                    Some(Means::Module(*id as u32))
                }
                // `_interopRequireDefault(require(17))`
                [arg] => {
                    let through = self.function(callee, depth + 1)?;
                    self.interop
                        .contains(&through)
                        .then(|| self.means(arg, depth + 1))?
                }
                _ => None,
            },
            _ => None,
        }
    }

    fn function(&self, e: &Expression, depth: u32) -> Option<u32> {
        match self.means(e, depth)? {
            Means::Function(f) => Some(f),
            Means::Module(m) => match self.means(self.exports.get(&m)?, depth + 1)? {
                Means::Function(f) => Some(f),
                Means::Module(_) => None,
            },
        }
    }

    // The class `e` is in the body of `f`, through variables stored once, the parameters
    // and the result of a function called where it is made, and modules' exports.
    fn class_of(
        &self,
        e: &Expression,
        f: u32,
        names: &BTreeSet<(u32, String)>,
        all_ir: &Bodies,
        depth: u32,
    ) -> Option<(u32, String)> {
        if depth > 12 {
            return None;
        }
        let next = |e: &Expression, f: u32| self.class_of(e, f, names, all_ir, depth + 1);
        let given = |f: u32, i: u32| {
            let (around, args) = self.given.get(&f)?;
            next(args.get(i as usize)?, *around)
        };
        match e {
            Expression::Value(Value::Parameter(i)) => given(f, *i),
            Expression::Value(Value::Binding(Binding::Variable(v))) => {
                // A slot of the class's function, under the class's name: its store was
                // `X = X`, and is gone.
                let at = match (v.slot, v.local) {
                    (Some(slot), _) => slot.owner,
                    (_, Some(local)) => local.function,
                    _ => f,
                };
                let here = (at, v.name.clone());
                if names.contains(&here) {
                    return Some(here);
                }
                if let Some(i) = v.local.and_then(|l| l.param_index()) {
                    return given(at, i);
                }
                next(self.stores.get(&key(v)?)?.as_ref()?, at)
            }
            Expression::Call { callee, .. } => {
                let Expression::Function { id, .. } = callee.as_ref() else {
                    return None;
                };
                match all_ir.get(&id.0)?.last()? {
                    Statement::Return(Some(e)) => next(e, id.0),
                    _ => None,
                }
            }
            Expression::Member {
                object,
                property: PropertyKey::Ident(p),
                ..
            } => {
                let Means::Module(m) = self.means(object, depth + 1)? else {
                    return None;
                };
                let (factory, e) = self.named.get(&(m, p.clone()))?;
                next(e, *factory)
            }
            _ => None,
        }
    }

    // Whether `e` is the class `name`, or a local copy of it (`const tmp = X;`).
    fn is_class(&self, e: &Expression, name: &str) -> bool {
        variable(e).is_some_and(|v| {
            v.name == name
                || (key(v).and_then(|k| self.stores.get(&k)?.as_ref()))
                    .and_then(variable)
                    .is_some_and(|w| w.name == name)
        })
    }

    // The arguments of a call to `helper`.
    fn call<'e>(&self, e: &'e Expression, helper: Helper) -> Option<&'e [Expression]> {
        let Expression::Call { callee, arguments } = e else {
            return None;
        };
        // What `inlined_super` leaves.
        if helper == Helper::CallSuper
            && matches!(callee.as_ref(), Expression::Value(Value::Super))
            && matches!(arguments.as_slice(), [Expression::Value(Value::This), _, _])
        {
            return Some(arguments);
        }
        let f = self.function(callee, 0)?;
        (self.helpers.get(&f) == Some(&helper)).then_some(arguments)
    }
}

fn is_require(e: &Expression) -> bool {
    match e {
        Expression::Value(Value::Parameter(1)) => true,
        Expression::Value(Value::Binding(Binding::Variable(v))) => {
            v.local.is_some_and(|l| l.param_index() == Some(1)) || v.name == "require"
        }
        _ => false,
    }
}

fn variable(e: &Expression) -> Option<&Var> {
    match e {
        Expression::Value(Value::Binding(Binding::Variable(v))) => Some(v),
        _ => None,
    }
}

fn is_undefined(e: &Expression) -> bool {
    matches!(
        e,
        Expression::Value(Value::Constant(Constant::Undefined | Constant::Null))
    )
}

// The variable a statement gives a value, and the value.
fn store(s: &Statement) -> Option<(&Var, &Expression)> {
    match s {
        Statement::Let { name, value, .. } => Some((name, value)),
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(v)),
            value,
        } => Some((v, value)),
        _ => None,
    }
}

// How often the statements name `name`, stores included.
fn mentions(stmts: &[Statement], name: &str) -> usize {
    struct Count<'n>(&'n str, usize);
    impl<'b> Visitor<'b> for Count<'_> {
        fn visit_expression(&mut self, e: &'b Expression) {
            self.1 += usize::from(variable(e).is_some_and(|v| v.name == self.0));
            self.walk_expression(e);
        }
        fn visit_statement(&mut self, s: &'b Statement) {
            self.1 += usize::from(store(s).is_some_and(|(v, _)| v.name == self.0));
            self.walk_statement(s);
        }
    }
    let mut c = Count(name, 0);
    stmts.iter().for_each(|s| c.visit_statement(s));
    c.1
}

// `X = X` or `X2 = X`: the class stored into the slot its methods read it from.
fn stores_itself(s: &Statement, name: &str) -> bool {
    store(s).is_some_and(|(_, e)| variable(e).is_some_and(|w| w.name == name))
}

// Whether the statements name the class, or a copy they make of it, other than in such
// a store.
fn uses_class(stmts: &[Statement], name: &str) -> bool {
    let copies = (stmts.iter())
        .filter(|s| stores_itself(s, name))
        .filter_map(|s| store(s).map(|(v, _)| v.name.as_str()));
    let names: BTreeSet<&str> = copies.chain([name]).collect();
    (stmts.iter()).any(|s| {
        !stores_itself(s, name) && (names.iter()).any(|n| mentions(std::slice::from_ref(s), n) > 0)
    })
}

#[derive(Default, Debug)]
pub struct Census {
    pub rebuilt: usize,
    pub left: BTreeMap<&'static str, usize>,
    // Classes that are functions again.
    pub functions: usize,
}

struct Plan {
    list: Vec<Statement>,
    ctor: Option<(u32, Vec<Statement>)>,
}

// `factories`: the module each factory function is.
pub fn rebuild_babel_classes(all_ir: &mut Bodies, factories: &BTreeMap<u32, u32>) -> Census {
    let mut census = Census::default();
    let index = Index::new(all_ir, factories);
    let any = |h| index.helpers.values().any(|&k| k == h);
    if !any(Helper::CreateClass) && !any(Helper::Inherits) {
        census.functions = classes_called(all_ir, &index, BTreeSet::new());
        return census;
    }
    // hermesc inlines a function that makes a class where it is called, and those classes
    // share their constructor: each is read from what it was, and with one of them left
    // the others are too, the constructor being one function.
    let mut refused: BTreeSet<(u32, String)> = BTreeSet::new();
    let (round, lists, constructors, broken) = loop {
        let mut round = Census::default();
        let mut lists: BTreeMap<u32, Vec<Statement>> = BTreeMap::new();
        let mut constructors: BTreeMap<u32, Vec<Statement>> = BTreeMap::new();
        let mut made_by: Vec<(u32, (u32, String))> = Vec::new();
        let mut broken: BTreeSet<(u32, String)> = BTreeSet::new();
        let mut kept: BTreeSet<u32> = BTreeSet::new();
        for (&f, body) in all_ir.iter() {
            for s in body {
                let Statement::Class { name, methods, .. } = s else {
                    continue;
                };
                let name = &name.name;
                let list = lists.get(&f).unwrap_or(body);
                let result = if refused.contains(&(f, name.clone())) {
                    Err("it shares its constructor with a class that is left")
                } else {
                    rebuild(list, name, all_ir, &index)
                };
                match result {
                    Ok(Some(plan)) => {
                        round.rebuilt += 1;
                        lists.insert(f, plan.list);
                        if let Some((c, body)) = plan.ctor {
                            made_by.push((c, (f, name.clone())));
                            constructors.insert(c, body);
                        }
                    }
                    Ok(None) => {}
                    Err(why) => {
                        log::debug!(target: "classes", "F{f} {name} is left: {why}");
                        *round.left.entry(why).or_default() += 1;
                        broken.insert((f, name.clone()));
                        kept.extend(methods.iter().filter_map(|m| match &m.value {
                            Expression::Function { id, .. }
                                if m.kind == MethodKind::Constructor =>
                            {
                                Some(id.0)
                            }
                            _ => None,
                        }));
                    }
                }
            }
        }
        let before = refused.len();
        refused.extend(
            (made_by.into_iter())
                .filter(|(c, _)| kept.contains(c))
                .map(|(_, class)| class),
        );
        if refused.len() == before {
            break (round, lists, constructors, broken);
        }
    };
    census.rebuilt = round.rebuilt;
    census.left = round.left;
    all_ir.extend(lists);
    all_ir.extend(constructors);
    census.functions = classes_called(all_ir, &index, broken);
    census
}

// A class something calls as a function was one (`Body.call(Request.prototype)`), and so
// was one left with an `_inherits` that replaces its `prototype`.
fn classes_called(
    all_ir: &mut Bodies,
    index: &Index,
    mut functions: BTreeSet<(u32, String)>,
) -> usize {
    let mut names: BTreeSet<(u32, String)> = BTreeSet::new();
    for (&f, body) in all_ir.iter() {
        for s in body {
            if let Statement::Class {
                name,
                super_class: None,
                ..
            } = s
            {
                names.insert((f, name.name.clone()));
            }
        }
    }
    struct Calls<'c> {
        f: u32,
        all_ir: &'c Bodies,
        index: &'c Index,
        names: &'c BTreeSet<(u32, String)>,
        out: &'c mut BTreeSet<(u32, String)>,
    }
    impl<'b> Visitor<'b> for Calls<'_> {
        fn visit_expression(&mut self, e: &'b Expression) {
            if let Expression::Call { callee, .. } = e {
                let called = match callee.as_ref() {
                    Expression::Member {
                        object,
                        property: PropertyKey::Ident(p),
                        ..
                    } if p == "call" || p == "apply" => object.as_ref(),
                    e => e,
                };
                let class = (self.index).class_of(called, self.f, self.names, self.all_ir, 0);
                self.out.extend(class);
            }
            self.walk_expression(e);
        }
    }
    let called: Vec<BTreeSet<(u32, String)>> = {
        let all_ir = &*all_ir;
        all_ir
            .par_iter()
            .map(|(&f, body)| {
                let mut out = BTreeSet::new();
                let mut calls = Calls {
                    f,
                    all_ir,
                    index,
                    names: &names,
                    out: &mut out,
                };
                body.iter().for_each(|s| calls.visit_statement(s));
                out
            })
            .collect()
    };
    functions.extend(called.into_iter().flatten());
    functions.extend(
        (names.iter())
            .filter(|(f, name)| extended(&all_ir[f], name, all_ir))
            .cloned(),
    );
    let mut count = 0;
    for (f, name) in functions {
        let Some(body) = all_ir.get_mut(&f) else {
            continue;
        };
        let found = (body.iter().enumerate()).find_map(|(i, s)| Some((i, as_function(s, &name)?)));
        if let Some((i, mut function)) = found {
            log::debug!(target: "classes", "F{f} {name} is a function");
            // `__extends(X, P)` makes the `prototype` the methods go on.
            let methods = function.split_off(1);
            let after = (body.iter()).rposition(|s| extends(s, &name));
            let after = after.unwrap_or(i).max(i) + 1;
            body.splice(after..after, methods);
            body.splice(i..=i, function);
            count += 1;
        }
    }
    count
}

// A call given the class and one thing more: `__extends(X, P)`, `_inherits(X, P)`.
fn extends(s: &Statement, name: &str) -> bool {
    let e = match s {
        Statement::Expr(e) => e,
        s => match store(s) {
            Some((_, e)) => e,
            None => return false,
        },
    };
    matches!(e, Expression::Call { arguments, .. }
        if matches!(arguments.as_slice(), [x, _]
            if variable(x).is_some_and(|v| v.name == name)))
}

// TypeScript's `__extends(X, _super)`, which replaces `X.prototype`, by what the
// constructor does: `_super.call(this, a) || this`.
fn extended(list: &[Statement], name: &str, all_ir: &Bodies) -> bool {
    struct CallsParent(bool, BTreeSet<String>);
    impl<'b> Visitor<'b> for CallsParent {
        fn visit_expression(&mut self, e: &'b Expression) {
            if let Expression::Call { callee, arguments } = e {
                self.0 |= matches!(callee.as_ref(), Expression::Member {
                        object,
                        property: PropertyKey::Ident(p),
                        ..
                    } if (p == "call" || p == "apply") && variable(object).is_some())
                    && arguments.first().is_some_and(|a| {
                        matches!(a, Expression::Value(Value::This))
                            || variable(a).is_some_and(|v| self.1.contains(&v.name))
                    });
            }
            self.walk_expression(e);
        }
    }
    let Some(ctor) = list.iter().find_map(|s| match s {
        Statement::Class {
            name: n, methods, ..
        } if n.name == name => (methods.iter())
            .find(|m| m.kind == MethodKind::Constructor)
            .map(|m| &m.value),
        _ => None,
    }) else {
        return false;
    };
    let Expression::Function { id, .. } = ctor else {
        return false;
    };
    let Some(body) = all_ir.get(&id.0) else {
        return false;
    };
    // `const self = this`
    let selves = (body.iter())
        .filter_map(store)
        .filter(|(_, e)| matches!(e, Expression::Value(Value::This)))
        .map(|(v, _)| v.name.clone());
    let mut parent = CallsParent(false, selves.collect());
    body.iter().for_each(|s| parent.visit_statement(s));
    parent.0 && list.iter().any(|s| extends(s, name))
}

// `function X() {}` and a store into `X.prototype` for each method. None for a class
// that says more.
fn as_function(s: &Statement, name: &str) -> Option<Vec<Statement>> {
    let Statement::Class {
        name: var,
        super_class: None,
        methods,
        ..
    } = s
    else {
        return None;
    };
    if var.name != name {
        return None;
    }
    let x = || Expression::Value(Value::Binding(Binding::Variable(var.clone())));
    let mut out = Vec::new();
    for m in methods {
        if !matches!(m.value, Expression::Function { .. }) {
            return None;
        }
        match m.kind {
            MethodKind::Constructor => out.insert(
                0,
                Statement::Let {
                    name: var.clone(),
                    value: m.value.clone(),
                    kind: VarKind::Const,
                },
            ),
            MethodKind::Method if !m.key.starts_with('#') => {
                let object = match m.is_static {
                    true => x(),
                    false => Expression::member(x(), "prototype"),
                };
                out.push(Statement::Assign {
                    target: AssignTarget::Member {
                        object,
                        property: m.key.clone(),
                        own: false,
                    },
                    value: m.value.clone(),
                });
            }
            _ => return None,
        }
    }
    matches!(out.first(), Some(Statement::Let { .. })).then_some(out)
}

fn rebuild(
    list: &[Statement],
    name: &str,
    all_ir: &Bodies,
    index: &Index,
) -> Result<Option<Plan>, &'static str> {
    let at = list
        .iter()
        .position(|s| matches!(s, Statement::Class { name: n, .. } if n.name == name))
        .ok_or("no class")?;
    let Statement::Class {
        name: var,
        super_class,
        constructor,
        methods,
    } = &list[at]
    else {
        return Err("no class");
    };
    let value_of = |s: &'_ Statement| match s {
        Statement::Expr(e) | Statement::Return(Some(e)) => Some(e.clone()),
        // `exports.default = _createClass(X, …)` too.
        Statement::Let { value, .. } | Statement::Assign { value, .. } => Some(value.clone()),
        _ => None,
    };
    let find = |h: Helper| {
        list.iter().enumerate().skip(at + 1).find_map(|(i, s)| {
            let e = value_of(s)?;
            let args = index.call(made_new(&e), h)?;
            let is_x = args.first().is_some_and(|x| index.is_class(x, name));
            is_x.then(|| (i, args.to_vec()))
        })
    };
    let inherits = find(Helper::Inherits);
    let creates = find(Helper::CreateClass);
    if inherits.is_none() && creates.is_none() {
        return Ok(None);
    }
    if super_class.is_some() {
        return Err("it extends already");
    }
    let mut gone: BTreeSet<usize> = BTreeSet::new();
    let mut methods = methods.clone();
    if methods.iter().any(|m| m.kind != MethodKind::Constructor) {
        return Err("it has methods already");
    }

    let mut parent = None;
    let mut place = at;
    if let Some((i, args)) = &inherits {
        let [_, p] = args.as_slice() else {
            return Err("_inherits takes other arguments");
        };
        if let Some((v, _)) = store(&list[*i]) {
            if mentions(list, &v.name) > 1 {
                return Err("the result of _inherits is used");
            }
        } else if matches!(list[*i], Statement::Return(_)) {
            return Err("the result of _inherits is used");
        }
        if uses_class(&list[at + 1..*i], name) {
            return Err("the class is used before its parent is known");
        }
        if creates.as_ref().is_some_and(|(c, _)| c < i) {
            return Err("_createClass comes before _inherits");
        }
        parent = Some(p.clone());
        place = *i;
    }

    // The methods. An entry a class body cannot say (a value that is no function
    // literal, a computed name) stays in the call.
    let mut result = None;
    let mut rest: [Vec<Option<Expression>>; 2] = Default::default();
    if let Some((i, args)) = &creates {
        for (n, is_static) in [(1, false), (2, true)] {
            let Some(arg) = args.get(n).filter(|a| !is_undefined(a)) else {
                continue;
            };
            for entry in elements(arg, &list[..*i], at + 1, &mut gone)? {
                match definition(&entry.value, is_static, all_ir) {
                    Ok(found) => {
                        gone.extend(entry.made_at);
                        gone.extend(entry.fills);
                        methods.extend(found);
                    }
                    Err(why) => {
                        log::debug!(target: "classes", "{name}: an entry stays: {why}");
                        if entry.made_at.is_none() && entry.element.has_side_effects() {
                            return Err("an entry that stays would run later");
                        }
                        rest[usize::from(is_static)].push(Some(entry.element));
                    }
                }
            }
        }
        result = Some(*i);
    }
    // `const S = _createSuper(X);`, which only the constructor calls.
    let maker = (parent.is_some())
        .then(|| find(Helper::CreateSuper))
        .flatten()
        .and_then(|(i, _)| Some((i, store(&list[i])?.0.clone())))
        .filter(|(i, v)| {
            *i > place && mentions(list, &v.name) == 1 + declared_unset(list, &v.name)
        });
    if let Some((i, v)) = &maker {
        gone.insert(*i);
        let unset =
            |s: &Statement| store(s).is_some_and(|(w, e)| w.name == v.name && is_undefined(e));
        gone.extend((0..list.len()).filter(|j| unset(&list[*j])));
    }
    if let Some((i, _)) = &creates {
        // The class now has its methods from the start.
        if (place + 1..*i).any(|j| !gone.contains(&j) && uses_class(&list[j..=j], name)) {
            return Err("the class is used before its methods are");
        }
    }

    // The constructor.
    let ctor = methods
        .iter()
        .position(|m| m.kind == MethodKind::Constructor)
        .ok_or("it has no constructor")?;
    let Expression::Function { id, .. } = &methods[ctor].value else {
        return Err("it has no constructor");
    };
    let id = id.0;
    let body = all_ir.get(&id).ok_or("it has no constructor")?;
    let body = match &maker {
        Some((_, v)) => super_through(body, name, v)?,
        None => body.clone(),
    };
    let own = shared_name(&body, name, id, all_ir, index);
    let body = constructor_body(
        &body,
        own.as_deref().unwrap_or(name),
        parent.is_some(),
        index,
    )?;
    let default = body.is_empty()
        || (parent.is_some()
            && matches!(body.as_slice(), [Statement::Return(Some(e))] if passes_all_on(e)));
    let mut changed = None;
    if default {
        methods.remove(ctor);
    } else {
        methods[ctor].body = Some(body.clone());
        changed = Some((id, body));
    }

    let class = Statement::Class {
        name: var.clone(),
        super_class: parent,
        constructor: constructor.clone(),
        methods,
    };
    let x = Expression::Value(Value::Binding(Binding::Variable(var.clone())));
    let mut out = Vec::with_capacity(list.len());
    for (i, s) in list.iter().enumerate() {
        if i == place {
            out.push(class.clone());
            let moved = list.get(at + 1..i).unwrap_or_default();
            out.extend((moved.iter()).filter(|s| stores_itself(s, name)).cloned());
        }
        if (at + 1..place).contains(&i) && stores_itself(s, name) {
            continue;
        }
        if i == at || Some(i) == inherits.as_ref().map(|(i, _)| *i) || gone.contains(&i) {
            continue;
        }
        if Some(i) == result {
            let mut s = s.clone();
            if let Some(e) = rest_of_call(&s, &rest) {
                match &mut s {
                    Statement::Expr(v) | Statement::Return(Some(v)) => *made_new_mut(v) = e,
                    Statement::Let { value, .. } | Statement::Assign { value, .. } => {
                        *made_new_mut(value) = e;
                    }
                    _ => return Err("the result of _createClass is out of reach"),
                }
                out.push(s);
                continue;
            }
            match &mut s {
                Statement::Expr(e) if matches!(e, Expression::New { .. }) => {
                    *made_new_mut(e) = x.clone();
                }
                Statement::Expr(_) => continue,
                Statement::Return(Some(e)) => *made_new_mut(e) = x.clone(),
                Statement::Let { value, .. } | Statement::Assign { value, .. } => {
                    *made_new_mut(value) = x.clone();
                }
                _ => return Err("the result of _createClass is out of reach"),
            }
            out.push(s);
            continue;
        }
        out.push(s.clone());
    }
    Ok(Some(Plan {
        list: out,
        ctor: changed,
    }))
}

// `_createClass(X, …)` in `new (_createClass(X, …))()`, a class made for one instance;
// any other expression is itself.
fn made_new(e: &Expression) -> &Expression {
    match e {
        Expression::New { callee, .. } if matches!(**callee, Expression::Call { .. }) => callee,
        e => e,
    }
}

fn made_new_mut(e: &mut Expression) -> &mut Expression {
    if std::ptr::eq(made_new(e), e) {
        return e;
    }
    match e {
        Expression::New { callee, .. } => callee,
        e => e,
    }
}

// The `_createClass` call of a statement with only the entries that stay.
fn rest_of_call(s: &Statement, rest: &[Vec<Option<Expression>>; 2]) -> Option<Expression> {
    if rest.iter().all(Vec::is_empty) {
        return None;
    }
    let call = match s {
        Statement::Expr(e) | Statement::Return(Some(e)) => e,
        Statement::Let { value, .. } | Statement::Assign { value, .. } => value,
        _ => return None,
    };
    let Expression::Call { callee, arguments } = made_new(call) else {
        return None;
    };
    let list = |of: &Vec<Option<Expression>>| match of.is_empty() {
        true => Expression::Value(Value::Constant(Constant::Null)),
        false => Expression::Array {
            elements: of.clone(),
        },
    };
    let mut arguments = vec![arguments[0].clone(), list(&rest[0])];
    if !rest[1].is_empty() {
        arguments.push(list(&rest[1]));
    }
    Some(Expression::Call {
        callee: callee.clone(),
        arguments,
    })
}

// An entry of a method list: what the list holds, the descriptor that is, and the
// statements that made and filled it when the list holds a variable.
struct Entry {
    element: Expression,
    value: Expression,
    made_at: Option<usize>,
    fills: Vec<usize>,
}

// The elements of a method list: a literal, or a variable holding one that later
// statements fill (`items[1] = obj2`). Those statements go into `gone`; each only makes
// a value nothing else has.
fn elements(
    arg: &Expression,
    before: &[Statement],
    from: usize,
    gone: &mut BTreeSet<usize>,
) -> Result<Vec<Entry>, &'static str> {
    let mut slots: Vec<Option<Expression>> = match arg {
        Expression::Array { elements } => elements.clone(),
        e => {
            let v = variable(e).ok_or("its method list is no array")?;
            let (i, value) = single_store(before, from, v)?;
            let Expression::Array { elements } = value else {
                return Err("its method list is no array");
            };
            let mut slots = elements.clone();
            let mut uses = 1;
            for (j, s) in before.iter().enumerate().skip(i + 1) {
                let Statement::Assign {
                    target: AssignTarget::Index { object, key },
                    value,
                } = s
                else {
                    continue;
                };
                if !variable(object).is_some_and(|o| o.name == v.name) {
                    continue;
                }
                let Expression::Value(Value::Constant(Constant::Integer(n))) = key else {
                    return Err("its method list is filled by a computed index");
                };
                let n = usize::try_from(*n).map_err(|_| "its method list is filled oddly")?;
                if n >= slots.len() {
                    slots.resize(n + 1, None);
                }
                slots[n] = Some(value.clone());
                gone.insert(j);
                uses += 1;
            }
            if mentions(before, &v.name) != uses {
                return Err("its method list is used elsewhere");
            }
            gone.insert(i);
            slots
        }
    };
    let mut out = Vec::new();
    for e in slots.drain(..) {
        let e = e.ok_or("its method list has a hole")?;
        out.push(match variable(&e) {
            None => Entry {
                element: e.clone(),
                value: e,
                made_at: None,
                fills: Vec::new(),
            },
            Some(v) => {
                let (i, value) = single_store(before, from, v)?;
                let (value, fills) = filled(value, before, i, v);
                // Its store, its fills and its one place in the list.
                let listed = usize::from(!matches!(arg, Expression::Array { .. }));
                if mentions(before, &v.name) != 1 + fills.len() + listed {
                    return Err("a method's descriptor is used elsewhere");
                }
                Entry {
                    element: e.clone(),
                    value,
                    made_at: Some(i),
                    fills,
                }
            }
        });
    }
    Ok(out)
}

// The descriptor `literal`, made by statement `at`, with what later statements store into
// it, and those: Babel makes an async method in a function of its own, which hermesc writes
// out between the two (`entry = { key: "m", value: null }; f = …; entry.value = function`).
fn filled(
    literal: &Expression,
    before: &[Statement],
    at: usize,
    v: &Var,
) -> (Expression, Vec<usize>) {
    let mut literal = literal.clone();
    let mut fills = Vec::new();
    if let Expression::Object { properties } = &mut literal {
        for (j, s) in before.iter().enumerate().skip(at + 1) {
            let Statement::Assign {
                target:
                    AssignTarget::Member {
                        object, property, ..
                    },
                value: value @ Expression::Function { .. },
            } = s
            else {
                continue;
            };
            if !variable(object).is_some_and(|o| o.name == v.name) {
                continue;
            }
            let empty = |e: &Expression| {
                is_undefined(e) || matches!(e, Expression::Value(Value::Constant(Constant::Null)))
            };
            let slot =
                (properties.iter_mut()).find(|p| p.key.is_named(property) && empty(&p.value));
            if let Some(slot) = slot {
                slot.value = value.clone();
                fills.push(j);
            }
        }
    }
    (literal, fills)
}

fn single_store<'s>(
    before: &'s [Statement],
    from: usize,
    v: &Var,
) -> Result<(usize, &'s Expression), &'static str> {
    let mut found = None;
    for (i, s) in before.iter().enumerate().skip(from) {
        if let Some((_, value)) = store(s).filter(|(w, _)| w.name == v.name) {
            if found.replace((i, value)).is_some() {
                return Err("a part of its method list is stored twice");
            }
        }
    }
    found.ok_or("a part of its method list is made elsewhere")
}

// `{ key: "m", value: function }` or `{ key: "p", get: function, set: function }`.
fn definition(
    entry: &Expression,
    is_static: bool,
    all_ir: &Bodies,
) -> Result<Vec<ClassMethod>, &'static str> {
    let Expression::Object { properties } = entry else {
        return Err("a method's descriptor is no literal");
    };
    let mut name = None;
    let mut parts = Vec::new();
    for p in properties {
        let (PropertyKey::Ident(k) | PropertyKey::String(k)) = &p.key else {
            return Err("a method's descriptor has other keys");
        };
        let kind = match k.as_str() {
            "key" => {
                let Expression::Value(Value::Constant(Constant::String(s))) = &p.value else {
                    return Err("a method's name is computed");
                };
                name = Some(s.clone());
                continue;
            }
            "value" => MethodKind::Method,
            "get" => MethodKind::Getter,
            "set" => MethodKind::Setter,
            _ => return Err("a method's descriptor has other keys"),
        };
        if is_undefined(&p.value) {
            continue;
        }
        let Expression::Function { id, .. } = &p.value else {
            return Err("a method is no function literal");
        };
        parts.push((kind, p.value.clone(), all_ir.get(&id.0).cloned()));
    }
    let name = name.ok_or("a method has no name")?;
    if name == "constructor" || is_static && name == "prototype" {
        return Err("a method has a name a class keeps for itself");
    }
    Ok(parts
        .into_iter()
        .map(|(kind, value, body)| ClassMethod {
            key: name.clone(),
            value,
            body,
            is_static,
            kind,
            params: Vec::new(),
        })
        .collect())
}

// What the constructor `id` calls its class, where classes share it: the name of one of
// them, which in each is the class itself.
fn shared_name(
    body: &[Statement],
    name: &str,
    id: u32,
    all_ir: &Bodies,
    index: &Index,
) -> Option<String> {
    struct Checked<'i, 'b>(&'i Index, Option<&'b Expression>);
    impl<'b> Visitor<'b> for Checked<'_, 'b> {
        fn visit_expression(&mut self, e: &'b Expression) {
            if let Some([_, x]) = self.0.call(e, Helper::ClassCallCheck) {
                self.1 = Some(x);
            }
            self.walk_expression(e);
        }
    }
    let mut checked = Checked(index, None);
    body.iter().for_each(|s| checked.visit_statement(s));
    let own = checked.1.filter(|x| !index.is_class(x, name))?;
    let shares = |s: &Statement| {
        matches!(s, Statement::Class { name, methods, .. } if index.is_class(own, &name.name)
            && methods.iter().any(|m| m.kind == MethodKind::Constructor
                && matches!(&m.value, Expression::Function { id: f, .. } if f.0 == id)))
    };
    (all_ir.values().flatten().any(shares)).then(|| variable(own).map(|v| v.name.clone()))?
}

// The body without `_classCallCheck(this, X)`, `_callSuper(this, X, args)` as `super(args)`.
fn constructor_body(
    body: &[Statement],
    name: &str,
    derived: bool,
    index: &Index,
) -> Result<Vec<Statement>, &'static str> {
    let is_x = |e: &Expression| index.is_class(e, name);
    let mut out = body.to_vec();
    let check = out.iter().position(|s| {
        let e = match s {
            Statement::Expr(e) => e,
            s => match store(s) {
                Some((_, e)) => e,
                None => return false,
            },
        };
        index
            .call(e, Helper::ClassCallCheck)
            .is_some_and(|a| a.get(1).is_some_and(is_x))
    });
    let check = check.ok_or("its constructor does not check how it is called")?;
    if let Some((v, _)) = store(&out[check]) {
        if mentions(&out, &v.name) > 1 {
            return Err("the result of _classCallCheck is used");
        }
    }
    out.remove(check);
    if !derived {
        return Ok(out);
    }
    inlined_super(&mut out, name, index);

    struct Supers<'i> {
        index: &'i Index,
        name: &'i str,
        args: Vec<Expression>,
    }
    impl<'b> Visitor<'b> for Supers<'_> {
        fn visit_expression(&mut self, e: &'b Expression) {
            if let Some([_, x, rest @ ..]) = self.index.call(e, Helper::CallSuper) {
                if self.index.is_class(x, self.name) {
                    self.args.push(match rest {
                        [a] => a.clone(),
                        _ => Expression::Value(Value::Constant(Constant::Undefined)),
                    });
                }
            }
            self.walk_expression(e);
        }
    }
    let at: Vec<(usize, Expression)> = (out.iter().enumerate())
        .flat_map(|(i, s)| {
            let mut f = Supers {
                index,
                name,
                args: Vec::new(),
            };
            f.visit_statement(s);
            f.args.into_iter().map(move |a| (i, a))
        })
        .collect();
    let [(at, args)] = at.as_slice() else {
        if at.is_empty() {
            return Err("its constructor calls no super");
        }
        return super_on_paths(out, name, index);
    };
    let mut at = *at;
    // `this` has no value before `super()` has run.
    // `const self = this` moves below it when only the calls that go read it before.
    let mut below = Vec::new();
    for i in (0..at).rev() {
        let Some((v, Expression::Value(Value::This))) = store(&out[i]) else {
            continue;
        };
        if v.slot.is_none()
            && mentions(&out[i + 1..at], &v.name) == 0
            && mentions(&out[at..=at], &v.name) <= 1
            && mentions(&[Statement::Expr(args.clone())], &v.name) == 0
        {
            below.push(out.remove(i));
            at -= 1;
        }
    }
    let mut early = This(false);
    out[..at].iter().for_each(|s| early.visit_statement(s));
    if early.0 {
        return Err("its constructor reads `this` before super");
    }
    let (args, literal) = super_arguments(args, &out[..at]);
    if let Some(i) = literal {
        out.remove(i);
        at -= 1;
    }
    for s in below {
        out.insert(at + 1, s);
    }
    struct Rewrite<'i> {
        index: &'i Index,
        args: Vec<Expression>,
    }
    impl MutVisitor for Rewrite<'_> {
        fn visit_expression(&mut self, e: &mut Expression) {
            if self.index.call(e, Helper::CallSuper).is_some() {
                *e = Expression::Call {
                    callee: Box::new(Expression::Value(Value::Super)),
                    arguments: std::mem::take(&mut self.args),
                };
                return;
            }
            self.walk_expression(e);
        }
    }
    let mut rewrite = Rewrite { index, args };
    rewrite.visit_statement_list(&mut out);
    Ok(out)
}

// How many stores of `undefined` (`let S;`) the statements have for `name`.
fn declared_unset(stmts: &[Statement], name: &str) -> usize {
    (stmts.iter())
        .filter(|s| store(s).is_some_and(|(v, e)| v.name == name && is_undefined(e)))
        .count()
}

// `S.call(this, a)` and `S.apply(this, list)`, with `S = _createSuper(X)`, as
// `super(this, X, args)`, which `Index::call` takes for `_callSuper`. `S.call` may stand
// in a local first: `const call = S.call; call.call(S, this, a)`.
fn super_through(body: &[Statement], name: &str, s: &Var) -> Result<Vec<Statement>, &'static str> {
    let is_s = |e: &Expression| variable(e).is_some_and(|v| key(v) == key(s) && v.name == s.name);
    let method = |e: &Expression, of: &dyn Fn(&Expression) -> bool| match e {
        Expression::Member {
            object,
            property: PropertyKey::Ident(p),
            ..
        } if of(object) => Some(p.clone()),
        _ => None,
    };
    struct Locals<'f>(Vec<String>, &'f dyn Fn(&Expression) -> bool);
    impl<'b> Visitor<'b> for Locals<'_> {
        fn visit_statement(&mut self, s: &'b Statement) {
            if let Some((v, e)) = store(s) {
                if v.slot.is_none() && (self.1)(e) {
                    self.0.push(v.name.clone());
                }
            }
            self.walk_statement(s);
        }
    }
    let of_call = |e: &Expression| method(e, &is_s).as_deref() == Some("call");
    let mut calls = Locals(Vec::new(), &of_call);
    body.iter().for_each(|s| calls.visit_statement(s));
    let calls = calls.0;

    struct Rewrite<'f> {
        arguments: &'f dyn Fn(&Expression) -> Option<Vec<Expression>>,
        drop: &'f dyn Fn(&Statement) -> bool,
    }
    impl MutVisitor for Rewrite<'_> {
        fn visit_expression(&mut self, e: &mut Expression) {
            self.walk_expression(e);
            if let Some(arguments) = (self.arguments)(e) {
                *e = Expression::Call {
                    callee: Box::new(Expression::Value(Value::Super)),
                    arguments,
                };
            }
        }
        fn visit_statement_list(&mut self, list: &mut Vec<Statement>) {
            list.retain(|s| !(self.drop)(s));
            self.walk_statement_list(list);
        }
    }
    let x = Expression::Value(Value::Binding(Binding::Variable(Var::from(
        name.to_string(),
    ))));
    let list = |rest: &[Expression]| Expression::Array {
        elements: rest.iter().cloned().map(Some).collect(),
    };
    let in_local = |e: &Expression| variable(e).is_some_and(|v| calls.contains(&v.name));
    let arguments = |e: &Expression| {
        let Expression::Call { callee, arguments } = e else {
            return None;
        };
        let args = match (method(callee, &is_s).as_deref(), arguments.as_slice()) {
            (Some("call"), [_, rest @ ..]) => list(rest),
            (Some("apply"), [_, args]) => args.clone(),
            _ => match (method(callee, &in_local).as_deref(), arguments.as_slice()) {
                (Some("call"), [on, _, rest @ ..]) if is_s(on) => list(rest),
                _ => return None,
            },
        };
        Some(vec![Expression::Value(Value::This), x.clone(), args])
    };
    let drop = |s: &Statement| {
        store(s).is_some_and(|(v, e)| calls.contains(&v.name) && (of_call(e) || is_undefined(e)))
    };
    let mut out = body.to_vec();
    Rewrite {
        arguments: &arguments,
        drop: &drop,
    }
    .visit_statement_list(&mut out);
    if mentions(&out, &s.name) > 0 || calls.iter().any(|c| mentions(&out, c) > 0) {
        return Err("its super helper is used elsewhere");
    }
    Ok(out)
}

// The local of `const self = this;`.
fn this_in_local(s: &Statement) -> Option<&str> {
    match store(s)? {
        (v, Expression::Value(Value::This)) if v.slot.is_none() => Some(&v.name),
        _ => None,
    }
}

// A constructor that calls super in several branches: every way through it calls super
// once, and none reads `this` before that.
fn super_on_paths(
    mut body: Vec<Statement>,
    name: &str,
    index: &Index,
) -> Result<Vec<Statement>, &'static str> {
    // How often `s` calls super, and whether it reads `this` for anything else.
    struct Uses<'i> {
        index: &'i Index,
        name: &'i str,
        selfs: &'i [String],
        supers: usize,
        this: bool,
    }
    impl<'b> Visitor<'b> for Uses<'_> {
        fn visit_expression(&mut self, e: &'b Expression) {
            if let Some([_, x, rest @ ..]) = self.index.call(e, Helper::CallSuper) {
                if self.index.is_class(x, self.name) {
                    self.supers += 1;
                    rest.iter().for_each(|e| self.visit_expression(e));
                    return;
                }
            }
            self.this |= matches!(e, Expression::Value(Value::This))
                || variable(e).is_some_and(|v| self.selfs.contains(&v.name));
            self.walk_expression(e);
        }
    }
    struct Paths<'i> {
        index: &'i Index,
        name: &'i str,
        selfs: Vec<String>,
    }
    impl Paths<'_> {
        fn uses(&self, see: &dyn Fn(&mut Uses)) -> (usize, bool) {
            let mut u = Uses {
                index: self.index,
                name: self.name,
                selfs: &self.selfs,
                supers: 0,
                this: false,
            };
            see(&mut u);
            (u.supers, u.this)
        }

        // Whether super has run after `list`; `None` where its end is not reached.
        fn block(
            &self,
            list: &mut Vec<Statement>,
            mut called: bool,
        ) -> Result<Option<bool>, &'static str> {
            let mut i = 0;
            while i < list.len() {
                if let Statement::If {
                    condition,
                    then_body,
                    else_body,
                } = &mut list[i]
                {
                    let (supers, this) = self.uses(&|u| u.visit_expression(condition));
                    if supers > 0 {
                        return Err("its constructor calls super in a condition");
                    }
                    if this && !called {
                        return Err("its constructor reads `this` before super");
                    }
                    let a = self.block(then_body, called)?;
                    let b = self.block(else_body, called)?;
                    called = match (a, b) {
                        (None, None) => return Ok(None),
                        (Some(x), None) | (None, Some(x)) => x,
                        (Some(x), Some(y)) if x == y => x,
                        _ => return Err("its constructor calls super on some paths only"),
                    };
                    i += 1;
                    continue;
                }
                let s = &list[i];
                let (supers, this) = self.uses(&|u| u.visit_statement(s));
                if this && !called {
                    return Err("its constructor reads `this` before super");
                }
                match (supers, s) {
                    (0, Statement::Return(_)) if called => return Ok(None),
                    (0, Statement::Return(_)) => {
                        return Err("its constructor returns before super")
                    }
                    (0, Statement::Throw(_)) => return Ok(None),
                    (0, _) => {}
                    (
                        1,
                        Statement::Expr(_)
                        | Statement::Let { .. }
                        | Statement::Assign { .. }
                        | Statement::Return(_),
                    ) if !called => {
                        called = true;
                        let returns = matches!(s, Statement::Return(_));
                        i -= usize::from(self.rewrite(list, i));
                        if returns {
                            return Ok(None);
                        }
                    }
                    _ => return Err("its constructor calls super more than once"),
                }
                i += 1;
            }
            Ok(Some(called))
        }

        // Writes the call at `at` as `super(...)`; whether the statement before, the
        // list of its arguments, went into it.
        fn rewrite(&self, list: &mut Vec<Statement>, at: usize) -> bool {
            struct Put<'i> {
                index: &'i Index,
                before: &'i [Statement],
                took: bool,
            }
            impl MutVisitor for Put<'_> {
                fn visit_expression(&mut self, e: &mut Expression) {
                    if let Some([_, _, rest @ ..]) = self.index.call(e, Helper::CallSuper) {
                        let none = Expression::Value(Value::Constant(Constant::Undefined));
                        let args = rest.first().unwrap_or(&none);
                        let (arguments, literal) = super_arguments(args, self.before);
                        self.took = literal.is_some();
                        *e = Expression::Call {
                            callee: Box::new(Expression::Value(Value::Super)),
                            arguments,
                        };
                        return;
                    }
                    self.walk_expression(e);
                }
            }
            let (before, rest) = list.split_at_mut(at);
            let mut put = Put {
                index: self.index,
                before,
                took: false,
            };
            put.visit_statement(&mut rest[0]);
            let took = put.took;
            if took {
                list.remove(at - 1);
            }
            took
        }
    }

    // `self2 = this` in a branch, which nothing reads.
    struct Dead(Vec<String>);
    impl MutVisitor for Dead {
        fn visit_statement_list(&mut self, list: &mut Vec<Statement>) {
            list.retain(|s| !(this_in_local(s).is_some_and(|n| self.0.iter().any(|d| d == n))));
            self.walk_statement_list(list);
        }
    }
    let mut dead = Dead(Vec::new());
    struct Find<'d>(&'d mut Vec<String>);
    impl<'b> Visitor<'b> for Find<'_> {
        fn visit_statement(&mut self, s: &'b Statement) {
            self.0.extend(this_in_local(s).map(str::to_string));
            self.walk_statement(s);
        }
    }
    let mut find = Find(&mut dead.0);
    body.iter().for_each(|s| find.visit_statement(s));
    dead.0.retain(|n| mentions(&body, n) == 1);
    dead.visit_statement_list(&mut body);

    // `const self = this`, read by the calls only, goes.
    let mut selfs = Vec::new();
    body.retain(|s| match this_in_local(s) {
        Some(name) => {
            selfs.push(name.to_string());
            false
        }
        None => true,
    });
    let paths = Paths { index, name, selfs };
    if paths.block(&mut body, false)? == Some(false) {
        return Err("its constructor calls super on some paths only");
    }
    if paths.selfs.iter().any(|n| mentions(&body, n) > 0) {
        return Err("its constructor keeps `this` in a local");
    }
    Ok(body)
}

// `_callSuper` where hermesc inlined it, or Babel had none yet:
//
//   const p = _getPrototypeOf(X);
//   if (_isNativeReflectConstruct()) { r = Reflect.construct(p, args, ...); }
//   else { r = p.apply(this, args); }
//   _possibleConstructorReturn(this, r)
//
// or `_possibleConstructorReturn(this, _getPrototypeOf(X).call(this, a))`. Written as
// `super(this, X, args)`, which `Index::call` takes for the helper's call.
fn inlined_super(out: &mut Vec<Statement>, name: &str, index: &Index) {
    struct Find<'i> {
        index: &'i Index,
        result: Vec<Expression>,
    }
    impl<'b> Visitor<'b> for Find<'_> {
        fn visit_expression(&mut self, e: &'b Expression) {
            if let Some([_, r]) = self.index.call(e, Helper::PossibleReturn) {
                self.result.push(r.clone());
            }
            self.walk_expression(e);
        }
    }
    let mut find = Find {
        index,
        result: Vec::new(),
    };
    out.iter().for_each(|s| find.visit_statement(s));
    let [result] = find.result.as_slice() else {
        return;
    };
    let mut gone = Vec::new();
    // What a local stored once was stored from.
    let local = |e: &Expression| -> Option<(usize, Expression)> {
        let v = variable(e)?;
        let mut at = (out.iter().enumerate()).filter_map(|(i, s)| {
            store(s)
                .filter(|(w, _)| w.name == v.name)
                .map(|(_, e)| (i, e))
        });
        let (i, e) = at.next()?;
        at.next().is_none().then(|| (i, e.clone()))
    };
    let parent = |e: &Expression, gone: &mut Vec<usize>| -> bool {
        let is = |e: &Expression| {
            let args = match e {
                Expression::Call { callee, arguments } if is_get_prototype_of(callee) => {
                    Some(arguments.as_slice())
                }
                e => index.call(e, Helper::GetPrototypeOf),
            };
            matches!(args, Some([x]) if index.is_class(x, name))
        };
        if is(e) {
            return true;
        }
        match local(e) {
            Some((i, value)) if is(&value) => {
                gone.push(i);
                true
            }
            _ => false,
        }
    };
    // `p.apply(this, args)` or `p.call(this, a, b)`: the arguments, as a list.
    let applied = |e: &Expression, gone: &mut Vec<usize>| -> Option<Expression> {
        let Expression::Call { callee, arguments } = e else {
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
        let [first, rest @ ..] = arguments.as_slice() else {
            return None;
        };
        // `p.call.apply(p, [this].concat(list))`, spread arguments before Babel had
        // `_callSuper`; `p.call` and `[this]` may stand in locals.
        if p == "apply" && parent(first, gone) {
            let through = |e: &Expression, gone: &mut Vec<usize>| match local(e) {
                Some((i, value)) => {
                    gone.push(i);
                    value
                }
                None => e.clone(),
            };
            let call = through(object, gone);
            let on_parent = matches!(&call, Expression::Member { object, property: PropertyKey::Ident(p), .. }
                if p == "call" && parent(object, gone));
            let [Expression::Call { callee, arguments }] = rest else {
                return None;
            };
            let (
                Expression::Member {
                    object, property, ..
                },
                [list],
            ) = (callee.as_ref(), arguments.as_slice())
            else {
                return None;
            };
            let this = through(object, gone);
            let is_this = |e: &Expression| {
                matches!(e, Expression::Value(Value::This))
                    || matches!(local(e), Some((_, Expression::Value(Value::This))))
            };
            let of_this = matches!(&this, Expression::Array { elements }
                if matches!(elements.as_slice(), [Some(e)] if is_this(e)));
            let concat = *property == PropertyKey::Ident("concat".into());
            return (on_parent && of_this && concat).then(|| list.clone());
        }
        if !parent(object, gone) {
            return None;
        }
        match (p.as_str(), rest) {
            ("call", rest) => Some(Expression::Array {
                elements: rest.iter().cloned().map(Some).collect(),
            }),
            ("apply", [list]) => Some(list.clone()),
            _ => None,
        }
    };
    let mut args = applied(result, &mut gone);
    if args.is_none() {
        let Some(r) = variable(result) else { return };
        for (i, s) in out.iter().enumerate() {
            match s {
                Statement::If {
                    condition,
                    then_body,
                    else_body,
                } if tests_reflect(condition) => {
                    // `_Reflect = Reflect;` may come first.
                    let (Some((a, first)), Some((b, other))) =
                        (then_body.split_last(), else_body.split_last())
                    else {
                        continue;
                    };
                    let plain_store =
                        |s: &Statement| store(s).is_some_and(|(_, e)| !e.has_side_effects());
                    if !first.iter().chain(other).all(plain_store) {
                        continue;
                    }
                    let (Some((v, made)), Some((w, plain))) = (store(a), store(b)) else {
                        continue;
                    };
                    let native = matches!(made, Expression::Call { callee, .. }
                        if matches!(callee.as_ref(), Expression::Member { property, .. }
                            if *property == PropertyKey::Ident("construct".into())));
                    if v.name == r.name && w.name == r.name && native {
                        args = applied(plain, &mut gone);
                        gone.push(i);
                        break;
                    }
                }
                s => {
                    if let Some((v, value)) = store(s) {
                        if v.name == r.name && !is_undefined(value) {
                            args = applied(value, &mut gone);
                            gone.push(i);
                            break;
                        }
                    }
                }
            }
        }
    }
    let Some(args) = args else { return };
    struct Put<'i> {
        index: &'i Index,
        call: Expression,
    }
    impl MutVisitor for Put<'_> {
        fn visit_expression(&mut self, e: &mut Expression) {
            if self.index.call(e, Helper::PossibleReturn).is_some() {
                *e = self.call.clone();
                return;
            }
            self.walk_expression(e);
        }
    }
    let x = Expression::Value(Value::Binding(Binding::Variable(Var::from(
        name.to_string(),
    ))));
    let call = Expression::Call {
        callee: Box::new(Expression::Value(Value::Super)),
        arguments: vec![Expression::Value(Value::This), x, args],
    };
    let mut new: Vec<Statement> = (out.iter().enumerate())
        .filter(|(i, _)| !gone.contains(i))
        .map(|(_, s)| s.clone())
        .collect();
    // A local the helpers' code still reads: then it is left as it is.
    let removed: Vec<String> = (gone.iter())
        .filter_map(|i| store(&out[*i]).map(|(v, _)| v.name.clone()))
        .collect();
    Put { index, call }.visit_statement_list(&mut new);
    if removed
        .iter()
        .any(|n| mentions(&new, n) > 0 && !only_declared(&new, n))
    {
        return;
    }
    // Names of the helpers, and `let r;`, read by nothing now.
    let unused = |s: &Statement, all: &[Statement]| {
        store(s).is_some_and(|(v, value)| {
            let helper = matches!(value, Expression::Member { object, .. }
                if variable(object).is_some());
            v.slot.is_none() && (helper || !value.has_side_effects()) && mentions(all, &v.name) == 1
        })
    };
    let all = new.clone();
    new.retain(|s| !(unused(s, &all) && mentions_any(out, s) > 1));
    *out = new;
}

// How often the statements name what `s` declares.
fn mentions_any(stmts: &[Statement], s: &Statement) -> usize {
    store(s).map_or(0, |(v, _)| mentions(stmts, &v.name))
}

fn only_declared(stmts: &[Statement], name: &str) -> bool {
    mentions(stmts, name) == 1
        && stmts
            .iter()
            .any(|s| store(s).is_some_and(|(v, _)| v.name == name))
}

// `_isNativeReflectConstruct()`, which replaces itself when first called, or its result.
// The branches say what it chooses between.
fn tests_reflect(e: &Expression) -> bool {
    match e {
        Expression::Call { callee, arguments } => {
            arguments.is_empty() && variable(callee).is_some()
        }
        e => variable(e).is_some(),
    }
}

// `Object.getPrototypeOf`
fn is_get_prototype_of(e: &Expression) -> bool {
    matches!(e, Expression::Member { property, .. } if *property == PropertyKey::Ident("getPrototypeOf".into()))
}

struct This(bool);
impl<'b> Visitor<'b> for This {
    fn visit_expression(&mut self, e: &'b Expression) {
        self.0 |= matches!(e, Expression::Value(Value::This));
        self.walk_expression(e);
    }
}

// The list `_callSuper` applies, as arguments; and the statement that made it, when
// that goes with it.
fn super_arguments(list: &Expression, before: &[Statement]) -> (Vec<Expression>, Option<usize>) {
    let spread = |e: &Expression| vec![Expression::Spread(Box::new(e.clone()))];
    let plain = |e: &Expression| match e {
        Expression::Array { elements } => elements.iter().cloned().collect::<Option<Vec<_>>>(),
        _ => None,
    };
    if is_undefined(list) {
        return (Vec::new(), None);
    }
    if let Some(args) = plain(list) {
        return (args, None);
    }
    if let Some(v) = variable(list) {
        // The statement right before: nothing runs in between.
        if let Some((w, value)) = before.last().and_then(store) {
            if w.name == v.name && mentions(before, &v.name) == 1 {
                if let Some(args) = plain(value) {
                    return (args, Some(before.len() - 1));
                }
            }
        }
    }
    (spread(list), None)
}

// `super(...arguments)`: what a class without a constructor does.
fn passes_all_on(e: &Expression) -> bool {
    matches!(e, Expression::Call { callee, arguments }
        if matches!(callee.as_ref(), Expression::Value(Value::Super))
            && matches!(arguments.as_slice(), [Expression::Spread(a)]
                if matches!(a.as_ref(), Expression::Value(Value::Arguments))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_class_made_for_one_instance_is_found_in_its_new() {
        let name = |n: &str| Expression::Value(Value::Binding(Binding::Variable(Var::free(n))));
        let make = Expression::Call {
            callee: Box::new(name("_createClass")),
            arguments: vec![name("X")],
        };
        let new = |callee| Expression::New {
            callee: Box::new(callee),
            arguments: vec![],
        };
        assert_eq!(made_new(&new(make.clone())), &make);
        assert_eq!(made_new(&make), &make);
        assert_eq!(made_new(&new(name("X"))), &new(name("X")));
        let mut one = new(make);
        *made_new_mut(&mut one) = name("X");
        assert_eq!(one, new(name("X")));
    }
}
