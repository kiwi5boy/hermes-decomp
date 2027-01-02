pub mod display;
mod ops;

pub use ops::*;

use super::types::{Constant, FunctionId, Value};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum PropertyKey {
    Ident(String),
    Computed(Box<Expression>),
    String(String),
    Index(i64),
}

impl PropertyKey {
    // The expression of a computed key, `x[expr]` or `{ [expr]: v }`: code like any
    // other, so a pass that walks an expression has to walk it too.
    pub fn computed(&self) -> Option<&Expression> {
        match self {
            PropertyKey::Computed(e) => Some(e),
            _ => None,
        }
    }

    pub fn computed_mut(&mut self) -> Option<&mut Expression> {
        match self {
            PropertyKey::Computed(e) => Some(e),
            _ => None,
        }
    }

    // Whether this is the property `name`, however the key is written: a literal
    // from the buffer holds `0` as an index, a store to it as the name "0".
    pub fn is_named(&self, name: &str) -> bool {
        match self {
            PropertyKey::Ident(s) | PropertyKey::String(s) => s == name,
            PropertyKey::Index(i) => i.to_string() == name,
            PropertyKey::Computed(_) => false,
        }
    }

    pub fn map_computed(self, f: impl FnOnce(Expression) -> Expression) -> Self {
        match self {
            PropertyKey::Computed(e) => PropertyKey::Computed(Box::new(f(*e))),
            other => other,
        }
    }
}

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Expression {
    Value(Value),
    Binary {
        op: BinaryOp,
        left: Box<Expression>,
        right: Box<Expression>,
    },
    Unary {
        op: UnaryOp,
        operand: Box<Expression>,
    },
    Conditional {
        condition: Box<Expression>,
        then_expr: Box<Expression>,
        else_expr: Box<Expression>,
    },
    Member {
        object: Box<Expression>,
        property: PropertyKey,
        optional: bool,
    },
    Call {
        callee: Box<Expression>,
        arguments: Vec<Expression>,
    },
    New {
        callee: Box<Expression>,
        arguments: Vec<Expression>,
    },
    Array {
        elements: Vec<Option<Expression>>,
    },
    Object {
        properties: Vec<ObjectProperty>,
    },
    Function {
        id: FunctionId,
        name: Option<String>,
        is_arrow: bool,
        is_async: bool,
        is_generator: bool,
        // The builder level of the environment the closure was created on,
        // when the builder knew it: 0 for the creating function's own, past
        // `NESTED_ENV_LEVEL_BASE` for a block environment it built. One
        // compiled function created on several block environments of one
        // function (copies of an inlined factory) is told apart by it
        // (`pipeline::context::shared_bodies`).
        #[serde(default)]
        env: Option<u32>,
    },
    // An assignment used as an expression (`a = b` inside a larger expression).
    // The target is an `AssignTarget` and not an `Expression`, so a pass cannot
    // build a write to something that is not a place. The statement form uses the
    // same type, which is what lets one visitor hook see every write.
    Assignment {
        target: Box<crate::ir::AssignTarget>,
        value: Box<Expression>,
    },
    Spread(Box<Expression>),
    TemplateLiteral {
        quasis: Vec<String>,
        expressions: Vec<Expression>,
    },
    RegExp {
        pattern: String,
        flags: String,
    },
    Yield {
        value: Box<Expression>,
        delegate: bool,
    },
    Await(Box<Expression>),
    JSXElement {
        // An expression, so a read of the tag is a read like any other. As a string
        // no pass saw it: `x = mod; <x.Row />` lost `x =` as dead, and a rename left
        // the tag on the old name. A string constant is an intrinsic, `""` a Fragment.
        tag: Box<Expression>,
        attributes: Vec<(String, Expression)>,
        children: Vec<Expression>,
    },
    Unknown {
        opcode: String,
        operands: Vec<String>,
    },
}

// The first argument of a call that is a tagged template, `` tag`a${x}b` ``: an
// `Unknown` with this opcode, whose operands are the template's raw strings. The
// call's other arguments are the substitutions. Kept a plain `Call`, every pass
// that walks a call's callee and arguments sees the tag and the values as they
// are; codegen prints the template (`transforms::builtins`).
pub const TAGGED_TEMPLATE: &str = "__tagged_template";

