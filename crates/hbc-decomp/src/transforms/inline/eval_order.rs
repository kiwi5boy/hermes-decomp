// Which deferred values an inliner has to write out before a statement.
//
// Both inliners (`inline_expressions` for registers, `inline_named_variables` for
// names) hold a single-use value back and put it where it is read. That moves it: past
// what the statement does before it reaches the use, past the values deferred after it,
// or behind them. `const t = f(o); return o.x + t` printed `o.x + f(o)`, which reads
// `o.x` before the call that sets it, and nothing about the output looks wrong.
//
// Two things may change places unless one may write memory and the other reads or writes
// it. The statement's own reads and writes are listed in the order it runs them
// (`Events`), a use of a deferred value standing for what that value does.

use crate::ir::{
    AssignTarget, BinaryOp, Binding, Expression, PropertyKey, Statement, UnaryOp, Value, Visitor,
};

// What a deferred value is read by.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Key<'a> {
    Register(u32),
    Name(&'a str),
}

// Whether a function called from here may store the captured slot a binding names
// (`ClosureContext::changing_slots`).
pub type Changing<'a> = &'a (dyn Fn(&Binding) -> bool + Sync);

// What a value or a part of a statement touches: properties, captured slots, and
// whether it runs other code, which may touch any property and any changing slot.
#[derive(Clone, Copy, Default, Debug)]
pub(crate) struct Nature {
    reads: bool,
    writes: bool,
    runs: bool,
    reads_changing: bool,
    // One bit per slot, by its number: two slots may share one.
    slots_read: u64,
    slots_written: u64,
}

impl Nature {
    pub(crate) fn swaps_with(self, other: Nature) -> bool {
        let before = |a: Nature, b: Nature| {
            (a.writes && (b.reads || b.writes))
                || (a.runs && (b.reads_changing || b.slots_written != 0))
                || a.slots_written & (b.slots_read | b.slots_written) != 0
        };
        !before(self, other) && !before(other, self)
    }

    // Whether it may call a function: any one, so also one that reads what is moved.
    pub(crate) fn runs_code(self) -> bool {
        self.runs
    }

    pub(crate) fn add(&mut self, n: Nature) {
        self.reads |= n.reads;
        self.writes |= n.writes;
        self.runs |= n.runs;
        self.reads_changing |= n.reads_changing;
        self.slots_read |= n.slots_read;
        self.slots_written |= n.slots_written;
    }

    fn is_none(self) -> bool {
        !(self.reads || self.writes) && self.slots_read | self.slots_written == 0
    }
}

fn slot_bit(b: &Binding) -> Option<u64> {
    match b {
        Binding::ClosureVar { slot, .. } => Some(1 << (slot % 64)),
        Binding::Variable(v) => v.slot.map(|s| 1 << (s.slot % 64)),
        Binding::Register(_) => None,
    }
}

#[derive(Clone, Copy)]
enum Event {
    // The deferred value at this index, and whether it may be reached never.
    Use(usize, bool),
    Does(Nature),
}

const NOTHING: Nature = Nature {
    reads: false,
    writes: false,
    runs: false,
    reads_changing: false,
    slots_read: 0,
    slots_written: 0,
};
const READ: Event = Event::Does(Nature {
    reads: true,
    ..NOTHING
});
const WRITE: Event = Event::Does(Nature {
    writes: true,
    ..NOTHING
});
const CALL: Event = Event::Does(Nature {
    writes: true,
    runs: true,
    ..NOTHING
});

struct Events<'k> {
    changing: Changing<'k>,
    keys: &'k [Key<'k>],
    list: Vec<Event>,
    maybe: bool,
}

