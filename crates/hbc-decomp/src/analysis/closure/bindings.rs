// The wrong-variable check: every printed variable reference, resolved to the
// declaration JavaScript scoping picks, against the variable it came from.
//
// The undeclared-name ratchet sees a name nothing declares. It cannot see one
// that is declared and means another variable: `onPress={function onPress() {
// onPress(); }}` calls itself, where the bytecode calls the captured `onPress`.
// Here each reference carries an identity (`Var.slot`, `Var.local`), each
// declaration does too, and the two must be one variable.
//
// It walks the bodies codegen printed, scope by scope as codegen nests them:
// parameters, `let`/`const`, loop heads, catch parameters, classes, a function
// expression's own name, and the module's top level. What codegen decides only
// as it prints is read from what it printed: whether a function carries a name
// (the head of its text), what the module's top level binds (its lines at
// column zero), and the names ESM output rewrites as text (`TextEdits`).
//
// identity.rs (I1-I3) asks a narrower question of the slots alone, per
// function and by name, and leaves function expressions' own names out
// (`function_expression_names`); this one resolves each reference.
//
// What it cannot see: a reference or a declaration with no identity (counted,
// `Coverage`), and a statement that runs twice or in the wrong order. It also
// trusts the stamps: a pass that puts the wrong identity on a reference makes
// this check wrong with it.

use super::ClosureContext;
use crate::ir::merges::{Creators, Fixed, Merges, Pair, Record, Writes};
use crate::ir::{
    AssignTarget, Binding, Constant, Expression, Identity, LocalRef, PropertyKey, SlotRef,
    Statement, Value, Var, Visitor,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

mod flow;
pub mod shadow;

use crate::analysis::structure::labels::labelled_block;
use flow::Ev;

pub const TARGET: &str = "bindcheck";

// `RUST_LOG=bindcheck=debug`. `HD_BINDCHECK_DUMP=<path>` also writes the rows
// (`module<TAB>name<TAB>kind<TAB>count`) there, beside it which variable each
// reference stands for, the ones nothing printed declares too (`<path>.vars`),
// and at trace level what each row is made of (`<path>.detail`).
pub fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| log::log_enabled!(target: TARGET, log::Level::Debug) || shadow::enabled())
}

pub type Bodies = BTreeMap<u32, (Vec<String>, Vec<Statement>)>;

// What the walk reads of the program, built once for the run.
pub struct Program<'a> {
    pub ctx: &'a ClosureContext,
    // Every nested body as it printed: parameters and statements, a shared
    // body's copy under its own id.
    pub bodies: &'a Bodies,
    // The text each printed as.
    pub texts: &'a BTreeMap<u32, String>,
    // Function expressions printed without the name their text carries
    // (rendering/self_names.rs).
    pub unnamed: &'a BTreeSet<u32>,
    // Copy of a shared body -> the function it copies.
    pub origin: &'a BTreeMap<u32, u32>,
    pub stores: Stores,
    // Module factory -> its own slots, by each name a body gives them.
    pub module_slots: HashMap<u32, Vec<(String, SlotRef)>>,
    // Whether `texts` are what prints; before that, a method is read from `bodies`.
    pub rendered: bool,
}

// What the program stores into each variable.
#[derive(Default)]
pub struct Stores {
    // The functions stored, by id, and `None` for any other value: a name
    // bound to a function expression is the variable holding that function
    // only when the variable holds nothing else.
    values: HashMap<Identity, HashSet<Option<u32>>>,
    merges: Merges,
    functions: HashMap<Identity, u32>,
    creators: HashMap<u32, Creators>,
}

impl Stores {
    // Over every body, by function. The dropped stores recorded so far
    // (`merges::take`) become the classes of merged variables.
    pub fn of<'b>(
        bodies: impl Iterator<Item = (u32, &'b [Statement])>,
        origin: &BTreeMap<u32, u32>,
    ) -> Self {
        Self::from_record(bodies, origin, crate::ir::merges::take())
    }

    fn from_record<'b>(
        bodies: impl Iterator<Item = (u32, &'b [Statement])>,
        origin: &BTreeMap<u32, u32>,
        record: Record,
    ) -> Self {
        struct V<'o> {
            func: u32,
            origin: &'o BTreeMap<u32, u32>,
            printed: HashSet<u32>,
            values: HashMap<Identity, HashSet<Option<u32>>>,
            writes: Writes,
        }
        impl V<'_> {
            fn original(&self, f: u32) -> u32 {
                self.origin.get(&f).copied().unwrap_or(f)
            }
            fn put(&mut self, v: &Var, value: Option<&Expression>) {
                let Some(id) = v.identity() else { return };
                let from = match value {
                    Some(Expression::Value(Value::Binding(Binding::Variable(v)))) => v.identity(),
                    Some(Expression::Value(Value::Parameter(i))) => {
                        Some(Identity::Local(LocalRef::param(self.func, *i)))
                    }
                    _ => None,
                };
                match from {
                    Some(from) if from != id => self.writes.copies.push((id, from)),
                    Some(_) => return,
                    None => *self.writes.count.entry(id).or_default() += 1,
                }
                self.writes.by.entry(id).or_default().insert(self.func);
                let fixed = match from {
                    Some(from) => Some(Fixed::Of(from)),
                    None => value.and_then(|v| fixed_value(v, self.func)),
                };
                self.writes.fixed.entry(id).or_default().insert(fixed);
                let what = match value {
                    Some(Expression::Value(Value::Constant(Constant::Undefined))) => return,
                    Some(Expression::Function { id, .. }) => Some(self.original(id.0)),
                    _ => None,
                };
                self.values.entry(id).or_default().insert(what);
            }
        }
        impl<'a> Visitor<'a> for V<'_> {
            fn visit_statement(&mut self, s: &'a Statement) {
                match s {
                    // `let x;` gives it no value.
                    Statement::Let {
                        value: Expression::Value(Value::Constant(Constant::Undefined)),
                        ..
                    } => {}
                    Statement::Let { name, value, .. } => self.put(name, Some(value)),
                    Statement::Assign {
                        target: AssignTarget::Binding(Binding::Variable(v)),
                        value,
                    } => {
                        self.put(v, Some(value));
                        return self.visit_expression(value);
                    }
                    Statement::Class { name, methods, .. } => {
                        self.put(name, None);
                        // A method prints from the body the class keeps when
                        // it has none among the printed ones.
                        for m in methods {
                            let id = match &m.value {
                                Expression::Function { id, .. } => id.0,
                                _ => self.func,
                            };
                            if self.printed.contains(&id) {
                                continue;
                            }
                            let method = self.original(id);
                            let outer = std::mem::replace(&mut self.func, method);
                            for s in m.body.iter().flatten() {
                                self.visit_statement(s);
                            }
                            self.func = outer;
                        }
                    }
                    _ => {}
                }
                self.walk_statement(s);
            }
            fn visit_expression(&mut self, e: &'a Expression) {
                if let Expression::Assignment { target, value } = e {
                    if let AssignTarget::Binding(Binding::Variable(v)) = target.as_ref() {
                        self.put(v, Some(value));
                        return self.visit_expression(value);
                    }
                }
                self.walk_expression(e);
            }
            fn visit_assign_target(&mut self, t: &'a AssignTarget) {
                if let AssignTarget::Binding(Binding::Variable(v)) = t {
                    self.put(v, None);
                }
                self.walk_assign_target(t);
            }
        }
        let bodies: Vec<(u32, &[Statement])> = bodies.collect();
        let mut v = V {
            func: 0,
            origin,
            printed: bodies.iter().map(|(f, _)| *f).collect(),
            values: HashMap::new(),
            writes: Writes::default(),
        };
        for (f, body) in bodies {
            v.func = v.original(f);
            for s in body {
                v.visit_statement(s);
            }
        }
        // A parameter has the value its caller passes.
        let count = &mut v.writes.count;
        for id in record.dropped.iter().flat_map(|(a, b)| [a, b]) {
            if matches!(id, Identity::Local(l) if l.is_param()) {
                count.entry(*id).or_insert(0);
            }
        }
        for (id, n) in count.iter_mut() {
            if matches!(id, Identity::Local(l) if l.is_param()) {
                *n += 1;
            }
        }
        Stores {
            functions: record.functions.clone(),
            creators: record.creators.clone(),
            merges: Merges::new(record, v.writes),
            values: v.values,
        }
    }

    // Whether one is a name a pass gave a function and the other holds that
    // function and nothing else.
    fn one_function(&self, a: Identity, b: Identity, ctx: &ClosureContext) -> bool {
        let of = |x: Identity, y: Identity| {
            self.functions
                .get(&x)
                .is_some_and(|f| self.functions.get(&y) == Some(f) || self.holds_only(y, *f, ctx))
        };
        of(a, b) || of(b, a)
    }

    fn holds_only(&self, id: Identity, f: u32, ctx: &ClosureContext) -> bool {
        match self.values.get(&id) {
            Some(values) => values.iter().all(|v| *v == Some(f)),
            // The store was folded into the expression that uses the function.
            None => match id {
                Identity::Slot(s) => ctx
                    .function_closures
                    .get(&s.owner)
                    .and_then(|i| i.slots.get(&s.slot))
                    .is_some_and(
                        |v| matches!(v, super::ClosureSlotValue::Function { id, .. } if *id == f),
                    ),
                Identity::Local(_) => false,
            },
        }
    }
}

