//! P3.10 driver tests: postfix `?` propagation (ADR-018) executes
//! identically in the interpreter and native backends — success
//! continuation and the Err early return both take the ordinary
//! return path (cleanup plus `ensures`, skipped later effects,
//! partially built aggregates dropped safely, transferred payloads
//! never dropped) — and invalid propagation keeps stable user
//! diagnostics with no artifact.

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
