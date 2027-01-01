//! Symbol identities, symbol tables and resolved name spans.

use std::collections::HashMap;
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
    /// A trait declaration (ADR-032).
    Trait,
    /// A method declared inside a struct.
    Method,
    /// A method signature declared inside a trait (ADR-032).
    TraitMethod,
    /// A function parameter or method receiver.
    Parameter,
    /// A `let`/`var` local binding.
    Local,
    /// The read-only `result` pseudo-binding in non-void `ensures` clauses.
    Result,
    /// An import qualifier occupying module scope (ADR-015). A module is
    /// not a value or callable; it only qualifies public exports of the
    /// imported module, and ordinary lexical bindings shadow it locally.
    Module,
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

/// The kind of public declaration exported by a module.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ModuleExportKind {
    /// Compiler declaration family. The export symbol is a family-local
    /// ordinal, never a reference into the exporting symbol table.
    IntegerConversion {
        /// Index in the ordered conversion family catalog.
        family: u8,
    },
    /// A module-level function.
    Function,
    /// A struct declaration.
    Struct,
    /// An enum declaration.
    Enum,
    /// A trait declaration.
    Trait,
}

impl ModuleExportKind {
    /// Returns the corresponding importer placeholder symbol kind.
    pub const fn symbol_kind(self) -> SymbolKind {
        match self {
            Self::Function | Self::IntegerConversion { .. } => SymbolKind::Function,
            Self::Struct => SymbolKind::Struct,
            Self::Enum => SymbolKind::Enum,
            Self::Trait => SymbolKind::Trait,
        }
    }
}

/// One public export of an imported module, named by the exporting
/// module's own resolution (ADR-015). `symbol` is meaningful only in the
/// exporting module's [`SymbolTable`]; importers never use it directly,
/// they receive a placeholder symbol of their own instead.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleExport {
    /// The exported declaration name.
    pub name: String,
    /// The export's symbol in the exporting module's table.
    pub symbol: SymbolId,
    /// The export declaration's name span in the exporting module.
    pub span: SourceSpan,
    /// The exported declaration kind.
    pub kind: ModuleExportKind,
}

/// An imported module made available to [`crate::resolve_module_with_imports`]:
/// its dotted path plus its public exports.
#[derive(Clone, Debug)]
pub struct ImportedModule {
    /// Dotted path segments, for example `["std", "math"]`.
    pub path: Vec<String>,
    /// Public exports in declaration order.
    pub exports: Vec<ModuleExport>,
}

/// One import declaration resolved in a module (ADR-015).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedImport {
    /// Dotted path segments as written.
    pub path: Vec<String>,
    /// The module-scope symbol bound to the final path segment.
    pub symbol: SymbolId,
    /// The full `import ...` span.
    pub span: SourceSpan,
    /// The qualifier (final segment) span.
    pub qualifier_span: SourceSpan,
}

impl ResolvedImport {
    /// Returns the dotted path spelling.
    pub fn dotted_path(&self) -> String {
        self.path.join(".")
    }
}

/// A placeholder symbol in an importing module for one public function of
/// an imported module (ADR-015). Qualified uses record this symbol at the
/// member span, so later stages dispatch by resolved identity and never
/// re-derive the target from the source spelling.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExternalFunction {
    /// The placeholder symbol in the importing module's table.
    pub symbol: SymbolId,
    /// The exported function name.
    pub name: String,
    /// The exporting module's dotted path segments.
    pub module_path: Vec<String>,
    /// The function's symbol in the exporting module's table.
    pub export_symbol: SymbolId,
}

/// The resolution result for one module.
#[derive(Clone, Debug)]
pub struct Resolution {
    symbols: SymbolTable,
    names: Vec<ResolvedName>,
    imports: Vec<ResolvedImport>,
    external_functions: Vec<ExternalFunction>,
    conversion_families: HashMap<SymbolId, u8>,
}