// `this` of `func`, or `require(1284)`: Metro runs a module once, so each call
// of one loader for one module gives the same object.
fn fixed_value(e: &Expression, func: u32) -> Option<Fixed> {
    match e {
        Expression::Value(Value::This) => Some(Fixed::This(func)),
        Expression::Call { callee, arguments } => match (callee.as_ref(), arguments.as_slice()) {
            (
                Expression::Value(Value::Binding(Binding::Variable(v))),
                [Expression::Value(Value::Constant(Constant::Integer(n)))],
            ) if matches!(v.as_str(), "require" | "importDefault" | "importAll") => {
                Some(Fixed::Module(v.name.clone(), i64::from(*n)))
            }
            _ => None,
        },
        _ => None,
    }
}

// Names one module's ESM output changed as text, after its statements rendered
// (codegen/esm_gen.rs), and what it left out.
#[derive(Debug, Default, Clone)]
pub struct TextEdits {
    // (old, new) over the factory's own statements only.
    pub factory: Vec<(String, String)>,
    // (old, new) over everything the module prints, nested bodies included.
    pub all: Vec<(String, String)>,
    // Those of `all` that fold two locals of one export of one module.
    pub one_import: Vec<(String, String)>,
    // The new names of `all` that belong to a later import of the old name.
    pub second_import: HashSet<String>,
    // Indices of the factory's top-level statements that do not print.
    pub skipped: HashSet<usize>,
    // Globals that print in full in this module (`globalThis.fetch`), as it
    // declares or exports something of the name: no bare name to resolve.
    pub hidden_globals: std::sync::Arc<std::collections::BTreeSet<String>>,
    // The whole body became one `export * from`.
    pub nothing_printed: bool,
}

// A function printed at the top of the file: a module factory, whose body is
// the module's top level, or a function no module creates.
pub struct Root<'a> {
    pub func: u32,
    pub params: &'a [String],
    pub stmts: &'a [Statement],
    // The text it printed as.
    pub text: &'a str,
    // `Some` for a module factory: the names its top level binds as printed,
    // and the module's own slots by the names the IR gives them.
    pub module: Option<Module>,
    // Pairs of variables whose store was dropped as this function rendered.
    pub merged: Vec<Pair>,
}

pub struct Module {
    pub binds: HashSet<String>,
    pub slots: Vec<(String, SlotRef)>,
    pub edits: TextEdits,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DeclKind {
    // The name a function expression gives itself, inside itself.
    SelfName,
    Param,
    Local,
    Loop,
    Catch,
    Class,
    Module,
}

impl DeclKind {
    fn label(self) -> &'static str {
        match self {
            DeclKind::SelfName => "self",
            DeclKind::Param => "param",
            DeclKind::Local => "local",
            DeclKind::Loop => "loop",
            DeclKind::Catch => "catch",
            DeclKind::Class => "class",
            DeclKind::Module => "module",
        }
    }
}

// What a printed name stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Ident {
    pub slot: Option<SlotRef>,
    pub local: Option<LocalRef>,
    // A property of the global object printed bare (`globalThis.Error`).
    pub global: bool,
}

impl Ident {
    fn of(v: &Var) -> Self {
        Ident {
            slot: v.slot,
            local: v.local,
            global: false,
        }
    }
    fn local(l: LocalRef) -> Self {
        Ident {
            local: Some(l),
            ..Ident::default()
        }
    }
    fn is_none(&self) -> bool {
        self.slot.is_none() && self.local.is_none() && !self.global
    }
    fn identity(&self) -> Option<Identity> {
        self.slot
            .map(Identity::Slot)
            .or(self.local.map(Identity::Local))
    }
    // One variable: one slot, or one local where either side was not stamped.
    fn same(&self, o: &Ident) -> bool {
        match (self.slot, o.slot) {
            (Some(a), Some(b)) => a == b,
            _ => self.local.is_some() && self.local == o.local,
        }
    }
    fn label(&self, own: impl Fn(u32) -> bool) -> &'static str {
        match (self.slot, self.local) {
            _ if self.global => "global",
            (Some(s), _) if own(s.owner) => "slot",
            (Some(_), _) => "capture",
            (_, Some(l)) if l.is_param() => "param",
            _ => "local",
        }
    }
}

// One body rendered under several creators keeps the stamps of one of them. At
// each site it runs on the scope that site creates it on, so a slot of the
// first creator's scope, or of a scope above it, is the same slot of the scope
// as far above this one.
struct CreationSites {
    // Each creation scope and the scopes above it.
    all: Vec<Vec<u32>>,
    // Those of the function printing it here.
    here: Vec<Vec<u32>>,
}

