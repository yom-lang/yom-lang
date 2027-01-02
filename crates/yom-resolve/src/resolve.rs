//! Name resolution over a parsed module.

use std::collections::HashMap;

use yom_ast::{
    Block, ContractClause, ContractKind, EnumDecl, Expr, ExprKind, Function, Ident, Module, Stmt,
    StmtKind, StructDecl, Test, TraitDecl, TypeExpr,
};
use yom_diagnostics::{Diagnostic, DiagnosticCode, RelatedDiagnostic, Severity};
use yom_source::SourceSpan;

use crate::scope::ScopeStack;
use crate::symbol::{
    ExternalFunction, ImportedModule, ModuleExport, ModuleExportKind, Resolution, ResolvedImport,
    SymbolId, SymbolKind,
};

/// Built-in functions predeclared in the module scope.
///
/// These names are identifiers, not keywords (ADR-014): a module-level
/// user declaration with one of these names replaces the built-in's
/// entry and reports `W2001` instead of a duplicate-name error.
const PREDECLARED_BUILTINS: [&str; 10] = [
    "print",
    "clone",
    "buffer_new",
    "buffer_push",
    "buffer_get",
    "buffer_len",
    "string_len",
    "alloc_count",
    "free_count",
    "live_allocations",
];

/// Built-in functions resolved only as fallbacks behind user
/// declarations (ADR-011), never predeclared in any scope.
/// `discard_result` joins them (ADR-019, P3.30): an ordinary user
/// binding named `discard_result` wins and confers no special
/// handling.
const FALLBACK_BUILTINS: [&str; 3] = ["len", "to_string", "discard_result"];

/// One trusted private operation a bundled module may use (ADR-020,
/// P3.23; `__slice` per ADR-027, P3.40; the `Env*` operations, the
/// `Fs*` operations per ADR-029, the `Json*` operations per
/// ADR-030, and the `Process*` operations per ADR-029 /
/// `process-host.md` plus the ADR-031 interactive-child
/// operations). These are *not* fallback
/// builtins: resolution binds one only when the driver passes the
/// matching capability for that specific trusted bundled module,
/// after ordinary lexical lookup, so entry code sees an ordinary
/// undefined name (or its own user declaration) instead. None of
/// the names is a `W2001` builtin name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TrustedPrivateOp {
    /// Write and flush UTF-8 text to the designated process stream.
    WriteStdout,
    /// Same operation, preserving stdout for program output.
    WriteStderr,
    /// Validate and copy a buffer into Yom text (std.bytes only).
    DecodeUtf8,
    /// Copy validated text into an independent byte buffer.
    EncodeUtf8,
    /// `__monotonic_ns() -> int`, bound only in the trusted
    /// `std.time` bundled source: nanoseconds from a portable
    /// monotonic origin that never decreases within a process.
    MonotonicNs,
    /// `__unix_ns() -> int`, bound only in the trusted `std.time`
    /// bundled source: nanoseconds since the Unix epoch (negative
    /// before it), from the wall clock.
    UnixNs,
    /// `__read_line() -> Result[string, InputError]`, bound only in
    /// the trusted `std.io` bundled source.
    ReadLine,
    /// `__byte_at(text: string, index: int) -> int`, bound only in
    /// the trusted `std.convert` and `std.string` bundled sources.
    ByteAt,
    /// `__slice(text: string, start: int, end: int) -> string`, bound
    /// only in the trusted `std.string` bundled source.
    Slice,
    /// `__env_args() -> Result[Arguments, EnvError]`, bound only in
    /// the trusted `std.env` bundled source (ADR-029 argument
    /// bindings checkpoint): a snapshot of the native program
    /// arguments, excluding the executable.
    EnvArgs,
    /// `__env_empty_args() -> Arguments`, bound only in the trusted
    /// `std.env` bundled source: a fresh empty argument list.
    EnvEmptyArgs,
    /// `__env_append(mut args: Arguments, move value: string)`,
    /// bound only in the trusted `std.env` bundled source: appends
    /// one owned string to the list in place.
    EnvAppend,
    /// `__env_count(args: Arguments) -> int`, bound only in the
    /// trusted `std.env` bundled source: the number of entries.
    EnvCount,
    /// `__env_at(args: Arguments, index: int) -> Option[string]`,
    /// bound only in the trusted `std.env` bundled source: a fresh
    /// owned copy of one entry, or absence out of range.
    EnvAt,
    /// `__env_get(name: string) -> Result[Option[string], EnvError]`,
    /// bound only in the trusted `std.env` bundled source (ADR-029):
    /// the value of one environment variable, or absence when unset.
    EnvGet,
    /// `__fs_read_text(path: string) -> Result[string, FileError]`,
    /// bound only in the trusted `std.fs` bundled source (ADR-029):
    /// the whole UTF-8 text contents of one file.
    FsReadText,
    /// `__fs_write_text(path: string, text: string) ->
    /// Result[void, FileError]`, bound only in the trusted `std.fs`
    /// bundled source: create or truncate one file with the given
    /// UTF-8 text and flush it.
    FsWriteText,
    /// `__json_parse(text: string) -> Result[JsonValue, JsonError]`,
    /// bound only in the trusted `std.json` bundled source
    /// (ADR-030): validate and parse one JSON text.
    JsonParse,
    /// `__json_serialize(value: JsonValue) -> string`, bound only in
    /// the trusted `std.json` bundled source: the canonical compact
    /// serialization of one value.
    JsonSerialize,
    /// `__json_field(value: JsonValue, key: string) ->
    /// Result[Option[JsonValue], JsonError]`, bound only in the
    /// trusted `std.json` bundled source: one owned object member
    /// subtree, or absence when missing.
    JsonField,
    /// `__json_at(value: JsonValue, index: int) ->
    /// Result[Option[JsonValue], JsonError]`, bound only in the
    /// trusted `std.json` bundled source: one owned array element
    /// subtree, or absence out of range.
    JsonAt,
    /// `__json_as_string(value: JsonValue) ->
    /// Result[string, JsonError]`, bound only in the trusted
    /// `std.json` bundled source: the decoded JSON string.
    JsonAsString,
    /// `__json_as_int(value: JsonValue) -> Result[int, JsonError]`,
    /// bound only in the trusted `std.json` bundled source: the
    /// exact integer of a JSON integer token.
    JsonAsInt,
    /// `__json_as_bool(value: JsonValue) -> Result[bool, JsonError]`,
    /// bound only in the trusted `std.json` bundled source: the
    /// boolean of a JSON boolean value.
    JsonAsBool,
    /// `__json_is_null(value: JsonValue) -> bool`, bound only in the
    /// trusted `std.json` bundled source: whether the value is
    /// present JSON null.
    JsonIsNull,
    /// `__process_run(executable: string, args: Arguments) ->
    /// Result[ProcessOutput, ProcessError]`, bound only in the
    /// trusted `std.process` bundled source (ADR-029): run one
    /// child process directly (no shell, no `PATH` search) and
    /// capture its separated stdout/stderr and termination.
    ProcessRun,
    /// `__process_stdout(output: ProcessOutput) -> buffer`, bound
    /// only in the trusted `std.process` bundled source: an
    /// independent copy of the captured stdout bytes.
    ProcessStdout,
    /// `__process_stderr(output: ProcessOutput) -> buffer`, bound
    /// only in the trusted `std.process` bundled source: an
    /// independent copy of the captured stderr bytes.
    ProcessStderr,
    /// `__process_status(output: ProcessOutput) -> Termination`,
    /// bound only in the trusted `std.process` bundled source: the
    /// child's `Exited(int)` / `Signaled(int)` termination.
    ProcessStatus,
    /// `__process_run_with_limit(executable: string, args:
    /// Arguments, max_bytes: int) -> Result[ProcessOutput,
    /// ProcessError]`, bound only in the trusted `std.process`
    /// bundled source: like `ProcessRun` with a caller-supplied
    /// per-stream capture limit (`max_bytes`).
    ProcessRunWithLimit,
    /// `__process_run_streamed(executable: string, args:
    /// Arguments) -> Result[ProcessOutput, ProcessError]`, bound
    /// only in the trusted `std.process` bundled source: like
    /// `ProcessRun` but streaming (empty captured streams; the
    /// result carries the termination status).
    ProcessRunStreamed,
    /// `__process_spawn(executable: string, args: Arguments) ->
    /// Result[Child, ProcessError]`, bound only in the trusted
    /// `std.process` bundled source (ADR-031): launch one
    /// interactive child process directly (no shell, no `PATH`
    /// search) and take its sealed owner.
    ProcessSpawn,
    /// `__process_pump(mut child: Child, input: buffer, offset:
    /// int, timeout_ms: int) -> Result[int, ProcessError]`,
    /// bound only in the trusted `std.process` bundled source
    /// (ADR-031): one duplex step for a live child.
    ProcessPump,
    /// `__process_stdout_chunk(child: Child) -> buffer`, bound
    /// only in the trusted `std.process` bundled source: an
    /// independent copy of the child's latest stdout chunk.
    ProcessStdoutChunk,
    /// `__process_stderr_chunk(child: Child) -> buffer`, bound
    /// only in the trusted `std.process` bundled source: an
    /// independent copy of the child's latest stderr chunk.
    ProcessStderrChunk,
    /// `__process_close_stdin(mut child: Child) ->
    /// Result[void, ProcessError]`, bound only in the trusted
    /// `std.process` bundled source: close the child's stdin
    /// idempotently before finalization.
    ProcessCloseStdin,
    /// `__process_exited(child: Child) -> bool`, bound only in
    /// the trusted `std.process` bundled source: whether the
    /// child's direct exit has been observed.
    ProcessExited,
    /// `__process_done(child: Child) -> bool`, bound only in the
    /// trusted `std.process` bundled source: whether the child
    /// has exited and both outputs have reached EOF.
    ProcessDone,
    /// `__process_finish(mut child: Child) ->
    /// Result[Termination, ProcessError]`, bound only in the
    /// trusted `std.process` bundled source: finalize a done
    /// child and return its cached termination.
    ProcessFinish,
    /// `__process_cancel(mut child: Child) ->
    /// Result[Termination, ProcessError]`, bound only in the
    /// trusted `std.process` bundled source: close the pipes,
    /// terminate a still-live direct child and return its
    /// termination.
    ProcessCancel,
    /// `__process_stdin_closed(child: Child) -> bool`, bound only
    /// in the trusted `std.process` bundled source: whether the
    /// child's stdin is closed.
    ProcessStdinClosed,
    /// ADR-046: `__fs_read_bytes`.
    FsReadBytes,
    /// ADR-046: `__fs_write_bytes`.
    FsWriteBytes,
    /// ADR-046: `__buffer_store`.
    BufferStore,
    /// ADR-046: `__buffer_reserve`.
    BufferReserve,
    /// ADR-046: `__buffer_append_range`.
    BufferAppendRange,
    /// ADR-046: `__buffer_copy_within`.
    BufferCopyWithin,
}

