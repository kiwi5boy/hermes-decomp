//! Cross-references: which instructions read a string, which create or call a
//! function.
//!
//! A string is read in more ways than through an instruction operand. From HBC
//! 97 on, most UI literals never appear as an operand at all: object literals
//! are built whole by `NewObjectWithBuffer*` from the object shape table (keys)
//! and the literal value buffer (values), array literals by
//! `NewArrayWithBuffer*`, and a `switch` on strings by `StringSwitchImm`, whose
//! case table sits inline in the bytecode. Each of those is a reader here, and
//! each hit says which way it reads (`XrefVia`), so "nothing else reads this
//! entry" can be answered from this listing alone.

use std::collections::HashSet;

use crate::file::{BytecodeFile, Instruction};
use crate::io::ByteReader;
use crate::opcode::{BytecodeFormat, OperandType};

/// How an instruction (or function header) refers to its target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum XrefVia {
    /// A string-id operand of the instruction itself.
    Operand,
    /// A key of an object literal built from the shape table / key buffer.
    ObjectKey,
    /// A value of an object literal built from the literal value buffer.
    ObjectValue,
    /// An element of an array literal built from the array buffer.
    ArrayElement,
    /// A case label in a `StringSwitchImm` table.
    SwitchCase,
    /// The function's own name in its header (`offset` is 0).
    FunctionName,
    /// The function operand of a closure, generator or class creation.
    Creates,
    /// The function operand of `CallDirect`.
    CallsDirect,
}

impl XrefVia {
    pub fn as_str(self) -> &'static str {
        match self {
            XrefVia::Operand => "operand",
            XrefVia::ObjectKey => "object-key",
            XrefVia::ObjectValue => "object-value",
            XrefVia::ArrayElement => "array-element",
            XrefVia::SwitchCase => "switch-case",
            XrefVia::FunctionName => "function-name",
            XrefVia::Creates => "creates",
            XrefVia::CallsDirect => "calls-direct",
        }
    }
}

#[derive(Debug, Clone)]
pub struct XrefResult {
    pub function_id: u32,
    pub offset: u32,
    pub opcode: String,
    pub via: XrefVia,
    /// For a string xref, the string-table id that was read.
    pub string_id: Option<u32>,
}

/// How a string query selects string-table entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StringMatch {
    /// Case-insensitive substring (the historical behaviour).
    Substring,
    /// The entry equals the query exactly, case included.
    Exact,
}

/// String-table ids whose text matches `query`.
pub fn matching_string_ids(file: &BytecodeFile, query: &str, mode: StringMatch) -> Vec<u32> {
    let query_lower = query.to_lowercase();
    (0..file.header.string_count)
        .filter(|&id| {
            file.string_at(id).is_some_and(|s| match mode {
                StringMatch::Exact => s.value == query,
                StringMatch::Substring => s.value.to_lowercase().contains(&query_lower),
            })
        })
        .collect()
}

/// Every reader of any string whose text contains `query` (case-insensitive).
pub fn find_string_xrefs(
    file: &BytecodeFile,
    format: &BytecodeFormat,
    query: &str,
) -> Vec<XrefResult> {
    find_string_xrefs_matching(file, format, query, StringMatch::Substring)
}

/// Every reader of any string `query` selects under `mode`.
pub fn find_string_xrefs_matching(
    file: &BytecodeFile,
    format: &BytecodeFormat,
    query: &str,
    mode: StringMatch,
) -> Vec<XrefResult> {
    let ids: HashSet<u32> = matching_string_ids(file, query, mode).into_iter().collect();
    find_string_id_readers(file, format, &ids)
}

