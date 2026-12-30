use crate::ir::{AssignTarget, Binding, Expression, Statement, Value, Var, VarKind};
use std::collections::{BTreeMap, HashMap, HashSet};

mod patterns;
mod scan;
mod writes;

use patterns::collect_pattern_names;
pub(crate) use scan::visit_nested_bodies;
pub use scan::{
    assigned_here_first, assigned_only_in_blocks, loop_variables, store_shared_loop_variables,
};
use scan::{
    collect_scope_info, free_captured_vars, names_assigned_in_nested_bodies_and_used_outside,
    own_slots_escaping_a_body, own_slots_escaping_their_block,
    own_slots_touched_before_their_store, store_catch_params_read_outside,
};
use writes::count_writes;

#[cfg(test)]
mod tests;

// The identities the variables of `stmts` carry, by name: a written one
// first (a declaration binds what its writes store to, not a capture read
// under the same spelling), then a slot, then a local. A declaration this
// pass adds takes the identity of the variable it declares (IDENTITY_PLAN.md
// A3 step 5c), so the `let` and its uses are one variable to every check
// after it, not two that share a spelling.
fn identities(stmts: &[Statement]) -> HashMap<String, Var> {
    use crate::ir::Visitor;
    struct I(HashMap<String, (u8, Var)>);
    impl I {
        fn see(&mut self, v: &Var, written: bool) {
            if v.slot.is_none() && v.local.is_none() {
                return;
            }
            let rank = 2 * u8::from(written) + u8::from(v.slot.is_some());
            if self.0.get(&v.name).is_none_or(|(have, _)| rank > *have) {
                self.0.insert(v.name.clone(), (rank, v.clone()));
            }
        }
    }
    impl<'a> Visitor<'a> for I {
        fn visit_statement(&mut self, s: &'a Statement) {
            if let Statement::Let { name, .. } = s {
                self.see(name, true);
            }
            self.walk_statement(s);
        }
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                self.see(v, false);
            }
            self.walk_expression(e);
        }
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                self.see(v, true);
            }
            self.walk_assign_target(t);
        }
    }
    let mut i = I(HashMap::new());
    for s in stmts {
        i.visit_statement(s);
    }
    i.0.into_iter().map(|(n, (_, v))| (n, v)).collect()
}

// The variable a declaration of `name` binds: the identity `known` has for
// it, or, for a name nothing there identifies, a new binding of this pass
// (the made identity, in the function `in_function` names).
fn declared_var(known: &HashMap<String, Var>, name: &str) -> Var {
    match known.get(name) {
        Some(v) => {
            let mut v = v.clone();
            v.name = name.to_string();
            v
        }
        None => Var::with_local(name, crate::ir::LocalRef::made_here()),
    }
}

// Insert `const`/`let` declarations for first-assignments of variables.
// Converts `x = expr;` into `const x = expr;` (if never reassigned) or `let x = expr;`.
// Skips parameters and variables already declared via `Statement::Let`.
pub fn insert_declarations(stmts: &mut Vec<Statement>, params: &[String]) {
    insert_declarations_with_extra_writes(stmts, params, &BTreeMap::new());
}

// Like `insert_declarations`, but folds in write counts from nested/descendant
// functions (closures, getters) that mutate free variables declared here.
// Without this, a parent emits `const tmp = …` while an inlined child does
// `tmp = …` → "Assignment to constant variable".
pub fn insert_declarations_with_extra_writes(
    stmts: &mut Vec<Statement>,
    params: &[String],
    extra_writes: &BTreeMap<String, usize>,
) {
    insert_declarations_with_outer(stmts, params, extra_writes, &HashSet::new(), false);
}

// The own slots each closure a body creates reads, itself or through a function
// below it.
#[derive(Debug, Default)]
pub struct SlotReads {
    by_function: HashMap<u32, HashSet<String>>,
    // For a function created on several environments of the body (a call inlined
    // twice): what one creation reads, by the environment it names.
    by_creation: HashMap<(u32, u32), HashSet<String>>,
    // Those the closure's own body names, functions below it aside.
    direct: HashMap<u32, HashSet<String>>,
}

impl SlotReads {
    pub fn add_direct(&mut self, id: u32, names: HashSet<String>) {
        self.direct.insert(id, names);
    }

    // What running the closure `id` made on `env` touches by itself.
    fn touched(&self, id: u32, env: Option<u32>) -> HashSet<String> {
        match (self.at(id, env), self.direct.get(&id)) {
            (Some(all), Some(direct)) => all.intersection(direct).cloned().collect(),
            _ => HashSet::new(),
        }
    }

    pub fn add(&mut self, id: u32, names: HashSet<String>) {
        self.by_function.insert(id, names);
    }

    pub fn add_creation(&mut self, id: u32, env: u32, names: HashSet<String>) {
        self.by_creation.insert((id, env), names);
    }

