// What matching an inlined constructor (`inlined_new`, `inlined_derived`) needs to know
// of the rest of the program: how often a variable is written, which of a function's
// locals only stand for another variable, and the bodies of the functions a
// constructor makes, one compiled copy for each place it was inlined.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::analysis::closure::ClosureContext;
use crate::ir::{
    is_undefined_expr, AssignTarget, BinaryOp, Binding, Constant, Expression, PropertyKey, SlotRef,
    Statement, UnaryOp, Value, Var, Visitor,
};

use super::inlined_new::{key, nested, Ctor};

pub(super) struct Around<'a> {
    pub(super) bodies: &'a BTreeMap<u32, Vec<Statement>>,
    pub(super) params: &'a BTreeMap<u32, Vec<Option<String>>>,
    ctx: Option<&'a ClosureContext>,
    slots: HashMap<SlotRef, Slot>,
}

// How many times a captured variable gets a value, and the functions naming it.
#[derive(Default)]
struct Slot {
    writes: u32,
    named_in: Vec<u32>,
}

// Every captured variable. Worked out before the bodies are matched, not when one first
// asks: they are matched on all cores, and a core waiting for its part of this would take up
// another body, which asks too and waits for this to end, for ever.
fn slots_of_all(bodies: &BTreeMap<u32, Vec<Statement>>) -> HashMap<SlotRef, Slot> {
    use rayon::prelude::*;
    let of_body = |(f, body): (&u32, &Vec<Statement>)| {
        let mut slots: HashMap<SlotRef, Slot> = HashMap::new();
        for (v, used) in uses(body) {
            let Some(slot) = v.slot else {
                continue;
            };
            let first = !slots.contains_key(&slot);
            let s = slots.entry(slot).or_default();
            s.named_in = vec![*f];
            s.writes += u32::from(used.is_write(first));
        }
        slots
    };
    let join = |mut a: HashMap<SlotRef, Slot>, b: HashMap<SlotRef, Slot>| {
        for (slot, s) in b {
            let all = a.entry(slot).or_default();
            all.writes += s.writes;
            all.named_in.extend(s.named_in);
        }
        a
    };
    bodies.par_iter().map(of_body).reduce(HashMap::new, join)
}

impl<'a> Around<'a> {
    pub(super) fn new(
        bodies: &'a BTreeMap<u32, Vec<Statement>>,
        params: &'a BTreeMap<u32, Vec<Option<String>>>,
        ctx: Option<&'a ClosureContext>,
    ) -> Self {
        Around {
            bodies,
            params,
            ctx,
            slots: slots_of_all(bodies),
        }
    }

    // The function whose scope, or a block of it, holds this slot.
    pub(super) fn function_of(&self, slot: SlotRef) -> u32 {
        (self.ctx).map_or(slot.owner, |ctx| ctx.scope_function(slot.owner))
    }

    fn slot(&self, slot: SlotRef) -> Option<&Slot> {
        self.slots.get(&slot)
    }

    // The variable in this slot gets one value, whoever looks.
    pub(super) fn is_set_once(&self, slot: SlotRef) -> bool {
        self.slot(slot).is_some_and(|s| s.writes == 1)
    }

    // `tmp = Kinds`, the local written only there and `Kinds` set once, by
    // another function: `tmp` is `Kinds`. A class is its own function's too.
    pub(super) fn aliases(&self, body: &[Statement], ctors: &[Ctor]) -> HashMap<String, Var> {
        let mut defined: HashMap<String, (u32, Option<Var>)> = HashMap::new();
        super::inlined_new::each_statement(body, &mut |s| {
            if let Some((Binding::Variable(to), Expression::Value(Value::Binding(from)))) =
                super::inlined_new::definition(s)
            {
                if let (None, Binding::Variable(from)) = (to.slot, from) {
                    defined.entry(to.name.clone()).or_default().1 = Some(from.clone());
                }
            }
        });
        let (mut here, mut seen) = (HashSet::new(), HashSet::new());
        for (v, used) in uses(body) {
            let first = seen.insert(&v.name);
            if used.is_write(first) {
                here.extend(v.slot);
                if let Some(d) = defined.get_mut(&v.name) {
                    d.0 += 1;
                }
            }
        }
        let is_fixed = |v: &Var| {
            v.slot.is_some_and(|slot| {
                self.is_set_once(slot)
                    && (!here.contains(&slot) || ctors.iter().any(|c| c.slots.contains(&slot)))
            })
        };
        defined
            .into_iter()
            .filter_map(|(name, (n, v))| Some((name, v.filter(|v| n == 1 && is_fixed(v))?)))
            .collect()
    }

