// `x++` converts `x` to a number (or leaves a BigInt one) before it adds, so the
// builder wraps what `Inc`, `Dec` and `ToNumeric` read in `UnaryOp::Numeric`. Most
// counters hold a number whichever way they are reached, and there the conversion
// says nothing: `i = i + 1` stays that.

use crate::ir::{AssignTarget, Binding, Constant, Expression, Statement, UnaryOp, Value, CFG};
use std::collections::HashMap;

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
    let mut numbers: std::collections::HashSet<u32> = writes.keys().copied().collect();
    loop {
        let before = numbers.len();
        for (r, values) in &writes {
            if numbers.contains(r) && !values.iter().all(|v| is_number(v, &numbers)) {
                numbers.remove(r);
            }
        }
        if numbers.len() == before {
            break;
        }
    }
    for block in cfg.blocks_mut() {
        for s in &mut block.statements {
            let Statement::Assign { value, .. } = s else {
                continue;
            };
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

fn is_number(e: &Expression, numbers: &std::collections::HashSet<u32>) -> bool {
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