impl Events<'_> {
    // What only runs on some paths.
    fn maybe(&mut self, f: impl FnOnce(&mut Self)) {
        let outer = std::mem::replace(&mut self.maybe, true);
        f(self);
        self.maybe = outer;
    }

    // What a loop repeats: everything in it also runs before each use in it.
    fn repeated(&mut self, f: impl FnOnce(&mut Self)) {
        let from = self.list.len();
        self.maybe(f);
        let mut all = Nature::default();
        let mut uses = Vec::new();
        for e in &self.list[from..] {
            match e {
                Event::Use(..) => uses.push(*e),
                Event::Does(n) => all.add(*n),
            }
        }
        if !uses.is_empty() {
            self.list.push(Event::Does(all));
            self.list.extend(uses);
        }
    }

    // The function a call calls is looked up before its arguments run, and was in the
    // bytecode too: only what its object is counts.
    fn callee(&mut self, e: &Expression) {
        match e {
            Expression::Member {
                object, property, ..
            } => {
                self.callee(object);
                if let PropertyKey::Computed(k) = property {
                    self.visit_expression(k);
                }
            }
            Expression::Value(Value::Binding(b)) => {
                self.used(b);
            }
            _ => self.visit_expression(e),
        }
    }

    fn used(&mut self, b: &Binding) -> bool {
        let at = self.keys.iter().position(|k| match (k, b) {
            (Key::Register(r), Binding::Register(b)) => r == b,
            (Key::Name(n), Binding::Variable(v)) => v.name == *n,
            _ => false,
        });
        if let Some(i) = at {
            self.list.push(Event::Use(i, self.maybe));
        }
        at.is_some()
    }

    fn statements(&mut self, body: &[Statement]) {
        for s in body {
            self.visit_statement(s);
        }
    }

    fn assign(&mut self, target: &AssignTarget, value: &Expression) {
        match target {
            AssignTarget::Binding(b) => {
                self.visit_expression(value);
                if let Some(bit) = slot_bit(b) {
                    self.list.push(Event::Does(Nature {
                        slots_written: bit,
                        ..NOTHING
                    }));
                }
            }
            AssignTarget::Member { .. } | AssignTarget::Index { .. } => {
                self.walk_assign_target(target);
                self.visit_expression(value);
                self.list.push(WRITE);
            }
            _ => {
                self.visit_expression(value);
                self.list.push(READ);
                self.walk_assign_target(target);
                self.list.push(WRITE);
            }
        }
    }
}

