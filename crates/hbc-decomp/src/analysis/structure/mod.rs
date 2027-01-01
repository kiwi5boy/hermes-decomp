mod conversion;
mod exceptions;
pub(crate) mod labels;
mod live;
mod loops;
mod recovery;

use crate::analysis::loops::LoopInfo;
use crate::ir::{BlockId, CfgExceptionHandler, Expression, Statement};
use std::collections::{BTreeMap, BTreeSet, HashSet};

thread_local! {
    static TRACED_FUNCTION: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
    static PROBING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    // Paths a counted probe found no form for (`probe_losses`).
    static LOSSES: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

impl Structure {
    // Every block printed somewhere in the tree.
    pub(crate) fn blocks(&self, out: &mut std::collections::HashSet<BlockId>) {
        match self {
            Structure::Block(id, _) => {
                out.insert(*id);
            }
            Structure::Sequence(items) => items.iter().for_each(|i| i.blocks(out)),
            Structure::If { then_, else_, .. } => {
                then_.blocks(out);
                else_.blocks(out);
            }
            Structure::While { body, .. } | Structure::DoWhile { body, .. } => body.blocks(out),
            Structure::For {
                init, update, body, ..
            } => {
                init.blocks(out);
                update.blocks(out);
                body.blocks(out);
            }
            Structure::Switch { cases, default, .. } => {
                cases.iter().for_each(|(_, c)| c.blocks(out));
                default.blocks(out);
            }
            Structure::TryCatch {
                try_body,
                catch_body,
                ..
            } => {
                try_body.blocks(out);
                catch_body.blocks(out);
            }
            Structure::Label(_, b) => b.blocks(out),
            Structure::Return(_) | Structure::Break(_) | Structure::Continue(_) => {}
        }
    }
}

// Structure recovery run to look at a shape, not to print it (a generator's
// `finally` copies compared before the lift): its lost blocks are no output's,
// so the trace that counts them leaves them out.
pub fn probe<T>(f: impl FnOnce() -> T) -> T {
    let was = PROBING.with(|p| p.replace(true));
    let out = f();
    PROBING.with(|p| p.set(was));
    out
}

pub(crate) fn probing() -> bool {
    PROBING.with(|p| p.get())
}

// A probe that also counts the paths it could not print: a jump to code already
// printed elsewhere, dropped where it stood. With any, the tree does something
// else than the CFG.
pub fn probe_losses<T>(f: impl FnOnce() -> T) -> (T, usize) {
    let was = LOSSES.with(|l| l.replace(Some(0)));
    let out = probe(f);
    let lost = LOSSES.with(|l| l.replace(was));
    (out, lost.unwrap_or(0))
}

pub(crate) fn counting_losses() -> bool {
    LOSSES.with(|l| l.get().is_some())
}

pub(crate) fn count_loss() {
    LOSSES.with(|l| l.set(l.get().map(|n| n + 1)));
}

// The function the `structure` trace's lines are about, while the guard lives.
// Functions are generated in parallel, so a marker line before a function's
// trace says nothing about the lines that follow it; each line names its own.
pub(crate) struct TracedFunction(Option<u32>);

impl TracedFunction {
    pub(crate) fn set(function: u32) -> Self {
        Self(TRACED_FUNCTION.with(|f| f.replace(Some(function))))
    }

    // A body that is not printed: its lines are `F?`, as the first pass's are.
    pub(crate) fn none() -> Self {
        Self(TRACED_FUNCTION.with(|f| f.replace(None)))
    }
}

impl Drop for TracedFunction {
    fn drop(&mut self) {
        TRACED_FUNCTION.with(|f| f.set(self.0));
    }
}

pub(crate) fn traced_function() -> String {
    TRACED_FUNCTION.with(|f| {
        f.get()
            .map(|id| format!("F{id}"))
            .unwrap_or_else(|| "F?".into())
    })
}

// Context passed through recursive structure recovery, avoiding 8-parameter functions.
pub(crate) struct RecoveryCtx<'a> {
    pub cfg: &'a crate::ir::CFG,
    pub loops: &'a [LoopInfo],
    pub visited: &'a mut HashSet<BlockId>,
    // Blocks already emitted somewhere, as opposed to merely marked visited
    // (a merge point or loop exit held back to be emitted after its region).
    pub emitted: &'a mut HashSet<BlockId>,
    // What falling off the end of the code being recovered reaches: the merge
    // of the innermost `if`, or None inside a loop or `try`, whose end goes
    // somewhere else.
    pub falls_to: Vec<Option<BlockId>>,
    // The block after each open `try`: an arm reaching it leaves the `try`.
    pub fences: Vec<BlockId>,
    // The block after each open `try`, with the `try`'s place in `falls_to`,
    // while its body and its catch are recovered (`lost_way`).
    pub try_exits: Vec<(usize, BlockId)>,
    // The place in `falls_to` of each `try` whose body is being recovered.
    pub try_frames: Vec<usize>,
    // The next register free for a copied block, once one has been copied.
    pub next_reg: std::cell::Cell<Option<u32>>,
    function_regs: &'a std::cell::OnceCell<recovery::FunctionRegs>,
    // try start -> the handlers whose range starts there, outermost first.
    pub try_starts: &'a BTreeMap<BlockId, Vec<&'a CfgExceptionHandler>>,
    // Catch block -> the code after a `try` with several ways out (`labels::ways_out`).
    pub after_try: &'a BTreeMap<BlockId, BlockId>,
    // Catch blocks of the tries being recovered: the next handler at a start
    // is the first one not open yet.
    pub open_tries: HashSet<BlockId>,
    pub raw_machine: bool,
    // Dominating block -> the endings printed after a labelled block around it,
    // outermost first (`labels.rs`).
    pub label_at: BTreeMap<BlockId, Vec<BlockId>>,
    // The endings whose labelled block is open, with its place on the loop stack.
    pub labels: Vec<(BlockId, usize)>,
    // The jumps printed as nothing.
    pub lost: Vec<LostWay>,
    // The blocks dropped where nothing reaches them (`labels::drop_unreached`).
    pub unreached: HashSet<BlockId>,
    // The held endings copied at a price (`labels::dear`).
    pub copies: Vec<BlockId>,
}

