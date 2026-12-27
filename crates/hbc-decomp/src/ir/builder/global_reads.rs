//! The host globals a function reads as a property.
//!
//! The source's bare `document` is `TryGetById`, which throws when there is
//! none. `GetById` off the global object is `typeof document`, which does not,
//! and both left the same `document` in the tree: the copy a `typeof` reads,
//! printed above it as `const _document = document`, threw where the bytecode
//! goes on. Such a read is built as `globalThis.document` is, off a read of
//! `globalThis` (`display::global_under_typeof`).

use crate::ir::expr::display::{is_builtin_global, is_standard_builtin};
use crate::ir::{Binding, Expression, PropertyKey, Statement, Value};
use crate::{BytecodeFile, BytecodeFormat, Instruction};
use std::collections::{BTreeMap, HashMap, HashSet};

// The offsets of the function's `GetById` reads of a host global.
pub(super) fn property_reads<B>(
    instructions: &[Instruction],
    format: &BytecodeFormat,
    file: &BytecodeFile,
    block_starts: &BTreeMap<u32, B>,
) -> HashSet<u32> {
    let name = |inst: &Instruction| {
        format
            .definitions
            .get(inst.opcode as usize)
            .map_or("", |d| d.name.as_str())
    };
    let mut candidates = HashMap::new();
    for inst in instructions {
        if !matches!(name(inst), "GetById" | "GetByIdLong" | "GetByIdShort") {
            continue;
        }
        let object = inst.operands.get(1).and_then(|o| o.value.as_u32());
        let key = inst.operands.get(3).and_then(|o| o.value.as_u32());
        let host = key.and_then(|k| file.string_at(k)).is_some_and(|s| {
            s.value != "globalThis" && is_builtin_global(&s.value) && !is_standard_builtin(&s.value)
        });
        if let (Some(object), true) = (object, host) {
            candidates.insert(inst.offset, object);
        }
    }
    if candidates.is_empty() {
        return HashSet::new();
    }
    // The registers only `GetGlobalObject` writes hold it wherever they are
    // read; another holds it until its next write or the block's end.
    let (mut global, mut other) = (HashSet::new(), HashSet::new());
    for inst in instructions {
        for r in super::env_values::written(name(inst), inst) {
            if name(inst) == "GetGlobalObject" {
                global.insert(r);
            } else {
                other.insert(r);
            }
        }
    }
    let mut here = HashSet::new();
    let mut out = HashSet::new();
    for inst in instructions {
        if block_starts.contains_key(&inst.offset) {
            here.clear();
        }
        if let Some(r) = candidates.get(&inst.offset) {
            if here.contains(r) || (global.contains(r) && !other.contains(r)) {
                out.insert(inst.offset);
            }
        }
        for r in super::env_values::written(name(inst), inst) {
            if name(inst) == "GetGlobalObject" {
                here.insert(r);
            } else {
                here.remove(&r);
            }
        }
    }
    out
}

// `global.document`, built as a read of `globalThis.document`.
pub(super) fn as_property(stmt: &mut Statement) {
    if let Statement::Assign {
        value:
            Expression::Member {
                object,
                property: PropertyKey::Ident(_),
                ..
            },
        ..
    } = stmt
    {
        if matches!(
            **object,
            Expression::Value(Value::Binding(Binding::Register(_)))
        ) {
            **object = Expression::member(Expression::Value(Value::Global), "globalThis");
        }
    }
}