impl<'a> Visitor<'a> for Events<'_> {
    fn visit_expression(&mut self, e: &'a Expression) {
        match e {
            Expression::Value(Value::Binding(b)) => {
                if !self.used(b) {
                    if let Some(bit) = slot_bit(b) {
                        self.list.push(Event::Does(Nature {
                            slots_read: bit,
                            reads_changing: (self.changing)(b),
                            ..NOTHING
                        }));
                    }
                }
            }
            Expression::Member {
                object, property, ..
            } => {
                self.walk_expression(e);
                let builtin = matches!(object.as_ref(), Expression::Value(Value::Global))
                    && matches!(property, PropertyKey::Ident(n)
                        if crate::ir::expr::display::is_builtin_global(n));
                if !builtin && !matches!(object.as_ref(), Expression::Value(Value::Constant(_))) {
                    self.list.push(READ);
                }
            }
            Expression::Call { callee, arguments } | Expression::New { callee, arguments } => {
                self.callee(callee);
                // Before the receivers are stripped, the first argument is one: read
                // with the function, whatever it was copied to.
                let receiver = matches!(e, Expression::Call { .. })
                    && matches!(self.keys.first(), Some(Key::Register(_)));
                if let (true, Some(this)) = (receiver, arguments.first()) {
                    self.callee(this);
                }
                for a in arguments.iter().skip(usize::from(receiver)) {
                    self.visit_expression(a);
                }
                // `Object.create(p)`, a constructor's new object, runs no other code.
                if !super::strip_this::is_object_create(callee) && !is_text_call(callee, arguments)
                {
                    self.list.push(CALL);
                }
            }
            Expression::Conditional {
                condition,
                then_expr,
                else_expr,
            } => {
                self.visit_expression(condition);
                self.maybe(|s| {
                    s.visit_expression(then_expr);
                    s.visit_expression(else_expr);
                });
            }
            Expression::Binary {
                op: BinaryOp::And | BinaryOp::Or | BinaryOp::NullishCoalesce,
                left,
                right,
            } => {
                self.visit_expression(left);
                self.maybe(|s| s.visit_expression(right));
            }
            Expression::Assignment { target, value } => {
                self.assign(target, value);
            }
            Expression::Await(_)
            | Expression::Yield { .. }
            | Expression::Unknown { .. }
            | Expression::Spread(_) => {
                self.walk_expression(e);
                self.list.push(CALL);
            }
            Expression::Unary {
                op: UnaryOp::Delete,
                ..
            } => {
                self.walk_expression(e);
                self.list.push(WRITE);
            }
            _ => self.walk_expression(e),
        }
    }

    fn visit_assign_target(&mut self, t: &'a AssignTarget) {
        self.walk_assign_target(t);
    }

    fn visit_statement(&mut self, s: &'a Statement) {
        match s {
            Statement::Assign { target, value } => self.assign(target, value),
            Statement::Delete { .. } => {
                self.walk_statement(s);
                self.list.push(WRITE);
            }
            Statement::If {
                condition,
                then_body,
                else_body,
            } => {
                self.visit_expression(condition);
                self.maybe(|s| {
                    s.statements(then_body);
                    s.statements(else_body);
                });
            }
            Statement::Switch {
                discriminant,
                cases,
                default,
            } => {
                self.visit_expression(discriminant);
                self.maybe(|s| {
                    for (value, body) in cases {
                        s.visit_expression(value);
                        s.statements(body);
                    }
                    s.statements(default.as_deref().unwrap_or_default());
                });
            }
            Statement::ForIn { object, body, .. } => {
                self.visit_expression(object);
                self.repeated(|s| s.statements(body));
            }
            Statement::ForOf { iterable, body, .. } => {
                self.visit_expression(iterable);
                self.list.push(CALL);
                self.repeated(|s| s.statements(body));
            }
            // `label0: { ... }`, which runs once.
            Statement::DoWhile { body, condition } if runs_once(condition) => {
                self.maybe(|s| s.statements(body));
            }
            Statement::While { .. } | Statement::DoWhile { .. } => {
                self.repeated(|v| v.walk_statement(s));
            }
            Statement::For {
                init,
                condition,
                update,
                body,
            } => {
                if let Some(i) = init {
                    self.visit_statement(i);
                }
                self.repeated(|s| {
                    if let Some(c) = condition {
                        s.visit_expression(c);
                    }
                    s.statements(body);
                    if let Some(u) = update {
                        s.visit_statement(u);
                    }
                });
            }
            _ => self.walk_statement(s),
        }
    }
}

// `"a_b".split("_")`: a constant's own method, given constants.
fn is_text_call(callee: &Expression, arguments: &[Expression]) -> bool {
    let constant = |e: &Expression| matches!(e, Expression::Value(Value::Constant(_)));
    matches!(callee, Expression::Member { object, property, .. }
        if constant(object) && property.computed().is_none())
        && arguments.iter().all(constant)
}

fn runs_once(condition: &Expression) -> bool {
    matches!(condition, Expression::Unary { op: UnaryOp::Not, operand }
        if matches!(operand.as_ref(),
            Expression::Value(Value::Constant(crate::ir::Constant::String(s))) if !s.is_empty()))
}

// What a statement does; for a store into an object, without and with the store.
pub(crate) fn nature_of_statement(stmt: &Statement, changing: Changing<'_>) -> (Nature, Nature) {
    let mut v = Events {
        changing,
        keys: &[],
        list: Vec::new(),
        maybe: false,
    };
    v.visit_statement(stmt);
    let all = sum(&v.list);
    if is_store(stmt) {
        // The store comes last.
        v.list.pop();
    }
    (sum(&v.list), all)
}

pub(crate) fn nature_of(e: &Expression, changing: Changing<'_>) -> Nature {
    let mut v = Events {
        changing,
        keys: &[],
        list: Vec::new(),
        maybe: false,
    };
    v.visit_expression(e);
    sum(&v.list)
}

