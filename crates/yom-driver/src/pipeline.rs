//! Compilation pipeline orchestration for the driver.

mod native;

use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsString;
use std::fs;
use std::path::{Component, Path, PathBuf};

use yom_codegen::EntryPoint;
use yom_diagnostics::{Diagnostic, DiagnosticCode, Severity};
use yom_lexer::lex;
use yom_mir::{VerifiedMir, lower_module_with_bindings as lower_mir};
use yom_ownership::{validate_module as validate_ownership, validate_result_handling};
use yom_parser::{ParseResult, parse};
use yom_resolve::{
    ImportedModule, ModuleExport, ModuleExportKind, Resolution, SymbolId, TrustedPrivateOp,
    resolve_catalog_module, resolve_module, resolve_module_with_imports,
};
use yom_source::{SourceId, SourceMap, SourceSpan};
use yom_types::{
    CanonicalType, ExternalFunctionInfo, FunctionInfo, Primitive, Type, TypeInfo, check_module,
    check_module_with_external_canonical,
};

/// Result of checking a source file through the frontend and MIR verifier.
#[derive(Clone, Debug)]
pub struct CheckOutcome {
    /// Diagnostics in stage/source order.
    pub diagnostics: Vec<Diagnostic>,
    /// Source map used to render spans.
    pub sources: SourceMap,
    /// Whether an internal compiler error (`E9xxx`) occurred.
    pub internal: bool,
}

/// Returns whether any diagnostic has error severity.
///
/// Warnings (for example `W2001`, P3.25) never fail a stage on their
/// own: compilation continues, artifacts are produced, and the
/// warnings travel with the outcome alongside any real errors.
fn has_error_diagnostics(diagnostics: &[Diagnostic]) -> bool {
    diagnostics
        .iter()
        .any(|diagnostic| diagnostic.severity == Severity::Error)
}

impl CheckOutcome {
    /// Returns whether any error-severity diagnostic was reported.
    pub fn has_errors(&self) -> bool {
        has_error_diagnostics(&self.diagnostics)
    }
}

/// Result of building a native executable.
#[derive(Clone, Debug)]
pub struct BuildOutcome {
    /// Diagnostics in stage/source order.
    pub diagnostics: Vec<Diagnostic>,
    /// Source map used to render spans.
    pub sources: SourceMap,
    /// Whether an internal compiler/tool error (`E9xxx`) occurred.
    pub internal: bool,
    /// The executable path when compilation and linking succeeded.
    pub artifact: Option<std::path::PathBuf>,
}

impl BuildOutcome {
    /// Returns whether any error-severity diagnostic was reported.
    pub fn has_errors(&self) -> bool {
        has_error_diagnostics(&self.diagnostics)
    }
}

/// Result of running the built-in test runner.
#[derive(Clone, Debug)]
pub struct TestRunOutcome {
    /// Diagnostics from compilation or test orchestration.
    pub diagnostics: Vec<Diagnostic>,
    /// Source map used to render diagnostics.
    pub sources: SourceMap,
    /// Whether an internal compiler/tool error occurred.
    pub internal: bool,
    /// Test results when compilation succeeded.
    pub report: Option<TestReport>,
}

impl TestRunOutcome {
    /// Returns whether any error-severity diagnostic was reported.
    pub fn has_errors(&self) -> bool {
        has_error_diagnostics(&self.diagnostics)
    }
}

/// Result of one isolated test subprocess.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TestCaseResult {
    /// The test name from the source declaration.
    pub name: String,
    /// The test's source-order index.
    pub index: usize,
    /// Whether the test subprocess exited successfully (code 0).
    pub passed: bool,
    /// Failure summary (runtime trap line or exit status) when failed.
    pub message: Option<String>,
}

/// Deterministic test report in source order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TestReport {
    /// Executed tests in source order.
    pub tests: Vec<TestCaseResult>,
    /// Number of passed tests.
    pub passed: usize,
    /// Number of failed tests.
    pub failed: usize,
}

impl TestReport {
    /// Returns whether all executed tests passed.
    pub fn all_passed(&self) -> bool {
        self.failed == 0
    }
}

pub(crate) struct Analysis {
    pub(crate) sources: SourceMap,
    pub(crate) verified: Option<VerifiedMir>,
    pub(crate) diagnostics: Vec<Diagnostic>,
    pub(crate) internal: bool,
    /// Every real input file read for this analysis: source files and
    /// discovered project manifests. Builds refuse to overwrite any of them.
    pub(crate) protected_paths: Vec<PathBuf>,
    /// Validated native-package linker inputs (ADR-034): empty on
    /// every failure path; collected from validated native modules
    /// on success so build/test link the exact verified bytes.
    pub(crate) native_inputs: Vec<crate::native::NativeLinkInput>,
}

pub(crate) fn analyze_path(path: &Path) -> Analysis {
    let mut sources = SourceMap::new();
    match sources.load_file(path) {
        Ok(id) => analyze_loaded_with_path(sources, id, Some(path)),
        Err(error) => Analysis {
            sources,
            verified: None,
            protected_paths: Vec::new(),
            native_inputs: Vec::new(),
            diagnostics: vec![Diagnostic::from_source_error(&error)],
            internal: false,
        },
    }
}

#[cfg(test)]
#[path = "../tests/fixtures/os_env/cases.rs"]
mod argument_inputs;

#[cfg(test)]
mod modern_examples;
#[cfg(test)]
mod os_host;
#[cfg(test)]
mod os_json;
#[cfg(test)]
mod os_process;

#[cfg(test)]
#[test]
fn argument_interpreter_preserves_native_units_and_canonical_types() {
    use yom_mir::{ExecutionOutcome, Interpreter};

    let run = |file: &str, args: &[std::ffi::OsString], expected: &str| {
        let analysis = analyze_path(&argument_inputs::fixture(file));
        let verified = analysis
            .verified
            .unwrap_or_else(|| panic!("{file}: {:?}", analysis.diagnostics));
        for name in ["EnvError", "Option[string]", "Result[Arguments, EnvError]"] {
            let enums = &verified.module().enums;
            assert_eq!(enums.iter().filter(|e| e.name == name).count(), 1, "{name}");
        }
        let result = Interpreter::new().run_main_with_arguments(&verified, args);
        assert_eq!(
            result.outcome,
            ExecutionOutcome::Exited { code: 0 },
            "{file}"
        );
        assert_eq!(result.stdout, expected, "{file}: {args:?}");
        if args.is_empty() {
            let default = Interpreter::new().run_main(&verified);
            assert_eq!(default.outcome, result.outcome);
            assert_eq!(default.stdout, expected);
        }
    };
    argument_inputs::cases(run);
    run(
        "invalid.yom",
        &["a\0b".into()],
        "InvalidText\nInvalidText\n",
    );
}

/// Analyzes an already-loaded source file through the full pipeline.
///
/// The editor (`crate::editor`) reuses this entry point on an
/// in-memory buffer so query diagnostics are exactly the compiler's,
/// with no file access and no execution.
pub(crate) fn analyze_loaded(sources: SourceMap, id: SourceId) -> Analysis {
    analyze_loaded_with_path(sources, id, None)
}

struct PreparedModule {
    loaded: crate::modules::LoadedModule,
    body: PreparedBody,
}

/// Preparation state of one loaded module (ADR-034): source modules
/// carry their resolution and checked type info, while native
/// modules have neither (no fake `Resolution`/`TypeInfo`).
#[allow(clippy::large_enum_variant)]
enum PreparedBody {
    /// Ordinary Yom source module.
    Source {
        resolution: Resolution,
        info: yom_types::TypeInfo,
        enum_keys: HashMap<SymbolId, CanonicalType>,
    },
    /// Validated native package: export metadata only.
    Native(crate::native::NativePackage),
}

impl PreparedModule {
    /// Returns the resolution of a source module, or `None` for a
    /// native module.
    fn resolution(&self) -> Option<&Resolution> {
        match &self.body {
            PreparedBody::Source { resolution, .. } => Some(resolution),
            PreparedBody::Native(_) => None,
        }
    }

    /// Returns the checked type info of a source module, or `None`
    /// for a native module.
    fn info(&self) -> Option<&yom_types::TypeInfo> {
        match &self.body {
            PreparedBody::Source { info, .. } => Some(info),
            PreparedBody::Native(_) => None,
        }
    }

    /// Returns the checked type info of a source module, or an
    /// internal diagnostic naming the module (source-only callers).
    fn source_info(&self) -> Result<&yom_types::TypeInfo, Box<Diagnostic>> {
        self.info().ok_or_else(|| {
            Box::new(internal_diagnostic(format!(
                "native module `{}` has no type info",
                self.loaded.dotted_path()
            )))
        })
    }
}

/// One captured module handed to resilient editor query
/// preparation. Inputs arrive dependency-first with the queried
/// entry last; spans in `parsed` already carry `source_id`.
pub(crate) struct QueryModuleInput {
    pub source_id: SourceId,
    pub identity: crate::modules::ModuleIdentity,
    pub path: Vec<String>,
    pub bundled: bool,
    pub trusted_ops: &'static [TrustedPrivateOp],
    pub canonical_path: Option<PathBuf>,
    pub text: String,
    pub parsed: ParseResult,
}

/// File-local scopes and public exports survive incomplete source graphs.
pub(crate) struct QueryModule {
    pub source_id: SourceId,
    pub path: Vec<String>,
    pub canonical_path: Option<PathBuf>,
    pub text: String,
    pub parsed: ParseResult,
    pub resolution: Resolution,
    pub exports: Vec<ModuleExport>,
}

/// Preserve per-file scopes and external placeholders for resilient navigation.
/// Types come only from the actual compiler check, never a second local checker.
pub(crate) fn prepare_query_modules(inputs: Vec<QueryModuleInput>) -> Vec<QueryModule> {
    let mut prepared: Vec<PreparedModule> = Vec::with_capacity(inputs.len());
    let mut outputs: Vec<QueryModule> = Vec::with_capacity(inputs.len());
    for input in inputs {
        let QueryModuleInput {
            source_id,
            identity,
            path,
            bundled,
            trusted_ops,
            canonical_path,
            text,
            parsed,
        } = input;
        let bindings = import_bindings(&parsed, &prepared);
        let resolved = if bundled {
            resolve_catalog_module(&parsed.module, &bindings, trusted_ops)
        } else if parsed.module.imports.is_empty() {
            resolve_module(&parsed.module)
        } else {
            resolve_module_with_imports(&parsed.module, &bindings)
        };
        let loaded = crate::modules::LoadedModule {
            path: path.clone(),
            identity: identity.clone(),
            body: crate::modules::LoadedBody::Source(ParseResult {
                module: parsed.module.clone(),
                diagnostics: parsed.diagnostics.clone(),
            }),
            source_id,
            trusted_ops,
            bundled,
        };
        let module = PreparedModule {
            loaded,
            body: PreparedBody::Source {
                resolution: resolved.resolution.clone(),
                info: TypeInfo::default(),
                enum_keys: HashMap::new(),
            },
        };
        outputs.push(QueryModule {
            source_id,
            path,
            canonical_path,
            text,
            parsed,
            resolution: resolved.resolution,
            exports: public_exports(&module),
        });
        prepared.push(module);
    }
    outputs
}