impl TrustedPrivateOp {
    /// The source spelling bound in the trusted module.
    pub const fn name(self) -> &'static str {
        match self {
            Self::DecodeUtf8 => "__decode_utf8",
            Self::WriteStdout => "__write_stdout",
            Self::WriteStderr => "__write_stderr",
            Self::EncodeUtf8 => "__encode_utf8",
            Self::MonotonicNs => "__monotonic_ns",
            Self::UnixNs => "__unix_ns",
            Self::ReadLine => "__read_line",
            Self::ByteAt => "__byte_at",
            Self::Slice => "__slice",
            Self::EnvArgs => "__env_args",
            Self::EnvEmptyArgs => "__env_empty_args",
            Self::EnvAppend => "__env_append",
            Self::EnvCount => "__env_count",
            Self::EnvAt => "__env_at",
            Self::EnvGet => "__env_get",
            Self::FsReadBytes => "__fs_read_bytes",
            Self::FsWriteBytes => "__fs_write_bytes",
            Self::BufferStore => "__buffer_store",
            Self::BufferReserve => "__buffer_reserve",
            Self::BufferAppendRange => "__buffer_append_range",
            Self::BufferCopyWithin => "__buffer_copy_within",
            Self::FsReadText => "__fs_read_text",
            Self::FsWriteText => "__fs_write_text",
            Self::JsonParse => "__json_parse",
            Self::JsonSerialize => "__json_serialize",
            Self::JsonField => "__json_field",
            Self::JsonAt => "__json_at",
            Self::JsonAsString => "__json_as_string",
            Self::JsonAsInt => "__json_as_int",
            Self::JsonAsBool => "__json_as_bool",
            Self::JsonIsNull => "__json_is_null",
            Self::ProcessRun => "__process_run",
            Self::ProcessStdout => "__process_stdout",
            Self::ProcessStderr => "__process_stderr",
            Self::ProcessStatus => "__process_status",
            Self::ProcessRunWithLimit => "__process_run_with_limit",
            Self::ProcessRunStreamed => "__process_run_streamed",
            Self::ProcessSpawn => "__process_spawn",
            Self::ProcessPump => "__process_pump",
            Self::ProcessStdoutChunk => "__process_stdout_chunk",
            Self::ProcessStderrChunk => "__process_stderr_chunk",
            Self::ProcessCloseStdin => "__process_close_stdin",
            Self::ProcessExited => "__process_exited",
            Self::ProcessDone => "__process_done",
            Self::ProcessFinish => "__process_finish",
            Self::ProcessCancel => "__process_cancel",
            Self::ProcessStdinClosed => "__process_stdin_closed",
        }
    }
}

/// Returns whether `name` denotes a compiler-provided built-in
/// function, in either the predeclared or the fallback set.
fn is_builtin_name(name: &str) -> bool {
    PREDECLARED_BUILTINS.contains(&name) || FALLBACK_BUILTINS.contains(&name)
}

/// The result of resolving one module.
#[derive(Clone, Debug)]
pub struct ResolveOutput {
    /// The symbol table and resolved name spans.
    pub resolution: Resolution,
    /// Resolution diagnostics: errors (`E2002`, `E2003`) and the
    /// non-fatal shadow warnings (`W2001`, ADR-014).
    pub diagnostics: Vec<Diagnostic>,
}

impl ResolveOutput {
    /// Returns whether any resolution *error* was reported.
    ///
    /// Warnings (`W2001`) do not make resolution fail: the shadowing
    /// declaration keeps its user meaning and later stages run.
    pub fn has_errors(&self) -> bool {
        self.diagnostics
            .iter()
            .any(|diagnostic| diagnostic.severity == Severity::Error)
    }
}

