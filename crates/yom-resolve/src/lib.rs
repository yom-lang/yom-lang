//! Name resolution and lexical scopes for Yom.
//!
//! `yom-resolve` turns an AST module into a [`Resolution`]: a [`SymbolTable`]
//! of builtins, functions, parameters and locals plus the [`SymbolId`] for
//! every declaration and name-use span. It enforces same-scope duplicate
//! rejection, allows nested-block shadowing, resolves forward/recursive
//! function calls, and reports `E2002` (undefined name) and `E2003` (duplicate
//! name). A user declaration hiding a built-in function name is accepted
//! with its user meaning and reports the non-fatal warning `W2001` once
//! per declaration (ADR-014).

mod query;
mod resolve;
mod scope;
mod symbol;

pub use query::{method_call_span_at_cursor, method_call_span_for_field, visible_symbol_ids};
pub use resolve::{
    ResolveOutput, TrustedPrivateOp, resolve_catalog_module, resolve_module,
    resolve_module_with_imports, resolve_module_with_trusted_ops,
};
pub use scope::ScopeStack;
pub use symbol::{
    ExternalFunction, ImportedModule, ModuleExport, ModuleExportKind, Resolution, ResolutionPart,
    ResolvedImport, ResolvedName, Symbol, SymbolId, SymbolKind, SymbolTable,
};
