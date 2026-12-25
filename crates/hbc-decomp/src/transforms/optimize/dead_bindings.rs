// Remove dead generic-temp bindings whose value is pure.
//
// Hermes moves call arguments into consecutive registers before a Call (`Mov r19,
// r12; Mov r20, r13; ...; Call fn, r19, ...`). The IR builder reconstructs the
// call from the source registers (`fn(tmp12, tmp13, ...)`), which leaves the
// argument-setup copies (`let tmp19 = tmp12; ...`) reading nothing: they are never
// referenced again. The early dead-assignment pass ran before that reconstruction,
// when the copies still fed the raw Call, so nothing cleans them up afterwards.
//
// This late pass drops a `let X = V` / `X = V` when X is a decompiler-generated
// temp name, V has no side effect, and X is never read anywhere in the function.
// Only unread pure bindings go, so behaviour is unchanged.
//
// It also drops an unread copy of a standard builtin, whatever its name:
// `Object.keys(x)` compiles to a load of the global `Object` and a method call on
// it. The call prints with the builtin's name, which leaves the load behind as
// `const _Object = Object;`, neither a temp by name nor a copy of a local.

use std::collections::HashSet;

use crate::ir::{AssignTarget, Binding, Expression, PropertyKey, Statement, Value, Var, Visitor};

pub fn remove_dead_temp_bindings(stmts: Vec<Statement>) -> Vec<Statement> {
    let none = HashSet::new();
    remove_dead_temp_bindings_keeping(stmts, &none, &none)
}

// `keep`: names a nested function reads, which count as read here.
// `read_below`: the names among them that may be this function's variable
// (`outer_names_read_below`), for the copies of builtins. `keep` has every name
// used below, and nearly every function has an `_Object` of its own.
pub fn remove_dead_temp_bindings_keeping(
    stmts: Vec<Statement>,
    keep: &HashSet<String>,
    read_below: &HashSet<String>,
) -> Vec<Statement> {
    let reads = Reads::of(&stmts, keep, read_below);
    let out = strip(stmts, &reads);
    // A removed copy can make a name that fed it unread too, but re-counting once
    // is enough for the shallow copy chains Hermes emits; deeper chains are rare.
    let reads = Reads::of(&out, keep, read_below);
    strip(out, &reads)
}

// The names something reads.
struct Reads<'k> {
    here: HashSet<String>,
    // Read in a class method's copy of its body, which the visitor passes over.
    in_methods: HashSet<String>,
    keep: &'k HashSet<String>,
    read_below: &'k HashSet<String>,
}

impl<'k> Reads<'k> {
    fn of(stmts: &[Statement], keep: &'k HashSet<String>, read_below: &'k HashSet<String>) -> Self {
        let mut reads = Reads {
            here: HashSet::new(),
            in_methods: HashSet::new(),
            keep,
            read_below,
        };
        for s in stmts {
            reads.visit_statement(s);
        }
        reads
    }

    fn temp(&self, name: &str) -> bool {
        self.here.contains(name) || self.keep.contains(name)
    }

    fn alias(&self, name: &str) -> bool {
        self.here.contains(name) || self.in_methods.contains(name) || self.read_below.contains(name)
    }
}

// Assignment and `let` targets are not expressions, so a binding's own name is
// not a read of itself; a member or index target's object is an expression.
impl<'a> Visitor<'a> for Reads<'_> {
    fn visit_expression(&mut self, e: &'a Expression) {
        if let Expression::Value(Value::Binding(Binding::Variable(name))) = e {
            self.here.insert(name.name.clone());
        }
        self.walk_expression(e);
    }
    fn visit_statement(&mut self, s: &'a Statement) {
        if let Statement::Class { methods, .. } = s {
            for body in methods.iter().filter_map(|m| m.body.as_ref()) {
                let inner = Reads::of(body, self.keep, self.read_below);
                self.in_methods.extend(inner.here);
                self.in_methods.extend(inner.in_methods);
            }
        }
        self.walk_statement(s);
    }
}