/// Resolves names in `module`, producing a symbol table, resolved spans and
/// diagnostics.
///
/// Resolution is resilient: after an undefined or duplicate name it records
/// what it can and continues so multiple diagnostics can be reported. The
/// driver stops before type checking when [`ResolveOutput::has_errors`] is
/// true.
pub fn resolve_module(module: &Module) -> ResolveOutput {
    // Legacy single-module entry point: no import context is supplied,
    // so `import` declarations are not bound or diagnosed here (their
    // preserved HIR/AST shape is asserted by downstream tests). The
    // driver always uses `resolve_module_with_imports`, which is
    // fail-closed for unbound imports.
    let mut resolver = Resolver::legacy();
    resolver.resolve_module(module);
    ResolveOutput {
        resolution: resolver.resolution,
        diagnostics: resolver.diagnostics,
    }
}

/// Resolves `module` with the imported modules the driver made available
/// (ADR-015): each `import` declaration binds its final path segment in
/// module scope, and a qualified use `qualifier.export` records a
/// placeholder [`ExternalFunction`] symbol for the exported declaration.
/// An import with no matching [`ImportedModule`] is `E2024`; a missing or
/// private export is `E2024` at the member span. Modules resolved this
/// way keep their own symbol tables: placeholders are local identities,
/// and the exporter-side symbol is carried on the placeholder record for
/// the driver to bind after checking.
pub fn resolve_module_with_imports(module: &Module, imports: &[ImportedModule]) -> ResolveOutput {
    let mut resolver = Resolver::with_imports(imports);
    resolver.resolve_module(module);
    ResolveOutput {
        resolution: resolver.resolution,
        diagnostics: resolver.diagnostics,
    }
}

/// Resolves a trusted bundled module with an explicit private-operation
/// capability (ADR-020, P3.23).
///
/// Only the operations named in `trusted_ops` are bound, and only
/// after ordinary lexical lookup fails, as dedicated builtin symbols
/// dispatched later by resolved identity. This is the sole path that
/// can bind `__read_line`/`__byte_at`/`__slice`: the driver passes it
/// solely for the trusted `std.io`/`std.convert`/`std.string` catalog
/// sources, keyed by catalog identity (never by a matching filesystem
/// path), and entry modules always resolve without any capability.
pub fn resolve_module_with_trusted_ops(
    module: &Module,
    trusted_ops: &[TrustedPrivateOp],
) -> ResolveOutput {
    resolve_catalog_module(module, &[], trusted_ops)
}

/// Resolve direct public imports independently of the defining source's grants.
pub fn resolve_catalog_module(
    module: &Module,
    imports: &[ImportedModule],
    trusted_ops: &[TrustedPrivateOp],
) -> ResolveOutput {
    let mut resolver = Resolver::with_imports(imports);
    resolver.trusted_ops = trusted_ops.to_vec();
    resolver.resolve_module(module);
    ResolveOutput {
        resolution: resolver.resolution,
        diagnostics: resolver.diagnostics,
    }
}

/// Runtime view of one [`ImportedModule`] binding while resolving.
struct ImportBinding {
    /// Dotted path segments.
    path: Vec<String>,
    /// Public exports by name.
    exports: Vec<ModuleExport>,
}

struct Resolver {
    resolution: Resolution,
    scopes: ScopeStack,
    diagnostics: Vec<Diagnostic>,
    /// Imported modules available to this module, in caller order.
    import_bindings: Vec<ImportBinding>,
    /// Whether an import context was supplied at all. Legacy
    /// single-module resolution (`resolve_module`) supplies none and
    /// leaves `import` declarations unbound, exactly as before
    /// ADR-015; an explicitly supplied (even empty) context is
    /// fail-closed with `E2024` per unbound import.
    import_context: bool,
    /// Module-scope symbol -> index into `import_bindings`, for the
    /// imports this module actually declared (in declaration order).
    declared_imports: Vec<(SymbolId, usize)>,
    /// Placeholder cache keyed by (module symbol, exporter-local symbol):
    /// repeated qualified uses of one export share one placeholder.
    external_placeholders: HashMap<(SymbolId, SymbolId), SymbolId>,
    conversion_placeholders: HashMap<(SymbolId, u8), SymbolId>,
    /// Lazily created fallback builtin symbols for `len` and
    /// `to_string` (ADR-011). Unlike the older reserved builtins these
    /// names are not predeclared in the module scope: a use resolves
    /// to the builtin only when no user declaration (module function,
    /// struct, parameter or local) is visible, so existing programs
    /// that named their own `len`/`to_string` keep their meaning.
    fallback_builtins: HashMap<String, SymbolId>,
    /// Trusted private operations this resolution may bind (ADR-020):
    /// empty for entry and ordinary modules, one capability for a
    /// trusted bundled source. Lazily created builtin symbols keyed
    /// by operation, mirroring `fallback_builtins` but capability-gated.
    trusted_ops: Vec<TrustedPrivateOp>,
    trusted_op_symbols: HashMap<TrustedPrivateOp, SymbolId>,
}

impl Resolver {
    fn legacy() -> Self {
        Self::from_context(None)
    }

    fn with_imports(imports: &[ImportedModule]) -> Self {
        Self::from_context(Some(imports))
    }

    fn from_context(imports: Option<&[ImportedModule]>) -> Self {
        Self {
            resolution: Resolution::new(),
            scopes: ScopeStack::new(),
            diagnostics: Vec::new(),
            import_context: imports.is_some(),
            import_bindings: imports
                .unwrap_or_default()
                .iter()
                .map(|import| ImportBinding {
                    path: import.path.clone(),
                    exports: import.exports.clone(),
                })
                .collect(),
            declared_imports: Vec::new(),
            external_placeholders: HashMap::new(),
            conversion_placeholders: HashMap::new(),
            fallback_builtins: HashMap::new(),
            trusted_ops: Vec::new(),
            trusted_op_symbols: HashMap::new(),
        }
    }

    fn check_type_params(&mut self, params: &[Ident]) {
        let mut seen = HashMap::new();
        for param in params {
            if param.name == "Self" {
                self.diagnostics.push(
                    Diagnostic::error(
                        DiagnosticCode::BUILTIN_TYPE_REDEFINED,
                        "`Self` is a built-in type name and cannot be used as a type parameter",
                    )
                    .with_span(param.span),
                );
                continue;
            }
            if let Some(previous) = seen.insert(&param.name, param.span) {
                self.diagnostics.push(
                    Diagnostic::error(
                        DiagnosticCode::DUPLICATE_NAME,
                        format!("duplicate type parameter `{}`", param.name),
                    )
                    .with_span(param.span)
                    .with_related(RelatedDiagnostic::new(
                        "first declared here",
                        Some(previous),
                    )),
                );
                return;
            }
        }
    }