fn sum(list: &[Event]) -> Nature {
    list.iter().fold(Nature::default(), |mut all, e| {
        if let Event::Does(n) = e {
            all.add(*n);
        }
        all
    })
}

// Stands where a deferred value was assigned. Written out after all, it goes back there:
// where the pass gave up on it may be past statements it ran before.
const HELD: &str = "\0held";

pub(crate) fn held() -> Statement {
    Statement::Comment(HELD.to_string())
}

pub(crate) fn drop_held(stmts: &mut Vec<Statement>) {
    stmts.retain(|s| !matches!(s, Statement::Comment(c) if c == HELD));
}

// `o.x = v`, `o[k] = v`.
pub(crate) fn is_store(stmt: &Statement) -> bool {
    matches!(
        stmt,
        Statement::Assign {
            target: AssignTarget::Member { .. } | AssignTarget::Index { .. },
            ..
        }
    )
}

// How the statement stands to the deferred values.
#[derive(Clone, Copy, Default)]
pub(crate) struct Place {
    // It is deferred in its turn, behind every value that still waits; otherwise it
    // runs ahead of those.
    pub defers: bool,
    // It stores into a literal nothing else has seen yet.
    pub fills_fresh: bool,
}

// Marks in `out` the values of `deferred` (oldest first) that must be written out before
// `stmt`, given the ones already marked.
pub(crate) fn mark_written_out(
    stmt: &Statement,
    deferred: &[(Key<'_>, &Expression)],
    place: Place,
    changing: Changing<'_>,
    out: &mut [bool],
) {
    let natures: Vec<Nature> = deferred
        .iter()
        .map(|(_, e)| nature_of(e, changing))
        .collect();
    if natures.iter().all(|n| n.is_none()) {
        return;
    }
    let keys: Vec<Key<'_>> = deferred.iter().map(|(k, _)| *k).collect();
    let mut events = Events {
        changing,
        keys: &keys,
        list: Vec::new(),
        maybe: false,
    };
    events.visit_statement(stmt);
    let mut events = events.list;
    if place.fills_fresh {
        // The store comes last.
        events.pop();
    }
    let defers = place.defers;
    let own = sum(&events);
    let last: Vec<Option<usize>> = (0..keys.len())
        .map(|i| {
            events
                .iter()
                .rposition(|e| matches!(e, Event::Use(j, _) if *j == i))
        })
        .collect();
    loop {
        let stays = |i: usize| {
            let n = natures[i];
            // Written out, the later value would run ahead of this one.
            if (i + 1..keys.len()).any(|j| out[j] && !n.swaps_with(natures[j])) {
                return false;
            }
            let Some(at) = last[i] else {
                // Waits on. The statement runs first, with the later values it takes.
                return defers
                    || (n.swaps_with(own)
                        && (i + 1..keys.len())
                            .all(|j| out[j] || last[j].is_none() || n.swaps_with(natures[j])));
            };
            if n.writes && matches!(events[at], Event::Use(_, true)) {
                return false;
            }
            // Deferred with the statement, it goes behind the values that wait.
            if defers
                && (i + 1..keys.len())
                    .any(|j| !out[j] && last[j].is_none() && !n.swaps_with(natures[j]))
            {
                return false;
            }
            events[..at].iter().all(|e| match *e {
                Event::Does(own) => n.swaps_with(own),
                Event::Use(j, _) => j <= i || out[j] || n.swaps_with(natures[j]),
            })
        };
        let Some(i) = (0..keys.len()).find(|&i| !out[i] && !stays(i)) else {
            return;
        };
        log::trace!(target: "order", "{} | {stmt} | last {:?} own {own:?}", deferred[i].1, last[i]);
        out[i] = true;
    }
}

// What a value moves above when it goes up past statements that stay where they are, and
// whether it may: the question every fold that lifts a value asks. A store into a literal
// nothing else has seen yet changes nothing the value can read, unless the value is what
// sees it next: `inner.children = xs; outer.children = jsx(View, inner)`.
pub(crate) struct Crossed<'c> {
    changing: Changing<'c>,
    registers: crate::ir::FreshObjects,
    names: super::inline_named::FreshLiterals,
    all: Nature,
    filled: Vec<Binding>,
}

// How far back a literal still counts as new.
const LOOK_BACK: usize = 64;

impl<'c> Crossed<'c> {
    // For values that move up to the statement `at` of `list`.
    pub(crate) fn from(list: &[Statement], at: usize, changing: Changing<'c>) -> Self {
        let mut c = Crossed {
            changing,
            registers: Default::default(),
            names: Default::default(),
            all: NOTHING,
            filled: Vec::new(),
        };
        for s in &list[at.saturating_sub(LOOK_BACK)..=at] {
            c.look(s);
        }
        c
    }

    fn look(&mut self, stmt: &Statement) {
        self.registers.step(stmt);
        self.names.step(stmt);
    }

    // `stmt` stays, below the place the values move to.
    pub(crate) fn past(&mut self, stmt: &Statement) {
        let mut events = Events {
            changing: self.changing,
            keys: &[],
            list: Vec::new(),
            maybe: false,
        };
        events.visit_statement(stmt);
        let mut events = events.list;
        if is_store(stmt)
            && !(self.registers.stores_to_shared(stmt) && self.names.stores_to_shared(stmt))
        {
            // The store comes last.
            events.pop();
            self.filled.extend(stored_into(stmt).cloned());
        }
        self.all.add(sum(&events));
        self.look(stmt);
    }

    pub(crate) fn lets(&self, value: &Expression) -> bool {
        self.swaps(value, self.all)
    }

    fn swaps(&self, value: &Expression, all: Nature) -> bool {
        if all.is_none() && self.filled.is_empty() {
            return true;
        }
        let n = nature_of(value, self.changing);
        n.is_none() || n.swaps_with(all) && !names_any(value, |b| self.filled.contains(b))
    }

    // The same for a value that goes down past them, where the caller has looked at the
    // captured slots they store: a call that ran before a slot was first set has no use
    // for it, while one moved above that store would miss it.
    pub(crate) fn lets_down(&self, value: &Expression) -> bool {
        let all = Nature {
            slots_written: 0,
            ..self.all
        };
        self.swaps(value, all)
    }
}

// The variable whose object `stmt` stores into.
fn stored_into(stmt: &Statement) -> Option<&Binding> {
    match stmt {
        Statement::Assign {
            target:
                AssignTarget::Member {
                    object: Expression::Value(Value::Binding(b)),
                    ..
                }
                | AssignTarget::Index {
                    object: Expression::Value(Value::Binding(b)),
                    ..
                },
            ..
        } => Some(b),
        _ => None,
    }
}

fn names_any(value: &Expression, is: impl Fn(&Binding) -> bool) -> bool {
    struct Names<F>(F, bool);
    impl<'a, F: Fn(&Binding) -> bool> Visitor<'a> for Names<F> {
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(b)) = e {
                self.1 |= (self.0)(b);
            }
            self.walk_expression(e);
        }
    }
    let mut v = Names(is, false);
    v.visit_expression(value);
    v.1
}

