//! P3.32 driver tests: outcome-guarded postconditions (ADR-025).
//!
//! Valid programs run identically in the interpreter and native
//! backends (both through the enforcing driver pipeline, mandatory
//! Result handling included): a `Result.Ok:` / `Result.Err:` guard
//! runs its predicate exactly once, in source order, only on the
//! matching normal return — explicit `Err` and propagated `?` exits
//! included — after ordinary cleanup and with the payload still
//! delivered to the caller once, while unconditional clauses are
//! unchanged. Invalid selectors keep the stable precedence
//! `E1104` (missing predicate) before `E1101` (selector outside
//! `ensures`, payload patterns) before `E2027` (unknown tag, then
//! non-`Result` / lookalike return), with secondary predicate checks
//! suppressed for the rejected clause only.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use yom_diagnostics::Severity;
use yom_driver::{build_file, check_file};
use yom_hir::{HirResultTag, lower_module as lower_hir};
use yom_lexer::lex;
use yom_mir::{
    ExecutionOutcome, ExecutionResult, Interpreter, TrapKind, VerifiedMir, lower_module,
    verify_module,
};
use yom_ownership::{validate_module, validate_result_handling};
use yom_parser::parse;
use yom_resolve::resolve_module;
use yom_source::{SourceFile, SourceMap};
use yom_types::{Type, check_module};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("fixtures")
        .join("phase-3")
        .join("result-contracts")
}

fn fixture_source(name: &str) -> String {
    fs::read_to_string(fixtures_dir().join(name)).expect("fixture readable")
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
            "yom-result-contracts-{label}-{}-{counter}",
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
    let id = sources.add_file("result_contracts.yom", source);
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
    assert!(ownership.is_empty(), "ownership: {:?}", ownership);
    let handling = validate_result_handling(&mir);
    assert!(handling.is_empty(), "result handling: {:?}", handling);
    let verified = verify_module(&mir).expect("MIR verifies");
    (sources, verified)
}

fn span_line_column(sources: &SourceMap, span: yom_source::SourceSpan) -> (usize, usize) {
    let file: &SourceFile = sources.file(span.file()).expect("span file exists");
    let position = file.line_column(span.start());
    (position.line, position.column)
}

fn interpret(source: &str) -> (ExecutionResult, (usize, usize)) {
    let (sources, verified) = verified_module(source);
    let result = Interpreter::new().run_main(&verified);
    let line_column = match &result.outcome {
        ExecutionOutcome::Trapped {
            span: Some(span), ..
        } => span_line_column(&sources, *span),
        _ => (0, 0),
    };
    (result, line_column)
}

fn build_and_run(source: &str, label: &str) -> (Output, TempDir) {
    let temp = TempDir::new(label);
    let source_path = temp.write("program.yom", source);
    let executable = temp.join(&executable_name("program-bin"));
    let outcome = build_file(&source_path, &executable);
    assert!(
        !outcome.has_errors(),
        "{label}: build failed: {:?}",
        outcome.diagnostics
    );
    let output = Command::new(&executable)
        .output()
        .expect("native executable runs");
    (output, temp)
}

fn first_line(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .lines()
        .next()
        .unwrap_or("")
        .to_owned()
}

fn assert_stdout(label: &str, source: &str, expected: &str) {
    let (native, _temp) = build_and_run(source, label);
    assert!(
        native.status.success(),
        "{label}: native failed: {native:?}"
    );
    assert_eq!(
        String::from_utf8_lossy(&native.stdout),
        expected,
        "{label}: native stdout"
    );
    assert!(native.stderr.is_empty(), "{label}: native stderr");
    let (interpreted, _) = interpret(source);
    assert!(
        matches!(interpreted.outcome, ExecutionOutcome::Exited { code: 0 }),
        "{label}: interpreter did not exit successfully"
    );
    assert_eq!(interpreted.stdout, expected, "{label}: interpreter stdout");
}

fn assert_fixture_stdout(name: &str, expected: &str) {
    let source = fixture_source(name);
    assert_stdout(name.trim_end_matches(".yom"), &source, expected);
}