    pub fn at(&self, id: u32, env: Option<u32>) -> Option<&HashSet<String>> {
        env.and_then(|env| self.by_creation.get(&(id, env)))
            .or_else(|| self.by_function.get(&id))
    }

    pub fn forget(&mut self, name: &str) {
        let all = self.by_function.values_mut();
        for names in all.chain(self.by_creation.values_mut()) {
            names.remove(name);
        }
    }

    fn names(&self) -> impl Iterator<Item = &String> {
        self.by_function.values().flatten()
    }
}

impl<const N: usize> From<[(u32, HashSet<String>); N]> for SlotReads {
    fn from(reads: [(u32, HashSet<String>); N]) -> Self {
        SlotReads {
            direct: reads.clone().into(),
            by_function: reads.into(),
            by_creation: HashMap::new(),
        }
    }
}

// `own_slots`: the names of this function's own environment slots, from the
// closure context. A captured variable the function never initialises
// (`var pending;` written and read by its closures only) has a slot and a
// name but no statement here, so nothing declared it and every closure read
// an unbound name. It is declared `let name;` at the top.
//
// `own_used`: the names the body itself uses for its own slots, from the
// stamps (`stamps::own_slot_names`). Each is declared here even when it is read
// before it is written, which otherwise passes for a capture, and even when an
// ancestor's slot is spelled the same, which otherwise keeps it out: the stamp
// says whose variable it is. `read_by` names, per closure created, the slots in
// `own_used` that function or one below it reads, so creating a closure counts
// as a read when a declaration is placed. `fresh`: those of `own_used` that are one
// variable a loop round, not one the rounds share.
#[allow(clippy::too_many_arguments)]
pub fn insert_declarations_with_slots(
    stmts: &mut Vec<Statement>,
    params: &[String],
    extra_writes: &BTreeMap<String, usize>,
    outer_names: &HashSet<String>,
    own_slots: &HashSet<String>,
    own_used: &HashSet<String>,
    fresh: &HashSet<String>,
    read_by: &SlotReads,
) {
    let outer: HashSet<String>;
    let outer_names = if own_used.iter().any(|n| outer_names.contains(n)) {
        outer = outer_names.difference(own_used).cloned().collect();
        &outer
    } else {
        outer_names
    };
    insert_declarations_impl(
        stmts,
        params,
        extra_writes,
        outer_names,
        own_slots,
        own_used,
        fresh,
        read_by,
    );
}

// The names `stmts` assigns inside loops and nowhere else.
pub fn assigned_only_in_loops(stmts: &[Statement]) -> HashSet<String> {
    let mut inside = HashSet::new();
    let mut outside = HashSet::new();
    let mut read_outside = HashSet::new();
    collect_scope_info(stmts, false, &mut inside, &mut outside, &mut read_outside);
    inside.retain(|n| !outside.contains(n));
    inside
}

// Like `insert_declarations_with_extra_writes`, but:
// - `outer_names` are ancestor *env-slot* captures and must stay Assign
//   (not every ancestor local — that dropped `let obj` / `let _Error` in children)
// - `skip_env_slots` is retained for callers. A `closure_*` / `cN` written in
//   this function is declared here unless its name is already in `outer_names`.
//   Skipping every env slot left tens of thousands of bare assignments.
pub fn insert_declarations_with_outer(
    stmts: &mut Vec<Statement>,
    params: &[String],
    extra_writes: &BTreeMap<String, usize>,
    outer_names: &HashSet<String>,
    skip_env_slots: bool,
) {
    let _ = skip_env_slots;
    let none = HashSet::new();
    let no_reads = SlotReads::default();
    insert_declarations_impl(
        stmts,
        params,
        extra_writes,
        outer_names,
        &none,
        &none,
        &none,
        &no_reads,
    );
}

