//! `--show-offsets` and `--assembly`: the bytecode offset a statement comes from, found when it is printed.
//!
//! No pass sees an offset. As a comment before every instruction they changed what the
//! passes matched, and so the code. Here a statement is placed by what it says: a name, a
//! string or a function that its function's bytecode mentions at one instruction and its
//! body prints once can only be that instruction. A statement with none of those has no offset.

use super::Codegen;
use crate::analysis::xref::table_string_ids;
use crate::file::{BytecodeFile, Instruction};
use crate::ir::{AssignTarget, Constant, Expression, PropertyKey, Statement, Value, Visitor};
use crate::opcode::{BytecodeFormat, Operand, OperandType};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

// What a string is there for: `o.count = n` and `o.count` are different instructions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
enum As {
    Read,
    Store,
    Text,
}

impl As {
    fn operand_of(opcode: &str) -> Self {
        let starts = |with: &[&str]| with.iter().any(|w| opcode.starts_with(w));
        if starts(&["Get", "TryGet", "Del"]) {
            As::Read
        } else if starts(&["Put", "TryPut", "Define"]) {
            As::Store
        } else {
            As::Text
        }
    }
}

/// Where one function's bytecode mentions each string and creates each function, of those it
/// does at one instruction only.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Sites {
    strings: BTreeMap<(As, String), u32>,
    functions: BTreeMap<u32, u32>,
    // Where the function starts in the file, for `--assembly`, which counts from there.
    file_start: Option<u32>,
}

/// `@001c` in the function, `@0000014a` in the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Offset {
    at: u32,
    in_file: bool,
}

pub type OffsetSites = BTreeMap<u32, Sites>;

impl Sites {
    pub fn of(file: &BytecodeFile, format: &BytecodeFormat, function: u32, in_file: bool) -> Self {
        let Ok(code) = file.decode_function_instructions(format, function) else {
            return Self::default();
        };
        let start = (file.function_headers.get(function as usize))
            .map_or(0, |h| h.offset().saturating_sub(file.instruction_offset));
        let mut strings: BTreeMap<(As, String), Vec<u32>> = BTreeMap::new();
        let mut functions: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        for (i, insn) in code.iter().enumerate() {
            let operands = (insn.operands.iter())
                .filter(|o| {
                    matches!(
                        o.ty,
                        OperandType::UInt8S | OperandType::UInt16S | OperandType::UInt32S
                    )
                })
                .filter_map(|o| o.value.as_u32());
            let opcode = (format.definitions.get(insn.opcode as usize)).map_or("", |d| &d.name);
            let used = As::operand_of(opcode);
            // hermesc loads a constant where it likes, far above its use.
            let at = match opcode.starts_with("LoadConstString") {
                true => first_use(&code[i..]).unwrap_or(insn.offset),
                false => insn.offset,
            };
            // A table holds an object's keys and values alike.
            let held = table_string_ids(file, format, insn, start);
            let held = (held.iter()).flat_map(|&id| [(As::Store, id), (As::Text, id)]);
            for (used, id) in operands.map(|id| (used, id)).chain(held) {
                if let Some(entry) = file.string_at(id) {
                    let sites = strings.entry((used, entry.value.clone())).or_default();
                    sites.push(at);
                }
            }
            if let Some((child, _)) = crate::ir::created_function_and_env(format, insn) {
                functions.entry(child).or_default().push(insn.offset);
            }
        }
        Self {
            strings: only_one(strings),
            functions: only_one(functions),
            file_start: in_file.then(|| file.instruction_offset.wrapping_add(start)),
        }
    }

    // Those `body` mentions once.
    fn printed_once(&self, body: &[Statement]) -> Self {
        let mut all = Mentions::default();
        body.iter().for_each(|s| all.visit_statement(s));
        let once = |n: Option<&usize>| n == Some(&1);
        let mut kept = self.clone();
        kept.strings
            .retain(|(used, s), _| once(all.strings.get(&(*used, s.as_str()))));
        kept.functions.retain(|f, _| once(all.functions.get(f)));
        kept
    }