/// Root capabilities in the validated catalog, never in calls found in MIR.
/// Use the same global offsets as external calls and the merged graph's
/// enum identities. Missing metadata fails closed through ordinary verification.
fn host_grants(
    prepared: &[PreparedModule],
    bases: &HashMap<crate::modules::ModuleIdentity, usize>,
    enums: HashMap<CanonicalType, SymbolId>,
) -> Option<yom_mir::EnvGrants> {
    use crate::modules::ModuleIdentity;
    use yom_types::EnvOp;

    fn collect_enums(canonical: &CanonicalType, into: &mut HashSet<CanonicalType>) {
        match canonical {
            CanonicalType::Nominal(_)
            | CanonicalType::Os(_)
            | CanonicalType::JsonError
            | CanonicalType::Option(_)
            | CanonicalType::Result(_, _) => {
                if !into.insert(canonical.clone()) {
                    return;
                }
                match canonical {
                    CanonicalType::Option(inner) => collect_enums(inner, into),
                    CanonicalType::Result(ok, error) => {
                        collect_enums(ok, into);
                        collect_enums(error, into);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    let mut wrappers = HashMap::new();
    let mut required = HashSet::new();
    for (name, operations) in [
        ("std:std.env", EnvOp::ENV.as_slice()),
        ("std:std.fs", EnvOp::FS.as_slice()),
        ("std:std.bytes", EnvOp::BYTES.as_slice()),
        ("std:std.json", EnvOp::JSON.as_slice()),
        ("std:std.process", EnvOp::PROCESS.as_slice()),
    ] {
        let identity = ModuleIdentity::Bundled(name.into());
        let Some(module) = prepared.iter().find(|m| m.loaded.identity == identity) else {
            continue;
        };
        let base = *bases.get(&identity)?;
        let PreparedBody::Source { resolution, .. } = &module.body else {
            return None;
        };
        let source = &module.loaded.parsed()?.module;
        for &op in operations {
            if !module.loaded.trusted_ops.contains(&op.trusted()) {
                return None;
            }
            let wrapper = source
                .functions
                .iter()
                .find(|f| f.name.name == op.name() && f.is_pub != EnvOp::BYTES.contains(&op))?;
            let local = resolution.symbol_at(wrapper.name.span)?;
            wrappers.insert(SymbolId::from_index(base + local.index()), op);
            let signature = op.signature(
                module
                    .loaded
                    .parsed()
                    .expect("env wrapper module is a source module")
                    .module
                    .span,
            );
            for canonical in signature
                .params
                .iter()
                .chain(std::iter::once(&signature.return_type))
            {
                collect_enums(canonical, &mut required);
            }
        }
    }
    let enums = enums
        .into_iter()
        .filter(|(canonical, _)| required.contains(canonical))
        .collect();
    (!wrappers.is_empty()).then_some(yom_mir::EnvGrants { wrappers, enums })
}

fn public_exports(prepared: &PreparedModule) -> Vec<ModuleExport> {
    match &prepared.body {
        // Validated native exports: descriptor-local indices stay
        // unoffset (never merged bases) and spans are the descriptor
        // virtual symbol spans.
        PreparedBody::Native(package) => native::exports(package),
        PreparedBody::Source { resolution, .. } => {
            let module = &prepared
                .loaded
                .parsed()
                .expect("source module body carries its parse result")
                .module;
            // Preserve all four Alpha kinds through this module's own
            // checked resolution, in functions/structs/enums/traits order.
            let mut exports = Vec::new();
            let mut collect = |name: &str, span: SourceSpan, kind: ModuleExportKind| {
                if let Some(symbol) = resolution.symbol_at(span) {
                    exports.push(ModuleExport {
                        name: name.to_owned(),
                        symbol,
                        span,
                        kind,
                    });
                }
            };
            for function in module.functions.iter().filter(|item| item.is_pub) {
                collect(
                    &function.name.name,
                    function.name.span,
                    ModuleExportKind::Function,
                );
            }
            for structure in module.structs.iter().filter(|item| item.is_pub) {
                collect(
                    &structure.name.name,
                    structure.name.span,
                    ModuleExportKind::Struct,
                );
            }
            for enumeration in module.enums.iter().filter(|item| item.is_pub) {
                collect(
                    &enumeration.name.name,
                    enumeration.name.span,
                    ModuleExportKind::Enum,
                );
            }
            for declaration in module.traits.iter().filter(|item| item.is_pub) {
                collect(
                    &declaration.name.name,
                    declaration.name.span,
                    ModuleExportKind::Trait,
                );
            }
            if prepared.loaded.bundled
                && prepared.loaded.identity
                    == crate::modules::ModuleIdentity::Bundled("std:std.convert".into())
            {
                use yom_types::IntegerConversion;
                for (index, (dest, mode)) in IntegerConversion::families().enumerate() {
                    exports.push(ModuleExport {
                        name: IntegerConversion::member(dest, mode),
                        symbol: SymbolId::from_index(index),
                        span: module.span,
                        kind: ModuleExportKind::IntegerConversion {
                            family: index as u8,
                        },
                    });
                }
            }
            exports
        }
    }
}

fn import_bindings(parsed: &ParseResult, prepared: &[PreparedModule]) -> Vec<ImportedModule> {
    parsed
        .module
        .imports
        .iter()
        .filter_map(|import| {
            let path: Vec<String> = import.path.iter().map(|part| part.name.clone()).collect();
            prepared
                .iter()
                .find(|module| module.loaded.path == path)
                .map(|module| ImportedModule {
                    path,
                    exports: public_exports(module),
                })
        })
        .collect()
}

fn build_external_signatures(
    resolution: &Resolution,
    prepared: &[PreparedModule],
) -> Result<HashMap<SymbolId, ExternalFunctionInfo>, Box<Diagnostic>> {
    let mut external_signatures: HashMap<SymbolId, ExternalFunctionInfo> = HashMap::new();
    for external in resolution.external_functions() {
        let Some(module) = prepared
            .iter()
            .find(|module| module.loaded.path == external.module_path)
        else {
            return Err(Box::new(internal_diagnostic(format!(
                "placeholder for `{}` names an unloaded module",
                external.name
            ))));
        };
        if let PreparedBody::Native(package) = &module.body {
            // ADR-036: native exports use the validated profile
            // signature directly, never the restricted source
            // canonicalization below.
            let Some(export) = package
                .exports
                .iter()
                .enumerate()
                .find(|(index, _)| *index == external.export_symbol.index())
            else {
                return Err(Box::new(internal_diagnostic(format!(
                    "native export `{}` of `{}` has no validated export",
                    external.name,
                    module.loaded.dotted_path()
                ))));
            };
            if package.declarations.is_some() {
                // Bound directly to G1 declaration symbols by native::check.
                continue;
            }
            let params = export.1.signature.params();
            external_signatures.insert(
                external.symbol,
                ExternalFunctionInfo {
                    params: params
                        .iter()
                        .copied()
                        .map(CanonicalType::Primitive)
                        .collect(),
                    param_modes: vec![yom_hir::ParamMode::Read; params.len()],
                    param_names: (0..params.len())
                        .map(|i| {
                            if i == 0 {
                                "input".to_owned()
                            } else {
                                format!("input{}", i + 1)
                            }
                        })
                        .collect(),
                    return_type: CanonicalType::Result(
                        Box::new(CanonicalType::Primitive(export.1.signature.result())),
                        Box::new(CanonicalType::Primitive(Primitive::Int)),
                    ),
                    span: export.1.symbol_span,
                },
            );
            continue;
        }
        let Some(info) = module
            .info()
            .and_then(|info| info.function_info(external.export_symbol))
        else {
            return Err(Box::new(internal_diagnostic(format!(
                "exported function `{}` of `{}` has no checked signature",
                external.name,
                module.loaded.dotted_path()
            ))));
        };
        let export_span = module
            .resolution()
            .and_then(|resolution| resolution.symbols().get(external.export_symbol))
            .and_then(|symbol| symbol.span)
            .ok_or_else(|| Box::new(internal_diagnostic("source export has no defining span")))?;
        let canonical = canonical_external_signature(info, module.source_info()?, export_span)
            .ok_or_else(|| export_error(&module.loaded, &external.name, export_span))?;
        external_signatures.insert(external.symbol, canonical);
    }
    Ok(external_signatures)
}

fn export_error(
    loaded: &crate::modules::LoadedModule,
    name: &str,
    span: SourceSpan,
) -> Box<Diagnostic> {
    let path = loaded.dotted_path();
    if loaded.bundled {
        return Box::new(internal_diagnostic(format!(
            "exported function `{name}` of `{path}` has an unsupported signature shape"
        )));
    }
    Box::new(
        Diagnostic::error(
            DiagnosticCode::UNKNOWN_MODULE,
            format!(
                "exported function `{name}` of `{path}` has a type that cannot cross a module boundary"
            ),
        )
        .with_span(span),
    )
}

/// Check unused exports too. Index by definition span, but visit declarations
/// in source order so the first error is independent of import use and hashing.
fn validate_source_exports(
    loaded: &crate::modules::LoadedModule,
    resolution: &Resolution,
    info: &TypeInfo,
) -> Result<(), Box<Diagnostic>> {
    let parsed = loaded.parsed().expect("checked source dependency");
    let signatures: HashMap<_, _> = info
        .function_signatures()
        .iter()
        .filter_map(|(id, signature)| Some((resolution.symbols().get(*id)?.span?, signature)))
        .collect();
    for function in parsed.module.functions.iter().filter(|f| f.is_pub) {
        let span = function.name.span;
        let Some(signature) = signatures.get(&span) else {
            return Err(Box::new(internal_diagnostic(format!(
                "exported function `{}` of `{}` has no checked signature",
                function.name.name,
                loaded.dotted_path()
            ))));
        };
        if canonical_external_signature(signature, info, span).is_none() {
            return Err(export_error(loaded, &function.name.name, span));
        }
    }
    Ok(())
}

fn module_base(
    prepared: &[PreparedModule],
    bases: &HashMap<crate::modules::ModuleIdentity, usize>,
    module_path: &[String],
) -> Option<usize> {
    prepared
        .iter()
        .find(|module| module.loaded.path.as_slice() == module_path)
        .and_then(|module| bases.get(&module.loaded.identity).copied())
}

/// Builds the `lower_module_with_foreign` map for one source
/// module's resolution: each external placeholder that names a
/// native export maps to its checked operation identity
/// (ADR-034). Placeholders for ordinary source exports are absent.
fn foreign_targets_for(
    resolution: &Resolution,
    prepared: &[PreparedModule],
) -> HashMap<SymbolId, yom_hir::OperationId> {
    let mut targets = HashMap::new();
    for external in resolution.external_functions() {
        let Some(module) = prepared
            .iter()
            .find(|module| module.loaded.path == external.module_path)
        else {
            continue;
        };
        let PreparedBody::Native(package) = &module.body else {
            continue;
        };
        if let Some(export) = package
            .exports
            .iter()
            .enumerate()
            .find(|(index, _)| *index == external.export_symbol.index())
        {
            targets.insert(external.symbol, export.1.operation);
        }
    }
    targets
}

/// Whether `module_path` names a prepared native module (ADR-034).
fn is_native_module(prepared: &[PreparedModule], module_path: &[String]) -> bool {
    prepared.iter().any(|module| {
        module.loaded.path == module_path && matches!(module.body, PreparedBody::Native(_))
    })
}

fn materialize_enums(prepared: &[PreparedModule]) -> Vec<(CanonicalType, SourceSpan)> {
    let mut materialize = Vec::new();
    for module in prepared {
        let PreparedBody::Source {
            info, enum_keys, ..
        } = &module.body
        else {
            continue;
        };
        let fallback_span = module
            .loaded
            .parsed()
            .expect("source module body carries its parse result")
            .module
            .span;
        for (symbol, canonical) in enum_keys.iter() {
            let span = info
                .enum_by_symbol(*symbol)
                .and_then(|info| info.variants.first())
                .map(|variant| variant.span)
                .unwrap_or(fallback_span);
            materialize.push((canonical.clone(), span));
        }
    }
    materialize
}

/// The borrowed verification inputs shared by both graph
/// routes: prepared modules and their merged bases, the
/// relocated checker identities, and the length-observation
/// obligations bound from trusted HIR (ADR-045).
struct VerificationFacts<'a> {
    prepared: &'a [PreparedModule],
    bases: &'a HashMap<crate::modules::ModuleIdentity, usize>,
    identities: crate::modules::MergedIdentities,
    observations: &'a yom_mir::ObservationFacts,
    frames: Vec<native::Binding>,
}

/// Shared final verification tail for both graph routes (separate
/// and merged): one typed-grant verification path preserving host
/// (env) grants, deriving foreign grants exclusively from validated
/// native exports, and exposing each native link input only on
/// success. Every failure returns no verified module and empty
/// native inputs.
fn finish_verified_analysis(
    sources: SourceMap,
    protected_paths: Vec<PathBuf>,
    warnings: Vec<Diagnostic>,
    facts: VerificationFacts<'_>,
    mir: &yom_mir::MirModule,
) -> Analysis {
    let VerificationFacts {
        prepared,
        bases,
        identities,
        observations,
        frames,
    } = facts;
    let merged_keys = identities.enum_keys;
    // Bind each validated native export signature to its trusted
    // merged-graph `Result[success, int]` symbol before `host_grants`
    // consumes `merged_keys`. The symbol comes only from that exact
    // canonical key in the merged graph — never from the MIR, a
    // provider name, or a hardcoded success list. A missing key
    // leaves the success primitive unbound and verification then
    // rejects the call's destination; unused exports are not
    // required to be materialized.
    let mut result_symbols: HashMap<Primitive, SymbolId> = HashMap::new();
    for module in prepared {
        let PreparedBody::Native(package) = &module.body else {
            continue;
        };
        for export in &package.exports {
            if export.signature.detail_capacity().is_some() {
                continue;
            }
            let key = CanonicalType::Result(
                Box::new(CanonicalType::Primitive(export.signature.result())),
                Box::new(CanonicalType::Primitive(Primitive::Int)),
            );
            if let Some(symbol) = merged_keys.get(&key) {
                result_symbols.insert(export.signature.result(), *symbol);
            }
        }
    }
    let env_grants = host_grants(prepared, bases, merged_keys);
    let foreign_grants = native::grants(prepared, &frames).with_result_symbols(result_symbols);
    match yom_mir::verify_module_with_observation_facts(
        mir,
        env_grants.as_ref(),
        &foreign_grants,
        &identities.collections,
        &identities.aggregates,
        &identities.signatures,
        observations,
    ) {
        Ok(verified) => Analysis {
            sources,
            verified: Some(verified),
            protected_paths,
            native_inputs: prepared
                .iter()
                .filter_map(|module| match &module.body {
                    PreparedBody::Native(package) => {
                        Some(crate::native::native_link_input(package))
                    }
                    PreparedBody::Source { .. } => None,
                })
                .collect(),
            diagnostics: warnings,
            internal: false,
        },
        Err(diagnostics) => {
            let mut all = warnings;
            all.extend(diagnostics);
            Analysis {
                sources,
                verified: None,
                protected_paths,
                native_inputs: Vec::new(),
                diagnostics: all,
                internal: true,
            }
        }
    }
}

fn analyze_loaded_with_path(
    mut sources: SourceMap,
    id: SourceId,
    entry_path: Option<&Path>,
) -> Analysis {
    let protected_paths: Vec<PathBuf> = entry_path.map(Path::to_path_buf).into_iter().collect();
    let Some(file) = sources.file(id) else {
        return Analysis {
            sources,
            verified: None,
            protected_paths: protected_paths.clone(),
            native_inputs: Vec::new(),
            diagnostics: vec![internal_diagnostic(
                "source map lost the freshly loaded file",
            )],
            internal: true,
        };
    };

    let lexed = lex(file);
    if lexed.has_errors() {
        return Analysis {
            sources,
            verified: None,
            protected_paths: protected_paths.clone(),
            native_inputs: Vec::new(),
            diagnostics: lexed.diagnostics,
            internal: false,
        };
    }
    let parsed = parse(&lexed.tokens);
    if parsed.has_errors() {
        return Analysis {
            sources,
            verified: None,
            protected_paths: protected_paths.clone(),
            native_inputs: Vec::new(),
            diagnostics: parsed.diagnostics,
            internal: false,
        };
    }
    // Bundled and project-local imports (ADR-010, ADR-015): each module
    // gets its own source-map entry and namespace. The loader returns
    // dependencies before their importers, so every external signature is
    // checked before an importer needs it. Unknown paths fail with `E2024`
    // and no current-directory fallback.
    let loaded_project =
        match crate::modules::load_project_modules(&mut sources, &parsed, entry_path) {
            Ok(loaded) => loaded,
            Err(diagnostics) => {
                return Analysis {
                    sources,
                    verified: None,
                    protected_paths: protected_paths.clone(),
                    native_inputs: Vec::new(),
                    diagnostics,
                    internal: false,
                };
            }
        };
    let modules = loaded_project.modules;
    analyze_graph(sources, &parsed, modules, loaded_project.protected_paths)
}

/// Analyzes one already-loaded module graph: the entry module plus
/// its dependency-first loaded modules in one populated source map.
///
/// This is the shared graph pipeline behind both disk compilation
/// (`analyze_loaded_with_path`, which loads from disk first) and the
/// trusted editor graph (`crate::modules::load_trusted_graph`,
/// which captures effective texts first and never resolves paths
/// again). Dependencies are prepared before their importers, once
/// per graph, and every diagnostic keeps its own label's source
/// identity.
fn type_expr_mentions_collection(ty: &yom_parser::yom_ast::TypeExpr) -> bool {
    if ty.qualifier.is_none() && yom_types::CollectionKind::from_name(&ty.name.name).is_some() {
        return true;
    }
    if let Some(array) = &ty.array
        && type_expr_mentions_collection(&array.element)
    {
        return true;
    }
    ty.type_args
        .as_deref()
        .is_some_and(|args| args.iter().any(type_expr_mentions_collection))
}

fn needs_projection(module: &crate::modules::LoadedModule) -> bool {
    module.parsed().is_some_and(|parsed| {
        module_declares_user_items(&parsed.module)
            || (module.bundled
                && (!parsed.module.imports.is_empty() || !parsed.module.tests.is_empty()))
    })
}

fn module_declares_user_items(module: &yom_parser::yom_ast::Module) -> bool {
    !module.structs.is_empty()
        || !module.enums.is_empty()
        || !module.traits.is_empty()
        || !module.impls.is_empty()
        || module
            .functions
            .iter()
            .any(|function| !function.type_params.is_empty())
        || module.functions.iter().any(|function| {
            function.is_pub
                && (function
                    .params
                    .iter()
                    .any(|param| type_expr_mentions_collection(&param.ty))
                    || function
                        .return_type
                        .as_ref()
                        .is_some_and(type_expr_mentions_collection))
        })
}

pub(crate) fn analyze_graph(
    sources: SourceMap,
    parsed: &ParseResult,
    modules: Vec<crate::modules::LoadedModule>,
    protected_paths: Vec<PathBuf>,
) -> Analysis {
    analyze_graph_for_query(sources, parsed, modules, protected_paths, None)
}

/// Entry symbols occupy the first range in either route. Keep the full
/// resolution for checked targets outside that range, not for lexical scope.
pub(crate) fn analyze_graph_for_query(
    sources: SourceMap,
    parsed: &ParseResult,
    modules: Vec<crate::modules::LoadedModule>,
    protected_paths: Vec<PathBuf>,
    query: Option<&mut Option<(Resolution, TypeInfo)>>,
) -> Analysis {
    // A source library importing a nominal native module must be checked
    // with its defining declarations, just like a source nominal library.
    let forwards_native = modules.iter().any(|m| {
        matches!(&m.body,
        crate::modules::LoadedBody::Native(p) if p.declarations.is_some())
    }) && modules.iter().any(|m| !m.bundled && m.parsed().is_some());
    if forwards_native || modules.iter().any(needs_projection) {
        return analyze_merged_project_graph(sources, parsed, modules, protected_paths, query);
    }
    // Warning-severity diagnostics from an earlier stage (currently
    // the resolver's `W2001` shadow warnings) must not stop the
    // pipeline, must not suppress a later stage's real errors, and
    // must reach the final outcome even on success. Carry them
    // alongside every subsequent stage's diagnostics.
    let mut warnings: Vec<Diagnostic> = Vec::new();
    let mut prepared: Vec<PreparedModule> = Vec::with_capacity(modules.len());
    for loaded in modules {
        if let crate::modules::LoadedBody::Native(package) = &loaded.body {
            // ADR-034: native modules skip resolve/typecheck entirely;
            // their exports are served directly by `public_exports`
            // and `build_external_signatures`, and they contribute
            // zero merge symbols below.
            let package = package.clone();
            prepared.push(PreparedModule {
                body: PreparedBody::Native(package),
                loaded,
            });
            continue;
        }
        let loaded_parsed = loaded
            .parsed()
            .expect("source module body carries its parse result");
        let bindings = import_bindings(loaded_parsed, &prepared);
        // Trusted private operations bind only under the catalog
        // capability carried by this loaded module (ADR-020).
        let resolved = if loaded.bundled {
            resolve_catalog_module(&loaded_parsed.module, &bindings, loaded.trusted_ops)
        } else if loaded_parsed.module.imports.is_empty() {
            resolve_module(&loaded_parsed.module)
        } else {
            resolve_module_with_imports(&loaded_parsed.module, &bindings)
        };
        if resolved.has_errors() {
            let mut diagnostics = warnings;
            diagnostics.extend(resolved.diagnostics);
            return Analysis {
                sources,
                verified: None,
                protected_paths: protected_paths.clone(),
                native_inputs: Vec::new(),
                diagnostics,
                internal: false,
            };
        }
        warnings.extend(resolved.diagnostics);
        let external_signatures = match build_external_signatures(&resolved.resolution, &prepared) {
            Ok(signatures) => signatures,
            Err(diagnostic) => {
                let internal = diagnostic.code.is_internal();
                let mut diagnostics = warnings;
                diagnostics.push(*diagnostic);
                return Analysis {
                    sources,
                    verified: None,
                    protected_paths: protected_paths.clone(),
                    native_inputs: Vec::new(),
                    diagnostics,
                    internal,
                };
            }
        };
        let materialize = materialize_enums(&prepared);
        let checked = if external_signatures.is_empty() && materialize.is_empty() {
            check_module(&loaded_parsed.module, &resolved.resolution)
        } else {
            check_module_with_external_canonical(
                &loaded_parsed.module,
                &resolved.resolution,
                &external_signatures,
                &materialize,
            )
        };
        if checked.has_errors() {
            let mut diagnostics = warnings;
            diagnostics.extend(checked.diagnostics);
            return Analysis {
                sources,
                verified: None,
                protected_paths: protected_paths.clone(),
                native_inputs: Vec::new(),
                diagnostics,
                internal: false,
            };
        }
        warnings.extend(checked.diagnostics);
        if let Err(error) = validate_source_exports(&loaded, &resolved.resolution, &checked.info) {
            let internal = error.code.is_internal();
            warnings.push(*error);
            return Analysis {
                sources,
                verified: None,
                protected_paths,
                native_inputs: Vec::new(),
                diagnostics: warnings,
                internal,
            };
        }
        let enum_keys = canonical_enum_keys(&checked.info);
        prepared.push(PreparedModule {
            loaded,
            body: PreparedBody::Source {
                resolution: resolved.resolution,
                info: checked.info,
                enum_keys,
            },
        });
    }

    // Every imported declaration span must carry that module's own
    // source identity: separate files are never concatenated or mixed.
    // Native modules have no Yom declarations to check (ADR-034).
    for prepared in &prepared {
        if matches!(prepared.body, PreparedBody::Native(_)) {
            continue;
        }
        let parsed_module = prepared
            .loaded
            .parsed()
            .expect("source module body carries its parse result");
        let identity_ok = parsed_module
            .module
            .functions
            .iter()
            .all(|function| function.name.span.file() == prepared.loaded.source_id)
            && parsed_module.module.span.file() == prepared.loaded.source_id;
        if !identity_ok {
            let mut diagnostics = warnings;
            diagnostics.push(internal_diagnostic(format!(
                "imported module `{}` lost its source identity",
                prepared.loaded.dotted_path()
            )));
            return Analysis {
                sources,
                verified: None,
                protected_paths: protected_paths.clone(),
                native_inputs: Vec::new(),
                diagnostics,
                internal: true,
            };
        }
    }

    // Public exports of each imported module, by exporter-local symbol.
    let bindings = import_bindings(parsed, &prepared);

    let mut resolved = resolve_module_with_imports(&parsed.module, &bindings);
    if resolved.has_errors() {
        let mut diagnostics = warnings;
        diagnostics.extend(resolved.diagnostics);
        return Analysis {
            sources,
            verified: None,
            protected_paths: protected_paths.clone(),
            native_inputs: Vec::new(),
            diagnostics,
            internal: false,
        };
    }
    warnings.extend(resolved.diagnostics);

    let mut inputs = vec![crate::program::ProjectInput {
        path: Vec::new(),
        owner: None,
        module: &parsed.module,
        resolution: &resolved.resolution,
    }];
    inputs.extend(prepared.iter().filter_map(native::declarations));
    // Reserve entry and native owner slots without retaining a borrow of
    // the entry's original resolution after projection.
    let bundled_owner_base = inputs.len();
    let projection = (bundled_owner_base > 1).then(|| crate::program::merge_project(&inputs));
    let entry = if let Some(project) = &projection {
        if !project.diagnostics.is_empty() {
            return Analysis {
                sources,
                verified: None,
                protected_paths,
                native_inputs: Vec::new(),
                diagnostics: project.diagnostics.clone(),
                internal: false,
            };
        }
        resolved.resolution = project.resolution.clone();
        &project.module
    } else {
        &parsed.module
    };
    // Bind every external-function placeholder created for a qualified
    // use to the exporter's checked signature (for type checking) and,
    // after the entry module is checked, to its merged global symbol
    // (for HIR/MIR). Offsets follow the same order
    // `merge_hir_modules` applies: entry table first, then each imported
    // table in dependency-first load order. Interned `Option[T]`/`Result[T, E]`
    // specializations (ADR-016) allocate synthetic symbols past each
    // module's resolution table, so each module's merged range is its
    // resolution size plus its synthetic count; otherwise an
    // entry-module specialization symbol could collide with the
    // first imported module's symbols.
    let entry_symbol_count = resolved.resolution.symbols().len();
    // Materialize every compiler-known enum of every loaded module in the
    // entry checker (ADR-020), so included bodies of even an unused import
    // have merge targets and share the entry's `InputError`/`Result`
    // specializations.
    let materialize = materialize_enums(&prepared);
    let external_signatures = match build_external_signatures(&resolved.resolution, &prepared) {
        Ok(signatures) => signatures,
        Err(diagnostic) => {
            let internal = diagnostic.code.is_internal();
            let mut diagnostics = warnings;
            diagnostics.push(*diagnostic);
            return Analysis {
                sources,
                verified: None,
                protected_paths: protected_paths.clone(),
                native_inputs: Vec::new(),
                diagnostics,
                internal,
            };
        }
    };

    let checked = native::check(
        entry,
        &resolved.resolution,
        &prepared,
        &external_signatures,
        &materialize,
    );
    if let Some(query) = query {
        *query = Some((resolved.resolution.clone(), checked.info.clone()));
    }
    if checked.has_errors() {
        let mut diagnostics = warnings;
        diagnostics.extend(checked.diagnostics);
        return Analysis {
            sources,
            verified: None,
            protected_paths: protected_paths.clone(),
            native_inputs: Vec::new(),
            diagnostics,
            internal: false,
        };
    }
    warnings.extend(checked.diagnostics);
    // Merged-global targets for qualified calls, now that the entry
    // module's synthetic `Option[T]`/`Result[T, E]` symbols are known
    // (see above).
    let entry_total = entry_symbol_count + checked.info.synthetic_symbol_count();
    let mut bases: HashMap<crate::modules::ModuleIdentity, usize> = HashMap::new();
    let mut next_base = entry_total;
    for prepared in &prepared {
        // Native modules contribute zero merge symbols (ADR-034):
        // they still occupy the identity map slot at the current
        // base so placeholder lookups stay total, but advance by 0.
        let count = match &prepared.body {
            PreparedBody::Source {
                resolution, info, ..
            } => resolution.symbols().len() + info.synthetic_symbol_count(),
            PreparedBody::Native(_) => 0,
        };
        bases.insert(prepared.loaded.identity.clone(), next_base);
        next_base += count;
    }
    let mut external_targets: HashMap<SymbolId, SymbolId> = HashMap::new();
    for external in resolved.resolution.external_functions() {
        // ADR-034: native placeholders have no imported HIR function
        // to remap; they lower to Foreign via `foreign_targets`.
        if is_native_module(&prepared, &external.module_path) {
            continue;
        }
        let base = module_base(&prepared, &bases, &external.module_path)
            .expect("checked external module has a merged base");
        external_targets.insert(
            external.symbol,
            SymbolId::from_index(base + external.export_symbol.index()),
        );
    }
    let entry_foreign_targets = foreign_targets_for(&resolved.resolution, &prepared);
    let hir = match yom_hir::lower_module_with_foreign(
        entry,
        &resolved.resolution,
        &checked.info,
        &entry_foreign_targets,
    ) {
        Ok(hir) => hir,
        Err(error) => {
            let mut diagnostics = warnings;
            diagnostics.push(*error);
            return Analysis {
                sources,
                verified: None,
                protected_paths: protected_paths.clone(),
                native_inputs: Vec::new(),
                diagnostics,
                internal: true,
            };
        }
    };
    let mut bundled_hirs = Vec::with_capacity(prepared.len());
    for prepared_module in &prepared {
        let PreparedBody::Source {
            resolution,
            info,
            enum_keys,
        } = &prepared_module.body
        else {
            // ADR-034: native modules contribute no BundledHir entry.
            continue;
        };
        let mut module_external_targets: HashMap<SymbolId, SymbolId> = HashMap::new();
        for external in resolution.external_functions() {
            if is_native_module(&prepared, &external.module_path) {
                continue;
            }
            let base = module_base(&prepared, &bases, &external.module_path)
                .expect("checked external module has a merged base");
            module_external_targets.insert(
                external.symbol,
                SymbolId::from_index(base + external.export_symbol.index()),
            );
        }
        let module_foreign_targets = foreign_targets_for(resolution, &prepared);
        let parsed_module = prepared_module
            .loaded
            .parsed()
            .expect("source module body carries its parse result");
        match yom_hir::lower_module_with_foreign(
            &parsed_module.module,
            resolution,
            info,
            &module_foreign_targets,
        ) {
            Ok(hir) => bundled_hirs.push(crate::modules::BundledHir {
                path: prepared_module.loaded.path.clone(),
                hir,
                symbol_count: resolution.symbols().len() + info.synthetic_symbol_count(),
                enum_keys: enum_keys.clone(),
                bindings: crate::modules::CollectionBindings::checked(
                    info,
                    &crate::program::source_origins(
                        &parsed_module.module,
                        resolution,
                        bundled_owner_base + bundled_hirs.len(),
                    ),
                ),
                external_targets: module_external_targets,
            }),
            Err(error) => {
                let mut diagnostics = warnings;
                diagnostics.push(*error);
                return Analysis {
                    sources,
                    verified: None,
                    protected_paths: protected_paths.clone(),
                    native_inputs: Vec::new(),
                    diagnostics,
                    internal: true,
                };
            }
        }
    }
    let entry_enum_keys = canonical_enum_keys(&checked.info);
    let origins = projection
        .as_ref()
        .map(|p| p.origins.clone())
        .unwrap_or_else(|| crate::program::source_origins(entry, &resolved.resolution, 0));
    let (mut merged_hir, mut identities) = crate::modules::merge_hir_modules(
        hir,
        entry_total,
        &external_targets,
        bundled_hirs,
        &entry_enum_keys,
        crate::modules::CollectionBindings::checked(&checked.info, &origins),
    );
    if let Err(error) = yom_hir::monomorphize(&mut merged_hir) {
        let internal = error.code == DiagnosticCode::INTERNAL_ERROR;
        let mut diagnostics = warnings;
        diagnostics.push(*error);
        return Analysis {
            sources,
            verified: None,
            protected_paths: protected_paths.clone(),
            native_inputs: Vec::new(),
            diagnostics,
            internal,
        };
    }
    // ADR-045: bind length-observation capture/guard obligations
    // from the trusted monomorphized HIR before MIR lowering, so
    // verification checks them independently of candidate MIR.
    let observations = yom_mir::ObservationFacts::from_hir_module(&merged_hir);
    let frames = native::frames(&prepared, &resolved.resolution, &checked.info);
    identities
        .signatures
        .bind_operations(native::grants(&prepared, &frames));
    let mir = match lower_mir(&merged_hir, &identities.locals, &mut identities.signatures) {
        Ok(mir) => mir,
        Err(error) => {
            let mut diagnostics = warnings;
            diagnostics.push(*error);
            return Analysis {
                sources,
                verified: None,
                protected_paths: protected_paths.clone(),
                native_inputs: Vec::new(),
                diagnostics,
                internal: true,
            };
        }
    };
    let ownership_diagnostics = validate_ownership(&mir);
    if !ownership_diagnostics.is_empty() {
        let mut diagnostics = warnings;
        diagnostics.extend(ownership_diagnostics);
        return Analysis {
            sources,
            verified: None,
            protected_paths: protected_paths.clone(),
            native_inputs: Vec::new(),
            diagnostics,
            internal: false,
        };
    }
    // Mandatory Result handling (P3.30, ADR-019): a separate
    // `yom-ownership` analysis on the merged MIR, after ordinary
    // ownership succeeds and before verification. Every ordinary
    // driver path (`check`/`build`/`run`/`test`) shares this
    // pipeline, so none of them can bypass it; failures produce no
    // artifact. Earlier-stage warnings ride along and never mask
    // these errors.
    let result_diagnostics = validate_result_handling(&mir);
    if !result_diagnostics.is_empty() {
        let mut diagnostics = warnings;
        diagnostics.extend(result_diagnostics);
        return Analysis {
            sources,
            verified: None,
            protected_paths: protected_paths.clone(),
            native_inputs: Vec::new(),
            diagnostics,
            internal: false,
        };
    }
    finish_verified_analysis(
        sources,
        protected_paths,
        warnings,
        VerificationFacts {
            prepared: &prepared,
            bases: &bases,
            identities,
            observations: &observations,
            frames,
        },
        &mir,
    )
}

/// Checks a project graph containing user types or traits as one merged
/// program. Bundled modules remain separately checked and merged afterward.
fn analyze_merged_project_graph(
    sources: SourceMap,
    entry_parsed: &ParseResult,
    modules: Vec<crate::modules::LoadedModule>,
    protected_paths: Vec<PathBuf>,
    query: Option<&mut Option<(Resolution, TypeInfo)>>,
) -> Analysis {
    let mut warnings: Vec<Diagnostic> = Vec::new();
    let mut prepared: Vec<PreparedModule> = Vec::with_capacity(modules.len());
    for loaded in modules {
        if let crate::modules::LoadedBody::Native(package) = &loaded.body {
            // Native-first (ADR-034): skip resolve/typecheck entirely;
            // never fabricate a parse result, resolution or type info.
            // Validated exports are served by `public_exports`,
            // `build_external_signatures` and `foreign_targets_for`,
            // and the module reserves no merged base below.
            let package = package.clone();
            prepared.push(PreparedModule {
                body: PreparedBody::Native(package),
                loaded,
            });
            continue;
        }
        let loaded_parsed = loaded
            .parsed()
            .expect("source module body carries its parse result");
        let bindings = import_bindings(loaded_parsed, &prepared);
        let resolved = if loaded.bundled {
            resolve_catalog_module(&loaded_parsed.module, &bindings, loaded.trusted_ops)
        } else if loaded_parsed.module.imports.is_empty() {
            resolve_module(&loaded_parsed.module)
        } else {
            resolve_module_with_imports(&loaded_parsed.module, &bindings)
        };
        if resolved.has_errors() {
            let mut diagnostics = warnings;
            diagnostics.extend(resolved.diagnostics);
            return Analysis {
                sources,
                verified: None,
                protected_paths: protected_paths.clone(),
                native_inputs: Vec::new(),
                diagnostics,
                internal: false,
            };
        }
        warnings.extend(resolved.diagnostics);
        if loaded.bundled && !needs_projection(&loaded) {
            // Validation-only external signatures (the result is
            // discarded), then a plain check of the bundled source.
            if let Err(diagnostic) = build_external_signatures(&resolved.resolution, &prepared) {
                let internal = diagnostic.code.is_internal();
                let mut diagnostics = warnings;
                diagnostics.push(*diagnostic);
                return Analysis {
                    sources,
                    verified: None,
                    protected_paths: protected_paths.clone(),
                    native_inputs: Vec::new(),
                    diagnostics,
                    internal,
                };
            }
            let checked = check_module(&loaded_parsed.module, &resolved.resolution);
            if checked.has_errors() {
                let mut diagnostics = warnings;
                diagnostics.extend(checked.diagnostics);
                return Analysis {
                    sources,
                    verified: None,
                    protected_paths: protected_paths.clone(),
                    native_inputs: Vec::new(),
                    diagnostics,
                    internal: false,
                };
            }
            warnings.extend(checked.diagnostics);
            let exports = validate_source_exports(&loaded, &resolved.resolution, &checked.info);
            if let Err(error) = exports {
                warnings.push(*error);
                return Analysis {
                    sources,
                    verified: None,
                    protected_paths,
                    native_inputs: Vec::new(),
                    diagnostics: warnings,
                    internal: true,
                };
            }
            let enum_keys = canonical_enum_keys(&checked.info);
            prepared.push(PreparedModule {
                loaded,
                body: PreparedBody::Source {
                    resolution: resolved.resolution,
                    info: checked.info,
                    enum_keys,
                },
            });
        } else {
            // Project source checking is deferred to the whole-program
            // `merge_project` below; no separate checked info exists yet.
            prepared.push(PreparedModule {
                loaded,
                body: PreparedBody::Source {
                    resolution: resolved.resolution,
                    info: yom_types::TypeInfo::default(),
                    enum_keys: HashMap::new(),
                },
            });
        }
    }

    let entry_bindings = import_bindings(entry_parsed, &prepared);
    let entry_resolved = if entry_parsed.module.imports.is_empty() {
        resolve_module(&entry_parsed.module)
    } else {
        resolve_module_with_imports(&entry_parsed.module, &entry_bindings)
    };
    if entry_resolved.has_errors() {
        let mut diagnostics = warnings;
        diagnostics.extend(entry_resolved.diagnostics);
        return Analysis {
            sources,
            verified: None,
            protected_paths: protected_paths.clone(),
            native_inputs: Vec::new(),
            diagnostics,
            internal: false,
        };
    }
    warnings.extend(entry_resolved.diagnostics);

    let mut inputs = Vec::new();
    inputs.push(crate::program::ProjectInput {
        path: Vec::new(),
        owner: None,
        module: &entry_parsed.module,
        resolution: &entry_resolved.resolution,
    });
    for prepared_module in &prepared {
        let PreparedBody::Source { resolution, .. } = &prepared_module.body else {
            continue;
        };
        if !prepared_module.loaded.bundled || needs_projection(&prepared_module.loaded) {
            let owner = &prepared_module.loaded.identity;
            inputs.push(crate::program::ProjectInput {
                path: prepared_module.loaded.path.clone(),
                owner: Some(owner),
                module: &prepared_module
                    .loaded
                    .parsed()
                    .expect("source module body carries its parse result")
                    .module,
                resolution,
            });
        }
    }
    inputs.extend(prepared.iter().filter_map(native::declarations));
    let mut merged = crate::program::merge_project(&inputs);
    if !merged.diagnostics.is_empty() {
        let mut diagnostics = warnings;
        diagnostics.extend(merged.diagnostics);
        return Analysis {
            sources,
            verified: None,
            protected_paths: protected_paths.clone(),
            native_inputs: Vec::new(),
            diagnostics,
            internal: false,
        };
    }
    let external_signatures = match build_external_signatures(&merged.resolution, &prepared) {
        Ok(signatures) => signatures,
        Err(diagnostic) => {
            let internal = diagnostic.code.is_internal();
            let mut diagnostics = warnings;
            diagnostics.push(*diagnostic);
            return Analysis {
                sources,
                verified: None,
                protected_paths: protected_paths.clone(),
                native_inputs: Vec::new(),
                diagnostics,
                internal,
            };
        }
    };
    let materialize = materialize_enums(&prepared);
    let checked = native::check(
        &merged.module,
        &merged.resolution,
        &prepared,
        &external_signatures,
        &materialize,
    );
    if let Some(query) = query {
        *query = Some((merged.resolution.clone(), checked.info.clone()));
    }
    if checked.has_errors() {
        let mut diagnostics = warnings;
        diagnostics.extend(checked.diagnostics);
        return Analysis {
            sources,
            verified: None,
            protected_paths: protected_paths.clone(),
            native_inputs: Vec::new(),
            diagnostics,
            internal: false,
        };
    }
    warnings.extend(checked.diagnostics);

    let entry_total = merged.resolution.symbols().len() + checked.info.synthetic_symbol_count();
    let mut bases: HashMap<crate::modules::ModuleIdentity, usize> = HashMap::new();
    let mut next_base = entry_total;
    // Match merge_project's symbol reservation order for projected wrappers.
    let mut offset = 0;
    for input in &inputs {
        if let Some(owner) = input.owner {
            bases.insert(owner.clone(), offset);
        }
        offset += input.resolution.symbols().len();
    }
    for prepared_module in prepared
        .iter()
        .filter(|module| module.loaded.bundled && !needs_projection(&module.loaded))
    {
        let PreparedBody::Source {
            resolution, info, ..
        } = &prepared_module.body
        else {
            continue;
        };
        bases.insert(prepared_module.loaded.identity.clone(), next_base);
        next_base += resolution.symbols().len() + info.synthetic_symbol_count();
    }
    let mut external_targets: HashMap<SymbolId, SymbolId> = HashMap::new();
    for external in merged.resolution.external_functions() {
        // Native placeholders have no merged-base HIR function; they
        // lower to Foreign through `foreign_targets_for` below, with
        // descriptor-local export indices left unoffset. The expect
        // is reserved for a genuinely unloaded (non-native) module,
        // which `build_external_signatures` already rejects above.
        if is_native_module(&prepared, &external.module_path) {
            continue;
        }
        let base = module_base(&prepared, &bases, &external.module_path)
            .expect("checked external module has a merged base");
        external_targets.insert(
            external.symbol,
            SymbolId::from_index(base + external.export_symbol.index()),
        );
    }
    merged.module.tests.truncate(merged.entry_test_count);
    let merged_foreign_targets = foreign_targets_for(&merged.resolution, &prepared);
    let hir = match yom_hir::lower_module_with_foreign(
        &merged.module,
        &merged.resolution,
        &checked.info,
        &merged_foreign_targets,
    ) {
        Ok(hir) => hir,
        Err(error) => {
            let mut diagnostics = warnings;
            diagnostics.push(*error);
            return Analysis {
                sources,
                verified: None,
                protected_paths: protected_paths.clone(),
                native_inputs: Vec::new(),
                diagnostics,
                internal: true,
            };
        }
    };
    let mut bundled_hirs = Vec::new();
    for prepared_module in prepared
        .iter()
        .filter(|module| module.loaded.bundled && !needs_projection(&module.loaded))
    {
        let PreparedBody::Source {
            resolution,
            info,
            enum_keys,
        } = &prepared_module.body
        else {
            continue;
        };
        let mut module_external_targets: HashMap<SymbolId, SymbolId> = HashMap::new();
        for external in resolution.external_functions() {
            if is_native_module(&prepared, &external.module_path) {
                continue;
            }
            let base = module_base(&prepared, &bases, &external.module_path)
                .expect("checked external module has a merged base");
            module_external_targets.insert(
                external.symbol,
                SymbolId::from_index(base + external.export_symbol.index()),
            );
        }
        let module_foreign_targets = foreign_targets_for(resolution, &prepared);
        let parsed_module = prepared_module
            .loaded
            .parsed()
            .expect("source module body carries its parse result");
        match yom_hir::lower_module_with_foreign(
            &parsed_module.module,
            resolution,
            info,
            &module_foreign_targets,
        ) {
            Ok(hir) => bundled_hirs.push(crate::modules::BundledHir {
                path: prepared_module.loaded.path.clone(),
                hir,
                symbol_count: resolution.symbols().len() + info.synthetic_symbol_count(),
                enum_keys: enum_keys.clone(),
                bindings: crate::modules::CollectionBindings::checked(
                    info,
                    &crate::program::source_origins(
                        &parsed_module.module,
                        resolution,
                        inputs.len() + bundled_hirs.len(),
                    ),
                ),
                external_targets: module_external_targets,
            }),
            Err(error) => {
                let mut diagnostics = warnings;
                diagnostics.push(*error);
                return Analysis {
                    sources,
                    verified: None,
                    protected_paths: protected_paths.clone(),
                    native_inputs: Vec::new(),
                    diagnostics,
                    internal: true,
                };
            }
        }
    }
    let entry_enum_keys = canonical_enum_keys(&checked.info);
    let (mut merged_hir, mut identities) = crate::modules::merge_hir_modules(
        hir,
        entry_total,
        &external_targets,
        bundled_hirs,
        &entry_enum_keys,
        crate::modules::CollectionBindings::checked(&checked.info, &merged.origins),
    );
    if let Err(error) = yom_hir::monomorphize(&mut merged_hir) {
        let internal = error.code == DiagnosticCode::INTERNAL_ERROR;
        let mut diagnostics = warnings;
        diagnostics.push(*error);
        return Analysis {
            sources,
            verified: None,
            protected_paths: protected_paths.clone(),
            native_inputs: Vec::new(),
            diagnostics,
            internal,
        };
    }
    // ADR-045: bind length-observation capture/guard obligations
    // from the trusted monomorphized HIR before MIR lowering, so
    // verification checks them independently of candidate MIR.
    let observations = yom_mir::ObservationFacts::from_hir_module(&merged_hir);
    let frames = native::frames(&prepared, &merged.resolution, &checked.info);
    identities
        .signatures
        .bind_operations(native::grants(&prepared, &frames));
    let mir = match lower_mir(&merged_hir, &identities.locals, &mut identities.signatures) {
        Ok(mir) => mir,
        Err(error) => {
            let mut diagnostics = warnings;
            diagnostics.push(*error);
            return Analysis {
                sources,
                verified: None,
                protected_paths: protected_paths.clone(),
                native_inputs: Vec::new(),
                diagnostics,
                internal: true,
            };
        }
    };
    let ownership_diagnostics = validate_ownership(&mir);
    if !ownership_diagnostics.is_empty() {
        let mut diagnostics = warnings;
        diagnostics.extend(ownership_diagnostics);
        return Analysis {
            sources,
            verified: None,
            protected_paths: protected_paths.clone(),
            native_inputs: Vec::new(),
            diagnostics,
            internal: false,
        };
    }
    let result_diagnostics = validate_result_handling(&mir);
    if !result_diagnostics.is_empty() {
        let mut diagnostics = warnings;
        diagnostics.extend(result_diagnostics);
        return Analysis {
            sources,
            verified: None,
            protected_paths: protected_paths.clone(),
            native_inputs: Vec::new(),
            diagnostics,
            internal: false,
        };
    }
    finish_verified_analysis(
        sources,
        protected_paths,
        warnings,
        VerificationFacts {
            prepared: &prepared,
            bases: &bases,
            identities,
            observations: &observations,
            frames,
        },
        &mir,
    )
}

/// Runs `yom check`: loads `path`, lexes, parses, resolves, type-checks,
/// lowers to HIR/MIR and verifies the MIR. No executable is produced.
pub fn check_file(path: &Path) -> CheckOutcome {
    let analysis = analyze_path(path);
    CheckOutcome {
        diagnostics: analysis.diagnostics,
        sources: analysis.sources,
        internal: analysis.internal,
    }
}

/// Runs `yom build`: checks `path`, emits a native object and links it with the
/// minimal runtime archive into `output`. No artifact is produced on error.
pub fn build_file(path: &Path, output: &Path) -> BuildOutcome {
    finish_build(analyze_path(path), output)
}

/// Shared build tail: `build_file` forwards its analysis here so the
/// driver-tail controls below consume the exact production suffix.
fn finish_build(analysis: Analysis, output: &Path) -> BuildOutcome {
    if has_error_diagnostics(&analysis.diagnostics) {
        return BuildOutcome {
            diagnostics: analysis.diagnostics,
            sources: analysis.sources,
            internal: analysis.internal,
            artifact: None,
        };
    }
    // Only warnings (if any) remain: they ride along on every outcome
    // below and never block the artifact.
    let Some(verified) = analysis.verified.as_ref() else {
        let mut diagnostics = analysis.diagnostics.clone();
        diagnostics.push(internal_diagnostic("pipeline produced no verified MIR"));
        return BuildOutcome {
            diagnostics,
            sources: analysis.sources,
            internal: true,
            artifact: None,
        };
    };
    if !verified
        .module()
        .functions
        .iter()
        .any(|function| function.name == "main")
    {
        let mut diagnostics = analysis.diagnostics.clone();
        diagnostics.push(Diagnostic::error(
            DiagnosticCode::MISSING_ENTRY_POINT,
            "missing entry point: function `main` was not found",
        ));
        return BuildOutcome {
            diagnostics,
            sources: analysis.sources,
            internal: false,
            artifact: None,
        };
    }
    match crate::linker::link_entry_for_target_with_native(
        &analysis.sources,
        verified,
        EntryPoint::Main,
        output,
        crate::target::DEFAULT_TARGET,
        &analysis.protected_paths,
        &analysis.native_inputs,
    ) {
        Ok(()) => BuildOutcome {
            diagnostics: analysis.diagnostics.clone(),
            sources: analysis.sources,
            internal: false,
            artifact: Some(output.to_path_buf()),
        },
        Err(diagnostic) => {
            let internal = diagnostic.code.is_internal();
            let mut diagnostics = analysis.diagnostics.clone();
            diagnostics.push(*diagnostic);
            BuildOutcome {
                diagnostics,
                sources: analysis.sources,
                internal,
                artifact: None,
            }
        }
    }
}

/// Checks whether `output` identifies `source`, either by resolved path
/// spelling or by filesystem identity (including symlinks and hard
/// links), even if `output`'s parent does not exist yet.
///
/// Returns `Ok(Some(diagnostic))` for a confirmed alias (`E0104`),
/// `Ok(None)` when `output` is confirmed distinct from `source` (or
/// confirmed absent after prospective resolution), and `Err(diagnostic)`
/// with `E9002` when identity cannot be established. Only the confirmed
/// cases may proceed to a build: a failed identity lookup â€” on Windows
/// a locked existing output, a source handle error, or indeterminate
/// prospective resolution â€” is never permission to overwrite (ADR-026).
/// Unix keeps its established resolution semantics, which report only
/// confirmed aliases here and leave other failures to later stages.
pub(crate) fn output_alias_diagnostic(
    source: &Path,
    output: &Path,
) -> Result<Option<Diagnostic>, Box<Diagnostic>> {
    #[cfg(unix)]
    {
        Ok(output_identifies_source(source, output)
            .then(|| confirmed_alias_diagnostic(source, output)))
    }
    #[cfg(windows)]
    {
        windows_output_alias_diagnostic(source, output)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (source, output);
        Err(identity_error_diagnostic(
            source,
            output,
            &std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "no file-identity support on this platform",
            ),
        ))
    }
}

#[cfg(any(unix, windows))]
fn confirmed_alias_diagnostic(source: &Path, output: &Path) -> Diagnostic {
    Diagnostic::error(
        DiagnosticCode::OUTPUT_ALIASES_SOURCE,
        format!(
            "output path `{}` refers to the source file `{}`; refusing to overwrite source",
            output.display(),
            source.display()
        ),
    )
}

/// Builds the fail-closed `E9002` diagnostic for an identity error: it
/// names both paths, carries the OS error, and states the corrective
/// action, so the caller can refuse the build before any directory,
/// temp file, or linker invocation (exit 3 through the usual
/// internal-error mapping in `build_file`).
#[cfg(not(unix))]
fn identity_error_diagnostic(
    source: &Path,
    output: &Path,
    error: &std::io::Error,
) -> Box<Diagnostic> {
    Box::new(Diagnostic::error(
        DiagnosticCode::CODEGEN_ERROR,
        format!(
            "cannot verify that output path `{}` is distinct from source \
             file `{}`: {error}; refusing to risk overwriting the source \
             â€” close any program holding these files open (for example \
             if the output is locked), check the paths, and retry",
            output.display(),
            source.display()
        ),
    ))
}

#[cfg(unix)]
fn output_identifies_source(source: &Path, output: &Path) -> bool {
    let Ok(source_metadata) = fs::metadata(source) else {
        return false;
    };
    match fs::metadata(output) {
        Ok(output_metadata) => {
            return same_file_identity(&source_metadata, &output_metadata);
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return false,
    }
    let Some(resolved_output) = simulate_output_resolution(output) else {
        return false;
    };
    match fs::metadata(&resolved_output) {
        Ok(output_metadata) => same_file_identity(&source_metadata, &output_metadata),
        Err(_) => false,
    }
}

#[cfg(unix)]
fn same_file_identity(first: &fs::Metadata, second: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;

    first.dev() == second.dev() && first.ino() == second.ino()
}

#[cfg(windows)]
fn windows_output_alias_diagnostic(
    source: &Path,
    output: &Path,
) -> Result<Option<Diagnostic>, Box<Diagnostic>> {
    windows_output_alias_diagnostic_with(source, output, |path| same_file::Handle::from_path(path))
}

/// Windows identity check with an injectable handle lookup, so tests can
/// inject a source (or output) identity error directly instead of
/// depending on lock timing. Handle identity is the NTFS file identity,
/// so case variants, dot components, hard links, and symlinks to the
/// source all compare equal; canonical path spelling alone is never
/// trusted. Only a confirmed distinct handle, or confirmed absence
/// after prospective resolution of a missing parent, permits a build.
#[cfg(windows)]
fn windows_output_alias_diagnostic_with<F>(
    source: &Path,
    output: &Path,
    handle_for: F,
) -> Result<Option<Diagnostic>, Box<Diagnostic>>
where
    F: Fn(&Path) -> std::io::Result<same_file::Handle>,
{
    let source_handle =
        handle_for(source).map_err(|error| identity_error_diagnostic(source, output, &error))?;
    match handle_for(output) {
        Ok(output_handle) => Ok(
            (output_handle == source_handle).then(|| confirmed_alias_diagnostic(source, output))
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            windows_prospective_alias_diagnostic(source, output, &source_handle, &handle_for)
        }
        Err(error) => Err(identity_error_diagnostic(source, output, &error)),
    }
}

#[cfg(windows)]
fn windows_prospective_alias_diagnostic<F>(
    source: &Path,
    output: &Path,
    source_handle: &same_file::Handle,
    handle_for: &F,
) -> Result<Option<Diagnostic>, Box<Diagnostic>>
where
    F: Fn(&Path) -> std::io::Result<same_file::Handle>,
{
    if let Some(resolved_output) = simulate_output_resolution(output) {
        return match handle_for(&resolved_output) {
            Ok(resolved_handle) => Ok((resolved_handle == *source_handle)
                .then(|| confirmed_alias_diagnostic(source, output))),
            // Prospective resolution named a path whose missing
            // ancestors will be created fresh: confirmed absence.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(identity_error_diagnostic(source, &resolved_output, &error)),
        };
    }
    // Prospective resolution was indeterminate for a path whose parent
    // already exists (the common confirmed-absence case): fall back to
    // the canonical parent directory plus the final component.
    let Some(file_name) = output.file_name() else {
        return Err(identity_error_diagnostic(
            source,
            output,
            &std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "output path has no file name and its prospective resolution is indeterminate",
            ),
        ));
    };
    let parent = match output.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    let canonical_parent = fs::canonicalize(parent)
        .map_err(|error| identity_error_diagnostic(source, output, &error))?;
    let parent_metadata = fs::metadata(&canonical_parent)
        .map_err(|error| identity_error_diagnostic(source, output, &error))?;
    if !parent_metadata.is_dir() {
        return Err(identity_error_diagnostic(
            source,
            output,
            &std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "output parent is not a directory",
            ),
        ));
    }
    let candidate = canonical_parent.join(file_name);
    match fs::symlink_metadata(&candidate) {
        // The canonical parent exists and has no such entry: confirmed
        // absence of the output itself.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(identity_error_diagnostic(source, &candidate, &error)),
        // A dangling or looping symlink: a directory entry exists but
        // handle identity could not be established for it, so absence
        // is not confirmed and overwriting is refused.
        Ok(metadata) if metadata.file_type().is_symlink() => Err(identity_error_diagnostic(
            source,
            &candidate,
            &std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "existing output is a link whose target identity could not be verified",
            ),
        )),
        Ok(_) => match handle_for(&candidate) {
            Ok(candidate_handle) => Ok((candidate_handle == *source_handle)
                .then(|| confirmed_alias_diagnostic(source, output))),
            Err(error) => Err(identity_error_diagnostic(source, &candidate, &error)),
        },
    }
}

const MAX_SYMLINK_EXPANSIONS: usize = 40;

#[cfg(unix)]
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct DirectoryId {
    dev: u64,
    ino: u64,
}

#[cfg(unix)]
fn directory_id(_path: &Path, metadata: &fs::Metadata) -> DirectoryId {
    use std::os::unix::fs::MetadataExt;

    DirectoryId {
        dev: metadata.dev(),
        ino: metadata.ino(),
    }
}

#[cfg(not(unix))]
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct DirectoryId {
    path: PathBuf,
}

#[cfg(not(unix))]
fn directory_id(path: &Path, _metadata: &fs::Metadata) -> DirectoryId {
    DirectoryId {
        path: fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()),
    }
}

