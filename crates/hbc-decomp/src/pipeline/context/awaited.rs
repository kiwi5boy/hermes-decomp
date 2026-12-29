// Which generator machines only `next` and `throw` ever step: the body of an
// `async` function, driven by `spawnAsync` (native, HBC 97 up), by Babel's
// `asyncToGenerator` helper or by TypeScript's `__awaiter`. None calls `.return`, so what such a machine's
// `.return` sides run is dead (GENERATOR_LIFT_PLAN.md G3b).
//
// The driver is read from the bytecode, not from names: a machine is awaited
// where every function that creates its wrapper hands the wrapper to the driver
// and does nothing else with it.
use super::generator_wrapper::generator_wrapper_target;
use crate::analysis::{ClosureContext, MetroModule, MetroRegistry};
use crate::ir::{
    AssignTarget, BinaryOp, Binding, Constant, Expression, PropertyKey, Statement, Value, Visitor,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

type Bodies = BTreeMap<u32, Vec<Statement>>;

// Of the machines `raw`, those that are awaited.
pub(super) fn awaited_machines(
    raw: &[u32],
    bodies: &Bodies,
    registry: &MetroRegistry,
    ctx: &ClosureContext,
) -> HashSet<u32> {
    let mut awaited = HashSet::new();
    // Wrapper -> machine, for those that need their own creators looked at.
    let mut wrappers: BTreeMap<u32, u32> = BTreeMap::new();
    for &machine in raw {
        let Some(&wrapper) = ctx.parent_function.get(&machine) else {
            continue;
        };
        let Some(body) = bodies.get(&wrapper) else {
            continue;
        };
        if generator_wrapper_target(body) == Some(machine) {
            wrappers.insert(wrapper, machine);
        } else if handed_over(body, machine).is_some_and(|d| d.iter().all(spawns)) {
            awaited.insert(machine);
        }
    }
    let ids: BTreeSet<u32> = wrappers.keys().copied().collect();
    awaited.extend(
        driven(&ids, bodies, registry, ctx, true)
            .iter()
            .map(|w| wrappers[w]),
    );
    awaited
}

// Of the generators `ids`, those that Babel's `asyncToGenerator` is given and
// nothing else ever sees: `helper(function* () {…})` is the `async` function
// itself (`async_detection::drop_babel_helpers`).
pub(super) fn babel_async(
    ids: &BTreeSet<u32>,
    bodies: &Bodies,
    registry: &MetroRegistry,
    ctx: &ClosureContext,
) -> HashSet<u32> {
    driven(ids, bodies, registry, ctx, false)
}

// The functions of `ids` that every creator hands to a helper that awaits
// them, or to `spawnAsync` where `native`.
fn driven(
    ids: &BTreeSet<u32>,
    bodies: &Bodies,
    registry: &MetroRegistry,
    ctx: &ClosureContext,
    native: bool,
) -> HashSet<u32> {
    use rayon::prelude::*;
    if ids.is_empty() {
        return HashSet::new();
    }
    let creators: Vec<(u32, u32)> = bodies
        .par_iter()
        .flat_map_iter(|(&f, body)| {
            let mut made = Made {
                of: ids,
                found: BTreeSet::new(),
            };
            for s in body {
                made.visit_statement(s);
            }
            made.found.into_iter().map(move |w| (w, f))
        })
        .collect();
    let mut driven: BTreeMap<u32, bool> = BTreeMap::new();
    let mut helpers = Helpers {
        bodies,
        registry,
        ctx,
        known: HashMap::new(),
    };
    for (wrapper, creator) in creators {
        let ok = handed_over(&bodies[&creator], wrapper).is_some_and(|callees| {
            callees
                .iter()
                .all(|c| native && spawns(c) || helpers.drives(creator, c))
        });
        log::trace!(target: "genlift", "wrapper F{wrapper} made in F{creator}, awaited: {ok}");
        *driven.entry(wrapper).or_insert(true) &= ok;
    }
    driven
        .into_iter()
        .filter_map(|(w, ok)| ok.then_some(w))
        .collect()
}

// The functions of `of` a body creates.
struct Made<'w> {
    of: &'w BTreeSet<u32>,
    found: BTreeSet<u32>,
}

