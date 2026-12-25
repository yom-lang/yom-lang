//! Driver integration tests: check/build/run/link and the built-in test runner.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use yom_diagnostics::DiagnosticCode;
use yom_driver::{build_file, check_file, test_file};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("fixtures")
        .join("phase-1")
}

fn fixture(relative: &str) -> PathBuf {
    fixtures_dir().join(relative)
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "yom-driver-{label}-{}-{counter}",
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

fn write_source(dir: &TempDir, name: &str, source: &str) -> PathBuf {
    let path = dir.join(name);
    fs::write(&path, source).expect("source writes");
    path
}

fn diagnostic_codes(diagnostics: &[yom_diagnostics::Diagnostic]) -> Vec<String> {
    diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str().to_owned())
        .collect()
}

#[test]
fn valid_fixtures_check_cleanly() {
    for relative in [
        "valid/arith_control.yom",
        "valid/factorial.yom",
        "valid/hello.yom",
        "valid/print_builtins.yom",
        "valid/tests.yom",
    ] {
        let outcome = check_file(&fixture(relative));
        assert!(
            !outcome.has_errors(),
            "{relative} should check cleanly: {:?}",
            outcome.diagnostics
        );
        assert!(!outcome.internal);
    }
    for relative in ["invalid/div_zero.yom", "invalid/overflow_runtime.yom"] {
        let outcome = check_file(&fixture(relative));
        assert!(
            !outcome.has_errors(),
            "{relative} is type-correct: {:?}",
            outcome.diagnostics
        );
    }
}

#[test]
fn invalid_fixtures_report_expected_stage_codes() {
    let expectations = [
        ("invalid/type_mismatch.yom", DiagnosticCode::TYPE_MISMATCH),
        (
            "invalid/immutable_assign.yom",
            DiagnosticCode::IMMUTABLE_ASSIGNMENT,
        ),
        ("invalid/undefined_name.yom", DiagnosticCode::UNDEFINED_NAME),
        ("invalid/duplicate_name.yom", DiagnosticCode::DUPLICATE_NAME),
        (
            "invalid/overflow_literal.yom",
            DiagnosticCode::LITERAL_OUT_OF_RANGE,
        ),
        ("invalid/missing_return.yom", DiagnosticCode::MISSING_RETURN),
        (
            "invalid/member_index.yom",
            DiagnosticCode::INVALID_OPERATION,
        ),
    ];
    for (relative, code) in expectations {
        let outcome = check_file(&fixture(relative));
        assert!(outcome.has_errors(), "{relative} must fail");
        let codes = diagnostic_codes(&outcome.diagnostics);
        assert!(
            codes.contains(&code.as_str().to_owned()),
            "{relative} expected {} in {codes:?}",
            code.as_str()
        );
        assert!(!outcome.internal);
    }
}

#[test]
fn source_loading_errors_are_spanless_user_diagnostics() {
    let outcome = check_file(Path::new("definitely-missing-yom-file.yom"));
    assert!(outcome.has_errors());
    assert!(!outcome.internal);
    assert_eq!(
        outcome.diagnostics[0].code,
        DiagnosticCode::SOURCE_NOT_FOUND
    );
    assert!(outcome.diagnostics[0].span.is_none());
}

#[test]
fn deeply_nested_source_reports_nesting_limit_without_crashing() {
    let temp = TempDir::new("deep");
    let source = write_source(
        &temp,
        "deep.yom",
        &format!(
            "fn main():\n    let x = {}1{}\n",
            "(".repeat(1000),
            ")".repeat(1000)
        ),
    );
    let outcome = check_file(&source);
    assert!(outcome.has_errors());
    assert!(!outcome.internal);
    assert_eq!(
        outcome.diagnostics[0].code,
        DiagnosticCode::NESTING_TOO_DEEP
    );
    let message = &outcome.diagnostics[0].message;
    assert!(message.contains("nesting"), "{message}");
}

#[test]
fn syntax_errors_stop_before_semantic_stages() {
    let temp = TempDir::new("syntax");
    let source = write_source(&temp, "bad.yom", "fn main():\n    let x = 1 +\n");
    let outcome = check_file(&source);
    assert!(outcome.has_errors());
    assert!(!outcome.internal);
    assert!(
        outcome
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::EXPECTED_EXPRESSION)
    );
}