enum ResolvePart {
    Prefix(OsString),
    Root,
    CurDir,
    ParentDir,
    Normal(OsString),
    RequireDir,
}

#[cfg(unix)]
fn path_requires_directory(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;

    let bytes = path.as_os_str().as_bytes();
    bytes.ends_with(b"/") || bytes.ends_with(b"/.") || (bytes.len() == 1 && bytes[0] == b'.')
}

#[cfg(not(unix))]
fn path_requires_directory(path: &Path) -> bool {
    let text = path.as_os_str().to_string_lossy();
    let trimmed = text.trim_end_matches(['/', '\\']);
    text.ends_with(['/', '\\'])
        || trimmed.ends_with("/.")
        || trimmed.ends_with("\\.")
        || trimmed == "."
}

fn path_parts(path: &Path) -> Vec<ResolvePart> {
    path.components()
        .map(|component| match component {
            Component::Prefix(prefix) => ResolvePart::Prefix(prefix.as_os_str().to_os_string()),
            Component::RootDir => ResolvePart::Root,
            Component::CurDir => ResolvePart::CurDir,
            Component::ParentDir => ResolvePart::ParentDir,
            Component::Normal(part) => ResolvePart::Normal(part.to_os_string()),
        })
        .collect()
}

fn simulate_output_resolution(output: &Path) -> Option<PathBuf> {
    let parts = path_parts(output);
    let last_index = parts.len().saturating_sub(1);
    let mut pending: VecDeque<(ResolvePart, bool)> = parts
        .into_iter()
        .enumerate()
        .map(|(index, part)| (part, index < last_index))
        .collect();
    if path_requires_directory(output) {
        pending.push_back((ResolvePart::RequireDir, false));
    }
    let cwd_metadata = fs::metadata(".").ok()?;
    let mut anchor_path = PathBuf::new();
    let mut anchor_id = directory_id(Path::new("."), &cwd_metadata);
    let mut prospective_stack: Vec<OsString> = Vec::new();
    let mut prospective_keys: HashSet<(DirectoryId, Vec<OsString>)> = HashSet::new();
    let mut resolved = PathBuf::new();
    let mut current_is_dir = true;
    let mut followed = 0usize;
    while let Some((part, can_create_dir)) = pending.pop_front() {
        match part {
            ResolvePart::Prefix(prefix) => {
                resolved = PathBuf::from(prefix);
                anchor_path = resolved.clone();
                prospective_stack.clear();
                current_is_dir = true;
                if let Ok(metadata) = fs::metadata(&anchor_path) {
                    anchor_id = directory_id(&anchor_path, &metadata);
                }
            }
            ResolvePart::Root => {
                let mut root = anchor_path.clone();
                root.push(std::path::MAIN_SEPARATOR_STR);
                resolved = root;
                anchor_path = resolved.clone();
                prospective_stack.clear();
                current_is_dir = true;
                let metadata = fs::metadata(&anchor_path).ok()?;
                anchor_id = directory_id(&anchor_path, &metadata);
            }
            ResolvePart::CurDir => {}
            ResolvePart::RequireDir => {
                if !current_is_dir {
                    return None;
                }
            }
            ResolvePart::ParentDir => {
                if !current_is_dir {
                    return None;
                }
                if prospective_stack.pop().is_some() {
                    resolved.pop();
                    current_is_dir = true;
                } else {
                    let parent = anchor_path.join("..");
                    let metadata = fs::metadata(&parent).ok()?;
                    if !metadata.is_dir() {
                        return None;
                    }
                    resolved = parent;
                    anchor_path = resolved.clone();
                    anchor_id = directory_id(&anchor_path, &metadata);
                    current_is_dir = true;
                }
            }
            ResolvePart::Normal(part) => {
                if !current_is_dir {
                    return None;
                }
                if !prospective_stack.is_empty() {
                    // On Windows a new file beneath a confirmed missing
                    // directory cannot already alias the source. Only accept
                    // the original final component, never a dangling link's
                    // expansion. The caller rechecks identity after mkdir.
                    #[cfg(windows)]
                    if pending.is_empty() && followed == 0 && !can_create_dir {
                        return Some(resolved.join(part));
                    }
                    let mut key_stack = prospective_stack.clone();
                    key_stack.push(part.clone());
                    if can_create_dir {
                        prospective_keys.insert((anchor_id.clone(), key_stack.clone()));
                    } else if !prospective_keys.contains(&(anchor_id.clone(), key_stack.clone())) {
                        return None;
                    }
                    resolved.push(&part);
                    prospective_stack = key_stack;
                    current_is_dir = true;
                    continue;
                }

                let candidate = resolved.join(&part);
                match fs::metadata(&candidate) {
                    Ok(metadata) => {
                        resolved = candidate;
                        current_is_dir = metadata.is_dir();
                        if metadata.is_dir() {
                            anchor_path = resolved.clone();
                            anchor_id = directory_id(&anchor_path, &metadata);
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        match fs::symlink_metadata(&candidate) {
                            Ok(metadata) if metadata.file_type().is_symlink() => {
                                if followed >= MAX_SYMLINK_EXPANSIONS {
                                    return None;
                                }
                                let Ok(target) = fs::read_link(&candidate) else {
                                    return None;
                                };
                                followed += 1;
                                resolved = anchor_path.clone();
                                prospective_stack.clear();
                                current_is_dir = true;
                                if target.is_absolute() {
                                    resolved.clear();
                                    anchor_path.clear();
                                }
                                if path_requires_directory(&target) {
                                    pending.push_front((ResolvePart::RequireDir, false));
                                }
                                for target_part in path_parts(&target).into_iter().rev() {
                                    pending.push_front((target_part, false));
                                }
                            }
                            Ok(_) => return None,
                            Err(link_error)
                                if link_error.kind() == std::io::ErrorKind::NotFound =>
                            {
                                let key_stack = vec![part];
                                if can_create_dir {
                                    prospective_keys.insert((anchor_id.clone(), key_stack.clone()));
                                } else if !prospective_keys
                                    .contains(&(anchor_id.clone(), key_stack.clone()))
                                {
                                    return None;
                                }
                                resolved = candidate;
                                prospective_stack = key_stack;
                                current_is_dir = true;
                            }
                            Err(_) => return None,
                        }
                    }
                    Err(_) => return None,
                }
            }
        }
    }
    if prospective_keys.is_empty() {
        return None;
    }
    Some(resolved)
}

/// Runs the built-in test runner for `path`, applying an optional substring
/// filter to test names. Each selected test is compiled into an isolated
/// subprocess and executed in source order.
pub fn test_file(path: &Path, filter: Option<&str>) -> TestRunOutcome {
    let analysis = analyze_path(path);
    if has_error_diagnostics(&analysis.diagnostics) {
        return TestRunOutcome {
            diagnostics: analysis.diagnostics,
            sources: analysis.sources,
            internal: analysis.internal,
            report: None,
        };
    }
    let Some(verified) = analysis.verified.as_ref() else {
        let mut diagnostics = analysis.diagnostics.clone();
        diagnostics.push(internal_diagnostic("pipeline produced no verified MIR"));
        return TestRunOutcome {
            diagnostics,
            sources: analysis.sources,
            internal: true,
            report: None,
        };
    };
    match crate::test_runner::run_tests(
        &analysis.sources,
        verified,
        &analysis.protected_paths,
        &analysis.native_inputs,
        filter,
    ) {
        Ok(report) => TestRunOutcome {
            diagnostics: analysis.diagnostics.clone(),
            sources: analysis.sources,
            internal: false,
            report: Some(report),
        },
        Err(diagnostic) => {
            let internal = diagnostic.code.is_internal();
            let mut diagnostics = analysis.diagnostics.clone();
            diagnostics.push(*diagnostic);
            TestRunOutcome {
                diagnostics,
                sources: analysis.sources,
                internal,
                report: None,
            }
        }
    }
}

/// Returns the canonical enum keys of one checked module: each
/// compiler-known enum symbol mapped to its semantic identity
/// (ADR-020). Source declarations have no canonical key.
fn canonical_enum_keys(info: &TypeInfo) -> HashMap<SymbolId, CanonicalType> {
    info.enums()
        .iter()
        .filter_map(|enumeration| {
            info.canonical_type_of(Type::Enum(enumeration.symbol))
                .map(|canonical| (enumeration.symbol, canonical))
        })
        .collect()
}

/// ADR-044: compose only checked, portable value types. Sealed owners
/// cannot enter through recursion, even inside an otherwise valid Result.
fn result_component(ty: &CanonicalType) -> bool {
    use CanonicalType as C;
    match ty {
        C::Primitive(p) => *p != Primitive::Void,
        C::Nominal(_) | C::Os(_) | C::JsonError => true,
        C::Array(element, _) => matches!(**element, C::Primitive(p) if p != Primitive::Void),
        C::Option(inner) => result_component(inner),
        C::Result(ok, err) => {
            (matches!(**ok, C::Primitive(Primitive::Void)) || result_component(ok))
                && result_component(err)
        }
        C::Arguments | C::ProcessOutput | C::Child | C::JsonValue => false,
    }
}

fn source_signature_type(ty: &CanonicalType, is_return: bool) -> bool {
    use CanonicalType as C;
    use yom_types::OsEnum;

    match ty {
        C::Primitive(_)
        | C::Os(_)
        | C::Arguments
        | C::ProcessOutput
        | C::Child
        | C::JsonValue
        | C::JsonError => true,
        C::Option(inner) => matches!(
            **inner,
            C::Primitive(Primitive::Int | Primitive::String) | C::Child
        ),
        // Owner exceptions apply only to the entire signature slot. Never
        // recurse with these privileges or grant the corresponding host op.
        C::Result(ok, err) => match (&**ok, &**err) {
            (C::Child, C::Os(OsEnum::ProcessError)) | (C::JsonValue, C::JsonError) => true,
            (C::Option(inner), C::JsonError) if matches!(**inner, C::JsonValue) => true,
            (C::Arguments, C::Os(OsEnum::EnvError))
            | (C::ProcessOutput, C::Os(OsEnum::ProcessError)) => is_return,
            _ => result_component(ty),
        },
        C::Array(..) | C::Nominal(_) => false,
    }
}

/// Bundled modules additionally pass exact catalog validation.
fn canonical_external_signature(
    info: &FunctionInfo,
    exporter: &TypeInfo,
    span: SourceSpan,
) -> Option<ExternalFunctionInfo> {
    let mut params = Vec::with_capacity(info.params.len());
    for param in &info.params {
        let canonical = exporter.canonical_type_of(*param)?;
        if !source_signature_type(&canonical, false) {
            return None;
        }
        params.push(canonical);
    }
    let return_type = exporter.canonical_type_of(info.return_type)?;
    if !source_signature_type(&return_type, true) {
        return None;
    }
    Some(ExternalFunctionInfo {
        params,
        param_modes: info.param_modes.clone(),
        param_names: info.param_names.clone(),
        return_type,
        span,
    })
}

pub(crate) fn internal_diagnostic(message: impl Into<String>) -> Diagnostic {
    Diagnostic::error(
        DiagnosticCode::CODEGEN_ERROR,
        format!("internal compiler error: {}", message.into()),
    )
}

#[cfg(test)]
mod collection_project_tests {
    use super::*;
    use yom_mir::{ExecutionOutcome, Interpreter};

    fn run_project(label: &str, library: Option<&str>, source: &str, expected: &str) {
        let root = std::env::temp_dir().join(format!(
            "yom-collection-project-{label}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let main = if let Some(library) = library {
            fs::create_dir_all(root.join("lists/src")).unwrap();
            fs::create_dir_all(root.join("app/src")).unwrap();
            fs::write(
                root.join("lists/yom.toml"),
                "schema_version = 1\n\n[package]\nname = \"lists\"\nversion = \"0.1.0\"\nentry = \"src/lib.yom\"\n",
            )
            .unwrap();
            fs::write(root.join("lists/src/lib.yom"), library).unwrap();
            fs::write(
                root.join("app/yom.toml"),
                "schema_version = 1\n\n[package]\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"src/main.yom\"\n\n[dependencies]\nlists = { path = \"../lists\" }\n",
            )
            .unwrap();
            root.join("app/src/main.yom")
        } else {
            root.join("main.yom")
        };
        fs::write(&main, source).unwrap();
        let analysis = analyze_path(&main);
        assert!(!analysis.internal, "{:?}", analysis.diagnostics);
        assert!(
            !has_error_diagnostics(&analysis.diagnostics),
            "{:?}",
            analysis.diagnostics
        );
        let verified = analysis.verified.expect("verified MIR");
        let result = Interpreter::new().run_main(&verified);
        assert_eq!(result.outcome, ExecutionOutcome::Exited { code: 0 });
        assert_eq!(result.stdout, expected);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn g1_identity_merged_json_owner_and_error_interpreter() {
        let library = concat!(
            include_str!("../tests/fixtures/os_json/sample/lib.yom"),
            "\npub struct Input:\n    text: string\n",
        );
        run_project(
            "g1-merged-json",
            Some(library),
            r#"import lists
import std.json
fn show(input: lists.Input):
    let parsed: Result[JsonValue, JsonError] = lists.parsed(input.text)
    match parsed:
        case Result.Ok(value):
            print(json.serialize(value))
        case Result.Err(error):
            print("invalid")
fn main():
    show(lists.Input { text: "[7]" })
    show(lists.Input { text: "[" })
"#,
            "[7]\ninvalid\n",
        );
    }

    #[test]
    fn g1_identity_imported_invariant_span() {
        let root = std::env::temp_dir().join(format!("yom-g1-invariant-{}", std::process::id()));
        for name in ["app", "model"] {
            fs::create_dir_all(root.join(name)).unwrap();
            let deps = if name == "app" {
                "[dependencies]\nmodel = { path = \"../model\" }\n"
            } else {
                ""
            };
            fs::write(root.join(name).join("yom.toml"), format!("schema_version = 1\n[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nentry = \"main.yom\"\n{deps}")).unwrap();
        }
        let exporter = "# model\npub struct Size:\n    width: int\n    invariant self.width > 0\n";
        fs::write(root.join("model/main.yom"), exporter).unwrap();
        let app = root.join("app/main.yom");
        fs::write(&app, "import model\nfn main():\n    let value = model.Size { width: 0 }\n    print(value.width)\n").unwrap();
        let analysis = analyze_path(&app);
        fs::remove_dir_all(root).unwrap();
        assert!(
            analysis.diagnostics.is_empty(),
            "{:?}",
            analysis.diagnostics
        );
        let result = Interpreter::new().run_main(&analysis.verified.unwrap());
        let ExecutionOutcome::Trapped {
            kind: yom_mir::TrapKind::InvariantFailed,
            span: Some(span),
        } = result.outcome
        else {
            panic!("expected invariant failure");
        };
        let file = analysis.sources.file(span.file()).unwrap();
        assert_eq!(file.text(), exporter);
        assert_eq!(
            &file.text()[span.start()..span.end()],
            "invariant self.width > 0"
        );
    }

    #[test]
    fn g1_identity_guarded_owner_cleanup_on_all_normal_exits() {
        let library = "pub struct Size:
    width: int
resource Ticket:
    id: int
    fn close(mut self):
        print(self.id)
fn choose(ok: bool) -> Result[int, int]:
    if ok:
        return Result.Ok(7)
    return Result.Err(8)
pub fn run(n: int) -> Result[int, int]:
    ensures Result.Ok: true
    ensures Result.Err: true
    with ticket = Ticket { id: n }:
        if n == 1:
            return Result.Err(9)
        let value = choose(n == 2)?
        return Result.Ok(value)
";
        let source = "import lists
fn show(n: int):
    match lists.run(n):
        case Result.Ok(value):
            print(value)
        case Result.Err(code):
            print(code)
fn main():
    show(1)
    show(2)
    show(3)
    let ignored = lists.run(4)
    discard_result(ignored)
";
        run_project("g1-cleanup", Some(library), source, "1\n9\n2\n7\n3\n8\n4\n");
    }

    #[test]
    fn direct_signature_file_error_projects() {
        let helper = "pub fn number() -> Result[int, FileError]:\n    return Result.Ok(3)\n";
        let main = "fn main():
    match number():
        case Result.Ok(value):
            print(value)
        case Result.Err(error):
            assert false
";
        run_project("signature-local", None, &format!("{helper}\n{main}"), "3\n");
        let app = format!(
            "import lists\n\n{}",
            main.replace("number()", "lists.number()")
        );
        run_project("signature-separate", Some(helper), &app, "3\n");
        let merged = format!("{helper}\npub struct Size:\n    width: int\n");
        run_project("signature-merged", Some(&merged), &app, "3\n");
    }

    #[test]
    fn source_result_interpreter_applications() {
        let relay = include_str!("../tests/support/relay.yom");
        let exercise = include_str!("../tests/support/exercise.yom").replace("relay.", "lists.");
        for (label, library) in [
            ("results-separate", relay.to_owned()),
            (
                "results-merged",
                format!("{relay}\npub struct Size:\n    width: int\n"),
            ),
        ] {
            for (helper, expected) in [
                ("exercise_results", "no\ntrue\n3\n0\n255\n128\n1\n7\n"),
                ("exercise_composition", "9\n5\nb\n1\n"),
            ] {
                let main = format!("import lists\n\n{exercise}\nfn main():\n    {helper}()\n");
                run_project(label, Some(&library), &main, expected);
            }
        }
    }

    #[test]
    fn aggregate_identity_standalone() {
        run_project(
            "aggregate-standalone",
            None,
            "struct Holder:
    value: int
fn main():
    let h = Holder { value: 7 }
    print(h.value)
",
            "7\n",
        );
    }

    #[test]
    fn aggregate_identity_separate_dependency() {
        run_project(
            "aggregate-separate",
            Some("pub fn seven() -> int:\n    return 7\n"),
            "import lists
struct Holder:
    value: int
fn main():
    let h = Holder { value: lists.seven() }
    print(h.value)
",
            "7\n",
        );
    }

    #[test]
    fn aggregate_identity_merged_dependency() {
        run_project(
            "aggregate-merged",
            Some("pub struct Item:\n    value: int\n"),
            "import lists
struct Holder:
    inner: lists.Item
fn main():
    let item = lists.Item { value: 7 }
    let h = Holder { inner: item }
    print(h.inner.value)
",
            "7\n",
        );
    }

    #[test]
    fn collection_identity_separate_dependency() {
        // No nominal declarations, generics or public collection types:
        // the dependency's symbols must pass through separate HIR relocation.
        run_project(
            "separate",
            Some(concat!(
                "fn helper() -> int:\n",
                "    var xs: List[int] = List[int]()\n",
                "    xs.push(7)\n",
                "    match xs.pop():\n",
                "        case Option.Some(value):\n",
                "            return value\n",
                "        case Option.None:\n",
                "            return 0\n",
                "pub fn seven() -> int:\n",
                "    return helper()\n",
            )),
            "import lists\nfn main():\n    print(lists.seven())\n",
            "7\n",
        );
    }

    #[test]
    fn collection_identity_merged_nominal_payload() {
        run_project(
            "merged",
            Some(concat!(
                "pub struct Item:\n",
                "    value: int\n",
                "pub fn seven() -> int:\n",
                "    var xs: List[Item] = List[Item]()\n",
                "    xs.push(Item { value: 7 })\n",
                "    match xs.pop():\n",
                "        case Option.Some(item):\n",
                "            return item.value\n",
                "        case Option.None:\n",
                "            return 0\n",
            )),
            "import lists\nfn main():\n    print(lists.seven())\n",
            "7\n",
        );
    }

    #[test]
    fn collection_identity_standalone_nested_payload() {
        run_project(
            "nested",
            None,
            concat!(
                "fn main():\n",
                "    var outer: List[List[int]] = List[List[int]]()\n",
                "    var inner: List[int] = List[int]()\n",
                "    inner.push(7)\n",
                "    outer.push(move inner)\n",
                "    match outer.pop():\n",
                "        case Option.Some(value):\n",
                "            print(value.len())\n",
                "        case Option.None:\n",
                "            print(0)\n",
            ),
            "1\n",
        );
    }

    #[test]
    fn non_generic_collection_exports_run_in_interpreter() {
        run_project(
            "exports",
            Some(concat!(
                "pub fn add_one(mut xs: List[int], value: int):\n",
                "    xs.push(value)\n",
                "pub fn first_int(xs: List[int]) -> int:\n",
                "    match xs.get_copy(0):\n",
                "        case Option.Some(value):\n",
                "            return value\n",
                "        case Option.None:\n",
                "            return -1\n",
                "pub fn make_list() -> List[int]:\n",
                "    var xs: List[int] = List[int]()\n",
                "    xs.push(9)\n",
                "    return xs\n",
            )),
            concat!(
                "import lists\n",
                "fn main():\n",
                "    var xs: List[int] = List[int]()\n",
                "    lists.add_one(mut xs, 7)\n",
                "    print(lists.first_int(xs))\n",
                "    let other: List[int] = lists.make_list()\n",
                "    print(lists.first_int(other))\n",
            ),
            "7\n9\n",
        );
    }
}

#[cfg(test)]
mod task_manager_acceptance_tests {
    use super::*;
    use std::ffi::OsString;
    use yom_mir::{ExecutionOutcome, Interpreter};

    mod task_manager_fixture {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/task_manager.rs"
        ));
    }

    #[cfg(unix)]
    fn invalid_env_value() -> OsString {
        use std::os::unix::ffi::OsStringExt;
        OsString::from_vec(vec![0xff])
    }

    #[cfg(windows)]
    fn invalid_env_value() -> OsString {
        use std::os::windows::ffi::OsStringExt;
        OsString::from_wide(&[0xd800])
    }

    #[test]
    fn task_manager_application_runs_in_interpreter() {
        let main =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/task_manager/src/main.yom");
        let analysis = analyze_path(&main);
        assert!(!analysis.internal, "{:?}", analysis.diagnostics);
        assert!(
            !analysis
                .diagnostics
                .iter()
                .any(|d| d.severity == Severity::Error),
            "{:?}",
            analysis.diagnostics
        );
        let verified = analysis.verified.expect("verified MIR");
        let root = std::env::temp_dir().join(format!(
            "yom-task-manager-interpreter-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let store = root.join("雪 tasks.csv");

        let run_with_environment = |args: &[&str], environment: &[(OsString, OsString)]| {
            let arguments: Vec<OsString> = args.iter().map(OsString::from).collect();
            let result =
                Interpreter::new().run_main_with_environment(&verified, &arguments, environment);
            assert_eq!(
                result.outcome,
                ExecutionOutcome::Exited { code: 0 },
                "{args:?}: {result:?}"
            );
            assert!(result.stderr.is_empty(), "{args:?}: {result:?}");
            result.stdout
        };

        let environment = [(
            OsString::from("TASK_MANAGER_FILE"),
            store.as_os_str().to_owned(),
        )];
        task_manager_fixture::run_task_manager_scenario(
            |args| run_with_environment(args, &environment),
            &store,
        );

        let empty_environment = [(OsString::from("TASK_MANAGER_FILE"), OsString::new())];
        assert_eq!(
            run_with_environment(&["list"], &empty_environment),
            "Invalid task file path.\n"
        );
        let invalid_environment = [(OsString::from("TASK_MANAGER_FILE"), invalid_env_value())];
        assert_eq!(
            run_with_environment(&["list"], &invalid_environment),
            "Could not read TASK_MANAGER_FILE.\n"
        );

        if task_manager_fixture::permission_failure_is_enforced(&root.join("readonly-probe")) {
            let readonly_store = root.join("readonly tasks.csv");
            fs::write(&readonly_store, "1,Keep me,0,2").unwrap();
            let permissions = task_manager_fixture::make_readonly(&readonly_store);
            let readonly_environment = [(
                OsString::from("TASK_MANAGER_FILE"),
                readonly_store.as_os_str().to_owned(),
            )];
            assert_eq!(
                run_with_environment(&["remove", "1"], &readonly_environment),
                "Cannot access the task file.\n"
            );
            assert_eq!(
                fs::read_to_string(&readonly_store).unwrap(),
                "1,Keep me,0,2"
            );
            task_manager_fixture::restore_permissions(&readonly_store, permissions);
        }

        let _ = fs::remove_dir_all(root);
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::windows_output_alias_diagnostic_with;
    use std::cell::Cell;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_file(label: &str) -> PathBuf {
        let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "yom-pipeline-identity-{label}-{}-{counter}",
            std::process::id()
        ));
        fs::write(&path, "identity fixture").expect("fixture writes");
        path
    }

    #[test]
    fn injected_source_identity_error_is_e9002_before_any_output_lookup() {
        let source = temp_file("source-error");
        let output = temp_file("source-error-target");
        let output_queried = Cell::new(false);
        let result = windows_output_alias_diagnostic_with(&source, &output, |path| {
            if path == output {
                output_queried.set(true);
            }
            Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "injected source lock",
            ))
        });
        let diagnostic = result.expect_err("a source identity error must be fail-closed");
        assert_eq!(
            diagnostic.code,
            yom_diagnostics::DiagnosticCode::CODEGEN_ERROR
        );
        assert!(
            diagnostic.message.contains(&source.display().to_string()),
            "{}",
            diagnostic.message
        );
        assert!(
            diagnostic.message.contains("injected source lock"),
            "{}",
            diagnostic.message
        );
        assert!(
            diagnostic.message.contains("retry"),
            "{}",
            diagnostic.message
        );
        assert!(
            !output_queried.get(),
            "the output handle must not be consulted after a source error"
        );
        let _ = fs::remove_file(&source);
        let _ = fs::remove_file(&output);
    }

    #[test]
    fn injected_output_identity_error_is_e9002_not_permission_to_overwrite() {
        let source = temp_file("output-error");
        let output = temp_file("output-error-target");
        let result = windows_output_alias_diagnostic_with(&source, &output, |path| {
            if path == Path::new(&output) {
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "injected output lock",
                ))
            } else {
                same_file::Handle::from_path(path)
            }
        });
        let diagnostic = result.expect_err("an output identity error must be fail-closed");
        assert_eq!(
            diagnostic.code,
            yom_diagnostics::DiagnosticCode::CODEGEN_ERROR
        );
        assert!(
            diagnostic.message.contains(&output.display().to_string()),
            "{}",
            diagnostic.message
        );
        assert!(
            diagnostic.message.contains("injected output lock"),
            "{}",
            diagnostic.message
        );
        assert!(
            diagnostic.message.contains("retry"),
            "{}",
            diagnostic.message
        );
        let _ = fs::remove_file(&source);
        let _ = fs::remove_file(&output);
    }

    #[test]
    fn real_handles_distinguish_aliases_from_distinct_files() {
        let source = temp_file("real");
        let alias = windows_output_alias_diagnostic_with(&source, &source, |path| {
            same_file::Handle::from_path(path)
        })
        .expect("same path resolves")
        .expect("same path is a confirmed alias");
        assert_eq!(
            alias.code,
            yom_diagnostics::DiagnosticCode::OUTPUT_ALIASES_SOURCE
        );

        let distinct = temp_file("distinct");
        let result = windows_output_alias_diagnostic_with(&source, &distinct, |path| {
            same_file::Handle::from_path(path)
        })
        .expect("distinct files resolve");
        assert!(result.is_none(), "distinct files are confirmed distinct");
        let _ = fs::remove_file(&source);
        let _ = fs::remove_file(&distinct);
    }
}

