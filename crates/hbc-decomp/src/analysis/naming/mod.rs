mod generation;
mod registers;
mod renaming;

pub use generation::{generate_name, generate_name_from};
pub(crate) use generation::{
    infer_type_from_all_properties, infer_type_from_properties, is_role_name,
};
pub use registers::{analyze_registers, RegisterInfo, RegisterRole};
pub use renaming::{rename_registers, rename_registers_of, rename_variables_in_stmts};
