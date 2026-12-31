//! `new C(a)` where hermesc knows `C` (HBC >= 98).
//!
//! `simplifyCreateThisInst` makes the object itself, `NewObjectWithParent o,
//! C.prototype`, and a `C` that does not read `new.target` is then called as any
//! function is, `Call dst, C, o, a` (InstSimplify, "It turns constructor calls into
//! the same form as ordinary calls"). Where `C` returns no object the
//! `SelectObject` is gone too, and `o` is the instance. Read one by one they were
//! `o = Object.create(C.prototype); C(a);`: the call lost the object it fills.
//!
//! A `C` of which hermesc knows the result only, `CreateThisForNew o, C` + `Construct` or
//! `Call dst, C`, loses its `SelectObject` the same way (`simplifyGetConstructedObjectInst`): `o` is
//! the instance where `C` returns no object, `dst` where it always returns one.

use super::jump_analysis::explicit_targets;
use crate::ir::{AssignTarget, Binding, Expression, Statement};
use crate::opcode::OperandType;
use crate::{BytecodeFile, BytecodeFormat, Instruction};
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Default)]
pub(super) struct KnownNews {
    // What makes the object, and reads its prototype: the call's result replaces it.
    pub made: HashSet<u32>,
    // The call, with the register of the object where nothing picks the result.
    pub calls: HashMap<u32, Option<u32>>,
}

pub(super) fn find<B>(
    insts: &[Instruction],
    format: &BytecodeFormat,
    file: &BytecodeFile,
    block_starts: &BTreeMap<u32, B>,
    func_bytecode_offset: u32,
    frame_size: u32,
) -> KnownNews {
    let name = |inst: &Instruction| {
        format
            .definitions
            .get(inst.opcode as usize)
            .map_or("", |d| d.name.as_str())
    };
    let reg = |inst: &Instruction, k: usize| inst.operands.get(k).and_then(|o| o.value.as_u32());
    let mut out = KnownNews::default();
    // Each register's `C.prototype` read in this block, and the registers that hold C.
    let mut protos: HashMap<u32, (u32, HashSet<u32>)> = HashMap::new();
    for (i, inst) in insts.iter().enumerate() {
        if block_starts.contains_key(&inst.offset) {
            protos.clear();
        }
        let n = name(inst);
        let made = match n {
            "NewObjectWithParent" => reg(inst, 1).and_then(|r| protos.get(&r)).cloned(),
            "CreateThisForNew" => reg(inst, 1).map(|c| (inst.offset, HashSet::from([c]))),
            _ => None,
        };
        if let (Some(object), Some((read, constructor))) = (reg(inst, 0), made) {
            let same = n == "NewObjectWithParent" && reg(inst, 1) == Some(object);
            let rest = (insts[i + 1..].iter())
                .take_while(|later| !block_starts.contains_key(&later.offset));
            if let Some((call, holders)) = call_on(rest, &name, object, constructor, frame_size) {
                let targets =
                    |inst: &Instruction| explicit_targets(inst, format, file, func_bytecode_offset);
                let used = first_use(insts, &name, targets, call, holders, frame_size);
                let itself = used == Some(Use::Itself);
                out.made.insert(inst.offset);
                if same {
                    out.made.insert(read);
                }
                out.calls.insert(call, itself.then_some(object));
            }
        }
        let from = reg(inst, 1);
        let copy = (n == "Mov" || n == "MovLong")
            .then(|| (reg(inst, 0), from))
            .filter(|(to, from)| to != from);
        let written: Vec<u32> = (super::env_values::written(n, inst).into_iter()).collect();
        for r in &written {
            protos.remove(r);
            for (_, holders) in protos.values_mut() {
                holders.remove(r);
            }
        }
        if let Some((Some(to), Some(from))) = copy {
            for (_, holders) in protos.values_mut() {
                if holders.contains(&from) {
                    holders.insert(to);
                }
            }
        }
        if matches!(n, "GetById" | "GetByIdLong" | "GetByIdShort") {
            let key = reg(inst, 3).and_then(|k| file.string_at(k));
            if let (Some(to), Some(from), Some("prototype")) =
                (reg(inst, 0), from, key.map(|k| k.value.as_str()))
            {
                if to != from {
                    protos.insert(to, (inst.offset, HashSet::from([from])));
                }
            }
        }
    }
    out
}

#[derive(PartialEq)]
pub(super) enum Use {
    // A `SelectObject` picks between the object and what the call returned.
    Picked,
    // Anything else reads the object: it is the instance.
    Itself,
}