impl<'a> Visitor<'a> for Made<'_> {
    fn visit_expression(&mut self, e: &'a Expression) {
        if let Expression::Function { id, .. } = e {
            if self.of.contains(&id.0) {
                self.found.insert(id.0);
            }
        }
        self.walk_expression(e);
    }
}

// The callees `body` passes `function` to as the first argument, or as the last of
// `__awaiter`'s four, or None if it does anything else with it.
fn handed_over(body: &[Statement], function: u32) -> Option<Vec<Expression>> {
    struct Find {
        function: u32,
        made: usize,
        callees: Vec<Expression>,
    }
    impl<'a> Visitor<'a> for Find {
        fn visit_expression(&mut self, e: &'a Expression) {
            match e {
                Expression::Function { id, .. } if id.0 == self.function => self.made += 1,
                Expression::Call { callee, arguments } => {
                    // This early a call still leads with its `this`.
                    let first = match arguments.as_slice() {
                        [Expression::Value(Value::Constant(Constant::Undefined)), rest @ ..] => {
                            rest.first()
                        }
                        all => all.first(),
                    };
                    let is_it = |e: &Expression| matches!(e, Expression::Function { id, .. } if id.0 == self.function);
                    let awaiter =
                        matches!(arguments.len(), 4 | 5) && arguments.last().is_some_and(is_it);
                    if first.is_some_and(is_it) || awaiter {
                        self.callees.push(callee.as_ref().clone());
                    }
                }
                _ => {}
            }
            self.walk_expression(e);
        }
    }
    let mut find = Find {
        function,
        made: 0,
        callees: Vec::new(),
    };
    for s in body {
        find.visit_statement(s);
    }
    (find.made > 0 && find.made == find.callees.len()).then_some(find.callees)
}

// `HermesBuiltin.spawnAsync`.
pub(super) fn spawns(callee: &Expression) -> bool {
    matches!(callee, Expression::Member { property: PropertyKey::Ident(p) | PropertyKey::String(p), .. } if p == "spawnAsync")
}

struct Helpers<'a> {
    bodies: &'a Bodies,
    registry: &'a MetroRegistry,
    ctx: &'a ClosureContext,
    // Module function -> whether it defines the helper.
    known: HashMap<u32, bool>,
}

