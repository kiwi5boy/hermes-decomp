pub(super) use crate::analysis::metro::registry::LoaderKind;

pub(super) type HoistKey = (u32, LoaderKind);

pub(super) const LOADER_NAMES: &[&str] = &["require", "importDefault", "importAll"];

// Reserved so injected bindings never shadow Metro factory roles or loaders.
pub(super) const RESERVED_BINDINGS: &[&str] = &[
    "require",
    "importDefault",
    "importAll",
    "module",
    "exports",
    "global",
    "dependencyMap",
    "default",
    "undefined",
    "arguments",
    "eval",
];