    // Whether a function other than `f` and those made in these statements
    // names the variable in this slot.
    pub(super) fn is_named_outside(&self, f: u32, made_in: &[Statement], slot: SlotRef) -> bool {
        let mut inside = HashSet::from([f]);
        let mut todo = functions_in(made_in);
        while let Some(f) = todo.pop() {
            if inside.insert(f) {
                todo.extend(
                    self.bodies
                        .get(&f)
                        .map(|b| functions_in(b))
                        .into_iter()
                        .flatten(),
                );
            }
        }
        (self.slot(slot)).is_none_or(|s| s.named_in.iter().any(|f| !inside.contains(f)))
    }
}

fn functions_in(stmts: &[Statement]) -> Vec<u32> {
    struct F(Vec<u32>);
    impl<'a> Visitor<'a> for F {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Function { id, .. } = e {
                self.0.push(id.0);
            }
            self.walk_expression(e);
        }
        fn visit_statement(&mut self, s: &'a Statement) {
            if let Statement::Class { methods, .. } = s {
                for m in methods {
                    if let Expression::Function { id, .. } = &m.value {
                        self.0.push(id.0);
                    }
                }
            }
            self.walk_statement(s);
        }
    }
    let mut f = F(vec![]);
    for s in stmts {
        f.visit_statement(s);
    }
    f.0
}

#[derive(Clone, Copy, PartialEq)]
enum Use {
    // Declared, with no value.
    Declared,
    // Set to `undefined`: what an environment slot starts as, where nothing
    // named the variable before.
    Undefined,
    Written,
    Read,
}

impl Use {
    fn is_write(self, first: bool) -> bool {
        self == Use::Written || self == Use::Undefined && !first
    }
}

// Every mention of a variable, in order.
fn uses(stmts: &[Statement]) -> Vec<(&Var, Use)> {
    struct U<'a>(Vec<(&'a Var, Use)>);
    impl<'a> Visitor<'a> for U<'a> {
        fn visit_statement(&mut self, s: &'a Statement) {
            match s {
                Statement::Let { name, value, .. } => {
                    let used = if is_undefined_expr(value) {
                        Use::Declared
                    } else {
                        Use::Written
                    };
                    self.0.push((name, used));
                }
                Statement::Class { name, .. } => self.0.push((name, Use::Written)),
                Statement::Assign {
                    target: AssignTarget::Binding(Binding::Variable(v)),
                    value,
                } if is_undefined_expr(value) => {
                    self.0.push((v, Use::Undefined));
                    return;
                }
                _ => {}
            }
            self.walk_statement(s);
        }
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                self.0.push((v, Use::Written));
            }
            self.walk_assign_target(t);
        }
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                self.0.push((v, Use::Read));
            }
            self.walk_expression(e);
        }
    }
    let mut u = U(vec![]);
    for s in stmts {
        u.visit_statement(s);
    }
    u.0
}

// The ways a constructor can be written out at a `new`: as it is; without the
// `return this` it ends in, in whichever branch; its parameter pattern read
// property by property; its parameters' defaults left to the caller.
pub(super) struct Shape {
    pub(super) body: Vec<Statement>,
    // A local that is a parameter or its default.
    pub(super) defaults: HashMap<String, (usize, Constant)>,
}

pub(super) fn shapes(ctor: &Ctor) -> Vec<Shape> {
    let mut out = vec![Shape {
        body: ctor.body.clone(),
        defaults: HashMap::new(),
    }];
    let add = |out: &mut Vec<Shape>, change: &dyn Fn(&Shape) -> Option<Shape>| {
        let more: Vec<_> = out.iter().filter_map(change).collect();
        out.extend(more);
    };
    add(&mut out, &|s| {
        let mut body = s.body.clone();
        strip_returns(&mut body).then(|| Shape {
            body,
            defaults: s.defaults.clone(),
        })
    });
    add(&mut out, &|s| {
        let body: Vec<_> = s.body.iter().flat_map(read_one_by_one).collect();
        (body.len() != s.body.len()).then(|| Shape {
            body,
            defaults: s.defaults.clone(),
        })
    });
    add(&mut out, &|s| {
        let (body, defaults) = without_defaults(ctor, &s.body);
        (!defaults.is_empty()).then_some(Shape { body, defaults })
    });
    out
}

