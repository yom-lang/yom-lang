//! P3.09 driver tests: concrete `Result[T, E]` specializations
//! execute identically in the interpreter and native backends with
//! leak-free exits, and negative programs keep stable user
//! diagnostics with no artifact (ADR-016).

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
        .join("result")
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
            "yom-result-{label}-{}-{counter}",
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
    let id = sources.add_file("result.yom", source);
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
    assert_fixture_stdout("valid.yom", "7\n3\n1\nbad\n0\n");
}

#[test]
fn owned_string_payloads_on_each_side_and_together() {
    assert_fixture_stdout(
        "valid_string.yom",
        "ok-text\n9\nerr-text\n4\nboth-ok\nboth-err\ncloned\ncloned\n0\n",
    );
}

#[test]
fn nested_clone_assignment_fields_and_returns() {
    assert_fixture_stdout(
        "valid_nested.yom",
        "9\nfield-err\n2\n4\n-1\n-2\n7\n-8\n5\n6\n6\n6\n0\n0\n",
    );
}

#[test]
fn both_result_branches_return_through_ensures() {
    // `quantity` itself carries a postcondition that both explicit
    // returns pass through (Err for -1, Ok for 7); `magnitude` adds
    // its own int postcondition on top of each arm's return.
    assert_fixture_stdout("valid_ensures.yom", "negative\n0\n7\n0\n");
}

#[test]
fn postcondition_failure_on_ok_and_err_returns_matches_both_backends() {
    // The Ok explicit return violates quantity's own postcondition
    // (`ensures n < 0` at line 2): quantity(7) traps before the
    // match arm or the trailing print can run.
    assert_postcondition_failure(
        concat!(
            "fn quantity(n: int) -> Result[int, string]:\n",
            "    ensures n < 0\n",
            "    if n < 0:\n",
            "        return Result.Err(\"negative\")\n",
            "    return Result.Ok(n)\n",
            "\n",
            "fn main():\n",
            "    print(\"before\")\n",
            "    match quantity(7):\n",
            "        case Result.Ok(value):\n",
            "            print(value)\n",
            "        case Result.Err(reason):\n",
            "            print(reason)\n",
            "    print(\"after\")\n",
        ),
        "postcondition-ok-return",
        "before\n",
        "quantity",
        2,
        5,
    );
    // The Err explicit return violates quantity's own postcondition
    // (`ensures n >= 0` at line 2): quantity(-1) traps the same way.
    assert_postcondition_failure(
        concat!(
            "fn quantity(n: int) -> Result[int, string]:\n",
            "    ensures n >= 0\n",
            "    if n < 0:\n",
            "        return Result.Err(\"negative\")\n",
            "    return Result.Ok(n)\n",
            "\n",
            "fn main():\n",
            "    print(\"before\")\n",
            "    match quantity(-1):\n",
            "        case Result.Ok(value):\n",
            "            print(value)\n",
            "        case Result.Err(reason):\n",
            "            print(reason)\n",
            "    print(\"after\")\n",
        ),
        "postcondition-err-return",
        "before\n",
        "quantity",
        2,
        5,
    );
}

#[test]
fn bundled_math_combines_with_result_specializations() {
    // Native path through the full driver merge (entry synthetics must
    // not collide with bundled-module symbols); interpreter parity for
    // the merged module is covered by the `modules` unit test.
    let source = fs::read_to_string(fixtures_dir().join("valid_math.yom")).expect("fixture");
    let temp = TempDir::new("valid-math");
    let path = temp.write("program.yom", &source);
    let executable = temp.join(&executable_name("program-bin"));
    let outcome = build_file(&path, &executable);
    assert!(
        !outcome.has_errors(),
        "build failed: {:?}",
        outcome.diagnostics
    );
    let native = Command::new(&executable).output().expect("binary runs");
    assert_eq!(native.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&native.stdout),
        "3\n9\n0\n",
        "native stdout"
    );
    assert!(
        String::from_utf8_lossy(&native.stderr).is_empty(),
        "native stderr"
    );
}

#[test]
fn user_result_enum_shadows_the_fallback() {
    assert_fixture_stdout("valid_shadow.yom", "user\nuser-bad\n0\n");
}