#[allow(clippy::too_many_arguments)]
fn insert_declarations_impl(
    stmts: &mut Vec<Statement>,
    params: &[String],
    extra_writes: &BTreeMap<String, usize>,
    outer_names: &HashSet<String>,
    own_slots: &HashSet<String>,
    own_used: &HashSet<String>,
    fresh: &HashSet<String>,
    read_by: &SlotReads,
) {
    store_catch_params_read_outside(stmts, &|n| {
        params.iter().any(|p| p == n) || outer_names.contains(n)
    });
    // Phase 1: Count total writes per variable across the entire function body
    let mut write_count: BTreeMap<String, usize> = BTreeMap::new();
    let mut let_declared: std::collections::HashSet<String> = std::collections::HashSet::new();
    count_writes(stmts, &mut write_count, &mut let_declared);
    // Written by a statement of this body, as opposed to only by a function
    // nested in it (`extra_writes`): such a write gets its declaration where it
    // happens, the others need one hoisted.
    let mut written_here: HashSet<String> = write_count.keys().cloned().collect();
    written_here.extend(let_declared.iter().cloned());
    for (name, n) in extra_writes {
        *write_count.entry(name.clone()).or_insert(0) += *n;
    }

    // A variable whose first occurrence is a READ is free / captured from an
    // enclosing scope (e.g. counter `c0` mutated inside a returned closure, or
    // legacy `closure_N`). Re-declaring it here shadows the outer binding and
    // causes TDZ (`const c0 = c0 + 1`). Skip declaring free vars; the owner
    // scope still declares them (as `let` when mutated across scopes).
    let free_closures = free_captured_vars(stmts);

    let param_set: std::collections::HashSet<&str> = params.iter().map(|s| s.as_str()).collect();
    let mut declared = Declared::default();

    // Phase 1b: Hoist loop-carried variables. A variable assigned ONLY inside
    // loop(s) but read OUTSIDE the loop would otherwise get its `let` placed
    // inside the loop body, leaving the outside use referencing an out-of-scope
    // binding. Declare those at the function top (`let x;`) and keep their
    // in-loop assignments as plain assignments.
    let mut assigned_in_loop = std::collections::HashSet::new();
    let mut assigned_out_loop = std::collections::HashSet::new();
    let mut ref_out_loop = std::collections::HashSet::new();
    collect_scope_info(
        stmts,
        false,
        &mut assigned_in_loop,
        &mut assigned_out_loop,
        &mut ref_out_loop,
    );

    // A class or function declaration binds its name for the whole body; a
    // hoisted `let` of the same name would bind it twice (`let t;` above
    // `class t`).
    let declared_by_decl = declaration_names(stmts);
    let skip_decl = |v: &str| -> bool {
        param_set.contains(v)
            || let_declared.contains(v)
            || outer_names.contains(v)
            || declared_by_decl.contains(v)
    };
    let mut hoist: Vec<String> = assigned_in_loop
        .iter()
        .filter(|v| {
            !assigned_out_loop.contains(*v)
                && ref_out_loop.contains(*v)
                && !skip_decl(v)
                && is_valid_js_identifier(v)
        })
        .cloned()
        .collect();
    // Hoist destructuring-pattern names: patterns are emitted as bare assignments
    // (`[a,b] = e`, `({x,y} = e)`), so their names must be declared once at the
    // top, two patterns can share a register-derived name (`x`/`y` reused), and
    // an inline `let` per pattern would redeclare.
    let mut pattern_names: Vec<String> = Vec::new();
    collect_pattern_names(stmts, &mut pattern_names);
    for name in pattern_names {
        if !skip_decl(&name) && is_valid_js_identifier(&name) {
            hoist.push(name);
        }
    }
    // The same escape happens out of a branch, a try or a switch case: `error`
    // set in both arms of an `if` and thrown after it was declared in the first
    // arm and unbound after the `if`.
    for name in names_assigned_in_nested_bodies_and_used_outside(stmts) {
        if !skip_decl(&name) && !free_closures.contains(&name) && is_valid_js_identifier(&name) {
            hoist.push(name);
        }
    }
    // A name read before it is written, yet written in this function and
    // bound by no enclosing scope, is a local the loop carries (`result`,
    // `computed` in lodash's baseExtremum: read at the top of the body,
    // stored at its end). It was taken for a capture and never declared.
    for name in &free_closures {
        let written = write_count.get(name).copied().unwrap_or(0) > 0;
        if written
            && !skip_decl(name)
            && !is_env_slot_name(name)
            && !name.starts_with("outer")
            && is_valid_js_identifier(name)
        {
            hoist.push(name.clone());
        }
    }
    // A builtin saved under its own name (lodash's `freeParseInt = parseInt`)
    // printed `parseInt = parseInt`, which cleanup drops: with no write left,
    // a declaration only hides the builtin and every read is `undefined`.
    let saved_builtin = |name: &str| {
        crate::ir::expr::display::is_builtin_global(name)
            && write_count.get(name).copied().unwrap_or(0) == 0
    };
    // An own slot no statement of this body binds: a captured variable
    // initialised only by the closures that share it.
    for name in own_slots {
        // The body already went through `rename_reserved_words`: a slot named
        // `var` is read as `_var` there, so the declaration takes that form.
        let name = crate::util::sanitize_identifier(name);
        if !written_here.contains(&name)
            && !skip_decl(&name)
            && !saved_builtin(&name)
            && !free_closures.contains(&name)
            && is_valid_js_identifier(&name)
        {
            hoist.push(name);
        }
    }
    // An own slot the body reads before it writes, or never writes (its
    // closures do): taken for a capture above, declared here by its stamp. So
    // is one the body first writes inside a block and uses outside it, a
    // closure created there included: a `let` at that write would leave the
    // closure unbound (a generator's branch storing a slot that a helper
    // declared at the top of the function reads).
    let escaping = if own_used.is_empty() {
        Vec::new()
    } else {
        own_slots_escaping_their_block(stmts, own_used, fresh, read_by)
    };
    let early = own_slots_touched_before_their_store(stmts, own_used, read_by);
    if log::log_enabled!(target: "decl", log::Level::Debug) {
        for (how, names) in [("called", &early.called), ("handed on", &early.handed_on)] {
            for n in names {
                log::debug!(target: "decl", "early read, {how}: `{n}`{}", if escaping.contains(n) || free_closures.contains(n) || let_declared.contains(n) || hoist.contains(n) { " (declared above anyway)" } else { "" });
            }
        }
    }
    let early = |n: &String| early.called.contains(n) || early.handed_on.contains(n);
    for name in own_used {
        if (free_closures.contains(name) || escaping.contains(name) || early(name))
            && !skip_decl(name)
            && !saved_builtin(name)
            && is_valid_js_identifier(name)
        {
            hoist.push(name.clone());
        }
    }
    hoist.sort();
    hoist.dedup();
    if log::log_enabled!(target: "decl", log::Level::Debug) && !hoist.is_empty() {
        log::debug!(
            target: "decl",
            "top hoist {hoist:?} (let_declared {:?}, own_slots {:?})",
            let_declared.iter().collect::<Vec<_>>(),
            own_slots.iter().collect::<Vec<_>>()
        );
    }

    if !hoist.is_empty() {
        let known = identities(stmts);
        let mut decls: Vec<Statement> = hoist
            .iter()
            .map(|name| Statement::Let {
                name: declared_var(&known, name),
                value: Expression::constant(crate::ir::Constant::Undefined),
                kind: VarKind::Let,
            })
            .collect();
        for name in &hoist {
            declared.insert(name.clone());
        }
        decls.append(stmts);
        *stmts = decls;
    }

    let read_by_closures: HashSet<String> = read_by
        .names()
        .filter(|n| own_used.contains(*n))
        .cloned()
        .collect();
    // Phase 2: Walk statements, converting first assignment to declaration
    insert_decls_in_block(
        stmts,
        &write_count,
        &let_declared,
        &param_set,
        &free_closures,
        &mut DeclSkip {
            outer_names,
            declared: &mut declared,
            read_by_closures: &read_by_closures,
            read_by,
        },
    );
}

