//! Name resolution and lexical scopes for Yom.
//!
//! `yom-resolve` turns an AST module into a [`Resolution`]: a [`SymbolTable`]
//! of builtins, functions, parameters and locals plus the [`SymbolId`] for
//! every declaration and name-use span. It enforces same-scope duplicate
//! rejection, allows nested-block shadowing, resolves forward/recursive
//! function calls, and reports `E2002` (undefined name) and `E2003` (duplicate
//! name).

mod resolve;
mod scope;
mod symbol;

pub use resolve::{ResolveOutput, resolve_module};
pub use scope::ScopeStack;
pub use symbol::{Resolution, ResolvedName, Symbol, SymbolId, SymbolKind, SymbolTable};
