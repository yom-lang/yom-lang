//! Bundled standard-module loading and multi-module merging (ADR-015,
//! P3.26).
//!
//! The catalog below is the *only* source of importable modules for the
//! direct `import std.NAME` slice: resolution never consults the current
//! directory, the environment, the network or a package fallback, and a
//! conflicting `std/math.yom` in the working directory is ignored.
//! Requested modules are loaded once, in first-appearance order, each
//! into its own [`SourceMap`] entry so spans keep separate file
//! identities. Bundled sources are ordinary Yom parsed and checked
//! through the usual pipeline; the merge step only renames symbols to a
//! shared identity space and prefixes imported function names, never
//! special-cases a module's operations.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf, Prefix};

use yom_diagnostics::{Diagnostic, DiagnosticCode};
use yom_hir::{
    CallTarget, HirBlock, HirEnum, HirExpr, HirExprKind, HirLValue, HirModule, HirStmt, HirStmtKind,
};
use yom_lexer::lex;
use yom_parser::{ParseResult, parse};
use yom_resolve::{SymbolId, TrustedPrivateOp};
use yom_source::{SourceError, SourceFile, SourceId, SourceMap, SourceSpan};

use crate::editor::project::ProjectSnapshots;
use yom_types::{
    ArrayElement, CanonicalType, EnvOp, ExternalFunctionInfo, HANDLE_LAYOUT, Primitive, Type,
    align_up, slot_layout,
};

/// One bundled module available to `import` declarations.
#[derive(Clone, Copy, Debug)]
pub(crate) struct BundledModuleSource {
    /// Dotted path segments, for example `["std", "math"]`.
    pub path: &'static [&'static str],
    /// Display name recorded in the source map for diagnostics.
    pub display_name: &'static str,
    /// UTF-8 Yom source bundled with the compiler.
    pub source: &'static str,
    /// Trusted private operations resolution may bind in this module
    /// (ADR-020, ADR-027). Keyed by catalog identity here,
    /// never by a filesystem path.
    pub trusted_ops: &'static [TrustedPrivateOp],
}

/// The explicit, versioned catalog of bundled modules.
///
/// This is the complete list for the current slice; later work orders add
/// entries (and may widen the shape validation below) only through
/// their own review.
macro_rules! bundled {
    ($name:literal $(, $operation:ident)*) => {
        BundledModuleSource {
            path: &["std", $name],
            display_name: concat!("std/", $name, ".yom"),
            source: include_str!(concat!("../../../stdlib/std/", $name, ".yom")),
            trusted_ops: &[$(TrustedPrivateOp::$operation),*],
        }
    };
}

/// The exact trusted-operation grant of the bundled `std.env`
/// entry (ADR-029), in `EnvOp::ENV` order.
/// No other catalog entry may carry any of them; the loader enforces
/// this by catalog identity, never by path or spelling.
pub(crate) const ENV_TRUSTED_OPS: &[TrustedPrivateOp] = &[
    TrustedPrivateOp::EnvArgs,
    TrustedPrivateOp::EnvEmptyArgs,
    TrustedPrivateOp::EnvAppend,
    TrustedPrivateOp::EnvCount,
    TrustedPrivateOp::EnvAt,
    TrustedPrivateOp::EnvGet,
];

const FS_TRUSTED_OPS: &[TrustedPrivateOp] = &[
    TrustedPrivateOp::FsReadText,
    TrustedPrivateOp::FsWriteText,
    TrustedPrivateOp::FsReadBytes,
    TrustedPrivateOp::FsWriteBytes,
];
const BYTES_TRUSTED_OPS: &[TrustedPrivateOp] = &[
    TrustedPrivateOp::DecodeUtf8,
    TrustedPrivateOp::EncodeUtf8,
    TrustedPrivateOp::BufferStore,
    TrustedPrivateOp::BufferReserve,
    TrustedPrivateOp::BufferAppendRange,
    TrustedPrivateOp::BufferCopyWithin,
];

const PROCESS_TRUSTED_OPS: &[TrustedPrivateOp] = &[
    TrustedPrivateOp::ProcessRun,
    TrustedPrivateOp::ProcessStdout,
    TrustedPrivateOp::ProcessStderr,
    TrustedPrivateOp::ProcessStatus,
    TrustedPrivateOp::ProcessRunWithLimit,
    TrustedPrivateOp::ProcessRunStreamed,
    TrustedPrivateOp::ProcessSpawn,
    TrustedPrivateOp::ProcessPump,
    TrustedPrivateOp::ProcessStdoutChunk,
    TrustedPrivateOp::ProcessStderrChunk,
    TrustedPrivateOp::ProcessCloseStdin,
    TrustedPrivateOp::ProcessExited,
    TrustedPrivateOp::ProcessDone,
    TrustedPrivateOp::ProcessFinish,
    TrustedPrivateOp::ProcessCancel,
    TrustedPrivateOp::ProcessStdinClosed,
];

const JSON_ONLY_TRUSTED_OPS: &[TrustedPrivateOp] = &[
    TrustedPrivateOp::JsonParse,
    TrustedPrivateOp::JsonSerialize,
    TrustedPrivateOp::JsonField,
    TrustedPrivateOp::JsonAt,
    TrustedPrivateOp::JsonAsString,
    TrustedPrivateOp::JsonAsInt,
    TrustedPrivateOp::JsonAsBool,
    TrustedPrivateOp::JsonIsNull,
];

const JSON_TRUSTED_OPS: &[TrustedPrivateOp] = &[
    TrustedPrivateOp::ByteAt,
    TrustedPrivateOp::Slice,
    TrustedPrivateOp::JsonParse,
    TrustedPrivateOp::JsonSerialize,
    TrustedPrivateOp::JsonField,
    TrustedPrivateOp::JsonAt,
    TrustedPrivateOp::JsonAsString,
    TrustedPrivateOp::JsonAsInt,
    TrustedPrivateOp::JsonAsBool,
    TrustedPrivateOp::JsonIsNull,
];

pub(crate) const BUNDLED_MODULES: &[BundledModuleSource] = &[
    bundled!("math"),
    bundled!("testing"),
    bundled!("string", ByteAt, Slice),
    bundled!("io", ReadLine, WriteStdout),
    bundled!("convert", ByteAt),
    BundledModuleSource {
        trusted_ops: BYTES_TRUSTED_OPS,
        ..bundled!("bytes")
    },
    bundled!("sort"),
    bundled!("collections"),
    bundled!("option"),
    bundled!("result"),
    bundled!("fmt"),
    bundled!("decimal"),
    bundled!("random"),
    bundled!("time", MonotonicNs, UnixNs),
    bundled!("path", ByteAt, Slice),
    bundled!("csv", ByteAt, Slice),
    BundledModuleSource {
        trusted_ops: JSON_TRUSTED_OPS,
        ..bundled!("json")
    },
    bundled!("log", WriteStderr),
    BundledModuleSource {
        trusted_ops: ENV_TRUSTED_OPS,
        ..bundled!("env")
    },
    BundledModuleSource {
        trusted_ops: FS_TRUSTED_OPS,
        ..bundled!("fs")
    },
    BundledModuleSource {
        trusted_ops: PROCESS_TRUSTED_OPS,
        ..bundled!("process")
    },
];

/// Canonical identity of one project package: the pair of its
/// canonical manifest path and canonical entry path.
///
/// A diamond that reaches the *same* manifest and entry through
/// different declared spellings (relative versus absolute, redundant
/// `..` segments, or a symlink) has one identity and loads once.
/// Distinct manifests that happen to name the same entry file are
/// different identities: under one import qualifier they are
/// ambiguous (`E2024`), never silently merged. Both paths are native
/// `PathBuf`s compared directly, with no lossy string conversion.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ProjectIdentity {
    /// Canonical path of the package's `yom.toml`.
    pub manifest: PathBuf,
    /// Canonical path of the package's entry source.
    pub entry: PathBuf,
}

/// Canonical identity of one native package: the pair of its
/// canonical manifest path and canonical descriptor path (ADR-034).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct NativeIdentity {
    /// Canonical path of the package's `yom.toml`.
    pub manifest: PathBuf,
    /// Canonical path of the package's native descriptor.
    pub descriptor: PathBuf,
}

/// Stable identity of a loaded module, used to load each distinct
/// module once and to key merged-symbol offsets in the pipeline.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ModuleIdentity {
    /// Bundled catalog module, keyed by `std:<dotted path>`.
    Bundled(String),
    /// Project module, keyed by its canonical manifest+entry pair.
    Project(ProjectIdentity),
    /// Native package module, keyed by its canonical
    /// manifest+descriptor pair (ADR-034).
    Native(NativeIdentity),
}

/// The body of one loaded module: an ordinary parsed Yom source
/// module, or a validated native package with no Yom source at all
/// (ADR-034).
#[derive(Debug)]
pub(crate) enum LoadedBody {
    /// Ordinary Yom source module.
    Source(ParseResult),
    /// Validated native package (no resolution/type info exists).
    Native(crate::native::NativePackage),
}

/// A bundled module loaded from the catalog into the shared source map.
#[derive(Debug)]
pub(crate) struct LoadedModule {
    /// Dotted path segments.
    pub path: Vec<String>,
    /// Stable identity of the loaded source: the catalog key for
    /// bundled modules, or the canonical manifest+entry pair for
    /// project modules.
    pub identity: ModuleIdentity,
    /// Its body (the driver depends on the parser, not directly on
    /// the AST crate, so the parsed module travels inside it).
    pub body: LoadedBody,
    /// Its distinct source-map identity.
    pub source_id: SourceId,
    /// Catalog trusted-operation capability for this module (ADR-020).
    pub trusted_ops: &'static [TrustedPrivateOp],
    /// Whether this module came from the compiler's bundled catalog.
    pub bundled: bool,
}

/// The dependency graph loaded for one entry module plus every real input
/// file that a build must never overwrite.
pub(crate) struct LoadedProject {
    pub modules: Vec<LoadedModule>,
    pub protected_paths: Vec<PathBuf>,
}

impl LoadedModule {
    /// Returns the dotted path spelling.
    pub fn dotted_path(&self) -> String {
        self.path.join(".")
    }

    /// Returns the parse result of a source module, or `None` for a
    /// native module.
    pub fn parsed(&self) -> Option<&ParseResult> {
        match &self.body {
            LoadedBody::Source(parsed) => Some(parsed),
            LoadedBody::Native(_) => None,
        }
    }
}

/// One node of a trusted editor project graph: the effective text a
/// single `SourceId` in the graph's `SourceMap` carries (disk text,
/// or the open-document overlay while one is supplied). Bundled
/// modules have no canonical filesystem path.
#[derive(Clone, Debug)]
pub(crate) struct GraphNode {
    pub source_id: SourceId,
    pub identity: ModuleIdentity,
    /// Import path segments: the alias for project modules, the
    /// dotted segments for bundled modules.
    pub path: Vec<String>,
    pub canonical_path: Option<PathBuf>,
    pub text: String,
    /// Whether this canonical path was supplied as an open document.
    pub open: bool,
    pub bundled: bool,
}

/// One resolved `import` edge of a trusted editor project graph.
#[derive(Clone, Debug)]
pub(crate) struct GraphEdge {
    pub importer: SourceId,
    pub imported: SourceId,
    /// The full `import ...` span in the importer's own source.
    pub span: SourceSpan,
}

/// A trusted project graph captured for one editor query. The entry
/// is the queried document's package; `modules` are its dependencies
/// in dependency-first order (bundled modules in first-encounter
/// order). When `load_diagnostics` is non-empty the loader stopped
/// at the first disk-pipeline load failure and the pipeline must not
/// run; the diagnostics already carry their own source identities.
pub(crate) struct LoadedGraph {
    pub sources: SourceMap,
    pub entry_source_id: SourceId,
    pub entry_parsed: ParseResult,
    pub modules: Vec<LoadedModule>,
    pub edges: Vec<GraphEdge>,
    pub nodes: Vec<GraphNode>,
    /// Dependency-first source order with the entry last, for
    /// resilient editor query preparation.
    pub query_order: Vec<SourceId>,
    pub load_diagnostics: Vec<Diagnostic>,
    pub protected_paths: Vec<PathBuf>,
}

/// The trusted loader refused to authorize this query (no grant, a
/// network or escaping path, or a target outside the selected
/// graph). The editor falls back to buffer-only analysis; nothing
/// outside the authorized read set was read.
#[derive(Clone, Copy, Debug)]
pub(crate) struct TrustedGraphDenied;