    fn resolve_module(&mut self, module: &Module) {
        // Module scope (depth 1) holds the builtin, all functions, and is the
        // outer scope seen from function/test scopes.
        self.scopes.push_scope();
        for name in PREDECLARED_BUILTINS {
            let builtin =
                self.resolution
                    .symbols_mut()
                    .insert(name, SymbolKind::Builtin, false, None, 1);
            let _ = self.scopes.declare(name, builtin);
        }

        // Imports occupy module-scope names (ADR-015) before any user
        // declaration is predeclared, so a duplicate import or a
        // top-level declaration colliding with a qualifier is `E2003`
        // in either source order.
        if self.import_context {
            for import in &module.imports {
                self.declare_import(import);
            }
        }

        // Predeclare structs, their methods, and module functions so calls can
        // refer forward and recurse.
        for structure in &module.structs {
            self.check_type_params(&structure.type_params);
            self.declare(&structure.name, SymbolKind::Struct, false, true);
            for method in &structure.methods {
                let symbol = self.resolution.symbols_mut().insert(
                    format!("{}.{}", structure.name.name, method.name.name),
                    SymbolKind::Method,
                    false,
                    Some(method.name.span),
                    self.scopes.depth(),
                );
                self.resolution.record(method.name.span, symbol);
            }
        }
        for enumeration in &module.enums {
            self.check_type_params(&enumeration.type_params);
            self.declare(&enumeration.name, SymbolKind::Enum, false, true);
        }
        for declaration in &module.traits {
            self.check_type_params(&declaration.type_params);
            self.declare(&declaration.name, SymbolKind::Trait, false, true);
            for method in &declaration.methods {
                let symbol = self.resolution.symbols_mut().insert(
                    format!("{}.{}", declaration.name.name, method.name.name),
                    SymbolKind::TraitMethod,
                    false,
                    Some(method.name.span),
                    self.scopes.depth(),
                );
                self.resolution.record(method.name.span, symbol);
            }
        }
        for implementation in &module.impls {
            self.check_type_params(&implementation.type_params);
            for bounds in &implementation.type_param_bounds {
                for bound in bounds {
                    self.resolve_type_expr(bound);
                }
            }
            self.resolve_type_expr(&implementation.trait_ref);
            self.resolve_type_expr(&implementation.target);
            if let Some(symbol) = self.scopes.lookup(&implementation.trait_ref.name.name)
                && self
                    .resolution
                    .symbols()
                    .get(symbol)
                    .is_some_and(|info| info.kind == SymbolKind::Trait)
            {
                self.resolution
                    .record(implementation.trait_ref.name.span, symbol);
            }
            if let Some(symbol) = self.scopes.lookup(&implementation.target.name.name)
                && self
                    .resolution
                    .symbols()
                    .get(symbol)
                    .is_some_and(|info| info.kind == SymbolKind::Struct)
            {
                self.resolution
                    .record(implementation.target.name.span, symbol);
            }
            for method in &implementation.methods {
                let symbol = self.resolution.symbols_mut().insert(
                    format!("{}.{}", implementation.target.name.name, method.name.name),
                    SymbolKind::Method,
                    false,
                    Some(method.name.span),
                    self.scopes.depth(),
                );
                self.resolution.record(method.name.span, symbol);
            }
        }
        for function in &module.functions {
            self.check_type_params(&function.type_params);
            self.declare(&function.name, SymbolKind::Function, false, true);
        }

        // Test names share a textual namespace for deterministic test reports.
        let mut test_names: HashMap<String, SourceSpan> = HashMap::new();
        for test in &module.tests {
            if let Some(previous) = test_names.get(&test.name).copied() {
                let span = test.name_span;
                let name = test.name.clone();
                self.diagnostics.push(
                    Diagnostic::error(
                        DiagnosticCode::DUPLICATE_NAME,
                        format!("duplicate test name `{name}`"),
                    )
                    .with_span(span)
                    .with_related(RelatedDiagnostic::new(
                        format!("previous test `{name}` declared here"),
                        Some(previous),
                    )),
                );
            } else {
                test_names.insert(test.name.clone(), test.name_span);
            }
        }

        for enumeration in &module.enums {
            self.resolve_enum(enumeration);
        }
        for structure in &module.structs {
            self.resolve_struct(structure);
        }
        for declaration in &module.traits {
            self.resolve_trait(declaration);
        }
        for implementation in &module.impls {
            for method in &implementation.methods {
                self.resolve_function(method);
            }
        }
        for function in &module.functions {
            self.resolve_function(function);
        }
        for test in &module.tests {
            self.resolve_test(test);
        }
        self.scopes.pop_scope();
    }

    /// Binds one `import path` declaration in module scope (ADR-015).
    ///
    /// The qualifier is the final path segment. An import whose path has
    /// no [`ImportedModule`] binding is `E2024` (fail-closed for direct
    /// callers; the driver reports unknown imports the same way before
    /// resolution). A duplicate qualifier — a repeated import or a
    /// predeclared built-in of the same name — is `E2003`; imports never
    /// hide built-ins through the `W2001` path, because a module binding
    /// is not a user declaration that could keep its own meaning there.
    fn declare_import(&mut self, import: &yom_ast::Import) {
        let path: Vec<String> = import.path.iter().map(|part| part.name.clone()).collect();
        let dotted = path.join(".");
        let binding_index = self
            .import_bindings
            .iter()
            .position(|binding| binding.path == path);
        if binding_index.is_none() {
            let available: Vec<String> = self
                .import_bindings
                .iter()
                .map(|binding| binding.path.join("."))
                .collect();
            let guidance = if available.is_empty() {
                "no bundled modules are available to this resolution".to_owned()
            } else {
                format!("available modules: {}", available.join(", "))
            };
            self.diagnostics.push(
                Diagnostic::error(
                    DiagnosticCode::UNKNOWN_MODULE,
                    format!("unknown module `{dotted}`; {guidance}"),
                )
                .with_span(import.span),
            );
        }
        let Some(qualifier) = import.path.last() else {
            return;
        };
        let symbol = self.resolution.symbols_mut().insert(
            qualifier.name.clone(),
            SymbolKind::Module,
            false,
            Some(qualifier.span),
            self.scopes.depth(),
        );
        self.resolution.record(qualifier.span, symbol);
        self.resolution.record_import(ResolvedImport {
            path: path.clone(),
            symbol,
            span: import.span,
            qualifier_span: qualifier.span,
        });
        match self.scopes.declare(qualifier.name.clone(), symbol) {
            Ok(()) => {
                if let Some(index) = binding_index {
                    self.declared_imports.push((symbol, index));
                }
            }
            Err(existing) => {
                let mut diagnostic = Diagnostic::error(
                    DiagnosticCode::DUPLICATE_NAME,
                    format!(
                        "duplicate declaration of `{}` in the same scope",
                        qualifier.name
                    ),
                )
                .with_span(qualifier.span);
                if let Some(previous) = self
                    .resolution
                    .symbols()
                    .get(existing)
                    .and_then(|symbol| symbol.span)
                {
                    diagnostic = diagnostic.with_related(RelatedDiagnostic::new(
                        format!("previous declaration of `{}` here", qualifier.name),
                        Some(previous),
                    ));
                }
                self.diagnostics.push(diagnostic);
            }
        }
    }

    /// Resolves `object.field` when `object` is exactly a name that
    /// resolves (innermost binding first, so ordinary lexical bindings
    /// shadow it) to an import qualifier (ADR-015). Returns whether the
    /// member was handled as a module export reference.
    ///
    /// A found public export records a placeholder external-function
    /// symbol at the member span; a missing or private export is `E2024`
    /// at the member span. The object name itself records the module
    /// symbol, exactly like any other resolved use.
    fn resolve_module_member(&mut self, object: &Expr, field: &Ident) -> bool {
        let ExprKind::Name(ident) = &object.kind else {
            return false;
        };
        self.resolve_module_member_ident(ident, field).is_some()
    }

