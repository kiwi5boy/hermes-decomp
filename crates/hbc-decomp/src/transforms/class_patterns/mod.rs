mod analyzer;
mod babel;
mod builder;
mod ctor_this;
mod inlined_around;
mod inlined_derived;
mod inlined_new;
mod utils;

use crate::ir::Statement;
use analyzer::ClassAnalyzer;
pub use babel::rebuild_babel_classes;
pub use ctor_this::restore_constructor_this;
pub use inlined_new::restore_inlined_constructors;

pub fn detect_class_patterns(
    stmts: Vec<Statement>,
    file: &crate::BytecodeFile,
    format: &crate::BytecodeFormat,
    options: &crate::DecompileOptionsV2,
    closure_ctx: Option<&crate::ClosureContext>,
) -> Vec<Statement> {
    let mut analyzer = ClassAnalyzer::new(file, format, options, closure_ctx);
    analyzer.analyze(stmts)
}