/// F03-02B driver-tail controls: synthetic grant mutations and a real
/// descriptor-backed analysis both flow through the production
/// `finish_verified_analysis` verification path. Synthetic success is
/// verified only and is never linked; the real control stops at
/// `analyze_path`, before linking or executing the placeholder object.
#[cfg(test)]
mod driver_signed_grant_tail {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use yom_mir::BasicBlock;
    use yom_mir::CallTarget;
    use yom_mir::ConstValue;
    use yom_mir::ForeignSignature;
    use yom_mir::Instruction;
    use yom_mir::InstructionKind;
    use yom_mir::LocalId;
    use yom_mir::MirEnum;
    use yom_mir::MirEnumField;
    use yom_mir::MirFunction;
    use yom_mir::MirLocal;
    use yom_mir::MirModule;
    use yom_mir::MirVariant;
    use yom_mir::Operand;
    use yom_mir::ParamMode;
    use yom_mir::Terminator;
    use yom_mir::TerminatorKind;
    use yom_types::Layout;

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    const RESULT_SYMBOL: usize = 77;

    const APP_MANIFEST: &str = concat!(
        "schema_version = 1\n",
        "\n",
        "[package]\n",
        "name = \"bytecount_app\"\n",
        "version = \"0.1.0\"\n",
        "entry = \"main.yom\"\n",
        "\n",
        "[dependencies]\n",
        "bytecount = { path = \"../bytecount\" }\n",
    );