    fn resolve_module_member_ident(&mut self, ident: &Ident, field: &Ident) -> Option<bool> {
        let symbol = self.scopes.lookup(&ident.name)?;
        let is_module = self
            .resolution
            .symbols()
            .get(symbol)
            .is_some_and(|entry| entry.kind == SymbolKind::Module);
        if !is_module {
            return None;
        }
        let Some(binding_index) = self
            .declared_imports
            .iter()
            .find(|(declared, _)| *declared == symbol)
            .map(|(_, index)| *index)
        else {
            // The qualifier was declared but had no binding (already
            // reported `E2024` at the import); record the use without
            // cascading a second diagnostic per member.
            self.resolution.record(ident.span, symbol);
            return Some(true);
        };
        self.resolution.record(ident.span, symbol);
        let binding = &self.import_bindings[binding_index];
        let export = binding
            .exports
            .iter()
            .find(|export| export.name == field.name)
            .cloned();
        let dotted = binding.path.join(".");
        let module_path = binding.path.clone();
        match export {
            Some(export) => {
                let placeholder = self.external_placeholder(symbol, &module_path, &export, field);
                self.resolution.record(field.span, placeholder);
            }
            None => {
                self.diagnostics.push(
                    Diagnostic::error(
                        DiagnosticCode::UNKNOWN_MODULE,
                        format!(
                            "module `{dotted}` has no public export `{}`; \
                             private helpers are visible only inside their own module",
                            field.name
                        ),
                    )
                    .with_span(field.span),
                );
            }
        }
        Some(true)
    }

    /// Returns the placeholder symbol for one export, creating and
    /// recording it on first use.
    fn external_placeholder(
        &mut self,
        module_symbol: SymbolId,
        module_path: &[String],
        export: &ModuleExport,
        field: &Ident,
    ) -> SymbolId {
        if let ModuleExportKind::IntegerConversion { family } = export.kind {
            let key = (module_symbol, family);
            if let Some(symbol) = self.conversion_placeholders.get(&key) {
                return *symbol;
            }
            let symbol = self.resolution.symbols_mut().insert(
                export.name.clone(),
                SymbolKind::Function,
                false,
                Some(field.span),
                1,
            );
            self.conversion_placeholders.insert(key, symbol);
            self.resolution.record_conversion(symbol, family);
            return symbol;
        }
        let key = (module_symbol, export.symbol);
        if let Some(symbol) = self.external_placeholders.get(&key) {
            return *symbol;
        }
        let symbol = self.resolution.symbols_mut().insert(
            export.name.clone(),
            export.kind.symbol_kind(),
            false,
            Some(field.span),
            1,
        );
        self.external_placeholders.insert(key, symbol);
        if export.kind == ModuleExportKind::Function {
            self.resolution.record_external_function(ExternalFunction {
                symbol,
                name: export.name.clone(),
                module_path: module_path.to_vec(),
                export_symbol: export.symbol,
            });
        }
        symbol
    }

    fn resolve_type_expr(&mut self, ty: &TypeExpr) {
        if let Some(array) = &ty.array {
            self.resolve_type_expr(&array.element);
            return;
        }
        for arg in ty.type_args.as_deref().unwrap_or_default() {
            self.resolve_type_expr(arg);
        }
        let Some(qualifier) = &ty.qualifier else {
            return;
        };
        let Some(module_symbol) = self.scopes.lookup(&qualifier.name) else {
            self.diagnostics.push(
                Diagnostic::error(
                    DiagnosticCode::UNKNOWN_MODULE,
                    format!("unknown imported module `{}`", qualifier.name),
                )
                .with_span(qualifier.span),
            );
            return;
        };
        if !self
            .resolution
            .symbols()
            .get(module_symbol)
            .is_some_and(|entry| entry.kind == SymbolKind::Module)
        {
            self.diagnostics.push(
                Diagnostic::error(
                    DiagnosticCode::UNKNOWN_MODULE,
                    format!("`{}` is not an imported module", qualifier.name),
                )
                .with_span(qualifier.span),
            );
            return;
        }
        let Some(binding_index) = self
            .declared_imports
            .iter()
            .find(|(declared, _)| *declared == module_symbol)
            .map(|(_, index)| *index)
        else {
            return;
        };
        let binding = &self.import_bindings[binding_index];
        let Some(export) = binding
            .exports
            .iter()
            .find(|export| export.name == ty.name.name)
        else {
            self.diagnostics.push(
                Diagnostic::error(
                    DiagnosticCode::UNKNOWN_MODULE,
                    format!(
                        "module `{}` has no public export `{}`; \
                         private declarations are visible only inside their own module",
                        binding.path.join("."),
                        ty.name.name
                    ),
                )
                .with_span(ty.name.span),
            );
            return;
        };
        if !matches!(
            export.kind,
            ModuleExportKind::Struct | ModuleExportKind::Enum | ModuleExportKind::Trait
        ) {
            self.diagnostics.push(
                Diagnostic::error(
                    DiagnosticCode::UNKNOWN_MODULE,
                    format!(
                        "export `{}` of module `{}` is not a type or trait",
                        export.name,
                        binding.path.join(".")
                    ),
                )
                .with_span(ty.name.span),
            );
        }
    }

    fn resolve_enum(&mut self, enumeration: &EnumDecl) {
        for bounds in &enumeration.type_param_bounds {
            for bound in bounds {
                self.resolve_type_expr(bound);
            }
        }
        for variant in &enumeration.variants {
            for payload in &variant.payload {
                self.resolve_type_expr(payload);
            }
        }
    }

    fn resolve_trait(&mut self, declaration: &TraitDecl) {
        for bounds in &declaration.type_param_bounds {
            for bound in bounds {
                self.resolve_type_expr(bound);
            }
        }
        for supertrait in &declaration.supertraits {
            self.resolve_type_expr(supertrait);
            if let Some(symbol) = self.scopes.lookup(&supertrait.name.name)
                && self
                    .resolution
                    .symbols()
                    .get(symbol)
                    .is_some_and(|info| info.kind == SymbolKind::Trait)
            {
                self.resolution.record(supertrait.name.span, symbol);
            }
        }
        for method in &declaration.methods {
            for param in &method.params {
                self.resolve_type_expr(&param.ty);
            }
            if let Some(return_type) = &method.return_type {
                self.resolve_type_expr(return_type);
            }
            self.scopes.push_scope();
            if let Some(receiver) = method.receiver {
                let self_symbol = self.resolution.symbols_mut().insert(
                    "self",
                    SymbolKind::Parameter,
                    receiver.mode == yom_ast::ReceiverMode::Mut,
                    Some(receiver.span),
                    self.scopes.depth(),
                );
                self.resolution.record(receiver.span, self_symbol);
                let _ = self.scopes.declare("self", self_symbol);
            }
            for param in &method.params {
                self.declare(
                    &param.name,
                    SymbolKind::Parameter,
                    param.mode == yom_ast::ParamMode::Mut,
                    true,
                );
            }
            let non_void = method
                .return_type
                .as_ref()
                .is_some_and(|ty| ty.name.name != "void");
            let mut result_symbol: Option<SymbolId> = None;
            for clause in &method.contracts {
                let allow_result = non_void && clause.kind == ContractKind::Ensures;
                self.resolve_contract_clause(clause, allow_result, &mut result_symbol);
            }
            self.scopes.pop_scope();
        }
    }

