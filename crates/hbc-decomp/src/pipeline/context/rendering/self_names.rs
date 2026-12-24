// Function expressions whose own name would hide an outer variable.
//
// `function keys(o) { return keys(o); }`: inside a named function expression
// the name binds to the function itself. The name comes from the bytecode's
// function table; the variables its body reads are named by this program, often
// after the property they were read from, which is the function's name too
// (`const original = host.keys; host.keys = function keys(o) {...}`). Where the
// body, or a closure nested in it, uses that spelling for another variable, the
// expression is printed without its name (`Codegen::with_unnamed_functions`),
// so the read reaches the variable it stands for.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use rayon::prelude::*;

use crate::analysis::closure::ClosureSlotValue;
use crate::file::BytecodeFile;
use crate::ir::{
    AssignTarget, Binding, Constant, Expression, Identity, SlotRef, Statement, Value, Var, Visitor,
};

use super::PipelineContext;

// What one body says, kept only for the spellings some function has as a name.
struct BodyNames<'a> {
    // (spelling, identity) of every read and write.
    uses: HashMap<&'a str, HashSet<Option<Identity>>>,
    // Spellings the body declares: parameters, `let`s, loop and catch
    // variables, classes.
    binds: HashSet<&'a str>,
    creates: Vec<u32>,
    // Environment slots stored to: the function stored, `None` for another
    // value.
    stores: Vec<(SlotRef, Option<u32>)>,
    // The variables a function is stored in, with their spelling.
    holders: Vec<(u32, &'a str, Option<Identity>)>,
}

struct Scan<'a, 'n> {
    names: &'n HashSet<String>,
    out: BodyNames<'a>,
}

impl<'a> Scan<'a, '_> {
    fn used(&mut self, v: &'a Var) {
        if self.names.contains(&v.name) {
            self.out
                .uses
                .entry(&v.name)
                .or_default()
                .insert(v.identity());
        }
    }
    fn bound(&mut self, name: &'a str) {
        if self.names.contains(name) {
            self.out.binds.insert(name);
        }
    }
    fn stored(&mut self, v: &'a Var, value: Option<&Expression>) {
        if let Some(Expression::Function { id, .. }) = value {
            if self.names.contains(&v.name) {
                self.out.holders.push((id.0, &v.name, v.identity()));
            }
        }
        let Some(slot) = v.slot else { return };
        match value {
            Some(Expression::Value(Value::Constant(Constant::Undefined))) => {}
            Some(Expression::Function { id, .. }) => self.out.stores.push((slot, Some(id.0))),
            _ => self.out.stores.push((slot, None)),
        }
    }
}

impl<'a> Visitor<'a> for Scan<'a, '_> {
    fn visit_statement(&mut self, s: &'a Statement) {
        match s {
            Statement::Let { name, value, .. } => {
                self.bound(&name.name);
                self.stored(name, Some(value));
            }
            Statement::Assign {
                target: AssignTarget::Binding(Binding::Variable(v)),
                value,
            } => {
                self.used(v);
                self.stored(v, Some(value));
                self.visit_expression(value);
                return;
            }
            Statement::ForOf { variable, .. } | Statement::ForIn { variable, .. } => {
                self.bound(variable);
            }
            Statement::TryCatch {
                catch_param: Some(p),
                ..
            } => self.bound(p),
            // The visitor leaves method bodies alone.
            Statement::Class { name, methods, .. } => {
                self.bound(&name.name);
                for m in methods {
                    self.visit_expression(&m.value);
                }
            }
            _ => {}
        }
        self.walk_statement(s);
    }
    fn visit_expression(&mut self, e: &'a Expression) {
        match e {
            Expression::Value(Value::Binding(Binding::Variable(v))) => self.used(v),
            Expression::Function { id, .. } => self.out.creates.push(id.0),
            _ => {}
        }
        self.walk_expression(e);
    }
    // A write the statement arm above did not take: a pattern, `x += 1`, an
    // assignment inside an expression.
    fn visit_assign_target(&mut self, t: &'a AssignTarget) {
        if let AssignTarget::Binding(Binding::Variable(v)) = t {
            self.used(v);
            self.stored(v, None);
        }
        self.walk_assign_target(t);
    }
}