/// Returns the catalog's module paths as a deterministic list.
pub(crate) fn catalog_dotted_paths(catalog: &[BundledModuleSource]) -> String {
    catalog
        .iter()
        .map(|entry| entry.path.join("."))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Loads every distinct bundled module `entry` imports, in
/// first-appearance order, or reports why an import cannot be resolved.
///
/// Unknown or unsupported paths are `E2024` at the import span, one per
/// occurrence in source order, with no fallback of any kind. Lexer,
/// parser and shape-validation failures in a bundled source are
/// reported with that source's own spans.
#[cfg(test)]
pub(crate) fn load_bundled_modules(
    sources: &mut SourceMap,
    entry: &ParseResult,
    catalog: &[BundledModuleSource],
) -> Result<Vec<LoadedModule>, Vec<Diagnostic>> {
    let mut unknown = Vec::new();
    let mut requested: Vec<&BundledModuleSource> = Vec::new();
    for import in &entry.module.imports {
        let path: Vec<String> = import.path.iter().map(|part| part.name.clone()).collect();
        match catalog
            .iter()
            .find(|candidate| candidate.path == path.as_slice())
        {
            Some(source_module) => {
                if !requested.iter().any(|seen| seen.path == source_module.path) {
                    requested.push(source_module);
                }
            }
            None => {
                unknown.push(
                    Diagnostic::error(
                        DiagnosticCode::UNKNOWN_MODULE,
                        format!(
                            "unknown module `{}`; bundled modules are: {}; \
                             there is no current-directory, environment or network fallback",
                            path.join("."),
                            catalog_dotted_paths(catalog)
                        ),
                    )
                    .with_span(import.span),
                );
            }
        }
    }
    if !unknown.is_empty() {
        return Err(unknown);
    }

    let mut loaded = Vec::with_capacity(requested.len());
    for source_module in requested {
        load_catalog(
            sources,
            source_module,
            catalog,
            &mut loaded,
            &mut Vec::new(),
        )?;
    }
    Ok(loaded)
}

// Catalog edges never pass through project name lookup. Allocate source IDs on
// discovery, but publish each module only once, after all its dependencies.
fn load_catalog(
    sources: &mut SourceMap,
    source: &BundledModuleSource,
    catalog: &[BundledModuleSource],
    loaded: &mut Vec<LoadedModule>,
    stack: &mut Vec<String>,
) -> Result<(), Vec<Diagnostic>> {
    let name = source.path.join(".");
    let identity = ModuleIdentity::Bundled(format!("std:{name}"));
    if loaded.iter().any(|m| m.identity == identity) {
        return Ok(());
    }
    let id = sources.add_file(source.display_name, source.source);
    let module = load_bundled_module_with_id(id, source)?;
    stack.push(name);
    for import in &module.parsed().expect("catalog source").module.imports {
        let path: Vec<_> = import.path.iter().map(|p| p.name.as_str()).collect();
        let dotted = path.join(".");
        let error = |message| {
            vec![Diagnostic::error(DiagnosticCode::UNKNOWN_MODULE, message).with_span(import.span)]
        };
        if stack.contains(&dotted) {
            return Err(error(format!(
                "import cycle detected: {} -> {dotted}",
                stack.join(" -> ")
            )));
        }
        let dep = catalog
            .iter()
            .find(|m| m.path == path)
            .ok_or_else(|| error(format!("unknown bundled module `{dotted}`")))?;
        load_catalog(sources, dep, catalog, loaded, stack)?;
    }
    stack.pop();
    loaded.push(module);
    Ok(())
}

fn load_bundled_module_with_id(
    source_id: SourceId,
    source_module: &BundledModuleSource,
) -> Result<LoadedModule, Vec<Diagnostic>> {
    let file = SourceFile::new(source_id, source_module.display_name, source_module.source);
    let lexed = lex(&file);
    if lexed.has_errors() {
        return Err(lexed.diagnostics);
    }
    let parsed = parse(&lexed.tokens);
    if parsed.has_errors() {
        return Err(parsed.diagnostics);
    }
    let dotted = source_module.path.join(".");
    let mut shape_errors = validate_bundled_module(&dotted, &parsed);
    shape_errors.extend(validate_env_trusted_grant(
        &dotted,
        source_module.trusted_ops,
        parsed.module.span,
    ));
    if !shape_errors.is_empty() {
        return Err(shape_errors);
    }
    Ok(LoadedModule {
        path: source_module
            .path
            .iter()
            .map(|part| (*part).to_owned())
            .collect(),
        identity: ModuleIdentity::Bundled(format!("std:{dotted}")),
        body: LoadedBody::Source(parsed),
        source_id,
        trusted_ops: source_module.trusted_ops,
        bundled: true,
    })
}

/// Loads every bundled and project-local module reachable from `entry`.
///
/// Project modules come only from `[dependencies]` entries in the nearest
/// `yom.toml` governing each source file; there is no current-directory
/// fallback. Modules are returned in dependency-first order with cycles
/// rejected before checking.
pub(crate) fn load_project_modules(
    sources: &mut SourceMap,
    entry: &ParseResult,
    entry_path: Option<&Path>,
) -> Result<LoadedProject, Vec<Diagnostic>> {
    let entry_manifest = match entry_path {
        Some(path) => match crate::project::load_project_for_entry(path) {
            Ok(manifest) => manifest,
            Err(message) => {
                return Err(vec![Diagnostic::error(
                    DiagnosticCode::UNKNOWN_MODULE,
                    message,
                )]);
            }
        },
        None => None,
    };
    let mut state = LoadState {
        loaded: Vec::new(),
        loaded_by_identity: HashMap::new(),
        native_symbols: HashMap::new(),
        module_identities: HashMap::new(),
        protected_paths: Vec::new(),
        stack: Vec::new(),
    };
    if let Some(path) = entry_path {
        record_protected_path(&mut state.protected_paths, path);
        if let Some(manifest) = &entry_manifest {
            record_protected_path(&mut state.protected_paths, &manifest.path);
            if let Ok(canonical) = fs::canonicalize(path) {
                if let Ok(canonical_manifest) = fs::canonicalize(&manifest.path) {
                    state.module_identities.insert(
                        manifest.package_name.clone(),
                        ModuleIdentity::Project(ProjectIdentity {
                            manifest: canonical_manifest,
                            entry: canonical.clone(),
                        }),
                    );
                }
                state.stack.push((canonical, manifest.package_name.clone()));
            }
        } else if let Ok(canonical) = fs::canonicalize(path) {
            state.stack.push((canonical, path.display().to_string()));
        }
    }
    load_imports(sources, entry, entry_manifest.as_ref(), &mut state)?;
    Ok(LoadedProject {
        modules: state.loaded,
        protected_paths: state.protected_paths,
    })
}

fn record_protected_path(paths: &mut Vec<PathBuf>, path: &Path) {
    if !paths.iter().any(|existing| existing == path) {
        paths.push(path.to_path_buf());
    }
}

struct LoadState {
    loaded: Vec<LoadedModule>,
    loaded_by_identity: HashMap<ModuleIdentity, usize>,
    native_symbols: HashMap<String, String>,
    module_identities: HashMap<String, ModuleIdentity>,
    protected_paths: Vec<PathBuf>,
    stack: Vec<(PathBuf, String)>,
}

fn register_module_identity(
    state: &mut LoadState,
    name: &str,
    identity: ModuleIdentity,
    import_span: yom_source::SourceSpan,
) -> Result<(), Vec<Diagnostic>> {
    if let Some(existing) = state.module_identities.get(name) {
        if *existing != identity {
            let describe = |module: &ModuleIdentity| -> String {
                match module {
                    ModuleIdentity::Project(project) => format!(
                        "`{}` (manifest `{}`)",
                        project.entry.display(),
                        project.manifest.display()
                    ),
                    ModuleIdentity::Native(native) => format!(
                        "native package `{name}` (manifest `{}`)",
                        native.manifest.display()
                    ),
                    ModuleIdentity::Bundled(key) => format!("bundled module `{key}`"),
                }
            };
            let mut resolutions = [describe(existing), describe(&identity)];
            resolutions.sort();
            return Err(vec![
                Diagnostic::error(
                    DiagnosticCode::UNKNOWN_MODULE,
                    format!(
                        "ambiguous local module `{name}`: it resolves to both {} and {}; \
                     each dependency name must identify one package",
                        resolutions[0], resolutions[1]
                    ),
                )
                .with_span(import_span),
            ]);
        }
    } else {
        state.module_identities.insert(name.to_owned(), identity);
    }
    Ok(())
}

fn load_imports(
    sources: &mut SourceMap,
    parsed: &ParseResult,
    manifest: Option<&crate::project::Manifest>,
    state: &mut LoadState,
) -> Result<(), Vec<Diagnostic>> {
    for import in &parsed.module.imports {
        let path: Vec<String> = import.path.iter().map(|part| part.name.clone()).collect();
        let dotted = path.join(".");
        if path.first().map(String::as_str) == Some("std") {
            let Some(source_module) = BUNDLED_MODULES
                .iter()
                .find(|candidate| candidate.path == path.as_slice())
            else {
                return Err(vec![Diagnostic::error(
                    DiagnosticCode::UNKNOWN_MODULE,
                    format!(
                        "unknown module `{dotted}`; bundled modules are: {}; \
                         declare a local dependency in [dependencies] of yom.toml to import project modules",
                        catalog_dotted_paths(BUNDLED_MODULES)
                    ),
                )
                .with_span(import.span)]);
            };
            let key = ModuleIdentity::Bundled(format!("std:{dotted}"));
            if state.loaded_by_identity.contains_key(&key) {
                continue;
            }
            let first = state.loaded.len();
            load_catalog(
                sources,
                source_module,
                BUNDLED_MODULES,
                &mut state.loaded,
                &mut Vec::new(),
            )?;
            for (index, module) in state.loaded.iter().enumerate().skip(first) {
                state
                    .loaded_by_identity
                    .insert(module.identity.clone(), index);
            }
            continue;
        }

        let Some(manifest) = manifest else {
            return Err(vec![Diagnostic::error(
                DiagnosticCode::UNKNOWN_MODULE,
                format!(
                    "unknown module `{dotted}`; no `yom.toml` manifest was found for this source file; \
                     declare a local dependency in [dependencies] or import a bundled std module"
                ),
            )
            .with_span(import.span)]);
        };
        if path.len() != 1 {
            return Err(vec![Diagnostic::error(
                DiagnosticCode::UNKNOWN_MODULE,
                format!(
                    "unknown module `{dotted}`; project dependencies are imported by one name from `{}`: {}",
                    manifest.path.display(),
                    manifest.dependency_names()
                ),
            )
            .with_span(import.span)]);
        }
        let name = &path[0];
        let Some(dependency) = manifest.dependency(name) else {
            return Err(vec![
                Diagnostic::error(
                    DiagnosticCode::UNKNOWN_MODULE,
                    format!(
                        "unknown module `{dotted}`; `{}` declares dependencies: {}; \
                     add `{name} = {{ path = \"..\" }}` to [dependencies]",
                        manifest.path.display(),
                        manifest.dependency_names()
                    ),
                )
                .with_span(import.span),
            ]);
        };
        let dependency_manifest_path = dependency.path.join("yom.toml");
        let dependency_manifest = match crate::project::load_manifest(&dependency_manifest_path) {
            Ok(manifest) => manifest,
            Err(message) => {
                return Err(vec![
                    Diagnostic::error(
                        DiagnosticCode::UNKNOWN_MODULE,
                        format!(
                            "cannot load local dependency `{name}` declared in `{}`: {message}",
                            manifest.path.display()
                        ),
                    )
                    .with_span(import.span),
                ]);
            }
        };
        if dependency_manifest.package_name != *name {
            return Err(vec![Diagnostic::error(
                DiagnosticCode::UNKNOWN_MODULE,
                format!(
                    "local dependency `{name}` declared in `{}` resolves to package `{}` at `{}`; \
                     the dependency name must match [package] name",
                    manifest.path.display(),
                    dependency_manifest.package_name,
                    dependency_manifest.root.display()
                ),
            )
            .with_span(import.span)]);
        }
        if let Some(descriptor_path) = &dependency_manifest.native_descriptor {
            // ADR-034: a native package contributes no Yom source,
            // no recursion and no merge symbols. Its descriptor and
            // artifact are validated (including the artifact digest)
            // and protected from output overwrite; any failure is
            // E2024 at this import.
            let canonical_manifest = match fs::canonicalize(&dependency_manifest.path) {
                Ok(path) => path,
                Err(error) => {
                    return Err(vec![Diagnostic::error(
                        DiagnosticCode::UNKNOWN_MODULE,
                        format!(
                            "cannot load local dependency `{name}` declared in `{}`: manifest `{}` cannot be read: {error}",
                            manifest.path.display(),
                            dependency_manifest.path.display()
                        ),
                    )
                    .with_span(import.span)]);
                }
            };
            let canonical_descriptor = match fs::canonicalize(descriptor_path) {
                Ok(path) => path,
                Err(error) => {
                    return Err(vec![Diagnostic::error(
                        DiagnosticCode::UNKNOWN_MODULE,
                        format!(
                            "cannot load local dependency `{name}` declared in `{}`: native descriptor `{}` cannot be read: {error}",
                            manifest.path.display(),
                            descriptor_path.display()
                        ),
                    )
                    .with_span(import.span)]);
                }
            };
            // ADR-034 containment: the resolved descriptor must stay
            // inside the resolved package root and be a regular file
            // (checked via metadata before any read, so directories,
            // FIFOs and symlink/junction escapes never reach
            // `read_to_string`).
            let canonical_root = match fs::canonicalize(&dependency_manifest.root) {
                Ok(path) => path,
                Err(error) => {
                    return Err(vec![Diagnostic::error(
                        DiagnosticCode::UNKNOWN_MODULE,
                        format!(
                            "cannot load local dependency `{name}` declared in `{}`: package root `{}` cannot be read: {error}",
                            manifest.path.display(),
                            dependency_manifest.root.display()
                        ),
                    )
                    .with_span(import.span)]);
                }
            };
            if !canonical_descriptor.starts_with(&canonical_root) {
                return Err(vec![Diagnostic::error(
                    DiagnosticCode::UNKNOWN_MODULE,
                    format!(
                        "invalid native package `{name}` declared in `{}`: native descriptor `{}` escapes the package directory",
                        manifest.path.display(),
                        descriptor_path.display()
                    ),
                )
                .with_span(import.span)]);
            }
            match fs::metadata(&canonical_descriptor) {
                Ok(metadata) if metadata.is_file() => {}
                Ok(_) => {
                    return Err(vec![Diagnostic::error(
                        DiagnosticCode::UNKNOWN_MODULE,
                        format!(
                            "invalid native package `{name}` declared in `{}`: native descriptor `{}` is not a regular file",
                            manifest.path.display(),
                            descriptor_path.display()
                        ),
                    )
                    .with_span(import.span)]);
                }
                Err(error) => {
                    return Err(vec![Diagnostic::error(
                        DiagnosticCode::UNKNOWN_MODULE,
                        format!(
                            "cannot load local dependency `{name}` declared in `{}`: native descriptor `{}` cannot be read: {error}",
                            manifest.path.display(),
                            descriptor_path.display()
                        ),
                    )
                    .with_span(import.span)]);
                }
            }
            let key = ModuleIdentity::Native(NativeIdentity {
                manifest: canonical_manifest.clone(),
                descriptor: canonical_descriptor.clone(),
            });
            register_module_identity(state, name, key.clone(), import.span)?;
            if state.loaded_by_identity.contains_key(&key) {
                continue;
            }
            let package = match crate::native::validate_native_package(
                &dependency_manifest.root,
                descriptor_path,
                &dependency_manifest.package_name,
                sources,
            ) {
                Ok(package) => package,
                Err(message) => {
                    return Err(vec![
                        Diagnostic::error(
                            DiagnosticCode::UNKNOWN_MODULE,
                            format!(
                                "invalid native package `{name}` declared in `{}`: {message}",
                                manifest.path.display()
                            ),
                        )
                        .with_span(import.span),
                    ]);
                }
            };
            record_protected_path(&mut state.protected_paths, &canonical_manifest);
            for export in &package.exports {
                let symbol = sources
                    .file(export.symbol_span.file())
                    .expect("validated export")
                    .text();
                let owner = format!("{name}.{}", export.name);
                if let Some(previous) = state
                    .native_symbols
                    .insert(symbol.to_owned(), owner.clone())
                {
                    return Err(vec![Diagnostic::error(
                        DiagnosticCode::UNKNOWN_MODULE,
                        format!("duplicate native symbol `{symbol}` declared by `{previous}` and `{owner}`"),
                    ).with_span(import.span)]);
                }
            }
            record_protected_path(&mut state.protected_paths, &canonical_descriptor);
            record_protected_path(&mut state.protected_paths, &package.artifact_file);
            let source_id = package
                .exports
                .first()
                .map(|export| export.symbol_span.file())
                .expect("validated native package has exports");
            state
                .loaded_by_identity
                .insert(key.clone(), state.loaded.len());
            state.loaded.push(LoadedModule {
                path: vec![name.clone()],
                identity: key,
                body: LoadedBody::Native(package),
                source_id,
                trusted_ops: &[],
                bundled: false,
            });
            continue;
        }
        let Some(entry_path) = dependency_manifest.entry.clone() else {
            return Err(vec![Diagnostic::error(
                DiagnosticCode::UNKNOWN_MODULE,
                format!(
                    "local dependency `{name}` declared in `{}` has neither a [package] entry nor a [native] descriptor",
                    manifest.path.display()
                ),
            )
            .with_span(import.span)]);
        };
        let canonical = match fs::canonicalize(&entry_path) {
            Ok(path) => path,
            Err(error) => {
                return Err(vec![
                    Diagnostic::error(
                        DiagnosticCode::UNKNOWN_MODULE,
                        format!(
                            "cannot load local dependency `{name}` declared in `{}`: entry `{}` cannot be read: {error}",
                            manifest.path.display(),
                            entry_path.display()
                        ),
                    )
                    .with_span(import.span),
                ]);
            }
        };
        let canonical_manifest = match fs::canonicalize(&dependency_manifest.path) {
            Ok(path) => path,
            Err(error) => {
                return Err(vec![
                    Diagnostic::error(
                        DiagnosticCode::UNKNOWN_MODULE,
                        format!(
                            "cannot load local dependency `{name}` declared in `{}`: manifest `{}` cannot be read: {error}",
                            manifest.path.display(),
                            dependency_manifest.path.display()
                        ),
                    )
                    .with_span(import.span),
                ]);
            }
        };
        let project_identity = ProjectIdentity {
            manifest: canonical_manifest.clone(),
            entry: canonical.clone(),
        };
        let key = ModuleIdentity::Project(project_identity);
        register_module_identity(state, name, key.clone(), import.span)?;
        if let Some(position) = state.stack.iter().position(|(path, _)| *path == canonical) {
            let mut cycle: Vec<String> = state.stack[position..]
                .iter()
                .map(|(_, module_name)| module_name.clone())
                .collect();
            cycle.push(name.clone());
            return Err(vec![Diagnostic::error(
                DiagnosticCode::UNKNOWN_MODULE,
                format!(
                    "import cycle detected: {}; project modules must not import each other cyclically",
                    cycle.join(" -> ")
                ),
            )
            .with_span(import.span)]);
        }
        if state.loaded_by_identity.contains_key(&key) {
            continue;
        }
        record_protected_path(&mut state.protected_paths, &canonical_manifest);
        record_protected_path(&mut state.protected_paths, &canonical);
        let source_id = match sources.load_file(&entry_path) {
            Ok(id) => id,
            Err(error) => {
                return Err(vec![
                    Diagnostic::from_source_error(&error).with_span(import.span),
                ]);
            }
        };
        let file = sources
            .file(source_id)
            .expect("freshly loaded dependency source")
            .clone();
        let lexed = lex(&file);
        if lexed.has_errors() {
            return Err(lexed.diagnostics);
        }
        let parsed_dependency = parse(&lexed.tokens);
        if parsed_dependency.has_errors() {
            return Err(parsed_dependency.diagnostics);
        }
        state
            .stack
            .push((canonical, dependency_manifest.package_name.clone()));
        let loaded_result = load_imports(
            sources,
            &parsed_dependency,
            Some(&dependency_manifest),
            state,
        );
        state.stack.pop();
        loaded_result?;
        state
            .loaded_by_identity
            .insert(key.clone(), state.loaded.len());
        state.loaded.push(LoadedModule {
            path: vec![name.clone()],
            identity: key,
            body: LoadedBody::Source(parsed_dependency),
            source_id,
            trusted_ops: &[],
            bundled: false,
        });
    }
    Ok(())
}

/// Trusted editor graph loading (DX.09/10 follow-up).
///
/// Authorization order is canonicalize first, read second, register
/// last: the roots are the only grants, every dependency manifest
/// and entry is canonicalized with `fs::canonicalize`, and a graph
/// node is registered in the snapshot set only after its canonical
/// path proved to be a loader-selected entry inside a granted
/// package directory. A client-supplied document path can therefore
/// never select a new source; it can only overlay an already
/// registered one. Manifests are always read from disk (they are
/// never overlaid). The residual canonicalize-then-open race is
/// accepted for this read-only editor surface with no writes or
/// execution, and is recorded here rather than claimed away.
struct TrustedNode {
    identity: ModuleIdentity,
    path: Vec<String>,
    canonical_path: PathBuf,
    manifest: crate::project::Manifest,
    source_id: SourceId,
    parsed: ParseResult,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TrustedFlow {
    Next,
    Stop,
}

struct TrustedState {
    documents: Vec<(PathBuf, String, i64)>,
    snapshots: ProjectSnapshots,
    nodes: Vec<TrustedNode>,
    by_identity: HashMap<ModuleIdentity, usize>,
    alias_identities: HashMap<String, ProjectIdentity>,
    module_events: Vec<ModuleIdentity>,
    bundled_encountered: Vec<(ModuleIdentity, BundledModuleSource)>,
    edges: Vec<(SourceId, ModuleIdentity, SourceSpan)>,
    stack: Vec<(PathBuf, String)>,
    load_diagnostics: Option<Vec<Diagnostic>>,
    protected_paths: Vec<PathBuf>,
}

impl TrustedState {
    fn diagnose(&mut self, diagnostics: Vec<Diagnostic>) {
        if self.load_diagnostics.is_none() {
            self.load_diagnostics = Some(diagnostics);
        }
    }

    fn record_protected(&mut self, path: &Path) {
        if !self.protected_paths.iter().any(|seen| seen == path) {
            self.protected_paths.push(path.to_path_buf());
        }
    }
}

/// Whether `path` names a network location before any filesystem
/// access. Only the pre-canonical spelling is judged here; a local
/// verbatim disk path produced by canonicalization is not network.
fn is_network_path(path: &Path) -> bool {
    path.components().next().is_some_and(|component| {
        matches!(
            component,
            Component::Prefix(prefix)
                if !matches!(
                    prefix.kind(),
                    Prefix::Disk(_) | Prefix::VerbatimDisk(_)
                )
        )
    })
}

fn canonical_trusted_roots(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut granted: Vec<PathBuf> = Vec::new();
    for root in roots {
        if !root.is_absolute() || is_network_path(root) {
            return Vec::new();
        }
        let Ok(canonical) = fs::canonicalize(root) else {
            continue;
        };
        if is_network_path(&canonical) {
            continue;
        }
        if !fs::metadata(&canonical)
            .map(|metadata| metadata.is_dir())
            .unwrap_or(false)
        {
            continue;
        }
        if !granted.contains(&canonical) {
            granted.push(canonical);
        }
    }
    granted
}

fn path_within_any_root(path: &Path, roots: &[PathBuf]) -> bool {
    roots.iter().any(|root| path.starts_with(root))
}

/// Reads one selected source with exactly the validation
/// `SourceMap::load_file` performs (IO error or invalid UTF-8).
fn read_source_text(path: &Path) -> Result<String, SourceError> {
    let bytes = fs::read(path).map_err(|error| SourceError::Io {
        path: path.to_path_buf(),
        kind: error.kind(),
        message: error.to_string(),
    })?;
    String::from_utf8(bytes).map_err(|error| {
        let utf8 = error.utf8_error();
        SourceError::InvalidUtf8 {
            path: path.to_path_buf(),
            valid_up_to: utf8.valid_up_to(),
            error_len: utf8.error_len(),
        }
    })
}

fn has_document(documents: &[(PathBuf, String, i64)], canonical_path: &Path) -> bool {
    documents
        .iter()
        .any(|(path, _, _)| path.as_path() == canonical_path)
}

fn parse_trusted_node(
    source_id: SourceId,
    canonical_path: &Path,
    text: &str,
) -> (ParseResult, Option<Vec<Diagnostic>>) {
    let file = SourceFile::new(source_id, canonical_path.display().to_string(), text);
    let lexed = lex(&file);
    if lexed.has_errors() {
        let diagnostics = lexed.diagnostics;
        return (parse(&lexed.tokens), Some(diagnostics));
    }
    let parsed = parse(&lexed.tokens);
    if parsed.has_errors() {
        let diagnostics = parsed.diagnostics.clone();
        (parsed, Some(diagnostics))
    } else {
        (parsed, None)
    }
}

fn register_trusted_node(
    state: &mut TrustedState,
    identity: ModuleIdentity,
    path: Vec<String>,
    canonical_path: PathBuf,
    manifest: crate::project::Manifest,
    disk_text: String,
) -> Result<(usize, Option<Vec<Diagnostic>>), TrustedGraphDenied> {
    let source_id = SourceId::from_index(state.nodes.len());
    state
        .snapshots
        .register(source_id, canonical_path.clone(), disk_text)
        .map_err(|_| TrustedGraphDenied)?;
    let mut overlays = state
        .documents
        .iter()
        .filter(|(path, _, _)| *path == canonical_path);
    if let Some((_, text, version)) = overlays.next() {
        // Different URIs have independent versions, even for the same file.
        if overlays.next().is_some() {
            return Err(TrustedGraphDenied);
        }
        state
            .snapshots
            .set_overlay(&canonical_path, text.clone(), *version)
            .map_err(|_| TrustedGraphDenied)?;
    }
    let effective_text = state
        .snapshots
        .snapshot(&canonical_path)
        .map(|view| view.text.to_owned())
        .ok_or(TrustedGraphDenied)?;
    let (parsed, diagnostics) = parse_trusted_node(source_id, &canonical_path, &effective_text);
    let index = state.nodes.len();
    state.by_identity.insert(identity.clone(), index);
    state.record_protected(&canonical_path);
    state.record_protected(&manifest.path);
    state.nodes.push(TrustedNode {
        identity,
        path,
        canonical_path,
        manifest,
        source_id,
        parsed,
    });
    Ok((index, diagnostics))
}

fn process_trusted_imports(
    state: &mut TrustedState,
    importer_index: usize,
    roots: &[PathBuf],
) -> Result<(), TrustedGraphDenied> {
    if state.load_diagnostics.is_some() {
        return Ok(());
    }
    let imports: Vec<(Vec<String>, SourceSpan)> = state.nodes[importer_index]
        .parsed
        .module
        .imports
        .iter()
        .map(|import| {
            (
                import
                    .path
                    .iter()
                    .map(|part| part.name.clone())
                    .collect::<Vec<_>>(),
                import.span,
            )
        })
        .collect();
    let manifest = state.nodes[importer_index].manifest.clone();
    let importer_id = state.nodes[importer_index].source_id;
    for (path, span) in &imports {
        if state.load_diagnostics.is_some() {
            break;
        }
        match process_trusted_import(state, importer_id, &manifest, path, *span, roots)? {
            TrustedFlow::Next => {}
            TrustedFlow::Stop => break,
        }
    }
    Ok(())
}

fn process_trusted_import(
    state: &mut TrustedState,
    importer_id: SourceId,
    manifest: &crate::project::Manifest,
    path: &[String],
    span: SourceSpan,
    roots: &[PathBuf],
) -> Result<TrustedFlow, TrustedGraphDenied> {
    let dotted = path.join(".");
    if path.first().map(String::as_str) == Some("std") {
        let Some(source_module) = BUNDLED_MODULES
            .iter()
            .find(|candidate| candidate.path == path)
        else {
            state.diagnose(vec![
                Diagnostic::error(
                    DiagnosticCode::UNKNOWN_MODULE,
                    format!(
                        "unknown module `{dotted}`; bundled modules are: {}; \
                         declare a local dependency in [dependencies] of yom.toml to import project modules",
                        catalog_dotted_paths(BUNDLED_MODULES)
                    ),
                )
                .with_span(span),
            ]);
            return Ok(TrustedFlow::Stop);
        };
        let identity = ModuleIdentity::Bundled(format!("std:{dotted}"));
        state.edges.push((importer_id, identity.clone(), span));
        if !state
            .bundled_encountered
            .iter()
            .any(|(seen, _)| *seen == identity)
        {
            state
                .bundled_encountered
                .push((identity.clone(), *source_module));
            state.module_events.push(identity);
        }
        return Ok(TrustedFlow::Next);
    }

    if path.len() != 1 {
        state.diagnose(vec![
            Diagnostic::error(
                DiagnosticCode::UNKNOWN_MODULE,
                format!(
                    "unknown module `{dotted}`; project dependencies are imported by one name from `{}`: {}",
                    manifest.path.display(),
                    manifest.dependency_names()
                ),
            )
            .with_span(span),
        ]);
        return Ok(TrustedFlow::Stop);
    }
    let name = path[0].clone();
    let Some(dependency) = manifest.dependency(&name) else {
        state.diagnose(vec![
            Diagnostic::error(
                DiagnosticCode::UNKNOWN_MODULE,
                format!(
                    "unknown module `{dotted}`; `{}` declares dependencies: {}; \
                     add `{name} = {{ path = \"..\" }}` to [dependencies]",
                    manifest.path.display(),
                    manifest.dependency_names()
                ),
            )
            .with_span(span),
        ]);
        return Ok(TrustedFlow::Stop);
    };
    let dependency_manifest_candidate = dependency.path.join("yom.toml");
    if is_network_path(&dependency_manifest_candidate) {
        return Err(TrustedGraphDenied);
    }
    let canonical_manifest = match fs::canonicalize(&dependency_manifest_candidate) {
        Ok(path) => path,
        Err(error) => {
            state.diagnose(vec![
                Diagnostic::error(
                    DiagnosticCode::UNKNOWN_MODULE,
                    format!(
                        "cannot load local dependency `{name}` declared in `{}`: \
                         cannot read manifest `{}`: {error}",
                        manifest.path.display(),
                        dependency_manifest_candidate.display()
                    ),
                )
                .with_span(span),
            ]);
            return Ok(TrustedFlow::Stop);
        }
    };
    if is_network_path(&canonical_manifest) {
        return Err(TrustedGraphDenied);
    }
    let package_dir = canonical_manifest
        .parent()
        .map(Path::to_path_buf)
        .ok_or(TrustedGraphDenied)?;
    // A declared dependency is authorized only when its canonical
    // package directory is itself granted (a sibling workspace
    // root). A symlink inside a granted root that escapes to an
    // ungranted directory is denied here, before any read.
    if !path_within_any_root(&package_dir, roots) {
        return Err(TrustedGraphDenied);
    }
    let dependency_manifest = match crate::project::load_manifest(&canonical_manifest) {
        Ok(loaded) => loaded,
        Err(message) => {
            state.diagnose(vec![
                Diagnostic::error(
                    DiagnosticCode::UNKNOWN_MODULE,
                    format!(
                        "cannot load local dependency `{name}` declared in `{}`: {message}",
                        manifest.path.display()
                    ),
                )
                .with_span(span),
            ]);
            return Ok(TrustedFlow::Stop);
        }
    };
    if dependency_manifest.package_name != name {
        state.diagnose(vec![
            Diagnostic::error(
                DiagnosticCode::UNKNOWN_MODULE,
                format!(
                    "local dependency `{name}` declared in `{}` resolves to package `{}` at `{}`; \
                     the dependency name must match [package] name",
                    manifest.path.display(),
                    dependency_manifest.package_name,
                    dependency_manifest.root.display()
                ),
            )
            .with_span(span),
        ]);
        return Ok(TrustedFlow::Stop);
    }
    if dependency_manifest.native_descriptor.is_some() {
        // ADR-034: editor queries do not support native packages
        // yet. Report E2024 at the import span without reading or
        // executing any provider code, and never try to load the
        // (absent) source entry.
        state.diagnose(vec![
            Diagnostic::error(
                DiagnosticCode::UNKNOWN_MODULE,
                format!(
                    "native package `{name}` is not supported by editor queries yet; \
                 remove the native dependency or use `yom check`/`yom build`"
                ),
            )
            .with_span(span),
        ]);
        return Ok(TrustedFlow::Stop);
    }
    let Some(entry_path) = dependency_manifest.entry.clone() else {
        return Err(TrustedGraphDenied);
    };
    let canonical_entry = match fs::canonicalize(&entry_path) {
        Ok(path) => path,
        Err(error) => {
            state.diagnose(vec![
                Diagnostic::error(
                    DiagnosticCode::UNKNOWN_MODULE,
                    format!(
                        "cannot load local dependency `{name}` declared in `{}`: entry `{}` cannot be read: {error}",
                        manifest.path.display(),
                        entry_path.display()
                    ),
                )
                .with_span(span),
            ]);
            return Ok(TrustedFlow::Stop);
        }
    };
    if is_network_path(&canonical_entry) || !canonical_entry.starts_with(&package_dir) {
        return Err(TrustedGraphDenied);
    }
    let project_identity = ProjectIdentity {
        manifest: canonical_manifest.clone(),
        entry: canonical_entry.clone(),
    };
    if let Some(existing) = state.alias_identities.get(&name) {
        if *existing != project_identity {
            let mut resolutions = [
                format!(
                    "`{}` (manifest `{}`)",
                    existing.entry.display(),
                    existing.manifest.display()
                ),
                format!(
                    "`{}` (manifest `{}`)",
                    canonical_entry.display(),
                    canonical_manifest.display()
                ),
            ];
            resolutions.sort();
            state.diagnose(vec![
                Diagnostic::error(
                    DiagnosticCode::UNKNOWN_MODULE,
                    format!(
                        "ambiguous local module `{name}`: it resolves to both {} and {}; \
                         each dependency name must identify one package",
                        resolutions[0], resolutions[1]
                    ),
                )
                .with_span(span),
            ]);
            return Ok(TrustedFlow::Stop);
        }
    } else {
        state
            .alias_identities
            .insert(name.clone(), project_identity.clone());
    }
    if let Some(position) = state
        .stack
        .iter()
        .position(|(path, _)| *path == canonical_entry)
    {
        let mut cycle: Vec<String> = state.stack[position..]
            .iter()
            .map(|(_, module_name)| module_name.clone())
            .collect();
        cycle.push(name.clone());
        state.diagnose(vec![
            Diagnostic::error(
                DiagnosticCode::UNKNOWN_MODULE,
                format!(
                    "import cycle detected: {}; project modules must not import each other cyclically",
                    cycle.join(" -> ")
                ),
            )
            .with_span(span),
        ]);
        return Ok(TrustedFlow::Stop);
    }
    let identity = ModuleIdentity::Project(project_identity);
    state.edges.push((importer_id, identity.clone(), span));
    if state.by_identity.contains_key(&identity) {
        return Ok(TrustedFlow::Next);
    }
    let disk_text = match read_source_text(&canonical_entry) {
        Ok(text) => text,
        Err(error) => {
            if has_document(&state.documents, &canonical_entry) {
                String::new()
            } else {
                state.diagnose(vec![Diagnostic::from_source_error(&error).with_span(span)]);
                return Ok(TrustedFlow::Stop);
            }
        }
    };
    let (node_index, parse_diagnostics) = register_trusted_node(
        state,
        identity.clone(),
        vec![name.clone()],
        canonical_entry.clone(),
        dependency_manifest.clone(),
        disk_text,
    )?;
    if let Some(diagnostics) = parse_diagnostics {
        state.diagnose(diagnostics);
        return Ok(TrustedFlow::Stop);
    }
    state
        .stack
        .push((canonical_entry, dependency_manifest.package_name.clone()));
    let recursion = process_trusted_imports(state, node_index, roots);
    state.stack.pop();
    recursion?;
    if state.load_diagnostics.is_some() {
        return Ok(TrustedFlow::Stop);
    }
    state.module_events.push(identity);
    Ok(TrustedFlow::Next)
}

fn finalize_trusted_graph(
    mut state: TrustedState,
    entry_identity: ModuleIdentity,
) -> Result<LoadedGraph, TrustedGraphDenied> {
    let project_count = state.nodes.len();
    // One fresh SourceMap from the snapshot materializations, in
    // registration order; reject any id/path/text pairing mismatch
    // instead of trusting it. Bundled files follow in
    // first-encounter order.
    let materializations = state.snapshots.materializations();
    if materializations.len() != project_count {
        return Err(TrustedGraphDenied);
    }
    let mut sources = SourceMap::new();
    for row in &materializations {
        let id = sources.add_file(row.path.display().to_string(), row.text.to_owned());
        if id != row.source_id {
            return Err(TrustedGraphDenied);
        }
    }
    let mut nodes: Vec<GraphNode> =
        Vec::with_capacity(project_count + state.bundled_encountered.len());
    for node in &state.nodes {
        let text = materializations
            .iter()
            .find(|row| row.source_id == node.source_id)
            .map(|row| row.text.to_owned())
            .ok_or(TrustedGraphDenied)?;
        nodes.push(GraphNode {
            source_id: node.source_id,
            identity: node.identity.clone(),
            path: node.path.clone(),
            canonical_path: Some(node.canonical_path.clone()),
            open: has_document(&state.documents, &node.canonical_path),
            text,
            bundled: false,
        });
    }
    let mut catalog_modules = Vec::new();
    let mut events = Vec::new();
    for event in &state.module_events {
        if let Some((_, source)) = state.bundled_encountered.iter().find(|(id, _)| id == event) {
            let first = catalog_modules.len();
            if let Err(errors) = load_catalog(
                &mut sources,
                source,
                BUNDLED_MODULES,
                &mut catalog_modules,
                &mut Vec::new(),
            ) {
                state.load_diagnostics.get_or_insert(errors);
                break;
            }
            for module in &catalog_modules[first..] {
                events.push(module.identity.clone());
                for import in &module.parsed().expect("catalog source").module.imports {
                    let path = import
                        .path
                        .iter()
                        .map(|p| p.name.as_str())
                        .collect::<Vec<_>>()
                        .join(".");
                    state.edges.push((
                        module.source_id,
                        ModuleIdentity::Bundled(format!("std:{path}")),
                        import.span,
                    ));
                }
            }
        } else {
            events.push(event.clone());
        }
    }
    let mut catalog_by_id = HashMap::new();
    for module in catalog_modules {
        let source = BUNDLED_MODULES
            .iter()
            .find(|m| m.path == module.path)
            .ok_or(TrustedGraphDenied)?;
        nodes.push(GraphNode {
            source_id: module.source_id,
            identity: module.identity.clone(),
            path: module.path.clone(),
            canonical_path: None,
            open: false,
            text: source.source.to_owned(),
            bundled: true,
        });
        catalog_by_id.insert(module.identity.clone(), module);
    }
    nodes.sort_by_key(|n| n.source_id.index());
    let mut id_by_identity: HashMap<ModuleIdentity, SourceId> = HashMap::new();
    for node in &nodes {
        id_by_identity.insert(node.identity.clone(), node.source_id);
    }

    let mut parsed_by_identity: HashMap<ModuleIdentity, ParseResult> = HashMap::new();
    for node in state.nodes {
        parsed_by_identity.insert(node.identity, node.parsed);
    }
    let entry_parsed = parsed_by_identity
        .remove(&entry_identity)
        .ok_or(TrustedGraphDenied)?;
    let entry_source_id = *id_by_identity
        .get(&entry_identity)
        .ok_or(TrustedGraphDenied)?;
    let load_diagnostics = state.load_diagnostics.take().unwrap_or_default();

    let mut modules: Vec<LoadedModule> = Vec::new();
    for event in &events {
        if let Some(parsed) = parsed_by_identity.remove(event) {
            let info = nodes
                .iter()
                .find(|node| &node.identity == event)
                .ok_or(TrustedGraphDenied)?;
            modules.push(LoadedModule {
                path: info.path.clone(),
                identity: event.clone(),
                body: LoadedBody::Source(parsed),
                source_id: info.source_id,
                trusted_ops: &[],
                bundled: false,
            });
        } else if let Some(module) = catalog_by_id.remove(event) {
            modules.push(module);
        } else {
            return Err(TrustedGraphDenied);
        }
    }

    let mut query_order: Vec<SourceId> = modules.iter().map(|module| module.source_id).collect();
    // Loading stops on the first failure. The unfinished DFS branch was
    // registered parent first, so unwind it after the completed modules.
    for node in nodes.iter().rev() {
        if node.source_id != entry_source_id && !query_order.contains(&node.source_id) {
            query_order.push(node.source_id);
        }
    }
    query_order.push(entry_source_id);

    let edges: Vec<GraphEdge> = state
        .edges
        .iter()
        .filter_map(|(importer, identity, span)| {
            id_by_identity.get(identity).map(|imported| GraphEdge {
                importer: *importer,
                imported: *imported,
                span: *span,
            })
        })
        .collect();

    Ok(LoadedGraph {
        sources,
        entry_source_id,
        entry_parsed,
        modules,
        edges,
        nodes,
        query_order,
        load_diagnostics,
        protected_paths: state.protected_paths,
    })
}

/// Builds the trusted project graph rooted at the queried
/// document's package (`documents[target]` must be that package's
/// canonical entry). See the section comment above for the trust
/// rules; any refusal is `TrustedGraphDenied` and reads nothing it
/// was not granted.
pub(crate) fn load_trusted_graph(
    roots: &[PathBuf],
    documents: &[(PathBuf, String, i64)],
    target: usize,
) -> Result<LoadedGraph, TrustedGraphDenied> {
    let granted_roots = canonical_trusted_roots(roots);
    if granted_roots.is_empty() {
        return Err(TrustedGraphDenied);
    }
    let Some((target_path, _, _)) = documents.get(target) else {
        return Err(TrustedGraphDenied);
    };
    if !target_path.is_absolute() || is_network_path(target_path) {
        return Err(TrustedGraphDenied);
    }
    let canonical_target = fs::canonicalize(target_path).map_err(|_| TrustedGraphDenied)?;
    if is_network_path(&canonical_target)
        || !path_within_any_root(&canonical_target, &granted_roots)
    {
        return Err(TrustedGraphDenied);
    }

    let mut canonical_documents: Vec<(PathBuf, String, i64)> = Vec::new();
    for (path, text, version) in documents {
        if !path.is_absolute() || is_network_path(path) {
            continue;
        }
        if let Ok(canonical) = fs::canonicalize(path)
            && !is_network_path(&canonical)
            && path_within_any_root(&canonical, &granted_roots)
        {
            canonical_documents.push((canonical, text.clone(), *version));
        }
    }

    let Some(manifest_candidate) = canonical_target
        .ancestors()
        .skip(1)
        .take_while(|dir| path_within_any_root(dir, &granted_roots))
        .map(|dir| dir.join("yom.toml"))
        .find(|candidate| candidate.is_file())
    else {
        return Err(TrustedGraphDenied);
    };
    if is_network_path(&manifest_candidate) {
        return Err(TrustedGraphDenied);
    }
    let canonical_manifest =
        fs::canonicalize(&manifest_candidate).map_err(|_| TrustedGraphDenied)?;
    if is_network_path(&canonical_manifest) {
        return Err(TrustedGraphDenied);
    }
    let package_dir = canonical_manifest
        .parent()
        .map(Path::to_path_buf)
        .ok_or(TrustedGraphDenied)?;
    if !path_within_any_root(&package_dir, &granted_roots) {
        return Err(TrustedGraphDenied);
    }
    let manifest =
        crate::project::load_manifest(&canonical_manifest).map_err(|_| TrustedGraphDenied)?;
    let Some(entry_path) = manifest.entry.clone() else {
        return Err(TrustedGraphDenied);
    };
    let canonical_entry = fs::canonicalize(&entry_path).map_err(|_| TrustedGraphDenied)?;
    if canonical_entry != canonical_target || !canonical_entry.starts_with(&package_dir) {
        return Err(TrustedGraphDenied);
    }
    let entry_identity = ModuleIdentity::Project(ProjectIdentity {
        manifest: canonical_manifest.clone(),
        entry: canonical_entry.clone(),
    });

    let mut state = TrustedState {
        documents: canonical_documents,
        snapshots: ProjectSnapshots::new(),
        nodes: Vec::new(),
        by_identity: HashMap::new(),
        alias_identities: HashMap::new(),
        module_events: Vec::new(),
        bundled_encountered: Vec::new(),
        edges: Vec::new(),
        stack: Vec::new(),
        load_diagnostics: None,
        protected_paths: Vec::new(),
    };
    let disk_text = match read_source_text(&canonical_entry) {
        Ok(text) => text,
        Err(_) => {
            if has_document(&state.documents, &canonical_entry) {
                String::new()
            } else {
                return Err(TrustedGraphDenied);
            }
        }
    };
    state.alias_identities.insert(
        manifest.package_name.clone(),
        ProjectIdentity {
            manifest: canonical_manifest.clone(),
            entry: canonical_entry.clone(),
        },
    );
    let (entry_index, parse_diagnostics) = register_trusted_node(
        &mut state,
        entry_identity.clone(),
        vec![manifest.package_name.clone()],
        canonical_entry.clone(),
        manifest.clone(),
        disk_text,
    )?;
    if let Some(diagnostics) = parse_diagnostics {
        state.diagnose(diagnostics);
    } else {
        state
            .stack
            .push((canonical_entry.clone(), manifest.package_name.clone()));
        let processing = process_trusted_imports(&mut state, entry_index, &granted_roots);
        state.stack.pop();
        processing?;
    }
    finalize_trusted_graph(state, entry_identity)
}

/// The one reviewed `std.io` signature (ADR-020).
const READ_LINE_SIGNATURE: &str = "pub fn read_line() -> Result[string, InputError]";
/// The one reviewed `std.convert` signature (ADR-020).
const PARSE_INT_SIGNATURE: &str = "pub fn parse_int(text: string) -> Result[int, InputError]";

/// Reviewed non-primitive parameter shapes (P3.40, ADR-027): exact
/// `(catalog module, function, shape)` rows. A bundled function may
/// take an `Option[int]` (read), `Option[string]` (take) or
/// `Result[int, InputError]` (read) parameter only when its own row
/// appears here; the mode rule is enforced separately below.
const REVIEWED_PARAM_SHAPES: &[(&str, &str, &str)] = &[
    ("std.option", "is_some_int", "Option[int]"),
    ("std.option", "is_none_int", "Option[int]"),
    ("std.option", "unwrap_or_int", "Option[int]"),
    ("std.option", "unwrap_or_zero_int", "Option[int]"),
    ("std.option", "is_some_string", "Option[string]"),
    ("std.option", "is_none_string", "Option[string]"),
    ("std.option", "unwrap_or_string", "Option[string]"),
    ("std.option", "unwrap_or_empty_string", "Option[string]"),
    ("std.result", "is_ok", "Result[int, InputError]"),
    ("std.result", "is_err", "Result[int, InputError]"),
    ("std.result", "unwrap_or_int", "Result[int, InputError]"),
    (
        "std.result",
        "unwrap_or_zero_int",
        "Result[int, InputError]",
    ),
    ("std.result", "to_option_int", "Result[int, InputError]"),
    ("std.result", "error_code_int", "Result[int, InputError]"),
];

/// Reviewed non-primitive return shapes (P3.40, ADR-027): exact
/// `(catalog module, function, shape)` rows. The two older exact
/// `Result` signatures (`std.io.read_line`, `std.convert.parse_int`)
/// are checked separately by the exact-signature branch above before
/// this table is consulted. Checked writes in `std.io` and `std.log`
/// are the only `Result[int, InputError]` returns listed here.
const REVIEWED_RETURN_SHAPES: &[(&str, &str, &str)] = &[
    ("std.math", "abs_checked", "Option[int]"),
    ("std.math", "neg_checked", "Option[int]"),
    ("std.math", "add_checked", "Option[int]"),
    ("std.math", "sub_checked", "Option[int]"),
    ("std.math", "mul_checked", "Option[int]"),
    ("std.math", "div_checked", "Option[int]"),
    ("std.math", "rem_checked", "Option[int]"),
    ("std.math", "gcd_checked", "Option[int]"),
    ("std.math", "lcm_checked", "Option[int]"),
    ("std.math", "pow_checked", "Option[int]"),
    ("std.math", "factorial_checked", "Option[int]"),
    ("std.math", "div_floor", "Option[int]"),
    ("std.math", "div_ceil", "Option[int]"),
    ("std.math", "rem_euclid", "Option[int]"),
    ("std.math", "sqrt_floor", "Option[int]"),
    ("std.math", "divide_mode", "Option[int]"),
    ("std.decimal", "from_int", "Option[int]"),
    ("std.decimal", "whole_part", "Option[int]"),
    ("std.decimal", "rescale_trunc", "Option[int]"),
    ("std.decimal", "rescale_half_up", "Option[int]"),
    ("std.decimal", "rescale_half_even", "Option[int]"),
    ("std.decimal", "add_same_scale", "Option[int]"),
    ("std.decimal", "sub_same_scale", "Option[int]"),
    ("std.decimal", "add", "Option[int]"),
    ("std.decimal", "sub", "Option[int]"),
    ("std.decimal", "mul_trunc", "Option[int]"),
    ("std.decimal", "mul_half_up", "Option[int]"),
    ("std.decimal", "mul_half_even", "Option[int]"),
    ("std.decimal", "div_trunc", "Option[int]"),
    ("std.decimal", "div_half_up", "Option[int]"),
    ("std.decimal", "div_half_even", "Option[int]"),
    ("std.decimal", "compare", "Option[int]"),
    ("std.decimal", "scale_up", "Option[int]"),
    ("std.decimal", "rescale_mode", "Option[int]"),
    ("std.decimal", "add_or_subtract", "Option[int]"),
    ("std.decimal", "mul_mode", "Option[int]"),
    ("std.decimal", "div_mode", "Option[int]"),
    ("std.bytes", "decode_utf8", "Option[string]"),
    ("std.bytes", "find", "Option[int]"),
    ("std.sort", "binary_search", "Option[int]"),
    ("std.random", "next_bounded", "Option[int]"),
    ("std.option", "some_int", "Option[int]"),
    ("std.option", "none_int", "Option[int]"),
    ("std.option", "some_string", "Option[string]"),
    ("std.option", "none_string", "Option[string]"),
    ("std.result", "to_option_int", "Option[int]"),
    ("std.string", "find", "Option[int]"),
    ("std.string", "split_at", "Option[string]"),
    ("std.csv", "field_at", "Option[string]"),
    ("std.csv", "field_count", "Option[int]"),
    ("std.io", "write", "Result[int, InputError]"),
    ("std.io", "write_line", "Result[int, InputError]"),
    ("std.log", "info", "Result[int, InputError]"),
    ("std.log", "warn", "Result[int, InputError]"),
    ("std.log", "error", "Result[int, InputError]"),
];

fn reviewed_shape_allows(
    table: &[(&str, &str, &str)],
    dotted: &str,
    function: &str,
    shape: &str,
) -> bool {
    table.iter().any(|(module, name, expected)| {
        *module == dotted && *name == function && *expected == shape
    })
}

/// One reviewed interactive signature keyed by catalog identity
/// (ADR-020): function name, expected spelling, exact parameters
/// (name, bare type spelling) and exact `Result` success spelling.
struct ReviewedSignature {
    name: &'static str,
    expected: &'static str,
    params: &'static [(&'static str, &'static str)],
    success: &'static str,
}

/// Validates the P3.26 bundled-source shape (ADR-015): only top-level
/// functions over primitive types. Transitive imports, nominal types,
/// tests, methods and non-primitive signatures are rejected (`E2024`)
/// rather than silently dropped, so a future catalog entry cannot ship
/// constructs the loader does not yet honor.
///
/// ADR-020 extends exactly two signatures beyond primitives: the
/// catalog identity `std.io` must expose precisely
/// `pub fn read_line() -> Result[string, InputError]` and `std.convert`
/// precisely `pub fn parse_int(text: string) -> Result[int, InputError]`
/// (public, no receiver, default read parameters), and deviations are
/// rejected with `E2024` naming the expected reviewed signature.
/// Everywhere else — including private helpers in those modules —
/// parameters stay primitive-only (no `Result`/`Option`/array
/// parameters) and returns stay primitive or the module's one reviewed
/// `ResultOfInput` shape; for other modules returns stay primitive.
///
/// P3.40 (ADR-027) widens the shared shapes, still fail-closed and
/// keyed by exact catalog identity plus exact function name, never by
/// source spelling or a module-wide allowlist:
///
/// - `Option[int]` returns and `Option[string]` returns are allowed
///   only for the reviewed `(module, function, shape)` rows in
///   `REVIEWED_RETURN_SHAPES`.
/// - `Option[int]` parameters (read mode: the value is Copy, so the
///   caller keeps it) and `Option[string]` parameters (`take` mode:
///   a non-Copy option is consumed by matching) are allowed only for
///   the reviewed rows in `REVIEWED_PARAM_SHAPES` in `std.option`.
/// - `Result[int, InputError]` parameters (read mode: the value is
///   Copy, so a completed call discharges the caller's ADR-019
///   obligation and the callee starts a fresh one it must handle
///   explicitly — there is no implicit handling) are allowed only
///   for the reviewed rows in `REVIEWED_PARAM_SHAPES` in `std.result`.
/// - `Result[int, InputError]` returns are allowed only for the
///   reviewed checked-write rows in `REVIEWED_RETURN_SHAPES`; the two
///   exact ADR-020 signatures (`std.io.read_line`,
///   `std.convert.parse_int`) go through the exact branch above.
///
/// Everything else — other payloads (`Option[bool]`, nested
/// `Option[Option[int]]`, `Result[string, InputError]` parameters or
/// unreviewed returns, arrays) — keeps the original `E2024`
/// rejection, including in private helpers.
///
/// ADR-029 adds one more exact branch, keyed by the same catalog
/// identity: `std.env` and `std.fs` must declare exactly their public wrappers
/// of the `EnvOp` descriptor table (no private helpers), with the
/// descriptor's parameter names, modes and canonical types; the
/// generic primitive-only rules are not relaxed for any other
/// module. The loader separately validates the env trusted-operation
/// grant (see `validate_env_trusted_grant`).
pub(crate) fn validate_bundled_module(dotted: &str, parsed: &ParseResult) -> Vec<Diagnostic> {
    let module = &parsed.module;
    let mut diagnostics = Vec::new();
    let reject = |diagnostics: &mut Vec<Diagnostic>, span: yom_source::SourceSpan, what: &str| {
        diagnostics.push(
            Diagnostic::error(
                DiagnosticCode::UNKNOWN_MODULE,
                format!("bundled module `{dotted}` has an unsupported shape: {what}"),
            )
            .with_span(span),
        );
    };
    for declaration in &module.traits {
        reject(
            &mut diagnostics,
            declaration.name.span,
            "bundled modules contain only top-level functions over primitive types",
        );
    }
    for implementation in &module.impls {
        reject(
            &mut diagnostics,
            implementation.span,
            "bundled modules contain only top-level functions over primitive types",
        );
    }
    let operations: &[EnvOp] = match dotted {
        "std.env" => &EnvOp::ENV,
        "std.fs" => &EnvOp::FS,
        "std.bytes" => &EnvOp::BYTES,
        "std.json" => &EnvOp::JSON,
        "std.process" => &EnvOp::PROCESS,
        _ => &[],
    };
    if !operations.is_empty() {
        let legacy_names = [
            "quote_string",
            "serialize_int",
            "serialize_bool",
            "serialize_null",
            "hex_pair",
        ];
        // Exact public wrappers of the `EnvOp` descriptor table, each
        // paired with the trusted private operation of the same
        // signature. The descriptor (`name`, `modes`, `signature`)
        // is the one source for public names, parameter modes and
        // canonical types; this branch only checks the parsed
        // spelling against it. Declaration order is not significant,
        // but the set is exact: absent, duplicate, renamed,
        // retyped (including reordered payloads and wrong owners),
        // mode-changed and extra declarations (including private
        // helpers and intrinsic shadows) are all E2024. The generic
        // function loop below is skipped for this module so the env
        // shapes are not relaxed for any other catalog identity.
        let rendered_signature = |op: EnvOp, signature: &ExternalFunctionInfo| {
            let names = &signature.param_names;
            let params: Vec<String> = op
                .modes()
                .iter()
                .zip(names.iter())
                .zip(signature.params.iter())
                .map(|((mode, name), canonical)| {
                    format!("{}{name}: {}", mode.modifier(), canonical.display_name())
                })
                .collect();
            if matches!(
                signature.return_type,
                CanonicalType::Primitive(Primitive::Void)
            ) {
                format!("pub fn {}({})", op.name(), params.join(", "))
            } else {
                format!(
                    "pub fn {}({}) -> {}",
                    op.name(),
                    params.join(", "),
                    signature.return_type.display_name()
                )
            }
        };
        let expected: Vec<String> = operations
            .iter()
            .map(|&op| rendered_signature(op, &op.signature(module.span)))
            .collect();
        for function in &module.functions {
            let is_legacy =
                dotted == "std.json" && legacy_names.contains(&function.name.name.as_str());
            if dotted != "std.bytes"
                && !(dotted == "std.fs" && function.name.name == "read_bytes")
                && !is_legacy
                && !operations.iter().any(|op| function.name.name == op.name())
            {
                reject(
                    &mut diagnostics,
                    function.name.span,
                    &format!(
                        "unexpected function `{}`; expected exactly the reviewed \
                         public signatures: {}",
                        function.name.name,
                        expected.join(", ")
                    ),
                );
            }
        }
        if dotted == "std.json" {
            type LegacySignature = (
                &'static str,
                bool,
                &'static [(&'static str, &'static str)],
                &'static str,
            );
            let legacy: &[LegacySignature] = &[
                ("quote_string", true, &[("text", "string")], "string"),
                ("serialize_int", true, &[("value", "int")], "string"),
                ("serialize_bool", true, &[("value", "bool")], "string"),
                ("serialize_null", true, &[], "string"),
                ("hex_pair", false, &[("value", "int")], "string"),
            ];
            for &(name, is_pub, params, result) in legacy {
                let found: Vec<_> = module
                    .functions
                    .iter()
                    .filter(|function| function.name.name == name)
                    .collect();
                let Some(function) = found.first() else {
                    reject(
                        &mut diagnostics,
                        module.span,
                        &format!("missing the reviewed std.json function `{name}`"),
                    );
                    continue;
                };
                for duplicate in found.iter().skip(1) {
                    reject(
                        &mut diagnostics,
                        duplicate.name.span,
                        &format!("duplicate function `{name}` in std.json"),
                    );
                }
                let params_exact = function.params.len() == params.len()
                    && function.params.iter().zip(params.iter()).all(
                        |(param, (expected_name, expected_type))| {
                            param.mode == yom_hir::ParamMode::Read
                                && param.name.name == *expected_name
                                && param.ty.array.is_none()
                                && param.ty.type_args.is_none()
                                && param.ty.name.name == *expected_type
                        },
                    );
                let return_exact = function.return_type.as_ref().is_some_and(|ty| {
                    ty.array.is_none() && ty.type_args.is_none() && ty.name.name == result
                });
                if function.is_pub != is_pub
                    || function.receiver.is_some()
                    || !params_exact
                    || !return_exact
                {
                    reject(
                        &mut diagnostics,
                        function.name.span,
                        &format!(
                            "function `{name}` does not match its reviewed std.json signature"
                        ),
                    );
                }
            }
        }
        for &op in operations {
            let signature = op.signature(module.span);
            let expected_signature = rendered_signature(op, &signature);
            let found: Vec<_> = module
                .functions
                .iter()
                .filter(|function| function.name.name == op.name())
                .collect();
            let Some(function) = found.first() else {
                reject(
                    &mut diagnostics,
                    module.span,
                    &format!(
                        "missing the reviewed public signature: \
                         expected `{expected_signature}`"
                    ),
                );
                continue;
            };
            for duplicate in found.iter().skip(1) {
                reject(
                    &mut diagnostics,
                    duplicate.name.span,
                    &format!(
                        "duplicate function `{}`; expected `{expected_signature}`",
                        duplicate.name.name
                    ),
                );
            }
            let expected_names = &signature.param_names;
            let params_exact = function.params.len() == signature.params.len()
                && function.params.len() == expected_names.len()
                && function
                    .params
                    .iter()
                    .zip(expected_names.iter())
                    .zip(op.modes().iter())
                    .zip(signature.params.iter())
                    .all(|(((param, expected_name), mode), canonical)| {
                        param.mode == *mode
                            && &param.name.name == expected_name
                            && param.ty.array.is_none()
                            && param.ty.type_args.is_none()
                            && param.ty.name.name == canonical.display_name()
                    });
            let return_exact = match (&signature.return_type, &function.return_type) {
                (CanonicalType::Primitive(Primitive::Void), None) => true,
                (canonical, Some(ty)) if ty.array.is_none() => {
                    let (name, payloads) = match canonical {
                        CanonicalType::Result(ok, err) => ("Result".to_owned(), vec![ok, err]),
                        CanonicalType::Option(inner) => ("Option".to_owned(), vec![inner]),
                        leaf => (leaf.display_name(), vec![]),
                    };
                    ty.name.name == name
                        && match &ty.type_args {
                            None => payloads.is_empty(),
                            Some(args) => {
                                !payloads.is_empty()
                                    && args.len() == payloads.len()
                                    && args.iter().zip(payloads).all(|(arg, expected)| {
                                        if arg.array.is_some() {
                                            return false;
                                        }
                                        match expected.as_ref() {
                                            CanonicalType::Option(inner) => arg.name.name
                                                == "Option"
                                                && arg.type_args.as_deref().is_some_and(|args| {
                                                    matches!(args, [ty] if ty.array.is_none()
                                                            && ty.type_args.is_none()
                                                            && ty.name.name == inner.display_name())
                                                }),
                                            leaf => {
                                                arg.type_args.is_none()
                                                    && arg.name.name == leaf.display_name()
                                            }
                                        }
                                    })
                            }
                        }
                }
                _ => false,
            };
            if function.receiver.is_some()
                || function.is_pub == EnvOp::BYTES.contains(&op)
                || !params_exact
                || !return_exact
            {
                reject(
                    &mut diagnostics,
                    function.name.span,
                    &format!(
                        "function `{}` does not match the reviewed signature: \
                         expected `{expected_signature}`",
                        function.name.name
                    ),
                );
            }
        }
        return diagnostics;
    }
    // The reviewed interactive signatures (ADR-020), keyed by catalog
    // identity: dotted path -> (function name, expected signature,
    // exact parameter names/types, exact `Result` success spelling).
    let reviewed: Option<ReviewedSignature> = match dotted {
        "std.io" => Some(ReviewedSignature {
            name: "read_line",
            expected: READ_LINE_SIGNATURE,
            params: &[],
            success: "string",
        }),
        "std.convert" => Some(ReviewedSignature {
            name: "parse_int",
            expected: PARSE_INT_SIGNATURE,
            params: &[("text", "string")],
            success: "int",
        }),
        _ => None,
    };
    let mut reviewed_present = false;
    for function in &module.functions {
        let is_reviewed_name = reviewed
            .as_ref()
            .is_some_and(|reviewed| function.name.name == reviewed.name);
        if is_reviewed_name {
            reviewed_present = true;
        }
        if is_reviewed_name && let Some(reviewed) = &reviewed {
            let expected = reviewed.expected;
            let params = reviewed.params;
            let success = reviewed.success;
            // Exact reviewed signature: public, no receiver, exact
            // default-read parameters, exact `ResultOfInput` return.
            // The driver does not name the AST crate, so the spelling
            // checks read the type expressions structurally here.
            let params_exact = function.params.len() == params.len()
                && function
                    .params
                    .iter()
                    .zip(params.iter())
                    .all(|(param, (name, ty))| {
                        param.mode == yom_hir::ParamMode::Read
                            && param.name.name == *name
                            && param.ty.array.is_none()
                            && param.ty.type_args.is_none()
                            && param.ty.name.name == *ty
                    });
            let return_exact = function.return_type.as_ref().is_some_and(|return_type| {
                return_type.array.is_none()
                    && return_type.name.name == "Result"
                    && return_type.type_args.as_ref().is_some_and(|args| {
                        args.len() == 2
                            && args[0].array.is_none()
                            && args[0].type_args.is_none()
                            && args[0].name.name == success
                            && args[1].array.is_none()
                            && args[1].type_args.is_none()
                            && args[1].name.name == "InputError"
                    })
            });
            if function.receiver.is_some() || !function.is_pub || !params_exact || !return_exact {
                reject(
                    &mut diagnostics,
                    function.name.span,
                    &format!(
                        "function `{}` does not match the reviewed signature: \
                         expected `{expected}`",
                        function.name.name
                    ),
                );
            }
            continue;
        }
        if function.receiver.is_some() {
            reject(
                &mut diagnostics,
                function.name.span,
                "bundled modules contain only top-level functions, not methods",
            );
        }
        // Ordinary declaration graphs are checked by merge_project, including
        // private-type exposure and nested Result payloads.
        if !module.structs.is_empty() || !module.enums.is_empty() || !module.imports.is_empty() {
            continue;
        }
        for param in &function.params {
            // Inline spelling checks (the driver does not name the AST
            // crate): plain primitive name, no array wrapper; or one
            // of the reviewed P3.40 applications below. This rejects
            // arrays and every other `Result`/`Option` shape,
            // including in private helpers (ADR-020, ADR-027).
            let is_primitive = param.ty.array.is_none()
                && param.ty.type_args.is_none()
                && Primitive::from_name(&param.ty.name.name).is_some();
            // `Option[int]` / `Option[string]`: one plain primitive
            // payload argument, exactly `int` or `string`.
            let is_option_int = param.ty.array.is_none()
                && param.ty.name.name == "Option"
                && param.ty.type_args.as_ref().is_some_and(|args| {
                    args.len() == 1
                        && args[0].array.is_none()
                        && args[0].type_args.is_none()
                        && args[0].name.name == "int"
                });
            let is_option_string = param.ty.array.is_none()
                && param.ty.name.name == "Option"
                && param.ty.type_args.as_ref().is_some_and(|args| {
                    args.len() == 1
                        && args[0].array.is_none()
                        && args[0].type_args.is_none()
                        && args[0].name.name == "string"
                });
            let is_result_int_input = param.ty.array.is_none()
                && param.ty.name.name == "Result"
                && param.ty.type_args.as_ref().is_some_and(|args| {
                    args.len() == 2
                        && args[0].array.is_none()
                        && args[0].type_args.is_none()
                        && args[0].name.name == "int"
                        && args[1].array.is_none()
                        && args[1].type_args.is_none()
                        && args[1].name.name == "InputError"
                });
            // Reviewed parameter shapes (P3.40): exact catalog
            // function rows. `Option` values are inspected only by
            // their listed `std.option` functions — read for the Copy
            // `Option[int]`, `take` for the consuming
            // `Option[string]` — and `Result[int, InputError]` values
            // only by their listed `std.result` functions, as an
            // ordinary Copy read. The checker and ownership analyses
            // keep enforcing the underlying call rules (including
            // E2025 inside the callee).
            let param_shape = if is_option_int {
                Some("Option[int]")
            } else if is_option_string {
                Some("Option[string]")
            } else if is_result_int_input {
                Some("Result[int, InputError]")
            } else {
                None
            };
            let is_reviewed_param = match param_shape {
                Some("Option[int]") => {
                    param.mode == yom_hir::ParamMode::Read
                        && reviewed_shape_allows(
                            REVIEWED_PARAM_SHAPES,
                            dotted,
                            &function.name.name,
                            "Option[int]",
                        )
                }
                Some("Option[string]") => {
                    param.mode == yom_hir::ParamMode::Take
                        && reviewed_shape_allows(
                            REVIEWED_PARAM_SHAPES,
                            dotted,
                            &function.name.name,
                            "Option[string]",
                        )
                }
                Some("Result[int, InputError]") => {
                    param.mode == yom_hir::ParamMode::Read
                        && reviewed_shape_allows(
                            REVIEWED_PARAM_SHAPES,
                            dotted,
                            &function.name.name,
                            "Result[int, InputError]",
                        )
                }
                _ => false,
            };
            if !is_primitive && !is_reviewed_param {
                reject(
                    &mut diagnostics,
                    param.ty.span,
                    "bundled module functions take only primitive parameter types \
                     or the reviewed Option/Result shape for that exact catalog function",
                );
            }
        }
        if let Some(return_type) = &function.return_type {
            let return_shape = if return_type.array.is_none() && return_type.name.name == "Option" {
                return_type.type_args.as_ref().and_then(|args| {
                    if args.len() == 1 && args[0].array.is_none() && args[0].type_args.is_none() {
                        match args[0].name.name.as_str() {
                            "int" => Some("Option[int]"),
                            "string" => Some("Option[string]"),
                            _ => None,
                        }
                    } else {
                        None
                    }
                })
            } else if return_type.array.is_none() && return_type.name.name == "Result" {
                return_type.type_args.as_ref().and_then(|args| {
                    if args.len() == 2
                        && args[0].array.is_none()
                        && args[0].type_args.is_none()
                        && args[0].name.name == "int"
                        && args[1].array.is_none()
                        && args[1].type_args.is_none()
                        && args[1].name.name == "InputError"
                    {
                        Some("Result[int, InputError]")
                    } else {
                        None
                    }
                })
            } else {
                None
            };
            let is_reviewed_return = return_shape.is_some_and(|shape| {
                reviewed_shape_allows(REVIEWED_RETURN_SHAPES, dotted, &function.name.name, shape)
            });
            if !is_reviewed_return
                && (return_type.array.is_some()
                    || return_type.type_args.is_some()
                    || Primitive::from_name(&return_type.name.name).is_none())
            {
                reject(
                    &mut diagnostics,
                    return_type.span,
                    "bundled module functions return only primitive types \
                     or the reviewed Option/Result shape for that exact catalog function",
                );
            }
        }
    }
    if let Some(reviewed) = &reviewed
        && !reviewed_present
    {
        let expected = reviewed.expected;
        reject(
            &mut diagnostics,
            module.span,
            &format!("missing the reviewed public signature: expected `{expected}`"),
        );
    }
    diagnostics
}

/// Grant each host operation once, only to its own catalog identity.
pub(crate) fn validate_env_trusted_grant(
    dotted: &str,
    trusted_ops: &[TrustedPrivateOp],
    span: SourceSpan,
) -> Vec<Diagnostic> {
    let spell = |ops: &[TrustedPrivateOp]| {
        ops.iter()
            .map(|op| TrustedPrivateOp::name(*op))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let env_ops = match dotted {
        "std.env" => ENV_TRUSTED_OPS,
        "std.fs" => FS_TRUSTED_OPS,
        "std.bytes" => BYTES_TRUSTED_OPS,
        "std.json" => JSON_TRUSTED_OPS,
        "std.process" => PROCESS_TRUSTED_OPS,
        _ => &[],
    };
    if !env_ops.is_empty() {
        let exact = trusted_ops.len() == env_ops.len()
            && env_ops
                .iter()
                .all(|expected| trusted_ops.iter().filter(|op| *op == expected).count() == 1);
        if exact {
            Vec::new()
        } else {
            vec![
                Diagnostic::error(
                    DiagnosticCode::UNKNOWN_MODULE,
                    format!(
                        "bundled module `{dotted}` has an incorrect trusted-operation grant: \
                         expected exactly [{}], found [{}]",
                        spell(env_ops),
                        spell(trusted_ops)
                    ),
                )
                .with_span(span),
            ]
        }
    } else if trusted_ops.iter().any(|op| {
        ENV_TRUSTED_OPS.contains(op)
            || FS_TRUSTED_OPS.contains(op)
            || BYTES_TRUSTED_OPS.contains(op)
            || PROCESS_TRUSTED_OPS.contains(op)
            || JSON_ONLY_TRUSTED_OPS.contains(op)
    }) {
        vec![
            Diagnostic::error(
                DiagnosticCode::UNKNOWN_MODULE,
                format!(
                    "bundled module `{dotted}` has an incorrect trusted-operation grant: \
                     host operations are restricted to their own modules, found [{}]",
                    spell(trusted_ops)
                ),
            )
            .with_span(span),
        ]
    } else {
        Vec::new()
    }
}

/// Keep every checker row until relocation, including potentially conflicting
/// bindings that map to one merged symbol.
#[derive(Default)]
pub(crate) struct CollectionBindings {
    locals: Vec<(SymbolId, Type)>,
    aggregates: Vec<yom_mir::AggregateRow>,
    signatures: Vec<yom_mir::SignatureRow>,
    options: Vec<(SymbolId, Type)>,
    collections: Vec<(SymbolId, yom_types::CollectionInfo)>,
}

impl CollectionBindings {
    pub(crate) fn checked(
        info: &yom_types::TypeInfo,
        origins: &HashMap<SymbolId, (usize, usize)>,
    ) -> Self {
        let mut aggregates = yom_mir::AggregateRow::from_source(info, origins);
        aggregates.extend(yom_mir::AggregateRow::from_results(info));
        aggregates.extend(yom_mir::AggregateRow::from_conversions(info));
        Self {
            locals: info.binding_types().into_iter().collect(),
            aggregates,
            signatures: yom_mir::SignatureRow::from_checked(info),
            options: info.option_bindings().collect(),
            collections: info
                .structs()
                .iter()
                .filter_map(|s| Some((s.symbol, s.collection.clone()?)))
                .collect(),
        }
    }

    fn remap(&mut self, map: &dyn Fn(SymbolId) -> SymbolId) {
        for (symbol, ty) in &mut self.locals {
            *symbol = map(*symbol);
            remap_type(ty, map);
        }
        for row in &mut self.aggregates {
            row.remap(map, &|ty| remap_type(ty, map));
        }
        for row in &mut self.signatures {
            row.remap(map, &|ty| remap_type(ty, map));
        }
        for (symbol, payload) in &mut self.options {
            *symbol = map(*symbol);
            remap_type(payload, map);
        }
        for (symbol, collection) in &mut self.collections {
            *symbol = map(*symbol);
            for argument in &mut collection.arguments {
                remap_type(argument, map);
            }
        }
    }
}

pub(crate) struct MergedIdentities {
    pub locals: HashMap<SymbolId, Type>,
    pub aggregates: yom_mir::AggregateFacts,
    pub signatures: yom_mir::SignatureFacts,
    pub enum_keys: HashMap<CanonicalType, SymbolId>,
    pub collections: yom_mir::CollectionFacts,
}

/// One bundled module's lowered HIR plus the size of its local symbol
/// table, ready to merge into the entry module's identity space.
pub(crate) struct BundledHir {
    /// Dotted path segments (the function-name prefix).
    pub path: Vec<String>,
    /// Lowered HIR still using exporter-local symbol IDs.
    pub hir: HirModule,
    /// Number of symbols in the exporter's resolution table.
    pub symbol_count: usize,
    /// Canonical (semantic) identity of each compiler-known enum in
    /// the exporter, keyed by exporter-local symbol (ADR-020). The
    /// merge remaps these structurally instead of by offset; source
    /// declarations are absent from this map and keep offset mapping.
    pub enum_keys: HashMap<SymbolId, CanonicalType>,
    pub bindings: CollectionBindings,
    /// Placeholder symbols in this module mapped to their already-offset
    /// target symbols in the merged program.
    pub external_targets: HashMap<SymbolId, SymbolId>,
}

/// Merges imported HIR modules into the entry module (ADR-015,
/// ADR-020).
///
/// Entry symbols keep their IDs. Each imported module's ordinary
/// symbols are offset past every preceding table, so identities stay
/// unique across modules; the entry's placeholder symbols for
/// qualified calls are rewritten to the corresponding offset exporter
/// symbols; and imported function names gain their module-path prefix
/// (`std.math.min`), which keeps MIR function names and native symbols
/// unique without touching the entry's own `main`.
///
/// Compiler-known enums (`InputError`, `Option[T]`, `Result[T, E]`)
/// are the exception (ADR-020): they are keyed structurally by kind
/// and recursively canonical payloads, never by exporter-local symbol
/// number. The map is seeded with the entry's own specializations;
/// a missing key allocates a fresh non-colliding ID beyond every
/// ordinary symbol range and emits exactly one definition for the key
/// (cloned from the first exporter template, payload types remapped
/// recursively). Source declarations keep ordinary offset relocation
/// and stay module-qualified by their offset identity.
///
/// `external_targets` maps an entry placeholder symbol to the global
/// symbol of the exported function; `entry_symbol_count` is the size of
/// the entry resolution table plus its synthetic range (the first
/// offset base); `entry_enum_keys` is the entry's canonical enum map.
pub(crate) fn merge_hir_modules(
    mut entry: HirModule,
    entry_symbol_count: usize,
    external_targets: &HashMap<SymbolId, SymbolId>,
    bundled: Vec<BundledHir>,
    entry_enum_keys: &HashMap<SymbolId, CanonicalType>,
    mut bindings: CollectionBindings,
) -> (HirModule, MergedIdentities) {
    if !external_targets.is_empty() {
        let map = |symbol| external_targets.get(&symbol).copied().unwrap_or(symbol);
        remap_hir_module(&mut entry, &map);
        bindings.remap(&map);
    }
    let span = entry.span;
    let mut structs = entry.structs;
    let mut enums = entry.enums;
    let mut functions = entry.functions;
    let mut instances = entry.instances;
    let tests = entry.tests;
    // Fresh synthetic IDs start beyond every ordinary range: the
    // entry range plus each bundled module's full local range.
    let ordinary_end = entry_symbol_count
        + bundled
            .iter()
            .map(|imported| imported.symbol_count)
            .sum::<usize>();
    let mut fresh = ordinary_end;
    let mut merged_keys: HashMap<CanonicalType, SymbolId> = entry_enum_keys
        .iter()
        .map(|(symbol, canonical)| (canonical.clone(), *symbol))
        .collect();
    let mut base = entry_symbol_count;
    for mut imported in bundled {
        let offset = base;
        let fallback_span = imported.hir.span;
        let templates: HashMap<CanonicalType, HirEnum> = imported
            .hir
            .enums
            .iter()
            .filter_map(|definition| {
                imported
                    .enum_keys
                    .get(&definition.symbol)
                    .map(|canonical| (canonical.clone(), definition.clone()))
            })
            .collect();
        let synthetic_locals: HashSet<SymbolId> = imported.enum_keys.keys().copied().collect();
        let merge_templates = MergeTemplates {
            enum_keys: &imported.enum_keys,
            templates: &templates,
        };
        let mut local_map: HashMap<SymbolId, SymbolId> = HashMap::new();
        for definition in &imported.hir.enums {
            if let Some(canonical) = imported.enum_keys.get(&definition.symbol) {
                let merged = ensure_merged_enum(
                    canonical,
                    &merge_templates,
                    &mut merged_keys,
                    &mut enums,
                    &mut fresh,
                    fallback_span,
                );
                local_map.insert(definition.symbol, merged);
            }
        }
        // Detach enum definitions so synthetic ones (already seeded
        // or freshly emitted exactly once) are not appended again;
        // source declarations are remapped and appended below.
        let detached_enums = std::mem::take(&mut imported.hir.enums);
        let external_targets = &imported.external_targets;
        let map = |symbol: SymbolId| {
            if let Some(target) = external_targets.get(&symbol) {
                return *target;
            }
            local_map
                .get(&symbol)
                .copied()
                .unwrap_or_else(|| SymbolId::from_index(offset + symbol.index()))
        };
        remap_hir_module(&mut imported.hir, &map);
        imported.bindings.remap(&map);
        bindings.locals.extend(imported.bindings.locals);
        bindings.aggregates.extend(imported.bindings.aggregates);
        bindings.signatures.extend(imported.bindings.signatures);
        bindings.options.extend(imported.bindings.options);
        bindings.collections.extend(imported.bindings.collections);
        let prefix = imported.path.join(".");
        for function in &mut imported.hir.functions {
            function.name = format!("{prefix}.{}", function.name);
        }
        for pending in &mut imported.hir.instances {
            pending.request.name = format!("{prefix}.{}", pending.request.name);
        }
        structs.append(&mut imported.hir.structs);
        functions.append(&mut imported.hir.functions);
        instances.append(&mut imported.hir.instances);
        for mut definition in detached_enums {
            if synthetic_locals.contains(&definition.symbol) {
                continue;
            }
            definition.symbol = map(definition.symbol);
            for variant in &mut definition.variants {
                for field in &mut variant.payload {
                    remap_type(&mut field.ty, &map);
                }
            }
            enums.push(definition);
        }
        // Imported module tests are not part of the entry test run; keep
        // the entry's test list untouched.
        base += imported.symbol_count;
    }
    let merged = HirModule {
        instances,
        imports: entry.imports,
        structs,
        enums,
        functions,
        tests,
        span,
    };
    let identities = MergedIdentities {
        locals: bindings.locals.into_iter().collect(),
        aggregates: yom_mir::AggregateFacts::from_rows(bindings.aggregates),
        signatures: yom_mir::SignatureFacts::from_rows(bindings.signatures),
        enum_keys: merged_keys,
        collections: yom_mir::CollectionFacts::from_pairs(bindings.options, bindings.collections),
    };
    (merged, identities)
}

/// Returns the canonical form of an exporter-local type under that
/// exporter's enum keys, for merge remapping (ADR-020).
fn canonical_of_local_type(
    ty: Type,
    enum_keys: &HashMap<SymbolId, CanonicalType>,
) -> Option<CanonicalType> {
    match ty {
        Type::Primitive(primitive) => Some(CanonicalType::Primitive(primitive)),
        Type::Arguments => Some(CanonicalType::Arguments),
        Type::ProcessOutput => Some(CanonicalType::ProcessOutput),
        Type::Child => Some(CanonicalType::Child),
        Type::JsonValue => Some(CanonicalType::JsonValue),
        Type::Enum(symbol) => enum_keys.get(&symbol).cloned(),
        Type::Array { element, length } => match element {
            ArrayElement::Primitive(primitive) => Some(CanonicalType::Array(
                Box::new(CanonicalType::Primitive(primitive)),
                length,
            )),
            ArrayElement::Struct(_) => None,
        },
        Type::Struct(_) | Type::Error => None,
    }
}

/// Copyability of a canonical payload (ADR-012 rules over canonical
/// kinds): primitives except string/buffer/void, `InputError`, and
/// aggregates composed of Copy parts.
fn canonical_copyable(canonical: &CanonicalType) -> bool {
    match canonical {
        CanonicalType::Primitive(primitive) => !matches!(
            primitive,
            Primitive::String | Primitive::Buffer | Primitive::Void
        ),
        CanonicalType::Nominal(_) | CanonicalType::Os(_) | CanonicalType::JsonError => true,
        CanonicalType::Arguments
        | CanonicalType::Child
        | CanonicalType::ProcessOutput
        | CanonicalType::JsonValue => false,
        CanonicalType::Option(payload) => canonical_copyable(payload),
        CanonicalType::Result(success, error) => {
            (matches!(**success, CanonicalType::Primitive(Primitive::Void))
                || canonical_copyable(success))
                && canonical_copyable(error)
        }
        CanonicalType::Array(element, _) => canonical_copyable(element),
    }
}

/// One exporter's canonical-enum templates for the merge helpers.
struct MergeTemplates<'a> {
    /// Exporter-local symbol -> canonical key.
    enum_keys: &'a HashMap<SymbolId, CanonicalType>,
    /// Canonical key -> first exporter definition carrying it.
    templates: &'a HashMap<CanonicalType, HirEnum>,
}

/// Returns the merged type for a canonical payload/value type,
/// allocating fresh definitions for nested compiler enums as needed.
fn merged_type_for_canonical(
    canonical: &CanonicalType,
    templates: &MergeTemplates<'_>,
    merged_keys: &mut HashMap<CanonicalType, SymbolId>,
    enums: &mut Vec<HirEnum>,
    fresh: &mut usize,
    span: yom_source::SourceSpan,
) -> Type {
    match canonical {
        CanonicalType::Primitive(primitive) => Type::Primitive(*primitive),
        CanonicalType::Arguments => Type::Arguments,
        CanonicalType::ProcessOutput => Type::ProcessOutput,
        CanonicalType::Child => Type::Child,
        CanonicalType::JsonValue => Type::JsonValue,
        CanonicalType::Nominal(_)
        | CanonicalType::Os(_)
        | CanonicalType::JsonError
        | CanonicalType::Option(_)
        | CanonicalType::Result(..) => Type::Enum(ensure_merged_enum(
            canonical,
            templates,
            merged_keys,
            enums,
            fresh,
            span,
        )),
        CanonicalType::Array(element, length) => match &**element {
            CanonicalType::Primitive(primitive) => Type::Array {
                element: ArrayElement::Primitive(*primitive),
                length: *length,
            },
            _ => Type::Error,
        },
    }
}

/// Returns the one merged symbol for a compiler-enum canonical key,
/// emitting its definition exactly once: the seeded entry definition
/// when present, otherwise a fresh ID beyond the ordinary ranges with
/// the first exporter template cloned (payloads remapped), or a
/// definition constructed from the canonical key if no template in
/// this module carries it.
fn ensure_merged_enum(
    canonical: &CanonicalType,
    templates: &MergeTemplates<'_>,
    merged_keys: &mut HashMap<CanonicalType, SymbolId>,
    enums: &mut Vec<HirEnum>,
    fresh: &mut usize,
    span: yom_source::SourceSpan,
) -> SymbolId {
    if let Some(symbol) = merged_keys.get(canonical) {
        return *symbol;
    }
    let symbol = SymbolId::from_index(*fresh);
    *fresh += 1;
    merged_keys.insert(canonical.clone(), symbol);
    let definition = if let Some(template) = templates.templates.get(canonical) {
        let mut definition = template.clone();
        definition.symbol = symbol;
        for variant in &mut definition.variants {
            for field in &mut variant.payload {
                if let Some(payload) = canonical_of_local_type(field.ty, templates.enum_keys) {
                    field.ty = merged_type_for_canonical(
                        &payload,
                        templates,
                        merged_keys,
                        enums,
                        fresh,
                        span,
                    );
                }
            }
        }
        definition
    } else {
        build_canonical_enum(
            canonical,
            symbol,
            templates,
            merged_keys,
            enums,
            fresh,
            span,
        )
    };
    enums.push(definition);
    symbol
}

/// Constructs one compiler-enum definition purely from its canonical
/// key (the fallback when no exporter template carries the key), with
/// ADR-012 slot layout recomputed from the merged payload types.
fn build_canonical_enum(
    canonical: &CanonicalType,
    symbol: SymbolId,
    templates: &MergeTemplates<'_>,
    merged_keys: &mut HashMap<CanonicalType, SymbolId>,
    enums: &mut Vec<HirEnum>,
    fresh: &mut usize,
    span: yom_source::SourceSpan,
) -> HirEnum {
    use yom_hir::{HirEnumField, HirEnumVariant};
    let variants: Vec<(&'static str, u32, Vec<CanonicalType>)> = match canonical {
        CanonicalType::Nominal(kind) => kind
            .variants()
            .iter()
            .enumerate()
            .map(|(tag, name)| (*name, tag as u32, Vec::new()))
            .collect(),
        CanonicalType::Os(kind) => kind
            .variants()
            .iter()
            .enumerate()
            .map(|(tag, name)| {
                let payload = if *kind == yom_types::OsEnum::Termination {
                    vec![CanonicalType::Primitive(Primitive::Int)]
                } else {
                    Vec::new()
                };
                (*name, tag as u32, payload)
            })
            .collect(),
        CanonicalType::Option(payload) => {
            vec![
                ("None", 0, Vec::new()),
                ("Some", 1, vec![(**payload).clone()]),
            ]
        }
        CanonicalType::Result(success, error) => {
            let ok_payload = if matches!(**success, CanonicalType::Primitive(Primitive::Void)) {
                Vec::new()
            } else {
                vec![(**success).clone()]
            };
            vec![("Ok", 0, ok_payload), ("Err", 1, vec![(**error).clone()])]
        }
        _ => Vec::new(),
    };
    let mut payload_types: Vec<Vec<Type>> = Vec::with_capacity(variants.len());
    for (_, _, payloads) in &variants {
        payload_types.push(
            payloads
                .iter()
                .map(|payload| {
                    merged_type_for_canonical(payload, templates, merged_keys, enums, fresh, span)
                })
                .collect(),
        );
    }
    // ADR-012 slot layout: 4-byte tag, aligned payload union.
    let slot = |ty: Type| slot_layout(ty).unwrap_or(HANDLE_LAYOUT);
    let mut max_align = 1usize;
    for variant in &payload_types {
        for field in variant {
            max_align = max_align.max(slot(*field).align);
        }
    }
    let payload_offset = align_up(4, max_align).unwrap_or(4);
    let mut payload_size = 0usize;
    let mut offsets: Vec<Vec<usize>> = Vec::with_capacity(payload_types.len());
    for variant in &payload_types {
        let mut cursor = payload_offset;
        let mut fields = Vec::with_capacity(variant.len());
        for field in variant {
            let layout = slot(*field);
            let aligned = align_up(cursor, layout.align.max(1)).unwrap_or(cursor);
            fields.push(aligned);
            cursor = aligned.saturating_add(layout.size);
        }
        payload_size = payload_size.max(cursor.saturating_sub(payload_offset));
        offsets.push(fields);
    }
    let align = max_align.max(4);
    let size = align_up(payload_offset.saturating_add(payload_size), align)
        .unwrap_or(payload_offset.saturating_add(payload_size));
    let copyable = variants
        .iter()
        .all(|(_, _, payloads)| payloads.iter().all(canonical_copyable));
    let hir_variants = variants
        .iter()
        .zip(payload_types.iter())
        .zip(offsets.iter())
        .map(
            |(((name, discriminant, _), payloads), field_offsets)| HirEnumVariant {
                name: (*name).to_owned(),
                discriminant: *discriminant,
                payload: payloads
                    .iter()
                    .zip(field_offsets.iter())
                    .map(|(ty, offset)| HirEnumField {
                        ty: *ty,
                        offset: *offset,
                        span,
                    })
                    .collect(),
                span,
            },
        )
        .collect();
    HirEnum {
        is_specialization: false,
        symbol,
        name: canonical.display_name(),
        is_pub: false,
        variants: hir_variants,
        copyable,
        payload_offset,
        layout: yom_types::Layout { size, align },
        span,
    }
}

fn remap_template(block: &mut yom_hir::TemplateBlock, map: &dyn Fn(SymbolId) -> SymbolId) {
    use yom_hir::{TemplateStmt, TemplateValue};
    fn remap_value(value: &mut TemplateValue, map: &dyn Fn(SymbolId) -> SymbolId) {
        match value {
            TemplateValue::Fixed(expr) => remap_expr(expr, map),
            TemplateValue::Convert(_, _, ty, operand) => {
                remap_type(ty, map);
                remap_value(operand, map);
            }
            TemplateValue::Struct(_, fields) => {
                for (_, value) in fields {
                    remap_value(value, map);
                }
            }
            TemplateValue::Argument(_, _, payload)
            | TemplateValue::Member(_, _, payload)
            | TemplateValue::Print(_, payload) => remap_value(payload, map),
            TemplateValue::Variant(_, _, args) | TemplateValue::Call(_, args) => {
                for arg in args {
                    remap_value(arg, map);
                }
            }
            TemplateValue::Local(..) | TemplateValue::Parameter(..) => {}
        }
    }
    for (_, stmt) in &mut block.statements {
        match stmt {
            TemplateStmt::Fixed(stmt) => remap_stmt(stmt, map),
            TemplateStmt::While(condition, invariants, body) => {
                remap_value(condition, map);
                for invariant in invariants {
                    remap_expr(&mut invariant.expr, map);
                }
                remap_template(body, map);
            }
            TemplateStmt::For {
                source,
                invariants,
                body,
                ..
            } => {
                match source {
                    yom_hir::TemplateForSource::Range { start, end } => {
                        remap_value(start, map);
                        remap_value(end, map);
                    }
                    yom_hir::TemplateForSource::Value(value) => remap_value(value, map),
                }
                for invariant in invariants {
                    remap_expr(&mut invariant.expr, map);
                }
                remap_template(body, map);
            }
            TemplateStmt::Assign(target, value) => {
                remap_value(target, map);
                remap_value(value, map);
            }
            TemplateStmt::Bind(_, _, _, value)
            | TemplateStmt::Return(value)
            | TemplateStmt::Expr(value)
            | TemplateStmt::Assert(value) => remap_value(value, map),
            TemplateStmt::If(condition, yes, no) => {
                remap_value(condition, map);
                remap_template(yes, map);
                if let Some(no) = no {
                    remap_template(no, map);
                }
            }
            TemplateStmt::Match(scrutinee, arms) => {
                remap_value(scrutinee, map);
                for arm in arms {
                    for binding in &mut arm.bindings {
                        binding.symbol = map(binding.symbol);
                        remap_type(&mut binding.ty, map);
                    }
                    remap_template(&mut arm.body, map);
                }
            }
        }
    }
}

fn remap_contracts(clauses: &mut [yom_hir::HirContractClause], map: &dyn Fn(SymbolId) -> SymbolId) {
    for clause in clauses {
        clause.owner = map(clause.owner);
        // ADR-025: the selector follows the same canonical Result
        // specialization as the return type, including pending instances.
        if let Some(selector) = &mut clause.selector {
            selector.enum_symbol = map(selector.enum_symbol);
        }
        remap_expr(&mut clause.expr, map);
    }
}

fn remap_hir_module(module: &mut HirModule, map: &dyn Fn(SymbolId) -> SymbolId) {
    for pending in &mut module.instances {
        let instance = &mut pending.request;
        remap_template(&mut pending.block, map);
        for (original, fresh, _) in &mut instance.locals {
            *original = map(*original);
            *fresh = map(*fresh);
        }
        if let Some(result) = &mut instance.result_symbol {
            *result = map(*result);
        }
        remap_contracts(&mut pending.contracts, map);
        instance.template = map(instance.template);
        instance.target = map(instance.target);
        for target in instance.targets.values_mut() {
            *target = map(*target);
        }
        for symbol in instance.constructors.values_mut() {
            *symbol = map(*symbol);
        }
        for call in instance.collection_calls.values_mut() {
            remap_type(&mut call.result, map);
            if let Some(symbol) = &mut call.hash_method {
                *symbol = map(*symbol);
            }
            if let Some(symbol) = &mut call.equals_method {
                *symbol = map(*symbol);
            }
        }
        for source in instance.for_sources.values_mut() {
            remap_type(&mut source.item, map);
            if let Some(symbol) = &mut source.next_method {
                *symbol = map(*symbol);
            }
            if let Some(ty) = &mut source.option_type {
                remap_type(ty, map);
            }
        }
        for argument in instance.arguments.iter_mut().chain(&mut instance.layouts) {
            remap_type(argument, map);
        }
        for param in &mut instance.params {
            param.symbol = map(param.symbol);
        }
    }
    for structure in &mut module.structs {
        structure.symbol = map(structure.symbol);
        structure.methods = structure
            .methods
            .iter()
            .map(|symbol| map(*symbol))
            .collect();
        // ADR-021: the resource hook identity relocates with its owner.
        if let Some(hook) = &mut structure.destruction_hook {
            *hook = map(*hook);
        }
        if let Some(collection) = &mut structure.collection {
            for argument in &mut collection.arguments {
                remap_type(argument, map);
            }
        }
        for field in &mut structure.fields {
            remap_type(&mut field.ty, map);
            if let Some(default) = &mut field.default {
                remap_expr(default, map);
            }
        }
        for invariant in &mut structure.invariants {
            if let Some(symbol) = &mut invariant.self_symbol {
                *symbol = map(*symbol);
            }
            remap_expr(&mut invariant.expr, map);
        }
    }
    for enumeration in &mut module.enums {
        enumeration.symbol = map(enumeration.symbol);
        for variant in &mut enumeration.variants {
            for field in &mut variant.payload {
                remap_type(&mut field.ty, map);
            }
        }
    }
    for function in &mut module.functions {
        function.symbol = map(function.symbol);
        if let Some(owner) = &mut function.owner_struct {
            *owner = map(*owner);
        }
        if let Some(owner) = &mut function.destruction_hook_for {
            *owner = map(*owner);
        }
        for param in &mut function.params {
            param.symbol = map(param.symbol);
            remap_type(&mut param.ty, map);
        }
        remap_type(&mut function.return_type, map);
        remap_contracts(&mut function.contracts, map);
        if let Some(symbol) = &mut function.result_symbol {
            *symbol = map(*symbol);
        }
        remap_block(&mut function.body, map);
    }
    for test in &mut module.tests {
        remap_block(&mut test.body, map);
    }
}

fn remap_type(ty: &mut Type, map: &dyn Fn(SymbolId) -> SymbolId) {
    match ty {
        Type::Struct(symbol) | Type::Enum(symbol) => *symbol = map(*symbol),
        Type::Array { element, .. } => {
            if let ArrayElement::Struct(symbol) = element {
                *symbol = map(*symbol);
            }
        }
        Type::Primitive(_)
        | Type::Arguments
        | Type::ProcessOutput
        | Type::Child
        | Type::JsonValue
        | Type::Error => {}
    }
}

fn remap_block(block: &mut HirBlock, map: &dyn Fn(SymbolId) -> SymbolId) {
    for statement in &mut block.statements {
        remap_stmt(statement, map);
    }
}

fn remap_stmt(stmt: &mut HirStmt, map: &dyn Fn(SymbolId) -> SymbolId) {
    match &mut stmt.kind {
        HirStmtKind::Let {
            symbol, ty, value, ..
        } => {
            *symbol = map(*symbol);
            remap_type(ty, map);
            if let Some(value) = value {
                remap_expr(value, map);
            }
        }
        HirStmtKind::Assign {
            target,
            target_ty,
            value,
            ..
        } => {
            remap_lvalue(target, map);
            remap_type(target_ty, map);
            remap_expr(value, map);
        }
        HirStmtKind::Expr(expr) | HirStmtKind::Assert { condition: expr } => {
            remap_expr(expr, map);
        }
        HirStmtKind::Return { value } => {
            if let Some(value) = value {
                remap_expr(value, map);
            }
        }
        HirStmtKind::If {
            condition,
            then_block,
            else_block,
        } => {
            remap_expr(condition, map);
            remap_block(then_block, map);
            if let Some(else_block) = else_block {
                remap_block(else_block, map);
            }
        }
        HirStmtKind::While {
            condition,
            invariants,
            body,
        } => {
            remap_expr(condition, map);
            for invariant in invariants {
                if let Some(symbol) = &mut invariant.self_symbol {
                    *symbol = map(*symbol);
                }
                remap_expr(&mut invariant.expr, map);
            }
            remap_block(body, map);
        }
        HirStmtKind::For {
            symbol,
            binding_type,
            source,
            invariants,
            body,
            ..
        } => {
            *symbol = map(*symbol);
            remap_type(binding_type, map);
            match source {
                yom_hir::HirForSource::Range { ty, start, end } => {
                    remap_type(ty, map);
                    remap_expr(start, map);
                    remap_expr(end, map);
                }
                yom_hir::HirForSource::Array { value, .. }
                | yom_hir::HirForSource::List { value }
                | yom_hir::HirForSource::MapKeys { value }
                | yom_hir::HirForSource::Set { value } => remap_expr(value, map),
                yom_hir::HirForSource::Iterator {
                    item,
                    next_method,
                    option_type,
                    value,
                } => {
                    remap_type(item, map);
                    *next_method = map(*next_method);
                    remap_type(option_type, map);
                    remap_expr(value, map);
                }
            }
            for invariant in invariants {
                if let Some(symbol) = &mut invariant.self_symbol {
                    *symbol = map(*symbol);
                }
                remap_expr(&mut invariant.expr, map);
            }
            remap_block(body, map);
        }
        HirStmtKind::With {
            symbol,
            ty,
            value,
            body,
            ..
        } => {
            // Both the initializer and the suite relocate (P3.12,
            // ADR-023), including the scoped binding symbol and its
            // checked type, exactly like a `let` binding.
            *symbol = map(*symbol);
            remap_type(ty, map);
            remap_expr(value, map);
            remap_block(body, map);
        }
        HirStmtKind::Match { scrutinee, arms } => {
            remap_expr(scrutinee, map);
            for arm in arms {
                arm.enum_symbol = map(arm.enum_symbol);
                for binding in &mut arm.bindings {
                    binding.symbol = map(binding.symbol);
                    remap_type(&mut binding.ty, map);
                }
                remap_block(&mut arm.body, map);
            }
        }
        HirStmtKind::Break | HirStmtKind::Continue => {}
    }
}

fn remap_lvalue(target: &mut HirLValue, map: &dyn Fn(SymbolId) -> SymbolId) {
    match target {
        HirLValue::Local(symbol) => *symbol = map(*symbol),
        HirLValue::Field {
            object,
            struct_symbol,
            ..
        } => {
            remap_expr(object, map);
            *struct_symbol = map(*struct_symbol);
        }
        HirLValue::Index { object, index, .. } => {
            remap_expr(object, map);
            remap_expr(index, map);
        }
    }
}

fn remap_expr(expr: &mut HirExpr, map: &dyn Fn(SymbolId) -> SymbolId) {
    remap_type(&mut expr.ty, map);
    match &mut expr.kind {
        HirExprKind::Literal(_) => {}
        HirExprKind::Local(symbol) | HirExprKind::FunctionRef(symbol) => *symbol = map(*symbol),
        HirExprKind::Unary { operand, .. } => remap_expr(operand, map),
        HirExprKind::Binary { left, right, .. } => {
            remap_expr(left, map);
            remap_expr(right, map);
        }
        HirExprKind::Call { target, args } => {
            match target {
                CallTarget::Function(symbol) => *symbol = map(*symbol),
                CallTarget::Collection { hash, equals, .. } => {
                    if let Some(symbol) = hash {
                        *symbol = map(*symbol);
                    }
                    if let Some(symbol) = equals {
                        *symbol = map(*symbol);
                    }
                }
                _ => {}
            }
            for arg in args {
                remap_expr(arg, map);
            }
        }
        HirExprKind::Member {
            object,
            struct_symbol,
            ..
        } => {
            remap_expr(object, map);
            *struct_symbol = map(*struct_symbol);
        }
        HirExprKind::Index { object, index } => {
            remap_expr(object, map);
            remap_expr(index, map);
        }
        HirExprKind::StructLit {
            struct_symbol,
            fields,
            ..
        } => {
            *struct_symbol = map(*struct_symbol);
            for (_, value) in fields {
                remap_expr(value, map);
            }
        }
        HirExprKind::ArrayLit(elements) => {
            for element in elements {
                remap_expr(element, map);
            }
        }
        HirExprKind::ArrayRepeat { value, .. } => remap_expr(value, map),
        HirExprKind::EnumLit {
            enum_symbol, args, ..
        } => {
            *enum_symbol = map(*enum_symbol);
            for arg in args {
                remap_expr(arg, map);
            }
        }
        HirExprKind::Old(inner) | HirExprKind::MutArg(inner) | HirExprKind::MoveArg(inner) => {
            remap_expr(inner, map);
        }
        HirExprKind::Propagate {
            operand,
            operand_enum,
            return_enum,
            ..
        } => {
            // Both specializations are synthetic enum symbols of the
            // bundled module and shift by the same merge offset as an
            // `EnumLit` symbol (ADR-015/016, P3.10).
            *operand_enum = map(*operand_enum);
            *return_enum = map(*return_enum);
            remap_expr(operand, map);
        }
    }
}

#[cfg(test)]
mod std_math;

#[cfg(test)]
mod tests {
    use super::{
        BUNDLED_MODULES, BundledModuleSource, LoadedModule, catalog_dotted_paths,
        load_bundled_modules, validate_bundled_module,
    };
    use yom_parser::{ParseResult, parse};
    use yom_source::SourceMap;

    fn parse_source(source: &str) -> ParseResult {
        let mut sources = SourceMap::new();
        let id = sources.add_file("test.yom", source);
        let file = sources.file(id).expect("file").clone();
        let lexed = yom_lexer::lex(&file);
        assert!(lexed.diagnostics.is_empty(), "{:?}", lexed.diagnostics);
        let parsed = parse(&lexed.tokens);
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        parsed
    }

    fn bundle(source: &str) -> super::BundledHir {
        bundle_at(source, 0)
    }

    fn bundle_at(source: &str, owner: usize) -> super::BundledHir {
        use yom_types::Type;

        let parsed = parse_source(source);
        let resolved = yom_resolve::resolve_module(&parsed.module);
        assert!(resolved.diagnostics.is_empty());
        let checked = yom_types::check_module(&parsed.module, &resolved.resolution);
        assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
        let info = &checked.info;
        let hir = yom_hir::lower_module(&parsed.module, &resolved.resolution, info).unwrap();
        let enum_keys = info
            .enums()
            .iter()
            .filter_map(|e| Some((e.symbol, info.canonical_type_of(Type::Enum(e.symbol))?)))
            .collect();
        super::BundledHir {
            path: vec!["synthetic".into()],
            hir,
            symbol_count: resolved.resolution.symbols().len() + info.synthetic_symbol_count(),
            enum_keys,
            bindings: super::CollectionBindings::checked(
                info,
                &crate::program::source_origins(&parsed.module, &resolved.resolution, owner),
            ),
            external_targets: Default::default(),
        }
    }

    #[test]
    fn direct_signature_relocates_target_and_nested_results() {
        use yom_mir::{ForeignGrants, verify_module_with_signature_facts};
        use yom_types::Type;

        let entry = bundle("struct Seed:\n    value: int\n");
        let imported = bundle(
            "fn relay(x: Result[int, bool]) -> Result[Result[int, bool], int]:\n    return Result.Ok(x)\n",
        );
        let target = imported.hir.functions[0].symbol;
        let keys = imported.enum_keys.clone();
        assert_eq!(keys.len(), 2);
        let (hir, identities) = super::merge_hir_modules(
            entry.hir,
            entry.symbol_count,
            &Default::default(),
            vec![imported],
            &entry.enum_keys,
            entry.bindings,
        );
        let relocated = hir.functions[0].symbol;
        assert_ne!(relocated, target);
        for (symbol, key) in keys {
            assert_ne!(identities.enum_keys[&key], symbol);
        }
        let mut mir = yom_mir::lower_module(&hir).unwrap();
        let verify = |module: &yom_mir::MirModule| {
            verify_module_with_signature_facts(
                module,
                None,
                &ForeignGrants::default(),
                &identities.collections,
                &identities.aggregates,
                &identities.signatures,
            )
        };
        verify(&mir).unwrap();
        let relay = &mir.functions[0];
        assert_eq!(relay.return_type, Type::Enum(mir.enums[1].symbol));
        assert_eq!(
            relay.locals[relay.params[0].index()].ty,
            Type::Enum(mir.enums[0].symbol)
        );
        mir.functions.clear();
        assert_eq!(
            verify(&mir).unwrap_err(),
            [yom_diagnostics::Diagnostic::error(
                yom_diagnostics::DiagnosticCode::INVALID_MIR,
                format!(
                    "internal compiler error: invalid MIR: function signature mismatch for symbol {relocated}"
                ),
            )]
        );
    }

    #[test]
    fn source_result_relocates_outer_and_nested_bindings() {
        use yom_mir::{ForeignGrants, verify_module_with_aggregate_facts};
        use yom_types::Type;

        let entry = bundle("struct Seed:\n    value: int\n");
        let imported = bundle(
            "fn probe(x: Result[Result[int, bool], Result[bool, int]]) -> int:\n    return 1\n",
        );
        let local = imported.enum_keys.clone();
        assert_eq!(local.len(), 3);
        let (hir, identities) = super::merge_hir_modules(
            entry.hir,
            entry.symbol_count,
            &Default::default(),
            vec![imported],
            &entry.enum_keys,
            entry.bindings,
        );
        for (symbol, key) in local {
            assert_ne!(identities.enum_keys[&key], symbol);
        }
        let mut mir = yom_mir::lower_module(&hir).unwrap();
        let verify = |module: &yom_mir::MirModule| {
            verify_module_with_aggregate_facts(
                module,
                None,
                &ForeignGrants::default(),
                &identities.collections,
                &identities.aggregates,
            )
        };
        verify(&mir).unwrap();
        let [left, right, outer] = mir.enums.as_mut_slice() else {
            panic!("expected two nested results and their outer shell");
        };
        assert_eq!(outer.variants[0].payload[0].ty, Type::Enum(left.symbol));
        assert_eq!(outer.variants[1].payload[0].ty, Type::Enum(right.symbol));
        outer.variants[0].payload[0].ty = Type::Enum(right.symbol);
        assert!(verify(&mir).unwrap_err().iter().any(|error| {
            error.span.is_none() && error.message.contains("aggregate identity mismatch")
        }));
    }

    #[test]
    fn aggregate_identity_import_relocation_and_bundle_conflicts() {
        use super::merge_hir_modules;
        use std::collections::HashMap;
        use yom_mir::{ForeignGrants, verify_module_with_aggregate_facts};
        use yom_resolve::SymbolId;
        use yom_types::{ArrayElement, Type};

        // Synthetic bundled import: force both offset mapping and reuse of
        // an entry canonical enum rather than relying on today's catalog.
        let source = "struct A:
    value: int
struct Holder:
    inner: A
    items: [A; 2]
    maybe: Option[int]
enum Choice:
    Empty
    Item(A, Option[int])
";
        let bundles = [
            None,
            Some(source.to_owned()),
            Some(source.replace("inner", "other")),
        ];
        for extra in bundles {
            let mut entry = bundle_at("struct Seed:\n    value: Option[int]\n", 1);
            let imported = bundle(source);
            let option = entry.bindings.options[0].0;
            let local_option = imported.bindings.options[0].0;
            assert_ne!(local_option, option);
            let offset = entry.symbol_count;
            let relocate = |symbol: SymbolId| {
                if symbol == local_option {
                    option
                } else {
                    SymbolId::from_index(offset + symbol.index())
                }
            };
            let a = relocate(imported.hir.structs[0].symbol);
            let holder = relocate(imported.hir.structs[1].symbol);
            let local_choice = imported.hir.enums.iter().find(|e| e.name == "Choice");
            let choice = relocate(local_choice.unwrap().symbol);
            if let Some(other) = &extra {
                // Simulate an independently checked binding bundle already
                // relocated into the entry namespace, without duplicating HIR.
                let mut bindings = bundle(other).bindings;
                bindings.remap(&relocate);
                entry.bindings.aggregates.extend(bindings.aggregates);
            }
            let (hir, identities) = merge_hir_modules(
                entry.hir,
                offset,
                &HashMap::new(),
                vec![imported],
                &entry.enum_keys,
                entry.bindings,
            );
            let mut mir = yom_mir::lower_module(&hir).unwrap();
            let verify = |module: &yom_mir::MirModule| {
                verify_module_with_aggregate_facts(
                    module,
                    None,
                    &ForeignGrants::default(),
                    &identities.collections,
                    &identities.aggregates,
                )
            };
            if extra.as_deref().is_some_and(|s| s != source) {
                let errors = verify(&mir).unwrap_err();
                assert_eq!(errors.len(), 1);
                assert_eq!(errors[0].message, "conflicting aggregate identity facts");
                continue;
            }
            verify(&mir).unwrap();
            let structure = mir.structs.iter_mut().find(|s| s.symbol == holder).unwrap();
            let fields = &structure.fields;
            assert_eq!(fields[0].ty, Type::Struct(a));
            assert_eq!(
                fields[1].ty,
                Type::Array {
                    element: ArrayElement::Struct(a),
                    length: 2,
                }
            );
            assert_eq!(fields[2].ty, Type::Enum(option));
            structure.name = "Changed".into();
            let enumeration = mir.enums.iter_mut().find(|e| e.symbol == choice).unwrap();
            let payload = &enumeration.variants[1].payload;
            assert_eq!(payload[0].ty, Type::Struct(a));
            assert_eq!(payload[1].ty, Type::Enum(option));
            enumeration.name = "Other".into();
            let errors = verify(&mir).unwrap_err();
            assert_eq!(errors.len(), 2);
            assert!(errors[0].message.contains("`Holder`"));
            assert!(errors[1].message.contains("`Choice`"));
        }
    }

    #[test]
    fn every_bundled_catalog_module_validates() {
        for module in BUNDLED_MODULES {
            let parsed = parse_source(module.source);
            let dotted = module.path.join(".");
            let diagnostics = validate_bundled_module(&dotted, &parsed);
            assert!(diagnostics.is_empty(), "{dotted}: {diagnostics:?}");
        }
    }

    #[test]
    fn bundled_catalog_and_function_visibility() {
        let expected_catalog = "std.math, std.testing, std.string, std.io, std.convert, std.bytes, std.sort, \
             std.collections, std.option, std.result, std.fmt, std.decimal, std.random, \
             std.time, std.path, std.csv, std.json, std.log, std.env, std.fs, std.process";
        assert_eq!(catalog_dotted_paths(BUNDLED_MODULES), expected_catalog);
        let parsed = parse_source(BUNDLED_MODULES[0].source);
        assert!(validate_bundled_module("std.math", &parsed).is_empty());
        let public: Vec<&str> = parsed
            .module
            .functions
            .iter()
            .filter(|function| function.is_pub)
            .map(|function| function.name.name.as_str())
            .collect();
        assert_eq!(&public[..3], ["min", "max", "clamp"]);
        let private: Vec<&str> = parsed
            .module
            .functions
            .iter()
            .filter(|function| !function.is_pub)
            .map(|function| function.name.name.as_str())
            .collect();
        assert_eq!(private, ["less", "floor_half", "divide_mode"]);

        for (module, expected) in [
            (&BUNDLED_MODULES[1], &["assert_eq_int", "assert_ne_int"][..]),
            (
                &BUNDLED_MODULES[2],
                &[
                    "byte_len",
                    "is_empty",
                    "concat",
                    "scalar_len",
                    "slice",
                    "trim",
                    "trim_start",
                    "trim_end",
                    "starts_with",
                    "ends_with",
                    "contains",
                    "find",
                    "count",
                    "replace",
                    "split_at",
                ][..],
            ),
        ] {
            let parsed = parse_source(module.source);
            let path = module.path.join(".");
            assert!(validate_bundled_module(&path, &parsed).is_empty());
            let functions = &parsed.module.functions;
            let names: Vec<_> = functions
                .iter()
                .filter(|f| f.is_pub)
                .map(|f| f.name.name.as_str())
                .collect();
            assert_eq!(names, expected, "{path}");
        }
    }

    #[test]
    fn unsupported_bundled_shapes_are_rejected() {
        let cases = [
            (
                "trait T:\n    fn f(self) -> int\n\nfn f(a: int) -> int:\n    return a\n",
                "only top-level functions",
            ),
            (
                "trait T:\n    fn f(self) -> int\nstruct S:\n    v: int\nimpl T for S:\n    fn f(self) -> int:\n        return self.v\n\nfn f(a: int) -> int:\n    return a\n",
                "only top-level functions",
            ),
            (
                "fn f(a: [int; 2]) -> int:\n    return a[0]\n",
                "only primitive parameter types",
            ),
        ];
        for (source, fragment) in cases {
            let parsed = parse_source(source);
            let diagnostics = validate_bundled_module("std.fake", &parsed);
            assert!(
                diagnostics
                    .iter()
                    .any(|d| d.code.as_str() == "E2024" && d.message.contains(fragment)),
                "{source:?} -> {diagnostics:?}"
            );
        }
    }

    #[test]
    fn loading_deduplicates_and_reports_unknown_paths() {
        let entry = parse_source(
            "import std.math\n\nimport std.math\n\nfn main():\n    print(math.min(1, 2))\n",
        );
        let mut sources = SourceMap::new();
        let loaded =
            load_bundled_modules(&mut sources, &entry, BUNDLED_MODULES).expect("loads once");
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].dotted_path(), "std.math");
        assert_eq!(sources.len(), 1);
        assert_eq!(sources.files()[0].name(), "std/math.yom");

        let entry = parse_source("import std.nope\n\nfn main():\n    print(1)\n");
        let mut sources = SourceMap::new();
        let errors = load_bundled_modules(&mut sources, &entry, BUNDLED_MODULES)
            .expect_err("unknown module");
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].code.as_str(), "E2024");
        assert!(errors[0].message.contains("std.nope"));
        assert!(sources.is_empty(), "nothing is loaded for unknown modules");
    }

    #[test]
    fn f06_catalog_diamond_and_cycle() {
        let mut catalog = [
            BundledModuleSource {
                path: &["std", "a"],
                source: "import std.b\nimport std.c\n",
                ..BUNDLED_MODULES[0]
            },
            BundledModuleSource {
                path: &["std", "b"],
                source: "import std.d\n",
                ..BUNDLED_MODULES[0]
            },
            BundledModuleSource {
                path: &["std", "c"],
                source: "import std.d\n",
                ..BUNDLED_MODULES[0]
            },
            BundledModuleSource {
                path: &["std", "d"],
                source: "test \"local\":\n    assert true\n",
                ..BUNDLED_MODULES[0]
            },
        ];
        let entry = parse_source("import std.a\n");
        let modules = load_bundled_modules(&mut SourceMap::new(), &entry, &catalog).unwrap();
        assert_eq!(
            modules.iter().map(|m| m.dotted_path()).collect::<Vec<_>>(),
            ["std.d", "std.b", "std.c", "std.a"]
        );
        catalog[3].source = "import std.a\n";
        let errors = load_bundled_modules(&mut SourceMap::new(), &entry, &catalog).unwrap_err();
        assert_eq!(errors[0].code.as_str(), "E2024");
        assert_eq!(
            errors[0].message,
            "import cycle detected: std.a -> std.b -> std.d -> std.a"
        );
    }

    #[test]
    fn owner_results_are_non_copy_across_modules() {
        use yom_mir::{ExecutionOutcome, Interpreter};

        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/os_types/app/owners.yom");
        let analysis = crate::pipeline::analyze_path(&path);
        let verified = analysis
            .verified
            .unwrap_or_else(|| panic!("{:?}", analysis.diagnostics));
        for name in [
            "Result[Arguments, EnvError]",
            "Result[ProcessOutput, ProcessError]",
            "Result[Child, ProcessError]",
            "Option[Child]",
        ] {
            let mut matching = verified.module().enums.iter().filter(|e| e.name == name);
            assert!(!matching.next().expect(name).copyable);
            assert!(matching.next().is_none(), "duplicate {name}");
        }
        let result = Interpreter::new().run_main(&verified);
        assert_eq!(result.outcome, ExecutionOutcome::Exited { code: 0 });
        assert_eq!(result.stdout, "invalid arguments\nno output\nno child\n");
    }

    #[test]
    fn os_enums_have_one_identity_across_project_modules() {
        use yom_mir::{ExecutionOutcome, Interpreter};

        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/os_types/app/main.yom");
        let analysis = crate::pipeline::analyze_path(&path);
        let verified = analysis
            .verified
            .unwrap_or_else(|| panic!("{:?}", analysis.diagnostics));
        for name in ["FileError", "EnvError", "ProcessError", "Termination"] {
            let enums = &verified.module().enums;
            assert_eq!(enums.iter().filter(|e| e.name == name).count(), 1, "{name}");
        }
        let result = Interpreter::new().run_main(&verified);
        assert_eq!(result.outcome, ExecutionOutcome::Exited { code: 0 });
        assert_eq!(
            result.stdout,
            "2147483648\n-9\n2147483648\nmissing\nenabled\nlaunch\nsaved\n"
        );
    }

    #[test]
    fn bundled_module_runs_in_the_interpreter_with_unique_identities() {
        use std::collections::HashSet;

        use crate::pipeline::analyze_path;
        use yom_mir::{CallTarget, ExecutionOutcome, InstructionKind, Interpreter};

        let dir =
            std::env::temp_dir().join(format!("yom-driver-modules-interp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir creates");
        let source_path = dir.join("main.yom");
        std::fs::write(
            &source_path,
            "import std.math\n\nfn main():\n    print(math.min(7, 3))\n    print(math.max(-4, -2))\n",
        )
        .expect("source writes");

        let analysis = analyze_path(&source_path);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            analysis.diagnostics.is_empty(),
            "{:?}",
            analysis.diagnostics
        );
        assert_eq!(analysis.sources.len(), 2);
        let verified = analysis.verified.expect("verified MIR");
        let result = Interpreter::new().run_main(&verified);
        assert_eq!(result.stdout, "3\n-2\n");
        assert_eq!(result.outcome, ExecutionOutcome::Exited { code: 0 });

        // Node identity: function symbols and names are unique across
        // the merged module, and spans keep their own file identity.
        let module = verified.module();
        let symbols: HashSet<_> = module
            .functions
            .iter()
            .filter_map(|function| function.symbol)
            .collect();
        assert_eq!(symbols.len(), module.functions.len());
        let names: HashSet<_> = module
            .functions
            .iter()
            .map(|function| function.name.as_str())
            .collect();
        assert_eq!(names.len(), module.functions.len());
        let entry_file = analysis.sources.files()[0].id();
        let bundled_file = analysis.sources.files()[1].id();
        assert_ne!(entry_file, bundled_file);
        let main = module
            .functions
            .iter()
            .find(|function| function.name == "main")
            .expect("main");
        assert_eq!(main.span.file(), entry_file);
        let min = module
            .functions
            .iter()
            .find(|function| function.name == "std.math.min")
            .expect("prefixed bundled min");
        assert_eq!(min.span.file(), bundled_file);
        assert_ne!(min.symbol, main.symbol);
        // The qualified calls in `main` target the bundled symbols
        // directly with exactly the two written arguments.
        let mut direct_calls = 0;
        for block in &main.blocks {
            for instruction in &block.instructions {
                if let InstructionKind::Call { target, args, .. } = &instruction.kind
                    && matches!(target, CallTarget::Function(symbol) if *symbol == min.symbol.unwrap())
                {
                    assert_eq!(args.len(), 2);
                    direct_calls += 1;
                }
            }
        }
        assert_eq!(direct_calls, 1);
    }

    #[test]
    fn bundled_module_combines_with_option_specializations() {
        // P3.08 (ADR-016): entry-module `Option[T]` symbols are interned
        // past the entry resolution table, so merging must offset the
        // bundled module past them rather than colliding. The merged
        // module runs in the interpreter with both shapes agreeing.
        use crate::pipeline::analyze_path;
        use yom_mir::{ExecutionOutcome, Interpreter};

        let dir =
            std::env::temp_dir().join(format!("yom-driver-modules-option-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir creates");
        let source_path = dir.join("main.yom");
        std::fs::write(
            &source_path,
            concat!(
                "import std.math\n\n",
                "fn show(value: Option[int]) -> int:\n",
                "    match value:\n",
                "        case Option.Some(n):\n",
                "            return n\n",
                "        case Option.None:\n",
                "            return 0\n\n",
                "fn main():\n",
                "    let base = live_allocations()\n",
                "    let found = Option.Some(math.min(7, 3))\n",
                "    print(show(found))\n",
                "    print(math.max(2, 9))\n",
                "    print(show(Option.None))\n",
            ),
        )
        .expect("source writes");

        let analysis = analyze_path(&source_path);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            analysis.diagnostics.is_empty(),
            "{:?}",
            analysis.diagnostics
        );
        let verified = analysis.verified.expect("verified MIR");
        // Every merged enum/function symbol is distinct across modules.
        let module = verified.module();
        let mut symbols: Vec<_> = module
            .functions
            .iter()
            .filter_map(|function| function.symbol)
            .collect();
        symbols.extend(module.enums.iter().map(|enumeration| enumeration.symbol));
        let unique: std::collections::HashSet<_> = symbols.iter().copied().collect();
        assert_eq!(unique.len(), symbols.len(), "merged symbols collide");
        let result = Interpreter::new().run_main(&verified);
        assert_eq!(result.stdout, "3\n9\n0\n");
        assert_eq!(result.outcome, ExecutionOutcome::Exited { code: 0 });
    }

    #[test]
    fn bundled_module_combines_with_result_specializations() {
        // P3.09 (ADR-016): entry-module `Result[T, E]` symbols are
        // interned past the entry resolution table exactly like
        // `Option[T]` ones, so merging offsets the bundled module
        // past them rather than colliding. The merged module runs in
        // the interpreter with both shapes agreeing.
        use crate::pipeline::analyze_path;
        use yom_mir::{ExecutionOutcome, Interpreter};

        let dir =
            std::env::temp_dir().join(format!("yom-driver-modules-result-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir creates");
        let source_path = dir.join("main.yom");
        std::fs::write(
            &source_path,
            concat!(
                "import std.math\n\n",
                "fn show(value: Result[int, int]) -> int:\n",
                "    match value:\n",
                "        case Result.Ok(n):\n",
                "            return n\n",
                "        case Result.Err(n):\n",
                "            return -n\n\n",
                "fn exercise():\n",
                "    let found: Result[int, int] = Result.Ok(math.min(7, 3))\n",
                "    print(show(found))\n",
                "    print(math.max(2, 9))\n",
                "    print(show(Result.Err(4)))\n\n",
                "fn main():\n",
                "    let base = live_allocations()\n",
                "    exercise()\n",
                "    print(live_allocations() - base)\n",
            ),
        )
        .expect("source writes");

        let analysis = analyze_path(&source_path);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            analysis.diagnostics.is_empty(),
            "{:?}",
            analysis.diagnostics
        );
        let verified = analysis.verified.expect("verified MIR");
        let module = verified.module();
        let mut symbols: Vec<_> = module
            .functions
            .iter()
            .filter_map(|function| function.symbol)
            .collect();
        symbols.extend(module.enums.iter().map(|enumeration| enumeration.symbol));
        let unique: std::collections::HashSet<_> = symbols.iter().copied().collect();
        assert_eq!(unique.len(), symbols.len(), "merged symbols collide");
        let result = Interpreter::new().run_main(&verified);
        assert_eq!(result.stdout, "3\n9\n-4\n0\n");
        assert_eq!(result.outcome, ExecutionOutcome::Exited { code: 0 });
    }

    #[test]
    fn testing_helpers_run_in_the_interpreter_with_unique_identities() {
        use std::collections::HashSet;

        use crate::pipeline::analyze_path;
        use yom_mir::{ExecutionOutcome, Interpreter, TrapKind};

        let dir =
            std::env::temp_dir().join(format!("yom-driver-testing-interp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir creates");
        let source_path = dir.join("multi.yom");
        std::fs::write(
            &source_path,
            "import std.math\n\nimport std.testing\n\nfn main():\n    \
             testing.assert_eq_int(math.min(3, 4), 3)\n    print(math.max(3, 4))\n\n\
             test \"math and testing compose\":\n    \
             testing.assert_eq_int(math.min(3, 4), 3)\n    \
             testing.assert_ne_int(math.min(3, 4), 4)\n",
        )
        .expect("source writes");
        let analysis = analyze_path(&source_path);
        assert!(
            analysis.diagnostics.is_empty(),
            "{:?}",
            analysis.diagnostics
        );
        assert_eq!(analysis.sources.len(), 3, "entry plus math plus testing");
        assert_eq!(analysis.sources.files()[1].name(), "std/math.yom");
        assert_eq!(analysis.sources.files()[2].name(), "std/testing.yom");
        let math_file = analysis.sources.files()[1].id();
        let testing_file = analysis.sources.files()[2].id();
        assert_ne!(math_file, testing_file);
        let verified = analysis.verified.as_ref().expect("verified MIR");
        let interpreter = Interpreter::new();
        let main = interpreter.run_main(verified);
        assert_eq!(main.stdout, "4\n");
        assert_eq!(main.outcome, ExecutionOutcome::Exited { code: 0 });
        let test = interpreter.run_test(verified, 0);
        assert_eq!(test.outcome, ExecutionOutcome::Exited { code: 0 });

        // Prefixed names and symbols stay unique across both modules.
        let module = verified.module();
        let symbols: HashSet<_> = module
            .functions
            .iter()
            .filter_map(|function| function.symbol)
            .collect();
        assert_eq!(symbols.len(), module.functions.len());
        for expected in [
            "std.math.min",
            "std.testing.assert_eq_int",
            "std.testing.assert_ne_int",
        ] {
            let function = module
                .functions
                .iter()
                .find(|function| function.name == expected)
                .unwrap_or_else(|| panic!("{expected} is bundled"));
            let expected_file = if expected.starts_with("std.math") {
                math_file
            } else {
                testing_file
            };
            assert_eq!(function.span.file(), expected_file, "{expected}");
        }
        // A failing helper traps at the caller's site with the
        // actual/expected detail on stdout (ADR-027, P3.40), not at
        // the bundled `assert` line: the trap span is the qualified
        // call in the entry file.
        let failing_path = dir.join("failing.yom");
        std::fs::write(
            &failing_path,
            "import std.testing\n\ntest \"equal assertion fails\":\n    \
             testing.assert_eq_int(3, 4)\n",
        )
        .expect("failing source writes");
        let analysis = analyze_path(&failing_path);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            analysis.diagnostics.is_empty(),
            "{:?}",
            analysis.diagnostics
        );
        let entry_file = analysis.sources.files()[0].clone();
        let verified = analysis.verified.expect("verified MIR");
        let failed = Interpreter::new().run_test(&verified, 0);
        assert_eq!(
            failed.stdout,
            "testing assertion failed: actual 3, expected 4\n"
        );
        match failed.outcome {
            ExecutionOutcome::Trapped {
                kind: TrapKind::AssertionFailed,
                span: Some(span),
            } => {
                assert_eq!(span.file(), entry_file.id());
                let text = &entry_file.text()[span.start()..span.end()];
                assert_eq!(text, "testing.assert_eq_int(3, 4)");
            }
            other => panic!("expected assertion trap, got {other:?}"),
        }
    }

    #[test]
    fn custom_catalog_loads_in_first_appearance_order() {
        let catalog: &[BundledModuleSource] = &[
            BundledModuleSource {
                path: &["std", "b"],
                display_name: "std/b.yom",
                source: "pub fn fb(a: int) -> int:\n    return a\n",
                trusted_ops: &[],
            },
            BundledModuleSource {
                path: &["std", "a"],
                display_name: "std/a.yom",
                source: "pub fn fa(a: int) -> int:\n    return a\n",
                trusted_ops: &[],
            },
        ];
        let entry = parse_source("import std.a\n\nimport std.b\n\nfn main():\n    print(1)\n");
        let mut sources = SourceMap::new();
        let loaded = load_bundled_modules(&mut sources, &entry, catalog).expect("loads");
        let dotted: Vec<String> = loaded.iter().map(LoadedModule::dotted_path).collect();
        assert_eq!(dotted, ["std.a", "std.b"]);
        assert_ne!(loaded[0].source_id, loaded[1].source_id);
    }

    #[test]
    fn synthetic_non_entry_resource_hook_identity_remaps_on_merge() {
        // ADR-021: a resource owner and its destruction hook keep
        // their mutual identity when a non-entry module's HIR is
        // offset into the merged symbol space. The bundled source
        // catalog itself stays function-only (shape validation above
        // rejects struct/resource declarations); this synthetic HIR
        // exercises the merge remap only.
        use std::collections::HashMap;

        use yom_hir::{
            HirBlock, HirField, HirFunction, HirModule, HirParam, HirStruct, ParamMode,
            ReceiverMode,
        };
        use yom_resolve::SymbolId;
        use yom_source::{SourceId, SourceSpan};
        use yom_types::{Layout, Type};

        use super::{BundledHir, merge_hir_modules};

        fn span() -> SourceSpan {
            SourceSpan::from_bounds(SourceId::from_index(0), 0, 1).expect("span")
        }
        fn sym(index: usize) -> SymbolId {
            SymbolId::from_index(index)
        }

        let entry = HirModule {
            instances: Vec::new(),
            imports: Vec::new(),
            structs: Vec::new(),
            enums: Vec::new(),
            functions: Vec::new(),
            tests: Vec::new(),
            span: span(),
        };
        let imported = HirModule {
            instances: Vec::new(),
            imports: Vec::new(),
            structs: vec![HirStruct {
                is_specialization: false,
                symbol: sym(5),
                name: "Ticket".to_owned(),
                is_pub: false,
                fields: vec![HirField {
                    name: "id".to_owned(),
                    ty: Type::int(),
                    offset: 0,
                    default: None,
                    span: span(),
                }],
                invariants: Vec::new(),
                methods: vec![sym(6)],
                is_resource: true,
                destruction_hook: Some(sym(6)),
                copyable: false,
                layout: Layout { size: 8, align: 8 },
                span: span(),
                collection: None,
            }],
            enums: Vec::new(),
            functions: vec![HirFunction {
                symbol: sym(6),
                name: "Ticket.close".to_owned(),
                is_pub: false,
                receiver: Some(ReceiverMode::Mut),
                owner_struct: Some(sym(5)),
                destruction_hook_for: Some(sym(5)),
                params: vec![HirParam {
                    symbol: sym(7),
                    name: "self".to_owned(),
                    mode: ParamMode::MutReceiver,
                    ty: Type::Struct(sym(5)),
                    span: span(),
                }],
                return_type: Type::void(),
                contracts: Vec::new(),
                result_symbol: None,
                body: HirBlock {
                    statements: Vec::new(),
                    span: span(),
                },
                span: span(),
            }],
            tests: Vec::new(),
            span: span(),
        };
        let (merged, _) = merge_hir_modules(
            entry,
            10,
            &HashMap::new(),
            vec![BundledHir {
                path: vec!["fake".to_owned(), "mod".to_owned()],
                hir: imported,
                symbol_count: 20,
                enum_keys: HashMap::new(),
                bindings: Default::default(),
                external_targets: HashMap::new(),
            }],
            &HashMap::new(),
            Default::default(),
        );

        assert_eq!(merged.structs.len(), 1);
        let structure = &merged.structs[0];
        assert!(structure.is_resource);
        assert_eq!(structure.symbol, sym(15));
        assert_eq!(structure.destruction_hook, Some(sym(16)));
        assert_eq!(structure.methods, vec![sym(16)]);

        assert_eq!(merged.functions.len(), 1);
        let hook = &merged.functions[0];
        assert_eq!(hook.symbol, sym(16));
        assert_eq!(hook.owner_struct, Some(sym(15)));
        assert_eq!(hook.destruction_hook_for, Some(sym(15)));
        assert_eq!(hook.name, "fake.mod.Ticket.close");
        assert_eq!(hook.params[0].symbol, sym(17));
        assert_eq!(hook.params[0].ty, Type::Struct(sym(15)));
    }

    #[test]
    fn synthetic_non_entry_with_block_relocates_on_merge() {
        // ADR-023: a `with` block in a non-entry module keeps its
        // scoped binding identity when the module is offset into
        // the merged symbol space — the binding symbol, its checked
        // type, the initializer (call target and argument) and
        // every suite reference all remap.
        use std::collections::HashMap;

        use yom_hir::{
            CallTarget, HirBlock, HirExpr, HirExprKind, HirFunction, HirModule, HirStmt,
            HirStmtKind,
        };
        use yom_resolve::SymbolId;
        use yom_source::{SourceId, SourceSpan};
        use yom_types::Type;

        use super::{BundledHir, merge_hir_modules};

        fn span() -> SourceSpan {
            SourceSpan::from_bounds(SourceId::from_index(0), 0, 1).expect("span")
        }
        fn sym(index: usize) -> SymbolId {
            SymbolId::from_index(index)
        }
        fn expr(ty: Type, kind: HirExprKind) -> HirExpr {
            HirExpr {
                kind,
                ty,
                span: span(),
            }
        }

        let entry = HirModule {
            instances: Vec::new(),
            imports: Vec::new(),
            structs: Vec::new(),
            enums: Vec::new(),
            functions: Vec::new(),
            tests: Vec::new(),
            span: span(),
        };
        let imported = HirModule {
            instances: Vec::new(),
            imports: Vec::new(),
            structs: Vec::new(),
            enums: Vec::new(),
            functions: vec![HirFunction {
                symbol: sym(6),
                name: "run".to_owned(),
                is_pub: false,
                receiver: None,
                owner_struct: None,
                destruction_hook_for: None,
                params: Vec::new(),
                return_type: Type::void(),
                contracts: Vec::new(),
                result_symbol: None,
                body: HirBlock {
                    statements: vec![HirStmt {
                        kind: HirStmtKind::With {
                            symbol: sym(8),
                            name: "ticket".to_owned(),
                            ty: Type::Struct(sym(5)),
                            value: expr(
                                Type::Struct(sym(5)),
                                HirExprKind::Call {
                                    target: CallTarget::Function(sym(9)),
                                    args: vec![expr(Type::int(), HirExprKind::Local(sym(10)))],
                                },
                            ),
                            body: HirBlock {
                                statements: vec![
                                    HirStmt {
                                        kind: HirStmtKind::Expr(expr(
                                            Type::int(),
                                            HirExprKind::Local(sym(8)),
                                        )),
                                        span: span(),
                                    },
                                    HirStmt {
                                        kind: HirStmtKind::Expr(expr(
                                            Type::Struct(sym(5)),
                                            HirExprKind::Member {
                                                object: Box::new(expr(
                                                    Type::Struct(sym(5)),
                                                    HirExprKind::Local(sym(8)),
                                                )),
                                                field: "id".to_owned(),
                                                struct_symbol: sym(5),
                                                field_index: 0,
                                            },
                                        )),
                                        span: span(),
                                    },
                                ],
                                span: span(),
                            },
                        },
                        span: span(),
                    }],
                    span: span(),
                },
                span: span(),
            }],
            tests: Vec::new(),
            span: span(),
        };
        let (merged, _) = merge_hir_modules(
            entry,
            10,
            &HashMap::new(),
            vec![BundledHir {
                path: vec!["fake".to_owned(), "mod".to_owned()],
                hir: imported,
                symbol_count: 20,
                enum_keys: HashMap::new(),
                bindings: Default::default(),
                external_targets: HashMap::new(),
            }],
            &HashMap::new(),
            Default::default(),
        );

        assert_eq!(merged.functions.len(), 1);
        let function = &merged.functions[0];
        assert_eq!(function.symbol, sym(16));
        let HirStmtKind::With {
            symbol,
            ty,
            value,
            body,
            ..
        } = &function.body.statements[0].kind
        else {
            panic!("expected the merged statement to stay a `with` block");
        };
        assert_eq!(*symbol, sym(18));
        assert_eq!(*ty, Type::Struct(sym(15)));
        assert_eq!(value.ty, Type::Struct(sym(15)));
        let HirExprKind::Call { target, args } = &value.kind else {
            panic!("initializer must stay a call");
        };
        assert_eq!(*target, CallTarget::Function(sym(19)));
        let HirExprKind::Local(argument) = &args[0].kind else {
            panic!("call argument must stay a local");
        };
        assert_eq!(*argument, sym(20));
        let HirStmtKind::Expr(first) = &body.statements[0].kind else {
            panic!("first suite statement must stay an expression");
        };
        assert_eq!(first.kind, HirExprKind::Local(sym(18)));
        let HirStmtKind::Expr(second) = &body.statements[1].kind else {
            panic!("second suite statement must stay an expression");
        };
        let HirExprKind::Member {
            object,
            struct_symbol,
            ..
        } = &second.kind
        else {
            panic!("second suite statement must stay a member access");
        };
        assert_eq!(*struct_symbol, sym(15));
        assert_eq!(object.kind, HirExprKind::Local(sym(18)));
        assert_eq!(object.ty, Type::Struct(sym(15)));
    }

    #[test]
    fn synthetic_non_entry_guarded_clause_relocates_on_merge() {
        // P3.32 (ADR-025): a guarded `ensures` clause in a non-entry
        // module keeps its selector through the HIR merge, and the
        // selector's `Result[T, E]` symbol relocates exactly like the
        // function's return type — structurally by canonical key for
        // the compiler-known specialization, never by the exporter's
        // local symbol number.
        use std::collections::HashMap;

        use yom_hir::{
            ConstValue, ContractKind, HirBlock, HirContractClause, HirContractSelector, HirEnum,
            HirEnumField, HirEnumVariant, HirExpr, HirExprKind, HirFunction, HirModule,
            HirResultTag,
        };
        use yom_resolve::SymbolId;
        use yom_source::{SourceId, SourceSpan};
        use yom_types::{CanonicalType, Layout, Primitive, Type};

        use super::{BundledHir, merge_hir_modules};

        fn span() -> SourceSpan {
            SourceSpan::from_bounds(SourceId::from_index(0), 0, 1).expect("span")
        }
        fn sym(index: usize) -> SymbolId {
            SymbolId::from_index(index)
        }

        let result_symbol = sym(20);
        let entry = HirModule {
            instances: Vec::new(),
            imports: Vec::new(),
            structs: Vec::new(),
            enums: Vec::new(),
            functions: Vec::new(),
            tests: Vec::new(),
            span: span(),
        };
        let mut imported = HirModule {
            instances: Vec::new(),
            imports: Vec::new(),
            structs: Vec::new(),
            enums: vec![HirEnum {
                is_specialization: false,
                symbol: result_symbol,
                name: "Result[int, string]".to_owned(),
                is_pub: false,
                variants: vec![
                    HirEnumVariant {
                        name: "Ok".to_owned(),
                        discriminant: 0,
                        payload: vec![HirEnumField {
                            ty: Type::int(),
                            offset: 8,
                            span: span(),
                        }],
                        span: span(),
                    },
                    HirEnumVariant {
                        name: "Err".to_owned(),
                        discriminant: 1,
                        payload: vec![HirEnumField {
                            ty: Type::Primitive(Primitive::String),
                            offset: 8,
                            span: span(),
                        }],
                        span: span(),
                    },
                ],
                copyable: false,
                payload_offset: 8,
                layout: Layout { size: 16, align: 8 },
                span: span(),
            }],
            functions: vec![HirFunction {
                symbol: sym(6),
                name: "attempt".to_owned(),
                is_pub: true,
                receiver: None,
                owner_struct: None,
                destruction_hook_for: None,
                params: Vec::new(),
                return_type: Type::Enum(result_symbol),
                contracts: vec![HirContractClause {
                    owner: sym(6),
                    ordinal: 0,
                    kind: ContractKind::Ensures,
                    selector: Some(HirContractSelector {
                        tag: HirResultTag::Err,
                        enum_symbol: result_symbol,
                        span: span(),
                    }),
                    expr: HirExpr {
                        kind: HirExprKind::Literal(ConstValue::Bool(true)),
                        ty: Type::bool(),
                        span: span(),
                    },
                    span: span(),
                }],
                result_symbol: None,
                body: HirBlock {
                    statements: Vec::new(),
                    span: span(),
                },
                span: span(),
            }],
            tests: Vec::new(),
            span: span(),
        };
        // Pending specializations must relocate both outcome selectors,
        // preserving their distinct source locations and the unguarded clause.
        let mut contracts = Vec::new();
        for (ordinal, guard) in [
            Some((HirResultTag::Ok, 2, 4)),
            Some((HirResultTag::Err, 6, 9)),
            None,
        ]
        .into_iter()
        .enumerate()
        {
            let mut clause = imported.functions[0].contracts[0].clone();
            clause.owner = sym(8);
            clause.ordinal = ordinal;
            clause.selector = guard.map(|(tag, start, end)| HirContractSelector {
                tag,
                enum_symbol: result_symbol,
                span: SourceSpan::from_bounds(SourceId::from_index(0), start, end).unwrap(),
            });
            contracts.push(clause);
        }
        let mut expected = contracts.clone();
        imported.instances.push(yom_hir::HirInstance {
            request: yom_types::GenericInstance {
                receiver: None,
                template: sym(7),
                target: sym(8),
                name: "forward".to_owned(),
                arguments: vec![Type::int()],
                layouts: vec![Type::Enum(result_symbol)],
                projections: HashMap::new(),
                literals: HashMap::new(),
                params: Vec::new(),
                result: yom_types::GenericSlot::Layout(0),
                result_symbol: None,
                targets: HashMap::new(),
                constructors: HashMap::new(),
                collection_calls: HashMap::new(),
                for_sources: HashMap::new(),
                locals: Vec::new(),
                span: span(),
                call_span: span(),
            },
            contracts,
            block: yom_hir::TemplateBlock {
                span: span(),
                statements: Vec::new(),
            },
        });
        let mut enum_keys = HashMap::new();
        enum_keys.insert(
            result_symbol,
            CanonicalType::Result(
                Box::new(CanonicalType::Primitive(Primitive::Int)),
                Box::new(CanonicalType::Primitive(Primitive::String)),
            ),
        );
        let (merged, _) = merge_hir_modules(
            entry,
            10,
            &HashMap::new(),
            vec![BundledHir {
                path: vec!["fake".to_owned(), "mod".to_owned()],
                hir: imported,
                symbol_count: 20,
                enum_keys,
                bindings: Default::default(),
                external_targets: HashMap::new(),
            }],
            &HashMap::new(),
            Default::default(),
        );

        // The compiler-known enum is allocated fresh past every
        // ordinary range (entry 10 + exporter 20), and both the
        // return type and the selector follow it.
        assert_eq!(merged.enums.len(), 1);
        assert_eq!(merged.enums[0].symbol, sym(30));
        assert_eq!(merged.functions.len(), 1);
        let function = &merged.functions[0];
        assert_eq!(function.symbol, sym(16));
        assert_eq!(function.return_type, Type::Enum(sym(30)));
        let clause = &function.contracts[0];
        assert_eq!(clause.owner, sym(16));
        let selector = clause.selector.expect("guarded clause keeps its selector");
        assert_eq!(selector.tag, HirResultTag::Err);
        assert_eq!(selector.enum_symbol, sym(30));
        assert_eq!(selector.span, span());

        assert_eq!(merged.instances.len(), 1);
        let pending = &merged.instances[0];
        let request = &pending.request;
        assert_eq!(request.template, sym(17));
        assert_eq!(request.target, sym(18));
        assert_eq!(request.resolve(request.result), Some(Type::Enum(sym(30))));
        for clause in &mut expected {
            clause.owner = sym(18);
            if let Some(selector) = &mut clause.selector {
                selector.enum_symbol = sym(30);
            }
        }
        assert_eq!(pending.contracts, expected);
    }

    // F05-03B inherited postcondition provenance: the trait clause in
    // the `arithmetic` project dependency is the defining source for
    // both the direct `Point.area` call and the generic
    // `arithmetic.measure(Point)` route, on both backends.
    const INHERITED_AREA_ARITHMETIC_SOURCE: &str = concat!(
        "pub struct Point:\n",
        "    x: int\n",
        "    y: int\n\n",
        "pub trait Shape:\n",
        "    fn area(self) -> int\n",
        "        ensures result >= 0\n\n",
        "impl Shape for Point:\n",
        "    fn area(self) -> int:\n",
        "        return self.x * self.y\n\n",
        "pub fn measure[T: Shape](item: T) -> int:\n",
        "    return item.area()\n",
    );

    const INHERITED_AREA_ARITHMETIC_MANIFEST: &str = concat!(
        "schema_version = 1\n\n",
        "[package]\n",
        "name = \"arithmetic\"\n",
        "version = \"0.1.0\"\n",
        "entry = \"src/lib.yom\"\n",
    );

    const INHERITED_AREA_APP_MANIFEST: &str = concat!(
        "schema_version = 1\n\n",
        "[package]\n",
        "name = \"app\"\n",
        "version = \"0.1.0\"\n",
        "entry = \"src/main.yom\"\n\n",
        "[dependencies]\n",
        "arithmetic = { path = \"../arithmetic\" }\n",
    );

    static INHERITED_AREA_COUNTER: std::sync::atomic::AtomicU64 =
        std::sync::atomic::AtomicU64::new(0);

    struct InheritedAreaProject {
        root: std::path::PathBuf,
        app_source: std::path::PathBuf,
    }

    impl InheritedAreaProject {
        fn new(label: &str, app_source_text: &str) -> Self {
            use std::sync::atomic::Ordering;

            let counter = INHERITED_AREA_COUNTER.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!(
                "yom-driver-modules-inherited-area-{label}-{}-{counter}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).expect("temp project creates");
            let app_source = root.join("app/src/main.yom");
            let project = Self { root, app_source };
            project.write("arithmetic/yom.toml", INHERITED_AREA_ARITHMETIC_MANIFEST);
            project.write("arithmetic/src/lib.yom", INHERITED_AREA_ARITHMETIC_SOURCE);
            project.write("app/yom.toml", INHERITED_AREA_APP_MANIFEST);
            project.write("app/src/main.yom", app_source_text);
            project
        }

        fn write(&self, relative: &str, text: &str) {
            let path = self.root.join(relative);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("temp project parent creates");
            }
            std::fs::write(&path, text).expect("fixture writes");
        }
    }

    impl Drop for InheritedAreaProject {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn inherited_area_executable_name() -> &'static str {
        if cfg!(windows) {
            "program.exe"
        } else {
            "program"
        }
    }

    fn inherited_area_first_line(bytes: &[u8]) -> String {
        String::from_utf8_lossy(bytes)
            .lines()
            .next()
            .unwrap_or("")
            .to_owned()
    }

    fn assert_inherited_area_case(label: &str, call: &str, y: &str, negative: bool) {
        use std::process::Command;

        use crate::pipeline::{analyze_path, build_file};
        use yom_mir::{ExecutionOutcome, Interpreter, TerminatorKind, TrapKind};

        let app_source_text = format!(
            "import arithmetic\n\nfn main():\n    let p: arithmetic.Point = arithmetic.Point {{ x: 2, y: {y} }}\n    print({call})\n"
        );
        let project = InheritedAreaProject::new(label, &app_source_text);
        let analysis = analyze_path(&project.app_source);
        assert!(
            analysis.diagnostics.is_empty(),
            "{label}: analysis diagnostics: {:?}",
            analysis.diagnostics
        );
        assert!(!analysis.internal, "{label}: analysis internal");
        let verified = analysis.verified.expect("verified MIR");
        let defining_file = analysis
            .sources
            .files()
            .iter()
            .find(|file| file.text() == INHERITED_AREA_ARITHMETIC_SOURCE)
            .expect("defining file in source map");
        let defining_id = defining_file.id();
        assert!(
            defining_file
                .name()
                .replace('\\', "/")
                .ends_with("arithmetic/src/lib.yom"),
            "{label}: defining file {}",
            defining_file.name()
        );
        if negative {
            let mut area_functions = Vec::new();
            let mut function_names = Vec::new();
            for function in &verified.module().functions {
                function_names.push(function.name.as_str());
                if function.diagnostic_name() == "arithmetic.Point.area" {
                    area_functions.push(function);
                }
            }
            assert_eq!(area_functions.len(), 1, "{label}: {function_names:?}");
            let area = area_functions[0];
            let mut trap_blocks = Vec::new();
            for (index, block) in area.blocks.iter().enumerate() {
                let trap_kind = match &block.terminator.kind {
                    TerminatorKind::Trap { kind } => Some(*kind),
                    TerminatorKind::ContractTrap { kind, .. } => Some(*kind),
                    _ => None,
                };
                if trap_kind == Some(TrapKind::PostconditionFailed) {
                    trap_blocks.push(index);
                }
            }
            assert_eq!(trap_blocks.len(), 1, "{label}: one postcondition trap");
            let trap_span = area.blocks[trap_blocks[0]].terminator.span;
            assert_eq!(trap_span.file(), defining_id, "{label}: MIR trap file");
            let trap_file = analysis
                .sources
                .file(trap_span.file())
                .expect("MIR trap file exists");
            let trap_position = trap_file.line_column(trap_span.start());
            assert_eq!(
                (trap_position.line, trap_position.column),
                (7, 9),
                "{label}: MIR trap location"
            );
            assert_eq!(
                &trap_file.text()[trap_span.start()..trap_span.end()],
                "ensures result >= 0",
                "{label}: MIR trap clause"
            );
        }
        let interpreted = Interpreter::new().run_main(&verified);
        if negative {
            assert_eq!(interpreted.stdout, "", "{label}: interpreter stdout");
            match interpreted.outcome {
                ExecutionOutcome::Trapped {
                    kind: TrapKind::PostconditionFailed,
                    span: Some(span),
                } => {
                    assert_eq!(span.file(), defining_id, "{label}: interpreter trap file");
                    let file = analysis
                        .sources
                        .file(span.file())
                        .expect("interpreter trap file exists");
                    let position = file.line_column(span.start());
                    assert_eq!(
                        (position.line, position.column),
                        (7, 9),
                        "{label}: interpreter trap location"
                    );
                    assert_eq!(
                        &file.text()[span.start()..span.end()],
                        "ensures result >= 0",
                        "{label}: interpreter trap clause"
                    );
                }
                other => panic!("{label}: expected postcondition trap, got {other:?}"),
            }
        } else {
            assert_eq!(interpreted.stdout, "6\n", "{label}: interpreter stdout");
            assert_eq!(
                interpreted.outcome,
                ExecutionOutcome::Exited { code: 0 },
                "{label}: interpreter exit"
            );
        }
        let executable = project.root.join(inherited_area_executable_name());
        let built = build_file(&project.app_source, &executable);
        assert!(
            built.diagnostics.is_empty(),
            "{label}: build diagnostics: {:?}",
            built.diagnostics
        );
        assert!(!built.internal, "{label}: build internal");
        assert_eq!(
            built.artifact,
            Some(executable.clone()),
            "{label}: artifact"
        );
        let mut command = Command::new(&executable);
        if negative {
            command.env_remove("YOM_CONTRACT_DETAILS");
        }
        let native = command.output().expect("native executable runs");
        if negative {
            assert!(!native.status.success(), "{label}: native should abort");
            assert!(native.stdout.is_empty(), "{label}: native stdout");
            assert_eq!(
                inherited_area_first_line(&native.stderr),
                concat!(
                    "fatal error: postcondition failed in function `arithmetic.Point.area` ",
                    "at line 7, column 9"
                ),
                "{label}: native fatal line"
            );
        } else {
            assert_eq!(native.status.code(), Some(0), "{label}: native exit");
            assert_eq!(native.stdout, b"6\n".to_vec(), "{label}: native stdout");
            assert!(native.stderr.is_empty(), "{label}: native stderr");
        }
    }

    #[test]
    fn inherited_area_provenance_direct_positive() {
        assert_inherited_area_case("direct-positive", "p.area()", "3", false);
    }

    #[test]
    fn inherited_area_provenance_direct_negative() {
        assert_inherited_area_case("direct-negative", "p.area()", "-3", true);
    }

    #[test]
    fn inherited_area_provenance_generic_positive() {
        assert_inherited_area_case("generic-positive", "arithmetic.measure(p)", "3", false);
    }

    #[test]
    fn inherited_area_provenance_generic_negative() {
        assert_inherited_area_case("generic-negative", "arithmetic.measure(p)", "-3", true);
    }

    // F02-03A 02a: one public `Result[Image, ImageError]` value travels
    // model -> facade -> app with one declaration identity, on both the
    // interpreter and native backends. The printed live-allocation
    // deltas around each `show` call must be zero; the exact physical
    // allocator deltas across `show(true)` are predicted at 4 alloc /
    // 4 free (buffer handle + storage, Image, Result) and asserted in
    // the program itself so the specified stdout stays exact.
    const PUBLIC_NOMINAL_MODEL_SOURCE: &str = concat!(
        "pub struct Image:\n",
        "    width: int\n",
        "    pixels: buffer\n\n",
        "pub enum ImageError:\n",
        "    Invalid\n\n",
        "pub fn load(valid: bool) -> Result[Image, ImageError]:\n",
        "    if valid:\n",
        "        let bytes = buffer_new()\n",
        "        let zero: u8 = 0\n",
        "        let high: u8 = 255\n",
        "        buffer_push(bytes, zero)\n",
        "        buffer_push(bytes, high)\n",
        "        return Result.Ok(Image { width: 2, pixels: bytes })\n",
        "    return Result.Err(ImageError.Invalid)\n",
    );

    const PUBLIC_NOMINAL_FACADE_SOURCE: &str = concat!(
        "import model\n\n",
        "pub fn load(valid: bool) -> Result[model.Image, model.ImageError]:\n",
        "    return model.load(valid)\n",
    );

    fn public_nominal_manifest(name: &str, dependencies: &str) -> String {
        let mut text = format!(
            "schema_version = 1\n\n[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n\
             entry = \"src/lib.yom\"\n"
        );
        if !dependencies.is_empty() {
            text.push_str(&format!("\n[dependencies]\n{dependencies}"));
        }
        text
    }

    static PUBLIC_NOMINAL_COUNTER: std::sync::atomic::AtomicU64 =
        std::sync::atomic::AtomicU64::new(0);

    struct PublicNominalProject {
        root: std::path::PathBuf,
        app_source: std::path::PathBuf,
    }

    impl PublicNominalProject {
        fn new(label: &str, app_source_text: &str) -> Self {
            use std::sync::atomic::Ordering;

            let counter = PUBLIC_NOMINAL_COUNTER.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!(
                "yom-driver-modules-public-nominal-{label}-{}-{counter}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).expect("temp project creates");
            let app_source = root.join("app/src/lib.yom");
            let project = Self { root, app_source };
            project.write("model/yom.toml", &public_nominal_manifest("model", ""));
            project.write("model/src/lib.yom", PUBLIC_NOMINAL_MODEL_SOURCE);
            project.write(
                "facade/yom.toml",
                &public_nominal_manifest("facade", "model = { path = \"../model\" }\n"),
            );
            project.write("facade/src/lib.yom", PUBLIC_NOMINAL_FACADE_SOURCE);
            project.write(
                "app/yom.toml",
                &public_nominal_manifest(
                    "app",
                    "model = { path = \"../model\" }\nfacade = { path = \"../facade\" }\n",
                ),
            );
            project.write("app/src/lib.yom", app_source_text);
            project
        }

        fn write(&self, relative: &str, text: &str) {
            let path = self.root.join(relative);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("temp project parent creates");
            }
            std::fs::write(&path, text).expect("fixture writes");
        }
    }

    impl Drop for PublicNominalProject {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn public_nominal_02a_public_result_identity_both_backends() {
        use std::process::Command;

        use crate::pipeline::{analyze_path, build_file};
        use yom_mir::{ExecutionOutcome, Interpreter};

        let project = PublicNominalProject::new(
            "02a",
            concat!(
                "import model\n",
                "import facade\n\n",
                "fn show(valid: bool):\n",
                "    let base = live_allocations()\n",
                "    let outcome: Result[model.Image, model.ImageError] = facade.load(valid)\n",
                "    match outcome:\n",
                "        case Result.Ok(image):\n",
                "            assert live_allocations() - base == 3\n",
                "            print(image.width)\n",
                "            print(buffer_len(image.pixels))\n",
                "            print(buffer_get(image.pixels, 0))\n",
                "            print(buffer_get(image.pixels, 1))\n",
                "        case Result.Err(error):\n",
                "            match error:\n",
                "                case model.ImageError.Invalid:\n",
                "                    print(-1)\n\n",
                "fn main():\n",
                "    let base_live = live_allocations()\n",
                "    let base_alloc = alloc_count()\n",
                "    let base_free = free_count()\n",
                "    show(true)\n",
                "    assert alloc_count() - base_alloc == 4\n",
                "    assert free_count() - base_free == 4\n",
                "    print(live_allocations() - base_live)\n",
                "    let before_false = live_allocations()\n",
                "    show(false)\n",
                "    print(live_allocations() - before_false)\n",
            ),
        );
        let analysis = analyze_path(&project.app_source);
        assert!(
            analysis.diagnostics.is_empty() && !analysis.internal,
            "02a: {:?}",
            analysis.diagnostics
        );
        assert_eq!(analysis.sources.len(), 3, "app plus facade plus model");
        let verified = analysis.verified.expect("verified MIR");
        let interpreted = Interpreter::new().run_main(&verified);
        assert_eq!(
            interpreted.outcome,
            ExecutionOutcome::Exited { code: 0 },
            "02a: interpreter exit"
        );
        assert_eq!(
            interpreted.stdout, "2\n2\n0\n255\n0\n-1\n0\n",
            "02a: interpreter"
        );
        let executable = project.root.join(inherited_area_executable_name());
        let built = build_file(&project.app_source, &executable);
        assert!(
            built.diagnostics.is_empty() && !built.internal,
            "02a: build {:?}",
            built.diagnostics
        );
        assert_eq!(built.artifact, Some(executable.clone()), "02a: artifact");
        let native = Command::new(&executable)
            .output()
            .expect("02a: native executable runs");
        assert_eq!(native.status.code(), Some(0), "02a: native exit");
        assert_eq!(
            native.stdout,
            b"2\n2\n0\n255\n0\n-1\n0\n".to_vec(),
            "02a: native"
        );
        assert!(native.stderr.is_empty(), "02a: native stderr");
    }

    #[test]
    fn public_nominal_02a_double_match_reuse_is_rejected() {
        use crate::pipeline::{analyze_path, build_file};

        let project = PublicNominalProject::new(
            "02a-negative",
            concat!(
                "import model\n",
                "import facade\n\n",
                "fn show(valid: bool):\n",
                "    let outcome: Result[model.Image, model.ImageError] = facade.load(valid)\n",
                "    match outcome:\n",
                "        case Result.Ok(image):\n",
                "            print(image.width)\n",
                "        case Result.Err(error):\n",
                "            match error:\n",
                "                case model.ImageError.Invalid:\n",
                "                    print(-1)\n",
                "    match outcome:\n",
                "        case Result.Ok(image):\n",
                "            print(image.width)\n",
                "        case Result.Err(error):\n",
                "            match error:\n",
                "                case model.ImageError.Invalid:\n",
                "                    print(-1)\n\n",
                "fn main():\n",
                "    show(true)\n",
            ),
        );
        let analysis = analyze_path(&project.app_source);
        assert!(
            !analysis.internal,
            "02a negative: {:?}",
            analysis.diagnostics
        );
        assert!(analysis.verified.is_none(), "02a negative: no verified MIR");
        assert!(
            analysis
                .diagnostics
                .iter()
                .any(|d| d.code.as_str() == "E2001"),
            "02a negative: {:?}",
            analysis.diagnostics
        );
        let executable = project.root.join(inherited_area_executable_name());
        let built = build_file(&project.app_source, &executable);
        assert!(!built.internal, "02a negative: build internal");
        assert_eq!(built.artifact, None, "02a negative: no artifact");
        assert!(!executable.exists(), "02a negative: no executable file");
        assert!(
            built.diagnostics.iter().any(|d| d.code.as_str() == "E2001"),
            "02a negative: build {:?}",
            built.diagnostics
        );
    }
}

#[cfg(test)]
mod std_string;

#[cfg(test)]
mod interactive;

#[cfg(test)]
mod option_result;

#[cfg(test)]
mod env_catalog;

#[cfg(test)]
mod binary;
