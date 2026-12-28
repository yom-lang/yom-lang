//! P3.10 driver tests: postfix `?` propagation (ADR-018) executes
//! identically in the interpreter and native backends — success
//! continuation and the Err early return both take the ordinary
//! return path (cleanup plus `ensures`, skipped later effects,
//! partially built aggregates dropped safely, transferred payloads
//! never dropped) — and invalid propagation keeps stable user
//! diagnostics with no artifact.
//!
//! The P3.39 tests below cover fresh Copy enum temporaries in the
//! production lowering (no experiment switch): fresh literals and
//! free-function results transferred at `?`, `match`, return and
//! aggregate-store sites evaluate their payloads exactly once, named
//! and projected Copy sources stay reusable and are never implicitly
//! consumed, and cleanup, postconditions and traps (including on
//! propagated `Err` exits) keep their existing behavior on both
//! backends. They are semantic regressions only; allocation counts
//! are asserted by the benchmark harness, not here.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use yom_driver::{build_file, check_file};
use yom_hir::lower_module as lower_hir;
use yom_lexer::lex;
use yom_mir::{
    ExecutionOutcome, ExecutionResult, Interpreter, TrapKind, VerifiedMir, lower_module,
    verify_module,
};
use yom_ownership::validate_module;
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
        .join("propagation")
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
            "yom-propagation-{label}-{}-{counter}",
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
    let id = sources.add_file("propagation.yom", source);
    let file = sources.file(id).expect("file").clone();
    let lexed = lex(&file);
    assert!(lexed.diagnostics.is_empty(), "{:?}", lexed.diagnostics);
    let parsed = parse(&lexed.tokens);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let resolved = resolve_module(&parsed.module);
    assert!(
        resolved.diagnostics.is_empty(),
        "{:?}",
        resolved.diagnostics
    );
    let checked = check_module(&parsed.module, &resolved.resolution);
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    let hir = lower_hir(&parsed.module, &resolved.resolution, &checked.info).expect("HIR lowers");
    let mir = lower_module(&hir).expect("MIR lowers");
    let ownership = validate_module(&mir);
    assert!(ownership.is_empty(), "ownership: {:?}", ownership);
    let verified = verify_module(&mir).expect("MIR verifies");
    (sources, verified)
}

fn run_source(label: &str, source: &str) -> ExecutionResult {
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
    let native_stdout = String::from_utf8_lossy(&native.stdout).into_owned();
    assert_eq!(
        interpreted.stdout, native_stdout,
        "{label}: interpreter/native stdout differ"
    );
    let native_stderr = String::from_utf8_lossy(&native.stderr).into_owned();
    match &interpreted.outcome {
        ExecutionOutcome::Exited { code } => {
            assert_eq!(
                native.status.code(),
                Some(i32::from(*code)),
                "{label}: exit status differs (stderr: {native_stderr})"
            );
            assert!(
                native_stderr.is_empty(),
                "{label}: normal run wrote stderr: {native_stderr}"
            );
        }
        other => panic!("{label}: unexpected interpreter outcome {other:?}"),
    }
    interpreted
}

fn assert_stdout(label: &str, source: &str, expected: &str) {
    let result = run_source(label, source);
    assert_eq!(
        result.outcome,
        ExecutionOutcome::Exited { code: 0 },
        "{label}: outcome"
    );
    assert_eq!(result.stdout, expected, "{label}: stdout");
}

fn assert_fixture_stdout(fixture: &str, expected: &str) {
    let source = fs::read_to_string(fixtures_dir().join(fixture)).expect("fixture readable");
    assert_stdout(fixture, &source, expected);
}

fn first_line(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .lines()
        .next()
        .unwrap_or("")
        .to_owned()
}

/// Asserts a runtime postcondition failure identically on both
/// backends: the interpreter traps with `PostconditionFailed` at the
/// expected clause span, and the native binary aborts with the exact
/// `fatal error: postcondition failed ...` first stderr line, after
/// printing exactly `expected_stdout`.
fn assert_postcondition_failure(
    source: &str,
    label: &str,
    expected_stdout: &str,
    expected_function: &str,
    expected_line: usize,
    expected_column: usize,
) {
    let temp = TempDir::new(label);
    let path = temp.write("program.yom", source);
    let executable = temp.join(&executable_name("program-bin"));
    let outcome = build_file(&path, &executable);
    assert!(
        !outcome.has_errors(),
        "{label}: build failed: {:?}",
        outcome.diagnostics
    );
    let native = Command::new(&executable).output().expect("binary runs");
    assert!(
        !native.status.success(),
        "{label}: native should abort on postcondition failure"
    );
    assert_eq!(
        String::from_utf8_lossy(&native.stdout),
        expected_stdout,
        "{label}: native stdout"
    );
    assert_eq!(
        first_line(&native.stderr),
        format!(
            "fatal error: postcondition failed in function `{expected_function}` \
             at line {expected_line}, column {expected_column}"
        ),
        "{label}: native fatal line"
    );

    let (sources, verified) = verified_module(source);
    let interpreted = Interpreter::new().run_main(&verified);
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
            let span = span.expect("interpreter trap span");
            let file = sources.file(span.file()).expect("span file exists");
            let position = file.line_column(span.start());
            assert_eq!(
                (position.line, position.column),
                (expected_line, expected_column),
                "{label}: interpreter trap span"
            );
        }
        other => panic!("{label}: expected interpreter trap, got {other:?}"),
    }
}

