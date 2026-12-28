//! `std.string` conformance tests (ADR-017, P3.29): the bundled
//! `byte_len`, `is_empty` and `concat` helpers run identically
//! through the real catalog import in the reference interpreter and
//! natively, caller inputs stay usable after calls, primitive
//! `string` annotations keep working beside the module qualifier,
//! simultaneous `std.math` + `std.string` imports compose, and
//! negative fixtures report stable codes and spans with no artifact.
//!
//! Interpreter runs use the driver's own `analyze_path` pipeline on
//! the unmodified fixture files, so the verified MIR handed to the
//! interpreter contains the real imported (merged) code; native runs
//! build and execute the same files through `build_file`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use yom_diagnostics::{Diagnostic, Severity};
use yom_mir::{ExecutionOutcome, Interpreter};

use crate::pipeline::{analyze_path, build_file, check_file, test_file};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("fixtures")
        .join("phase-3")
        .join("std_string")
}

fn fixture(name: &str) -> PathBuf {
    fixtures_dir().join(name)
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
            "yom-driver-std-string-{label}-{}-{counter}",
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

/// Runs the unmodified fixture through the driver's real pipeline
/// (bundled catalog loading and merging included) and executes the
/// resulting verified MIR in the reference interpreter.
fn interpreter_stdout(label: &str, source: &Path) -> String {
    let analysis = analyze_path(source);
    assert!(
        !analysis.internal,
        "{label}: analysis must not be internal: {:?}",
        analysis.diagnostics
    );
    assert!(
        analysis
            .diagnostics
            .iter()
            .all(|diagnostic| diagnostic.severity != Severity::Error),
        "{label}: {:?}",
        analysis.diagnostics
    );
    let verified = analysis.verified.expect("verified MIR");
    let result = Interpreter::new().run_main(&verified);
    assert_eq!(
        result.outcome,
        ExecutionOutcome::Exited { code: 0 },
        "{label}: interpreter outcome"
    );
    result.stdout
}

fn span_text<'a>(source: &'a str, diagnostic: &Diagnostic) -> &'a str {
    let span = diagnostic.span.expect("diagnostic span");
    &source[span.start()..span.end()]
}

fn assert_parity(label: &str, fixture_name: &str, expected: &str) {
    let path = fixture(fixture_name);
    let native = run_native(label, &path);
    assert_eq!(native, expected, "{label}: native stdout");
    let interpreted = interpreter_stdout(label, &path);
    assert_eq!(interpreted, expected, "{label}: interpreter stdout");
}

#[test]
fn valid_fixture_exact_output_and_parity() {
    assert_parity("valid", "valid.yom", "2\ntrue\né!\n0\n");
}

#[test]
fn reuse_fixture_exact_output_and_parity() {
    assert_parity(
        "reuse",
        "valid_reuse.yom",
        "héllo😀!\n\
         héllo😀\n\
         !\n\
         10\n\
         1\n\
         false\n\
         0\n\
         true\n\
         true\n\
         !\n\
         héllo😀héllo😀\n\
         20\n\
         héllo😀\n",
    );
}

#[test]
fn annotations_fixture_exact_output_and_parity() {
    assert_parity(
        "annotations",
        "valid_annotations.yom",
        "héllo!\n4\n2\nhéllo\n",
    );
}

#[test]
fn math_and_string_multi_import_parity_and_source_identities() {
    assert_parity(
        "multi",
        "valid_math_and_string.yom",
        "3\n7\n2\né!\n4\ntrue\n9\n",
    );
    let outcome = check_file(&fixture("valid_math_and_string.yom"));
    assert!(!outcome.has_errors(), "{:?}", outcome.diagnostics);
    assert!(!outcome.internal);
    assert_eq!(outcome.sources.len(), 3, "entry plus two bundled sources");
    let names: Vec<String> = outcome
        .sources
        .files()
        .iter()
        .map(|file| file.name().to_owned())
        .collect();
    assert!(names[0].ends_with("valid_math_and_string.yom"), "{names:?}");
    assert_eq!(names[1], "std/math.yom");
    assert_eq!(names[2], "std/string.yom");
    let ids: Vec<_> = outcome
        .sources
        .files()
        .iter()
        .map(|file| file.id())
        .collect();
    assert_ne!(ids[0], ids[1]);
    assert_ne!(ids[1], ids[2]);
    assert_ne!(ids[0], ids[2]);
}