    const NATIVE_MANIFEST: &str = concat!(
        "schema_version = 1\n",
        "\n",
        "[package]\n",
        "name = \"bytecount\"\n",
        "version = \"0.1.0\"\n",
        "\n",
        "[native]\n",
        "descriptor = \"native.json\"\n",
    );

    const APP_SOURCE: &str = concat!(
        "import bytecount\n",
        "\n",
        "fn main():\n",
        "    match bytecount.count(\"abc\"):\n",
        "        case Result.Ok(n):\n",
        "            print(n)\n",
        "        case Result.Err(error):\n",
        "            print(error)\n",
    );

    fn span(start: usize, end: usize) -> SourceSpan {
        SourceSpan::from_bounds(SourceId::from_index(0), start, end).expect("valid span")
    }

    fn target_id() -> yom_hir::OperationId {
        yom_hir::OperationId([1; 32])
    }

    fn call_span() -> SourceSpan {
        span(40, 55)
    }

    fn local_id(index: usize) -> LocalId {
        LocalId::from_index(index)
    }

    fn mir_local(ty: Type, name: &str, mutable: bool, is_param: bool) -> MirLocal {
        MirLocal {
            ty,
            name: name.to_owned(),
            span: Some(span(0, 1)),
            mutable,
            is_param,
            is_borrowed: false,
            param_mode: ParamMode::Read,
        }
    }

