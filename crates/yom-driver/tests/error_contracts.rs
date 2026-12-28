//! P3.18 driver tests: contracts during error propagation
//! (ADR-024 section B, ADR-018).
//!
//! A propagated `Err` is a normal return: body cleanup runs in
//! order, every `ensures` clause runs exactly once on the shared
//! exit path, still-owned `take` parameters drop only afterwards,
//! and a receiver invariant checks after `ensures` — identically for
//! `Ok`, explicit `Err` and `?`-propagated `Err`. A clause that
//! traps while evaluating keeps its trap category and sub-span. A
//! contract failure aborts (no further cleanup is guaranteed), which
//! the native subprocess and the interpreter trap metadata pin
//! together with the exact stdout emitted before the trap.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use yom_diagnostics::Severity;
use yom_driver::{build_file, check_file};
use yom_hir::lower_module as lower_hir;
use yom_lexer::lex;
use yom_mir::{
    ExecutionOutcome, ExecutionResult, Interpreter, TrapKind, VerifiedMir, lower_module,
    verify_module,
};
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
        .join("error-contracts")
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
            "yom-error-contracts-{label}-{}-{counter}",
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
    let id = sources.add_file("error_contracts.yom", source);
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

fn run_both(label: &str, source: &str) -> (ExecutionResult, std::process::Output) {
    let temp = TempDir::new(label);
    let path = temp.write("program.yom", source);
    let (_sources, verified) = verified_module(source);
    let interpreted = Interpreter::new().run_main(&verified);
    let executable = temp.join(&executable_name("program-bin"));
    let outcome = build_file(&path, &executable);
    assert!(
        !outcome.has_errors(),
        "{label}: build failed: {:?}",
        outcome.diagnostics
    );
    let native = Command::new(&executable).output().expect("binary runs");
    (interpreted, native)
}

fn assert_stdout(label: &str, source: &str, expected: &str) {
    let (interpreted, native) = run_both(label, source);
    assert_eq!(
        interpreted.outcome,
        ExecutionOutcome::Exited { code: 0 },
        "{label}: interpreter outcome"
    );
    assert_eq!(interpreted.stdout, expected, "{label}: interpreter stdout");
    assert_eq!(
        String::from_utf8_lossy(&native.stdout),
        expected,
        "{label}: native stdout"
    );
    assert_eq!(native.status.code(), Some(0), "{label}: native exit status");
    assert!(
        native.stderr.is_empty(),
        "{label}: native stderr: {}",
        String::from_utf8_lossy(&native.stderr)
    );
}

/// Asserts an abort on both backends at the span whose text is
/// exactly `expected_span_text`. When `function` is given, the
/// native fatal line is compared byte for byte in the contract
/// format; otherwise it must name the trap category and the span's
/// line/column.
fn assert_trap(
    label: &str,
    source: &str,
    expected_kind: TrapKind,
    expected_stdout: &str,
    expected_span_text: &str,
    function: Option<&str>,
) {
    let (sources, verified) = verified_module(source);
    let interpreted = Interpreter::new().run_main(&verified);
    assert_eq!(
        interpreted.stdout, expected_stdout,
        "{label}: interpreter stdout"
    );
    match interpreted.outcome {
        ExecutionOutcome::Trapped { kind, span } => {
            assert_eq!(kind, expected_kind, "{label}: interpreter trap kind");
            let span = span.expect("interpreter trap span");
            let file = sources.file(span.file()).expect("span file exists");
            assert_eq!(
                &file.text()[span.start()..span.end()],
                expected_span_text,
                "{label}: interpreter trap span"
            );
        }
        other => panic!("{label}: expected interpreter trap, got {other:?}"),
    }

    let offset = source
        .find(expected_span_text)
        .expect("trap site present in source");
    let (line, column) = line_column_at(source, offset);
    let (_interpreted, native) = run_both(label, source);
    assert!(!native.status.success(), "{label}: native should abort");
    assert_eq!(
        String::from_utf8_lossy(&native.stdout),
        expected_stdout,
        "{label}: native stdout"
    );
    let stderr = String::from_utf8_lossy(&native.stderr).into_owned();
    let first_line = stderr.lines().next().unwrap_or("").to_owned();
    match function {
        Some(function) => {
            let category = match expected_kind {
                TrapKind::PreconditionFailed => "precondition",
                TrapKind::PostconditionFailed => "postcondition",
                other => panic!("exact contract fatal needs a clause kind, got {other:?}"),
            };
            assert_eq!(
                first_line,
                format!(
                    "fatal error: {category} failed in function `{function}` at line {line}, column {column}"
                ),
                "{label}: native fatal line"
            );
        }
        None => {
            assert!(
                first_line.contains(expected_kind.message())
                    && first_line.contains(&format!("at line {line}, column {column}")),
                "{label}: expected fatal line for {} at {line}:{column}, got {first_line:?}",
                expected_kind.message()
            );
        }
    }
}