fn assert_postcondition_failure(
    label: &str,
    source: &str,
    expected_stdout: &str,
    function: &str,
    line: usize,
) {
    let (native, _temp) = build_and_run(source, label);
    assert!(!native.status.success(), "{label}: native should abort");
    assert_eq!(
        String::from_utf8_lossy(&native.stdout),
        expected_stdout,
        "{label}: native stdout"
    );
    assert_eq!(
        first_line(&native.stderr),
        format!(
            "fatal error: postcondition failed in function `{function}` at line {line}, column 5"
        ),
        "{label}: native fatal line"
    );
    let (interpreted, (actual_line, actual_column)) = interpret(source);
    assert_eq!(
        interpreted.stdout, expected_stdout,
        "{label}: interpreter stdout"
    );
    match interpreted.outcome {
        ExecutionOutcome::Trapped { kind, span } => {
            assert_eq!(
                kind,
                TrapKind::PostconditionFailed,
                "{label}: interpreter trap kind"
            );
            assert!(span.is_some(), "{label}: interpreter trap span");
            assert_eq!(
                (actual_line, actual_column),
                (line, 5),
                "{label}: interpreter trap span"
            );
        }
        other => panic!("{label}: expected interpreter trap, got {other:?}"),
    }
}

fn check_path_codes(path: &Path) -> (Vec<String>, Vec<String>, bool) {
    let outcome = check_file(path);
    let codes = outcome
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str().to_owned())
        .collect();
    let messages = outcome
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.message.clone())
        .collect();
    (codes, messages, outcome.internal)
}

fn assert_source_codes(source: &str, label: &str, expected: &[&str]) {
    let temp = TempDir::new(label);
    let path = temp.write("program.yom", source);
    let (codes, messages, internal) = check_path_codes(&path);
    let expected: Vec<String> = expected.iter().map(|code| code.to_string()).collect();
    assert_eq!(codes, expected, "{label}: {messages:?}");
    assert!(!internal, "{label}: diagnostic must not be internal");
}

/// Asserts one diagnostic with the expected code whose span covers
/// exactly `slice` in the source (the `E2027` selector span is
/// `Result` through the tag, excluding the colon).
fn assert_single_code_span(source: &str, label: &str, code: &str, slice: &str) {
    let temp = TempDir::new(label);
    let path = temp.write("program.yom", source);
    let outcome = check_file(&path);
    assert!(
        !outcome.internal,
        "{label}: diagnostic must not be internal"
    );
    assert_eq!(
        outcome.diagnostics.len(),
        1,
        "{label}: {:?}",
        outcome.diagnostics
    );
    let diagnostic = &outcome.diagnostics[0];
    assert_eq!(diagnostic.code.as_str(), code, "{label}");
    let span = diagnostic.span.expect("diagnostic carries a span");
    let start = source.find(slice).expect("slice present in source");
    assert_eq!(span.start(), start, "{label}: span start");
    assert_eq!(span.end(), start + slice.len(), "{label}: span end");
}

const TRANSFER: &str = include_str!("../../../fixtures/phase-3/result-contracts/transfer.yom");

#[test]
fn guarded_transfer_fixture_matches_both_backends() {
    // 100, 20 and a guarded transfer of 30: the `Ok` guards check the
    // exact debit and credit by `old(...)` capture, the `Err` guards
    // are skipped, and the `void` payload reaches the caller once.
    assert_fixture_stdout("transfer.yom", "Ok\n70\n50\n");
    // The recoverable `Err` path satisfies its own guards unchanged.
    let rejected = TRANSFER.replace("receiver, 30", "receiver, 101");
    assert_stdout(
        "transfer-rejected",
        &rejected,
        "InsufficientFunds\n100\n20\n",
    );
}

#[test]
fn balanced_wrong_amount_fails_ok_guard() {
    // Moving the same wrong amount on both sides still conserves the
    // total (69 + 51 == 120), so only the exact `Ok` guard catches it.
    let wrong = TRANSFER
        .replace("-= amount", "-= amount + 1")
        .replace("+= amount", "+= amount + 1");
    assert_postcondition_failure("wrong-amount", &wrong, "", "transfer", 14);
}

#[test]
fn balanced_mutation_fails_err_guard_on_explicit_err() {
    // A balanced one-unit mutation before the explicit `Err` return
    // passes conservation; the `Err` guards require unchanged
    // balances, so the first one (line 16) traps.
    let changed = TRANSFER.replace("receiver, 30", "receiver, 101").replace(
        "        return Result.Err(TransferError.InsufficientFunds)",
        concat!(
            "        sender.balance -= 1\n",
            "        receiver.balance += 1\n",
            "        return Result.Err(TransferError.InsufficientFunds)",
        ),
    );
    assert_postcondition_failure("changed-on-err", &changed, "", "transfer", 16);
}

