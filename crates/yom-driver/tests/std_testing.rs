//! Bundled `std.testing` driver tests (ADR-017, P3.28; caller
//! locations and actual/expected values under ADR-027, P3.40): both
//! integer helpers pass in the native test runner and in `main`,
//! fail as ordinary test failures at the caller location with the
//! actual/expected detail (native test report and direct native
//! run), compose with `std.math` in one file, and reject wrong
//! arity with `E2010`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use yom_diagnostics::{Diagnostic, Severity};
use yom_driver::{build_file, check_file, test_file};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("fixtures")
        .join("phase-3")
        .join("std_testing")
}

fn fixture(name: &str) -> PathBuf {
    fixtures_dir().join(name)
}

/// 1-based line/column of `needle` (a qualified assertion call) in
/// `source`. The fixtures are ASCII, so byte and character columns
/// agree; the column is the call's first character.
fn call_position(source: &str, needle: &str) -> (usize, usize) {
    let start = source
        .find(needle)
        .unwrap_or_else(|| panic!("{needle:?} in fixture source"));
    let line = source[..start].matches('\n').count() + 1;
    let line_start = source[..start].rfind('\n').map_or(0, |index| index + 1);
    (line, start - line_start + 1)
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
            "yom-driver-std-testing-{label}-{}-{counter}",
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

fn build_native_output(label: &str, source: &Path) -> Output {
    let temp = TempDir::new(label);
    let executable = temp.join(&executable_name("program"));
    let outcome = build_file(source, &executable);
    assert!(
        !outcome.has_errors(),
        "{label}: build failed: {:?}",
        outcome.diagnostics
    );
    assert!(!outcome.internal, "{label}: build must not be internal");
    assert_eq!(outcome.artifact.as_deref(), Some(executable.as_path()));
    Command::new(&executable)
        .output()
        .unwrap_or_else(|error| panic!("{label}: run failed: {error}"))
}

fn run_native(label: &str, source: &Path) -> String {
    let output = build_native_output(label, source);
    assert_eq!(
        output.status.code(),
        Some(0),
        "{label}: {:?}",
        output.status
    );
    String::from_utf8(output.stdout).expect("utf8 stdout")
}

fn span_text<'a>(source: &'a str, diagnostic: &Diagnostic) -> &'a str {
    let span = diagnostic.span.expect("diagnostic span");
    &source[span.start()..span.end()]
}

#[test]
fn valid_fixture_passes_one_test_with_separate_source_identity() {
    let path = fixture("valid.yom");
    let outcome = check_file(&path);
    assert!(!outcome.has_errors(), "{:?}", outcome.diagnostics);
    assert!(!outcome.internal);
    assert_eq!(outcome.sources.len(), 2, "entry plus one bundled source");
    assert_eq!(outcome.sources.files()[1].name(), "std/testing.yom");
    assert_ne!(
        outcome.sources.files()[0].id(),
        outcome.sources.files()[1].id()
    );

    let outcome = test_file(&path, None);
    assert!(!outcome.has_errors(), "{:?}", outcome.diagnostics);
    let report = outcome.report.expect("report");
    assert_eq!(report.passed, 1);
    assert_eq!(report.failed, 0);
    assert!(report.all_passed());
    assert_eq!(report.tests.len(), 1);
    assert_eq!(report.tests[0].name, "integer assertions pass");
    assert!(report.tests[0].passed);
    assert_eq!(report.tests[0].message, None);
}

#[test]
fn multi_import_of_math_and_testing_passes_natively() {
    let path = fixture("valid_multi_import.yom");
    let outcome = check_file(&path);
    assert!(!outcome.has_errors(), "{:?}", outcome.diagnostics);
    assert_eq!(outcome.sources.len(), 3, "entry plus math plus testing");
    assert_eq!(outcome.sources.files()[1].name(), "std/math.yom");
    assert_eq!(outcome.sources.files()[2].name(), "std/testing.yom");

    let outcome = test_file(&path, None);
    assert!(!outcome.has_errors(), "{:?}", outcome.diagnostics);
    let report = outcome.report.expect("report");
    assert_eq!(report.passed, 1);
    assert_eq!(report.failed, 0);
    assert_eq!(report.tests[0].name, "math and testing compose");

    // Ordinary `main` execution (native backend) composes both modules.
    assert_eq!(run_native("multi", &path), "4\n");
}