fn strip(stmts: Vec<Statement>, reads: &Reads) -> Vec<Statement> {
    strip_list(stmts, reads).0
}

// A branch or loop body. One that holds a copy of a builtin and nothing else
// that stays keeps the copy: codegen leaves out an `if` with an empty body, and
// its condition may call something.
fn strip_nested(stmts: Vec<Statement>, reads: &Reads) -> Vec<Statement> {
    let (mut out, alias) = strip_list(stmts, reads);
    if out.is_empty() {
        out.extend(alias);
    }
    out
}

// What stays of `stmts`, and the last copy of a builtin dropped.
fn strip_list(stmts: Vec<Statement>, reads: &Reads) -> (Vec<Statement>, Option<Statement>) {
    let mut out = Vec::with_capacity(stmts.len());
    let mut alias = None;
    for stmt in stmts {
        // Recurse into nested blocks first.
        let stmt = recurse(stmt, reads);
        if let Statement::Let { name, value, .. }
        | Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(name)),
            value,
        } = &stmt
        {
            if is_dead_binding(name, value, reads) {
                continue;
            }
            if is_dead_builtin_alias(name, value, reads) {
                alias = Some(stmt);
                continue;
            }
        }
        out.push(stmt);
    }
    (out, alias)
}

fn is_dead_binding(name: &str, value: &Expression, reads: &Reads) -> bool {
    is_generic_temp(name)
        && !reads.temp(name)
        && !value.has_side_effects()
        // Only a trivial copy (`let tmp19 = tmp12`) is dropped. A data-carrying value
        // (an object or array literal, a string) is kept even when unread, so no
        // strings or structure are deleted from the output.
        && is_trivial_value(value)
}

// An unread copy of a builtin. A variable in an environment slot stays: a
// closure may read the slot under another name than this body gives it.
fn is_dead_builtin_alias(name: &Var, value: &Expression, reads: &Reads) -> bool {
    let builtin = match value {
        Expression::Member {
            object,
            property: PropertyKey::Ident(p),
            optional: false,
        } => match object.as_ref() {
            Expression::Value(Value::Global) => p,
            Expression::Value(Value::Binding(Binding::Variable(v))) if v == "globalThis" => p,
            _ => return false,
        },
        _ => return false,
    };
    is_standard_builtin(builtin) && name.slot.is_none() && !reads.alias(name)
}

// Globals every ECMAScript engine this bytecode ran on has, so loading one does
// nothing. A missing global throws when it is read, which rules out the host's
// (`fetch`, `window`) and the standard ones Hermes lacks or gained late
// (`SharedArrayBuffer`, `Intl`, `WeakRef`, `BigInt`, `Promise`): a dead load of
// one of those may be a feature test. Narrower than `is_builtin_global`.
fn is_standard_builtin(name: &str) -> bool {
    matches!(
        name,
        "Object"
            | "Function"
            | "Array"
            | "String"
            | "Number"
            | "Boolean"
            | "Symbol"
            | "Math"
            | "JSON"
            | "Date"
            | "RegExp"
            | "Reflect"
            | "Proxy"
            | "Map"
            | "Set"
            | "WeakMap"
            | "WeakSet"
            | "Error"
            | "TypeError"
            | "RangeError"
            | "ReferenceError"
            | "SyntaxError"
            | "URIError"
            | "EvalError"
            | "ArrayBuffer"
            | "DataView"
            | "Int8Array"
            | "Uint8Array"
            | "Uint8ClampedArray"
            | "Int16Array"
            | "Uint16Array"
            | "Int32Array"
            | "Uint32Array"
            | "Float32Array"
            | "Float64Array"
            | "parseInt"
            | "parseFloat"
            | "isNaN"
            | "isFinite"
            | "encodeURI"
            | "decodeURI"
            | "encodeURIComponent"
            | "decodeURIComponent"
    )
}