impl CreationSites {
    fn of(p: &Program, id: u32, creator: u32) -> Option<Self> {
        let ctx = p.ctx;
        let creators = ctx.shared_creations.get(&id);
        let creators = creators.or_else(|| p.stores.creators.get(&id))?;
        // A function on the way that is shared itself runs on each scope it is
        // created on: one chain for each.
        let above = |scope: u32| -> BTreeSet<u32> {
            let shared = ctx.shared_creations.get(&scope);
            let scopes = shared.into_iter().flat_map(|c| c.values().flatten());
            let mut up: BTreeSet<u32> = scopes.filter_map(|r| ctx.known_scope_id(*r)).collect();
            up.extend(ctx.parent_function.get(&scope));
            up
        };
        const MOST: usize = 64;
        let chains = |scopes: &BTreeSet<(u32, Option<u32>)>| -> Vec<Vec<u32>> {
            let ids = scopes.iter().filter_map(|r| ctx.known_scope_id(*r));
            let mut open: Vec<Vec<u32>> = ids.map(|id| vec![id]).collect();
            let mut done = Vec::new();
            while let Some(c) = open.pop() {
                let mut up = above(c[c.len() - 1]);
                up.retain(|p| !c.contains(p));
                if open.len() + done.len() + up.len() > MOST {
                    up = up.into_iter().take(1).collect();
                }
                if up.is_empty() {
                    done.push(c);
                    continue;
                }
                for p in up {
                    let mut c = c.clone();
                    c.push(p);
                    open.push(c);
                }
            }
            done
        };
        let all: Vec<Vec<u32>> = creators.values().flat_map(chains).collect();
        // Printed above its creators (a factory all of them call), it runs on
        // the scopes of those below.
        let through = |c: &&Vec<u32>| c.iter().any(|s| ctx.scope_function(*s) == creator);
        let here = match creators.get(&creator) {
            Some(scopes) => chains(scopes),
            None => all.iter().filter(through).cloned().collect(),
        };
        Some(CreationSites { all, here })
    }

    fn reaches(&self, slot: SlotRef) -> bool {
        self.here.iter().flatten().any(|o| *o == slot.owner)
    }

    // `known`: the variables the name's declaration stands for here. A creator
    // with several creation scopes prints one body for all of them, and which
    // one a site is cannot be told, so any of theirs is taken.
    fn slot_here(&self, slot: SlotRef, known: &[Ident]) -> SlotRef {
        let mut fits = Vec::new();
        for up in self
            .all
            .iter()
            .filter_map(|c| c.iter().position(|o| *o == slot.owner))
        {
            for owner in self.here.iter().filter_map(|c| c.get(up)) {
                let s = SlotRef {
                    owner: *owner,
                    ..slot
                };
                if !fits.contains(&s) {
                    fits.push(s);
                }
            }
        }
        let bound = |s: &SlotRef| known.iter().any(|i| i.slot == Some(*s));
        let own = |s: &SlotRef| *s == slot;
        let picked = fits.iter().find(|s| bound(s));
        *picked
            .or(fits.iter().find(|s| own(s)))
            .or(fits.first())
            .unwrap_or(&slot)
    }
}

struct Decl {
    kind: DeclKind,
    id: Ident,
    // Other variables printing this declaration as one with `id` is right for
    // (`import_merges`).
    also: Vec<Ident>,
    // The function whose body declares it; for a function expression's own
    // name, that function.
    function: u32,
    // Every variable referenced under it, `id` first.
    ids: Vec<Ident>,
}

// Reads and writes of one variable.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Uses {
    reads: u64,
    writes: u64,
}

// The references a function leaves to the scopes around it: the name, what it
// stands for, a function reading it and how often.
type Free = Vec<(String, Ident, u32, Uses)>;

// How much of a bundle the check covers.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Coverage {
    // References that resolve to a printed declaration.
    pub resolved: u64,
    // Of those, the ones compared by identity.
    pub checked: u64,
    // References with no identity, and references with one that resolve to a
    // declaration with none.
    pub bare_refs: u64,
    pub bare_decls: u64,
    // References nothing printed declares: the undeclared ratchet's, or globals.
    pub unresolved: u64,
    // Functions printed from recovered source or left as a hole.
    pub unread: u64,
}

impl Coverage {
    fn add(&mut self, o: &Coverage) {
        self.resolved += o.resolved;
        self.checked += o.checked;
        self.bare_refs += o.bare_refs;
        self.bare_decls += o.bare_decls;
        self.unresolved += o.unresolved;
        self.unread += o.unread;
    }
}

// One wrong resolution, for the detail dump.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Detail {
    pub name: String,
    pub kind: String,
    pub decl_function: u32,
    pub decl: String,
    pub reference_function: u32,
    pub reference: String,
    pub count: u64,
}

#[derive(Debug, Default)]
pub struct Findings {
    // (name, kind) -> references.
    pub rows: BTreeMap<(String, String), u64>,
    pub coverage: Coverage,
    pub detail: Vec<Detail>,
    // (name, the row's kind or `free`, the variable, `variable_key`) -> references.
    // `free`: nothing printed declares the name, a global or an undeclared one.
    pub vars: BTreeMap<(String, String, String), u64>,
    // For `name_hiding_locals` (pipeline/context/hidden_names.rs).
    pub hidden: Vec<Hidden>,
    // What the shadow allocator would name differently (shadow.rs).
    pub shadow: Option<shadow::Outcome>,
}

// A name a `let` of `body` declares, under which a variable of another function is
// read or written there or below: the variables that share it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Hidden {
    pub body: u32,
    pub name: String,
    pub ids: Vec<Identity>,
    // The same by variable, where each can have a name of its own
    // (`flow::stand_alone`).
    pub apart: Vec<Vec<Identity>>,
}

// Those of `func`, which nothing else printed creates, and of all it creates.
pub fn hidden_below(program: &Program, func: u32) -> Vec<Hidden> {
    let Some((params, stmts)) = program.bodies.get(&func) else {
        return Vec::new();
    };
    let root = Root {
        func,
        params,
        stmts,
        text: program.texts.get(&func).map_or("", |t| t.as_str()),
        module: None,
        merged: Vec::new(),
    };
    check_root(program, &root).hidden
}

pub fn check_root(program: &Program, root: &Root) -> Findings {
    let mut w = Walk {
        p: program,
        merged: &root.merged,
        edits: root.module.as_ref().map(|m| &m.edits),
        in_factory: root.module.is_some(),
        func: root.func,
        body: root.func,
        scopes: Vec::new(),
        decls: Vec::new(),
        free: HashMap::new(),
        tape: Vec::new(),
        memo: HashMap::new(),
        active: HashSet::new(),
        names: HashMap::new(),
        out: Findings::default(),
        seen: shadow::enabled().then(|| shadow::Seen::new(root.module.is_some())),
        astray: HashSet::new(),
    };
    if let Some(s) = &mut w.seen {
        s.enter(root.func, None);
    }
    if w.edits.is_some_and(|e| e.nothing_printed) {
        return w.out;
    }
    match &root.module {
        Some(m) => {
            w.module_scope(root, m);
            for (i, s) in root.stmts.iter().enumerate() {
                if !m.edits.skipped.contains(&i) {
                    w.visit_statement(s);
                }
            }
            w.judge_tape();
        }
        None => {
            // `function name(...) { }` at the top of the file: the name is the
            // function, inside it as well.
            if let Some(name) = function_name_in(root.text) {
                w.own_name(name.to_string(), root.func);
            }
            w.nested(root.func, root.params, root.stmts)
                .iter()
                .for_each(|(n, id, reader, u)| w.reference(n.clone(), *id, *reader, *u, true));
        }
    }
    let left = std::mem::take(&mut w.free);
    w.out.coverage.unresolved += left.values().map(|(_, u)| u.reads + u.writes).sum::<u64>();
    w.shadow(left.keys().map(|(_, id)| id));
    for ((name, id), (_, u)) in left {
        let key = (name, "free".to_string(), variable_key(&id, program.ctx));
        *w.out.vars.entry(key).or_default() += u.reads + u.writes;
    }
    w.out.detail.sort();
    w.out
}

