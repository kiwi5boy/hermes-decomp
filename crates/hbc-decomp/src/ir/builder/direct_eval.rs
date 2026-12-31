//! `eval(code)` on HBC >= 97.
//!
//! hermesc asks first whether `eval` is still the builtin (`genCallEvalExpr`):
//!
//! ```text
//!     GetBuiltinClosure b, eval
//!     JStrictEqual L, f, b
//!     Call2 d, f, undefined, code
//!     Jmp E
//! L:  DirectEval d, code
//! E:
//! ```
//!
//! Both ways are the one call the source had. The ordinary one has every argument, so it
//! is the one that stays, of `eval` by name.

use super::jump_analysis::explicit_targets;
use super::known_new::first_use;
use crate::file::ExceptionHandler;
use crate::ir::{Expression, Statement, Value, Var};
use crate::opcode::OperandValue;
use crate::{BytecodeFile, BytecodeFormat, Instruction};
use std::collections::HashSet;

pub(super) struct DirectEvals {
    // The instructions without the tests and without the ways they choose.
    pub instructions: Vec<Instruction>,
    // The calls left, by offset.
    pub calls: HashSet<u32>,
    // The reads of `eval` that only the tests and those calls used.
    pub unread: HashSet<u32>,
}

impl DirectEvals {
    // The call, of `eval` by name; nothing for a read no longer used.
    pub fn apply(&self, offset: u32, stmt: &mut Statement) {
        if self.unread.contains(&offset) {
            *stmt = Statement::Block(Vec::new());
        } else if self.calls.contains(&offset) {
            if let Statement::Assign {
                value: Expression::Call { callee, .. },
                ..
            } = stmt
            {
                **callee = eval_by_name();
            }
        }
    }
}

pub(super) fn find(
    insts: &[Instruction],
    format: &BytecodeFormat,
    file: &BytecodeFile,
    handlers: &[ExceptionHandler],
    func_bytecode_offset: u32,
    frame_size: u32,
) -> Option<DirectEvals> {
    let name = |inst: &Instruction| {
        format
            .definitions
            .get(inst.opcode as usize)
            .map_or("", |d| d.name.as_str())
    };
    if !insts.iter().any(|i| name(i) == "DirectEval") {
        return None;
    }
    let targets = |inst: &Instruction| explicit_targets(inst, format, file, func_bytecode_offset);
    let mut calls = HashSet::new();
    let mut tested: HashSet<u32> = HashSet::new();
    let mut dropped: HashSet<u32> = HashSet::new();
    for (i, inst) in insts.iter().enumerate() {
        let Some(found) = test_at(insts, i, &name) else {
            continue;
        };
        // A `try` that starts or ends in between would lose its edge.
        let inside = |offset: u32| offset > inst.offset && offset < found.end;
        if (handlers.iter()).any(|h| inside(h.start) || inside(h.end) || inside(h.target)) {
            continue;
        }
        // Nothing else may come in at what goes.
        let gone = |offset: u32| offset > found.call && offset < found.end;
        let entered = insts.iter().enumerate().any(|(k, other)| {
            k != i
                && !gone(other.offset)
                && (targets(other).iter()).any(|&t| t >= inst.offset && t < found.end)
        });
        if entered {
            continue;
        }
        calls.insert(found.call);
        tested.extend(found.registers);
        dropped.insert(inst.offset);
        dropped.extend(
            (insts.iter().map(|x| x.offset))
                .filter(|&o| gone(o) && (o != found.jump || found.falls_through)),
        );
    }
    if calls.is_empty() {
        return None;
    }
    let mut instructions: Vec<Instruction> = (insts.iter())
        .filter(|x| !dropped.contains(&x.offset))
        .cloned()
        .collect();
    for call in instructions
        .iter_mut()
        .filter(|x| calls.contains(&x.offset))
    {
        // Called by name, it reads no register.
        call.operands[1].value = OperandValue::U32(u32::MAX);
    }
    let reads_eval = |inst: &Instruction| match name(inst) {
        "GetBuiltinClosure" => true,
        "TryGetById" | "TryGetByIdLong" => {
            let key = inst.operands.get(3).and_then(|o| o.value.as_u32());
            key.and_then(|k| file.string_at(k))
                .is_some_and(|s| s.value == "eval")
        }
        _ => false,
    };
    let unread = (instructions.iter())
        .filter(|x| reads_eval(x))
        .filter_map(|x| Some((x.offset, x.operands.first()?.value.as_u32()?)))
        .filter(|(at, r)| {
            let holders = HashSet::from([*r]);
            tested.contains(r)
                && first_use(&instructions, &name, targets, *at, holders, frame_size).is_none()
        })
        .map(|(at, _)| at)
        .collect();
    Some(DirectEvals {
        instructions,
        calls,
        unread,
    })
}

