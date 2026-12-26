//! Compilation pipeline orchestration for the driver.

use std::path::Path;

use yom_codegen::EntryPoint;
use yom_diagnostics::{Diagnostic, DiagnosticCode};
use yom_hir::lower_module as lower_hir;
use yom_lexer::lex;
use yom_mir::{VerifiedMir, lower_module as lower_mir, verify_module};
use yom_ownership::validate_module as validate_ownership;
use yom_parser::parse;
use yom_resolve::resolve_module;
use yom_source::{SourceId, SourceMap};
use yom_types::check_module;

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

impl CheckOutcome {
    /// Returns whether any diagnostic was reported.
    pub fn has_errors(&self) -> bool {
        !self.diagnostics.is_empty()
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
    /// Returns whether any diagnostic was reported.
    pub fn has_errors(&self) -> bool {
        !self.diagnostics.is_empty()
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
    /// Returns whether any diagnostics were reported.
    pub fn has_errors(&self) -> bool {
        !self.diagnostics.is_empty()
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
}

pub(crate) fn analyze_path(path: &Path) -> Analysis {
    let mut sources = SourceMap::new();
    match sources.load_file(path) {
        Ok(id) => analyze_loaded(sources, id),
        Err(error) => Analysis {
            sources,
            verified: None,
            diagnostics: vec![Diagnostic::from_source_error(&error)],
            internal: false,
        },
    }
}

fn analyze_loaded(sources: SourceMap, id: SourceId) -> Analysis {
    let Some(file) = sources.file(id) else {
        return Analysis {
            sources,
            verified: None,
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
            diagnostics: lexed.diagnostics,
            internal: false,
        };
    }
    let parsed = parse(&lexed.tokens);
    if parsed.has_errors() {
        return Analysis {
            sources,
            verified: None,
            diagnostics: parsed.diagnostics,
            internal: false,
        };
    }
    let resolved = resolve_module(&parsed.module);
    if resolved.has_errors() {
        return Analysis {
            sources,
            verified: None,
            diagnostics: resolved.diagnostics,
            internal: false,
        };
    }
    let checked = check_module(&parsed.module, &resolved.resolution);
    if checked.has_errors() {
        return Analysis {
            sources,
            verified: None,
            diagnostics: checked.diagnostics,
            internal: false,
        };
    }
    let hir = match lower_hir(&parsed.module, &resolved.resolution, &checked.info) {
        Ok(hir) => hir,
        Err(error) => {
            return Analysis {
                sources,
                verified: None,
                diagnostics: vec![*error],
                internal: true,
            };
        }
    };
    let mir = match lower_mir(&hir) {
        Ok(mir) => mir,
        Err(error) => {
            return Analysis {
                sources,
                verified: None,
                diagnostics: vec![*error],
                internal: true,
            };
        }
    };
    let ownership_diagnostics = validate_ownership(&mir);
    if !ownership_diagnostics.is_empty() {
        return Analysis {
            sources,
            verified: None,
            diagnostics: ownership_diagnostics,
            internal: false,
        };
    }
    match verify_module(&mir) {
        Ok(verified) => Analysis {
            sources,
            verified: Some(verified),
            diagnostics: Vec::new(),
            internal: false,
        },
        Err(diagnostics) => Analysis {
            sources,
            verified: None,
            diagnostics,
            internal: true,
        },
    }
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
    let analysis = analyze_path(path);
    if !analysis.diagnostics.is_empty() {
        return BuildOutcome {
            diagnostics: analysis.diagnostics,
            sources: analysis.sources,
            internal: analysis.internal,
            artifact: None,
        };
    }
    let Some(verified) = analysis.verified.as_ref() else {
        return BuildOutcome {
            diagnostics: vec![internal_diagnostic("pipeline produced no verified MIR")],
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
        return BuildOutcome {
            diagnostics: vec![Diagnostic::error(
                DiagnosticCode::MISSING_ENTRY_POINT,
                "missing entry point: function `main` was not found",
            )],
            sources: analysis.sources,
            internal: false,
            artifact: None,
        };
    }
    match crate::linker::link_entry(&analysis.sources, verified, EntryPoint::Main, output) {
        Ok(()) => BuildOutcome {
            diagnostics: Vec::new(),
            sources: analysis.sources,
            internal: false,
            artifact: Some(output.to_path_buf()),
        },
        Err(diagnostic) => BuildOutcome {
            diagnostics: vec![*diagnostic],
            sources: analysis.sources,
            internal: true,
            artifact: None,
        },
    }
}

/// Runs the built-in test runner for `path`, applying an optional substring
/// filter to test names. Each selected test is compiled into an isolated
/// subprocess and executed in source order.
pub fn test_file(path: &Path, filter: Option<&str>) -> TestRunOutcome {
    let analysis = analyze_path(path);
    if !analysis.diagnostics.is_empty() {
        return TestRunOutcome {
            diagnostics: analysis.diagnostics,
            sources: analysis.sources,
            internal: analysis.internal,
            report: None,
        };
    }
    let Some(verified) = analysis.verified.as_ref() else {
        return TestRunOutcome {
            diagnostics: vec![internal_diagnostic("pipeline produced no verified MIR")],
            sources: analysis.sources,
            internal: true,
            report: None,
        };
    };
    match crate::test_runner::run_tests(&analysis.sources, verified, filter) {
        Ok(report) => TestRunOutcome {
            diagnostics: Vec::new(),
            sources: analysis.sources,
            internal: false,
            report: Some(report),
        },
        Err(diagnostic) => TestRunOutcome {
            diagnostics: vec![*diagnostic],
            sources: analysis.sources,
            internal: true,
            report: None,
        },
    }
}

pub(crate) fn internal_diagnostic(message: impl Into<String>) -> Diagnostic {
    Diagnostic::error(
        DiagnosticCode::CODEGEN_ERROR,
        format!("internal compiler error: {}", message.into()),
    )
}