impl Helpers<'_> {
    // Whether `callee`, called in `function`, is Babel's `asyncToGenerator`.
    fn drives(&mut self, function: u32, callee: &Expression) -> bool {
        match callee {
            // `helper.default(..)`, the module object rather than its export.
            Expression::Member {
                object,
                property: PropertyKey::Ident(p) | PropertyKey::String(p),
                ..
            } if p == "default" => self.drives(function, object),
            // `require(deps[5])(..)`.
            Expression::Call { .. } => self.required(function, callee),
            Expression::Value(Value::Binding(Binding::ClosureVar { level, slot, .. })) => {
                let Some(owner) = self.ctx.slot_owner(function, *level) else {
                    return false;
                };
                let home = self.ctx.scope_function(owner);
                let Some(body) = self.bodies.get(&home) else {
                    return false;
                };
                let mut stores = Stores {
                    ctx: self.ctx,
                    home,
                    place: (owner, *slot),
                    values: Vec::new(),
                };
                for s in body {
                    stores.visit_statement(s);
                }
                // One value, ever: `var asyncToGenerator = require(..)`. The
                // `undefined` a slot starts with is no other value.
                stores.values.retain(|v| {
                    !matches!(v, Expression::Value(Value::Constant(Constant::Undefined)))
                });
                match stores.values.as_slice() {
                    [Expression::Function { id, .. }] => self.is_helper(id.0),
                    // `this.__awaiter || function (thisArg, _arguments, P, generator) {…}`.
                    [Expression::Binary {
                        op: BinaryOp::Or | BinaryOp::LogicalOr,
                        right,
                        ..
                    }] => {
                        matches!(right.as_ref(), Expression::Function { id, .. } if self.is_helper(id.0))
                    }
                    [value] => self.holds(home, value, &mut Vec::new()),
                    _ => false,
                }
            }
            Expression::Value(Value::Binding(_)) => self.holds(function, callee, &mut Vec::new()),
            _ => false,
        }
    }

    // Whether `value`, computed in `function`, is the helper or its module,
    // whichever way it was reached: Babel's import wrapper, inlined, gives the
    // module or `{ default: module }`. `seen` are the locals being looked at.
    fn holds(&mut self, function: u32, value: &Expression, seen: &mut Vec<Binding>) -> bool {
        match value {
            Expression::Function { id, .. } => self.is_helper(id.0),
            Expression::Conditional {
                then_expr,
                else_expr,
                ..
            } => self.holds(function, then_expr, seen) && self.holds(function, else_expr, seen),
            Expression::Object { properties } => match properties.as_slice() {
                [p] if matches!(&p.key, PropertyKey::Ident(k) | PropertyKey::String(k) if k == "default") => {
                    self.holds(function, &p.value, seen)
                }
                _ => false,
            },
            Expression::Value(Value::Binding(local)) => {
                if seen.contains(local) {
                    return false;
                }
                let values = self.values_of(function, local);
                seen.push(local.clone());
                let all =
                    !values.is_empty() && values.iter().all(|v| self.holds(function, v, seen));
                seen.pop();
                all
            }
            _ => self.required(function, value),
        }
    }

    // Every value a local of `function` is given, past the `undefined` it may
    // start with. An empty object filled by one store, `o = {}; o.default = m`,
    // is `{ default: m }`.
    fn values_of(&self, function: u32, local: &Binding) -> Vec<Expression> {
        struct Values<'b> {
            local: &'b Binding,
            found: Vec<&'b Expression>,
            filled: Vec<(&'b str, &'b Expression)>,
        }
        impl<'a: 'b, 'b> Visitor<'a> for Values<'b> {
            fn visit_statement(&mut self, s: &'a Statement) {
                match s {
                    Statement::Assign {
                        target:
                            AssignTarget::Member {
                                object: Expression::Value(Value::Binding(b)),
                                property,
                                ..
                            },
                        value,
                    } if b == self.local => self.filled.push((property.as_str(), value)),
                    Statement::Assign {
                        target: AssignTarget::Binding(b),
                        value,
                    } if b == self.local => self.found.push(value),
                    Statement::Let { name, value, .. } if matches!(self.local, Binding::Variable(v) if v == name) => {
                        self.found.push(value)
                    }
                    _ => {}
                }
                self.walk_statement(s);
            }
        }
        let mut values = Values {
            local,
            found: Vec::new(),
            filled: Vec::new(),
        };
        for s in self.bodies.get(&function).into_iter().flatten() {
            values.visit_statement(s);
        }
        let filled = values.filled;
        values
            .found
            .into_iter()
            .filter(|v| !matches!(v, Expression::Value(Value::Constant(Constant::Undefined))))
            .map(|v| match (v, filled.as_slice()) {
                (Expression::Object { properties }, [("default", m)]) if properties.is_empty() => {
                    (*m).clone()
                }
                _ => v.clone(),
            })
            .collect()
    }

    // Whether `value`, computed in the module function `factory`, is the module
    // that defines the helper: `require(deps[5])`, whatever loader is around it.
    fn required(&mut self, function: u32, value: &Expression) -> bool {
        let Some(module) = self
            .registry
            .function_to_module
            .get(&function)
            .and_then(|m| self.registry.modules.get(m))
        else {
            return false;
        };
        let Some(dep) = dependency(module, value) else {
            return false;
        };
        let Some(target) = self.registry.modules.get(&dep) else {
            return false;
        };
        let factory = target.function_id;
        if let Some(&known) = self.known.get(&factory) {
            return known;
        }
        let children: Vec<u32> = self
            .ctx
            .parent_function
            .iter()
            .filter(|(_, &p)| p == target.function_id)
            .map(|(&c, _)| c)
            .collect();
        let is = children.iter().any(|&c| self.is_helper(c));
        self.known.insert(factory, is);
        is
    }

    // Babel's `asyncToGenerator(fn)`: what it nests makes a `Promise` and names
    // the steps "next" and "throw". `wrapAsyncGenerator`, which steps with
    // "return" too, is not one.
    fn is_helper(&self, function: u32) -> bool {
        let mut strings = Strings::default();
        let mut stack = vec![function];
        let mut seen = HashSet::new();
        while let Some(f) = stack.pop() {
            if !seen.insert(f) {
                continue;
            }
            if seen.len() > 16 {
                return false;
            }
            for s in self.bodies.get(&f).into_iter().flatten() {
                strings.visit_statement(s);
            }
            stack.append(&mut strings.functions);
        }
        let has = |w: &str| strings.words.contains(w);
        has("next") && has("throw") && has("Promise") && !has("return")
    }
}