// The names declared so far where a statement is: what a block declares is taken back
// after it, without a copy of the set for each block.
#[derive(Default)]
struct Declared {
    names: HashSet<String>,
    // What changed since: a name, and whether it was added.
    log: Vec<(String, bool)>,
}

impl Declared {
    fn contains(&self, name: &str) -> bool {
        self.names.contains(name)
    }

    fn insert(&mut self, name: String) -> bool {
        let new = !self.names.contains(&name);
        if new {
            self.names.insert(name.clone());
            self.log.push((name, true));
        }
        new
    }

    fn remove(&mut self, name: &str) {
        if self.names.remove(name) {
            self.log.push((name.to_string(), false));
        }
    }

    fn mark(&self) -> usize {
        self.log.len()
    }

    fn back_to(&mut self, mark: usize) {
        for (name, added) in self.log.drain(mark..).rev() {
            if added {
                self.names.remove(&name);
            } else {
                self.names.insert(name);
            }
        }
    }
}

struct DeclSkip<'a> {
    outer_names: &'a HashSet<String>,
    declared: &'a mut Declared,
    // The own slots some closure created here reads, and which closure does.
    read_by_closures: &'a HashSet<String>,
    read_by: &'a SlotReads,
}

// One case does not see the names another case declared. Pattern targets
// (`{ kind: kind3 } = obj`) are declared at the top of that case, because
// they are emitted as a bare assignment.
fn declare_switch_case(
    body: &mut Vec<Statement>,
    write_count: &BTreeMap<String, usize>,
    let_declared: &HashSet<String>,
    params: &HashSet<&str>,
    free_closures: &HashSet<String>,
    skip: &mut DeclSkip<'_>,
) {
    let before = skip.declared.mark();
    let mut names = Vec::new();
    collect_pattern_names(body, &mut names);
    names.sort();
    names.dedup();
    let mut prelude = Vec::new();
    let known = if names.is_empty() {
        HashMap::new()
    } else {
        identities(body)
    };
    for name in names {
        if params.contains(name.as_str())
            || let_declared.contains(&name)
            || skip.declared.contains(&name)
            || skip.outer_names.contains(&name)
            || !is_valid_js_identifier(&name)
        {
            continue;
        }
        skip.declared.insert(name.clone());
        prelude.push(Statement::Let {
            name: declared_var(&known, &name),
            value: Expression::constant(crate::ir::Constant::Undefined),
            kind: VarKind::Let,
        });
    }
    if !prelude.is_empty() {
        prelude.append(body);
        *body = prelude;
    }
    insert_decls_in_block(body, write_count, let_declared, params, free_closures, skip);
    skip.declared.back_to(before);
}