struct Walk<'a, 'p> {
    p: &'p Program<'a>,
    merged: &'p [Pair],
    edits: Option<&'p TextEdits>,
    // Directly in the module factory, not in a function it creates.
    in_factory: bool,
    // The function whose body is being walked, a copy's under the original id.
    func: u32,
    // The same under its own id.
    body: u32,
    // Innermost last. A nested function starts with none of its creator's: what
    // it leaves free is resolved where it is created, once per creation.
    scopes: Vec<HashMap<String, usize>>,
    decls: Vec<Decl>,
    // (name, what it stands for) -> (a function reading it, references).
    free: HashMap<(String, Ident), (u32, Uses)>,
    // What the function being walked does to its own declarations, in order.
    tape: Vec<Ev>,
    memo: HashMap<u32, std::rc::Rc<Free>>,
    active: HashSet<u32>,
    // The declarations of this function with more than one variable, by name.
    names: HashMap<usize, String>,
    out: Findings,
    // For the shadow allocator, when it is on: what each function uses, and
    // the variables wrongly read or written under a declaration.
    seen: Option<shadow::Seen>,
    astray: HashSet<(usize, Ident)>,
}

impl<'a, 'p> Walk<'a, 'p> {
    fn shadow<'i>(&mut self, free: impl Iterator<Item = &'i Ident>) {
        let Some(mut seen) = self.seen.take() else {
            return;
        };
        free.for_each(|id| seen.free(id));
        for (at, d) in self.decls.iter().enumerate() {
            let right = d.ids.iter().filter(|i| !self.astray.contains(&(at, **i)));
            seen.one(right.filter_map(Ident::identity));
            let own = [d.id];
            let right = d.ids.iter().filter(|i| !self.astray.contains(&(at, **i)));
            seen.declared(own.iter().chain(right).filter_map(Ident::identity));
        }
        self.out.shadow = Some(seen.compare(self.p.ctx));
    }

    fn origin(&self, f: u32) -> u32 {
        self.p.origin.get(&f).copied().unwrap_or(f)
    }

    // A property of the global object read under its own name.
    fn bare_global(&mut self, name: &str) {
        if self.edits.is_some_and(|e| e.hidden_globals.contains(name)) {
            return;
        }
        let id = Ident {
            global: true,
            ..Ident::default()
        };
        let name = self.printed(name);
        self.reference(name, id, self.func, READ, false);
    }

    // A name as the output spells it.
    fn printed(&self, raw: &str) -> String {
        let mut name = crate::util::sanitize_identifier(raw);
        if let Some(e) = self.edits {
            if self.in_factory {
                if let Some((_, to)) = e.factory.iter().find(|(from, _)| *from == name) {
                    name.clone_from(to);
                }
            }
            for (from, to) in &e.all {
                if *from == name {
                    name.clone_from(to);
                }
            }
        }
        name
    }

    fn declare(&mut self, name: String, kind: DeclKind, id: Ident) {
        let at = self.decls.len();
        self.decls.push(Decl {
            kind,
            id,
            also: Vec::new(),
            function: self.func,
            ids: if id.is_none() { Vec::new() } else { vec![id] },
        });
        if let Some(scope) = self.scopes.last_mut() {
            // Two declarations of one name in one scope do not parse; codegen
            // drops the later (`undeclare_catch_param`, the hoists).
            scope.entry(name).or_insert(at);
        }
    }

    fn own_name(&mut self, name: String, function: u32) {
        self.scopes.push(HashMap::new());
        self.declare(name, DeclKind::SelfName, Ident::default());
        if let Some(d) = self.decls.last_mut() {
            d.function = function;
        }
    }

    // The declarations a statement list makes in its own block.
    fn block_scope(&mut self, stmts: &'a [Statement], not: Option<&str>) {
        self.scopes.push(HashMap::new());
        for s in stmts {
            match s {
                Statement::Let { name, value, .. } if let_prints(name, value) => {
                    if not != Some(name.as_str()) {
                        let n = self.printed(name);
                        self.declare(n, DeclKind::Local, Ident::of(name));
                    }
                }
                Statement::Class { name, .. } => {
                    let n = self.printed(name);
                    self.declare(n, DeclKind::Class, Ident::of(name));
                }
                _ => {}
            }
        }
    }

    fn block(&mut self, stmts: &'a [Statement]) {
        self.block_scope(stmts, None);
        for s in stmts {
            self.visit_statement(s);
        }
        self.scopes.pop();
    }

    // A function's own body: judges what resolves inside it and returns what
    // does not.
    fn nested(&mut self, func: u32, params: &[String], stmts: &'a [Statement]) -> Free {
        let origin = self.origin(func);
        let outer = std::mem::replace(&mut self.func, origin);
        let outer_body = std::mem::replace(&mut self.body, func);
        if let Some(s) = &mut self.seen {
            s.enter(origin, Some(outer));
        }
        let scopes = std::mem::take(&mut self.scopes);
        let free = std::mem::take(&mut self.free);
        let tape = std::mem::take(&mut self.tape);
        let in_factory = std::mem::replace(&mut self.in_factory, false);
        self.scopes.push(HashMap::new());
        for (i, p) in params.iter().enumerate() {
            let name = p.trim_start_matches("...");
            let name = name.split([' ', '=']).next().unwrap_or(name);
            let name = self.printed(name);
            let id = Ident::local(LocalRef::param(origin, i as u32));
            self.declare(name, DeclKind::Param, id);
        }
        self.block(stmts);
        self.judge_tape();
        self.func = outer;
        self.body = outer_body;
        self.scopes = scopes;
        self.tape = tape;
        self.in_factory = in_factory;
        let mut free: Free = std::mem::replace(&mut self.free, free)
            .into_iter()
            .map(|((name, id), (reader, u))| (name, id, reader, u))
            .collect();
        free.sort();
        free
    }

    // The module's top level, as the text binds it. Each name stands for the
    // first variable the factory declares under it, or writes, or the module
    // slot of the name when only nested functions touch it.
    fn module_scope(&mut self, root: &Root<'a>, m: &Module) {
        self.scopes.push(HashMap::new());
        // (printed name, spelling in the IR, variable), in that order.
        let mut found: Vec<(String, String, Ident)> = Vec::new();
        for s in root.stmts {
            if let Statement::Let { name, .. } | Statement::Class { name, .. } = s {
                found.push((self.printed(name), name.name.clone(), Ident::of(name)));
            }
        }
        struct Writes<'a>(Vec<&'a Var>);
        impl<'a> Visitor<'a> for Writes<'a> {
            fn visit_assign_target(&mut self, t: &'a AssignTarget) {
                if let AssignTarget::Binding(Binding::Variable(v)) = t {
                    self.0.push(v);
                }
                self.walk_assign_target(t);
            }
        }
        let mut writes = Writes(Vec::new());
        for s in root.stmts {
            writes.visit_statement(s);
        }
        for v in writes.0 {
            found.push((self.printed(v), v.name.clone(), Ident::of(v)));
        }
        self.in_factory = false;
        for (name, slot) in &m.slots {
            let id = Ident {
                slot: Some(*slot),
                ..Ident::default()
            };
            found.push((self.printed(name), name.clone(), id));
        }
        self.in_factory = true;
        found.retain(|(_, _, id)| !id.is_none());
        let mut first: HashMap<&str, Ident> = HashMap::new();
        for (name, _, id) in &found {
            if m.edits.second_import.contains(name) {
                first.insert(name, *id);
            } else {
                first.entry(name).or_insert(*id);
            }
        }
        let mut binds: Vec<&String> = m.binds.iter().collect();
        binds.sort();
        for name in binds {
            let id = first.get(name.as_str()).copied().unwrap_or_default();
            self.declare(name.clone(), DeclKind::Module, id);
            let also = import_merges(name, &m.edits, &found);
            if let Some(d) = self.decls.last_mut() {
                d.also = also;
            }
        }
    }

    // References to `name`, standing for `id`, in `reader`: this function
    // itself, or one created here (`closure`).
    fn reference(&mut self, name: String, id: Ident, reader: u32, u: Uses, closure: bool) {
        let n = u.reads + u.writes;
        if let Some(s) = &mut self.seen {
            s.used(self.func, &id, &name, n);
        }
        let found = self.scopes.iter().rev().find_map(|s| s.get(&name)).copied();
        let Some(at) = found else {
            let e = self
                .free
                .entry((name, id))
                .or_insert((reader, Uses::default()));
            e.0 = e.0.min(reader);
            e.1.reads += u.reads;
            e.1.writes += u.writes;
            return;
        };
        self.out.coverage.resolved += n;
        if id.is_none() {
            self.out.coverage.bare_refs += n;
            return;
        }
        let d = &mut self.decls[at];
        if d.kind == DeclKind::SelfName {
            self.out.coverage.checked += n;
            let function = d.function;
            let holds = id.identity().is_some_and(|i| {
                self.p
                    .stores
                    .holds_only(i, self.origin(function), self.p.ctx)
            });
            if !holds {
                self.wrong(name, at, id, id, reader, n);
            }
            return;
        }
        if d.id.is_none() {
            // A loop variable, a catch parameter, or a declaration a pass made
            // from a name: it stands for the first variable read under it, and
            // a second one under the same declaration is judged against that.
            self.out.coverage.bare_decls += n;
            d.id = id;
        } else {
            self.out.coverage.checked += n;
        }
        let which = match d.ids.iter().position(|i| *i == id) {
            Some(i) => i,
            None => {
                d.ids.push(id);
                d.ids.len() - 1
            }
        } as u32;
        self.tape.push(if closure {
            Ev::Closure(at, which, reader, u)
        } else if u.writes > 0 {
            Ev::Write(at, which)
        } else {
            Ev::Read(at, which)
        });
        if self.decls[at].ids.len() > 1 {
            self.names.entry(at).or_insert(name);
        }
    }

    // Whether two variables printed as one hold one value, by a rule of
    // ir/merges.rs or `import_merges`, or are one.
    fn one(&self, d: &Decl, a: &Ident, b: &Ident) -> bool {
        a.same(b)
            || (d.also.iter().any(|x| x.same(a)) && d.also.iter().any(|x| x.same(b)))
            || match (a.identity(), b.identity()) {
                (Some(a), Some(b)) => {
                    let m = &self.p.stores.merges;
                    m.one_value(a, b, self.merged)
                        || m.safe(a, b)
                        || m.same_fixed(a, b)
                        || self.p.stores.one_function(a, b, self.p.ctx)
                }
                _ => false,
            }
    }

    // The declarations of the function just walked that several variables print
    // under: what each read then sees.
    fn judge_tape(&mut self) {
        let mut names: Vec<(usize, String)> = std::mem::take(&mut self.names).into_iter().collect();
        names.sort();
        let tape = std::mem::take(&mut self.tape);
        for (at, name) in names {
            let d = &self.decls[at];
            // The variables, less those that are one.
            let mut class: Vec<usize> = Vec::new();
            for (i, id) in d.ids.iter().enumerate() {
                let same = (0..i).find(|&j| self.one(d, &d.ids[j], id));
                class.push(same.map_or(i, |j| class[j]));
            }
            if class.iter().all(|&c| c == class[0]) {
                continue;
            }
            let ids = d.ids.clone();
            let given = matches!(d.kind, DeclKind::Param | DeclKind::Loop | DeclKind::Catch);
            let merges = &self.p.stores.merges;
            let copied = |t: usize, v: usize| {
                let of = |c: usize| {
                    ids.iter()
                        .zip(&class)
                        .filter(move |(_, k)| **k == c)
                        .filter_map(|(i, _)| i.identity())
                };
                of(t).any(|t| of(v).any(|v| merges.copied(t, v, self.merged)))
            };
            let start = match d.kind {
                _ if given => flow::Start::Given,
                DeclKind::Module => flow::Start::Text,
                _ => flow::Start::Empty,
            };
            let bad = flow::judge(&tape, at, &class, start, &copied);
            if !bad.is_empty() && self.decls[at].kind == DeclKind::Local {
                let mut apart: BTreeMap<usize, Vec<Identity>> = BTreeMap::new();
                if flow::stand_alone(&tape, at, &class) {
                    for (i, id) in ids.iter().enumerate() {
                        apart.entry(class[i]).or_default().extend(id.identity());
                    }
                }
                self.out.hidden.push(Hidden {
                    body: self.body,
                    name: name.clone(),
                    ids: ids.iter().filter_map(Ident::identity).collect(),
                    apart: apart.into_values().collect(),
                });
            }
            for (ev, writer) in bad {
                let (which, reader, n) = match tape[ev] {
                    Ev::Read(_, w) | Ev::Write(_, w) => (w as usize, self.func, 1),
                    Ev::Closure(_, w, reader, u) => (w as usize, reader, u.reads + u.writes),
                    _ => continue,
                };
                self.wrong(name.clone(), at, ids[which], ids[writer], reader, n);
            }
        }
        self.tape = tape;
    }

    // `n` references to `id` in `reader` reach `writer`'s value instead.
    fn wrong(&mut self, name: String, at: usize, id: Ident, writer: Ident, reader: u32, n: u64) {
        if let Some(s) = &mut self.seen {
            s.wrong(self.func, &id);
            self.astray.insert((at, id));
        }
        let d = &self.decls[at];
        let ctx = self.p.ctx;
        // A function expression's own name is declared by that function.
        let declares = match d.kind {
            DeclKind::SelfName => self.origin(d.function),
            _ => self.func,
        };
        let owner = |o: u32| ctx.scope_function(o) == declares;
        let other = if id.same(&d.id) { writer } else { id };
        let kind = format!("{}<-{}", d.kind.label(), other.label(owner));
        let decl = match d.kind {
            DeclKind::SelfName => format!("function {}", d.function),
            _ => show(&writer),
        };
        self.out.detail.push(Detail {
            name: name.clone(),
            kind: kind.clone(),
            decl_function: d.function,
            decl,
            reference_function: reader,
            reference: show(&id),
            count: n,
        });
        let key = (name.clone(), kind.clone(), variable_key(&id, ctx));
        *self.out.vars.entry(key).or_default() += n;
        *self.out.rows.entry((name, kind)).or_default() += n;
    }

    // A function printed here: its own name's scope unless `bare`, then what it
    // leaves free, resolved from here.
    fn function(&mut self, id: u32, bare: bool) {
        let Some(text) = self.p.texts.get(&id) else {
            self.out.coverage.unread += 1;
            return;
        };
        if text.starts_with("/* worklet") {
            self.out.coverage.unread += 1;
            return;
        }
        let free = match self.memo.get(&id) {
            Some(f) => std::rc::Rc::clone(f),
            None => {
                let bodies = self.p.bodies;
                let Some((params, stmts)) = bodies.get(&id) else {
                    self.out.coverage.unread += 1;
                    return;
                };
                if !self.active.insert(id) {
                    return;
                }
                let names = std::mem::take(&mut self.names);
                let free = self.nested(id, params, stmts);
                self.names = names;
                self.active.remove(&id);
                let free = std::rc::Rc::new(free);
                self.memo.insert(id, std::rc::Rc::clone(&free));
                free
            }
        };
        let name = (!bare && !self.p.unnamed.contains(&id))
            .then(|| function_name_in(text))
            .flatten();
        if let Some(name) = name {
            let in_factory = std::mem::replace(&mut self.in_factory, false);
            let name = self.printed(name);
            self.in_factory = in_factory;
            self.own_name(name, id);
        }
        let origin = self.origin(id);
        let copy = origin != id;
        let sites = CreationSites::of(self.p, origin, self.func);
        for (n, i, reader, u) in free.iter() {
            let mut i = *i;
            if let (Some(s), Some(slot)) = (&sites, i.slot) {
                let known = self.scopes.iter().rev().find_map(|s| s.get(n));
                let known = known.map(|at| &self.decls[*at]);
                // This function's own declaration can have the same stamps.
                let agree = known.is_some_and(|d| {
                    d.function == self.func && d.ids.iter().any(|k| k.slot == Some(slot))
                });
                let known = known.map_or(&[][..], |d| &d.ids);
                // A copy has the stamps of its own creation; a function in it
                // that needed no copy still has the first creator's.
                if !agree && !(copy && s.reaches(slot)) {
                    i.slot = Some(s.slot_here(slot, known));
                }
            }
            self.reference(n.clone(), i, *reader, *u, true);
        }
        if name.is_some() {
            self.scopes.pop();
        }
    }

    fn var(&mut self, v: &Var, u: Uses) {
        let first = v.name.chars().next().unwrap_or('_');
        if first.is_ascii_digit() || first == '"' || first == '\'' {
            return;
        }
        let name = self.printed(&v.name);
        self.reference(name, Ident::of(v), self.func, u, false);
    }

    // `[closure_1_4]: v` whose key a pass kept as text: it reads a variable
    // and says nothing of which.
    fn key_text(&mut self, key: &str) {
        let Some(key) = key.strip_prefix('[') else {
            return;
        };
        let end = key.find(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '$')));
        let name = &key[..end.unwrap_or(key.len())];
        if crate::util::is_valid_identifier(name) {
            let name = self.printed(name);
            self.reference(name, Ident::default(), self.func, READ, false);
        }
    }

    fn list_with_head(&mut self, raw: &str, fallback: &str, kind: DeclKind, body: &'a [Statement]) {
        self.scopes.push(HashMap::new());
        let register = raw.starts_with('r') && raw[1..].chars().all(|c| c.is_ascii_digit());
        let name = self.printed(raw);
        self.declare(name, kind, Ident::default());
        if register {
            // `r12` prints as `item`, in the body too.
            let at = self.decls.len() - 1;
            if let Some(s) = self.scopes.last_mut() {
                s.insert(fallback.to_string(), at);
            }
        }
        let not = (kind == DeclKind::Catch).then_some(raw);
        self.block_scope(body, not);
        for s in body {
            self.visit_statement(s);
        }
        self.scopes.pop();
        self.scopes.pop();
    }

    // A `let` gives its variable the value, or none.
    fn let_event(&mut self, name: &Var, value: &Expression) {
        let printed = self.printed(name);
        let Some(&at) = self.scopes.iter().rev().find_map(|s| s.get(&printed)) else {
            return;
        };
        let id = Ident::of(name);
        if id.is_none() || crate::ir::is_undefined_expr(value) {
            self.tape.push(Ev::Unset(at));
            return;
        }
        // Counted as no reference: it is the declaration.
        let c = self.out.coverage;
        self.reference(
            printed,
            id,
            self.func,
            Uses {
                reads: 0,
                writes: 1,
            },
            false,
        );
        self.out.coverage = c;
    }
}