    fn instruction(kind: InstructionKind, span: SourceSpan) -> Instruction {
        Instruction { kind, span }
    }

    /// Test-only MIR matching `valid_call_module` in
    /// `yom-mir/tests/foreign_calls.rs`: source 0, target `10..32`,
    /// call `40..55`, one read `string` argument, and a
    /// `Result[int, int]` destination.
    fn valid_call_module() -> MirModule {
        let origin = span(0, 1);
        MirModule {
            structs: Vec::new(),
            enums: vec![MirEnum {
                symbol: SymbolId::from_index(RESULT_SYMBOL),
                name: "Result[int, int]".to_owned(),
                variants: vec![
                    MirVariant {
                        name: "Ok".to_owned(),
                        discriminant: 0,
                        payload: vec![MirEnumField {
                            ty: Type::int(),
                            offset: 8,
                        }],
                    },
                    MirVariant {
                        name: "Err".to_owned(),
                        discriminant: 1,
                        payload: vec![MirEnumField {
                            ty: Type::int(),
                            offset: 8,
                        }],
                    },
                ],
                copyable: true,
                payload_offset: 8,
                layout: Layout { size: 16, align: 8 },
            }],
            functions: vec![MirFunction {
                symbol: Some(SymbolId::from_index(0)),
                name: "main".to_owned(),
                params: vec![local_id(0)],
                locals: vec![
                    mir_local(Type::primitive(Primitive::String), "input", false, true),
                    mir_local(
                        Type::Enum(SymbolId::from_index(RESULT_SYMBOL)),
                        "result",
                        true,
                        false,
                    ),
                    mir_local(Type::int(), "n", true, false),
                ],
                blocks: vec![BasicBlock {
                    instructions: vec![
                        instruction(
                            InstructionKind::Const {
                                dest: local_id(2),
                                value: ConstValue::Int(1),
                            },
                            origin,
                        ),
                        instruction(
                            InstructionKind::Borrow {
                                arg_index: 0,
                                local: local_id(0),
                            },
                            origin,
                        ),
                        instruction(
                            InstructionKind::Call {
                                dest: Some(local_id(1)),
                                target: CallTarget::Foreign(target_id()),
                                args: vec![Operand::Local(local_id(0))],
                            },
                            call_span(),
                        ),
                        instruction(
                            InstructionKind::EndBorrow {
                                arg_index: 0,
                                local: local_id(0),
                            },
                            origin,
                        ),
                    ],
                    terminator: Terminator {
                        kind: TerminatorKind::Return { value: None },
                        span: origin,
                    },
                    span: origin,
                }],
                return_type: Type::void(),
                span: origin,
                destruction_hook_for: None,
                lexical_mut_loops: Vec::new(),
            }],
            tests: Vec::new(),
        }
    }