#[test]
fn string_import_loads_separate_source_identity() {
    let outcome = check_file(&fixture("valid.yom"));
    assert!(!outcome.has_errors(), "{:?}", outcome.diagnostics);
    assert!(!outcome.internal);
    assert_eq!(outcome.sources.len(), 2, "entry plus one bundled source");
    assert_eq!(outcome.sources.files()[1].name(), "std/string.yom");
    assert_ne!(
        outcome.sources.files()[0].id(),
        outcome.sources.files()[1].id()
    );
    assert!(
        outcome.sources.files()[0].name().ends_with("valid.yom"),
        "{}",
        outcome.sources.files()[0].name()
    );
}

#[test]
fn user_byte_len_coexists_with_module_export() {
    // The user's own `byte_len` and the qualified `string.byte_len`
    // resolve by identity, on both backends.
    assert_parity("user-byte-len", "user_byte_len.yom", "999\n2\nab\n");
}

#[test]
fn bundled_tests_run_through_the_driver_test_runner() {
    let outcome = test_file(&fixture("test_runner.yom"), None);
    assert!(!outcome.has_errors(), "{:?}", outcome.diagnostics);
    let report = outcome.report.expect("report");
    assert_eq!(report.passed, 2);
    assert_eq!(report.failed, 0);
    assert!(report.all_passed());
}

#[test]
fn negative_fixtures_report_exact_code_span_and_no_artifact() {
    // (fixture, expected code, exact span text)
    let cases: [(&str, &str, &str); 6] = [
        ("wrong_type.yom", "E2005", "7"),
        ("wrong_type_concat.yom", "E2005", "2"),
        ("wrong_type_is_empty.yom", "E2005", "true"),
        ("missing_export.yom", "E2024", "nope"),
        ("unqualified.yom", "E2002", "byte_len"),
        ("bare_qualifier.yom", "E2010", "string"),
    ];
    for (name, code, expected_text) in cases {
        let path = fixture(name);
        let source = fs::read_to_string(&path).expect("fixture source");
        let outcome = check_file(&path);
        assert!(outcome.has_errors(), "{name}: expected an error");
        assert!(!outcome.internal, "{name}: must not be internal");
        assert_eq!(
            outcome.diagnostics.len(),
            1,
            "{name}: {:?}",
            outcome.diagnostics
        );
        let diagnostic = &outcome.diagnostics[0];
        assert_eq!(diagnostic.code.as_str(), code, "{name}");
        assert_eq!(diagnostic.severity, Severity::Error, "{name}");
        assert_eq!(span_text(&source, diagnostic), expected_text, "{name}");
        // The span lives in the entry file (source index 0), never the
        // bundled file.
        assert_eq!(diagnostic.span.expect("span").file().index(), 0, "{name}");

        let temp = TempDir::new("negative");
        let artifact = temp.join(&executable_name("program"));
        let built = build_file(&path, &artifact);
        assert!(built.has_errors(), "{name}: build must fail");
        assert_eq!(built.artifact, None, "{name}");
        assert!(!artifact.exists(), "{name}: no artifact may be produced");
    }
}

#[test]
fn wrong_arg_count_reports_e2010_and_no_artifact() {
    let path = fixture("wrong_arg_count.yom");
    let outcome = check_file(&path);
    assert!(outcome.has_errors(), "{:?}", outcome.diagnostics);
    assert!(!outcome.internal, "must not be internal");
    let codes: Vec<String> = outcome
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str().to_owned())
        .collect();
    assert_eq!(codes, ["E2010"]);

    let temp = TempDir::new("arity");
    let artifact = temp.join(&executable_name("program"));
    let built = build_file(&path, &artifact);
    assert!(built.has_errors(), "build must fail");
    assert_eq!(built.artifact, None);
    assert!(!artifact.exists(), "no artifact may be produced");
}