// The names bound by class and function declarations anywhere in `stmts`,
// nested blocks included (nested function bodies are other functions). Not one
// the body also stores into where no such declaration is in scope: a class in a
// branch (`if (!tmp) { class e {…} tmp = e; } e = tmp;`) binds its name in that
// branch only, and the variable after it needs its own `let`
// (web-streams-polyfill's `DOMException`).
fn declaration_names(stmts: &[Statement]) -> HashSet<String> {
    use crate::ir::Visitor;
    struct C(HashSet<String>);
    impl<'a> Visitor<'a> for C {
        fn visit_statement(&mut self, s: &'a Statement) {
            match s {
                Statement::Class { name, .. } => {
                    self.0.insert(name.name.clone());
                }
                Statement::Let {
                    name,
                    value: Expression::Function { .. },
                    ..
                } => {
                    self.0.insert(name.name.clone());
                }
                _ => {}
            }
            self.walk_statement(s);
        }
    }
    let mut c = C(HashSet::new());
    for s in stmts {
        c.visit_statement(s);
    }
    if !c.0.is_empty() {
        let mut outside = HashSet::new();
        written_outside_declaration(stmts, &c.0, &HashSet::new(), &mut outside);
        c.0.retain(|n| !outside.contains(n));
    }
    c.0
}

// Which of `names` a statement stores into with no class or function
// declaration of the name in its own list or one around it (`bound`).
fn written_outside_declaration(
    stmts: &[Statement],
    names: &HashSet<String>,
    bound: &HashSet<String>,
    out: &mut HashSet<String>,
) {
    let mut bound = bound.clone();
    for s in stmts {
        match s {
            Statement::Class { name, .. }
            | Statement::Let {
                name,
                value: Expression::Function { .. },
                ..
            } => {
                bound.insert(name.name.clone());
            }
            _ => {}
        }
    }
    for s in stmts {
        if let Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(v)),
            ..
        } = s
        {
            if names.contains(v.as_str()) && !bound.contains(v.as_str()) {
                out.insert(v.name.clone());
            }
        }
        for list in crate::transforms::helper_census::nested_lists(s) {
            written_outside_declaration(list, names, &bound, out);
        }
    }
}

fn is_env_slot_name(name: &str) -> bool {
    // closure_0, closure_0$2, closure_1_2, c0, c12 — Hermes env / counter bindings
    // A disambiguated `closure_N$K` is left out: let through (C10's
    // experiment), all 1,393 `const closure_N$K` on Equinox, written once,
    // became `let`.
    crate::ir::placeholder::parse(name).is_some_and(|p| p.variant.is_none())
        || crate::ir::placeholder::is_counter_slot(name)
}

