//! P3.08 driver tests: concrete `Option[T]` specializations execute
//! identically in the interpreter and native backends with leak-free
//! exits, and negative programs keep stable user diagnostics with no
//! artifact (ADR-016).

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use yom_driver::{build_file, check_file};
use yom_hir::lower_module as lower_hir;
use yom_lexer::lex;
use yom_mir::{
    ExecutionOutcome, ExecutionResult, Interpreter, VerifiedMir, lower_module, verify_module,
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
        .join("option")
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
            "yom-option-{label}-{}-{counter}",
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
    let id = sources.add_file("option.yom", source);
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
    assert_fixture_stdout("valid.yom", "7\n0\n7\n0\n");
}

#[test]
fn owned_string_extraction_and_empty_move() {
    assert_fixture_stdout("valid_string.yom", "hello\n\n0\n");
}

#[test]
fn nested_clone_assignment_fields_and_returns() {
    assert_fixture_stdout("valid_nested.yom", "9\n4\n-1\n3\n0\n0\nseed\nseed\n0\n");
}

#[test]
fn bundled_math_combines_with_option_specializations() {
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
fn user_option_enum_shadows_the_fallback() {
    assert_fixture_stdout("valid_shadow.yom", "user\n\n0\n");
}

#[test]
fn local_named_option_shadows_the_fallback() {
    assert_fixture_stdout("valid_local_shadow.yom", "42\n21\n");
}

#[test]
fn none_with_empty_call_spelling() {
    assert_stdout(
        "none-call-spelling",
        concat!(
            "fn show(value: Option[int]) -> int:\n",
            "    match value:\n",
            "        case Option.Some(n):\n",
            "            return n\n",
            "        case Option.None:\n",
            "            return 0\n",
            "fn main():\n",
            "    let missing: Option[int] = Option.None()\n",
            "    print(show(missing))\n",
        ),
        "0\n",
    );
}

#[test]
fn negative_fixtures_keep_stable_codes_and_no_artifact() {
    assert_fixture_codes("invalid_none_context.yom", &["E2006"]);
    assert_fixture_codes("invalid_some_arity.yom", &["E2010"]);
    assert_fixture_codes("invalid_some_payload.yom", &["E2005"]);
    assert_fixture_codes("invalid_match_missing_none.yom", &["E2022"]);
    assert_fixture_codes("invalid_borrowed_match.yom", &["E2001"]);
    assert_fixture_codes("invalid_moved_reuse.yom", &["E2001"]);
    assert_fixture_codes("invalid_recursive.yom", &["E2017"]);
    assert_fixture_codes("invalid_array_element.yom", &["E2006"]);
    assert_fixture_codes("invalid_bare_option_type.yom", &["E2006"]);
    assert_fixture_codes("invalid_option_type_arity.yom", &["E2006"]);
    assert_fixture_codes("invalid_void_payload.yom", &["E2006"]);
    assert_fixture_codes("invalid_nested_none.yom", &["E2006"]);
    assert_fixture_codes("invalid_shadow_type_args.yom", &["E2006"]);
    assert_fixture_codes("invalid_unknown_variant.yom", &["E2022"]);
    // Unsupported generic application (`Sequence[int]` is not a
    // compiler-known constructor); `Result[int, string]` is valid
    // since P3.09 and covered by the result fixtures instead.
    assert_fixture_codes("invalid_unsupported_application.yom", &["E2006"]);
    // Round-1 regression: a parameter/local named `Option` lexically
    // shadows the fallback in pattern position. The qualifier resolves
    // to a non-enum symbol, which must not be conflated with true
    // absence: each arm is E2022 ("not an enum type") and the two
    // uncovered variants are E2022 (non-exhaustive), with no internal
    // diagnostic and no artifact (asserted by the helper).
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
        "Option[".repeat(200),
        "]".repeat(200)
    );
    assert_source_codes(&nested, "excessive-nesting", &["E1108"]);
}

#[test]
fn option_construction_in_a_contract_is_impure() {
    assert_source_codes(
        concat!(
            "fn f(value: int) -> int:\n",
            "    ensures Option.Some(value)\n",
            "    return value\n",
            "fn main():\n",
            "    print(f(1))\n",
        ),
        "contract-purity",
        &["E2013"],
    );
}
