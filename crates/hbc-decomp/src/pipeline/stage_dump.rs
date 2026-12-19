// The stage dump: one function's IR at every per-function stage, to find the
// pass that changes something.
//
//     HD_STAGE_DUMP=8642            hermes-decomp decompile app.hbc --no-cache -o out.js
//     HD_STAGE_DUMP=8642,30726      (several functions)
//     HD_STAGE_DUMP_DIR=some/dir    (one file per function; stderr otherwise)
//     HD_STAGE_DUMP_DEBUG=1         (each leaf statement's `Debug` too)
//
// Each section is the IR as it stands at a checkpoint, `before F7` being what
// F6 produced; the whole-program run adds its W checkpoints (`after W13`). The printer is the IR's own `Display` for each leaf statement,
// with the bodies of compound statements written out (that `Display` shows them
// as `{ ... }`); it is not codegen, which tidies on the way out, so registers,
// slot fills and dead stores show as they are. A cached function's IR is not
// rebuilt: measure with `--no-cache`. Generated in parallel, the sections of
// several functions interleave on stderr; the directory keeps them apart.

use crate::ir::Statement;
use std::collections::HashSet;
use std::fmt::Write as _;
use std::sync::OnceLock;

fn wanted() -> &'static HashSet<u32> {
    static WANTED: OnceLock<HashSet<u32>> = OnceLock::new();
    WANTED.get_or_init(|| {
        std::env::var("HD_STAGE_DUMP")
            .map(|v| v.split(',').filter_map(|f| f.trim().parse().ok()).collect())
            .unwrap_or_default()
    })
}

// The wanted functions of the whole program at a W checkpoint (`after W13`).
pub(crate) fn dump_all(tag: &str, all_ir: &std::collections::BTreeMap<u32, Vec<Statement>>) {
    for f in wanted() {
        if let Some(statements) = all_ir.get(f) {
            dump(Some(*f), tag, statements);
        }
    }
}

// Writes `statements` under `tag` when the function being generated is wanted.
pub(crate) fn dump(function: Option<u32>, tag: &str, statements: &[Statement]) {
    let Some(f) = function.filter(|f| wanted().contains(f)) else {
        return;
    };
    let mut text = format!("=== F{f} {tag}\n");
    text.push_str(&render(statements));
    match std::env::var_os("HD_STAGE_DUMP_DIR") {
        Some(dir) => {
            let path = std::path::Path::new(&dir).join(format!("F{f}.stages.txt"));
            let written = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
                .and_then(|mut file| std::io::Write::write_all(&mut file, text.as_bytes()));
            if let Err(e) = written {
                log::warn!("stage dump: {}: {e}", path.display());
            }
        }
        None => eprint!("{text}"),
    }
}

pub(crate) fn render(statements: &[Statement]) -> String {
    let mut text = String::new();
    write_list(&mut text, statements, 0);
    text
}

fn write_list(out: &mut String, statements: &[Statement], depth: usize) {
    for s in statements {
        write_statement(out, s, depth);
    }
}

fn line(out: &mut String, depth: usize, text: &str) {
    let _ = writeln!(out, "{}{text}", "  ".repeat(depth));
}

fn block(out: &mut String, depth: usize, head: &str, body: &[Statement]) {
    line(out, depth, &format!("{head} {{"));
    write_list(out, body, depth + 1);
}

fn write_statement(out: &mut String, s: &Statement, depth: usize) {
    match s {
        Statement::If {
            condition,
            then_body,
            else_body,
        } => {
            block(out, depth, &format!("if ({condition})"), then_body);
            if !else_body.is_empty() {
                block(out, depth, "} else", else_body);
            }
            line(out, depth, "}");
        }
        Statement::While { condition, body } => {
            block(out, depth, &format!("while ({condition})"), body);
            line(out, depth, "}");
        }
        Statement::DoWhile { body, condition } => {
            block(out, depth, "do", body);
            line(out, depth, &format!("}} while ({condition});"));
        }
        Statement::For {
            init,
            condition,
            update,
            body,
        } => {
            let part = |s: &Option<Box<Statement>>| {
                s.as_ref()
                    .map(|s| s.to_string().trim_end_matches(';').to_string())
                    .unwrap_or_default()
            };
            let cond = condition
                .as_ref()
                .map(|c| c.to_string())
                .unwrap_or_default();
            let head = format!("for ({}; {cond}; {})", part(init), part(update));
            block(out, depth, &head, body);
            line(out, depth, "}");
        }
        Statement::ForOf {
            variable,
            iterable,
            body,
        } => {
            block(out, depth, &format!("for ({variable} of {iterable})"), body);
            line(out, depth, "}");
        }
        Statement::ForIn {
            variable,
            object,
            body,
        } => {
            block(out, depth, &format!("for ({variable} in {object})"), body);
            line(out, depth, "}");
        }
        Statement::TryCatch {
            try_body,
            catch_param,
            catch_body,
            finally_body,
        } => {
            block(out, depth, "try", try_body);
            let param = catch_param.as_deref().map(|p| format!(" ({p})"));
            block(
                out,
                depth,
                &format!("}} catch{}", param.unwrap_or_default()),
                catch_body,
            );
            if !finally_body.is_empty() {
                block(out, depth, "} finally", finally_body);
            }
            line(out, depth, "}");
        }
        Statement::Switch {
            discriminant,
            cases,
            default,
        } => {
            line(out, depth, &format!("switch ({discriminant}) {{"));
            for (test, body) in cases {
                line(out, depth + 1, &format!("case {test}:"));
                write_list(out, body, depth + 2);
            }
            if let Some(body) = default {
                line(out, depth + 1, "default:");
                write_list(out, body, depth + 2);
            }
            line(out, depth, "}");
        }
        Statement::Block(body) => {
            block(out, depth, "", body);
            line(out, depth, "}");
        }
        other => {
            for l in other.to_string().lines() {
                line(out, depth, l);
            }
            // With `HD_STAGE_DUMP_DEBUG`, each leaf statement's `Debug` as
            // well: which slot a variable is, which local it came from.
            if std::env::var_os("HD_STAGE_DUMP_DEBUG").is_some() {
                line(out, depth, &format!("  // {other:?}"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{AssignTarget, Binding, Constant, Expression, Value};

    #[test]
    fn nested_bodies_are_written_out() {
        let set = |r: u32| Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(r)),
            value: Expression::Value(Value::Constant(Constant::Undefined)),
        };
        let text = render(&[Statement::If {
            condition: Expression::Value(Value::Binding(Binding::Register(3))),
            then_body: vec![set(1)],
            else_body: vec![set(2)],
        }]);
        assert!(text.contains("  r1 = undefined;"), "{text}");
        assert!(text.contains("} else {\n  r2 = undefined;"), "{text}");
    }
}