/// Every reader of the given string ids: instruction operands, object-literal
/// keys and values, array-literal elements, `StringSwitchImm` case labels and
/// function names.
pub fn find_string_id_readers(
    file: &BytecodeFile,
    format: &BytecodeFormat,
    ids: &HashSet<u32>,
) -> Vec<XrefResult> {
    let mut results = Vec::new();
    if ids.is_empty() {
        return results;
    }

    for (i, header) in file.function_headers.iter().enumerate() {
        let function_id = i as u32;
        // An anonymous function's header names the empty string; that is not a
        // reference to it.
        let name_id = header.function_name();
        let named = file.string_at(name_id).is_some_and(|e| !e.value.is_empty());
        if named && ids.contains(&name_id) {
            results.push(XrefResult {
                function_id,
                offset: 0,
                opcode: String::new(),
                via: XrefVia::FunctionName,
                string_id: Some(name_id),
            });
        }
        let Ok(instructions) = file.decode_function_instructions(format, function_id) else {
            continue;
        };
        let func_start = header.offset().saturating_sub(file.instruction_offset);
        for insn in &instructions {
            let name = opcode_name(format, insn);
            let mut push = |via: XrefVia, id: u32| {
                results.push(XrefResult {
                    function_id,
                    offset: insn.offset,
                    opcode: name.clone(),
                    via,
                    string_id: Some(id),
                });
            };
            for id in operand_string_ids(insn) {
                if ids.contains(&id) {
                    push(XrefVia::Operand, id);
                }
            }
            for (via, id) in literal_string_ids(file, &name, insn) {
                if ids.contains(&id) {
                    push(via, id);
                }
            }
            if name == "StringSwitchImm" {
                for id in string_switch_case_ids(file, insn, func_start) {
                    if ids.contains(&id) {
                        push(XrefVia::SwitchCase, id);
                    }
                }
            }
        }
    }

    results
}

/// Every instruction that creates `target_func_id` (closure, generator, async
/// closure, class) or calls it directly.
pub fn find_function_refs(
    file: &BytecodeFile,
    format: &BytecodeFormat,
    target_func_id: u32,
) -> Vec<XrefResult> {
    let mut results = Vec::new();

    for (i, _header) in file.function_headers.iter().enumerate() {
        let function_id = i as u32;
        let Ok(instructions) = file.decode_function_instructions(format, function_id) else {
            continue;
        };
        for insn in &instructions {
            let name = opcode_name(format, insn);
            let Some(via) = function_operand_role(&name) else {
                continue;
            };
            if insn.operands.last().and_then(|o| o.value.as_u32()) == Some(target_func_id) {
                results.push(XrefResult {
                    function_id,
                    offset: insn.offset,
                    opcode: name,
                    via,
                    string_id: None,
                });
            }
        }
    }

    results
}

fn opcode_name(format: &BytecodeFormat, insn: &Instruction) -> String {
    format
        .definitions
        .get(insn.opcode as usize)
        .map(|d| d.name.clone())
        .unwrap_or_else(|| format!("op{}", insn.opcode))
}

// Opcodes whose last operand is a function id, and what they do with it. Every
// one of them (HBC 76 through 99) carries the function as its final operand.
fn function_operand_role(name: &str) -> Option<XrefVia> {
    match name {
        "CreateClosure"
        | "CreateClosureLongIndex"
        | "CreateAsyncClosure"
        | "CreateAsyncClosureLongIndex"
        | "CreateGeneratorClosure"
        | "CreateGeneratorClosureLongIndex"
        | "CreateGenerator"
        | "CreateGeneratorLongIndex"
        | "CreateBaseClass"
        | "CreateBaseClassLongIndex"
        | "CreateDerivedClass"
        | "CreateDerivedClassLongIndex" => Some(XrefVia::Creates),
        "CallDirect" | "CallDirectLongIndex" => Some(XrefVia::CallsDirect),
        _ => None,
    }
}

fn operand_string_ids(insn: &Instruction) -> impl Iterator<Item = u32> + '_ {
    insn.operands.iter().filter_map(|operand| match operand.ty {
        OperandType::UInt8S | OperandType::UInt16S | OperandType::UInt32S => operand.value.as_u32(),
        _ => None,
    })
}

fn op(insn: &Instruction, i: usize) -> Option<u32> {
    insn.operands.get(i)?.value.as_u32()
}