    // The last instruction `stmt` is known to come from, the statements in it aside: what it
    // loads first may have been loaded far above.
    fn of_statement(&self, stmt: &Statement) -> Option<Offset> {
        let mut said = Mentions {
            shallow: true,
            ..Mentions::default()
        };
        said.walk_statement(stmt);
        let strings =
            (said.strings.keys()).filter_map(|&(used, s)| self.strings.get(&(used, s.to_string())));
        let functions = said.functions.keys().filter_map(|f| self.functions.get(f));
        let at = *strings.chain(functions).max()?;
        Some(Offset {
            at: at.wrapping_add(self.file_start.unwrap_or(0)),
            in_file: self.file_start.is_some(),
        })
    }
}

// The next instruction that names the register `code[0]` loads.
fn first_use(code: &[Instruction]) -> Option<u32> {
    let (load, rest) = code.split_first()?;
    let register = |o: &Operand| {
        matches!(o.ty, OperandType::Reg8 | OperandType::Reg32)
            .then(|| o.value.as_u32())
            .flatten()
    };
    let loaded = register(load.operands.first()?)?;
    (rest.iter())
        .find(|insn| insn.operands.iter().any(|o| register(o) == Some(loaded)))
        .map(|insn| insn.offset)
}

fn only_one<K: Ord>(sites: BTreeMap<K, Vec<u32>>) -> BTreeMap<K, u32> {
    (sites.into_iter())
        .filter_map(|(k, at)| match at[..] {
            [at] => Some((k, at)),
            _ => None,
        })
        .collect()
}

#[derive(Default)]
struct Mentions<'a> {
    strings: BTreeMap<(As, &'a str), usize>,
    functions: BTreeMap<u32, usize>,
    // Not the statements inside a statement: each is placed by itself.
    shallow: bool,
}

impl<'a> Mentions<'a> {
    fn string(&mut self, used: As, s: &'a str) {
        *self.strings.entry((used, s)).or_default() += 1;
    }

    fn key(&mut self, used: As, key: &'a PropertyKey) {
        if let PropertyKey::Ident(s) | PropertyKey::String(s) = key {
            self.string(used, s);
        }
    }
}

impl<'a> Visitor<'a> for Mentions<'a> {
    fn visit_statement(&mut self, s: &'a Statement) {
        if !self.shallow {
            self.walk_statement(s);
        }
    }

    fn visit_assign_target(&mut self, target: &'a AssignTarget) {
        if let AssignTarget::Member { property, .. } = target {
            self.string(As::Store, property);
        }
        self.walk_assign_target(target);
    }

    fn visit_expression(&mut self, e: &'a Expression) {
        match e {
            Expression::Member { property, .. } => self.key(As::Read, property),
            Expression::Object { properties } => {
                properties.iter().for_each(|p| self.key(As::Store, &p.key));
            }
            Expression::JSXElement { attributes, .. } => {
                for (name, _) in attributes {
                    self.string(As::Store, name);
                }
            }
            Expression::Value(Value::Constant(Constant::String(s))) => {
                self.string(As::Text, s);
            }
            Expression::Function { id, .. } => *self.functions.entry(id.0).or_default() += 1,
            _ => {}
        }
        self.walk_expression(e);
    }
}

impl Codegen {
    // `sites` are those of the function whose whole body is `body`.
    pub fn with_offsets(mut self, sites: Option<&Sites>, body: &[Statement]) -> Self {
        self.offsets = sites.map(|s| s.printed_once(body));
        self
    }

    pub(super) fn offset_of(&self, stmt: &Statement) -> Option<Offset> {
        self.offsets.as_ref()?.of_statement(stmt)
    }

    // `text`, what `stmt` prints as, under a comment with its offset.
    pub(super) fn placed(&self, stmt: &Statement, text: String) -> String {
        under_offset(self.offset_of(stmt), &self.current_indent(), text)
    }
}

pub(super) fn under_offset(at: Option<Offset>, indent: &str, text: String) -> String {
    match at {
        Some(Offset { at, in_file }) if !text.trim().is_empty() => {
            let width = if in_file { 8 } else { 4 };
            format!("{indent}// @{at:0width$x}\n{text}")
        }
        _ => text,
    }
}
