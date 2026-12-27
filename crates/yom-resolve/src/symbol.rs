//! Symbol identities, symbol tables and resolved name spans.

use std::fmt;

use yom_source::SourceSpan;

/// A module-local identifier for a declared symbol.
///
/// Symbol IDs are dense indices into a [`SymbolTable`] and are stable within
/// one resolved module. They are not globally unique across modules.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SymbolId(u32);

impl SymbolId {
    /// Creates a symbol ID from a zero-based table index.
    pub const fn from_index(index: usize) -> Self {
        Self(index as u32)
    }

    /// Returns the zero-based table index.
    pub const fn index(self) -> usize {
        self.0 as usize
    }
}

impl fmt::Display for SymbolId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "sym#{}", self.0)
    }
}

/// What a symbol declares.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SymbolKind {
    /// A compiler builtin (currently only `print`).
    Builtin,
    /// A module-level function.
    Function,
    /// A nominal struct type declaration.
    Struct,
    /// A nominal enum type declaration (P3.06).
    Enum,
    /// A method declared inside a struct.
    Method,
    /// A function parameter or method receiver.
    Parameter,
    /// A `let`/`var` local binding.
    Local,
    /// The read-only `result` pseudo-binding in non-void `ensures` clauses.
    Result,
}

/// A declared symbol.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Symbol {
    /// The symbol's dense table identifier.
    pub id: SymbolId,
    /// The declared name.
    pub name: String,
    /// The declaration kind.
    pub kind: SymbolKind,
    /// Whether assignment to the symbol is allowed (`var` only).
    pub mutable: bool,
    /// The declaration span; `None` for builtins.
    pub span: Option<SourceSpan>,
    /// Scope depth (module scope is 1).
    pub scope_depth: usize,
}

impl Symbol {
    /// Returns whether this symbol is the `print` builtin.
    pub fn is_print_builtin(&self) -> bool {
        self.kind == SymbolKind::Builtin && self.name == "print"
    }
}

/// The symbol table of one module.
#[derive(Clone, Debug)]
pub struct SymbolTable {
    symbols: Vec<Symbol>,
}

impl SymbolTable {
    /// Creates an empty symbol table.
    pub fn new() -> Self {
        Self {
            symbols: Vec::new(),
        }
    }

    /// Adds a symbol and returns its assigned ID.
    pub fn insert(
        &mut self,
        name: impl Into<String>,
        kind: SymbolKind,
        mutable: bool,
        span: Option<SourceSpan>,
        scope_depth: usize,
    ) -> SymbolId {
        let id = SymbolId::from_index(self.symbols.len());
        self.symbols.push(Symbol {
            id,
            name: name.into(),
            kind,
            mutable,
            span,
            scope_depth,
        });
        id
    }

    /// Returns the symbol with `id`, if it exists.
    pub fn get(&self, id: SymbolId) -> Option<&Symbol> {
        self.symbols
            .get(id.index())
            .filter(|symbol| symbol.id == id)
    }

    /// Returns all symbols in ID order.
    pub fn symbols(&self) -> &[Symbol] {
        &self.symbols
    }

    /// Returns the number of symbols.
    pub fn len(&self) -> usize {
        self.symbols.len()
    }

    /// Returns whether the table is empty.
    pub fn is_empty(&self) -> bool {
        self.symbols.is_empty()
    }
}

impl Default for SymbolTable {
    fn default() -> Self {
        Self::new()
    }
}

/// One resolved identifier occurrence (declaration or use).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResolvedName {
    /// The identifier's source span.
    pub span: SourceSpan,
    /// The symbol the identifier denotes.
    pub symbol: SymbolId,
}

/// The resolution result for one module.
#[derive(Clone, Debug)]
pub struct Resolution {
    symbols: SymbolTable,
    names: Vec<ResolvedName>,
}

impl Resolution {
    /// Creates an empty resolution.
    pub fn new() -> Self {
        Self {
            symbols: SymbolTable::new(),
            names: Vec::new(),
        }
    }

    /// Returns the symbol table.
    pub fn symbols(&self) -> &SymbolTable {
        &self.symbols
    }

    /// Returns all resolved name occurrences in recording order.
    pub fn names(&self) -> &[ResolvedName] {
        &self.names
    }

    /// Returns the symbol ID recorded for the identifier at `span`.
    pub fn symbol_at(&self, span: SourceSpan) -> Option<SymbolId> {
        self.names
            .iter()
            .rev()
            .find(|name| name.span == span)
            .map(|name| name.symbol)
    }

    /// Returns the symbol recorded for the identifier at `span`.
    pub fn symbol_for(&self, span: SourceSpan) -> Option<&Symbol> {
        self.symbol_at(span).and_then(|id| self.symbols.get(id))
    }

    pub(crate) fn record(&mut self, span: SourceSpan, symbol: SymbolId) {
        self.names.push(ResolvedName { span, symbol });
    }

    pub(crate) fn symbols_mut(&mut self) -> &mut SymbolTable {
        &mut self.symbols
    }
}

impl Default for Resolution {
    fn default() -> Self {
        Self::new()
    }
}