// The callee of `import("./x")`: an `Unknown` with this opcode. The call's arguments are the
// module's id and, where the app has it, the path as written (`transforms::module_hoist`).
pub const DYNAMIC_IMPORT: &str = "__dynamic_import";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ObjectProperty {
    pub key: PropertyKey,
    pub value: Expression,
}

impl Expression {
    pub fn constant(c: Constant) -> Self {
        Expression::Value(Value::Constant(c))
    }

    pub fn register(r: u32) -> Self {
        Expression::Value(Value::Binding(crate::ir::Binding::Register(r)))
    }

    pub fn binary(op: BinaryOp, left: Expression, right: Expression) -> Self {
        Expression::Binary {
            op,
            left: Box::new(left),
            right: Box::new(right),
        }
    }

    pub fn unary(op: UnaryOp, operand: Expression) -> Self {
        Expression::Unary {
            op,
            operand: Box::new(operand),
        }
    }

    pub fn member(object: Expression, prop: &str) -> Self {
        Expression::Member {
            object: Box::new(object),
            property: PropertyKey::Ident(prop.to_string()),
            optional: false,
        }
    }

    pub fn index(object: Expression, key: Expression) -> Self {
        Expression::Member {
            object: Box::new(object),
            property: PropertyKey::Computed(Box::new(key)),
            optional: false,
        }
    }

    pub fn call(callee: Expression, arguments: Vec<Expression>) -> Self {
        Expression::Call {
            callee: Box::new(callee),
            arguments,
        }
    }

    // Every expression directly inside this one, in the order they run (an assignment's
    // target first). A walk that looks for something anywhere handles the kinds it cares
    // about and ends in `_ => expr.for_each_child(..)`: spelled out kind by kind, it forgets one.
    pub fn for_each_child(&self, f: &mut dyn FnMut(&Expression)) {
        match self {
            Expression::Binary { left, right, .. } => {
                f(left);
                f(right);
            }
            Expression::Unary { operand, .. } => f(operand),
            Expression::Conditional {
                condition,
                then_expr,
                else_expr,
            } => {
                f(condition);
                f(then_expr);
                f(else_expr);
            }
            Expression::Member {
                object, property, ..
            } => {
                f(object);
                property.computed().into_iter().for_each(f);
            }
            Expression::Call { callee, arguments } | Expression::New { callee, arguments } => {
                f(callee);
                arguments.iter().for_each(f);
            }
            Expression::Array { elements } => elements.iter().flatten().for_each(f),
            Expression::Object { properties } => {
                for p in properties {
                    p.key.computed().into_iter().for_each(&mut *f);
                    f(&p.value);
                }
            }
            Expression::Assignment { target, value } => {
                crate::ir::for_each_target_expression(target, &mut |e| f(e));
                f(value);
            }
            Expression::Spread(e) | Expression::Await(e) | Expression::Yield { value: e, .. } => {
                f(e)
            }
            Expression::TemplateLiteral { expressions, .. } => expressions.iter().for_each(f),
            Expression::JSXElement {
                tag,
                attributes,
                children,
            } => {
                f(tag);
                attributes.iter().for_each(|(_, v)| f(v));
                children.iter().for_each(f);
            }
            Expression::Value(_)
            | Expression::Function { .. }
            | Expression::RegExp { .. }
            | Expression::Unknown { .. } => {}
        }
    }

    pub fn is_simple(&self) -> bool {
        matches!(self, Expression::Value(_))
    }

    // `x` of `!!x`, for naming what holds it: `loose = !!options.loose`.
    pub fn without_conversion(&self) -> &Expression {
        if let Expression::Unary {
            op: UnaryOp::Not,
            operand,
        } = self
        {
            if let Expression::Unary {
                op: UnaryOp::Not,
                operand: inner,
            } = &**operand
            {
                return inner;
            }
        }
        self
    }