/// Asserts a non-postcondition runtime trap identically on both
/// backends: the interpreter traps with `expected_kind` at the
/// expected span, and the native binary aborts with the exact
/// `fatal error: <category> at line L, column C` first stderr line,
/// after printing exactly `expected_stdout`.
fn assert_trap_failure(
    source: &str,
    label: &str,
    expected_stdout: &str,
    expected_kind: TrapKind,
    expected_line: usize,
    expected_column: usize,
) {
    let temp = TempDir::new(label);
    let path = temp.write("program.yom", source);
    let executable = temp.join(&executable_name("program-bin"));
    let outcome = build_file(&path, &executable);
    assert!(
        !outcome.has_errors(),
        "{label}: build failed: {:?}",
        outcome.diagnostics
    );
    let native = Command::new(&executable).output().expect("binary runs");
    assert!(
        !native.status.success(),
        "{label}: native should abort on trap"
    );
    assert_eq!(
        String::from_utf8_lossy(&native.stdout),
        expected_stdout,
        "{label}: native stdout"
    );
    assert_eq!(
        first_line(&native.stderr),
        format!(
            "fatal error: {} at line {expected_line}, column {expected_column}",
            expected_kind.message()
        ),
        "{label}: native fatal line"
    );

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
            let position = file.line_column(span.start());
            assert_eq!(
                (position.line, position.column),
                (expected_line, expected_column),
                "{label}: interpreter trap span"
            );
        }
        other => panic!("{label}: expected interpreter trap, got {other:?}"),
    }
}