#[test]
fn builds_and_executes_hello_with_runtime_output() {
    let temp = TempDir::new("hello");
    let output = temp.join("nested").join("hello-bin");
    let outcome = build_file(&fixture("valid/hello.yom"), &output);
    assert!(
        !outcome.has_errors(),
        "build failed: {:?}",
        outcome.diagnostics
    );
    assert!(!outcome.internal);
    assert_eq!(outcome.artifact.as_deref(), Some(output.as_path()));
    assert!(output.is_file());

    let run = Command::new(&output).output().expect("run hello binary");
    assert!(run.status.success());
    assert_eq!(String::from_utf8_lossy(&run.stdout), "Yom\nYom\nYom\n");
    assert!(run.stderr.is_empty());
}

#[test]
fn builds_and_executes_factorial_and_print_builtins() {
    let temp = TempDir::new("factorial");
    let output = temp.join("factorial");
    let outcome = build_file(&fixture("valid/factorial.yom"), &output);
    assert!(
        !outcome.has_errors(),
        "build failed: {:?}",
        outcome.diagnostics
    );
    let run = Command::new(&output).output().expect("run factorial");
    assert!(run.status.success());
    assert_eq!(String::from_utf8_lossy(&run.stdout), "120\n");

    let output = temp.join("print-builtins");
    let outcome = build_file(&fixture("valid/print_builtins.yom"), &output);
    assert!(
        !outcome.has_errors(),
        "build failed: {:?}",
        outcome.diagnostics
    );
    let run = Command::new(&output).output().expect("run print fixture");
    assert!(run.status.success());
    assert_eq!(
        String::from_utf8_lossy(&run.stdout),
        "text\ntrue\nfalse\n42\n-7\n-128\n18446744073709551615\n1.5\n"
    );
}

#[test]
fn builds_and_runs_control_flow_program() {
    let temp = TempDir::new("control");
    let output = temp.join("control");
    let outcome = build_file(&fixture("valid/arith_control.yom"), &output);
    assert!(
        !outcome.has_errors(),
        "build failed: {:?}",
        outcome.diagnostics
    );
    let run = Command::new(&output).output().expect("run control binary");
    assert!(run.status.success());
    assert!(run.stdout.is_empty());
}

#[test]
fn native_main_exit_code_is_preserved() {
    let temp = TempDir::new("exit");
    let source = write_source(&temp, "exit.yom", "fn main() -> int:\n    return 7\n");
    let output = temp.join("exit");
    let outcome = build_file(&source, &output);
    assert!(!outcome.has_errors(), "{:?}", outcome.diagnostics);
    let status = Command::new(&output).status().expect("run exit binary");
    assert_eq!(status.code(), Some(7));
}

#[test]
fn build_without_main_reports_missing_entry_point_as_user_error() {
    let temp = TempDir::new("missing-main");
    let source = write_source(&temp, "library.yom", "fn helper() -> int:\n    return 1\n");
    let checked = check_file(&source);
    assert!(
        !checked.has_errors(),
        "check accepts modules without main: {:?}",
        checked.diagnostics
    );
    assert!(!checked.internal);

    let output = temp.join("should-not-exist");
    let outcome = build_file(&source, &output);
    assert!(outcome.has_errors());
    assert!(!outcome.internal);
    assert!(outcome.artifact.is_none());
    assert!(!output.exists());
    assert_eq!(outcome.diagnostics.len(), 1);
    assert_eq!(
        outcome.diagnostics[0].code,
        DiagnosticCode::MISSING_ENTRY_POINT
    );
    let message = &outcome.diagnostics[0].message;
    assert!(message.contains("missing entry point"), "{message}");
    assert!(message.contains("`main`"), "{message}");
    assert!(!message.contains("internal compiler error"), "{message}");
}

#[test]
fn failed_compilation_does_not_create_output() {
    let temp = TempDir::new("failed");
    let output = temp.join("should-not-exist");
    let outcome = build_file(&fixture("invalid/type_mismatch.yom"), &output);
    assert!(outcome.has_errors());
    assert!(!outcome.internal);
    assert!(outcome.artifact.is_none());
    assert!(!output.exists());
}