// The string ids an object- or array-literal instruction pulls out of the
// literal buffers, each with the role it plays in the literal. Operand layouts:
//   NewObjectWithBuffer[Long], HBC <= 96: dst, prealloc, numProps, keyIdx, valIdx
//   NewObjectWithBuffer[Long], HBC >= 97: dst, shapeId, valOffset
//   NewObjectWithBufferAndParent:         dst, parent, shapeId, valOffset
//   NewTypedObjectWithBuffer:             dst, parent, shapeId, valOffset, flags
//   NewArrayWithBuffer[Long]:             dst, prealloc, numElems, offset
fn literal_string_ids(file: &BytecodeFile, name: &str, insn: &Instruction) -> Vec<(XrefVia, u32)> {
    let object = |key_off: u32, val_off: u32, n: u32| {
        let keys = file.key_buffer_string_ids(key_off, n).unwrap_or_default();
        let vals = file.value_buffer_string_ids(val_off, n).unwrap_or_default();
        keys.into_iter()
            .flatten()
            .map(|id| (XrefVia::ObjectKey, id))
            .chain(
                vals.into_iter()
                    .flatten()
                    .map(|id| (XrefVia::ObjectValue, id)),
            )
            .collect::<Vec<_>>()
    };
    let shaped = |shape_op: usize, val_op: usize| -> Option<Vec<(XrefVia, u32)>> {
        let shape = file.shape_at(op(insn, shape_op)?)?;
        Some(object(
            shape.key_buffer_offset,
            op(insn, val_op)?,
            shape.num_props,
        ))
    };
    let found = match name {
        "NewObjectWithBuffer" | "NewObjectWithBufferLong" if insn.operands.len() >= 5 => {
            Some(object(
                op(insn, 3).unwrap_or(0),
                op(insn, 4).unwrap_or(0),
                op(insn, 2).unwrap_or(0),
            ))
        }
        "NewObjectWithBuffer" | "NewObjectWithBufferLong" => shaped(1, 2),
        "NewObjectWithBufferAndParent" | "NewTypedObjectWithBuffer" => shaped(2, 3),
        "NewArrayWithBuffer" | "NewArrayWithBufferLong" => (|| {
            let ids = file
                .array_buffer_string_ids(op(insn, 3)?, op(insn, 2)?)
                .ok()?;
            Some(
                ids.into_iter()
                    .flatten()
                    .map(|id| (XrefVia::ArrayElement, id))
                    .collect(),
            )
        })(),
        _ => None,
    };
    found.unwrap_or_default()
}

// Every string id `insn` takes from a table rather than an operand: what an
// object or array literal holds, and the cases of a string switch.
pub(crate) fn table_string_ids(
    file: &BytecodeFile,
    format: &BytecodeFormat,
    insn: &Instruction,
    func_start: u32,
) -> Vec<u32> {
    let name = opcode_name(format, insn);
    if name == "StringSwitchImm" {
        return string_switch_case_ids(file, insn, func_start);
    }
    literal_string_ids(file, &name, insn)
        .into_iter()
        .map(|(_, id)| id)
        .collect()
}

// The case labels of a `StringSwitchImm`: operands are (val, hint, tableOffset,
// default, numCases) and the table sits at `align4(insn + tableOffset)` as
// `numCases` pairs of (u32 string id, i32 relative target). Same reading as the
// IR builder's `handle_string_switch_imm`.
fn string_switch_case_ids(file: &BytecodeFile, insn: &Instruction, func_start: u32) -> Vec<u32> {
    let (Some(table_off), Some(count)) = (op(insn, 2), op(insn, 4)) else {
        return Vec::new();
    };
    let start = (func_start as usize)
        .saturating_add(insn.offset as usize)
        .saturating_add(table_off as usize);
    let start = (start + 3) & !3;
    let count = count as usize;
    if start.saturating_add(count.saturating_mul(8)) > file.instructions.len() {
        return Vec::new();
    }
    let mut reader = ByteReader::new(&file.instructions[start..]);
    let mut ids = Vec::with_capacity(count);
    for _ in 0..count {
        let (Ok(id), Ok(_)) = (reader.read_u32(), reader.read_i32()) else {
            break;
        };
        ids.push(id);
    }
    ids
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_function_operand_opcodes_count_as_function_refs() {
        for name in [
            "CreateClosure",
            "CreateAsyncClosureLongIndex",
            "CreateGeneratorLongIndex",
            "CreateDerivedClass",
        ] {
            assert_eq!(
                function_operand_role(name),
                Some(XrefVia::Creates),
                "{name}"
            );
        }
        assert_eq!(
            function_operand_role("CallDirect"),
            Some(XrefVia::CallsDirect)
        );
        // A numeric operand that merely equals the id is not a reference.
        for name in ["LoadConstUInt8", "GetById", "Call2", "NewArray"] {
            assert_eq!(function_operand_role(name), None, "{name}");
        }
    }

    #[test]
    fn exact_match_is_case_sensitive_and_whole() {
        let bytes = crate::create_minimal(&crate::CreateOptions {
            version: 96,
            strings: vec!["global".into(), "Streak".into(), "Current Streak".into()],
            ..Default::default()
        })
        .unwrap();
        let file = BytecodeFile::parse_auto(&bytes).unwrap();
        let exact = matching_string_ids(&file, "Streak", StringMatch::Exact);
        let sub = matching_string_ids(&file, "streak", StringMatch::Substring);
        assert_eq!(exact.len(), 1);
        assert_eq!(sub.len(), 2);
        assert!(matching_string_ids(&file, "streak", StringMatch::Exact).is_empty());
    }
}