fn returns_fixture() -> String {
    fs::read_to_string(fixtures_dir().join("returns.yom")).expect("fixture readable")
}

#[test]
fn propagated_error_checks_multiline_guard_before_resource_invariant() {
    let source = r#"fn positive(x: int) -> bool:
    return x > 0

fn fail() -> Result[void, string]:
    return Result.Err("no")

resource Ticket:
    id: int
    invariant positive(self.id)

    fn attempt(mut self) -> Result[void, string]:
        ensures true
        ensures Result.Ok: 1 / 0 == 0
        ensures Result.Err: positive(self.id) and
            self.id == old(self.id)
        with scoped = Ticket { id: 2 }:
            self.id = 0
            fail()?
        return Result.Ok()

    fn close(mut self):
        print(self.id)

fn main():
    var ticket = Ticket { id: 1 }
    match ticket.attempt():
        case Result.Ok():
            print(7)
        case Result.Err(e):
            print(8)
"#;
    assert_trap(
        "guard-before-invariant",
        source,
        TrapKind::PostconditionFailed,
        "2\n",
        "ensures Result.Err: positive(self.id) and\n            self.id == old(self.id)",
        None,
    );
    let valid = source.replace("self.id = 0", "self.id = 1");
    assert_stdout("guard-before-invariant-control", &valid, "2\n8\n1\n");
}

#[test]
fn returns_fixture_ok_path_exact_lines() {
    // Body local 3, scoped owner 2, still-owned `take` ticket 1
    // (read by the passing postcondition before it drops), then the
    // caller prints the returned 9.
    assert_stdout("returns-ok", &returns_fixture(), "3\n2\n1\n9\n");
}

#[test]
fn returns_fixture_explicit_err_exact_lines() {
    let source = returns_fixture().replace("run(move ticket, 0)", "run(move ticket, 1)");
    assert_stdout("returns-explicit-err", &source, "3\n2\n1\n8\n");
}

#[test]
fn returns_fixture_propagated_err_exact_lines() {
    let source = returns_fixture().replace("run(move ticket, 0)", "run(move ticket, 2)");
    assert_stdout("returns-propagated-err", &source, "3\n2\n1\n8\n");
}

#[test]
fn returns_fixture_failing_ensures_aborts_after_the_scoped_close_on_every_path() {
    for (label, mode) in [
        ("returns-failing-ok", "0"),
        ("returns-failing-explicit-err", "1"),
        ("returns-failing-propagated", "2"),
    ] {
        let source = returns_fixture()
            .replace("ensures ticket.id == 1", "ensures ticket.id == 999")
            .replace("run(move ticket, 0)", &format!("run(move ticket, {mode})"));
        // Only 3 and 2 close before the postcondition aborts: the
        // still-owned `take` ticket (1) and the caller never run.
        assert_trap(
            label,
            &source,
            TrapKind::PostconditionFailed,
            "3\n2\n",
            "ensures ticket.id == 999",
            Some("run"),
        );
    }
}

#[test]
fn propagated_err_skips_remaining_argument_effects() {
    let ok_source = concat!(
        "fn fail() -> Result[int, string]:\n",
        "    return Result.Err(\"no\")\n",
        "\n",
        "fn ok() -> Result[int, string]:\n",
        "    return Result.Ok(5)\n",
        "\n",
        "fn mark() -> int:\n",
        "    print(77)\n",
        "    return 1\n",
        "\n",
        "fn combine(a: int, b: int) -> int:\n",
        "    return a + b\n",
        "\n",
        "fn run() -> Result[int, string]:\n",
        "    ensures true\n",
        "    let value = combine(ok()?, mark())\n",
        "    return Result.Ok(value)\n",
        "\n",
        "fn main():\n",
        "    match run():\n",
        "        case Result.Ok(n):\n",
        "            print(n)\n",
        "        case Result.Err(e):\n",
        "            print(9)\n",
    );
    // Passing control: the later argument effect runs.
    assert_stdout("skip-effects-ok", ok_source, "77\n6\n");

    let err_source = ok_source.replace("combine(ok()?", "combine(fail()?");
    assert_ne!(err_source, ok_source);
    // The propagated Err returns before `mark()` is ever evaluated,
    // after running the (passing) postcondition once.
    assert_stdout("skip-effects-err", &err_source, "9\n");
}

