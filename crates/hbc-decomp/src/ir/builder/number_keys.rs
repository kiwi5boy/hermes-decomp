//! The stores by value whose key is a whole number.
//!
//! `o[0] = v` is `LoadConstZero k; PutByVal o, k, v`. With the constant in the
//! key's place that reads as a store to slot 0 of the literal's shape, which HBC 98
//! fills one with: `o = { a: null }; o[0] = 7` printed as `o.a = 7`. Only the
//! instruction tells the two apart.

use super::jump_analysis::explicit_targets;
use crate::file::ExceptionHandler;
use crate::opcode::OperandValue;
use crate::{BytecodeFile, BytecodeFormat, Instruction};
use std::collections::{BTreeMap, HashMap};

// The registers that hold a known whole number.
type Held = HashMap<u32, u32>;

// The key of each such store, by its offset.
pub(super) fn find<B>(
    instructions: &[Instruction],
    format: &BytecodeFormat,
    file: &BytecodeFile,
    handlers: &[ExceptionHandler],
    block_starts: &BTreeMap<u32, B>,
    func_bytecode_offset: u32,
) -> HashMap<u32, u32> {
    let name = |inst: &Instruction| {
        format
            .definitions
            .get(inst.opcode as usize)
            .map_or("", |d| d.name.as_str())
    };
    let mut out = HashMap::new();
    if !(instructions.iter()).any(|inst| key_operand(name(inst)).is_some()) {
        return out;
    }
    // What the registers hold where each block starts: a number only if every way
    // there agrees on it. hermesc loads a constant far above its use, in a register
    // other values have elsewhere.
    let at = |offset: u32| {
        instructions
            .binary_search_by_key(&offset, |i| i.offset)
            .ok()
    };
    let mut entry: HashMap<usize, Held> = HashMap::from([(0, Held::new())]);
    let mut open = vec![0];
    let mut starts = block_starts.keys().filter_map(|&b| at(b));
    // A block nothing above goes to (where a generator goes on) starts with nothing known.
    while let Some(start) = (open.pop()).or_else(|| {
        let start = starts.find(|i| !entry.contains_key(i))?;
        entry.insert(start, Held::new());
        Some(start)
    }) {
        let mut held = entry[&start].clone();
        let mut next: Vec<(usize, Held)> = Vec::new();
        for (i, inst) in instructions.iter().enumerate().skip(start) {
            if i > start && block_starts.contains_key(&inst.offset) {
                next.push((i, held));
                break;
            }
            // Any instruction of a `try` may be the one that throws.
            let tries = (handlers.iter()).filter(|h| (h.start..h.end).contains(&inst.offset));
            next.extend(tries.filter_map(|h| Some((at(h.target)?, held.clone()))));
            step(name(inst), inst, &mut held);
            let to = explicit_targets(inst, format, file, func_bytecode_offset);
            next.extend(to.into_iter().filter_map(at).map(|to| (to, held.clone())));
            if ends(name(inst)) {
                break;
            }
        }
        for (to, held) in next {
            match entry.get_mut(&to) {
                None => {
                    entry.insert(to, held);
                    open.push(to);
                }
                Some(before) => {
                    let had = before.len();
                    before.retain(|r, n| held.get(r) == Some(n));
                    if before.len() < had {
                        open.push(to);
                    }
                }
            }
        }
    }
    let mut held = Held::new();
    for (i, inst) in instructions.iter().enumerate() {
        if i == 0 || block_starts.contains_key(&inst.offset) {
            held = entry.get(&i).cloned().unwrap_or_default();
        }
        let key = key_operand(name(inst)).and_then(|k| inst.operands.get(k)?.value.as_u32());
        if let Some(n) = key.and_then(|r| held.get(&r)) {
            out.insert(inst.offset, *n);
        }
        step(name(inst), inst, &mut held);
    }
    out
}

fn step(name: &str, inst: &Instruction, held: &mut Held) {
    let number = match name {
        "Mov" | "MovLong" => (inst.operands.get(1))
            .and_then(|o| o.value.as_u32())
            .and_then(|r| held.get(&r).copied()),
        _ => number_loaded(name, inst),
    };
    for r in super::env_values::written(name, inst) {
        match number {
            Some(n) => held.insert(r, n),
            None => held.remove(&r),
        };
    }
}

// Whether the next instruction does not follow this one.
fn ends(name: &str) -> bool {
    matches!(name, "Jmp" | "JmpLong" | "Ret" | "Throw")
        || matches!(name, "SwitchImm" | "UIntSwitchImm" | "StringSwitchImm")
}

// Which operand of a store by value is its key: `PutByVal o, k, v`, but
// `DefineOwnByVal o, v, k, enumerable`.
fn key_operand(name: &str) -> Option<usize> {
    match name {
        "PutByVal" | "PutByValLoose" | "PutByValStrict" => Some(1),
        "PutOwnByVal" | "DefineOwnByVal" => Some(2),
        _ => None,
    }
}

// The whole number the instruction loads, if that is what it does.
fn number_loaded(name: &str, inst: &Instruction) -> Option<u32> {
    match name {
        "LoadConstZero" => Some(0),
        "LoadConstUInt8" | "LoadConstInt" => match inst.operands.get(1)?.value {
            OperandValue::I32(n) => u32::try_from(n).ok(),
            ref v => v.as_u32(),
        },
        _ => None,
    }
}
