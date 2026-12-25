use super::CFG;
use crate::ir::Terminator;

// Text for a DOT quoted string: `\` starts an escape there (`\l`, `\n`), so one
// in the text is doubled, first, or it would double the ones added for quotes.
fn escape(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"")
}

pub fn generate_dot(cfg: &CFG, function_name: &str) -> String {
    let mut out = String::new();
    out.push_str("digraph CFG {\n");
    out.push_str("  node [shape=box, fontname=\"Courier\", style=filled, fillcolor=white];\n");
    out.push_str(&format!("  label=\"{}\";\n", escape(function_name)));
    out.push_str("  labelloc=\"t\";\n");

    for (id, block) in cfg.blocks_with_ids() {
        let mut label = String::new();
        label.push_str(&format!("B{}\\l", id.0));
        label.push_str("----------------\\l");

        for stmt in &block.statements {
            let s = escape(&stmt.to_string());
            label.push_str(&format!("{s}\\l"));
        }

        let term_str = escape(&block.terminator.to_string());
        label.push_str(&format!("{term_str}\\l"));

        out.push_str(&format!("  {} [label=\"{}\"];\n", id.0, label));
    }

    for (id, block) in cfg.blocks_with_ids() {
        match &block.terminator {
            Terminator::Jump(target) => {
                out.push_str(&format!("  {} -> {};\n", id.0, target.0));
            }
            Terminator::Branch {
                true_target,
                false_target,
                ..
            } => {
                out.push_str(&format!(
                    "  {} -> {} [label=\"true\", color=green];\n",
                    id.0, true_target.0
                ));
                out.push_str(&format!(
                    "  {} -> {} [label=\"false\", color=red];\n",
                    id.0, false_target.0
                ));
            }
            Terminator::Switch { cases, default, .. } => {
                for (val, target) in cases {
                    out.push_str(&format!(
                        "  {} -> {} [label=\"{}\"];\n",
                        id.0,
                        target.0,
                        escape(&val.to_string())
                    ));
                }
                out.push_str(&format!(
                    "  {} -> {} [label=\"default\"];\n",
                    id.0, default.0
                ));
            }
            Terminator::Return(_) | Terminator::Throw(_) => {}
            Terminator::None => {}
        }
    }

    out.push_str("}\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{Constant, Expression, Statement, Value};

    // The text of every quoted string in `dot`, read as DOT reads it: `\"` does
    // not end one. `None` when one is left open.
    fn quoted(dot: &str) -> Option<Vec<String>> {
        let mut out = Vec::new();
        let mut open: Option<String> = None;
        let mut chars = dot.chars();
        while let Some(c) = chars.next() {
            match (&mut open, c) {
                (Some(s), '\\') => {
                    s.push('\\');
                    s.push(chars.next()?);
                }
                (Some(_), '"') => out.extend(open.take()),
                (Some(s), c) => s.push(c),
                (None, '"') => open = Some(String::new()),
                (None, _) => {}
            }
        }
        open.is_none().then_some(out)
    }

    #[test]
    fn backslashes_and_quotes_in_labels_are_escaped() {
        let text = |s: &str| Expression::Value(Value::Constant(Constant::String(s.into())));
        let mut cfg = CFG::new();
        let entry = cfg.entry_block_mut();
        entry.push(Statement::Comment(r#"a\"b\"#.into()));
        entry.set_terminator(Terminator::Return(Some(text(r"c:\new\"))));
        let dot = generate_dot(&cfg, r#"f\"g\"#);
        let labels = quoted(&dot).expect("every string is closed");
        assert!(labels.contains(&r#"f\\\"g\\"#.to_string()), "{dot}");
        // The node's label holds both, escaped, each line ended by `\l`.
        let node = labels.iter().find(|l| l.starts_with("B0")).unwrap();
        assert!(node.contains(r#"// a\\\"b\\\l"#), "{node}");
        let shown = Terminator::Return(Some(text(r"c:\new\"))).to_string();
        assert!(node.ends_with(&format!("{}\\l", escape(&shown))), "{node}");
    }
}