// A value that carries no data worth preserving: a copy of another binding or a
// scalar constant. Object/array literals, strings, and computed expressions hold
// data and are kept.
fn is_trivial_value(e: &Expression) -> bool {
    use crate::ir::Constant;
    match e {
        Expression::Value(Value::Binding(Binding::Variable(_)))
        | Expression::Value(Value::Binding(Binding::Register(_)))
        | Expression::Value(Value::Parameter(_))
        | Expression::Value(Value::This) => true,
        Expression::Value(Value::Constant(c)) => {
            !matches!(c, Constant::String(_) | Constant::BigInt(_))
        }
        Expression::Member { object, .. } => is_trivial_value(object),
        _ => false,
    }
}

fn recurse(stmt: Statement, reads: &Reads) -> Statement {
    match stmt {
        Statement::If {
            condition,
            then_body,
            else_body,
        } => Statement::If {
            condition,
            then_body: strip_nested(then_body, reads),
            else_body: strip_nested(else_body, reads),
        },
        Statement::While { condition, body } => Statement::While {
            condition,
            body: strip_nested(body, reads),
        },
        Statement::DoWhile { body, condition } => Statement::DoWhile {
            body: strip_nested(body, reads),
            condition,
        },
        Statement::For {
            init,
            condition,
            update,
            body,
        } => Statement::For {
            init,
            condition,
            update,
            body: strip_nested(body, reads),
        },
        Statement::ForIn {
            variable,
            object,
            body,
        } => Statement::ForIn {
            variable,
            object,
            body: strip_nested(body, reads),
        },
        Statement::ForOf {
            variable,
            iterable,
            body,
        } => Statement::ForOf {
            variable,
            iterable,
            body: strip_nested(body, reads),
        },
        Statement::Block(inner) => Statement::Block(strip_nested(inner, reads)),
        Statement::TryCatch {
            try_body,
            catch_body,
            finally_body,
            catch_param,
        } => Statement::TryCatch {
            try_body: strip_nested(try_body, reads),
            catch_body: strip_nested(catch_body, reads),
            finally_body: strip_nested(finally_body, reads),
            catch_param,
        },
        Statement::Switch {
            discriminant,
            cases,
            default,
        } => Statement::Switch {
            discriminant,
            cases: cases
                .into_iter()
                .map(|(c, body)| (c, strip_nested(body, reads)))
                .collect(),
            default: default.map(|d| strip_nested(d, reads)),
        },
        other => other,
    }
}

