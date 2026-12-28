use crate::ir::{ClassMethod, Expression, Statement};

// Detected class information during analysis.
#[derive(Debug, Clone, Default)]
pub struct ClassBuilder {
    pub name: String,
    pub constructor: Option<Expression>,
    pub constructor_body: Option<Vec<Statement>>,
    pub constructor_params: Vec<String>,
    pub super_class: Option<Expression>,
    pub methods: Vec<ClassMethod>,
    // The variable the constructor was assigned to (`Foo = function Foo() {}`,
    // `let Foo = …`), identity included; none for a register target.
    pub var: Option<crate::ir::Var>,
    // Its `prototype` is given another object, which a class's cannot be.
    pub replaced: bool,
}
