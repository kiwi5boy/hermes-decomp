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
    PropertyKey, SlotRef, Statement, Value, Var, Visitor,
};
use std::collections::{BTreeMap, BTreeSet, HashMap};

type Bodies = BTreeMap<u32, Vec<Statement>>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Helper {
    ClassCallCheck,
    Inherits,
    CreateClass,
    CallSuper,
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
}

struct Facts {
    text: BTreeSet<&'static str>,
    returns_first: bool,
}

const MARKS: [&str; 8] = [
    "Cannot call a class as a function",
    "Super expression must either be null or a function",
    "__esModule",
    "defineProperty",
    "prototype",
    "writable",
    "construct",
    "apply",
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

fn helper_of(body: &[Statement]) -> (Option<Helper>, bool) {
    let f = facts(body);
    let has = |m: &str| f.text.contains(m);
    let helper = if has(MARKS[0]) {
        Some(Helper::ClassCallCheck)
    } else if has(MARKS[1]) {
        Some(Helper::Inherits)
    } else if has("construct") && has("apply") && f.returns_first {
        Some(Helper::CallSuper)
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
        };
        // A helper is a few statements; a body that merely holds one's text is longer.
        for (&f, body) in all_ir {
            if body.len() <= 12 && !factories.contains_key(&f) {
                let (helper, interop) = helper_of(body);
                if let Some(h) = helper {
                    index.helpers.insert(f, h);
                }
                if interop {
                    index.interop.insert(f);
                }
            }
        }
        if index.helpers.is_empty() {
            return index;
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
        for (f, body) in all_ir {
            let mut stores = Stores(&mut index.stores);
            body.iter().for_each(|s| stores.visit_statement(s));
            if let Some(&module) = factories.get(f) {
                for s in body {
                    if let Statement::Assign {
                        target: AssignTarget::Member { property, .. },
                        value,
                    } = s
                    {
                        if property == "exports" {
                            index.exports.insert(module, value.clone());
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

// `X = X`: the class stored into the slot its methods read it from.
fn stores_itself(s: &Statement, name: &str) -> bool {
    store(s).is_some_and(|(v, e)| v.name == name && variable(e).is_some_and(|w| w.name == name))
}

// Whether the statements name the class other than in such a store.
fn uses_class(stmts: &[Statement], name: &str) -> bool {
    (stmts.iter()).any(|s| !stores_itself(s, name) && mentions(std::slice::from_ref(s), name) > 0)
}

#[derive(Default, Debug)]
pub struct Census {
    pub rebuilt: usize,
    pub left: BTreeMap<&'static str, usize>,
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
        return census;
    }
    let holders: Vec<u32> = all_ir
        .iter()
        .filter(|(_, b)| b.iter().any(|s| matches!(s, Statement::Class { .. })))
        .map(|(&f, _)| f)
        .collect();
    for f in holders {
        let names: Vec<String> = all_ir[&f]
            .iter()
            .filter_map(|s| match s {
                Statement::Class { name, .. } => Some(name.name.clone()),
                _ => None,
            })
            .collect();
        for name in names {
            match rebuild(&all_ir[&f], &name, all_ir, &index) {
                Ok(Some(plan)) => {
                    census.rebuilt += 1;
                    all_ir.insert(f, plan.list);
                    if let Some((c, body)) = plan.ctor {
                        all_ir.insert(c, body);
                    }
                }
                Ok(None) => {}
                Err(why) => {
                    log::debug!(target: "classes", "F{f} {name} is left: {why}");
                    *census.left.entry(why).or_default() += 1;
                }
            }
        }
    }
    census
}

fn rebuild(
    list: &[Statement],
    name: &str,
    all_ir: &Bodies,
    index: &Index,
) -> Result<Option<Plan>, &'static str> {
    let is_x = |e: &Expression| variable(e).is_some_and(|v| v.name == name);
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
        s => store(s).map(|(_, e)| e.clone()),
    };
    let find = |h: Helper| {
        list.iter().enumerate().skip(at + 1).find_map(|(i, s)| {
            let e = value_of(s)?;
            let args = index.call(&e, h)?;
            args.first().is_some_and(is_x).then(|| (i, args.to_vec()))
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
    let body = constructor_body(body, name, parent.is_some(), index)?;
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
                    Statement::Expr(v) | Statement::Return(Some(v)) => *v = e,
                    Statement::Let { value, .. } | Statement::Assign { value, .. } => *value = e,
                    _ => return Err("the result of _createClass is out of reach"),
                }
                out.push(s);
                continue;
            }
            match &mut s {
                Statement::Expr(_) => continue,
                Statement::Return(Some(e)) => *e = x.clone(),
                Statement::Let { value, .. } | Statement::Assign { value, .. } => {
                    *value = x.clone();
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

// The `_createClass` call of a statement with only the entries that stay.
fn rest_of_call(s: &Statement, rest: &[Vec<Option<Expression>>; 2]) -> Option<Expression> {
    if rest.iter().all(Vec::is_empty) {
        return None;
    }
    let call = match s {
        Statement::Expr(e) | Statement::Return(Some(e)) => e,
        s => store(s)?.1,
    };
    let Expression::Call { callee, arguments } = call else {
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
// statement that made it when the list holds a variable.
struct Entry {
    element: Expression,
    value: Expression,
    made_at: Option<usize>,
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
            },
            Some(v) => {
                let (i, value) = single_store(before, from, v)?;
                // Its store and its one place in the list.
                if mentions(before, &v.name) != 2 && !matches!(arg, Expression::Array { .. })
                    || matches!(arg, Expression::Array { .. }) && mentions(before, &v.name) != 1
                {
                    return Err("a method's descriptor is used elsewhere");
                }
                Entry {
                    element: e.clone(),
                    value: value.clone(),
                    made_at: Some(i),
                }
            }
        });
    }
    Ok(out)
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
        return Err(if at.is_empty() {
            "its constructor calls no super"
        } else {
            "its constructor calls super more than once"
        });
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