const READ: Uses = Uses {
    reads: 1,
    writes: 0,
};
const WRITE: Uses = Uses {
    reads: 0,
    writes: 1,
};

// Sound merge: several variables holding one import. ESM output gives every
// load of one module id one binding (`import_binding_renames`), and folds two
// locals of one export into one (`fold_named_aliases`). An import binding is
// immutable and a module loads once, so all of them hold one value for good.
// A name written again is kept off that path by codegen (`rebound`).
fn import_merges(name: &str, edits: &TextEdits, found: &[(String, String, Ident)]) -> Vec<Ident> {
    let merged: HashSet<&str> = edits
        .factory
        .iter()
        .chain(&edits.one_import)
        .filter(|(_, to)| to == name)
        .map(|(from, _)| from.as_str())
        .collect();
    if merged.is_empty() {
        return Vec::new();
    }
    found
        .iter()
        .filter(|(to, from, _)| to == name && merged.contains(from.as_str()))
        .map(|(_, _, id)| *id)
        .collect()
}

fn show(id: &Ident) -> String {
    let local = |l: LocalRef| match l.param_index() {
        Some(i) => format!("param {}#{i}", l.function),
        // `LocalRef::made` numbers differ from run to run.
        None if l.is_made() => format!("made {}", l.function),
        None => format!("reg {}:{}", l.function, l.reg),
    };
    let mut out = Vec::new();
    if let Some(s) = id.slot {
        out.push(format!("slot {}:{}", s.owner, s.slot));
    }
    if let Some(l) = id.local {
        out.push(local(l));
    }
    if id.global {
        out.push("global".to_string());
    }
    if out.is_empty() {
        out.push("none".to_string());
    }
    out.join(" ")
}