    pub fn has_side_effects(&self) -> bool {
        match self {
            Expression::Value(_) => false,
            Expression::Binary { left, right, .. } => {
                left.has_side_effects() || right.has_side_effects()
            }
            Expression::Unary { op, operand } => {
                *op == UnaryOp::Delete || operand.has_side_effects()
            }
            Expression::Member {
                object, property, ..
            } => {
                object.has_side_effects()
                    || match property {
                        PropertyKey::Computed(k) => k.has_side_effects(),
                        _ => false,
                    }
            }
            Expression::Array { elements } => {
                elements.iter().flatten().any(|e| e.has_side_effects())
            }
            Expression::Object { properties } => properties.iter().any(|p| {
                p.value.has_side_effects()
                    || match &p.key {
                        PropertyKey::Computed(k) => k.has_side_effects(),
                        _ => false,
                    }
            }),
            Expression::Conditional {
                condition,
                then_expr,
                else_expr,
            } => {
                condition.has_side_effects()
                    || then_expr.has_side_effects()
                    || else_expr.has_side_effects()
            }
            Expression::TemplateLiteral { expressions, .. } => {
                expressions.iter().any(|e| e.has_side_effects())
            }
            Expression::Call { .. }
            | Expression::New { .. }
            | Expression::Assignment { .. }
            | Expression::Yield { .. }
            | Expression::Await(_)
            | Expression::Unknown { .. } => true,
            _ => false,
        }
    }
}

impl Expression {
    // The tag as written in JSX, or `None` if this expression cannot be one. A
    // lowercase name would read as an intrinsic, the string, not the variable.
    pub fn jsx_tag_text(&self) -> Option<String> {
        fn path(e: &Expression) -> Option<String> {
            match e {
                Expression::Value(Value::Binding(super::types::Binding::Variable(v))) => {
                    Some(crate::util::sanitize_identifier(&v.name))
                }
                Expression::Member {
                    object,
                    property: PropertyKey::Ident(p),
                    ..
                } => Some(format!("{}.{p}", path(object)?)),
                _ => None,
            }
        }
        match self {
            Expression::Value(Value::Constant(Constant::String(s))) => Some(s.clone()),
            Expression::Member { .. } => path(self),
            _ => path(self).filter(|n| !n.starts_with(|c: char| c.is_ascii_lowercase())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::AssignTarget;

    // `for_each_child` gives each kind's parts, and a key worked out among them.
    #[test]
    fn every_kind_gives_its_children() {
        let r = Expression::register;
        let b = |n| Box::new(r(n));
        let key = |n| PropertyKey::Computed(b(n));
        let kinds = [
            Expression::binary(BinaryOp::Add, r(1), r(2)),
            Expression::unary(UnaryOp::Not, r(1)),
            Expression::Conditional {
                condition: b(1),
                then_expr: b(2),
                else_expr: b(3),
            },
            Expression::index(r(1), r(2)),
            Expression::call(r(1), vec![r(2), r(3)]),
            Expression::New {
                callee: b(1),
                arguments: vec![r(2)],
            },
            Expression::Array {
                elements: vec![Some(r(1)), None, Some(r(2))],
            },
            Expression::Object {
                properties: vec![ObjectProperty {
                    key: key(1),
                    value: r(2),
                }],
            },
            Expression::Assignment {
                target: Box::new(AssignTarget::Index {
                    object: r(1),
                    key: r(2),
                }),
                value: b(3),
            },
            Expression::Spread(b(1)),
            Expression::Await(b(1)),
            Expression::Yield {
                value: b(1),
                delegate: false,
            },
            Expression::TemplateLiteral {
                quasis: vec![String::new(); 3],
                expressions: vec![r(1), r(2)],
            },
            Expression::JSXElement {
                tag: b(1),
                attributes: vec![("a".into(), r(2))],
                children: vec![r(3)],
            },
        ];
        let counts = [2, 1, 3, 2, 3, 2, 2, 2, 3, 1, 1, 1, 2, 3];
        for (e, count) in kinds.iter().zip(counts) {
            let mut seen = Vec::new();
            e.for_each_child(&mut |c| seen.push(c.clone()));
            assert_eq!(seen, (1..=count).map(r).collect::<Vec<_>>(), "{e:?}");
        }
    }
}
