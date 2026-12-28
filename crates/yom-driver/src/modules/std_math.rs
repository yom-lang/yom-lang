//! `std.math` clamp conformance tests (ADR-017, P3.27): the
//! unchanged imported fixtures run through `analyze_path` in the
//! interpreter and natively with exact stdout, reversed bounds fail
//! the bundled precondition on both backends at a span inside the
//! actual bundled source file, a wrong-typed argument is `E2005`
//! with no artifact, and the pre-existing `min`/`max` exports are
//! unchanged.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::pipeline::{analyze_path, build_file, check_file};
use yom_diagnostics::Severity;
use yom_mir::{ExecutionOutcome, Interpreter, TrapKind, VerifiedMir};
use yom_source::{SourceMap, SourceSpan};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("fixtures")
        .join("phase-3")
        .join("std_math")
}

fn fixture(name: &str) -> PathBuf {
    fixtures_dir().join(name)
}

/// Analyzes an unchanged imported fixture through the real pipeline
/// and asserts the bundled source kept its own identity: entry file
/// first, `std/math.yom` second, distinct source ids.
fn analyze_fixture(fixture_name: &str) -> (SourceMap, VerifiedMir) {
    let analysis = analyze_path(&fixture(fixture_name));
    assert!(!analysis.internal, "{fixture_name}: internal");
    assert!(
        !analysis
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.severity == Severity::Error),
        "{fixture_name}: {:?}",
        analysis.diagnostics
    );
    assert_eq!(
        analysis.sources.len(),
        2,
        "{fixture_name}: entry plus one bundled source"
    );
    assert_eq!(
        analysis.sources.files()[1].name(),
        "std/math.yom",
        "{fixture_name}: bundled source identity"
    );
    assert_ne!(
        analysis.sources.files()[0].id(),
        analysis.sources.files()[1].id(),
        "{fixture_name}: entry and bundled ids differ"
    );
    let verified = analysis.verified.expect("verified MIR");
    (analysis.sources, verified)
}

struct Interpreted {
    sources: SourceMap,
    stdout: String,
    outcome: ExecutionOutcome,
    trap_span: Option<SourceSpan>,
}

fn interpret(fixture_name: &str) -> Interpreted {
    let (sources, verified) = analyze_fixture(fixture_name);
    let result = Interpreter::new().run_main(&verified);
    let trap_span = match &result.outcome {
        ExecutionOutcome::Trapped { span, .. } => *span,
        _ => None,
    };
    Interpreted {
        sources,
        stdout: result.stdout,
        outcome: result.outcome,
        trap_span,
    }
}

/// Line and column of clamp's `requires low <= high` clause in the
/// actual bundled source file of this analysis, derived from that
/// file's own text.
fn bundled_requires_position(sources: &SourceMap) -> (usize, usize) {
    let bundled_id = sources.files()[1].id();
    let file = sources.file(bundled_id).expect("bundled file");
    for (index, line) in file.text().lines().enumerate() {
        if line.trim() == "requires low <= high" {
            let column = line.find("requires").expect("clause keyword") + 1;
            return (index + 1, column);
        }
    }
    panic!("bundled source has no `requires low <= high` clause");
}

fn span_text_in(sources: &SourceMap, span: SourceSpan) -> String {
    let file = sources.file(span.file()).expect("span file exists");
    file.text()[span.start()..span.end()].to_owned()
}

/// Names a built executable for spawning in tests: Windows
/// `CreateProcess` requires an `.exe` extension.
fn executable_name(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    }
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "yom-std-math-{label}-{}-{counter}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("temp dir creates");
        Self { path }
    }

    fn join(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn build_native(label: &str, source: &Path) -> Output {
    let temp = TempDir::new(label);
    let executable = temp.join(&executable_name("program"));
    let outcome = build_file(source, &executable);
    assert!(
        !outcome.has_errors(),
        "{label}: build failed: {:?}",
        outcome.diagnostics
    );
    assert!(!outcome.internal, "{label}: build must not be internal");
    assert_eq!(
        outcome.artifact.as_deref(),
        Some(executable.as_path()),
        "{label}: artifact"
    );
    Command::new(&executable)
        .output()
        .unwrap_or_else(|error| panic!("{label}: run failed: {error}"))
}

fn run_native(label: &str, source: &Path) -> String {
    let output = build_native(label, source);
    assert_eq!(
        output.status.code(),
        Some(0),
        "{label}: {:?} stderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("utf8 stdout")
}

fn span_text<'a>(source: &'a str, diagnostic: &yom_diagnostics::Diagnostic) -> &'a str {
    let span = diagnostic.span.expect("diagnostic span");
    &source[span.start()..span.end()]
}

const VALID_STDOUT: &str = "0\n5\n10\n3\n";

#[test]
fn three_imports_in_non_catalog_order_preserve_sources_and_ownership() {
    let path = fixture("combined.yom");
    let analysis = analyze_path(&path);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let files = analysis.sources.files();
    assert_eq!(files.len(), 4);
    assert_eq!(files[1].name(), "std/testing.yom");
    assert_eq!(files[2].name(), "std/string.yom");
    assert_eq!(files[3].name(), "std/math.yom");
    let verified = analysis.verified.expect("verified imported program");
    let result = Interpreter::new().run_main(&verified);
    assert_eq!(result.outcome, ExecutionOutcome::Exited { code: 0 });
    assert_eq!(result.stdout, "é!\n2\n0\n");
    assert_eq!(run_native("combined", &path), result.stdout);
}