// A jump to `block` that had no structured form.
#[derive(Debug, Clone)]
pub(crate) struct LostWay {
    pub block: BlockId,
    // The block does something, and no fence stands for it.
    pub code: bool,
    pub why: String,
    pub emitted: bool,
}

#[derive(Debug, Clone)]
pub enum Structure {
    Block(BlockId, Vec<Statement>),
    Sequence(Vec<Structure>),
    If {
        condition: Expression,
        then_: Box<Structure>,
        else_: Box<Structure>,
    },
    While {
        condition: Expression,
        body: Box<Structure>,
    },
    DoWhile {
        body: Box<Structure>,
        condition: Expression,
    },
    For {
        init: Box<Structure>,
        condition: Expression,
        update: Box<Structure>,
        body: Box<Structure>,
    },
    Switch {
        discriminant: Expression,
        cases: Vec<(Expression, Structure)>,
        default: Box<Structure>,
    },
    TryCatch {
        try_body: Box<Structure>,
        catch_param: Option<String>,
        catch_body: Box<Structure>,
    },
    Return(Option<Expression>),
    Break(Option<String>),
    Continue(Option<String>),
    Label(String, Box<Structure>),
}

pub struct StructureAnalysis {
    pub root: Structure,
    pub loops: Vec<LoopInfo>,
    // The catch blocks of the `try`s with several ways out (`labels::ways_out`).
    pub split: Vec<BlockId>,
}

impl StructureAnalysis {
    pub fn analyze(cfg: &crate::ir::CFG) -> Self {
        Self::analyze_whole(cfg, &BTreeSet::new())
    }

    // The same with what follows the `try`s of these catch blocks printed inside them, on each
    // way out: where a `finally` was copied to all of those, that is where it folds from.
    pub fn analyze_whole(cfg: &crate::ir::CFG, whole: &BTreeSet<BlockId>) -> Self {
        recovery::analyze(cfg, whole)
    }
}