// A variable by where the bytecode keeps it, which no naming pass changes: a
// slot by the function that makes its scope, a local by its register. Not by the
// site that makes the scope: a function that makes one scope at several (a loop
// body, an inlined helper) prints one variable for all, and which of them a
// reference in a shared body is counted under moves between builds. The function
// is the bytecode's, not the wrapper an async body prints in (`scope_function`).
fn variable_key(id: &Ident, ctx: &ClosureContext) -> String {
    match id.identity() {
        Some(Identity::Slot(s)) => {
            let owner = function_key(ctx.scope_ref(s.owner).0, ctx);
            format!("slot {owner}:{}", s.slot)
        }
        Some(Identity::Local(l)) => {
            let function = function_key(l.function, ctx);
            match l.param_index() {
                Some(i) => format!("param {function}#{i}"),
                // `LocalRef::made` numbers differ from run to run.
                None if l.is_made() => format!("made {function}"),
                None => format!("reg {function}:{}", l.reg),
            }
        }
        None if id.global => "global".to_string(),
        None => "none".to_string(),
    }
}

// `F12`; for a factory or a helper, which the bytecode does not have, `around
// F12`, the first function it makes. Its own number is the order it was made in,
// so one more helper anywhere would list every later one's faults as new.
fn function_key(f: u32, ctx: &ClosureContext) -> String {
    use crate::transforms::creation_factory::FIRST_FACTORY_ID;
    if !(FIRST_FACTORY_ID..crate::pipeline::context::FIRST_VARIANT_ID).contains(&f) {
        return format!("F{f}");
    }
    let shared = ctx.shared_creations.iter();
    let made = shared
        .filter(|(_, by)| by.contains_key(&f))
        .map(|(g, _)| *g);
    let inside = ctx.parent_function.iter();
    let inside = inside.filter(|(_, p)| **p == f).map(|(g, _)| *g);
    match made.chain(inside).filter(|g| *g < FIRST_FACTORY_ID).min() {
        Some(g) => format!("around F{g}"),
        None => format!("F{f}"),
    }
}