// The dependency a module loads in `value`, if it is exactly one.
fn dependency(module: &MetroModule, value: &Expression) -> Option<u32> {
    struct Find<'m> {
        module: &'m MetroModule,
        found: Vec<Option<u32>>,
    }
    impl<'a> Visitor<'a> for Find<'_> {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Member {
                object, property, ..
            } = e
            {
                let deps = match object.as_ref() {
                    Expression::Value(Value::Parameter(n)) => {
                        self.module.roles.deps_idx == Some(*n)
                    }
                    Expression::Value(Value::Binding(Binding::Variable(n))) => {
                        self.module.roles.is_deps_param(n)
                    }
                    _ => false,
                };
                if deps {
                    let k = match property {
                        PropertyKey::Index(k) => usize::try_from(*k).ok(),
                        PropertyKey::Computed(k) => match k.as_ref() {
                            Expression::Value(Value::Constant(Constant::Integer(k))) => {
                                usize::try_from(*k).ok()
                            }
                            _ => None,
                        },
                        _ => None,
                    };
                    self.found.push(k.and_then(|k| {
                        crate::analysis::metro::dependency_at(
                            &self.module.indexed_dependencies(),
                            k,
                        )
                    }));
                }
            }
            self.walk_expression(e);
        }
    }
    let mut find = Find {
        module,
        found: Vec::new(),
    };
    find.visit_expression(value);
    match find.found.as_slice() {
        [one] => *one,
        _ => None,
    }
}

// The values a function stores into one slot.
struct Stores<'c> {
    ctx: &'c ClosureContext,
    home: u32,
    place: (u32, u32),
    values: Vec<Expression>,
}

impl<'a> Visitor<'a> for Stores<'_> {
    fn visit_statement(&mut self, s: &'a Statement) {
        if let Statement::Assign {
            target: AssignTarget::Binding(Binding::ClosureVar { level, slot, .. }),
            value,
        } = s
        {
            let owner = self.ctx.slot_owner(self.home, *level);
            if owner.map(|o| (o, *slot)) == Some(self.place) {
                self.values.push(value.clone());
            }
        }
        self.walk_statement(s);
    }
}

// Strings, property names and globals a body names, and the functions it makes.
#[derive(Default)]
struct Strings {
    words: BTreeSet<String>,
    functions: Vec<u32>,
}

impl<'a> Visitor<'a> for Strings {
    fn visit_expression(&mut self, e: &'a Expression) {
        match e {
            Expression::Value(Value::Constant(Constant::String(s))) => {
                self.words.insert(s.to_string());
            }
            Expression::Value(Value::Binding(Binding::Variable(n))) => {
                self.words.insert(n.to_string());
            }
            Expression::Member {
                property: PropertyKey::Ident(p) | PropertyKey::String(p),
                ..
            } => {
                self.words.insert(p.clone());
            }
            Expression::Function { id, .. } => self.functions.push(id.0),
            _ => {}
        }
        self.walk_expression(e);
    }
}