fn insert_decls_in_block(
    stmts: &mut Vec<Statement>,
    write_count: &BTreeMap<String, usize>,
    let_declared: &HashSet<String>,
    params: &HashSet<&str>,
    free_closures: &HashSet<String>,
    skip: &mut DeclSkip<'_>,
) {
    // A name assigned in a branch of this block and read after the branch
    // gets its `let` at the top of this block, whatever the nesting depth:
    // `let callResult = …` declared in a `then`, assigned in the `else` and
    // read after the `if` three levels down was bound nowhere the read could
    // see it.
    let declared_by_decl = declaration_names(stmts);
    let mut escaping = names_assigned_in_nested_bodies_and_used_outside(stmts);
    let mut own = own_slots_escaping_a_body(stmts, skip.read_by_closures, skip.read_by);
    if !own.is_empty() {
        let have: HashSet<&String> = escaping.iter().collect();
        own.retain(|name| !have.contains(name));
        escaping.extend(own);
    }
    let escaping: Vec<String> = escaping
        .into_iter()
        .filter(|name| {
            is_valid_js_identifier(name)
                && !params.contains(name.as_str())
                && !let_declared.contains(name)
                && !skip.declared.contains(name)
                && !free_closures.contains(name)
                && !skip.outer_names.contains(name)
                && !declared_by_decl.contains(name)
        })
        .collect();
    if !escaping.is_empty() {
        log::debug!(target: "decl", "block hoist {escaping:?}");
        let known = identities(stmts);
        let mut decls: Vec<Statement> = escaping
            .iter()
            .map(|name| Statement::Let {
                name: declared_var(&known, name),
                value: Expression::constant(crate::ir::Constant::Undefined),
                kind: VarKind::Let,
            })
            .collect();
        for name in &escaping {
            skip.declared.insert(name.clone());
        }
        decls.append(stmts);
        *stmts = decls;
    }
    // A class kept in an environment slot starts with an `undefined` store to
    // that slot, which became `let Box` beside `class Box`: two declarations of
    // one name. The class declaration is the binding. The `undefined` store goes
    // (before the class it would also hit the TDZ), and any other store to the
    // name stays an assignment.
    let classes: HashSet<String> = stmts
        .iter()
        .filter_map(|s| match s {
            Statement::Class { name, .. } => Some(name.name.clone()),
            _ => None,
        })
        .collect();
    if !classes.is_empty() {
        stmts.retain(|s| {
            !matches!(
                s,
                Statement::Assign {
                    target: AssignTarget::Binding(Binding::Variable(n)),
                    value: Expression::Value(crate::ir::Value::Constant(crate::ir::Constant::Undefined)),
                } if classes.contains(n.as_str())
            )
        });
    }
    for stmt in stmts.iter_mut() {
        match stmt {
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(name)),
                value,
            } => {
                // Skip invalid JS identifiers (numbers, strings, reserved words used as names)
                if is_valid_js_identifier(name)
                    && !params.contains(name.as_str())
                    && !let_declared.contains(name.as_str())
                    && !skip.declared.contains(name.as_str())
                    && !free_closures.contains(name.as_str())
                    && !skip.outer_names.contains(name.as_str())
                    && !classes.contains(name.as_str())
                    && !is_self_assignment_var(name, value)
                {
                    skip.declared.insert(name.name.clone());
                    let writes = write_count.get(name.as_str()).copied().unwrap_or(1);
                    // Prefer `let` when mutated more than once, or when the name
                    // looks like a Hermes env slot (`c0`, `closure_N`), those
                    // are often mutated from nested closures even if this
                    // function only shows one write.
                    let kind = if writes > 1 || is_env_slot_name(name) {
                        VarKind::Let
                    } else {
                        VarKind::Const
                    };
                    *stmt = Statement::Let {
                        name: name.clone(),
                        value: value.clone(),
                        kind,
                    };
                }
            }
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Register(r)),
                value,
            } => {
                let name = format!("r{r}");
                if !params.contains(name.as_str())
                    && !let_declared.contains(&name)
                    && !skip.declared.contains(&name)
                {
                    skip.declared.insert(name.clone());
                    let writes = write_count.get(&name).copied().unwrap_or(1);
                    let kind = if writes <= 1 {
                        VarKind::Const
                    } else {
                        VarKind::Let
                    };
                    *stmt = Statement::Let {
                        name: name.into(),
                        value: value.clone(),
                        kind,
                    };
                }
            }
            Statement::If {
                then_body,
                else_body,
                ..
            } => {
                nested_block(
                    then_body,
                    write_count,
                    let_declared,
                    params,
                    free_closures,
                    skip,
                );
                nested_block(
                    else_body,
                    write_count,
                    let_declared,
                    params,
                    free_closures,
                    skip,
                );
            }
            Statement::While { body, .. }
            | Statement::DoWhile { body, .. }
            | Statement::For { body, .. } => {
                nested_block(body, write_count, let_declared, params, free_closures, skip);
            }
            // The head binds its variable for the body: a second `let` there
            // hides the item (`for (let x of xs) { let x; if (x == null) …`).
            Statement::ForIn { variable, body, .. } | Statement::ForOf { variable, body, .. } => {
                let bound_here = skip.declared.insert(variable.clone());
                nested_block(body, write_count, let_declared, params, free_closures, skip);
                if bound_here {
                    skip.declared.remove(variable.as_str());
                }
            }
            Statement::Block(inner) => {
                nested_block(
                    inner,
                    write_count,
                    let_declared,
                    params,
                    free_closures,
                    skip,
                );
            }
            Statement::TryCatch {
                try_body,
                catch_param,
                catch_body,
                finally_body,
            } => {
                nested_block(
                    try_body,
                    write_count,
                    let_declared,
                    params,
                    free_closures,
                    skip,
                );
                // As for a loop's variable; `let e` beside `catch (e)` does
                // not even parse.
                let caught = catch_param
                    .as_ref()
                    .filter(|p| skip.declared.insert((*p).clone()));
                nested_block(
                    catch_body,
                    write_count,
                    let_declared,
                    params,
                    free_closures,
                    skip,
                );
                if let Some(p) = caught {
                    skip.declared.remove(p.as_str());
                }
                nested_block(
                    finally_body,
                    write_count,
                    let_declared,
                    params,
                    free_closures,
                    skip,
                );
            }
            Statement::Switch { cases, default, .. } => {
                for (_, body) in cases.iter_mut() {
                    declare_switch_case(
                        body,
                        write_count,
                        let_declared,
                        params,
                        free_closures,
                        skip,
                    );
                }
                if let Some(d) = default {
                    declare_switch_case(d, write_count, let_declared, params, free_closures, skip);
                }
            }
            _ => {}
        }
    }
}

// A nested block declares its own names: a `let` in it does not bind after it,
// so a name the block declared is free again for a later sibling (`let self2 =
// this` in one branch of an `if` and `self2 = this` in the next was left a bare
// write). A name used after the block was hoisted above it already.
fn nested_block(
    stmts: &mut Vec<Statement>,
    write_count: &BTreeMap<String, usize>,
    let_declared: &HashSet<String>,
    params: &HashSet<&str>,
    free_closures: &HashSet<String>,
    skip: &mut DeclSkip<'_>,
) {
    let before = skip.declared.mark();
    insert_decls_in_block(
        stmts,
        write_count,
        let_declared,
        params,
        free_closures,
        skip,
    );
    skip.declared.back_to(before);
}