impl Resolution {
    /// Creates an empty resolution.
    pub fn new() -> Self {
        Self {
            symbols: SymbolTable::new(),
            names: Vec::new(),
            imports: Vec::new(),
            external_functions: Vec::new(),
            conversion_families: HashMap::new(),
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

    /// Returns the resolved imports in declaration order.
    pub fn imports(&self) -> &[ResolvedImport] {
        &self.imports
    }

    /// Returns the import recorded for a module-scope symbol, if any.
    pub fn import_for_symbol(&self, symbol: SymbolId) -> Option<&ResolvedImport> {
        self.imports.iter().find(|import| import.symbol == symbol)
    }

    /// Returns the dotted path of the module bound to `symbol`, if any.
    pub fn import_path(&self, symbol: SymbolId) -> Option<String> {
        self.import_for_symbol(symbol)
            .map(ResolvedImport::dotted_path)
    }

    /// Returns the external-function placeholders created for qualified
    /// uses, in first-use order.
    pub fn external_functions(&self) -> &[ExternalFunction] {
        &self.external_functions
    }

    /// Returns the external function recorded for a placeholder symbol.
    pub fn external_function(&self, symbol: SymbolId) -> Option<&ExternalFunction> {
        self.external_functions
            .iter()
            .find(|external| external.symbol == symbol)
    }

    /// The conversion family selected by a resolved importer placeholder.
    pub fn conversion_family(&self, symbol: SymbolId) -> Option<u8> {
        self.conversion_families.get(&symbol).copied()
    }

    pub(crate) fn record_conversion(&mut self, symbol: SymbolId, family: u8) {
        self.conversion_families.insert(symbol, family);
    }

    pub(crate) fn record(&mut self, span: SourceSpan, symbol: SymbolId) {
        self.names.push(ResolvedName { span, symbol });
    }

    pub(crate) fn record_import(&mut self, import: ResolvedImport) {
        self.imports.push(import);
    }

    pub(crate) fn record_external_function(&mut self, external: ExternalFunction) {
        self.external_functions.push(external);
    }

    pub(crate) fn symbols_mut(&mut self) -> &mut SymbolTable {
        &mut self.symbols
    }

    /// Builds one whole-program resolution from module-local resolutions.
    ///
    /// Symbols are appended in part order at their base index. Names,
    /// imports and external placeholders are remapped through each part's
    /// map, defaulting to `base + local index`. Extra names are appended
    /// last so cross-module rewrites at an existing span take precedence.
    pub fn merge_parts(parts: &[ResolutionPart<'_>], extra_names: &[ResolvedName]) -> Self {
        let mut merged = Self::new();
        for part in parts {
            let base = merged.symbols.len();
            for symbol in part.resolution.symbols.symbols() {
                merged.symbols.insert(
                    symbol.name.clone(),
                    symbol.kind,
                    symbol.mutable,
                    symbol.span,
                    symbol.scope_depth,
                );
            }
            let map = |symbol: SymbolId| {
                part.remap
                    .get(&symbol)
                    .copied()
                    .unwrap_or_else(|| SymbolId::from_index(base + symbol.index()))
            };
            for (&symbol, &family) in &part.resolution.conversion_families {
                merged.record_conversion(map(symbol), family);
            }
            for name in &part.resolution.names {
                merged.names.push(ResolvedName {
                    span: name.span,
                    symbol: map(name.symbol),
                });
            }
            for import in &part.resolution.imports {
                merged.imports.push(ResolvedImport {
                    path: import.path.clone(),
                    symbol: map(import.symbol),
                    span: import.span,
                    qualifier_span: import.qualifier_span,
                });
            }
            merged
                .external_functions
                .extend(part.external_functions.iter().cloned());
        }
        merged.names.extend(extra_names.iter().copied());
        merged
    }
}

/// One module-local resolution contributing to a merged program.
pub struct ResolutionPart<'a> {
    /// The module's own resolution.
    pub resolution: &'a Resolution,
    /// Cross-module symbol overrides keyed by local symbol.
    pub remap: &'a HashMap<SymbolId, SymbolId>,
    /// External placeholders retained in the merged resolution, already
    /// remapped to merged symbol IDs.
    pub external_functions: Vec<ExternalFunction>,
}

impl Default for Resolution {
    fn default() -> Self {
        Self::new()
    }
}
