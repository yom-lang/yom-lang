//! P3.14 driver tests: abort behavior at resource boundaries (ADR-024).
//!
//! A trap is a terminal abort on both backends, not an unwind: stdout
//! emitted before the failing check is preserved exactly, and the trap
//! category and source position agree between the interpreter (trap
//! kind and span reported to the host) and the native binary (run as a
//! subprocess: exact stdout and fatal line). No cleanup runs after the
//! trap point: live owners do not close, a trapping destruction hook
//! is not retried, an outer owner behind it does not close, and caller
//! continuation does not run. The native host termination status is
//! deliberately never compared. Each fixture also runs a passing
//! control (one mutated line) proving the same owners close exactly
//! once on the normal path.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use yom_diagnostics::Severity;
use yom_driver::build_file;
use yom_hir::lower_module as lower_hir;
use yom_lexer::lex;
use yom_mir::{ExecutionOutcome, Interpreter, TrapKind, VerifiedMir, lower_module, verify_module};
use yom_ownership::{validate_module, validate_result_handling};
use yom_parser::parse;
use yom_resolve::resolve_module;
use yom_source::SourceMap;
use yom_types::check_module;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("fixtures")
        .join("phase-3")
        .join("resource-abort")
}

fn fixture_source(fixture: &str) -> String {
    fs::read_to_string(fixtures_dir().join(fixture)).expect("fixture readable")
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
            "yom-resource-abort-{label}-{}-{counter}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("temp dir creates");
        Self { path }
    }

    fn write(&self, name: &str, source: &str) -> PathBuf {
        let path = self.path.join(name);
        fs::write(&path, source).expect("source writes");
        path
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

fn verified_module(source: &str) -> (SourceMap, VerifiedMir) {
    let mut sources = SourceMap::new();
    let id = sources.add_file("resource_abort.yom", source);
    let file = sources.file(id).expect("file").clone();
    let lexed = lex(&file);
    assert!(lexed.diagnostics.is_empty(), "{:?}", lexed.diagnostics);
    let parsed = parse(&lexed.tokens);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let resolved = resolve_module(&parsed.module);
    assert!(
        !resolved
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.severity == Severity::Error),
        "{:?}",
        resolved.diagnostics
    );
    let checked = check_module(&parsed.module, &resolved.resolution);
    assert!(
        !checked
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.severity == Severity::Error),
        "{:?}",
        checked.diagnostics
    );
    let hir = lower_hir(&parsed.module, &resolved.resolution, &checked.info).expect("HIR lowers");
    let mir = lower_module(&hir).expect("MIR lowers");
    let ownership = validate_module(&mir);
    assert!(ownership.is_empty(), "ownership: {ownership:?}");
    let handling = validate_result_handling(&mir);
    assert!(handling.is_empty(), "result handling: {handling:?}");
    let verified = verify_module(&mir).expect("MIR verifies");
    (sources, verified)
}

fn line_column_at(source: &str, offset: usize) -> (usize, usize) {
    let before = &source[..offset];
    let line = before.matches('\n').count() + 1;
    let column = offset - before.rfind('\n').map_or(0, |newline| newline + 1) + 1;
    (line, column)
}

fn position_of(source: &str, needle: &str) -> (usize, usize) {
    let offset = source.find(needle).expect("trap site present in fixture");
    line_column_at(source, offset)
}

fn first_line(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .lines()
        .next()
        .unwrap_or("")
        .to_owned()
}

/// Asserts a normal (passing-control) run identically on both
/// backends: exit code 0, exactly `expected_stdout`, no stderr.
fn run_success_source(label: &str, source: &str, expected_stdout: &str) {
    let temp = TempDir::new(label);
    let path = temp.write("program.yom", source);
    let (_sources, verified) = verified_module(source);
    let interpreted = Interpreter::new().run_main(&verified);
    assert_eq!(
        interpreted.outcome,
        ExecutionOutcome::Exited { code: 0 },
        "{label}: interpreter outcome"
    );
    assert_eq!(
        interpreted.stdout, expected_stdout,
        "{label}: interpreter stdout"
    );
    let executable = temp.join(&executable_name("program-bin"));
    let outcome = build_file(&path, &executable);
    assert!(
        !outcome.has_errors(),
        "{label}: build failed: {:?}",
        outcome.diagnostics
    );
    let native = Command::new(&executable).output().expect("binary runs");
    assert_eq!(native.status.code(), Some(0), "{label}: native exit status");
    assert_eq!(
        String::from_utf8_lossy(&native.stdout),
        expected_stdout,
        "{label}: native stdout"
    );
    assert!(
        native.stderr.is_empty(),
        "{label}: native stderr: {}",
        String::from_utf8_lossy(&native.stderr)
    );
}