fn check_path_codes(path: &std::path::Path) -> (Vec<String>, Vec<String>, bool) {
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

fn assert_fixture_codes(fixture: &str, expected: &[&str]) {
    let path = fixtures_dir().join(fixture);
    let (codes, messages, internal) = check_path_codes(&path);
    let expected: Vec<String> = expected.iter().map(|code| code.to_string()).collect();
    assert_eq!(codes, expected, "{fixture}: {messages:?}");
    assert!(!internal, "{fixture}: diagnostic must not be internal");
    // A rejected program produces no artifact on either backend path.
    let temp = TempDir::new(fixture.trim_end_matches(".yom"));
    let executable = temp.join(&executable_name("program-bin"));
    let outcome = build_file(&path, &executable);
    assert!(
        outcome.has_errors(),
        "{fixture}: build unexpectedly succeeded"
    );
    assert!(outcome.artifact.is_none(), "{fixture}: artifact produced");
}

fn assert_source_codes(source: &str, label: &str, expected: &[&str]) {
    let temp = TempDir::new(label);
    let path = temp.write("program.yom", source);
    let (codes, messages, internal) = check_path_codes(&path);
    let expected: Vec<String> = expected.iter().map(|code| code.to_string()).collect();
    assert_eq!(codes, expected, "{label}: {messages:?}");
    assert!(!internal, "{label}: diagnostic must not be internal");
}

#[test]
fn valid_fixture_parity_and_leak_free_exit() {
    assert_fixture_stdout("valid.yom", "7\nnegative quantity\n0\n");
}

#[test]
fn valid_cases_parity_and_leak_free_exit() {
    // Different success types (int -> string/bool) over one error
    // type, a `void` Ok as a statement, nested `??` (outer Err,
    // inner Err, success), Copy reuse of one result through two
    // propagations and after the call, and owned success/error
    // transfers through a `take` parameter.
    assert_fixture_stdout(
        "valid_cases.yom",
        "7\n3\nflag-off\nperform-ok\nafter-void-ok\n1\nperform-err\n9\n\
         outer-err\ninner-err\n15\n14\n7\nowned-text\nowned-err\n16\n\
         negative quantity\n16\n16\nnegative quantity\n16\n0\n",
    );
}

#[test]
fn valid_effects_parity_and_leak_free_exit() {
    // Exactly-once operand traces, a skipped `and` operand that never
    // propagates, skipped later call arguments and callee after an
    // Err argument, an early exit inside a loop body with a live
    // owned local, and a partially built struct literal whose first
    // owned field drops while `later` never evaluates — all with a
    // zero live-allocation delta after every helper exits.
    assert_fixture_stdout(
        "valid_effects.yom",
        "arg1\nlater-failure\narg1\narg2\ncombine\nafter-args\n6\n0\n\
         rhs-eval\nrhs-failure\noperand\nsuccess\n7\noperand\nnegative quantity\n\
         loop-failure\nfirst\nnegative quantity\nfirst\nlater\nfirst-text\n4\n\
         later-text\n0\n",
    );
}

#[test]
fn passing_postconditions_run_on_both_branches() {
    assert_fixture_stdout("valid_ensures.yom", "7\nnegative quantity\n0\n");
}

#[test]
fn postcondition_failure_on_propagated_err_matches_both_backends() {
    // The propagated Err takes the ordinary return path, so the
    // failing `ensures` (line 7) traps before the Err arm or the
    // trailing print can run: only `before` is printed.
    assert_postcondition_failure(
        concat!(
            "fn quantity(n: int) -> Result[int, string]:\n",
            "    if n < 0:\n",
            "        return Result.Err(\"negative quantity\")\n",
            "    return Result.Ok(n)\n",
            "\n",
            "fn increment_checked(n: int) -> Result[int, string]:\n",
            "    ensures n >= 0\n",
            "    let value = quantity(n)?\n",
            "    return Result.Ok(value + 1)\n",
            "\n",
            "fn main():\n",
            "    print(\"before\")\n",
            "    match increment_checked(-1):\n",
            "        case Result.Ok(value):\n",
            "            print(value)\n",
            "        case Result.Err(reason):\n",
            "            print(reason)\n",
            "    print(\"after\")\n",
        ),
        "postcondition-propagated-err",
        "before\n",
        "increment_checked",
        7,
        5,
    );
    // The same clause traps identically when the `?` succeeds and the
    // explicit Ok return violates it, proving the shared exit path.
    assert_postcondition_failure(
        concat!(
            "fn quantity(n: int) -> Result[int, string]:\n",
            "    if n < 0:\n",
            "        return Result.Err(\"negative quantity\")\n",
            "    return Result.Ok(n)\n",
            "\n",
            "fn increment_checked(n: int) -> Result[int, string]:\n",
            "    ensures n < 0\n",
            "    let value = quantity(n)?\n",
            "    return Result.Ok(value + 1)\n",
            "\n",
            "fn main():\n",
            "    print(\"before\")\n",
            "    match increment_checked(6):\n",
            "        case Result.Ok(value):\n",
            "            print(value)\n",
            "        case Result.Err(reason):\n",
            "            print(reason)\n",
            "    print(\"after\")\n",
        ),
        "postcondition-success-return",
        "before\n",
        "increment_checked",
        7,
        5,
    );
}

#[test]
fn propagation_in_match_scrutinee_and_conditions() {
    assert_stdout(
        "scrutinee-and-conditions",
        concat!(
            "fn quantity(n: int) -> Result[int, string]:\n",
            "    if n < 0:\n",
            "        return Result.Err(\"negative quantity\")\n",
            "    return Result.Ok(n)\n",
            "fn nested_source(n: int) -> Result[Result[int, string], string]:\n",
            "    if n == -2:\n",
            "        return Result.Err(\"outer-err\")\n",
            "    if n == -1:\n",
            "        return Result.Ok(Result.Err(\"inner-err\"))\n",
            "    return Result.Ok(Result.Ok(n))\n",
            "fn match_propagated(n: int) -> Result[int, string]:\n",
            "    match nested_source(n)? :\n",
            "        case Result.Ok(value):\n",
            "            return Result.Ok(value)\n",
            "        case Result.Err(reason):\n",
            "            return Result.Err(reason)\n",
            "fn quantity_bool(n: int) -> Result[bool, string]:\n",
            "    if n < 0:\n",
            "        return Result.Err(\"negative quantity\")\n",
            "    return Result.Ok(true)\n",
            "fn if_condition(n: int) -> Result[int, string]:\n",
            "    if quantity_bool(n)? :\n",
            "        return Result.Ok(1)\n",
            "    return Result.Ok(0)\n",
            "fn while_condition(n: int) -> Result[int, string]:\n",
            "    var i = 0\n",
            "    while i < 2 and quantity_bool(n)? :\n",
            "        i += 1\n",
            "    return Result.Ok(i)\n",
            "fn exercise():\n",
            "    match match_propagated(-2):\n",
            "        case Result.Ok(value):\n",
            "            print(value)\n",
            "        case Result.Err(reason):\n",
            "            print(reason)\n",
            "    match match_propagated(-1):\n",
            "        case Result.Ok(value):\n",
            "            print(value)\n",
            "        case Result.Err(reason):\n",
            "            print(reason)\n",
            "    match match_propagated(5):\n",
            "        case Result.Ok(value):\n",
            "            print(value)\n",
            "        case Result.Err(reason):\n",
            "            print(reason)\n",
            "    match if_condition(-1):\n",
            "        case Result.Ok(value):\n",
            "            print(value)\n",
            "        case Result.Err(reason):\n",
            "            print(reason)\n",
            "    match while_condition(3):\n",
            "        case Result.Ok(value):\n",
            "            print(value)\n",
            "        case Result.Err(reason):\n",
            "            print(reason)\n",
            "    match while_condition(-1):\n",
            "        case Result.Ok(value):\n",
            "            print(value)\n",
            "        case Result.Err(reason):\n",
            "            print(reason)\n",
            "fn main():\n",
            "    let base = live_allocations()\n",
            "    exercise()\n",
            "    print(live_allocations() - base)\n",
        ),
        "outer-err\ninner-err\n5\nnegative quantity\n2\nnegative quantity\n0\n",
    );
}

#[test]
fn propagation_in_assignments_and_receivers() {
    assert_stdout(
        "assignments-and-receivers",
        concat!(
            "struct Box:\n",
            "    value: int\n",
            "\n",
            "    fn get(self) -> int:\n",
            "        return self.value\n",
            "fn quantity(n: int) -> Result[int, string]:\n",
            "    if n < 0:\n",
            "        return Result.Err(\"negative quantity\")\n",
            "    return Result.Ok(n)\n",
            "fn make_box(n: int) -> Result[Box, string]:\n",
            "    let value = quantity(n)?\n",
            "    return Result.Ok(Box { value: value + 40 })\n",
            "fn use_receiver(n: int) -> Result[int, string]:\n",
            "    let value = make_box(n)?.get()\n",
            "    return Result.Ok(value)\n",
            "fn use_field(n: int) -> Result[int, string]:\n",
            "    return Result.Ok(make_box(n)?.value)\n",
            "fn assign_field(n: int) -> Result[int, string]:\n",
            "    var bx = Box { value: 0 }\n",
            "    bx.value = quantity(n)?\n",
            "    return Result.Ok(bx.value)\n",
            "fn assign_index(n: int) -> Result[int, string]:\n",
            "    var values: [int; 2] = [0, 0]\n",
            "    values[quantity(n)? - 1] = 7\n",
            "    return Result.Ok(values[0] + values[1])\n",
            "fn exercise():\n",
            "    match use_receiver(2):\n",
            "        case Result.Ok(value):\n",
            "            print(value)\n",
            "        case Result.Err(reason):\n",
            "            print(reason)\n",
            "    match use_field(-1):\n",
            "        case Result.Ok(value):\n",
            "            print(value)\n",
            "        case Result.Err(reason):\n",
            "            print(reason)\n",
            "    match assign_field(4):\n",
            "        case Result.Ok(value):\n",
            "            print(value)\n",
            "        case Result.Err(reason):\n",
            "            print(reason)\n",
            "    match assign_index(1):\n",
            "        case Result.Ok(value):\n",
            "            print(value)\n",
            "        case Result.Err(reason):\n",
            "            print(reason)\n",
            "    match assign_index(-1):\n",
            "        case Result.Ok(value):\n",
            "            print(value)\n",
            "        case Result.Err(reason):\n",
            "            print(reason)\n",
            "fn main():\n",
            "    let base = live_allocations()\n",
            "    exercise()\n",
            "    print(live_allocations() - base)\n",
        ),
        "42\nnegative quantity\n4\n7\nnegative quantity\n0\n",
    );
}

#[test]
fn propagation_transfers_aggregate_payloads_and_clone_operands() {
    assert_stdout(
        "aggregate-payloads",
        concat!(
            "struct Holder:\n",
            "    first: string\n",
            "    value: int\n",
            "fn quantity(n: int) -> Result[int, string]:\n",
            "    if n < 0:\n",
            "        return Result.Err(\"negative quantity\")\n",
            "    return Result.Ok(n)\n",
            "fn fail_holder(n: int) -> Result[int, Holder]:\n",
            "    if n < 0:\n",
            "        return Result.Err(Holder { first: \"err-text\", value: 9 })\n",
            "    return Result.Ok(n)\n",
            "fn propagate_holder(n: int) -> Result[string, Holder]:\n",
            "    let value = fail_holder(n)?\n",
            "    return Result.Ok(to_string(value))\n",
            "fn clone_propagate(value: Result[int, string]) -> Result[int, string]:\n",
            "    let taken_value = clone(value)?\n",
            "    return Result.Ok(taken_value + 1)\n",
            "fn make_array(n: int) -> Result[[int; 2], string]:\n",
            "    let value = quantity(n)?\n",
            "    return Result.Ok([value, value + 10])\n",
            "fn sum_array(n: int) -> Result[int, string]:\n",
            "    let values = make_array(n)?\n",
            "    return Result.Ok(values[0] + values[1])\n",
            "fn exercise():\n",
            "    match propagate_holder(-1):\n",
            "        case Result.Ok(text):\n",
            "            print(text)\n",
            "        case Result.Err(holder):\n",
            "            print(holder.first)\n",
            "            print(holder.value)\n",
            "    match propagate_holder(5):\n",
            "        case Result.Ok(text):\n",
            "            print(text)\n",
            "        case Result.Err(holder):\n",
            "            print(holder.first)\n",
            "    var outcome: Result[int, string] = Result.Err(\"clone-err\")\n",
            "    match clone_propagate(outcome):\n",
            "        case Result.Ok(value):\n",
            "            print(value)\n",
            "        case Result.Err(reason):\n",
            "            print(reason)\n",
            "    match outcome:\n",
            "        case Result.Ok(value):\n",
            "            print(value)\n",
            "        case Result.Err(reason):\n",
            "            print(reason)\n",
            "    match sum_array(3):\n",
            "        case Result.Ok(value):\n",
            "            print(value)\n",
            "        case Result.Err(reason):\n",
            "            print(reason)\n",
            "fn main():\n",
            "    let base = live_allocations()\n",
            "    exercise()\n",
            "    print(live_allocations() - base)\n",
        ),
        "err-text\n9\n5\nclone-err\nclone-err\n16\n0\n",
    );
}

#[test]
fn fresh_literal_returns_evaluate_payloads_once() {
    // P3.39 return site: fresh `Result`/`Option` literals returned
    // directly (including a nested `Result[Option[int], int]` and
    // struct/array aggregate payloads) evaluate each traced payload
    // exactly once, and the fresh call results are then dispatched
    // exactly once at `match` and at `?` in the caller.
    assert_stdout(
        "fresh-returns",
        concat!(
            "struct Pair:\n",
            "    first: int\n",
            "    second: int\n",
            "\n",
            "fn traced(label: string, n: int) -> int:\n",
            "    print(label)\n",
            "    return n\n",
            "\n",
            "fn ok_value(n: int) -> Result[int, int]:\n",
            "    return Result.Ok(traced(\"ok-return\", n))\n",
            "\n",
            "fn err_value(n: int) -> Result[int, int]:\n",
            "    return Result.Err(traced(\"err-return\", n))\n",
            "\n",
            "fn propagated(n: int) -> Result[int, int]:\n",
            "    let value = ok_value(n)?\n",
            "    return Result.Ok(value + 1)\n",
            "\n",
            "fn maybe_value(n: int) -> Option[int]:\n",
            "    if n < 0:\n",
            "        return Option.None\n",
            "    return Option.Some(traced(\"some-return\", n))\n",
            "\n",
            "fn pair_value(n: int) -> Result[Pair, int]:\n",
            "    return Result.Ok(Pair { first: traced(\"pair-first\", n), second: traced(\"pair-second\", n + 1) })\n",
            "\n",
            "fn array_value(n: int) -> Result[[int; 2], int]:\n",
            "    return Result.Ok([traced(\"arr\", n), n + 10])\n",
            "\n",
            "fn wrapped_value(n: int) -> Result[Option[int], int]:\n",
            "    if n == 0:\n",
            "        return Result.Ok(Option.None)\n",
            "    return Result.Ok(Option.Some(traced(\"nested-return\", n)))\n",
            "\n",
            "fn exercise():\n",
            "    match ok_value(7):\n",
            "        case Result.Ok(value):\n",
            "            print(value)\n",
            "        case Result.Err(code):\n",
            "            print(code)\n",
            "    match err_value(9):\n",
            "        case Result.Ok(value):\n",
            "            print(value)\n",
            "        case Result.Err(code):\n",
            "            print(code)\n",
            "    match propagated(7):\n",
            "        case Result.Ok(value):\n",
            "            print(value)\n",
            "        case Result.Err(code):\n",
            "            print(code)\n",
            "    match maybe_value(3):\n",
            "        case Option.Some(value):\n",
            "            print(value)\n",
            "        case Option.None:\n",
            "            print(0)\n",
            "    match maybe_value(-1):\n",
            "        case Option.Some(value):\n",
            "            print(value)\n",
            "        case Option.None:\n",
            "            print(0)\n",
            "    match pair_value(7):\n",
            "        case Result.Ok(pair):\n",
            "            print(pair.first)\n",
            "            print(pair.second)\n",
            "        case Result.Err(code):\n",
            "            print(code)\n",
            "    match array_value(3):\n",
            "        case Result.Ok(values):\n",
            "            print(values[0] + values[1])\n",
            "        case Result.Err(code):\n",
            "            print(code)\n",
            "    match wrapped_value(4):\n",
            "        case Result.Ok(maybe):\n",
            "            match maybe:\n",
            "                case Option.Some(value):\n",
            "                    print(value)\n",
            "                case Option.None:\n",
            "                    print(0)\n",
            "        case Result.Err(code):\n",
            "            print(code)\n",
            "    match wrapped_value(0):\n",
            "        case Result.Ok(maybe):\n",
            "            match maybe:\n",
            "                case Option.Some(value):\n",
            "                    print(value)\n",
            "                case Option.None:\n",
            "                    print(0)\n",
            "        case Result.Err(code):\n",
            "            print(code)\n",
            "\n",
            "fn main():\n",
            "    let base = live_allocations()\n",
            "    exercise()\n",
            "    print(live_allocations() - base)\n",
        ),
        "ok-return\n7\nerr-return\n9\nok-return\n8\nsome-return\n3\n0\n\
         pair-first\npair-second\n7\n8\narr\n16\nnested-return\n4\n0\n0\n",
    );
}

#[test]
fn fresh_stores_transfer_into_aggregates_once() {
    // P3.39 store site: fresh literals stored into struct-literal
    // fields (one of them `Result[void, int]`), a fresh call result
    // and a fresh literal stored by field assignment, and a fresh
    // nested enum payload evaluate each traced payload exactly
    // once. Matching the stored projections afterwards does not
    // consume them: both projections stay reusable.
    assert_stdout(
        "fresh-stores",
        concat!(
            "struct Holder:\n",
            "    outcome: Result[int, int]\n",
            "    maybe: Option[int]\n",
            "    done: Result[void, int]\n",
            "\n",
            "fn traced(label: string, n: int) -> int:\n",
            "    print(label)\n",
            "    return n\n",
            "\n",
            "fn make_outcome(n: int) -> Result[int, int]:\n",
            "    if n < 0:\n",
            "        return Result.Err(traced(\"err-store\", 0 - n))\n",
            "    return Result.Ok(traced(\"ok-store\", n))\n",
            "\n",
            "fn exercise():\n",
            "    var holder = Holder { outcome: Result.Ok(traced(\"lit-ok\", 7)), maybe: Option.Some(traced(\"lit-some\", 3)), done: Result.Ok() }\n",
            "    match holder.outcome:\n",
            "        case Result.Ok(value):\n",
            "            print(value)\n",
            "        case Result.Err(code):\n",
            "            print(code)\n",
            "    match holder.maybe:\n",
            "        case Option.Some(value):\n",
            "            print(value)\n",
            "        case Option.None:\n",
            "            print(0)\n",
            "    match holder.done:\n",
            "        case Result.Ok():\n",
            "            print(1)\n",
            "        case Result.Err(code):\n",
            "            print(code)\n",
            "    holder.outcome = make_outcome(-4)\n",
            "    match holder.outcome:\n",
            "        case Result.Ok(value):\n",
            "            print(value)\n",
            "        case Result.Err(code):\n",
            "            print(code)\n",
            "    holder.maybe = Option.None\n",
            "    match holder.maybe:\n",
            "        case Option.Some(value):\n",
            "            print(value)\n",
            "        case Option.None:\n",
            "            print(0)\n",
            "    holder.done = Result.Err(traced(\"lit-err\", 9))\n",
            "    match holder.done:\n",
            "        case Result.Ok():\n",
            "            print(1)\n",
            "        case Result.Err(code):\n",
            "            print(code)\n",
            "    var boxed: Result[Option[int], int] = Result.Ok(Option.Some(traced(\"nested-store\", 5)))\n",
            "    match boxed:\n",
            "        case Result.Ok(maybe):\n",
            "            match maybe:\n",
            "                case Option.Some(value):\n",
            "                    print(value)\n",
            "                case Option.None:\n",
            "                    print(0)\n",
            "        case Result.Err(code):\n",
            "            print(code)\n",
            "    match holder.maybe:\n",
            "        case Option.Some(value):\n",
            "            print(value)\n",
            "        case Option.None:\n",
            "            print(8)\n",
            "    match holder.outcome:\n",
            "        case Result.Ok(value):\n",
            "            print(value)\n",
            "        case Result.Err(code):\n",
            "            print(code + 100)\n",
            "\n",
            "fn main():\n",
            "    let base = live_allocations()\n",
            "    exercise()\n",
            "    print(live_allocations() - base)\n",
        ),
        "lit-ok\nlit-some\n7\n3\n1\nerr-store\n4\n0\nlit-err\n9\n\
         nested-store\n5\n8\n104\n0\n",
    );
}

#[test]
fn named_and_projected_copy_sources_stay_reusable() {
    // P3.39 non-fresh side: a named Copy `Result` propagates twice
    // and still matches afterwards, a Copy field projection
    // propagates twice without consuming the holder, and storing a
    // named Copy value into a struct field leaves the named source
    // reusable. Only the production fresh-transfer sites may
    // consume; these paths keep the existing Copy semantics.
    assert_stdout(
        "copy-reuse",
        concat!(
            "struct Holder:\n",
            "    outcome: Result[int, int]\n",
            "    maybe: Option[int]\n",
            "\n",
            "fn traced(label: string, n: int) -> int:\n",
            "    print(label)\n",
            "    return n\n",
            "\n",
            "fn propagate_twice(n: int) -> Result[int, int]:\n",
            "    let named: Result[int, int] = Result.Ok(traced(\"named\", n))\n",
            "    let first = named?\n",
            "    let second = named?\n",
            "    match named:\n",
            "        case Result.Ok(value):\n",
            "            print(value)\n",
            "        case Result.Err(code):\n",
            "            print(code)\n",
            "    return Result.Ok(first + second)\n",
            "\n",
            "fn propagate_projection(n: int) -> Result[int, int]:\n",
            "    var holder = Holder { outcome: Result.Ok(traced(\"proj\", n)), maybe: Option.Some(3) }\n",
            "    let first = holder.outcome?\n",
            "    let second = holder.outcome?\n",
            "    holder.outcome = Result.Err(traced(\"proj-err\", 9))\n",
            "    match holder.outcome:\n",
            "        case Result.Ok(value):\n",
            "            print(value)\n",
            "        case Result.Err(code):\n",
            "            print(code)\n",
            "    match holder.maybe:\n",
            "        case Option.Some(value):\n",
            "            print(value)\n",
            "        case Option.None:\n",
            "            print(0)\n",
            "    return Result.Ok(first + second)\n",
            "\n",
            "fn propagate_named_err(n: int) -> Result[int, int]:\n",
            "    let named: Result[int, int] = Result.Err(traced(\"named-err\", n))\n",
            "    let value = named?\n",
            "    return Result.Ok(value)\n",
            "\n",
            "fn exercise():\n",
            "    match propagate_twice(7):\n",
            "        case Result.Ok(value):\n",
            "            print(value)\n",
            "        case Result.Err(code):\n",
            "            print(code)\n",
            "    match propagate_projection(4):\n",
            "        case Result.Ok(value):\n",
            "            print(value)\n",
            "        case Result.Err(code):\n",
            "            print(code)\n",
            "    match propagate_named_err(9):\n",
            "        case Result.Ok(value):\n",
            "            print(value)\n",
            "        case Result.Err(code):\n",
            "            print(code)\n",
            "    let source: Result[int, int] = Result.Ok(6)\n",
            "    var holder = Holder { outcome: source, maybe: Option.None }\n",
            "    match holder.outcome:\n",
            "        case Result.Ok(value):\n",
            "            print(value)\n",
            "        case Result.Err(code):\n",
            "            print(code)\n",
            "    match source:\n",
            "        case Result.Ok(value):\n",
            "            print(value)\n",
            "        case Result.Err(code):\n",
            "            print(code)\n",
            "\n",
            "fn main():\n",
            "    let base = live_allocations()\n",
            "    exercise()\n",
            "    print(live_allocations() - base)\n",
        ),
        "named\n7\n14\nproj\nproj-err\n9\n3\n8\nnamed-err\n9\n6\n6\n0\n",
    );
}

#[test]
fn fresh_void_results_match_and_propagate() {
    // P3.39 void success: a fresh `Result[void, int]` call result
    // (fresh `Ok()` / traced fresh `Err(...)` literals in the
    // callee) matches directly, propagates as a statement on both
    // paths, and the `Err` exit cleans up the live owned local
    // while skipping the statements after the `?`.
    assert_stdout(
        "fresh-void",
        concat!(
            "fn traced(label: string, n: int) -> int:\n",
            "    print(label)\n",
            "    return n\n",
            "\n",
            "fn perform(n: int) -> Result[void, int]:\n",
            "    if n < 0:\n",
            "        return Result.Err(traced(\"void-err\", 0 - n))\n",
            "    print(\"void-ok\")\n",
            "    return Result.Ok()\n",
            "\n",
            "fn run_ok(n: int) -> Result[int, int]:\n",
            "    perform(n)?\n",
            "    print(\"continued\")\n",
            "    return Result.Ok(traced(\"after-void\", n))\n",
            "\n",
            "fn run_err(n: int) -> Result[int, int]:\n",
            "    let marker = \"owned-marker\"\n",
            "    print(marker)\n",
            "    perform(n)?\n",
            "    print(\"unreached\")\n",
            "    return Result.Ok(1)\n",
            "\n",
            "fn exercise():\n",
            "    match perform(3):\n",
            "        case Result.Ok():\n",
            "            print(1)\n",
            "        case Result.Err(code):\n",
            "            print(code)\n",
            "    match perform(-4):\n",
            "        case Result.Ok():\n",
            "            print(1)\n",
            "        case Result.Err(code):\n",
            "            print(code)\n",
            "    match run_ok(7):\n",
            "        case Result.Ok(value):\n",
            "            print(value)\n",
            "        case Result.Err(code):\n",
            "            print(code)\n",
            "    match run_err(9):\n",
            "        case Result.Ok(value):\n",
            "            print(value)\n",
            "        case Result.Err(code):\n",
            "            print(code)\n",
            "    match run_err(-9):\n",
            "        case Result.Ok(value):\n",
            "            print(value)\n",
            "        case Result.Err(code):\n",
            "            print(code)\n",
            "\n",
            "fn main():\n",
            "    let base = live_allocations()\n",
            "    exercise()\n",
            "    print(live_allocations() - base)\n",
        ),
        "void-ok\n1\nvoid-err\n4\nvoid-ok\ncontinued\nafter-void\n7\n\
         owned-marker\nvoid-ok\nunreached\n1\nowned-marker\nvoid-err\n9\n0\n",
    );
}

#[test]
fn fresh_transfer_postconditions_run_on_propagated_err() {
    // P3.39 contracts: a guarded `Result.Err` clause runs exactly
    // once on the shared exit path when a fresh call result
    // propagates its `Err` through `?`, and a guarded `Result.Ok`
    // clause runs on an explicit fresh-literal `Ok` return; the
    // non-matching guard is skipped without evaluating it, and the
    // passing controls deliver the payload to the caller.
    let propagated = concat!(
        "fn fail() -> Result[int, int]:\n",
        "    return Result.Err(9)\n",
        "\n",
        "fn climb(n: int) -> Result[int, int]:\n",
        "    ensures Result.Err: n > 0\n",
        "    ensures n >= 0\n",
        "    let value = fail()?\n",
        "    return Result.Ok(value)\n",
        "\n",
        "fn main():\n",
        "    print(\"before\")\n",
        "    match climb(0):\n",
        "        case Result.Ok(value):\n",
        "            print(value)\n",
        "        case Result.Err(code):\n",
        "            print(code)\n",
        "    print(\"after\")\n",
    );
    assert_postcondition_failure(
        propagated,
        "fresh-propagated-err-guard",
        "before\n",
        "climb",
        5,
        5,
    );
    let propagated_ok = propagated.replace("climb(0)", "climb(2)");
    assert_stdout(
        "fresh-propagated-err-guard-control",
        &propagated_ok,
        "before\n9\nafter\n",
    );

    let signed = concat!(
        "fn signed(n: int) -> Result[int, int]:\n",
        "    ensures Result.Ok: n > 0\n",
        "    ensures Result.Err: n < 0\n",
        "    if n < 0:\n",
        "        return Result.Err(0 - n)\n",
        "    return Result.Ok(n)\n",
        "\n",
        "fn main():\n",
        "    print(\"before\")\n",
        "    match signed(0):\n",
        "        case Result.Ok(value):\n",
        "            print(value)\n",
        "        case Result.Err(code):\n",
        "            print(code)\n",
        "    print(\"after\")\n",
    );
    assert_postcondition_failure(signed, "fresh-ok-guard-failure", "before\n", "signed", 2, 5);
    let signed_err = signed.replace("signed(0)", "signed(-3)");
    assert_stdout("fresh-ok-guard-control", &signed_err, "before\n3\nafter\n");
}

#[test]
fn fresh_transfer_traps_keep_categories_and_spans() {
    // P3.39 traps: a division trap in the matching `Result.Err`
    // guard on a propagated `Err` exit, in a fresh literal return
    // payload (postconditions never run), and in a fresh literal
    // payload stored into a struct field each keep the division
    // category and the trapping subexpression span on both
    // backends, with only the effects before the trap visible.
    let guard_trap = concat!(
        "fn fail() -> Result[int, int]:\n",
        "    return Result.Err(9)\n",
        "\n",
        "fn climb(n: int) -> Result[int, int]:\n",
        "    ensures n >= 0\n",
        "    ensures Result.Err: 10 / n > 0\n",
        "    let value = fail()?\n",
        "    return Result.Ok(value)\n",
        "\n",
        "fn main():\n",
        "    print(\"before\")\n",
        "    match climb(0):\n",
        "        case Result.Ok(value):\n",
        "            print(value)\n",
        "        case Result.Err(code):\n",
        "            print(code)\n",
    );
    assert_trap_failure(
        guard_trap,
        "fresh-propagated-guard-trap",
        "before\n",
        TrapKind::DivideByZero,
        6,
        25,
    );
    let guard_ok = guard_trap.replace("climb(0)", "climb(2)");
    assert_stdout(
        "fresh-propagated-guard-trap-control",
        &guard_ok,
        "before\n9\n",
    );

    let return_trap = concat!(
        "fn scaled(n: int) -> Result[int, int]:\n",
        "    ensures false\n",
        "    print(\"payload\")\n",
        "    return Result.Ok(10 / n)\n",
        "\n",
        "fn main():\n",
        "    print(\"before\")\n",
        "    match scaled(0):\n",
        "        case Result.Ok(value):\n",
        "            print(value)\n",
        "        case Result.Err(code):\n",
        "            print(code)\n",
    );
    assert_trap_failure(
        return_trap,
        "fresh-return-payload-trap",
        "before\npayload\n",
        TrapKind::DivideByZero,
        4,
        22,
    );
    let return_ok = return_trap
        .replace("ensures false", "ensures true")
        .replace("scaled(0)", "scaled(2)");
    assert_stdout(
        "fresh-return-payload-trap-control",
        &return_ok,
        "before\npayload\n5\n",
    );

    let store_trap = concat!(
        "struct Holder:\n",
        "    first: int\n",
        "    outcome: Result[int, int]\n",
        "\n",
        "fn traced(label: string, n: int) -> int:\n",
        "    print(label)\n",
        "    return n\n",
        "\n",
        "fn build(n: int) -> int:\n",
        "    let holder = Holder { first: traced(\"fields\", 1), outcome: Result.Ok(10 / n) }\n",
        "    match holder.outcome:\n",
        "        case Result.Ok(value):\n",
        "            return value\n",
        "        case Result.Err(code):\n",
        "            return code\n",
        "\n",
        "fn main():\n",
        "    print(\"before\")\n",
        "    print(build(0))\n",
    );
    assert_trap_failure(
        store_trap,
        "fresh-store-payload-trap",
        "before\nfields\n",
        TrapKind::DivideByZero,
        10,
        74,
    );
    let store_ok = store_trap.replace("build(0)", "build(2)");
    assert_stdout(
        "fresh-store-payload-trap-control",
        &store_ok,
        "before\nfields\n5\n",
    );
}

#[test]
fn negative_fixtures_keep_stable_codes_and_no_artifact() {
    assert_fixture_codes("invalid_non_result.yom", &["E2005"]);
    assert_fixture_codes("invalid_option.yom", &["E2005"]);
    assert_fixture_codes("invalid_lookalike.yom", &["E2005"]);
    assert_fixture_codes("invalid_error_mismatch.yom", &["E2005"]);
    assert_fixture_codes("invalid_return_type.yom", &["E2005"]);
    assert_fixture_codes("invalid_void_function.yom", &["E2005"]);
    assert_fixture_codes("invalid_borrowed.yom", &["E2001"]);
    assert_fixture_codes("invalid_projection.yom", &["E2001"]);
    assert_fixture_codes("invalid_moved_reuse.yom", &["E2001"]);
    assert_fixture_codes("invalid_contract.yom", &["E2013"]);
    assert_fixture_codes("invalid_missing_context.yom", &["E2006"]);
    assert_fixture_codes("invalid_void_use.yom", &["E2005"]);
    assert_fixture_codes("invalid_test_context.yom", &["E2005"]);
    assert_fixture_codes("invalid_default_context.yom", &["E2005"]);
    assert_fixture_codes("invalid_syntax.yom", &["E1104"]);
}

#[test]
fn negative_messages_name_the_operand_and_the_fix() {
    let cases: [(&str, &str); 4] = [
        ("invalid_option.yom", "Option` has no error to return"),
        ("invalid_error_mismatch.yom", "propagates error type `bool`"),
        (
            "invalid_borrowed.yom",
            "cannot propagate borrowed parameter",
        ),
        (
            "invalid_missing_context.yom",
            "requires a concrete expected type",
        ),
    ];
    for (fixture, needle) in cases {
        let path = fixtures_dir().join(fixture);
        let (_codes, messages, _internal) = check_path_codes(&path);
        assert!(
            messages.iter().any(|message| message.contains(needle)),
            "{fixture}: expected a message containing `{needle}`, got {messages:?}"
        );
    }
}

#[test]
fn excessive_propagation_depth_is_one_e1108_without_internal_error() {
    let source = format!(
        "fn main():\n    let value = result{}\n    print(1)\n",
        "?".repeat(200)
    );
    assert_source_codes(&source, "excessive-propagation-depth", &["E1108"]);
}