    fn synthetic_package(
        export_id: yom_hir::OperationId,
        signature: ForeignSignature,
    ) -> crate::native::NativePackage {
        crate::native::NativePackage {
            package: "bytecount".to_owned(),
            artifact_file: PathBuf::from("lib/x.o"),
            artifact_sha256: crate::native::sha256_hex(b"abc"),
            plan_digest: None,
            declarations: None,
            artifact_kind: crate::native::NativeArtifactKind::Object,
            system_libraries: Vec::new(),
            exports: vec![crate::native::NativeExport {
                structured: None,
                signature,
                name: "count".to_owned(),
                operation: export_id,
                input_names: Vec::new(),
                symbol: "yni_bytecount_v1_count".into(),
                symbol_span: span(10, 32),
            }],
        }
    }

    fn synthetic_prepared(package: crate::native::NativePackage) -> PreparedModule {
        PreparedModule {
            loaded: crate::modules::LoadedModule {
                path: vec!["bytecount".to_owned()],
                identity: crate::modules::ModuleIdentity::Native(crate::modules::NativeIdentity {
                    manifest: PathBuf::from("bytecount/yom.toml"),
                    descriptor: PathBuf::from("bytecount/native.json"),
                }),
                body: crate::modules::LoadedBody::Native(package.clone()),
                source_id: SourceId::from_index(0),
                trusted_ops: &[],
                bundled: false,
            },
            body: PreparedBody::Native(package),
        }
    }