// The first use of the object after the call, on any way on from it: it may be past a
// branch (`n = new C(a); if (b) ...`). None where only the call's result is used.
pub(super) fn first_use<'a>(
    insts: &'a [Instruction],
    name: &impl Fn(&Instruction) -> &'a str,
    targets: impl Fn(&Instruction) -> Vec<u32>,
    call: u32,
    holders: HashSet<u32>,
    frame_size: u32,
) -> Option<Use> {
    let reg = |inst: &Instruction, k: usize| inst.operands.get(k).and_then(|o| o.value.as_u32());
    let at = |offset: u32| insts.binary_search_by_key(&offset, |i| i.offset).ok();
    // Ways that meet may hold it in different registers: go on while one adds any.
    let mut seen: HashMap<usize, HashSet<u32>> = HashMap::new();
    let mut open = vec![(at(call)? + 1, holders)];
    while let Some((start, mut holders)) = open.pop() {
        for (i, inst) in insts.iter().enumerate().skip(start) {
            let before = seen.entry(i).or_default();
            if holders.is_subset(before) {
                break;
            }
            before.extend(&holders);
            let n = name(inst);
            let written = super::env_values::written(n, inst);
            if n == "Mov" || n == "MovLong" {
                if let (Some(to), Some(from)) = (reg(inst, 0), reg(inst, 1)) {
                    if holders.contains(&from) {
                        holders.insert(to);
                    } else {
                        holders.remove(&to);
                    }
                }
                continue;
            }
            if n == "SelectObject" && reg(inst, 1).is_some_and(|r| holders.contains(&r)) {
                return Some(Use::Picked);
            }
            if reads(inst, !written.is_empty(), &holders)
                || takes_from_frame(n, inst, &holders, frame_size)
            {
                return Some(Use::Itself);
            }
            for r in written {
                holders.remove(&r);
            }
            open.extend(
                (targets(inst).into_iter().filter_map(at)).map(|next| (next, holders.clone())),
            );
            if matches!(n, "Jmp" | "JmpLong" | "Ret" | "Throw")
                || matches!(n, "SwitchImm" | "UIntSwitchImm" | "StringSwitchImm")
            {
                break;
            }
        }
    }
    None
}

// Whether the instruction names one of the registers and reads it.
fn reads(inst: &Instruction, writes: bool, holders: &HashSet<u32>) -> bool {
    inst.operands.iter().skip(usize::from(writes)).any(|o| {
        matches!(o.ty, OperandType::Reg8 | OperandType::Reg32)
            && o.value.as_u32().is_some_and(|r| holders.contains(&r))
    })
}

// Whether a call takes one of the registers as an argument, which it does not name.
fn takes_from_frame(n: &str, inst: &Instruction, holders: &HashSet<u32>, frame_size: u32) -> bool {
    let count = match n {
        "Call" | "CallLong" | "Construct" | "ConstructLong" => inst.operands.get(2),
        "CallWithNewTarget" | "CallWithNewTargetLong" => inst.operands.get(3),
        _ => None,
    };
    let count = count.and_then(|o| o.value.as_u32()).unwrap_or(0);
    let Some(this) = frame_size.checked_sub(super::opcodes_call::THIS_FROM_TOP_97) else {
        return false;
    };
    (holders.iter()).any(|&r| r <= this && this - r < count)
}

// The call of the constructor on the object, before anything else reads it, and the
// registers that hold the object after it.
fn call_on<'a>(
    rest: impl Iterator<Item = &'a Instruction>,
    name: &impl Fn(&Instruction) -> &'a str,
    object: u32,
    mut constructor: HashSet<u32>,
    frame_size: u32,
) -> Option<(u32, HashSet<u32>)> {
    let reg = |inst: &Instruction, k: usize| inst.operands.get(k).and_then(|o| o.value.as_u32());
    let mut holders = HashSet::from([object]);
    constructor.remove(&object);
    for inst in rest {
        let n = name(inst);
        let written = super::env_values::written(n, inst);
        if n == "Mov" || n == "MovLong" {
            let (to, from) = (reg(inst, 0)?, reg(inst, 1)?);
            for set in [&mut holders, &mut constructor] {
                if set.contains(&from) {
                    set.insert(to);
                } else {
                    set.remove(&to);
                }
            }
            if !holders.contains(&object) {
                return None;
            }
            continue;
        }
        let callee = matches!(n, "Call" | "CallLong" | "Construct" | "ConstructLong")
            || matches!(n, "Call1" | "Call2" | "Call3" | "Call4");
        if callee && reg(inst, 1).is_some_and(|c| constructor.contains(&c)) {
            // `Call` and `Construct` take `this` from the frame.
            let this = match n {
                "Call1" | "Call2" | "Call3" | "Call4" => reg(inst, 2),
                _ => frame_size.checked_sub(super::opcodes_call::THIS_FROM_TOP_97),
            };
            let this = this.filter(|r| holders.contains(r))?;
            // The call leaves its own argument's register behind.
            if this != object {
                holders.remove(&this);
            }
            return Some((inst.offset, holders));
        }
        // Any other instruction that may read it, by its register operands.
        if reads(inst, !written.is_empty(), &holders) || callee && holders.len() > 1 {
            return None;
        }
        for r in written {
            if r == object {
                return None;
            }
            holders.remove(&r);
            constructor.remove(&r);
        }
    }
    None
}

// The call, as the `new` it is.
pub(super) fn as_new(stmt: &mut Statement, object: Option<u32>) {
    let Statement::Assign { target, value } = stmt else {
        return;
    };
    if let Expression::Call { callee, arguments } = value {
        let mut arguments = std::mem::take(arguments);
        if !arguments.is_empty() {
            arguments.remove(0);
        }
        *value = Expression::New {
            callee: callee.clone(),
            arguments,
        };
    }
    if let Some(object) = object {
        *target = AssignTarget::Binding(Binding::Register(object));
    }
}