const EXTREMES_STDOUT: &str = "-9223372036854775808\n9223372036854775807\n0\n0\n";

#[test]
fn valid_fixture_native_output_is_exact() {
    let path = fixture("valid.yom");
    let outcome = check_file(&path);
    assert!(!outcome.has_errors(), "{:?}", outcome.diagnostics);
    assert!(!outcome.internal);
    assert_eq!(outcome.sources.len(), 2, "entry plus one bundled source");
    assert_eq!(outcome.sources.files()[1].name(), "std/math.yom");
    assert_eq!(run_native("valid", &path), VALID_STDOUT);
}

#[test]
fn valid_fixture_interpreter_matches_native() {
    let interpreted = interpret("valid.yom");
    assert_eq!(interpreted.outcome, ExecutionOutcome::Exited { code: 0 });
    assert_eq!(interpreted.trap_span, None);
    assert_eq!(interpreted.stdout, VALID_STDOUT);
}

#[test]
fn extremes_fixture_matches_on_both_backends() {
    assert_eq!(
        run_native("extremes", &fixture("extremes.yom")),
        EXTREMES_STDOUT
    );
    let interpreted = interpret("extremes.yom");
    assert_eq!(interpreted.outcome, ExecutionOutcome::Exited { code: 0 });
    assert_eq!(interpreted.stdout, EXTREMES_STDOUT);
}

#[test]
fn existing_min_max_behavior_is_unchanged() {
    let expected = "3\n-2\n5\n9223372036854775807\n";
    assert_eq!(run_native("min-max", &fixture("min_max.yom")), expected);
    let interpreted = interpret("min_max.yom");
    assert_eq!(interpreted.outcome, ExecutionOutcome::Exited { code: 0 });
    assert_eq!(interpreted.stdout, expected);
}

#[test]
fn reversed_bounds_fail_clamp_precondition_on_both_backends() {
    let path = fixture("reversed.yom");
    let outcome = check_file(&path);
    assert!(
        !outcome.has_errors(),
        "reversed bounds are a runtime contract failure, not a \
         compile-time diagnostic: {:?}",
        outcome.diagnostics
    );

    let interpreted = interpret("reversed.yom");
    assert_eq!(interpreted.stdout, "", "interpreter stdout");
    match interpreted.outcome {
        ExecutionOutcome::Trapped { kind, .. } => {
            assert_eq!(kind, TrapKind::PreconditionFailed);
        }
        other => panic!("expected interpreter precondition trap, got {other:?}"),
    }
    let (line, column) = bundled_requires_position(&interpreted.sources);
    let span = interpreted.trap_span.expect("trap span");
    let bundled_id = interpreted.sources.files()[1].id();
    let entry_id = interpreted.sources.files()[0].id();
    assert_eq!(
        span.file(),
        bundled_id,
        "trap span lives in the actual bundled source file"
    );
    assert_ne!(span.file(), entry_id, "trap span is not in the entry file");
    assert_eq!(
        span_text_in(&interpreted.sources, span),
        "requires low <= high",
        "trap span is the clamp precondition clause in the bundled file"
    );
    let bundled_file = interpreted
        .sources
        .file(span.file())
        .expect("bundled span file");
    let position = bundled_file.line_column(span.start());
    assert_eq!(
        (position.line, position.column),
        (line, column),
        "interpreter trap position within the bundled file"
    );

    let output = build_native("reversed", &path);
    assert!(!output.status.success(), "native run must abort");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "",
        "nothing is printed before the precondition trap"
    );
    let expected_line = format!(
        "fatal error: precondition failed in function `std.math.clamp` \
         at line {line}, column {column}"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    let first_line = stderr.lines().next().unwrap_or("");
    assert_eq!(first_line, expected_line, "native fatal line");
}

#[test]
fn wrong_argument_type_is_e2005_with_no_artifact() {
    let path = fixture("wrong_arg_type.yom");
    let source = fs::read_to_string(&path).expect("fixture source");
    let outcome = check_file(&path);
    assert!(outcome.has_errors(), "expected an error");
    assert!(!outcome.internal, "must not be internal");
    assert_eq!(outcome.diagnostics.len(), 1, "{:?}", outcome.diagnostics);
    let diagnostic = &outcome.diagnostics[0];
    assert_eq!(diagnostic.code.as_str(), "E2005");
    assert_eq!(diagnostic.severity, Severity::Error);
    assert_eq!(span_text(&source, diagnostic), "\"a\"");
    assert_eq!(diagnostic.span.expect("span").file().index(), 0);

    let temp = TempDir::new("wrong-type");
    let artifact = temp.join(&executable_name("program"));
    let built = build_file(&path, &artifact);
    assert!(built.has_errors(), "build must fail");
    assert_eq!(built.artifact, None);
    assert!(!artifact.exists(), "no artifact may be produced");
}