// The name a printed function carries: `async function* name(`.
fn function_name_in(text: &str) -> Option<&str> {
    let rest = text.strip_prefix("async ").unwrap_or(text);
    let rest = rest.strip_prefix("function")?;
    let rest = rest.strip_prefix('*').unwrap_or(rest).trim_start();
    let name = &rest[..rest.find('(')?];
    crate::util::is_valid_identifier(name).then_some(name)
}

// Whether codegen prints this `let`: not `let x = x`, nor a global by its name.
fn let_prints(name: &Var, value: &Expression) -> bool {
    let printed = crate::util::sanitize_identifier(name);
    if let Expression::Value(Value::Binding(Binding::Variable(v))) = value {
        if crate::util::sanitize_identifier(v) == printed {
            return false;
        }
    }
    !crate::transforms::Codegen::is_global_alias_def(&printed, value)
}

// The N of `labelN`.
fn label_number(label: &str) -> u32 {
    label
        .strip_prefix("label")
        .and_then(|n| n.parse().ok())
        .unwrap_or(u32::MAX)
}

impl<'a> Visitor<'a> for Walk<'a, '_> {
    fn visit_statement(&mut self, s: &'a Statement) {
        match s {
            Statement::Let { name, value, .. } => {
                if !let_prints(name, value) {
                    return;
                }
                if let Expression::Function {
                    id, name: Some(f), ..
                } = value
                {
                    // `const f = function f() {}` prints as a declaration.
                    let declares = crate::util::sanitize_identifier(f)
                        == crate::util::sanitize_identifier(name)
                        && self
                            .p
                            .texts
                            .get(&id.0)
                            .and_then(|t| function_name_in(t))
                            .is_some_and(|t| t == crate::util::sanitize_identifier(name));
                    self.function(id.0, declares);
                } else {
                    self.visit_expression(value);
                }
                self.let_event(name, value);
            }
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(t)),
                value: Expression::Value(Value::Binding(Binding::Variable(v))),
            } if t == v => {}
            Statement::Assign { target, value } => {
                self.visit_expression(value);
                self.visit_assign_target(target);
            }
            Statement::If {
                condition,
                then_body,
                else_body,
            } => {
                self.visit_expression(condition);
                self.tape.push(Ev::If);
                self.block(then_body);
                self.tape.push(Ev::Else);
                self.block(else_body);
                self.tape.push(Ev::EndIf);
            }
            Statement::While { condition, body } => {
                self.tape.push(Ev::Loop);
                self.visit_expression(condition);
                self.block(body);
                self.tape.push(Ev::EndLoop { once: false });
            }
            Statement::DoWhile { .. } if labelled_block(s).is_some() => {
                let Some((label, body)) = labelled_block(s) else {
                    return;
                };
                self.tape.push(Ev::Block(label_number(label)));
                self.block(body);
                self.tape.push(Ev::EndBlock);
            }
            // The condition is outside the body's block.
            Statement::DoWhile { body, condition } => {
                self.tape.push(Ev::Loop);
                self.block(body);
                self.visit_expression(condition);
                self.tape.push(Ev::EndLoop { once: true });
            }
            Statement::For {
                init,
                condition,
                update,
                body,
            } => {
                self.block_scope(init.as_deref().map_or(&[], std::slice::from_ref), None);
                if let Some(i) = init {
                    self.visit_statement(i);
                }
                self.tape.push(Ev::Loop);
                if let Some(c) = condition {
                    self.visit_expression(c);
                }
                self.block(body);
                if let Some(u) = update {
                    self.visit_statement(u);
                }
                self.tape.push(Ev::EndLoop { once: false });
                self.scopes.pop();
            }
            Statement::ForOf {
                variable,
                iterable,
                body,
            } => {
                self.visit_expression(iterable);
                self.tape.push(Ev::Loop);
                self.list_with_head(variable, "item", DeclKind::Loop, body);
                self.tape.push(Ev::EndLoop { once: false });
            }
            Statement::ForIn {
                variable,
                object,
                body,
            } => {
                self.visit_expression(object);
                self.tape.push(Ev::Loop);
                self.list_with_head(variable, "key", DeclKind::Loop, body);
                self.tape.push(Ev::EndLoop { once: false });
            }
            Statement::Switch {
                discriminant,
                cases,
                default,
            } => {
                self.visit_expression(discriminant);
                // Each case prints in braces of its own, with a `break`.
                self.tape.push(Ev::Switch);
                for (value, body) in cases {
                    self.visit_expression(value);
                    self.block(body);
                    self.tape.push(Ev::EndCase);
                }
                if let Some(body) = default {
                    self.block(body);
                    self.tape.push(Ev::EndCase);
                }
                self.tape.push(Ev::EndSwitch {
                    default: default.is_some(),
                });
            }
            Statement::Block(body) => self.block(body),
            Statement::TryCatch {
                try_body,
                catch_param,
                catch_body,
                finally_body,
            } => {
                self.tape.push(Ev::Try);
                self.block(try_body);
                self.tape.push(Ev::Catch);
                let raw = catch_param.as_deref().unwrap_or("e");
                self.list_with_head(raw, "err", DeclKind::Catch, catch_body);
                self.tape.push(Ev::Finally);
                self.block(finally_body);
            }
            Statement::Return(e) => {
                if let Some(e) = e {
                    self.visit_expression(e);
                }
                self.tape.push(Ev::Leave);
            }
            Statement::Throw(e) => {
                self.visit_expression(e);
                self.tape.push(Ev::Leave);
            }
            Statement::Break(label) => self
                .tape
                .push(Ev::Break(label.as_deref().map(label_number))),
            Statement::Continue(label) => self.tape.push(Ev::Continue(label.is_some())),
            // Switch bodies spell a break so.
            Statement::Comment(c) if c == "break" => self.tape.push(Ev::Break(None)),
            Statement::Class {
                name,
                super_class,
                methods,
                ..
            } => {
                if let Some(e) = super_class {
                    self.visit_expression(e);
                }
                for m in methods {
                    let Expression::Function { id, .. } = &m.value else {
                        continue;
                    };
                    // The rendered body when there is one and it is whole,
                    // else the copy the class took.
                    let whole = match self.p.rendered {
                        false => self.p.bodies.contains_key(&id.0),
                        true => self
                            .p
                            .texts
                            .get(&id.0)
                            .is_some_and(|t| !t.contains(crate::transforms::BODY_HOLE)),
                    };
                    match &m.body {
                        Some(body) if !whole => {
                            let names = std::mem::take(&mut self.names);
                            let free = self.nested(id.0, &m.params, body);
                            self.names = names;
                            for (n, i, reader, u) in free {
                                self.reference(n, i, reader, u, true);
                            }
                        }
                        _ => self.function(id.0, true),
                    }
                }
                self.let_event(name, &Expression::Value(Value::This));
            }
            _ => self.walk_statement(s),
        }
    }

    fn visit_expression(&mut self, e: &'a Expression) {
        match e {
            Expression::Value(Value::Binding(Binding::Variable(v))) => self.var(v, READ),
            Expression::Value(Value::Parameter(i)) => {
                let id = Ident::local(LocalRef::param(self.func, *i));
                self.reference(format!("arg{i}"), id, self.func, READ, false);
            }
            // An access no pass placed: a printed name that says no variable.
            Expression::Value(Value::Binding(Binding::ClosureVar { level, slot, .. })) => {
                let name = Value::closure_var_name(*level, *slot);
                self.reference(name, Ident::default(), self.func, READ, false);
            }
            Expression::Function { id, .. } => self.function(id.0, false),
            Expression::Member {
                object,
                property: PropertyKey::Ident(p),
                optional: false,
            } if (matches!(**object, Expression::Value(Value::Global))
                && crate::ir::expr::display::is_builtin_global(p))
                || (is_global_object(object)
                    && crate::ir::expr::display::is_standard_builtin(p)) =>
            {
                self.bare_global(p);
            }
            // `typeof globalThis.window` prints `typeof window`.
            Expression::Unary { op, operand } => {
                if let Some(p) = crate::ir::expr::display::global_under_typeof(*op, operand) {
                    self.bare_global(p);
                } else {
                    self.visit_expression(operand);
                }
            }
            Expression::Assignment { target, value } => {
                self.visit_expression(value);
                self.visit_assign_target(target);
            }
            Expression::Object { properties } => {
                for p in properties {
                    match &p.key {
                        PropertyKey::Computed(k) => self.visit_expression(k),
                        PropertyKey::Ident(k) => self.key_text(k),
                        _ => {}
                    }
                    if let (
                        PropertyKey::Ident(key),
                        Expression::Function {
                            id, name: Some(f), ..
                        },
                    ) = (&p.key, &p.value)
                    {
                        // `{ f() {} }`: a method binds no name inside itself.
                        self.function(id.0, key == f);
                        continue;
                    }
                    self.visit_expression(&p.value);
                }
            }
            _ => self.walk_expression(e),
        }
    }

    fn visit_assign_target(&mut self, t: &'a AssignTarget) {
        if let AssignTarget::Binding(Binding::Variable(v)) = t {
            self.var(v, WRITE);
        } else if let AssignTarget::Binding(Binding::ClosureVar { level, slot, .. }) = t {
            let name = Value::closure_var_name(*level, *slot);
            self.reference(name, Ident::default(), self.func, WRITE, false);
        }
        self.walk_assign_target(t);
    }
}