#[test]
fn propagated_err_runs_err_guard_after_cleanup() {
    // The clean `succeed()?` propagation returns `Ok` (the `Err`
    // guards are skipped, their `old` captures still taken); the
    // faulty path mutates both balances, then `fail()?` propagates
    // the `Err` through the shared exit path, where the first `Err`
    // guard (line 18) traps before the caller can observe anything.
    let source = fixture_source("propagated.yom");
    assert_postcondition_failure("propagated-err", &source, "Ok\n100\n20\n", "attempt", 18);
}

#[test]
fn nonmatching_trap_is_skipped_and_owned_payload_delivered_once() {
    // Each function carries a trapping predicate on the tag it does
    // not return: statically checked, never evaluated at runtime.
    // The owned string payloads still transfer and print exactly once.
    assert_fixture_stdout("payloads.yom", "err-payload\nok-payload\n");
}

#[test]
fn guards_run_in_source_order_after_cleanup() {
    // The scoped owner closes (printing 7) before any postcondition;
    // the non-matching `Err` guard's trap is skipped, the first
    // matching `Ok` guard (line 9) fails, and the later trapping
    // clauses never evaluate.
    let source = concat!(
        "resource Ticket:\n",
        "    id: int\n",
        "\n",
        "    fn close(mut self):\n",
        "        print(self.id)\n",
        "\n",
        "fn f() -> Result[int, string]:\n",
        "    ensures Result.Err: 1 / 0 == 0\n",
        "    ensures Result.Ok: false\n",
        "    ensures Result.Ok: 1 / 0 == 0\n",
        "    ensures 1 / 0 == 0\n",
        "    with scoped = Ticket { id: 7 }:\n",
        "        return Result.Ok(3)\n",
        "\n",
        "fn main():\n",
        "    match f():\n",
        "        case Result.Ok(n):\n",
        "            print(n)\n",
        "        case Result.Err(e):\n",
        "            print(e)\n",
    );
    assert_postcondition_failure("guard-order", source, "7\n", "f", 9);

    // The passing shape: the non-matching trap is skipped, the
    // matching guard and the following unconditional clause run, and
    // the payload reaches the caller.
    let passing = concat!(
        "fn f() -> Result[int, string]:\n",
        "    ensures Result.Err: 1 / 0 == 0\n",
        "    ensures Result.Ok: true\n",
        "    ensures true\n",
        "    return Result.Ok(3)\n",
        "\n",
        "fn main():\n",
        "    match f():\n",
        "        case Result.Ok(n):\n",
        "            print(n)\n",
        "        case Result.Err(e):\n",
        "            print(e)\n",
    );
    assert_stdout("guard-passing", passing, "3\n");
}

#[test]
fn ast_and_hir_preserve_selector_metadata() {
    let source = concat!(
        "fn f(ok: bool) -> Result[int, string]:\n",
        "    ensures Result.Ok: ok\n",
        "    ensures Result.Err: not ok\n",
        "    ensures ok or not ok\n",
        "    if ok:\n",
        "        return Result.Ok(1)\n",
        "    return Result.Err(\"no\")\n",
    );
    let mut sources = SourceMap::new();
    let id = sources.add_file("meta.yom", source);
    let file = sources.file(id).expect("file").clone();
    let lexed = lex(&file);
    assert!(lexed.diagnostics.is_empty(), "{:?}", lexed.diagnostics);
    let parsed = parse(&lexed.tokens);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let clauses = &parsed.module.functions[0].contracts;
    assert_eq!(clauses.len(), 3);
    let ok_selector = clauses[0].selector.as_ref().expect("first clause selector");
    assert_eq!(ok_selector.tag.name, "Ok");
    assert_eq!(
        &source[ok_selector.span.start()..ok_selector.span.end()],
        "Result.Ok"
    );
    let err_selector = clauses[1]
        .selector
        .as_ref()
        .expect("second clause selector");
    assert_eq!(err_selector.tag.name, "Err");
    assert_eq!(
        &source[err_selector.span.start()..err_selector.span.end()],
        "Result.Err"
    );
    assert!(clauses[2].selector.is_none(), "unconditional clause");

    // An ordinary constructor-headed predicate is not a selector:
    // only the exact `Result.<tag>:` head is contextual syntax.
    {
        let ordinary = concat!(
            "fn f() -> Result[int, string]:\n",
            "    ensures Result.Ok(1) == result\n",
            "    return Result.Ok(1)\n",
        );
        let ordinary_file = SourceFile::new(
            yom_source::SourceId::from_index(0),
            "ordinary.yom",
            ordinary,
        );
        let lexed = lex(&ordinary_file);
        let parsed = parse(&lexed.tokens);
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        let clause = &parsed.module.functions[0].contracts[0];
        assert!(clause.selector.is_none());
        assert_eq!(
            &ordinary[clause.expr.span.start()..clause.expr.span.end()],
            "Result.Ok(1) == result"
        );
    }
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
    let function = &hir.functions[0];
    let Type::Enum(return_symbol) = function.return_type else {
        panic!("checked return is a Result specialization");
    };
    let ok = function.contracts[0].selector.expect("HIR Ok selector");
    assert_eq!(ok.tag, HirResultTag::Ok);
    assert_eq!(ok.enum_symbol, return_symbol);
    let err = function.contracts[1].selector.expect("HIR Err selector");
    assert_eq!(err.tag, HirResultTag::Err);
    assert_eq!(err.enum_symbol, return_symbol);
    assert!(function.contracts[2].selector.is_none());
}