fn is_return_this(s: &Statement) -> bool {
    matches!(
        s,
        Statement::Return(None | Some(Expression::Value(Value::This)))
    )
}

fn strip_returns(list: &mut Vec<Statement>) -> bool {
    let mut stripped = false;
    if list.last().is_some_and(is_return_this) {
        list.pop();
        stripped = true;
    }
    if let Some(Statement::If {
        then_body,
        else_body,
        ..
    }) = list.last_mut()
    {
        stripped |= strip_returns(then_body);
        stripped |= strip_returns(else_body);
    }
    stripped
}

// `({ a: this.a, b: this.b } = from)` as `this.a = from.a; this.b = from.b`.
fn read_one_by_one(s: &Statement) -> Vec<Statement> {
    if let Statement::Assign {
        target: AssignTarget::DestructuringObject(properties),
        value: value @ Expression::Value(_),
    } = s
    {
        let plain = |(k, _, default): &(String, AssignTarget, Option<Expression>)| {
            default.is_none() && crate::util::is_valid_identifier(k)
        };
        if properties.iter().all(plain) {
            return (properties.iter())
                .map(|(k, target, _)| Statement::Assign {
                    target: target.clone(),
                    value: Expression::Member {
                        object: Box::new(value.clone()),
                        property: PropertyKey::Ident(k.clone()),
                        optional: false,
                    },
                })
                .collect();
        }
    }
    vec![s.clone()]
}

// `flag = arg2; if (arg2 === undefined) { flag = false; }` taken out, for each
// local that gets its value there alone.
fn without_defaults(
    ctor: &Ctor,
    body: &[Statement],
) -> (Vec<Statement>, HashMap<String, (usize, Constant)>) {
    use super::inlined_new::definition;
    let mut defaults = HashMap::new();
    let mut out = Vec::new();
    let mut i = 0;
    while i < body.len() {
        let found = (|| {
            let (local, from) = definition(&body[i])?;
            let Binding::Variable(v) = &local else {
                return None;
            };
            let param = param_of(ctor, from)?;
            let Statement::If {
                condition,
                then_body,
                else_body,
            } = body.get(i + 1)?
            else {
                return None;
            };
            let [set] = then_body.as_slice() else {
                return None;
            };
            let (to, Expression::Value(Value::Constant(default))) = definition(set)? else {
                return None;
            };
            let fits = to == local
                && v.slot.is_none()
                && else_body.is_empty()
                && is_undefined_test(condition, from)
                && *default != Constant::Undefined
                && (uses(body).iter())
                    .filter(|(w, used)| w.name == v.name && used.is_write(false))
                    .count()
                    == 2;
            fits.then(|| (key(&local), (param, default.clone())))
        })();
        if let Some((k, d)) = found {
            defaults.insert(k, d);
            i += 2;
        } else {
            out.push(body[i].clone());
            i += 1;
        }
    }
    (out, defaults)
}

fn param_of(ctor: &Ctor, e: &Expression) -> Option<usize> {
    match e {
        Expression::Value(Value::Parameter(i)) => Some(*i as usize),
        Expression::Value(Value::Binding(Binding::Variable(v))) => {
            (ctor.params.iter()).position(|p| p.as_deref() == Some(v.name.as_str()))
        }
        _ => None,
    }
}

fn is_undefined_test(e: &Expression, of: &Expression) -> bool {
    let compares = |e: &Expression, wanted: BinaryOp| {
        matches!(e, Expression::Binary { op, left, right }
            if *op == wanted && **left == *of
                && matches!(**right, Expression::Value(Value::Constant(Constant::Undefined))))
    };
    match e {
        Expression::Unary {
            op: UnaryOp::Not,
            operand,
        } => compares(operand, BinaryOp::StrictNeq),
        e => compares(e, BinaryOp::StrictEq),
    }
}

// Nothing runs on past these statements.
pub(super) fn ends(stmts: &[Statement]) -> bool {
    match stmts.last() {
        Some(Statement::Return(_) | Statement::Throw(_)) => true,
        Some(
            s @ Statement::If {
                then_body,
                else_body,
                ..
            },
        ) => !nested(s).is_empty() && ends(then_body) && ends(else_body),
        Some(Statement::Block(b)) => ends(b),
        _ => false,
    }
}