#[cfg(test)]
mod switch_tests {
    use super::StructureAnalysis;
    use crate::ir::{
        AssignTarget, BinaryOp, Binding, Constant, Expression, Statement, Terminator, Value, CFG,
    };

    fn var(n: &str) -> Expression {
        Expression::Value(Value::Binding(Binding::Variable(n.into())))
    }

    fn set(n: &str, value: Expression) -> Statement {
        Statement::Assign {
            target: AssignTarget::Binding(Binding::Variable(n.into())),
            value,
        }
    }

    fn text(stmts: &[Statement]) -> String {
        format!("{stmts:?}")
    }

    // `for (const t of tokens) switch (t) { case "a": ...; case "b": ...;
    // default: throw }`: the loop's header is the switch. It was dropped with
    // everything only the switch reaches, and the cases' shared tail (the
    // counter increment and the loop test) went to the first case alone.
    #[test]
    fn a_loop_whose_header_is_a_switch_keeps_its_cases_and_its_test() {
        let mut cfg = CFG::new();
        let header = cfg.create_block();
        let case_a = cfg.create_block();
        let case_b = cfg.create_block();
        let bad = cfg.create_block();
        let latch = cfg.create_block();
        let done = cfg.create_block();
        let entry = cfg.entry;
        cfg.get_mut(entry)
            .unwrap()
            .push(set("i", Expression::constant(Constant::Integer(0))));
        cfg.get_mut(entry)
            .unwrap()
            .set_terminator(Terminator::Jump(header));
        cfg.get_mut(header)
            .unwrap()
            .set_terminator(Terminator::Switch {
                value: var("t"),
                cases: vec![
                    (Expression::constant(Constant::String("a".into())), case_a),
                    (Expression::constant(Constant::String("b".into())), case_b),
                ],
                default: bad,
            });
        for (b, v) in [(case_a, "A"), (case_b, "B")] {
            cfg.get_mut(b)
                .unwrap()
                .push(set("s", Expression::constant(Constant::String(v.into()))));
            cfg.get_mut(b)
                .unwrap()
                .set_terminator(Terminator::Jump(latch));
        }
        cfg.get_mut(bad)
            .unwrap()
            .set_terminator(Terminator::Throw(Expression::constant(Constant::String(
                "bad".into(),
            ))));
        cfg.get_mut(latch).unwrap().push(set(
            "i",
            Expression::binary(
                BinaryOp::Add,
                var("i"),
                Expression::constant(Constant::Integer(1)),
            ),
        ));
        cfg.get_mut(latch)
            .unwrap()
            .set_terminator(Terminator::Branch {
                condition: Expression::binary(BinaryOp::Lt, var("i"), var("n")),
                true_target: header,
                false_target: done,
            });
        cfg.get_mut(done)
            .unwrap()
            .set_terminator(Terminator::Return(Some(var("s"))));

        let analysis = StructureAnalysis::analyze(&cfg);
        let stmts = analysis.root.to_statements(&cfg);
        let all = text(&stmts);
        assert!(
            all.contains("String(\"A\")") && all.contains("String(\"B\")"),
            "{all}"
        );
        assert!(all.contains("Throw"), "the default case is gone: {all}");
        // One increment, after the switch, not inside its first case.
        assert_eq!(all.matches("op: Add").count(), 1, "{all}");
        let Some(Statement::While { body, .. }) =
            stmts.iter().find(|s| matches!(s, Statement::While { .. }))
        else {
            panic!("no loop: {all}");
        };
        let switch_at = body
            .iter()
            .position(|s| matches!(s, Statement::Switch { .. }));
        let add_at = body
            .iter()
            .position(|s| text(std::slice::from_ref(s)).contains("op: Add"));
        assert!(
            switch_at < add_at,
            "the increment is not after the switch: {body:?}"
        );
        // The loop's test leaves the loop, not just the switch: by name, or
        // by returning.
        let Some(Statement::If { else_body, .. }) = body.last() else {
            panic!("the loop test is not last: {body:?}");
        };
        assert!(
            matches!(
                else_body.as_slice(),
                [Statement::Break(Some(_))] | [.., Statement::Return(_)]
            ),
            "the exit does not leave the loop: {else_body:?}"
        );
    }