// Decompiler-generated register/temp names, safe to drop when unread. User or
// semantically recovered names (email, response, closure captures, ...) are left
// alone even if they appear unread, to avoid deleting meaningful declarations.
fn is_generic_temp(name: &str) -> bool {
    const PREFIXES: &[&str] = &["tmp", "num", "str", "val", "bool", "obj", "arr"];
    for p in PREFIXES {
        if let Some(rest) = name.strip_prefix(p) {
            if rest.is_empty() || rest.chars().all(|c| c.is_ascii_digit()) {
                return true;
            }
        }
    }
    // Bare register names `rN`.
    if let Some(rest) = name.strip_prefix('r') {
        if !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()) {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::VarKind;

    fn var(n: &str) -> Expression {
        Expression::Value(Value::Binding(Binding::Variable(n.into())))
    }

    #[test]
    fn drops_unread_pure_temp_copy() {
        // `let tmp19 = tmp12; f(tmp12);` -> tmp19 is never read, drop it.
        let stmts = vec![
            Statement::Let {
                name: "tmp19".into(),
                value: var("tmp12"),
                kind: VarKind::Let,
            },
            Statement::Expr(Expression::Call {
                callee: Box::new(var("f")),
                arguments: vec![var("tmp12")],
            }),
        ];
        let out = remove_dead_temp_bindings(stmts);
        assert_eq!(out.len(), 1);
        assert!(matches!(&out[0], Statement::Expr(Expression::Call { .. })));
    }

    #[test]
    fn keeps_read_temp() {
        let stmts = vec![
            Statement::Let {
                name: "tmp19".into(),
                value: var("tmp12"),
                kind: VarKind::Let,
            },
            Statement::Expr(Expression::Call {
                callee: Box::new(var("f")),
                arguments: vec![var("tmp19")],
            }),
        ];
        let out = remove_dead_temp_bindings(stmts);
        assert_eq!(out.len(), 2);
    }

    #[test]
    fn keeps_side_effecting_value() {
        // `let tmp1 = f();` unread but the call must run.
        let stmts = vec![Statement::Let {
            name: "tmp1".into(),
            value: Expression::Call {
                callee: Box::new(var("f")),
                arguments: vec![],
            },
            kind: VarKind::Let,
        }];
        let out = remove_dead_temp_bindings(stmts);
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn keeps_named_binding() {
        // A meaningful name is kept even if unread.
        let stmts = vec![Statement::Let {
            name: "email".into(),
            value: var("tmp1"),
            kind: VarKind::Const,
        }];
        let out = remove_dead_temp_bindings(stmts);
        assert_eq!(out.len(), 1);
    }

    fn builtin(name: &str) -> Expression {
        Expression::Member {
            object: Box::new(Expression::Value(Value::Global)),
            property: PropertyKey::Ident(name.into()),
            optional: false,
        }
    }

    fn load(name: &str, global: &str) -> Statement {
        Statement::Let {
            name: name.into(),
            value: builtin(global),
            kind: VarKind::Const,
        }
    }

    fn call(name: &str) -> Expression {
        Expression::Call {
            callee: Box::new(var(name)),
            arguments: vec![],
        }
    }

    #[test]
    fn drops_an_unread_copy_of_a_builtin() {
        let used = Statement::Expr(var("_Math"));
        let out = remove_dead_temp_bindings(vec![
            load("_Object", "Object"),
            load("_Math", "Math"),
            used.clone(),
        ]);
        assert_eq!(out, vec![load("_Math", "Math"), used]);
        // Reading one of these may throw, or run a getter of the host's.
        for global in ["fetch", "window", "document", "navigator", "Promise"] {
            let stmts = vec![load("tmp1", global)];
            assert_eq!(remove_dead_temp_bindings(stmts.clone()), stmts);
        }
    }

    #[test]
    fn keeps_a_copy_a_closure_may_read() {
        let stmts = vec![load("_Object", "Object")];
        let names = HashSet::from(["_Object".to_string()]);
        let none = HashSet::new();
        let strip = |stmts: &Vec<Statement>, keep, below| {
            remove_dead_temp_bindings_keeping(stmts.clone(), keep, below).len()
        };
        assert_eq!(strip(&stmts, &none, &names), 1);
        // A name only used below is a nested function's own.
        assert_eq!(strip(&stmts, &names, &none), 0);
        // In a slot, it may be read under another name.
        let Statement::Let {
            mut name,
            value,
            kind,
        } = load("_Object", "Object")
        else {
            unreachable!()
        };
        name.slot = Some(crate::ir::SlotRef { owner: 1, slot: 2 });
        assert_eq!(
            strip(&vec![Statement::Let { name, value, kind }], &none, &none),
            1
        );
    }

    #[test]
    fn keeps_a_copy_that_is_all_an_if_holds() {
        let holding = |then_body| Statement::If {
            condition: call("f"),
            then_body,
            else_body: vec![],
        };
        let only = vec![holding(vec![load("_Array", "Array")])];
        assert_eq!(remove_dead_temp_bindings(only.clone()), only);
        let stays = Statement::Expr(call("g"));
        let both = vec![holding(vec![load("_Array", "Array"), stays.clone()])];
        assert_eq!(remove_dead_temp_bindings(both), vec![holding(vec![stays])]);
    }
}