// Whether `value` may go in the place of the property `at`: it runs before those that
// follow, and ran after them.
pub(crate) fn passes_later(
    properties: &[crate::ir::ObjectProperty],
    at: usize,
    value: &Expression,
    changing: Changing<'_>,
) -> bool {
    let later = &properties[at + 1..];
    let n = nature_of(value, changing);
    n.is_none()
        || later.iter().all(|p| {
            n.swaps_with(nature_of(&p.value, changing))
                && (p.key.computed()).is_none_or(|k| n.swaps_with(nature_of(k, changing)))
        })
}

// The same for the element `at` of an array.
pub(crate) fn passes_later_elements(
    elements: &[Option<Expression>],
    at: usize,
    value: &Expression,
    changing: Changing<'_>,
) -> bool {
    let later = elements.get(at + 1..).unwrap_or_default();
    let n = nature_of(value, changing);
    n.is_none() || (later.iter().flatten()).all(|e| n.swaps_with(nature_of(e, changing)))
}

// What ran, by step (1, 2, …), for values that move up to places at different steps:
// the last step that did each thing.
pub(crate) struct Ran {
    reads: usize,
    writes: usize,
    runs: usize,
    reads_changing: usize,
    slots_read: [usize; 64],
    slots_written: [usize; 64],
    // The new literals stored into, by name (see `Crossed`).
    filled: std::collections::HashMap<String, usize>,
}