    fn resolve_struct(&mut self, structure: &StructDecl) {
        for bounds in &structure.type_param_bounds {
            for bound in bounds {
                self.resolve_type_expr(bound);
            }
        }
        for field in &structure.fields {
            self.resolve_type_expr(&field.ty);
            if let Some(default) = &field.default {
                self.resolve_expr(default);
            }
        }
        if !structure.invariants.is_empty() {
            self.scopes.push_scope();
            let self_symbol = self.resolution.symbols_mut().insert(
                "self",
                SymbolKind::Parameter,
                false,
                Some(structure.name.span),
                self.scopes.depth(),
            );
            let _ = self.scopes.declare("self", self_symbol);
            for invariant in &structure.invariants {
                self.resolution.record(invariant.span, self_symbol);
                self.resolve_expr(&invariant.expr);
            }
            self.scopes.pop_scope();
        }
        for method in &structure.methods {
            self.resolve_function(method);
        }
    }

    fn resolve_function(&mut self, function: &Function) {
        for bounds in &function.type_param_bounds {
            for bound in bounds {
                self.resolve_type_expr(bound);
            }
        }
        for param in &function.params {
            self.resolve_type_expr(&param.ty);
        }
        if let Some(return_type) = &function.return_type {
            self.resolve_type_expr(return_type);
        }
        self.scopes.push_scope();
        if let Some(receiver) = function.receiver {
            let self_symbol = self.resolution.symbols_mut().insert(
                "self",
                SymbolKind::Parameter,
                receiver.mode == yom_ast::ReceiverMode::Mut,
                Some(receiver.span),
                self.scopes.depth(),
            );
            self.resolution.record(receiver.span, self_symbol);
            let _ = self.scopes.declare("self", self_symbol);
        }
        for param in &function.params {
            // A `mut` parameter is a mutable binding inside the callee
            // (like a `var` local / `mut self` receiver); read and `take`
            // parameters keep the immutable parameter binding. Ownership
            // of a `take` parameter is tracked by mode in later passes.
            self.declare(
                &param.name,
                SymbolKind::Parameter,
                param.mode == yom_ast::ParamMode::Mut,
                true,
            );
        }
        // Contract clauses see parameters plus the read-only `result`
        // pseudo-binding in ensures of non-void functions. Body locals are not
        // in scope because clauses are resolved before the body.
        let non_void = function
            .return_type
            .as_ref()
            .is_some_and(|ty| ty.name.name != "void");
        let mut result_symbol: Option<SymbolId> = None;
        for clause in &function.contracts {
            let allow_result = non_void && clause.kind == ContractKind::Ensures;
            self.resolve_contract_clause(clause, allow_result, &mut result_symbol);
        }
        // Parameters and the top-level body statements share one scope; only
        // nested blocks push additional scopes.
        self.resolve_block(&function.body, false);
        self.scopes.pop_scope();
    }

    fn resolve_contract_clause(
        &mut self,
        clause: &ContractClause,
        allow_result: bool,
        result_symbol: &mut Option<SymbolId>,
    ) {
        // An outcome selector (`Result.<tag>:` on `ensures`, P3.32,
        // ADR-025) is contextual syntax, not a value lookup: `Result`
        // and the tag are never resolved as names here (a user enum or
        // binding named `Result` does not change the selector), and
        // ordinary resolution below still applies inside the predicate
        // of every clause, selected or not.
        self.resolve_contract_expr(&clause.expr, allow_result, result_symbol);
    }

    fn resolve_contract_expr(
        &mut self,
        expr: &Expr,
        allow_result: bool,
        result_symbol: &mut Option<SymbolId>,
    ) {
        match &expr.kind {
            ExprKind::IntLit(_)
            | ExprKind::FloatLit(_)
            | ExprKind::BoolLit(_)
            | ExprKind::StringLit(_) => {}
            ExprKind::Name(ident) => {
                if ident.name == "result" {
                    if allow_result {
                        let symbol = match *result_symbol {
                            Some(symbol) => symbol,
                            None => {
                                let symbol = self.resolution.symbols_mut().insert(
                                    "result",
                                    SymbolKind::Result,
                                    false,
                                    None,
                                    self.scopes.depth(),
                                );
                                *result_symbol = Some(symbol);
                                symbol
                            }
                        };
                        self.resolution.record(ident.span, symbol);
                    } else if let Some(symbol) = self.scopes.lookup("result") {
                        self.resolution.record(ident.span, symbol);
                    } else {
                        self.diagnostics.push(
                            Diagnostic::error(
                                DiagnosticCode::RESULT_OUT_OF_SCOPE,
                                "`result` is only available in `ensures` of a non-void function",
                            )
                            .with_span(ident.span),
                        );
                    }
                } else {
                    self.resolve_name_use(ident);
                }
            }
            ExprKind::Unary { operand, .. } => {
                self.resolve_contract_expr(operand, allow_result, result_symbol);
            }
            ExprKind::Binary { left, right, .. } => {
                self.resolve_contract_expr(left, allow_result, result_symbol);
                self.resolve_contract_expr(right, allow_result, result_symbol);
            }
            ExprKind::Call {
                type_args,
                callee,
                args,
            } => {
                if let Some(type_args) = type_args {
                    for ty in type_args.iter() {
                        self.resolve_type_expr(ty);
                    }
                }
                self.resolve_contract_expr(callee, allow_result, result_symbol);
                for arg in args {
                    self.resolve_contract_expr(arg, allow_result, result_symbol);
                }
            }
            ExprKind::Member { object, field } => {
                // A qualified module call in a contract resolves its
                // export exactly like an ordinary one, so the purity
                // check (not resolution) reports it: `E2013`.
                if !self.resolve_module_member(object, field) {
                    self.resolve_contract_expr(object, allow_result, result_symbol);
                }
            }
            ExprKind::Index { object, index } => {
                self.resolve_contract_expr(object, allow_result, result_symbol);
                self.resolve_contract_expr(index, allow_result, result_symbol);
            }
            ExprKind::StructLit {
                qualifier: Some(qualifier),
                type_name,
                fields,
            } => {
                let ty = TypeExpr {
                    qualifier: Some(qualifier.clone()),
                    name: type_name.clone(),
                    array: None,
                    type_args: None,
                    span: type_name.span,
                };
                self.resolve_type_expr(&ty);
                for field in fields {
                    self.resolve_contract_expr(&field.value, allow_result, result_symbol);
                }
            }
            ExprKind::StructLit {
                qualifier: None,
                fields,
                ..
            } => {
                for field in fields {
                    self.resolve_contract_expr(&field.value, allow_result, result_symbol);
                }
            }
            ExprKind::ArrayLit(elements) => {
                for element in elements {
                    self.resolve_contract_expr(element, allow_result, result_symbol);
                }
            }
            ExprKind::ArrayRepeat { value, .. } => {
                self.resolve_contract_expr(value, allow_result, result_symbol);
            }
            ExprKind::Old(inner) => {
                self.resolve_contract_expr(inner, allow_result, result_symbol);
            }
            ExprKind::MutArg(inner) | ExprKind::MoveArg(inner) => {
                self.resolve_contract_expr(inner, allow_result, result_symbol);
            }
            ExprKind::Propagate(inner) => {
                self.resolve_contract_expr(inner, allow_result, result_symbol);
            }
        }
    }