struct Test {
    call: u32,
    // The jump after the call, over the other way.
    jump: u32,
    // Where the other way's code ends.
    end: u32,
    // Both ways meet right there.
    falls_through: bool,
    // What the test compares: `eval` as it is now, and the builtin.
    registers: [u32; 2],
}

fn test_at<'a>(
    insts: &'a [Instruction],
    at: usize,
    name: &impl Fn(&'a Instruction) -> &'a str,
) -> Option<Test> {
    let reg = |inst: &Instruction, k: usize| inst.operands.get(k).and_then(|o| o.value.as_u32());
    let test = &insts[at];
    if !matches!(name(test), "JStrictEqual" | "JStrictEqualLong") {
        return None;
    }
    let (callee, builtin) = (reg(test, 1)?, reg(test, 2)?);
    let from_table =
        |x: &'a Instruction| name(x) == "GetBuiltinClosure" && reg(x, 0) == Some(builtin);
    if !insts[..at].iter().any(from_table) {
        return None;
    }
    let puts_argument = |x: &'a Instruction| {
        let n = name(x);
        n.starts_with("LoadConst") || n.starts_with("LoadParam") || n == "Mov" || n == "MovLong"
    };
    let call = at + 1 + insts[at + 1..].iter().position(|x| !puts_argument(x))?;
    let is_call = matches!(
        name(&insts[call]),
        "Call" | "CallLong" | "Call1" | "Call2" | "Call3" | "Call4"
    );
    let jump = insts.get(call + 1)?;
    if !is_call || reg(&insts[call], 1) != Some(callee) {
        return None;
    }
    let meet = target(jump, name).filter(|_| matches!(name(jump), "Jmp" | "JmpLong"))?;
    let first = insts.get(call + 2)?;
    if target(test, name) != Some(first.offset) {
        return None;
    }
    let direct = call + 2 + insts[call + 2..].iter().position(|x| !puts_argument(x))?;
    if name(&insts[direct]) != "DirectEval" {
        return None;
    }
    let next = insts.get(direct + 1)?;
    let falls_through = next.offset == meet;
    let end = if falls_through {
        meet
    } else {
        let jumps = matches!(name(next), "Jmp" | "JmpLong") && target(next, name) == Some(meet);
        jumps.then(|| next.offset.wrapping_add(next.length))?
    };
    Some(Test {
        call: insts[call].offset,
        jump: jump.offset,
        end,
        falls_through,
        registers: [callee, builtin],
    })
}

// Where a jump goes.
fn target<'a>(inst: &'a Instruction, name: &impl Fn(&'a Instruction) -> &'a str) -> Option<u32> {
    name(inst)
        .starts_with('J')
        .then(|| inst.operands.first()?.value.as_i32())
        .flatten()
        .map(|by| inst.offset.wrapping_add_signed(by))
}

pub(super) fn eval_by_name() -> Expression {
    Expression::Value(Value::Binding(crate::ir::Binding::Variable(Var::free(
        "eval",
    ))))
}