impl Default for Ran {
    fn default() -> Self {
        Ran {
            reads: 0,
            writes: 0,
            runs: 0,
            reads_changing: 0,
            slots_read: [0; 64],
            slots_written: [0; 64],
            filled: Default::default(),
        }
    }
}

impl Ran {
    // `fills_fresh`: the statement stores into a literal nothing else has seen yet.
    pub(crate) fn step(
        &mut self,
        step: usize,
        stmt: &Statement,
        fills_fresh: bool,
        changing: Changing<'_>,
    ) {
        let (without, whole) = nature_of_statement(stmt, changing);
        let n = if fills_fresh { without } else { whole };
        if let (true, Some(Binding::Variable(v))) = (fills_fresh, stored_into(stmt)) {
            self.filled.insert(v.name.clone(), step);
        }
        for (did, last) in [
            (n.reads, &mut self.reads),
            (n.writes, &mut self.writes),
            (n.runs, &mut self.runs),
            (n.reads_changing, &mut self.reads_changing),
        ] {
            if did {
                *last = step;
            }
        }
        for (bits, last) in [
            (n.slots_read, &mut self.slots_read),
            (n.slots_written, &mut self.slots_written),
        ] {
            let mut bits = bits;
            while bits != 0 {
                last[bits.trailing_zeros() as usize] = step;
                bits &= bits - 1;
            }
        }
    }

    // Whether `value` may move above everything after the step `since`.
    pub(crate) fn lets(&self, since: usize, value: &Expression, changing: Changing<'_>) -> bool {
        let n = nature_of(value, changing);
        if n.is_none() {
            return true;
        }
        let filled = |b: &Binding| {
            matches!(b, Binding::Variable(v)
                if self.filled.get(&v.name).is_some_and(|&s| s > since))
        };
        if !self.filled.is_empty() && names_any(value, filled) {
            return false;
        }
        let slots = |last: &[usize; 64]| {
            (0..64)
                .filter(|&i| last[i] > since)
                .fold(0u64, |all, i| all | 1 << i)
        };
        n.swaps_with(Nature {
            reads: self.reads > since,
            writes: self.writes > since,
            runs: self.runs > since,
            reads_changing: self.reads_changing > since,
            slots_read: slots(&self.slots_read),
            slots_written: slots(&self.slots_written),
        })
    }
}

// Whether a function called from here may change what `value` reads of the captured slots.
pub(crate) fn reads_changing(value: &Expression, changing: Changing<'_>) -> bool {
    nature_of(value, changing).reads_changing
}

// Whether nothing a statement does can change `value`: `copy_holds` is then always so.
pub(crate) fn always_holds(value: &Expression, changing: Changing<'_>) -> bool {
    nature_of(value, changing).is_none()
}

// Whether the copy of `value` that `key` holds is still right where `stmt` reads it, and
// after `stmt`.
pub(crate) fn copy_holds(
    key: Key<'_>,
    value: &Expression,
    stmt: &Statement,
    changing: Changing<'_>,
) -> (bool, bool) {
    let n = nature_of(value, changing);
    if n.is_none() {
        return (true, true);
    }
    let mut out = [false];
    let list = [(key, value)];
    mark_written_out(stmt, &list, Place::default(), changing, &mut out);
    let mut events = Events {
        changing,
        keys: &[],
        list: Vec::new(),
        maybe: false,
    };
    events.visit_statement(stmt);
    (!out[0], n.swaps_with(sum(&events.list)))
}

#[cfg(test)]
mod tests {
    use super::*;

