// `x++` converts `x` to a number (or leaves a BigInt one) before it adds, so the
// builder wraps what `Inc`, `Dec` and `ToNumeric` read in `UnaryOp::Numeric`. Most
// counters hold a number whichever way they are reached, and there the conversion
// says nothing: `i = i + 1` stays that. One that holds a BigInt counts by `1n`: with
// `1` it throws, as `+i` does.

use crate::ir::{
    AssignTarget, Binding, Constant, Expression, PropertyKey, Statement, UnaryOp, Value, CFG,
};
use std::collections::{HashMap, HashSet};

// Take the conversion out where the register read holds a number at every write.
pub fn drop_known_numeric(cfg: &mut CFG) {
    let wrapped = cfg
        .blocks()
        .flat_map(|b| b.statements.iter())
        .any(|s| matches!(s, Statement::Assign { value, .. } if conversion(value).is_some()));
    if !wrapped {
        return;
    }
    // Every register starts out a number, and stops being one at the first write
    // that need not be: a counter's own `i = i + 1` rests on its other writes.
    let mut writes: HashMap<u32, Vec<&Expression>> = HashMap::new();
    for s in cfg.blocks().flat_map(|b| b.statements.iter()) {
        if let Statement::Assign {
            target: AssignTarget::Binding(Binding::Register(r)),
            value,
        } = s
        {
            writes.entry(*r).or_default().push(value);
        }
    }
    let numbers = registers_that(&writes, is_number);
    let makers = registers_that(&writes, is_bigint_function);
    let is_bigint = |e: &Expression, bigints: &HashSet<u32>| is_bigint(e, bigints, &makers);
    let bigints = registers_that(&writes, is_bigint);
    for block in cfg.blocks_mut() {
        for s in &mut block.statements {
            let Statement::Assign { value, .. } = s else {
                continue;
            };
            if conversion(value).is_some_and(|c| is_bigint(c, &bigints)) {
                count_by_bigint(value);
                continue;
            }
            let Some(slot) = conversion_mut(value) else {
                continue;
            };
            if let Expression::Unary { operand, .. } = slot {
                if is_number(operand, &numbers) {
                    *slot = (**operand).clone();
                }
            }
        }
    }
}

// The registers `holds` is true of at every write.
fn registers_that(
    writes: &HashMap<u32, Vec<&Expression>>,
    holds: impl Fn(&Expression, &HashSet<u32>) -> bool,
) -> HashSet<u32> {
    let mut found: HashSet<u32> = writes.keys().copied().collect();
    loop {
        let before = found.len();
        for (r, values) in writes {
            if found.contains(r) && !values.iter().all(|v| holds(v, &found)) {
                found.remove(r);
            }
        }
        if found.len() == before {
            return found;
        }
    }
}

// `+i` and `+i + 1`, `i` a BigInt, are `i` and `i + 1n`.
fn count_by_bigint(value: &mut Expression) {
    if let Expression::Binary { right, .. } = value {
        **right = Expression::Value(Value::Constant(Constant::BigInt("1".into())));
    }
    if let Some(slot) = conversion_mut(value) {
        if let Expression::Unary { operand, .. } = slot {
            *slot = (**operand).clone();
        }
    }
}

fn is_conversion(e: &Expression) -> bool {
    matches!(
        e,
        Expression::Unary {
            op: UnaryOp::Numeric,
            ..
        }
    )
}

fn conversion(value: &Expression) -> Option<&Expression> {
    match value {
        e if is_conversion(e) => Some(e),
        Expression::Binary { left, .. } if is_conversion(left) => Some(left),
        _ => None,
    }
}

fn conversion_mut(value: &mut Expression) -> Option<&mut Expression> {
    if is_conversion(value) {
        return Some(value);
    }
    match value {
        Expression::Binary { left, .. } if is_conversion(left) => Some(left),
        _ => None,
    }
}

// The global `BigInt`, or a register that holds it.
fn is_bigint_function(e: &Expression, makers: &HashSet<u32>) -> bool {
    match e {
        Expression::Value(Value::Binding(Binding::Register(r))) => makers.contains(r),
        Expression::Value(Value::Binding(Binding::Variable(v))) => v == "BigInt",
        Expression::Member {
            object,
            property: PropertyKey::Ident(p) | PropertyKey::String(p),
            ..
        } => p == "BigInt" && matches!(object.as_ref(), Expression::Value(Value::Global)),
        _ => false,
    }
}

// Arithmetic with one BigInt side has two, or throws; `+` may also join a string.
fn is_bigint(e: &Expression, bigints: &HashSet<u32>, makers: &HashSet<u32>) -> bool {
    let is_bigint = |e: &Expression, bigints: &HashSet<u32>| is_bigint(e, bigints, makers);
    use crate::ir::BinaryOp as B;
    match e {
        Expression::Value(Value::Constant(Constant::BigInt(_))) => true,
        Expression::Value(Value::Binding(Binding::Register(r))) => bigints.contains(r),
        Expression::Unary { op, operand } => {
            matches!(op, UnaryOp::Neg | UnaryOp::BitNot | UnaryOp::Numeric)
                && is_bigint(operand, bigints)
        }
        Expression::Binary { op, left, right } => match op {
            // `i++`, whose `1` is written as a number until `count_by_bigint`.
            B::Add if is_conversion(left) => is_bigint(left, bigints),
            B::Add => is_bigint(left, bigints) && is_bigint(right, bigints),
            B::Sub | B::Mul | B::Div | B::Mod | B::Exp => {
                is_bigint(left, bigints) || is_bigint(right, bigints)
            }
            B::BitAnd | B::BitOr | B::BitXor | B::Shl | B::Shr => {
                is_bigint(left, bigints) || is_bigint(right, bigints)
            }
            _ => false,
        },
        Expression::Call { callee, .. } => is_bigint_function(callee, makers),
        _ => false,
    }
}

fn is_number(e: &Expression, numbers: &HashSet<u32>) -> bool {
    use crate::ir::BinaryOp as B;
    match e {
        Expression::Value(Value::Constant(Constant::Integer(_) | Constant::Number(_))) => true,
        Expression::Value(Value::Binding(Binding::Register(r))) => numbers.contains(r),
        Expression::Unary { op, .. } => matches!(
            op,
            UnaryOp::Neg | UnaryOp::Plus | UnaryOp::BitNot | UnaryOp::Numeric
        ),
        Expression::Binary { op, left, right } => match op {
            B::Add => is_number(left, numbers) && is_number(right, numbers),
            B::Sub | B::Mul | B::Div | B::Mod | B::Exp => true,
            B::BitAnd | B::BitOr | B::BitXor | B::Shl | B::Shr | B::UShr => true,
            _ => false,
        },
        // The place after what it spread.
        Expression::Call { .. } => super::spread_rest::is_builtin_call(e, "arraySpread").is_some(),
        _ => false,
    }
}