#[test]
fn failing_helpers_report_the_caller_location_and_values() {
    let cases = [
        (
            "failing_eq.yom",
            "equal assertion fails",
            "testing.assert_eq_int(3, 4)",
            "actual 3, expected 4",
        ),
        (
            "failing_ne.yom",
            "not-equal assertion fails",
            "testing.assert_ne_int(3, 3)",
            "actual 3, expected different from 3",
        ),
        (
            "failing_extremes.yom",
            "extreme assertion fails",
            "testing.assert_eq_int(-9223372036854775808, 9223372036854775807)",
            "actual -9223372036854775808, expected 9223372036854775807",
        ),
    ];
    for (name, test_name, needle, detail) in cases {
        let source = fs::read_to_string(fixture(name)).expect("fixture source");
        let (line, column) = call_position(&source, needle);
        let outcome = test_file(&fixture(name), None);
        assert!(!outcome.has_errors(), "{name}: {:?}", outcome.diagnostics);
        let report = outcome.report.expect("report");
        assert_eq!(report.passed, 0, "{name}");
        assert_eq!(report.failed, 1, "{name}");
        assert_eq!(report.tests.len(), 1, "{name}");
        assert_eq!(report.tests[0].name, test_name, "{name}");
        assert!(!report.tests[0].passed, "{name}");
        let message = report.tests[0].message.as_deref().expect("message");
        let expected =
            format!("fatal error: assertion failed at line {line}, column {column}: {detail}");
        assert_eq!(message, expected, "{name}");
    }
}

#[test]
fn failing_helper_native_run_prints_detail_then_traps_at_the_caller() {
    // Direct native run (no test runner): the detail line goes to
    // stdout exactly as the interpreter emits it, and the fatal
    // stderr line carries the caller line/column without the detail
    // suffix the test runner appends. A direct executable needs an
    // entry point, so write a tiny main that makes the failing call.
    let temp = TempDir::new("failing-main");
    let source = "import std.testing\n\nfn main():\n    testing.assert_eq_int(3, 4)\n";
    let path = temp.join("failing_main.yom");
    fs::write(&path, source).expect("source writes");
    let (line, column) = call_position(source, "testing.assert_eq_int(3, 4)");
    let output = build_native_output("failing-eq", &path);
    assert!(!output.status.success(), "native run must fail");
    assert_eq!(
        String::from_utf8(output.stdout).expect("utf8 stdout"),
        "testing assertion failed: actual 3, expected 4\n"
    );
    let stderr = String::from_utf8(output.stderr).expect("utf8 stderr");
    let expected = format!("fatal error: assertion failed at line {line}, column {column}");
    assert_eq!(stderr.lines().next(), Some(expected.as_str()), "{stderr}");
}

#[test]
fn wrong_arity_is_e2010_with_entry_span_and_no_artifact() {
    let path = fixture("wrong_arity.yom");
    let source = fs::read_to_string(&path).expect("fixture source");
    let outcome = check_file(&path);
    assert!(outcome.has_errors(), "expected an error");
    assert!(!outcome.internal);
    assert_eq!(outcome.diagnostics.len(), 1, "{:?}", outcome.diagnostics);
    let diagnostic = &outcome.diagnostics[0];
    assert_eq!(diagnostic.code.as_str(), "E2010");
    assert_eq!(diagnostic.severity, Severity::Error);
    assert!(
        span_text(&source, diagnostic).contains("assert_eq_int(3)"),
        "{:?}",
        span_text(&source, diagnostic)
    );
    assert_eq!(diagnostic.span.expect("span").file().index(), 0);

    let temp = TempDir::new("wrong-arity");
    let artifact = temp.join(&executable_name("program"));
    let built = build_file(&path, &artifact);
    assert!(built.has_errors(), "build must fail");
    assert_eq!(built.artifact, None);
    assert!(!artifact.exists(), "no artifact may be produced");
}