    // `inner = {}; outer = {}; inner.x = 1; outer.y = <value>`
    #[test]
    fn a_value_does_not_pass_the_filling_of_what_it_reads() {
        let object = |n: &str| Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(crate::ir::Var::free(n))),
            value: Expression::Object { properties: vec![] },
        };
        let list = [object("inner"), object("outer")];
        let fill = Statement::Assign {
            target: AssignTarget::Member {
                object: name("inner"),
                property: "x".into(),
                own: false,
            },
            value: name("v"),
        };
        let mut crossed = Crossed::from(&list, 1, &|_| true);
        crossed.past(&fill);
        let mut ran = Ran::default();
        ran.step(2, &fill, true, &|_| true);
        let made = |of: &str| Expression::call(name("jsx"), vec![name(of)]);
        for (value, may) in [
            (made("inner"), false),
            (made("other"), true),
            (name("inner"), true),
        ] {
            assert_eq!(crossed.lets(&value), may, "{value}");
            assert_eq!(ran.lets(1, &value, &|_| true), may, "{value}");
            assert!(ran.lets(2, &value, &|_| true));
        }
    }

    fn name(n: &str) -> Expression {
        Expression::Value(Value::Binding(Binding::Variable(crate::ir::Var::free(n))))
    }
    fn call(f: &str) -> Expression {
        Expression::call(name(f), vec![name("o")])
    }
    fn marks(stmt: Expression, deferred: &[(&str, Expression)]) -> Vec<bool> {
        let list: Vec<_> = deferred.iter().map(|(n, e)| (Key::Name(n), e)).collect();
        let mut out = vec![false; list.len()];
        mark_written_out(
            &Statement::Return(Some(stmt)),
            &list,
            Place::default(),
            &|_| true,
            &mut out,
        );
        out
    }
    fn plus(a: Expression, b: Expression) -> Expression {
        Expression::binary(BinaryOp::Add, a, b)
    }

    // `t = f(o); return o.x + t`, and `return t + o.x`.
    #[test]
    fn a_call_does_not_pass_a_read() {
        let read = || Expression::member(name("o"), "x");
        assert_eq!(marks(plus(read(), name("t")), &[("t", call("f"))]), [true]);
        assert_eq!(marks(plus(name("t"), read()), &[("t", call("f"))]), [false]);
    }

    // `t = f(o); return n + t` with `n` captured, which `f` may store.
    #[test]
    fn a_call_does_not_pass_a_changing_slot() {
        let slot = Binding::ClosureVar {
            level: 1,
            slot: 0,
            scope: Default::default(),
        };
        let stmt = Statement::Return(Some(plus(
            Expression::Value(Value::Binding(slot)),
            name("t"),
        )));
        let value = call("f");
        for changing in [true, false] {
            let mut out = [false];
            let list = [(Key::Name("t"), &value)];
            mark_written_out(&stmt, &list, Place::default(), &|_| changing, &mut out);
            assert_eq!(out, [changing]);
        }
    }

    // `s = o.x; t = f(o); return t + s`: only the read goes first.
    #[test]
    fn a_read_stays_ahead_of_a_later_call() {
        let list = [("s", Expression::member(name("o"), "x")), ("t", call("f"))];
        assert_eq!(marks(plus(name("t"), name("s")), &list), [true, false]);
        assert_eq!(marks(plus(name("s"), name("t")), &list), [false, false]);
    }

    // `t = f(o); return c ? t : 1` ran `f` on one path only.
    #[test]
    fn a_call_does_not_move_into_a_branch() {
        let cond = |c: Expression| Expression::Conditional {
            condition: Box::new(c),
            then_expr: Box::new(name("t")),
            else_expr: Box::new(name("o")),
        };
        assert_eq!(marks(cond(name("c")), &[("t", call("f"))]), [true]);
    }

    // `print(fill(o).join(), o.seen.join())`: two calls and a read between them.
    #[test]
    fn what_is_written_out_takes_what_it_cannot_pass() {
        let list = [
            ("a", call("f")),
            ("b", Expression::member(name("o"), "x")),
            ("c", call("g")),
        ];
        assert_eq!(
            marks(plus(name("c"), name("b")), &list),
            [true, true, false]
        );
    }
}