    fn resolve_test(&mut self, test: &Test) {
        self.scopes.push_scope();
        self.resolve_block(&test.body, false);
        self.scopes.pop_scope();
    }

    fn resolve_block(&mut self, block: &Block, push_scope: bool) {
        if push_scope {
            self.scopes.push_scope();
        }
        for statement in &block.statements {
            self.resolve_statement(statement);
        }
        if push_scope {
            self.scopes.pop_scope();
        }
    }

    fn resolve_statement(&mut self, statement: &Stmt) {
        match &statement.kind {
            StmtKind::Let {
                mutable,
                name,
                ty,
                value,
            } => {
                if let Some(ty) = ty {
                    self.resolve_type_expr(ty);
                }
                // The initializer is resolved before the new binding is in
                // scope, so `let x = x` cannot refer to itself.
                if let Some(value) = value {
                    self.resolve_expr(value);
                }
                self.declare(name, SymbolKind::Local, *mutable, true);
            }
            StmtKind::Assign { target, value, .. } => {
                self.resolve_expr(value);
                self.resolve_expr(target);
            }
            StmtKind::Expr(expr) => self.resolve_expr(expr),
            StmtKind::Return { value } => {
                if let Some(value) = value {
                    self.resolve_expr(value);
                }
            }
            StmtKind::Assert { condition } => self.resolve_expr(condition),
            StmtKind::If {
                condition,
                then_block,
                else_block,
            } => {
                self.resolve_expr(condition);
                self.resolve_block(then_block, true);
                if let Some(else_block) = else_block {
                    self.resolve_block(else_block, true);
                }
            }
            StmtKind::While {
                condition,
                invariants,
                body,
            } => {
                self.resolve_expr(condition);
                for invariant in invariants {
                    self.resolve_expr(&invariant.expr);
                }
                self.resolve_block(body, true);
            }
            StmtKind::For {
                name,
                binding_mutable,
                source,
                invariants,
                body,
                ..
            } => {
                match source {
                    yom_ast::ForSource::Range { start, end } => {
                        self.resolve_expr(start);
                        self.resolve_expr(end);
                    }
                    yom_ast::ForSource::Value(value) => self.resolve_expr(value),
                }
                for invariant in invariants {
                    self.resolve_expr(&invariant.expr);
                }
                self.scopes.push_scope();
                self.declare(name, SymbolKind::Local, *binding_mutable, true);
                self.resolve_block(body, false);
                self.scopes.pop_scope();
            }
            StmtKind::With { name, value, body } => {
                // The initializer resolves in the enclosing scope
                // before the binding exists (P3.12, ADR-023), exactly
                // like a `let` initializer. The mutable binding then
                // lives only in the suite scope: a same-scope
                // redeclaration in the suite is the usual duplicate
                // (`E2003`), nested blocks may shadow it under their
                // own symbols, and the name is unbound again after
                // the suite (or denotes the distinct outer binding
                // of the same spelling).
                self.resolve_expr(value);
                self.scopes.push_scope();
                self.declare(name, SymbolKind::Local, true, true);
                self.resolve_block(body, false);
                self.scopes.pop_scope();
            }
            StmtKind::Match { scrutinee, arms } => {
                // The scrutinee is evaluated once before any arm scope
                // opens (P3.07, ADR-013). Each arm then opens one scope
                // holding its bindings and its body statements, so a
                // body binding reusing a binding name is the usual
                // same-scope duplicate (E2003), while nested blocks
                // inside the arm may shadow the bindings.
                self.resolve_expr(scrutinee);
                for arm in arms {
                    if let Some(module) = &arm.module {
                        if self
                            .resolve_module_member_ident(module, &arm.enum_name)
                            .is_none()
                        {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    DiagnosticCode::UNKNOWN_MODULE,
                                    format!(
                                        "unknown imported module `{}` in match arm",
                                        module.name
                                    ),
                                )
                                .with_span(module.span),
                            );
                        }
                    } else {
                        self.resolve_name_use(&arm.enum_name);
                    }
                    self.scopes.push_scope();
                    for binding in &arm.bindings {
                        self.declare(binding, SymbolKind::Local, false, true);
                    }
                    self.resolve_block(&arm.body, false);
                    self.scopes.pop_scope();
                }
            }
            StmtKind::Break | StmtKind::Continue => {}
        }
    }

    fn resolve_expr(&mut self, expr: &Expr) {
        match &expr.kind {
            ExprKind::IntLit(_)
            | ExprKind::FloatLit(_)
            | ExprKind::BoolLit(_)
            | ExprKind::StringLit(_) => {}
            ExprKind::Name(ident) => self.resolve_name_use(ident),
            ExprKind::Unary { operand, .. } => self.resolve_expr(operand),
            ExprKind::Binary { left, right, .. } => {
                self.resolve_expr(left);
                self.resolve_expr(right);
            }
            ExprKind::Call {
                type_args,
                callee,
                args,
            } => {
                if let Some(type_args) = type_args {
                    for ty in type_args.iter() {
                        self.resolve_type_expr(ty);
                    }
                }
                self.resolve_expr(callee);
                for arg in args {
                    self.resolve_expr(arg);
                }
            }
            ExprKind::Member { object, field } => {
                // Resolve the receiver first: only an unshadowed import
                // qualifier denotes a module (ADR-015); anything else is
                // an ordinary member access on a value.
                if !self.resolve_module_member(object, field) {
                    self.resolve_expr(object);
                }
            }
            ExprKind::Index { object, index } => {
                self.resolve_expr(object);
                self.resolve_expr(index);
            }
            ExprKind::StructLit {
                qualifier: Some(qualifier),
                type_name,
                fields,
            } => {
                let ty = TypeExpr {
                    qualifier: Some(qualifier.clone()),
                    name: type_name.clone(),
                    array: None,
                    type_args: None,
                    span: type_name.span,
                };
                self.resolve_type_expr(&ty);
                for field in fields {
                    self.resolve_expr(&field.value);
                }
            }
            ExprKind::StructLit {
                qualifier: None,
                fields,
                ..
            } => {
                for field in fields {
                    self.resolve_expr(&field.value);
                }
            }
            ExprKind::ArrayLit(elements) => {
                for element in elements {
                    self.resolve_expr(element);
                }
            }
            ExprKind::ArrayRepeat { value, .. } => self.resolve_expr(value),
            ExprKind::Old(inner) => self.resolve_expr(inner),
            ExprKind::MutArg(inner) | ExprKind::MoveArg(inner) => self.resolve_expr(inner),
            ExprKind::Propagate(inner) => self.resolve_expr(inner),
        }
    }

    fn resolve_name_use(&mut self, ident: &Ident) {
        match self.scopes.lookup(&ident.name) {
            Some(symbol) => self.resolution.record(ident.span, symbol),
            // Fallback only: no visible user declaration owns this
            // name, so it denotes the compiler-provided builtin
            // (dispatched later by this resolved identity, never by
            // spelling). Module functions and structs are predeclared
            // before any body resolves, so forward user declarations
            // win over the fallback just like earlier ones.
            // Compiler-known `Option` fallback (ADR-016, P3.08): with no
            // visible user declaration named `Option`, the name denotes
            // the concrete-specialization constructor in member and
            // pattern positions. Record nothing here: the checker derives
            // the interned specialization from the expected/inferred type
            // (exactly one symbol per payload, which resolution cannot
            // know yet). Any visible binding — a local or parameter named
            // `Option`, or a module-level struct/enum/function named
            // `Option` (predeclared before bodies resolve) — reaches the
            // `Some(symbol)` arm above and keeps its ordinary meaning, so
            // user members are never reinterpreted as options.
            //
            // Compiler-known `Result` fallback (ADR-016, P3.09): the
            // same true-absence rule for the `Result[T, E]`
            // constructor. A visible binding named `Result` (local,
            // parameter, match binding or module declaration) shadows
            // it identically, and lowercase contract `result` resolves
            // to its own symbol kind above and is unaffected.
            //
            // Compiler-known `InputError` fallback (ADR-020, P3.23):
            // the same rule for the unit-enum qualifier. A lexical
            // binding wins first (including a module function named
            // `InputError`), so only true absence reaches here and
            // records nothing; the checker synthesizes the one
            // nominal `InputError` enum on demand.
            //
            // Compiler-known OS enum fallbacks (ADR-029) and the
            // `JsonError` fallback (ADR-030): the same true-absence
            // rule for the `FileError`, `EnvError`, `ProcessError`,
            // `Termination` and `JsonError` qualifiers. A visible
            // binding of any of those spellings (local, parameter,
            // match binding, module function or import qualifier)
            // keeps its ordinary meaning above, so only true absence
            // reaches here and records nothing; the checker
            // synthesizes the one nominal enum per identity on
            // demand. The sealed-owner names `Arguments` /
            // `ProcessOutput` / `JsonValue` / `Child` are
            // deliberately not fallbacks here: they have no
            // constructor syntax, so an unshadowed use stays an
            // ordinary undefined name.
            None if ident.name == "Option"
                || ident.name == "Result"
                || ident.name == "InputError"
                || ident.name == "ConversionError"
                || ident.name == "FloatConversionError"
                || ident.name == "FileError"
                || ident.name == "EnvError"
                || ident.name == "ProcessError"
                || ident.name == "JsonError"
                || ident.name == "Termination"
                || ident.name == "List"
                || ident.name == "Map"
                || ident.name == "Set" => {}
            // Trusted private operation (ADR-020): only with the
            // explicit capability for this module, and only after the
            // lexical lookup above failed, so a user declaration of
            // the same spelling in the trusted source itself would
            // still win. Entry modules carry no capability and fall
            // through to the ordinary undefined-name diagnostic.
            None if self.trusted_op_for(&ident.name).is_some() => {
                let operation = self
                    .trusted_op_for(&ident.name)
                    .expect("matched trusted operation");
                let symbol = match self.trusted_op_symbols.get(&operation) {
                    Some(symbol) => *symbol,
                    None => {
                        let symbol = self.resolution.symbols_mut().insert(
                            ident.name.clone(),
                            SymbolKind::Builtin,
                            false,
                            None,
                            1,
                        );
                        self.trusted_op_symbols.insert(operation, symbol);
                        symbol
                    }
                };
                self.resolution.record(ident.span, symbol);
            }
            None if FALLBACK_BUILTINS.contains(&ident.name.as_str()) => {
                let symbol = match self.fallback_builtins.get(&ident.name) {
                    Some(symbol) => *symbol,
                    None => {
                        let symbol = self.resolution.symbols_mut().insert(
                            ident.name.clone(),
                            SymbolKind::Builtin,
                            false,
                            None,
                            1,
                        );
                        self.fallback_builtins.insert(ident.name.clone(), symbol);
                        symbol
                    }
                };
                self.resolution.record(ident.span, symbol);
            }
            None => {
                self.diagnostics.push(
                    Diagnostic::error(
                        DiagnosticCode::UNDEFINED_NAME,
                        format!("undefined name `{}`", ident.name),
                    )
                    .with_span(ident.span),
                );
            }
        }
    }

    fn declare(
        &mut self,
        ident: &Ident,
        kind: SymbolKind,
        mutable: bool,
        record_declaration: bool,
    ) -> SymbolId {
        let depth = self.scopes.depth();
        let id = self.resolution.symbols_mut().insert(
            ident.name.clone(),
            kind,
            mutable,
            Some(ident.span),
            depth,
        );
        if record_declaration {
            self.resolution.record(ident.span, id);
        }

        // ADR-014: an unqualified user declaration may hide a built-in
        // function name. The declaration is accepted with its user
        // meaning (later stages dispatch by the resolved symbol's
        // identity, never by spelling) and warns once, at the
        // declaration span, with rename guidance. Uses never warn.
        // Qualified members (struct fields and methods) never reach
        // this function as bare names, so they cannot hide a built-in
        // and never warn. Duplicate *user* declarations are unaffected:
        // they still fail with `E2003` below and do not warn again.
        let hides_builtin = kind != SymbolKind::Builtin && is_builtin_name(&ident.name);
        if hides_builtin
            && let Some(existing) = self.scopes.lookup_current(&ident.name)
            && self
                .resolution
                .symbols()
                .get(existing)
                .is_some_and(|symbol| symbol.kind == SymbolKind::Builtin)
        {
            // Module scope holds the predeclared built-ins, so a
            // module-level declaration takes over the built-in's entry
            // instead of colliding with it as a same-scope duplicate.
            // This only happens for the declaration currently being
            // predeclared at module level, whose uses (including
            // forward uses) then resolve to this user symbol.
            self.scopes.replace(ident.name.clone(), id);
            self.warn_shadows_builtin(ident);
            return id;
        }

        match self.scopes.declare(ident.name.clone(), id) {
            Ok(()) => {
                if hides_builtin {
                    self.warn_shadows_builtin(ident);
                }
            }
            Err(existing) => {
                let mut diagnostic = Diagnostic::error(
                    DiagnosticCode::DUPLICATE_NAME,
                    format!(
                        "duplicate declaration of `{}` in the same scope",
                        ident.name
                    ),
                )
                .with_span(ident.span);
                if let Some(previous) = self
                    .resolution
                    .symbols()
                    .get(existing)
                    .and_then(|symbol| symbol.span)
                {
                    diagnostic = diagnostic.with_related(RelatedDiagnostic::new(
                        format!("previous declaration of `{}` here", ident.name),
                        Some(previous),
                    ));
                }
                self.diagnostics.push(diagnostic);
            }
        }
        id
    }

    /// Returns the capability operation bound to `name`, if this
    /// resolution carries one (ADR-020).
    fn trusted_op_for(&self, name: &str) -> Option<TrustedPrivateOp> {
        self.trusted_ops
            .iter()
            .copied()
            .find(|operation| operation.name() == name)
    }

    /// Reports `W2001` for one accepted user declaration named like a
    /// built-in function, at the declaration's name span.
    fn warn_shadows_builtin(&mut self, ident: &Ident) {
        self.diagnostics.push(
            Diagnostic::warning(
                DiagnosticCode::SHADOWED_BUILTIN,
                format!(
                    "`{}` hides the built-in `{}`; consider renaming this declaration",
                    ident.name, ident.name
                ),
            )
            .with_span(ident.span),
        );
    }
}