#[test]
fn local_named_result_shadows_the_fallback() {
    assert_fixture_stdout("valid_local_shadow.yom", "42\n21\n");
}

#[test]
fn bare_unit_ok_spellings_agree() {
    assert_stdout(
        "unit-ok-spellings",
        concat!(
            "fn show(value: Result[void, int]) -> int:\n",
            "    match value:\n",
            "        case Result.Ok:\n",
            "            return 1\n",
            "        case Result.Err(n):\n",
            "            return n\n",
            "fn main():\n",
            "    let bare: Result[void, int] = Result.Ok\n",
            "    let called: Result[void, int] = Result.Ok()\n",
            "    print(show(bare))\n",
            "    print(show(called))\n",
            "    print(show(Result.Err(5)))\n",
        ),
        "1\n1\n5\n",
    );
}

#[test]
fn direct_construction_temporary_argument_is_leak_free() {
    assert_stdout(
        "direct-result-temp",
        concat!(
            "fn show(value: Result[int, int]) -> int:\n",
            "    match value:\n",
            "        case Result.Ok(n):\n",
            "            return n\n",
            "        case Result.Err(n):\n",
            "            return n\n",
            "fn main():\n",
            "    let base = live_allocations()\n",
            "    print(show(Result.Err(4)))\n",
            "    print(live_allocations() - base)\n",
        ),
        "4\n0\n",
    );
}

#[test]
fn negative_fixtures_keep_stable_codes_and_no_artifact() {
    assert_fixture_codes("invalid_type_arity.yom", &["E2006"]);
    assert_fixture_codes("invalid_bare_result.yom", &["E2006"]);
    assert_fixture_codes("invalid_void_error.yom", &["E2006"]);
    assert_fixture_codes("invalid_missing_context_ok.yom", &["E2006"]);
    assert_fixture_codes("invalid_missing_context_err.yom", &["E2006"]);
    assert_fixture_codes("invalid_ok_arity.yom", &["E2010"]);
    assert_fixture_codes("invalid_err_arity.yom", &["E2010"]);
    assert_fixture_codes("invalid_ok_void_argument.yom", &["E2010"]);
    assert_fixture_codes("invalid_ok_mode.yom", &["E2010"]);
    assert_fixture_codes("invalid_err_mode.yom", &["E2010"]);
    assert_fixture_codes("invalid_ok_payload.yom", &["E2005"]);
    assert_fixture_codes("invalid_err_payload.yom", &["E2005"]);
    assert_fixture_codes("invalid_unknown_variant.yom", &["E2022"]);
    assert_fixture_codes("invalid_match_missing_err.yom", &["E2022"]);
    assert_fixture_codes("invalid_borrowed_match.yom", &["E2001"]);
    assert_fixture_codes("invalid_moved_reuse.yom", &["E2001"]);
    assert_fixture_codes("invalid_recursive.yom", &["E2017"]);
    assert_fixture_codes("invalid_recursive_enum.yom", &["E2022"]);
    assert_fixture_codes("invalid_array_element.yom", &["E2006"]);
    assert_fixture_codes("invalid_shadow_type_args.yom", &["E2006"]);
    // A parameter/local named `Result` lexically shadows the fallback
    // in pattern position: each arm is E2022 ("not an enum type") and
    // the two uncovered variants are E2022 (non-exhaustive), with no
    // internal diagnostic and no artifact (asserted by the helper).
    assert_fixture_codes(
        "invalid_shadow_param_match.yom",
        &["E2022", "E2022", "E2022", "E2022"],
    );
    assert_fixture_codes(
        "invalid_shadow_local_match.yom",
        &["E2022", "E2022", "E2022", "E2022"],
    );
}

#[test]
fn excessive_type_nesting_is_one_e1108_without_internal_error() {
    let nested = format!(
        "fn main():\n    var x: {}int{}\n    print(1)\n",
        "Result[".repeat(200),
        ", int]".repeat(200)
    );
    assert_source_codes(&nested, "excessive-nesting", &["E1108"]);
}

#[test]
fn result_construction_in_a_contract_is_impure() {
    assert_source_codes(
        concat!(
            "fn f(value: int) -> Result[int, int]:\n",
            "    ensures Result.Ok(value)\n",
            "    return Result.Ok(value)\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        "contract-purity",
        &["E2013"],
    );
}