/// Asserts the abort boundary for one fixture on both backends: the
/// interpreter traps with `expected_kind` at the span whose text is
/// exactly `expected_span_text` (at the position that text occupies in
/// the fixture), and the native subprocess aborts after exactly
/// `expected_stdout` with the matching fatal line. Only failure of
/// the native status is compared; the host termination signal or
/// status after `abort()` is platform-dependent and not conformance.
fn assert_fixture_trap(
    fixture: &str,
    expected_kind: TrapKind,
    expected_stdout: &str,
    expected_span_text: &str,
) {
    let source = fixture_source(fixture);
    let expected_position = position_of(&source, expected_span_text);

    let (sources, verified) = verified_module(&source);
    let interpreted = Interpreter::new().run_main(&verified);
    assert_eq!(
        interpreted.stdout, expected_stdout,
        "{fixture}: interpreter stdout"
    );
    match interpreted.outcome {
        ExecutionOutcome::Trapped { kind, span } => {
            assert_eq!(kind, expected_kind, "{fixture}: interpreter trap kind");
            let span = span.expect("interpreter trap span");
            let file = sources.file(span.file()).expect("span file exists");
            assert_eq!(
                &file.text()[span.start()..span.end()],
                expected_span_text,
                "{fixture}: interpreter trap span"
            );
            let position = file.line_column(span.start());
            assert_eq!(
                (position.line, position.column),
                expected_position,
                "{fixture}: interpreter trap position"
            );
        }
        other => panic!("{fixture}: expected interpreter trap, got {other:?}"),
    }

    let temp = TempDir::new(fixture.trim_end_matches(".yom"));
    let executable = temp.join(&executable_name("program-bin"));
    let outcome = build_file(&fixtures_dir().join(fixture), &executable);
    assert!(
        !outcome.has_errors(),
        "{fixture}: build failed: {:?}",
        outcome.diagnostics
    );
    let native = Command::new(&executable).output().expect("binary runs");
    assert!(!native.status.success(), "{fixture}: native should abort");
    assert_eq!(
        String::from_utf8_lossy(&native.stdout),
        expected_stdout,
        "{fixture}: native stdout"
    );
    let (line, column) = expected_position;
    let category = expected_kind.message();
    let expected_fatal = format!("fatal error: {category} at line {line}, column {column}");
    assert_eq!(
        first_line(&native.stderr),
        expected_fatal,
        "{fixture}: native fatal line"
    );
}

/// Runs the fixture with one trap site mutated into a passing
/// exercise of the same code, proving the owners in the fixture do
/// close (in order) on the normal path.
fn assert_passing_control(
    fixture: &str,
    label: &str,
    needle: &str,
    replacement: &str,
    expected_stdout: &str,
) {
    let source = fixture_source(fixture);
    let controlled = source.replace(needle, replacement);
    assert_ne!(
        controlled, source,
        "{fixture}: control must change the trap site"
    );
    run_success_source(label, &controlled, expected_stdout);
}

#[test]
fn body_abort_skips_the_live_owner_close() {
    // Only the pre-assert print survives: no `1` from the live
    // ticket's hook. The passing control prints `7`, then the same
    // owner closes on scope exit (`1`).
    assert_fixture_trap("body.yom", TrapKind::AssertionFailed, "7\n", "assert false");
    assert_passing_control(
        "body.yom",
        "body-passing-control",
        "assert false",
        "assert true",
        "7\n1\n",
    );
}

#[test]
fn hook_abort_is_not_retried_and_skips_outer_owner_and_caller() {
    // The inner owner's hook prints `2` and fails its assert: that
    // single `2` is the whole output — the hook is not retried, the
    // outer owner (`1`) never closes, and the caller (`9`) never
    // continues. The passing control shows the normal order the
    // abort cut short: inner `2`, outer `1`, caller `9`.
    assert_fixture_trap(
        "hook.yom",
        TrapKind::AssertionFailed,
        "2\n",
        "assert self.id != 2",
    );
    assert_passing_control(
        "hook.yom",
        "hook-passing-control",
        "self.id != 2",
        "self.id != 99",
        "2\n1\n9\n",
    );
}

#[test]
fn bounds_abort_reports_category_and_source_without_closing_ticket() {
    // A dynamic out-of-range index traps at the access after
    // printing `8`: no element is printed and the live ticket
    // (`1`) does not close. The passing control prints the indexed
    // element (`20`) and then closes the ticket (`1`).
    assert_fixture_trap("bounds.yom", TrapKind::BoundsCheck, "8\n", "values[index]");
    assert_passing_control(
        "bounds.yom",
        "bounds-passing-control",
        "access(5)",
        "access(1)",
        "8\n20\n1\n",
    );
}