pub(crate) fn is_global_object(e: &Expression) -> bool {
    match e {
        Expression::Value(Value::Global) => true,
        Expression::Value(Value::Binding(Binding::Variable(v))) => v == "globalThis",
        _ => false,
    }
}

// The run's findings by module, gathered as the roots render (in parallel).
#[derive(Debug, Default)]
pub struct Report {
    rows: BTreeMap<(String, String, String), u64>,
    coverage: Coverage,
    detail: Vec<(String, Detail)>,
    vars: BTreeMap<(String, String, String, String), u64>,
    shadow: shadow::Report,
}

impl Report {
    // `module` as undeclared.mjs keys it: the Metro id, or `orphan`.
    pub fn add(&mut self, module: &str, f: Findings) {
        for ((name, kind), n) in f.rows {
            *self
                .rows
                .entry((module.to_string(), name, kind))
                .or_default() += n;
        }
        for ((name, how, var), n) in f.vars {
            let key = (module.to_string(), name, how, var);
            *self.vars.entry(key).or_default() += n;
        }
        self.coverage.add(&f.coverage);
        if let Some(s) = f.shadow {
            self.shadow.add(module, s);
        }
        self.detail
            .extend(f.detail.into_iter().map(|d| (module.to_string(), d)));
    }

    pub fn to_tsv(&self) -> String {
        self.rows
            .iter()
            .map(|((m, name, kind), n)| format!("{m}\t{name}\t{kind}\t{n}\n"))
            .collect()
    }

    pub fn log(&mut self) {
        self.shadow.log();
        let mut kinds: BTreeMap<&str, (u64, u64)> = BTreeMap::new();
        for ((_, _, kind), n) in &self.rows {
            let e = kinds.entry(kind).or_default();
            e.0 += 1;
            e.1 += n;
        }
        let c = &self.coverage;
        log::debug!(
            target: TARGET,
            "wrong variables: {} rows, {} references; {} of {} resolved references checked; no identity: {} references, {} declarations' references; {} unresolved, {} functions unread",
            self.rows.len(),
            self.rows.values().sum::<u64>(),
            c.checked,
            c.resolved,
            c.bare_refs,
            c.bare_decls,
            c.unresolved,
            c.unread,
        );
        for (kind, (rows, refs)) in kinds {
            log::debug!(target: TARGET, "  {kind:<18} {rows:>6} rows {refs:>7} references");
        }
        let Ok(path) = std::env::var("HD_BINDCHECK_DUMP") else {
            return;
        };
        let write = |path: &str, text: String| {
            if let Err(e) = std::fs::write(path, text) {
                log::warn!(target: TARGET, "cannot write {path}: {e}");
            }
        };
        write(&path, self.to_tsv());
        let vars = self.vars.iter();
        let vars = vars.map(|((m, name, how, var), n)| format!("{m}\t{name}\t{how}\t{var}\t{n}\n"));
        write(&format!("{path}.vars"), vars.collect());
        if log::log_enabled!(target: TARGET, log::Level::Trace) {
            self.detail.sort();
            let detail = self
                .detail
                .iter()
                .map(|(m, d)| {
                    format!(
                        "{m}\t{}\t{}\tF{}\t{}\tF{}\t{}\t{}\n",
                        d.name,
                        d.kind,
                        d.decl_function,
                        d.decl,
                        d.reference_function,
                        d.reference,
                        d.count
                    )
                })
                .collect();
            write(&format!("{path}.detail"), detail);
        }
    }
}

#[cfg(test)]
mod tests;