// Check if a name is a valid JavaScript identifier (not a number, not a string literal).
fn is_valid_js_identifier(name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    // Must not start with a digit
    // SAFETY: name.is_empty() is checked above
    let first = match name.chars().next() {
        Some(c) => c,
        None => return false,
    };
    if first.is_ascii_digit() || first == '"' || first == '\'' {
        return false;
    }
    // Must be alphanumeric + _ + $
    name.chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
}

// Check if assignment is a self-assignment: `name = name`
fn is_self_assignment_var(name: &str, value: &Expression) -> bool {
    matches!(value, Expression::Value(Value::Binding(Binding::Variable(v))) if v == name)
}

// Aggregate writes from nested/descendant function bodies so the parent scope
// chooses `let` when a child mutates a shared name.
//
// Two cases matter:
// 1. Free (read-before-write) captures, classic closure mutation
//    (`const c = 0; () => { c = c + 1 }` → parent must be `let`).
// 2. Write-first reassignment of an outer name, constructors/getters often do
//    `items = […]` without reading first. The free-only path misses these; we
//    still count any nested `Assign` to a Variable that is not an explicit
//    `Let` in that body. Extra keys that never appear in the parent are ignored
//    by `insert_declarations` (harmless). Same-name shadowing may demote a
//    parent `const` → `let`, which stays valid JS.
pub fn extra_writes_from_nested_bodies(nested_bodies: &[&[Statement]]) -> BTreeMap<String, usize> {
    nested_writes(None, nested_bodies)
}

// The same for the descendants of `parent`, by identity (IDENTITY_PLAN.md A3
// step 2a): a name a descendant writes only as a local of a function other than
// `parent` (its register, parameter or a binding a pass made there) is that
// function's own variable, declared where it lives, and does not count. A write
// to a slot, or to a variable with no identity, counts by name as before: a
// printed name resolves lexically, whatever slot it stands for.
//
// `parent_slots` are the environment slot names a descendant's declaration pass
// may take for captures (the parent's, its ancestors', those in between): a
// write under one of those always counts. A descendant that uses such a name for a local of its
// own may still not declare it (the declaration pass's outer set is by name,
// step 2b), and its write then assigns the parent's slot; it did so before
// identities too, but as a `let` it was silent and as a `const` it throws.
pub fn extra_writes_from_nested_bodies_of(
    parent: u32,
    parent_slots: &std::collections::HashSet<String>,
    nested_bodies: &[&[Statement]],
) -> BTreeMap<String, usize> {
    nested_writes(Some((parent, parent_slots)), nested_bodies)
}

fn nested_writes(
    parent: Option<(u32, &std::collections::HashSet<String>)>,
    nested_bodies: &[&[Statement]],
) -> BTreeMap<String, usize> {
    let mut extra: BTreeMap<String, usize> = BTreeMap::new();
    for body in nested_bodies {
        let free = free_captured_vars(body);
        let mut writes: BTreeMap<String, usize> = BTreeMap::new();
        let mut lets = std::collections::HashSet::new();
        count_writes(body, &mut writes, &mut lets);
        let foreign = parent
            .map(|(p, slots)| {
                let mut own = own_locals_declared_there(body, p, &free);
                own.retain(|n| !slots.contains(n));
                own
            })
            .unwrap_or_default();

        for (name, c) in writes {
            // Explicit `let/const name = …` in the child owns the binding; those
            // writes stay local and must not force the parent to `let`.
            if lets.contains(&name) || foreign.contains(&name) {
                continue;
            }
            if free.contains(&name) {
                // Free mutation: at least 2 so a single nested write forces let.
                *extra.entry(name).or_insert(0) += c.max(2);
            } else {
                // Write-first (or mixed) assign without a local Let, may target
                // an outer binding once inlined/rendered. +c is enough for
                // parent_local(1) + nested(1) → let.
                *extra.entry(name).or_insert(0) += c.max(1);
            }
        }
    }
    extra
}

// What `extra_writes_from_nested_bodies_of` reads of one body, worked out once
// for a caller that asks for every function's descendants: the same bodies
// come up once per ancestor, so a whole-bundle pass walked each body as many
// times as it is deep. Everything here is the body's own; only the parent's
// identity is applied per question.
pub struct NestedWrites {
    free: std::collections::HashSet<String>,
    writes: BTreeMap<String, usize>,
    lets: std::collections::HashSet<String>,
    // name -> (references, references with a local identity and no slot, and
    // of those, how many each function's locals account for)
    refs: HashMap<String, NameRefs>,
}

// (references, of which with a local identity and no slot, those by function)
type NameRefs = (usize, usize, Vec<(u32, usize)>);