#[test]
fn runtime_traps_abort_with_diagnostics_and_flush_output() {
    let temp = TempDir::new("traps");
    let output = temp.join("div-zero");
    let outcome = build_file(&fixture("invalid/div_zero.yom"), &output);
    assert!(!outcome.has_errors(), "{:?}", outcome.diagnostics);
    let run = Command::new(&output).output().expect("run div-zero binary");
    assert!(!run.status.success());
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(stderr.contains("fatal error: division by zero"), "{stderr}");

    let output = temp.join("overflow");
    let outcome = build_file(&fixture("invalid/overflow_runtime.yom"), &output);
    assert!(!outcome.has_errors(), "{:?}", outcome.diagnostics);
    let run = Command::new(&output).output().expect("run overflow binary");
    assert!(!run.status.success());
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(stderr.contains("fatal error: integer overflow"), "{stderr}");

    let source = write_source(
        &temp,
        "assert.yom",
        "fn main():\n    print(\"before\")\n    assert false\n    print(\"after\")\n",
    );
    let output = temp.join("assert");
    let outcome = build_file(&source, &output);
    assert!(!outcome.has_errors(), "{:?}", outcome.diagnostics);
    let run = Command::new(&output).output().expect("run assert binary");
    assert!(!run.status.success());
    assert_eq!(String::from_utf8_lossy(&run.stdout), "before\n");
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(stderr.contains("fatal error: assertion failed"), "{stderr}");
}

#[test]
fn built_in_test_runner_discovers_isolates_and_reports_tests() {
    let outcome = test_file(&fixture("valid/tests.yom"), None);
    assert!(!outcome.has_errors(), "{:?}", outcome.diagnostics);
    assert!(!outcome.internal);
    let report = outcome.report.expect("report");
    assert_eq!(report.passed, 3);
    assert_eq!(report.failed, 1);
    let names: Vec<&str> = report.tests.iter().map(|test| test.name.as_str()).collect();
    assert_eq!(
        names,
        vec!["adds", "fails intentionally", "still runs", "loop"]
    );
    assert!(report.tests[0].passed);
    assert!(!report.tests[1].passed);
    let message = report.tests[1].message.as_deref().unwrap_or("");
    assert!(message.contains("assertion failed"), "{message}");
    assert!(message.contains("line 8"), "{message}");
    assert!(report.tests[2].passed);
    assert!(report.tests[3].passed);
    assert_eq!(report.tests[0].index, 0);
    assert_eq!(report.tests[3].index, 3);
}

#[test]
fn test_runner_supports_filters_and_empty_runs() {
    let filtered = test_file(&fixture("valid/tests.yom"), Some("still"));
    assert!(!filtered.has_errors(), "{:?}", filtered.diagnostics);
    let report = filtered.report.expect("report");
    assert_eq!(report.tests.len(), 1);
    assert_eq!(report.tests[0].name, "still runs");
    assert_eq!(report.passed, 1);
    assert_eq!(report.failed, 0);

    let no_match = test_file(&fixture("valid/tests.yom"), Some("does-not-exist"));
    let report = no_match.report.expect("report");
    assert!(report.tests.is_empty());
    assert_eq!(report.passed, 0);
    assert_eq!(report.failed, 0);

    let hello = test_file(&fixture("valid/hello.yom"), None);
    let report = hello.report.expect("report");
    assert_eq!(report.tests.len(), 1);
    assert_eq!(report.tests[0].name, "addition");
    assert_eq!(report.passed, 1);

    let none = test_file(&fixture("valid/factorial.yom"), None);
    let report = none.report.expect("report");
    assert!(report.tests.is_empty());

    let broken = test_file(&fixture("invalid/type_mismatch.yom"), None);
    assert!(broken.has_errors());
    assert!(broken.report.is_none());
    assert!(!broken.internal);
}

#[test]
fn runner_continues_after_a_failing_trap_test() {
    let temp = TempDir::new("trap-order");
    let source = write_source(
        &temp,
        "tests.yom",
        concat!(
            "test \"first fails\":\n",
            "    assert false\n",
            "test \"second passes\":\n",
            "    assert true\n",
            "test \"third fails\":\n",
            "    assert 1 == 2\n",
        ),
    );
    let outcome = test_file(&source, None);
    assert!(!outcome.has_errors(), "{:?}", outcome.diagnostics);
    let report = outcome.report.expect("report");
    assert_eq!(report.passed, 1);
    assert_eq!(report.failed, 2);
    let states: Vec<bool> = report.tests.iter().map(|test| test.passed).collect();
    assert_eq!(states, vec![false, true, false]);
}