    // `try { s = "T" } catch (e) { s = "C"; throw } finally { s = "F" }`:
    // the catch protects the body, the finally the body and the catch, and
    // both ranges start at the same block. Keyed one per start, the finally
    // replaced the catch and `s = "C"` was never emitted.
    #[test]
    fn a_catch_and_a_finally_on_one_body_both_print() {
        let mut cfg = CFG::new();
        let ok = cfg.create_block();
        let catch = cfg.create_block();
        let finally = cfg.create_block();
        let entry = cfg.entry;
        let s = |v: &str| set("s", Expression::constant(Constant::String(v.into())));
        cfg.get_mut(entry).unwrap().push(s("T"));
        cfg.get_mut(entry)
            .unwrap()
            .set_terminator(Terminator::Jump(ok));
        cfg.get_mut(ok)
            .unwrap()
            .set_terminator(Terminator::Return(Some(var("s"))));
        cfg.get_mut(catch).unwrap().push(s("C"));
        cfg.get_mut(catch)
            .unwrap()
            .set_terminator(Terminator::Throw(var("e")));
        cfg.get_mut(finally).unwrap().push(s("F"));
        cfg.get_mut(finally)
            .unwrap()
            .set_terminator(Terminator::Throw(var("f")));
        cfg.exception_handlers.push(crate::ir::CfgExceptionHandler {
            try_block_start: entry,
            catch_block: catch,
            try_blocks: vec![entry],
            exact_range: false,
        });
        cfg.exception_handlers.push(crate::ir::CfgExceptionHandler {
            try_block_start: entry,
            catch_block: finally,
            try_blocks: vec![entry, catch],
            exact_range: false,
        });

        let analysis = StructureAnalysis::analyze(&cfg);
        let all = text(&analysis.root.to_statements(&cfg));
        for v in ["T", "C", "F"] {
            assert!(
                all.contains(&format!("String(\"{v}\")")),
                "{v} is gone: {all}"
            );
        }
    }

    // Two nested counted loops as `hermesc -O` emits them: the outer header
    // resets the inner counter, the inner loop is one block branching to
    // itself, the outer latch branches back to the header, then the tail.
    #[test]
    fn nested_bottom_tested_loops_keep_the_reset_and_the_tail() {
        let mut cfg = CFG::new();
        let outer = cfg.create_block();
        let inner = cfg.create_block();
        let latch = cfg.create_block();
        let tail = cfg.create_block();
        let entry = cfg.entry;
        let s = |v: &str| set("s", Expression::constant(Constant::String(v.into())));
        cfg.get_mut(entry)
            .unwrap()
            .set_terminator(Terminator::Jump(outer));
        cfg.get_mut(outer).unwrap().push(s("O"));
        cfg.get_mut(outer)
            .unwrap()
            .set_terminator(Terminator::Jump(inner));
        cfg.get_mut(inner).unwrap().push(s("I"));
        cfg.get_mut(inner)
            .unwrap()
            .set_terminator(Terminator::Branch {
                condition: Expression::binary(BinaryOp::Lt, var("i"), var("n")),
                true_target: inner,
                false_target: latch,
            });
        cfg.get_mut(latch).unwrap().push(s("L"));
        cfg.get_mut(latch)
            .unwrap()
            .set_terminator(Terminator::Branch {
                condition: Expression::binary(BinaryOp::Lt, var("j"), var("n")),
                true_target: outer,
                false_target: tail,
            });
        cfg.get_mut(tail).unwrap().push(s("R"));
        cfg.get_mut(tail)
            .unwrap()
            .set_terminator(Terminator::Return(Some(var("s"))));

        let analysis = StructureAnalysis::analyze(&cfg);
        let all = text(&analysis.root.to_statements(&cfg));
        for v in ["O", "I", "L", "R"] {
            assert!(
                all.contains(&format!("String(\"{v}\")")),
                "{v} is gone: {all}"
            );
        }
    }
}