impl NestedWrites {
    pub fn of(body: &[Statement]) -> Self {
        use crate::ir::Visitor;
        let free = free_captured_vars(body);
        let mut writes: BTreeMap<String, usize> = BTreeMap::new();
        let mut lets = std::collections::HashSet::new();
        count_writes(body, &mut writes, &mut lets);
        struct R(HashMap<String, NameRefs>);
        impl R {
            fn see(&mut self, v: &Var) {
                let e = self.0.entry(v.name.clone()).or_default();
                e.0 += 1;
                if v.slot.is_none() {
                    if let Some(l) = v.local {
                        e.1 += 1;
                        match e.2.iter_mut().find(|(f, _)| *f == l.function) {
                            Some((_, n)) => *n += 1,
                            None => e.2.push((l.function, 1)),
                        }
                    }
                }
            }
        }
        impl<'a> Visitor<'a> for R {
            fn visit_statement(&mut self, s: &'a Statement) {
                if let Statement::Let { name, .. } = s {
                    self.see(name);
                }
                self.walk_statement(s);
            }
            fn visit_expression(&mut self, e: &'a Expression) {
                if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                    self.see(v);
                }
                self.walk_expression(e);
            }
            fn visit_assign_target(&mut self, t: &'a AssignTarget) {
                if let AssignTarget::Binding(Binding::Variable(v)) = t {
                    self.see(v);
                }
                self.walk_assign_target(t);
            }
        }
        let mut r = R(HashMap::new());
        for s in body {
            r.visit_statement(s);
        }
        NestedWrites {
            free,
            writes,
            lets,
            refs: r.0,
        }
    }

    // Whether `own_locals_declared_there(body, parent, free)`, less
    // `parent_slots`, holds `name`.
    fn foreign(
        &self,
        name: &str,
        parent: u32,
        parent_slots: &std::collections::HashSet<String>,
    ) -> bool {
        let Some((n, local, by_function)) = self.refs.get(name) else {
            return false;
        };
        let of_parent = by_function
            .iter()
            .find(|(f, _)| *f == parent)
            .map_or(0, |(_, c)| *c);
        *n > 0
            && *n == local - of_parent
            && !self.free.contains(name)
            && !parent_slots.contains(name)
    }
}

// `extra_writes_from_nested_bodies_of`, from each body's `NestedWrites`.
pub fn extra_writes_from_nested_writes_of(
    parent: u32,
    parent_slots: &std::collections::HashSet<String>,
    nested: &[&NestedWrites],
) -> BTreeMap<String, usize> {
    let mut extra: BTreeMap<String, usize> = BTreeMap::new();
    for body in nested {
        for (name, &c) in &body.writes {
            if body.lets.contains(name) || body.foreign(name, parent, parent_slots) {
                continue;
            }
            let n = if body.free.contains(name) {
                c.max(2)
            } else {
                c.max(1)
            };
            *extra.entry(name.clone()).or_insert(0) += n;
        }
    }
    extra
}

// The names that are the descendant's own and that it declares itself, so
// that its writes cannot land on `parent`'s variable of the same spelling: every
// reference of the name in `body` (reads, writes, `let`s) carries a register,
// parameter or made identity of a function other than `parent`, none a slot or
// nothing, and its first use is not a read (`free`: the declaration pass never
// declares a name read first, and the write then assigns the enclosing one).
// A name the body also captures (a stamped reference) is left out for the same
// reason: the body does not declare it.
fn own_locals_declared_there(
    body: &[Statement],
    parent: u32,
    free: &std::collections::HashSet<String>,
) -> std::collections::HashSet<String> {
    use crate::ir::{AssignTarget, Binding, Expression, Value, Var, Visitor};
    use std::collections::HashMap;
    struct W {
        parent: u32,
        // name -> (references, of which the descendant's own)
        seen: HashMap<String, (usize, usize)>,
    }
    impl W {
        fn see(&mut self, v: &Var) {
            let own = v.slot.is_none() && v.local.is_some_and(|l| l.function != self.parent);
            let e = self.seen.entry(v.name.clone()).or_default();
            e.0 += 1;
            e.1 += usize::from(own);
        }
    }
    impl<'a> Visitor<'a> for W {
        fn visit_statement(&mut self, s: &'a Statement) {
            if let Statement::Let { name, .. } = s {
                self.see(name);
            }
            self.walk_statement(s);
        }
        fn visit_expression(&mut self, e: &'a Expression) {
            if let Expression::Value(Value::Binding(Binding::Variable(v))) = e {
                self.see(v);
            }
            self.walk_expression(e);
        }
        fn visit_assign_target(&mut self, t: &'a AssignTarget) {
            if let AssignTarget::Binding(Binding::Variable(v)) = t {
                self.see(v);
            }
            self.walk_assign_target(t);
        }
    }
    let mut w = W {
        parent,
        seen: HashMap::new(),
    };
    for s in body {
        w.visit_statement(s);
    }
    w.seen
        .into_iter()
        .filter(|(name, (n, f))| *n > 0 && n == f && !free.contains(name))
        .map(|(name, _)| name)
        .collect()
}