#[test]
fn missing_predicate_is_e1104_before_e2027() {
    // Syntax first (ADR-025): even an unknown tag reports only the
    // missing predicate, for unknown and known tags alike.
    assert_source_codes(
        concat!(
            "fn f() -> Result[int, string]:\n",
            "    ensures Result.Nope:\n",
            "    return Result.Ok(1)\n",
            "\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        "missing-unknown",
        &["E1104"],
    );
    assert_source_codes(
        concat!(
            "fn f() -> Result[int, string]:\n",
            "    ensures Result.Ok:\n",
            "    return Result.Ok(1)\n",
            "\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        "missing-known",
        &["E1104"],
    );
}

#[test]
fn selector_outside_ensures_is_e1101() {
    assert_source_codes(
        concat!(
            "fn f(x: int) -> Result[int, string]:\n",
            "    requires Result.Ok: x > 0\n",
            "    return Result.Ok(x)\n",
            "\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        "selector-in-requires",
        &["E1101"],
    );
    assert_source_codes(
        concat!(
            "struct Account:\n",
            "    balance: int\n",
            "    invariant Result.Ok: self.balance >= 0\n",
            "\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        "selector-in-struct-invariant",
        &["E1101"],
    );
    assert_source_codes(
        concat!(
            "fn main():\n",
            "    var n = 0\n",
            "    while n < 1:\n",
            "        invariant Result.Err: n >= 0\n",
            "        n += 1\n",
            "    print(n)\n",
        ),
        "selector-in-loop-invariant",
        &["E1101"],
    );
    // A selector never binds a payload.
    assert_source_codes(
        concat!(
            "fn f() -> Result[int, string]:\n",
            "    ensures Result.Ok(value): true\n",
            "    return Result.Ok(1)\n",
            "\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        "selector-payload-pattern",
        &["E1101"],
    );
}

#[test]
fn unknown_tag_is_e2027_before_bad_return_and_suppresses_predicate() {
    // The tag is rejected first (one `E2027` spanning `Result.Nope`),
    // the non-`Result` return and the invalid predicate add nothing.
    let source = concat!(
        "fn f() -> int:\n",
        "    ensures Result.Nope: 1 + true == 0\n",
        "    return 1\n",
        "\n",
        "fn main():\n",
        "    print(f())\n",
    );
    assert_single_code_span(source, "unknown-before-return", "E2027", "Result.Nope");
    // Unknown tag on a genuine `Result` return, non-bool predicate:
    // still only the selector diagnostic.
    assert_source_codes(
        concat!(
            "fn f() -> Result[int, string]:\n",
            "    ensures Result.Maybe: 1\n",
            "    return Result.Ok(1)\n",
            "\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        "unknown-on-result",
        &["E2027"],
    );
}

#[test]
fn known_tag_requires_compiler_result_return() {
    assert_source_codes(
        concat!(
            "fn f():\n",
            "    ensures Result.Ok: true\n",
            "    print(1)\n",
            "\n",
            "fn main():\n",
            "    f()\n",
        ),
        "selector-on-void",
        &["E2027"],
    );
    assert_source_codes(
        concat!(
            "fn f() -> int:\n",
            "    ensures Result.Err: true\n",
            "    return 1\n",
            "\n",
            "fn main():\n",
            "    print(f())\n",
        ),
        "selector-on-int",
        &["E2027"],
    );
    assert_source_codes(
        concat!(
            "fn f() -> Option[int]:\n",
            "    ensures Result.Ok: true\n",
            "    return Option.Some(1)\n",
            "\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        "selector-on-option",
        &["E2027"],
    );
    // A user enum named `Result` is a lookalike, never the
    // compiler-known specialization, and the message says so.
    let source = concat!(
        "enum Result:\n",
        "    Ok(string)\n",
        "    Err(string)\n",
        "\n",
        "fn f() -> Result:\n",
        "    ensures Result.Ok: true\n",
        "    return Result.Ok(\"x\")\n",
        "\n",
        "fn main():\n",
        "    print(1)\n",
    );
    let temp = TempDir::new("selector-on-lookalike");
    let path = temp.write("program.yom", source);
    let (codes, messages, internal) = check_path_codes(&path);
    assert_eq!(codes, vec!["E2027".to_owned()]);
    assert!(!internal);
    assert!(
        messages[0].contains("user enum named `Result`"),
        "{messages:?}"
    );
}

#[test]
fn bad_return_type_suppresses_e2027() {
    // `Result[int]` already failed resolution (`E2006`); the known
    // tag adds no dependent selector diagnostic.
    assert_source_codes(
        concat!(
            "fn f() -> Result[int]:\n",
            "    ensures Result.Ok: true\n",
            "    return 1\n",
            "\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        "selector-bad-return-type",
        &["E2006"],
    );
}

#[test]
fn invalid_selector_does_not_hide_other_clauses() {
    // The rejected clause's own predicate is suppressed, but the
    // following clauses are checked independently, in source order.
    assert_source_codes(
        concat!(
            "fn f() -> Result[int, string]:\n",
            "    ensures Result.Nope: 1 + true == 0\n",
            "    ensures Result.Ok: 1\n",
            "    ensures Result.Err: print(\"x\")\n",
            "    return Result.Ok(1)\n",
            "\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        "independent-clauses",
        &["E2027", "E2012", "E2013"],
    );
}

#[test]
fn valid_selector_never_hides_static_predicate_errors() {
    // Non-matching clauses are still fully type-checked: a type
    // error and an impure call in a clause that would be skipped at
    // runtime both reject the program.
    assert_source_codes(
        concat!(
            "fn f() -> Result[int, string]:\n",
            "    ensures Result.Err: 1 + true == 0\n",
            "    return Result.Ok(1)\n",
            "\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        "nonmatching-type-error",
        &["E2005"],
    );
    assert_source_codes(
        concat!(
            "fn f() -> Result[int, string]:\n",
            "    ensures Result.Err: print(\"boom\")\n",
            "    return Result.Ok(1)\n",
            "\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        "nonmatching-impure-call",
        &["E2013"],
    );
}

#[test]
fn caller_obligations_are_unchanged() {
    // A guarded call whose outcome the caller ignores is still the
    // caller's `E2025`: the callee's tag dispatch discharges only the
    // callee's outgoing value, never the caller's fresh obligation.
    let ignored = concat!(
        "fn guarded() -> Result[int, string]:\n",
        "    ensures Result.Ok: true\n",
        "    ensures Result.Err: true\n",
        "    return Result.Ok(1)\n",
        "\n",
        "fn main():\n",
        "    guarded()\n",
        "    print(1)\n",
    );
    assert_source_codes(ignored, "ignored-guarded-call", &["E2025"]);

    // An unrelated pending local is still lost on the `?` Err exit
    // of an enclosing function, guarded callee notwithstanding.
    assert_source_codes(
        concat!(
            "fn guarded() -> Result[int, string]:\n",
            "    ensures Result.Ok: true\n",
            "    return Result.Ok(1)\n",
            "\n",
            "fn fail() -> Result[int, string]:\n",
            "    return Result.Err(\"no\")\n",
            "\n",
            "fn f() -> Result[int, string]:\n",
            "    ensures Result.Ok: true\n",
            "    let pending = guarded()\n",
            "    let value = fail()?\n",
            "    match pending:\n",
            "        case Result.Ok(n):\n",
            "            return Result.Ok(n + value)\n",
            "        case Result.Err(e):\n",
            "            return Result.Err(e)\n",
            "\n",
            "fn main():\n",
            "    match f():\n",
            "        case Result.Ok(n):\n",
            "            print(n)\n",
            "        case Result.Err(e):\n",
            "            print(e)\n",
        ),
        "unrelated-pending-local",
        &["E2025"],
    );

    // And the rejected ignored call produces no artifact.
    let temp = TempDir::new("ignored-guarded-artifact");
    let path = temp.write("program.yom", ignored);
    let executable = temp.join(&executable_name("program-bin"));
    let outcome = build_file(&path, &executable);
    assert!(outcome.has_errors(), "ignored guarded call must fail");
    assert!(outcome.artifact.is_none(), "no artifact on rejection");
}
