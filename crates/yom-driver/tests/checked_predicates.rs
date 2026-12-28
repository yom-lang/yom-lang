//! P3.19 driver tests: checked predicate helpers at runtime
//! (ADR-024 section C).
//!
//! Eligible same-module helpers (single `return`, read-only
//! `int`/`bool` parameters, call-free comparison body) run in
//! `requires`/`ensures`, structure/resource invariants, loop
//! invariants and selected defaults, with ordinary evaluation,
//! short-circuit and trap semantics. Ineligible and imported calls
//! stay `E2013`/`E2020`. Runtime cases compare the interpreter and
//! the native backend on exact stdout and trap span.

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
        .join("checked-predicates")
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
            "yom-checked-predicates-{label}-{}-{counter}",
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
    let id = sources.add_file("checked_predicates.yom", source);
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

#[test]
fn positive_fixture_runs_with_input_seven() {
    // Exercises, before the helper definition: struct invariant,
    // requires/ensures, a selected default calling the helper, and
    // a loop invariant. The valid run prints exactly `7`.
    let source = fs::read_to_string(fixtures_dir().join("positive.yom")).expect("fixture readable");
    assert_stdout("positive-fixture", &source, "7\n");
}

#[test]
fn positive_fixture_zero_input_fails_at_the_requires_clause() {
    let source = fs::read_to_string(fixtures_dir().join("positive.yom")).expect("fixture readable");
    let zero = source.replace("print(check(7))", "print(check(0))");
    assert_ne!(zero, source);
    // The failure is the called function's `requires` clause span
    // (keyword through expression), never the call site in `main`.
    assert_trap(
        "positive-zero",
        &zero,
        TrapKind::PreconditionFailed,
        "",
        "requires positive(x)",
        Some("check"),
    );
}

#[test]
fn zero_argument_and_bool_helpers_run() {
    let source = concat!(
        "fn g() -> bool:\n",
        "    return true\n",
        "\n",
        "fn yes(flag: bool) -> bool:\n",
        "    return flag\n",
        "\n",
        "fn f(flag: bool) -> int:\n",
        "    requires g() and yes(flag)\n",
        "    ensures result > 0\n",
        "    return 7\n",
        "\n",
        "fn main():\n",
        "    print(f(true))\n",
    );
    assert_stdout("zero-and-bool-helpers", source, "7\n");
}

#[test]
fn nested_arguments_short_circuit_and_traps_keep_their_semantics() {
    let source = concat!(
        "fn positive(x: int) -> bool:\n",
        "    return x > 0\n",
        "\n",
        "fn f(x: int) -> int:\n",
        "    requires positive(x) and positive(10 / x)\n",
        "    return x\n",
        "\n",
        "fn main():\n",
        "    print(f(7))\n",
    );
    assert_stdout("nested-arguments-ok", source, "7\n");

    // `positive(0)` is false, so `and` short-circuits: the clause
    // fails as a precondition instead of trapping on `10 / 0`.
    let short_circuited = source.replace("print(f(7))", "print(f(0))");
    assert_trap(
        "short-circuit-skips-trap",
        &short_circuited,
        TrapKind::PreconditionFailed,
        "",
        "requires positive(x) and positive(10 / x)",
        Some("f"),
    );

    // Without the guarding first operand, the nested caller
    // argument traps with its own category and sub-span.
    let trapping = concat!(
        "fn positive(x: int) -> bool:\n",
        "    return x > 0\n",
        "\n",
        "fn f(x: int) -> int:\n",
        "    requires positive(10 / x)\n",
        "    return x\n",
        "\n",
        "fn main():\n",
        "    print(f(0))\n",
    );
    assert_trap(
        "nested-argument-trap",
        trapping,
        TrapKind::DivideByZero,
        "",
        "10 / x",
        None,
    );
}

#[test]
fn helpers_run_in_resource_and_struct_invariants() {
    let source = concat!(
        "fn positive(x: int) -> bool:\n",
        "    return x > 0\n",
        "\n",
        "struct Measure:\n",
        "    x: int\n",
        "    invariant positive(self.x)\n",
        "\n",
        "resource Ticket:\n",
        "    id: int\n",
        "    invariant positive(self.id)\n",
        "\n",
        "    fn renumber(mut self, next: int):\n",
        "        requires positive(next)\n",
        "        ensures positive(self.id)\n",
        "        self.id = next\n",
        "\n",
        "    fn close(mut self):\n",
        "        print(self.id)\n",
        "\n",
        "fn main():\n",
        "    var ticket = Ticket { id: 7 }\n",
        "    ticket.renumber(8)\n",
        "    let m = Measure { x: 3 }\n",
        "    print(ticket.id)\n",
        "    print(m.x)\n",
    );
    // renumber prints nothing; main prints 8 then 3; the hook
    // prints the closing 8 at scope exit.
    assert_stdout("helper-invariants", source, "8\n3\n8\n");
}

#[test]
fn ineligible_helper_control_keeps_e2013_and_names_the_exception() {
    // Paired control for the eligible `return x > 0` helper: the
    // arithmetic body is not a checked predicate helper.
    let source = concat!(
        "fn helper(x: int) -> bool:\n",
        "    return x + 0 > 0\n",
        "\n",
        "fn bad(x: int) -> int:\n",
        "    requires helper(x)\n",
        "    return x\n",
        "\n",
        "fn main():\n",
        "    print(1)\n",
    );
    let temp = TempDir::new("ineligible-helper");
    let path = temp.write("program.yom", source);
    let outcome = check_file(&path);
    assert!(!outcome.internal, "diagnostic must not be internal");
    assert_eq!(outcome.diagnostics.len(), 1, "{:?}", outcome.diagnostics);
    let diagnostic = &outcome.diagnostics[0];
    assert_eq!(diagnostic.code.as_str(), "E2013");
    assert!(
        diagnostic.message.contains("calls are not allowed"),
        "{}",
        diagnostic.message
    );
    assert!(
        diagnostic
            .message
            .contains("only checked predicate helpers"),
        "{}",
        diagnostic.message
    );
    let span = diagnostic.span.expect("diagnostic span");
    assert_eq!(&source[span.start()..span.end()], "helper(x)");
    let built = build_file(&path, &temp.join(&executable_name("program-bin")));
    assert!(built.has_errors(), "build unexpectedly succeeded");
    assert!(built.artifact.is_none(), "artifact produced");
}

#[test]
fn imported_calls_stay_rejected_in_predicates() {
    let source = concat!(
        "import std.math\n",
        "\n",
        "fn f(x: int) -> bool:\n",
        "    requires math.min(x, 0) >= 0\n",
        "    return true\n",
        "\n",
        "fn main():\n",
        "    print(1)\n",
    );
    let temp = TempDir::new("imported-helper");
    let path = temp.write("program.yom", source);
    let outcome = check_file(&path);
    assert!(!outcome.internal, "diagnostic must not be internal");
    let found: Vec<&str> = outcome
        .diagnostics
        .iter()
        .map(|d| d.code.as_str())
        .collect();
    assert_eq!(found, ["E2013"], "{found:?}");
    let span = outcome.diagnostics[0].span.expect("diagnostic span");
    assert_eq!(&source[span.start()..span.end()], "math.min(x, 0)");
}
