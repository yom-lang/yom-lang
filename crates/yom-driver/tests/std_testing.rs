//! Bundled `std.testing` driver tests (ADR-017, P3.28): both integer
//! helpers pass in the native test runner and in `main`, fail as
//! ordinary test failures at the bundled `assert` location, compose
//! with `std.math` in one file, and reject wrong arity with `E2010`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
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

/// 1-based line of `needle` inside the bundled `std/testing.yom`.
fn testing_assert_line(needle: &str) -> usize {
    let source = fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("stdlib")
            .join("std")
            .join("testing.yom"),
    )
    .expect("bundled testing source");
    source
        .lines()
        .position(|line| line.contains(needle))
        .unwrap_or_else(|| panic!("{needle:?} in bundled testing source"))
        + 1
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

fn run_native(label: &str, source: &Path) -> String {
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
    let output = Command::new(&executable)
        .output()
        .unwrap_or_else(|error| panic!("{label}: run failed: {error}"));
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
fn failing_helpers_report_the_bundled_assertion_location() {
    let cases = [
        (
            "failing_eq.yom",
            "equal assertion fails",
            "assert actual == expected",
        ),
        (
            "failing_ne.yom",
            "not-equal assertion fails",
            "assert actual != expected",
        ),
    ];
    for (name, test_name, needle) in cases {
        let outcome = test_file(&fixture(name), None);
        assert!(!outcome.has_errors(), "{name}: {:?}", outcome.diagnostics);
        let report = outcome.report.expect("report");
        assert_eq!(report.passed, 0, "{name}");
        assert_eq!(report.failed, 1, "{name}");
        assert_eq!(report.tests.len(), 1, "{name}");
        assert_eq!(report.tests[0].name, test_name, "{name}");
        assert!(!report.tests[0].passed, "{name}");
        let message = report.tests[0].message.as_deref().expect("message");
        let expected = format!(
            "fatal error: assertion failed at line {}, column 5",
            testing_assert_line(needle)
        );
        assert_eq!(message, expected, "{name}");
    }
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