    /// The trusted merged-graph key for the synthetic
    /// `Result[int, int]` destination, bound to `symbol`. Callers
    /// pass the fixed canonical symbol for success and a wrong
    /// symbol (or no key) for the negative controls; the expected
    /// symbol is never read back from the synthetic MIR.
    fn trusted_result_keys(symbol: usize) -> HashMap<CanonicalType, SymbolId> {
        HashMap::from([(
            CanonicalType::Result(
                Box::new(CanonicalType::Primitive(Primitive::Int)),
                Box::new(CanonicalType::Primitive(Primitive::Int)),
            ),
            SymbolId::from_index(symbol),
        )])
    }

    /// Runs the fixed synthetic MIR through the real driver tail with
    /// a single synthetic native prepared module. No warnings enter
    /// the analysis and the MIR itself is never mutated.
    fn synthetic_analysis(
        export_id: yom_hir::OperationId,
        signature: ForeignSignature,
        merged_keys: HashMap<CanonicalType, SymbolId>,
    ) -> Analysis {
        let mir = valid_call_module();
        let prepared = vec![synthetic_prepared(synthetic_package(export_id, signature))];
        finish_verified_analysis(
            SourceMap::new(),
            Vec::new(),
            Vec::new(),
            VerificationFacts {
                prepared: &prepared,
                bases: &HashMap::new(),
                identities: crate::modules::MergedIdentities {
                    locals: Default::default(),
                    enum_keys: merged_keys,
                    collections: Default::default(),
                    aggregates: Default::default(),
                    signatures: Default::default(),
                },
                observations: &yom_mir::ObservationFacts::default(),
                frames: Vec::new(),
            },
            &mir,
        )
    }

    fn assert_only_e9000(diagnostics: &[Diagnostic], needle: &str) {
        assert!(
            !diagnostics.is_empty(),
            "expected rejection containing {needle:?}"
        );
        for diagnostic in diagnostics {
            assert_eq!(diagnostic.code, DiagnosticCode::INVALID_MIR);
            assert_eq!(diagnostic.code.as_str(), "E9000");
        }
        assert!(
            diagnostics.iter().any(|diagnostic| {
                diagnostic.message.contains(needle) && diagnostic.span == Some(call_span())
            }),
            "expected a diagnostic containing {needle:?} at the call span, got {:?}",
            diagnostics
                .iter()
                .map(|diagnostic| diagnostic.message.as_str())
                .collect::<Vec<_>>()
        );
    }

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "yom-driver-signed-grant-tail-{label}-{}-{counter}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("temp dir creates");
            Self { path }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn write_fixture(path: &Path, contents: &[u8]) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("fixture parent dir creates");
        }
        fs::write(path, contents).expect("fixture file writes");
    }

    fn assert_rejected_through_driver_tail(
        label: &str,
        export_id: yom_hir::OperationId,
        signature: ForeignSignature,
        merged_keys: HashMap<CanonicalType, SymbolId>,
        needle: &str,
    ) {
        let temp = TempDir::new(label);
        let output = temp.path.join("app");
        let analysis = synthetic_analysis(export_id, signature, merged_keys);
        assert!(
            analysis.internal,
            "rejected analysis must be internal: {:?}",
            analysis.diagnostics
        );
        assert!(
            analysis.verified.is_none(),
            "rejected analysis must not verify"
        );
        assert!(
            analysis.native_inputs.is_empty(),
            "rejected analysis must expose no native inputs"
        );
        assert_only_e9000(&analysis.diagnostics, needle);
        let expected = analysis.diagnostics.clone();

        let outcome = finish_build(analysis, &output);
        assert!(
            outcome.internal,
            "rejected build must be internal: {:?}",
            outcome.diagnostics
        );
        assert_eq!(outcome.artifact, None);
        assert!(
            !output.exists(),
            "rejected build must not create {}",
            output.display()
        );
        assert_only_e9000(&outcome.diagnostics, needle);
        assert_eq!(outcome.diagnostics, expected);
    }

    #[test]
    fn collection_identity_conflict_preserves_warnings_and_blocks_emission() {
        let symbol = SymbolId::from_index(1);
        let string = Type::Primitive(Primitive::String);
        let options = [(symbol, Type::int()), (symbol, string)];
        let collections = yom_mir::CollectionFacts::from_pairs(options, []);
        assert_identity_rejection(
            collections,
            Default::default(),
            Default::default(),
            "conflicting collection identity facts",
        );
    }

    fn check(source: &str) -> yom_types::TypeInfo {
        let mut sources = SourceMap::new();
        let id = sources.add_file("holder.yom", source);
        let lexed = lex(sources.file(id).unwrap());
        let parsed = parse(&lexed.tokens);
        let resolved = resolve_module(&parsed.module);
        let checked = check_module(&parsed.module, &resolved.resolution);
        assert!(checked.diagnostics.is_empty());
        checked.info
    }

    #[test]
    fn direct_signature_rejection_preserves_warnings_and_blocks_emission() {
        use yom_mir::{SignatureFacts, SignatureRow};

        let info = check("fn probe(x: int):\n    print(x)\n");
        let symbol = valid_call_module().functions[0].symbol.unwrap();
        let mut rows = SignatureRow::from_checked(&info);
        rows[0].remap(&|_| symbol, &|_| {});
        assert_identity_rejection(
            Default::default(),
            Default::default(),
            SignatureFacts::from_rows(rows.clone()),
            &format!(
                "internal compiler error: invalid MIR: function signature mismatch for symbol {symbol}"
            ),
        );
        let other = check("fn probe(x: bool):\n    print(x)\n");
        let mut conflict = SignatureRow::from_checked(&other);
        conflict[0].remap(&|_| symbol, &|_| {});
        rows.extend(conflict);
        assert_identity_rejection(
            Default::default(),
            Default::default(),
            SignatureFacts::from_rows(rows),
            "conflicting function signature facts",
        );
    }

    #[test]
    fn aggregate_identity_rejection_preserves_warnings_and_blocks_emission() {
        let info = check("struct Holder:\n    value: int\n");
        let symbol = info.struct_by_name("Holder").unwrap().symbol;
        assert_identity_rejection(
            Default::default(),
            yom_mir::AggregateFacts::from_checked(&info),
            Default::default(),
            &format!(
                "internal compiler error: invalid MIR: aggregate identity mismatch for struct symbol {symbol} (`Holder`)"
            ),
        );
        let other = check("struct Holder:\n    value: string\n");
        let mut conflict = yom_mir::AggregateRow::from_checked(&other);
        conflict[0].remap(&|_| symbol, &|_| {});
        conflict.extend(yom_mir::AggregateRow::from_checked(&info));
        assert_identity_rejection(
            Default::default(),
            yom_mir::AggregateFacts::from_rows(conflict),
            Default::default(),
            "conflicting aggregate identity facts",
        );
    }

    fn assert_identity_rejection(
        collections: yom_mir::CollectionFacts,
        aggregates: yom_mir::AggregateFacts,
        signatures: yom_mir::SignatureFacts,
        expected: &str,
    ) {
        let signature = ForeignSignature::signed(&[Primitive::String]).unwrap();
        let package = synthetic_package(target_id(), signature);
        let warning = Diagnostic::warning(DiagnosticCode::new("W0001"), "prior warning");
        let analysis = finish_verified_analysis(
            SourceMap::new(),
            Vec::new(),
            vec![warning.clone()],
            VerificationFacts {
                prepared: &[synthetic_prepared(package)],
                bases: &HashMap::new(),
                identities: crate::modules::MergedIdentities {
                    locals: Default::default(),
                    enum_keys: trusted_result_keys(RESULT_SYMBOL),
                    collections,
                    aggregates,
                    signatures,
                },
                observations: &yom_mir::ObservationFacts::default(),
                frames: Vec::new(),
            },
            &valid_call_module(),
        );
        assert!(analysis.internal);
        assert!(analysis.verified.is_none());
        assert!(analysis.native_inputs.is_empty());
        assert_eq!(analysis.diagnostics.len(), 2);
        assert_eq!(analysis.diagnostics[0], warning);
        let error = &analysis.diagnostics[1];
        assert_eq!(error.code, DiagnosticCode::INVALID_MIR);
        assert_eq!(error.span, None);
        assert_eq!(error.message, expected);
        let temp = TempDir::new("identity-rejection");
        let output = temp.path.join("app");
        let outcome = finish_build(analysis, &output);
        assert!(outcome.internal);
        assert_eq!(outcome.artifact, None);
        assert!(!output.exists());
    }

    #[test]
    fn synthetic_signed_grant_success_is_verified_without_linking() {
        let signature = ForeignSignature::signed(&[Primitive::String]).unwrap();
        let analysis =
            synthetic_analysis(target_id(), signature, trusted_result_keys(RESULT_SYMBOL));
        assert!(
            analysis.diagnostics.is_empty(),
            "synthetic success diagnostics: {:?}",
            analysis.diagnostics
        );
        assert!(!analysis.internal);
        let verified = analysis
            .verified
            .as_ref()
            .expect("synthetic grant verifies");
        assert_eq!(verified.foreign_signature(target_id()), Some(signature));
        assert_eq!(analysis.native_inputs.len(), 1);
        assert_eq!(analysis.native_inputs[0].package, "bytecount");
        // Never link synthetic success: this analysis is dropped here
        // without entering `finish_build`.
    }

    #[test]
    fn operation_mutation_f1_rejected_through_driver_tail() {
        let signature = ForeignSignature::signed(&[Primitive::String]).unwrap();
        assert_rejected_through_driver_tail(
            "span",
            yom_hir::OperationId([2; 32]),
            signature,
            trusted_result_keys(RESULT_SYMBOL),
            "ungranted foreign",
        );
    }

    #[test]
    fn signature_mutation_f2_rejected_through_driver_tail() {
        let signature = ForeignSignature::signed(&[Primitive::String, Primitive::Int]).unwrap();
        assert_rejected_through_driver_tail(
            "signature",
            target_id(),
            signature,
            trusted_result_keys(RESULT_SYMBOL),
            "foreign call expects",
        );
    }

    #[test]
    fn missing_merged_result_key_rejected_through_driver_tail() {
        let signature = ForeignSignature::signed(&[Primitive::String]).unwrap();
        assert_rejected_through_driver_tail(
            "missing-result-key",
            target_id(),
            signature,
            HashMap::new(),
            "foreign call destination",
        );
    }

    #[test]
    fn wrong_merged_result_key_rejected_through_driver_tail() {
        let signature = ForeignSignature::signed(&[Primitive::String]).unwrap();
        assert_rejected_through_driver_tail(
            "wrong-result-key",
            target_id(),
            signature,
            trusted_result_keys(78),
            "foreign call destination",
        );
    }

    fn host_target() -> &'static str {
        if cfg!(windows) {
            "x86_64-pc-windows-msvc"
        } else if cfg!(target_os = "linux") {
            "x86_64-unknown-linux-gnu"
        } else {
            panic!("native package tests support only Windows MSVC and Linux GNU x86_64")
        }
    }

    fn artifact_relative() -> &'static str {
        if cfg!(windows) {
            "lib/x.obj"
        } else {
            "lib/x.o"
        }
    }

    /// Separate descriptor-validation control (never mixed with the
    /// synthetic mutations above): a real schema 2 `bytecount`
    /// package on disk flows through `analyze_path` only. The
    /// placeholder object is not linked or executed.
    #[test]
    fn real_analyze_path_schema2_bytecount_success_without_linking() {
        let root = TempDir::new("real");
        let app_dir = root.path.join("bytecount-app");
        let package_dir = root.path.join("bytecount");
        let artifact_relative = artifact_relative();
        let digest = crate::native::sha256_hex(b"abc");

        write_fixture(&app_dir.join("yom.toml"), APP_MANIFEST.as_bytes());
        write_fixture(&package_dir.join("yom.toml"), NATIVE_MANIFEST.as_bytes());
        write_fixture(&app_dir.join("main.yom"), APP_SOURCE.as_bytes());
        let artifact_path = package_dir.join(artifact_relative);
        write_fixture(&artifact_path, b"abc");

        let mut descriptor = String::new();
        descriptor.push_str("{\n");
        descriptor.push_str("  \"schema\": 2,\n");
        descriptor.push_str("  \"package\": \"bytecount\",\n");
        descriptor.push_str("  \"abi_major\": 1,\n");
        descriptor.push_str(&format!("  \"target\": \"{}\",\n", host_target()));
        descriptor.push_str("  \"artifact\": {\n");
        descriptor.push_str(&format!("    \"path\": \"{artifact_relative}\",\n"));
        descriptor.push_str(&format!("    \"sha256\": \"{digest}\"\n"));
        descriptor.push_str("  },\n");
        descriptor.push_str("  \"exports\": {\n");
        descriptor.push_str("    \"count\": {\n");
        descriptor.push_str("      \"symbol\": \"yni_bytecount_v1_count\",\n");
        descriptor.push_str("      \"profile\": [\"string\"]\n");
        descriptor.push_str("    }\n");
        descriptor.push_str("  }\n");
        descriptor.push_str("}\n");
        write_fixture(&package_dir.join("native.json"), descriptor.as_bytes());

        let analysis = analyze_path(&app_dir.join("main.yom"));
        assert!(
            analysis.diagnostics.is_empty(),
            "real analysis diagnostics: {:?}",
            analysis.diagnostics
        );
        assert!(!analysis.internal);
        assert!(analysis.verified.is_some(), "real analysis must verify");
        assert_eq!(analysis.native_inputs.len(), 1);
        let input = &analysis.native_inputs[0];
        assert_eq!(input.package, "bytecount");
        let expected_path = fs::canonicalize(&artifact_path).expect("path canonicalizes");
        assert_eq!(input.path, expected_path);
        assert_eq!(input.sha256, digest);
        assert_eq!(input.kind, crate::native::NativeArtifactKind::Object);
        assert!(input.system_libraries.is_empty());
        // `root` drops here and removes the temporary fixture tree.
    }
}