impl PipelineContext {
    // The functions of `prepared` whose printed name a use inside them means
    // for another variable. A use is the function's own when it reads the slot
    // the function is stored in and nothing else is.
    pub(super) fn functions_hiding_an_outer_variable(
        &self,
        file: &BytecodeFile,
        prepared: &BTreeMap<u32, (Vec<String>, Vec<Statement>)>,
    ) -> BTreeSet<u32> {
        let Some(ctx) = self.closure_ctx.as_ref() else {
            return BTreeSet::new();
        };
        let origin = |f: u32| self.variant_origin.get(&f).copied().unwrap_or(f);
        let named: BTreeMap<u32, String> = prepared
            .keys()
            .filter_map(|&f| Some((f, self.printed_function_name(file, origin(f))?)))
            .collect();
        let spellings: HashSet<String> = named.values().cloned().collect();
        let scan = |stmts| {
            let mut scan = Scan {
                names: &spellings,
                out: BodyNames {
                    uses: HashMap::new(),
                    binds: HashSet::new(),
                    creates: Vec::new(),
                    stores: Vec::new(),
                    holders: Vec::new(),
                },
            };
            for s in stmts {
                scan.visit_statement(s);
            }
            scan.out
        };
        let bodies: HashMap<u32, BodyNames> = prepared
            .par_iter()
            .map(|(&f, (params, stmts))| {
                let mut b = scan(stmts);
                for p in params {
                    // `...rest` and `a = 1` bind the name in them.
                    let p = p.trim_start_matches("...");
                    let p = p.split([' ', '=']).next().unwrap_or(p);
                    if spellings.contains(p) {
                        b.binds.insert(p);
                    }
                }
                (f, b)
            })
            .collect();
        let factories: Vec<BodyNames> = self
            .registry
            .function_to_module
            .par_iter()
            .filter_map(|(f, _)| self.all_ir.get(f))
            .map(scan)
            .collect();
        let mut stores: HashMap<SlotRef, HashSet<Option<u32>>> = HashMap::new();
        for b in bodies.values().chain(&factories) {
            for &(slot, f) in &b.stores {
                stores.entry(slot).or_default().insert(f.map(origin));
            }
        }
        let mut holders: HashMap<u32, Vec<(&str, Option<Identity>)>> = HashMap::new();
        for b in bodies.values().chain(&factories) {
            for &(f, name, id) in &b.holders {
                holders.entry(f).or_default().push((name, id));
            }
        }
        let holds_only = |slot: SlotRef, f: u32| match stores.get(&slot) {
            Some(values) => values.iter().all(|v| *v == Some(f)),
            // The store was folded into the expression that uses the function.
            None => ctx
                .function_closures
                .get(&slot.owner)
                .and_then(|i| i.slots.get(&slot.slot))
                .is_some_and(|v| matches!(v, ClosureSlotValue::Function { id, .. } if *id == f)),
        };

        named
            .par_iter()
            .filter(|&(&f, name)| {
                let mut below = vec![(f, false)];
                let mut seen = HashSet::new();
                let mut found: Vec<(Option<Identity>, bool)> = Vec::new();
                while let Some((g, bound)) = below.pop() {
                    if !seen.insert(g) {
                        continue;
                    }
                    let Some(b) = bodies.get(&g) else { continue };
                    let bound = bound || b.binds.contains(name.as_str());
                    if let Some(ids) = b.uses.get(name.as_str()) {
                        found.extend(ids.iter().map(|&i| (i, bound)));
                    }
                    below.extend(b.creates.iter().map(|&c| (c, bound)));
                }
                if found.is_empty() {
                    return false;
                }
                let inside: HashSet<u32> = seen.iter().map(|&g| origin(g)).collect();
                let me = origin(f);
                let mut outer = false;
                for (id, bound) in found {
                    let class = match id {
                        Some(Identity::Slot(s))
                            if inside.contains(&ctx.scope_function(s.owner)) =>
                        {
                            continue
                        }
                        Some(Identity::Local(l)) if inside.contains(&l.function) => continue,
                        Some(Identity::Slot(s)) if holds_only(s, me) => "own",
                        Some(Identity::Slot(_)) if bound => "outer slot, bound inside",
                        Some(Identity::Slot(_)) => "outer slot",
                        Some(Identity::Local(_)) if bound => continue,
                        Some(Identity::Local(_)) => "outer local",
                        None if bound => continue,
                        None => "no identity",
                    };
                    outer |= matches!(class, "outer slot" | "outer local");
                    // Stored in another slot of the same spelling than the one
                    // used: two variables merged by name, which no form
                    // of this expression can tell apart.
                    let merged = class == "outer slot"
                        && holders.get(&f).is_some_and(|h| {
                            h.iter().any(|(n, i)| {
                                n == name && matches!(i, Some(Identity::Slot(_))) && *i != id
                            })
                        });
                    log::debug!(
                        target: "selfname",
                        "F{f} `{name}`: {class}{} {id:?}",
                        if merged { ", merged with its holder" } else { "" }
                    );
                }
                outer
            })
            .map(|(&f, _)| f)
            .collect()
    }
}