#[test]
fn receiver_invariant_traps_on_err_after_passing_ensures() {
    let source = concat!(
        "struct Guard:\n",
        "    x: int\n",
        "    invariant self.x >= 0\n",
        "\n",
        "    fn try_set(mut self, v: int) -> Result[int, string]:\n",
        "        ensures v <= 0\n",
        "        self.x = v\n",
        "        return Result.Err(\"no\")\n",
        "\n",
        "fn main():\n",
        "    print(1)\n",
        "    var g = Guard { x: 1 }\n",
        "    match g.try_set(-5):\n",
        "        case Result.Ok(n):\n",
        "            print(2)\n",
        "        case Result.Err(e):\n",
        "            print(3)\n",
    );
    assert_trap(
        "err-exit-invariant",
        source,
        TrapKind::InvariantFailed,
        "1\n",
        "invariant self.x >= 0",
        None,
    );
}

#[test]
fn receiver_invariant_traps_on_propagated_err_after_passing_ensures() {
    let source = concat!(
        "fn fail() -> Result[int, string]:\n",
        "    return Result.Err(\"no\")\n",
        "\n",
        "struct Guard2:\n",
        "    x: int\n",
        "    invariant self.x >= 0\n",
        "\n",
        "    fn try_set(mut self, v: int) -> Result[int, string]:\n",
        "        ensures true\n",
        "        self.x = v\n",
        "        let n = fail()?\n",
        "        return Result.Ok(n)\n",
        "\n",
        "fn main():\n",
        "    print(1)\n",
        "    var g = Guard2 { x: 1 }\n",
        "    match g.try_set(-5):\n",
        "        case Result.Ok(n):\n",
        "            print(2)\n",
        "        case Result.Err(e):\n",
        "            print(3)\n",
    );
    assert_trap(
        "propagated-exit-invariant",
        source,
        TrapKind::InvariantFailed,
        "1\n",
        "invariant self.x >= 0",
        None,
    );
}

#[test]
fn failing_ensures_wins_over_the_false_exit_invariant_on_err() {
    let source = concat!(
        "struct Guard:\n",
        "    x: int\n",
        "    invariant self.x >= 0\n",
        "\n",
        "    fn try_set(mut self, v: int) -> Result[int, string]:\n",
        "        ensures v >= 0\n",
        "        self.x = v\n",
        "        return Result.Err(\"no\")\n",
        "\n",
        "fn main():\n",
        "    print(1)\n",
        "    var g = Guard { x: 1 }\n",
        "    match g.try_set(-5):\n",
        "        case Result.Ok(n):\n",
        "            print(2)\n",
        "        case Result.Err(e):\n",
        "            print(3)\n",
    );
    assert_trap(
        "ensures-wins-on-err",
        source,
        TrapKind::PostconditionFailed,
        "1\n",
        "ensures v >= 0",
        None,
    );
}

#[test]
fn ensures_evaluation_trap_on_err_keeps_its_category_and_span() {
    let source = concat!(
        "struct Guard:\n",
        "    x: int\n",
        "    invariant self.x >= 0\n",
        "\n",
        "    fn try_div(mut self) -> Result[int, string]:\n",
        "        ensures 100 / self.x > 0\n",
        "        self.x = 0\n",
        "        return Result.Err(\"no\")\n",
        "\n",
        "fn main():\n",
        "    print(1)\n",
        "    var g = Guard { x: 1 }\n",
        "    match g.try_div():\n",
        "        case Result.Ok(n):\n",
        "            print(2)\n",
        "        case Result.Err(e):\n",
        "            print(3)\n",
    );
    assert_trap(
        "ensures-trap-on-err",
        source,
        TrapKind::DivideByZero,
        "1\n",
        "100 / self.x",
        None,
    );
}

#[test]
fn moved_take_read_in_ensures_is_e2001() {
    let source = concat!(
        "resource Ticket:\n",
        "    id: int\n",
        "\n",
        "    fn close(mut self):\n",
        "        print(self.id)\n",
        "\n",
        "fn keep(take t: Ticket) -> Ticket:\n",
        "    ensures t.id == 1\n",
        "    return t\n",
        "\n",
        "fn main():\n",
        "    print(1)\n",
    );
    let temp = TempDir::new("moved-take-ensures");
    let path = temp.write("program.yom", source);
    let outcome = check_file(&path);
    assert!(!outcome.internal, "diagnostic must not be internal");
    let found: Vec<&str> = outcome
        .diagnostics
        .iter()
        .map(|d| d.code.as_str())
        .collect();
    assert!(
        found.contains(&"E2001"),
        "expected E2001 for the moved `take` read, got {found:?}"
    );
    let built = build_file(&path, &temp.join(&executable_name("program-bin")));
    assert!(built.has_errors(), "build unexpectedly succeeded");
    assert!(built.artifact.is_none(), "artifact produced");
}
