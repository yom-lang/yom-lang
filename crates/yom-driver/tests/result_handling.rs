//! P3.30 driver tests: mandatory `Result` handling (ADR-019).
//!
//! Valid programs execute identically in the interpreter and native
//! backends (both through the enforcing driver pipeline); invalid
//! programs keep the stable `E2025` diagnostic in human and JSON
//! rendering, with the origin as the primary span and the loss site
//! as a related location, and produce no artifact.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use yom_diagnostics::{Severity, render_human, render_json};
use yom_driver::{build_file, check_file};
use yom_hir::lower_module as lower_hir;
use yom_lexer::lex;
use yom_mir::{
    ExecutionOutcome, ExecutionResult, Interpreter, VerifiedMir, lower_module, verify_module,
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
        .join("result_handling")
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
            "yom-result-handling-{label}-{}-{counter}",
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
    let id = sources.add_file("result_handling.yom", source);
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

fn check_path(path: &Path) -> (Vec<String>, Vec<String>, bool) {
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
    let (codes, messages, internal) = check_path(&path);
    let expected: Vec<String> = expected.iter().map(|code| code.to_string()).collect();
    assert_eq!(codes, expected, "{fixture}: {messages:?}");
    assert!(!internal, "{fixture}: diagnostic must not be internal");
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
    let (codes, messages, internal) = check_path(&path);
    let expected: Vec<String> = expected.iter().map(|code| code.to_string()).collect();
    assert_eq!(codes, expected, "{label}: {messages:?}");
    assert!(!internal, "{label}: diagnostic must not be internal");
    let executable = temp.join(&executable_name("program-bin"));
    let outcome = build_file(&path, &executable);
    assert!(
        outcome.has_errors(),
        "{label}: build unexpectedly succeeded"
    );
    assert!(outcome.artifact.is_none(), "{label}: artifact produced");
}

fn messages_for(source: &str, label: &str) -> String {
    let temp = TempDir::new(label);
    let path = temp.write("program.yom", source);
    let outcome = check_file(&path);
    let human = render_human(&outcome.diagnostics, &outcome.sources);
    let json = render_json(&outcome.diagnostics, &outcome.sources);
    format!("{human}\n{json}")
}

#[test]
fn valid_fixture_matches_and_propagates_discard() {
    assert_fixture_stdout("valid.yom", "7\nbad\ndiscard\n0\n");
}

#[test]
fn invalid_fixtures_are_e2025_without_artifact() {
    assert_fixture_codes("invalid_bare.yom", &["E2025"]);
    assert_fixture_codes("invalid_void.yom", &["E2025"]);
    assert_fixture_codes("invalid_binding.yom", &["E2025"]);
    assert_fixture_codes("invalid_overwrite.yom", &["E2025"]);
    assert_fixture_codes("invalid_branch.yom", &["E2025"]);
    assert_fixture_codes("invalid_early_return.yom", &["E2025"]);
    assert_fixture_codes("invalid_loop.yom", &["E2025"]);
    assert_fixture_codes("invalid_underscore.yom", &["E2025"]);
    assert_fixture_codes("invalid_copy_callee.yom", &["E2025"]);
    assert_fixture_codes("invalid_temp_borrow.yom", &["E2025"]);
    assert_fixture_codes("invalid_nested.yom", &["E2025"]);
    assert_fixture_codes("invalid_alias_paths.yom", &["E2025"]);
    assert_fixture_codes("invalid_skipped_take.yom", &["E2025"]);
}

#[test]
fn diagnostic_text_and_json_name_origin_type_binding_and_advice() {
    let path = fixtures_dir().join("invalid_binding.yom");
    let outcome = check_file(&path);
    assert!(!outcome.internal);
    assert_eq!(outcome.diagnostics.len(), 1);
    let diagnostic = &outcome.diagnostics[0];
    assert_eq!(diagnostic.code.as_str(), "E2025");
    assert_eq!(diagnostic.severity, Severity::Error);
    assert!(diagnostic.span.is_some(), "origin is the primary span");
    assert_eq!(diagnostic.related.len(), 1, "{diagnostic:?}");
    assert!(diagnostic.related[0].span.is_some(), "loss site is related");

    let human = render_human(&outcome.diagnostics, &outcome.sources);
    assert!(human.contains("error[E2025]"), "{human}");
    assert!(human.contains("Result[int, string]"), "{human}");
    assert!(human.contains("binding `outcome`"), "{human}");
    assert!(human.contains("exhaustive `match`"), "{human}");
    assert!(human.contains("invalid_binding.yom"), "{human}");
    assert!(human.contains("-->"), "{human}");

    let json = render_json(&outcome.diagnostics, &outcome.sources);
    assert!(json.contains("\"schema_version\":1"), "{json}");
    assert!(json.contains("\"code\":\"E2025\""), "{json}");
    assert!(json.contains("\"severity\":\"error\""), "{json}");
    assert!(json.contains("Result[int, string]"), "{json}");
    assert!(json.contains("binding `outcome`"), "{json}");
    assert!(json.contains("\"related\":[{"), "{json}");
    assert!(json.contains("exhaustive `match`"), "{json}");
    assert!(json.contains("invalid_binding.yom"), "{json}");
    assert!(json.trim_end().ends_with('}'), "{json}");
}

#[test]
fn propagate_is_suggested_only_in_a_compatible_result_function() {
    // Bare call in main (void): never suggest `?`.
    let bare = messages_for(
        concat!(
            "fn make() -> Result[int, string]:\n",
            "    return Result.Ok(7)\n",
            "fn main():\n",
            "    make()\n",
            "    print(1)\n",
        ),
        "bare-no-propagate-suggestion",
    );
    assert!(bare.contains("exhaustive `match`"), "{bare}");
    assert!(!bare.contains("propagate the original call"), "{bare}");

    // Bare call in a function returning the same error type: the
    // statement-context `?` suggestion is legal there.
    assert_source_codes(
        concat!(
            "fn make() -> Result[int, string]:\n",
            "    return Result.Ok(7)\n",
            "fn f() -> Result[int, string]:\n",
            "    make()\n",
            "    return Result.Ok(1)\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        "bare-propagate-suggestion",
        &["E2025"],
    );
    let suggested = messages_for(
        concat!(
            "fn make() -> Result[int, string]:\n",
            "    return Result.Ok(7)\n",
            "fn f() -> Result[int, string]:\n",
            "    make()\n",
            "    return Result.Ok(1)\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        "bare-propagate-suggestion-text",
    );
    assert!(
        suggested.contains("propagate the original call with `?`"),
        "{suggested}"
    );

    // A different error type must never suggest propagation.
    let mismatched = messages_for(
        concat!(
            "fn make() -> Result[int, bool]:\n",
            "    return Result.Err(true)\n",
            "fn f() -> Result[int, string]:\n",
            "    make()\n",
            "    return Result.Ok(1)\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        "bare-mismatched-error",
    );
    assert!(mismatched.contains("error[E2025]"), "{mismatched}");
    assert!(
        !mismatched.contains("propagate the original call"),
        "{mismatched}"
    );
}

#[test]
fn copy_aliases_and_clone_controls() {
    assert_stdout(
        "copy-alias-clone",
        concat!(
            "fn make() -> Result[int, int]:\n",
            "    return Result.Ok(7)\n",
            "fn make_text() -> Result[string, int]:\n",
            "    return Result.Err(9)\n",
            "fn main():\n",
            "    let outcome = make()\n",
            "    let alias = outcome\n",
            "    match alias:\n",
            "        case Result.Ok(n):\n",
            "            print(n)\n",
            "        case Result.Err(n):\n",
            "            print(n)\n",
            "    var original = make_text()\n",
            "    var copied = clone(original)\n",
            "    match copied:\n",
            "        case Result.Ok(text):\n",
            "            print(text)\n",
            "        case Result.Err(code):\n",
            "            print(code)\n",
            "    match original:\n",
            "        case Result.Ok(text):\n",
            "            print(text)\n",
            "        case Result.Err(code):\n",
            "            print(code)\n",
        ),
        "7\n9\n9\n",
    );
    // Self-assignment (plain and through clone) preserves the alias.
    assert_stdout(
        "self-assignment",
        concat!(
            "fn make() -> Result[int, int]:\n",
            "    return Result.Ok(7)\n",
            "fn main():\n",
            "    var outcome = make()\n",
            "    outcome = clone(outcome)\n",
            "    outcome = outcome\n",
            "    match outcome:\n",
            "        case Result.Ok(n):\n",
            "            print(n)\n",
            "        case Result.Err(n):\n",
            "            print(n)\n",
        ),
        "7\n",
    );
}

#[test]
fn parameter_modes_are_modular() {
    assert_stdout(
        "parameter-modes",
        concat!(
            "fn make() -> Result[string, int]:\n",
            "    return Result.Err(9)\n",
            "fn make_int() -> Result[int, int]:\n",
            "    return Result.Ok(3)\n",
            "fn peek(value: Result[string, int]):\n",
            "    match clone(value):\n",
            "        case Result.Ok(text):\n",
            "            print(text)\n",
            "        case Result.Err(code):\n",
            "            print(code)\n",
            "fn sink(take value: Result[int, int]) -> int:\n",
            "    match value:\n",
            "        case Result.Ok(n):\n",
            "            return n\n",
            "        case Result.Err(n):\n",
            "            return 0 - n\n",
            "fn touch(mut value: Result[int, int]):\n",
            "    print(8)\n",
            "fn show_copy(value: Result[int, int]) -> int:\n",
            "    match value:\n",
            "        case Result.Ok(n):\n",
            "            return n\n",
            "        case Result.Err(n):\n",
            "            return n\n",
            "fn main():\n",
            "    var outcome = make()\n",
            "    peek(outcome)\n",
            "    match outcome:\n",
            "        case Result.Ok(text):\n",
            "            print(text)\n",
            "        case Result.Err(code):\n",
            "            print(code)\n",
            "    var taken: Result[int, int] = Result.Ok(4)\n",
            "    print(sink(move taken))\n",
            "    var copied: Result[int, int] = Result.Ok(5)\n",
            "    print(show_copy(copied))\n",
            "    print(show_copy(copied))\n",
            "    var mutated: Result[int, int] = Result.Ok(6)\n",
            "    touch(mut mutated)\n",
            "    match mutated:\n",
            "        case Result.Ok(n):\n",
            "            print(n)\n",
            "        case Result.Err(n):\n",
            "            print(n)\n",
            "    print(show_copy(make_int()))\n",
        ),
        "9\n9\n4\n5\n5\n8\n6\n3\n",
    );
    // A take parameter the callee never handles is diagnosed there,
    // even though the caller call discharged the caller's group.
    assert_source_codes(
        concat!(
            "fn sink(take value: Result[int, int]):\n",
            "    print(1)\n",
            "fn make() -> Result[int, int]:\n",
            "    return Result.Ok(7)\n",
            "fn main():\n",
            "    var outcome = make()\n",
            "    sink(move outcome)\n",
        ),
        "take-callee-drops",
        &["E2025"],
    );
    let text = messages_for(
        concat!(
            "fn sink(take value: Result[int, int]):\n",
            "    print(1)\n",
            "fn make() -> Result[int, int]:\n",
            "    return Result.Ok(7)\n",
            "fn main():\n",
            "    var outcome = make()\n",
            "    sink(move outcome)\n",
        ),
        "take-callee-binding",
    );
    assert!(text.contains("binding `value`"), "{text}");
}

#[test]
fn user_discard_result_shadows_without_special_handling() {
    // The user function keeps its ordinary meaning (with W2001);
    // a non-Copy read through it does not discharge the caller.
    assert_source_codes(
        concat!(
            "fn discard_result(value: Result[string, int]) -> int:\n",
            "    match clone(value):\n",
            "        case Result.Ok(text):\n",
            "            return 0\n",
            "        case Result.Err(code):\n",
            "            return code\n",
            "fn main():\n",
            "    var outcome: Result[string, int] = Result.Err(9)\n",
            "    print(discard_result(outcome))\n",
        ),
        "shadowed-discard-result",
        &["W2001", "E2025"],
    );
    assert_stdout(
        "shadowed-discard-result-valid",
        concat!(
            "fn discard_result(n: int) -> int:\n",
            "    return n + 1\n",
            "fn main():\n",
            "    print(discard_result(4))\n",
        ),
        "5\n",
    );
}

#[test]
fn user_enums_and_option_are_not_obligations() {
    assert_stdout(
        "user-result-and-option",
        concat!(
            "enum Result:\n",
            "    Ok(string)\n",
            "    Err(string)\n",
            "fn show(take value: Result) -> string:\n",
            "    match value:\n",
            "        case Result.Ok(text):\n",
            "            return text\n",
            "        case Result.Err(reason):\n",
            "            return reason\n",
            "fn make_option() -> Option[int]:\n",
            "    return Option.Some(7)\n",
            "fn main():\n",
            "    var ok = Result.Ok(\"user\")\n",
            "    print(show(move ok))\n",
            "    let _ = make_option()\n",
            "    print(4)\n",
        ),
        "user\n4\n",
    );
}

#[test]
fn aggregate_store_boundary_and_extraction() {
    let holder = concat!(
        "struct Holder:\n",
        "    qualified: Result[int, int]\n",
        "fn show_copy(value: Result[int, int]) -> int:\n",
        "    match value:\n",
        "        case Result.Ok(n):\n",
        "            return n\n",
        "        case Result.Err(n):\n",
        "            return n\n",
    );
    // Storing then dropping the container without inspecting the
    // interior is accepted; a borrowed field view read by a Copy
    // consumer and an explicit discard of the view are accepted.
    let mut valid = holder.to_owned();
    valid.push_str(concat!(
        "fn main():\n",
        "    var holder = Holder { qualified: Result.Ok(9) }\n",
        "    print(show_copy(holder.qualified))\n",
        "    discard_result(holder.qualified)\n",
        "    print(1)\n",
    ));
    assert_stdout("aggregate-store-valid", &valid, "9\n1\n");

    // An owned extraction discarded is rejected, naming the binding.
    let mut extracted = holder.to_owned();
    extracted.push_str(concat!(
        "fn main():\n",
        "    var holder = Holder { qualified: Result.Ok(9) }\n",
        "    let extracted = holder.qualified\n",
        "    print(1)\n",
    ));
    assert_source_codes(&extracted, "aggregate-extract-discarded", &["E2025"]);
    let text = messages_for(&extracted, "aggregate-extract-binding");
    assert!(text.contains("binding `extracted`"), "{text}");

    // A bare Result-valued field projection statement is itself an error.
    let mut bare = holder.to_owned();
    bare.push_str(concat!(
        "fn main():\n",
        "    var holder = Holder { qualified: Result.Ok(9) }\n",
        "    holder.qualified\n",
        "    print(1)\n",
    ));
    assert_source_codes(&bare, "aggregate-bare-projection", &["E2025"]);
    let text = messages_for(&bare, "aggregate-bare-projection-text");
    assert!(text.contains("field `qualified`"), "{text}");
}

#[test]
fn short_circuit_loops_and_outer_bindings() {
    assert_stdout(
        "short-circuit-and-loops",
        concat!(
            "fn quantity_bool(n: int) -> Result[bool, string]:\n",
            "    if n < 0:\n",
            "        return Result.Err(\"neg\")\n",
            "    return Result.Ok(true)\n",
            "fn skipped() -> Result[int, string]:\n",
            "    let chosen = false and quantity_bool(-1)?\n",
            "    if chosen:\n",
            "        return Result.Ok(1)\n",
            "    return Result.Ok(0)\n",
            "fn loop_handled() -> int:\n",
            "    var total = 0\n",
            "    var i = 0\n",
            "    while i < 3:\n",
            "        let outcome: Result[int, int] = Result.Ok(i)\n",
            "        match outcome:\n",
            "            case Result.Ok(n):\n",
            "                total += n\n",
            "            case Result.Err(n):\n",
            "                total += n\n",
            "        i += 1\n",
            "    return total\n",
            "fn main():\n",
            "    match skipped():\n",
            "        case Result.Ok(n):\n",
            "            print(n)\n",
            "        case Result.Err(reason):\n",
            "            print(reason)\n",
            "    var outcome: Result[int, int] = Result.Ok(8)\n",
            "    discard_result(outcome)\n",
            "    var i = 0\n",
            "    while i < 2:\n",
            "        outcome = Result.Ok(i)\n",
            "        match outcome:\n",
            "            case Result.Ok(n):\n",
            "                print(n)\n",
            "            case Result.Err(n):\n",
            "                print(n)\n",
            "        i += 1\n",
            "    print(loop_handled())\n",
            "    print(9)\n",
        ),
        "0\n0\n1\n3\n9\n",
    );
    // Handling on both branches is accepted.
    assert_stdout(
        "branch-both-handled",
        concat!(
            "fn make() -> Result[int, string]:\n",
            "    return Result.Ok(7)\n",
            "fn maybe(flag: bool):\n",
            "    let outcome = make()\n",
            "    if flag:\n",
            "        match outcome:\n",
            "            case Result.Ok(n):\n",
            "                print(n)\n",
            "            case Result.Err(reason):\n",
            "                print(reason)\n",
            "    else:\n",
            "        match outcome:\n",
            "            case Result.Ok(n):\n",
            "                print(n)\n",
            "            case Result.Err(reason):\n",
            "                print(reason)\n",
            "fn main():\n",
            "    maybe(true)\n",
            "    maybe(false)\n",
        ),
        "7\n7\n",
    );
}

#[test]
fn discard_result_valid_uses_and_postcondition_cleanup() {
    assert_stdout(
        "discard-then-use",
        concat!(
            "fn make() -> Result[int, int]:\n",
            "    return Result.Ok(7)\n",
            "fn main():\n",
            "    let outcome = make()\n",
            "    discard_result(outcome)\n",
            "    match outcome:\n",
            "        case Result.Ok(n):\n",
            "            print(n)\n",
            "        case Result.Err(n):\n",
            "            print(n)\n",
            "    print(1)\n",
        ),
        "7\n1\n",
    );
    // Postconditions still run exactly once when the body discards
    // a result and then propagates an Err.
    assert_stdout(
        "discard-with-ensures",
        concat!(
            "fn quantity(n: int) -> Result[int, string]:\n",
            "    if n < 0:\n",
            "        return Result.Err(\"bad\")\n",
            "    return Result.Ok(n)\n",
            "fn f(n: int) -> Result[int, string]:\n",
            "    ensures n >= -1\n",
            "    let outcome = quantity(1)\n",
            "    discard_result(outcome)\n",
            "    let value = quantity(n)?\n",
            "    return Result.Ok(value)\n",
            "fn main():\n",
            "    match f(-1):\n",
            "        case Result.Ok(n):\n",
            "            print(n)\n",
            "        case Result.Err(reason):\n",
            "            print(reason)\n",
            "    match f(2):\n",
            "        case Result.Ok(n):\n",
            "            print(n)\n",
            "        case Result.Err(reason):\n",
            "            print(reason)\n",
        ),
        "bad\n2\n",
    );
    // A nested Result yielded by `?` and returned is handled.
    assert_stdout(
        "nested-returned",
        concat!(
            "fn nested_source(n: int) -> Result[Result[int, string], string]:\n",
            "    if n == -1:\n",
            "        return Result.Ok(Result.Err(\"inner\"))\n",
            "    return Result.Ok(Result.Ok(n))\n",
            "fn f(n: int) -> Result[int, string]:\n",
            "    let inner = nested_source(n)?\n",
            "    return inner\n",
            "fn main():\n",
            "    match f(-1):\n",
            "        case Result.Ok(n):\n",
            "            print(n)\n",
            "        case Result.Err(reason):\n",
            "            print(reason)\n",
            "    match f(5):\n",
            "        case Result.Ok(n):\n",
            "            print(n)\n",
            "        case Result.Err(reason):\n",
            "            print(reason)\n",
        ),
        "inner\n5\n",
    );
}

#[test]
fn unpacked_result_binding_must_be_handled() {
    assert_source_codes(
        concat!(
            "fn f() -> int:\n",
            "    let wrapped: Option[Result[int, int]] = Option.Some(Result.Ok(7))\n",
            "    match wrapped:\n",
            "        case Option.Some(inner):\n",
            "            print(1)\n",
            "            return 0\n",
            "        case Option.None:\n",
            "            return 0\n",
            "fn main():\n",
            "    print(f())\n",
        ),
        "unpacked-binding-dropped",
        &["E2025"],
    );
    // Test bodies are checked too.
    assert_source_codes(
        concat!(
            "fn make() -> Result[int, string]:\n",
            "    return Result.Ok(7)\n",
            "test \"bare in test\":\n",
            "    make()\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        "bare-in-test",
        &["E2025"],
    );
}

#[test]
fn pending_parameter_is_lost_on_propagate_err_exit() {
    // The Copy read parameter is handled on the Ok continuation,
    // but the `helper()?` Err exit returns without any drop for a
    // read parameter, so the pending outcome is lost there.
    assert_source_codes(
        concat!(
            "fn helper() -> Result[int, string]:\n",
            "    return Result.Err(\"boom\")\n",
            "fn f(value: Result[int, int]) -> Result[int, string]:\n",
            "    helper()?\n",
            "    match value:\n",
            "        case Result.Ok(n):\n",
            "            return Result.Ok(n)\n",
            "        case Result.Err(n):\n",
            "            return Result.Ok(n)\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        "param-lost-on-err-exit",
        &["E2025"],
    );
    // The merged pipeline (with a bundled import present) still
    // enforces handling in the entry module.
    assert_source_codes(
        concat!(
            "import std.math\n",
            "fn make() -> Result[int, string]:\n",
            "    return Result.Ok(math.min(7, 3))\n",
            "fn main():\n",
            "    make()\n",
            "    print(1)\n",
        ),
        "bare-with-bundled-import",
        &["E2025"],
    );
}

#[test]
fn discard_result_misuse_codes() {
    let prelude = concat!(
        "fn make() -> Result[int, int]:\n",
        "    return Result.Ok(7)\n",
    );
    // Arity (including a mode-modified argument) is E2010.
    assert_source_codes(
        &format!("{prelude}fn main():\n    discard_result()\n"),
        "discard-arity-zero",
        &["E2010"],
    );
    assert_source_codes(
        &format!("{prelude}fn main():\n    discard_result(make(), make())\n"),
        "discard-arity-two",
        &["E2010"],
    );
    assert_source_codes(
        &format!(
            "{prelude}fn main():\n    var outcome = make()\n    discard_result(move outcome)\n"
        ),
        "discard-move-mode",
        &["E2010"],
    );
    assert_source_codes(
        &format!(
            "{prelude}fn main():\n    var outcome = make()\n    discard_result(mut outcome)\n"
        ),
        "discard-mut-mode",
        &["E2010"],
    );
    // Non-Result types (including Option) are E2005.
    assert_source_codes(
        &format!("{prelude}fn main():\n    discard_result(7)\n"),
        "discard-int",
        &["E2005"],
    );
    assert_source_codes(
        &format!("{prelude}fn main():\n    discard_result(Option.Some(7))\n"),
        "discard-option",
        &["E2005"],
    );
    // No constructor context is inferred for the argument.
    assert_source_codes(
        &format!("{prelude}fn main():\n    discard_result(Result.Ok(7))\n"),
        "discard-no-constructor-context",
        &["E2006"],
    );
    assert_source_codes(
        concat!(
            "enum Outcome:\n",
            "    Ok(int)\n",
            "    Err(int)\n",
            "fn main():\n",
            "    discard_result(Outcome.Ok(7))\n",
        ),
        "discard-user-enum",
        &["E2005"],
    );
    // The void result cannot be bound or propagated.
    assert_source_codes(
        &format!("{prelude}fn main():\n    let ignored = discard_result(make())\n    print(1)\n"),
        "discard-bound",
        &["E2005"],
    );
    assert_source_codes(
        concat!(
            "fn make() -> Result[int, string]:\n",
            "    return Result.Ok(7)\n",
            "fn f() -> Result[int, string]:\n",
            "    let value = discard_result(make())?\n",
            "    return Result.Ok(1)\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        "discard-propagated",
        &["E2005"],
    );
}

#[test]
fn discard_result_is_impure_in_contracts() {
    // requires/ensures predicates: E2013.
    assert_source_codes(
        concat!(
            "fn f(value: Result[int, int]) -> int:\n",
            "    ensures discard_result(value)\n",
            "    return 1\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        "discard-in-ensures",
        &["E2013"],
    );
    // Structure invariants: E2020.
    assert_source_codes(
        concat!(
            "struct Holder:\n",
            "    value: Result[int, int]\n",
            "    invariant discard_result(self.value)\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        "discard-in-invariant",
        &["E2020"],
    );
    // Inside old(...): E2019.
    assert_source_codes(
        concat!(
            "fn f(value: Result[int, int]) -> int:\n",
            "    ensures old(discard_result(value)) == 1\n",
            "    return 1\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        "discard-in-old",
        &["E2019"],
    );
}

#[test]
fn loop_saved_outcome_is_distinct_from_current() {
    // F1: outcomes from the same call site in successive iterations
    // are distinct. `discard_result(saved)` in a later iteration
    // handles the older saved outcome only, never the fresh `cur`.
    // Exiting the loop without handling the last saved outcome is
    // a loss (the zero-iteration path, where `saved` was already
    // discarded, is not).
    assert_source_codes(
        concat!(
            "fn make(n: int) -> Result[int, int]:\n",
            "    return Result.Ok(n)\n",
            "fn exercise():\n",
            "    var saved = make(0)\n",
            "    discard_result(saved)\n",
            "    var i = 0\n",
            "    while i < 3:\n",
            "        let cur = make(i)\n",
            "        discard_result(saved)\n",
            "        saved = cur\n",
            "        i += 1\n",
            "    print(1)\n",
            "fn main():\n",
            "    exercise()\n",
        ),
        "loop-saved-lost-at-exit",
        &["E2025"],
    );
    // Paired positive control: handling the saved outcome after
    // the loop settles the final iteration's outcome.
    assert_stdout(
        "loop-saved-handled-after",
        concat!(
            "fn make(n: int) -> Result[int, int]:\n",
            "    return Result.Ok(n)\n",
            "fn exercise():\n",
            "    var saved = make(0)\n",
            "    discard_result(saved)\n",
            "    var i = 0\n",
            "    while i < 3:\n",
            "        let cur = make(i)\n",
            "        discard_result(saved)\n",
            "        saved = cur\n",
            "        i += 1\n",
            "    discard_result(saved)\n",
            "    print(1)\n",
            "fn main():\n",
            "    exercise()\n",
        ),
        "1\n",
    );
    // Early return from inside the loop: the fresh `cur` is
    // discarded, but the older `saved` outcome is lost at the
    // return; the loop-exit path loses the final saved outcome at
    // the end of the body. One origin, two distinct loss sites
    // (F4): both diagnostics are retained.
    let early = concat!(
        "fn make(n: int) -> Result[int, int]:\n",
        "    return Result.Ok(n)\n",
        "fn exercise():\n",
        "    var saved = make(0)\n",
        "    discard_result(saved)\n",
        "    var i = 0\n",
        "    while i < 3:\n",
        "        let cur = make(i)\n",
        "        if i == 2:\n",
        "            discard_result(cur)\n",
        "            return\n",
        "        discard_result(saved)\n",
        "        saved = cur\n",
        "        i += 1\n",
        "    print(1)\n",
        "fn main():\n",
        "    exercise()\n",
    );
    assert_source_codes(early, "loop-saved-early-return", &["E2025", "E2025"]);
    let temp = TempDir::new("loop-saved-two-losses");
    let path = temp.write("program.yom", early);
    let outcome = check_file(&path);
    assert_eq!(outcome.diagnostics.len(), 2, "{:?}", outcome.diagnostics);
    assert_eq!(
        outcome.diagnostics[0].span, outcome.diagnostics[1].span,
        "same origin: {:?}",
        outcome.diagnostics
    );
    assert_ne!(
        outcome.diagnostics[0].related, outcome.diagnostics[1].related,
        "distinct loss sites retained: {:?}",
        outcome.diagnostics
    );
    // Constructor productions follow the same rule.
    assert_source_codes(
        concat!(
            "fn exercise():\n",
            "    var saved: Result[int, int] = Result.Ok(0)\n",
            "    discard_result(saved)\n",
            "    var i = 0\n",
            "    while i < 3:\n",
            "        let cur: Result[int, int] = Result.Ok(i)\n",
            "        discard_result(saved)\n",
            "        saved = cur\n",
            "        i += 1\n",
            "    print(1)\n",
            "fn main():\n",
            "    exercise()\n",
        ),
        "loop-saved-constructor",
        &["E2025"],
    );
    // Nested Results yielded by `?` follow the same rule. Here
    // the pending saved outcome is lost at two distinct sites for
    // the one unpack origin: on each `?` Err exit (before the
    // in-loop discard is reached) and at the final return.
    assert_source_codes(
        concat!(
            "fn src(n: int) -> Result[Result[int, int], int]:\n",
            "    return Result.Ok(Result.Ok(n))\n",
            "fn exercise() -> Result[int, int]:\n",
            "    var saved = src(0)?\n",
            "    discard_result(saved)\n",
            "    var i = 0\n",
            "    while i < 3:\n",
            "        let cur = src(i)?\n",
            "        discard_result(saved)\n",
            "        saved = cur\n",
            "        i += 1\n",
            "    return Result.Ok(1)\n",
            "fn main():\n",
            "    match exercise():\n",
            "        case Result.Ok(n):\n",
            "            print(n)\n",
            "        case Result.Err(n):\n",
            "            print(n)\n",
        ),
        "loop-saved-nested-propagate",
        &["E2025", "E2025"],
    );
    assert_stdout(
        "loop-saved-nested-handled",
        concat!(
            "fn src(n: int) -> Result[Result[int, int], int]:\n",
            "    return Result.Ok(Result.Ok(n))\n",
            "fn exercise() -> Result[int, int]:\n",
            "    var saved = src(0)?\n",
            "    discard_result(saved)\n",
            "    var i = 0\n",
            "    while i < 3:\n",
            "        discard_result(saved)\n",
            "        let cur = src(i)?\n",
            "        saved = cur\n",
            "        i += 1\n",
            "    discard_result(saved)\n",
            "    return Result.Ok(1)\n",
            "fn main():\n",
            "    match exercise():\n",
            "        case Result.Ok(n):\n",
            "            print(n)\n",
            "        case Result.Err(n):\n",
            "            print(n)\n",
        ),
        "1\n",
    );
}

#[test]
fn mut_replacement_transfers_back_to_caller() {
    let fill = concat!(
        "fn make() -> Result[int, int]:\n",
        "    return Result.Ok(7)\n",
        "fn fill(mut value: Result[int, int]):\n",
        "    value = make()\n",
    );
    // F3: the caller handled the old value, the callee replaces it
    // with a fresh pending outcome, and the caller then exits
    // without handling the replacement: E2025 at the caller.
    let mut lost = fill.to_owned();
    lost.push_str(concat!(
        "fn main():\n",
        "    var outcome = make()\n",
        "    discard_result(outcome)\n",
        "    fill(mut outcome)\n",
        "    print(1)\n",
    ));
    assert_source_codes(&lost, "mut-replacement-lost", &["E2025"]);
    let text = messages_for(&lost, "mut-replacement-binding");
    assert!(text.contains("binding `outcome`"), "{text}");
    // Handling the slot after the call handles the replacement.
    let mut handled = fill.to_owned();
    handled.push_str(concat!(
        "fn main():\n",
        "    var outcome = make()\n",
        "    discard_result(outcome)\n",
        "    fill(mut outcome)\n",
        "    match outcome:\n",
        "        case Result.Ok(n):\n",
        "            print(n)\n",
        "        case Result.Err(n):\n",
        "            print(n)\n",
    ));
    assert_stdout("mut-replacement-handled", &handled, "7\n");
    // A replacement the callee already handled needs no second
    // handling by the caller.
    let mut handled_replacement = concat!(
        "fn make() -> Result[int, int]:\n",
        "    return Result.Ok(7)\n",
        "fn fill_handled(mut value: Result[int, int]):\n",
        "    value = make()\n",
        "    match value:\n",
        "        case Result.Ok(n):\n",
        "            print(n)\n",
        "        case Result.Err(n):\n",
        "            print(n)\n",
    )
    .to_owned();
    handled_replacement.push_str(concat!(
        "fn main():\n",
        "    var outcome = make()\n",
        "    discard_result(outcome)\n",
        "    fill_handled(mut outcome)\n",
        "    print(1)\n",
    ));
    assert_stdout(
        "mut-replacement-handled-by-callee",
        &handled_replacement,
        "7\n1\n",
    );
    // Replacing a still-pending caller value loses the old outcome
    // at the call, even when the replacement is later handled.
    let mut pending_old = fill.to_owned();
    pending_old.push_str(concat!(
        "fn main():\n",
        "    var outcome = make()\n",
        "    fill(mut outcome)\n",
        "    match outcome:\n",
        "        case Result.Ok(n):\n",
        "            print(n)\n",
        "        case Result.Err(n):\n",
        "            print(n)\n",
    ));
    assert_source_codes(&pending_old, "mut-replaces-pending", &["E2025"]);
    // An unchanged mut borrow preserves the caller obligation.
    assert_source_codes(
        concat!(
            "fn touch(mut value: Result[int, int]):\n",
            "    print(8)\n",
            "fn make() -> Result[int, int]:\n",
            "    return Result.Ok(7)\n",
            "fn main():\n",
            "    var outcome = make()\n",
            "    touch(mut outcome)\n",
            "    print(1)\n",
        ),
        "mut-unchanged-retains",
        &["E2025"],
    );
    // Replacement effects summarize through forwarding calls.
    let mut forwarded = fill.to_owned();
    forwarded.push_str(concat!(
        "fn outer(mut value: Result[int, int]):\n",
        "    fill(mut value)\n",
        "fn main():\n",
        "    var outcome = make()\n",
        "    discard_result(outcome)\n",
        "    outer(mut outcome)\n",
        "    print(1)\n",
    ));
    assert_source_codes(&forwarded, "mut-forwarded-replacement", &["E2025"]);
    let mut forwarded_handled = fill.to_owned();
    forwarded_handled.push_str(concat!(
        "fn outer(mut value: Result[int, int]):\n",
        "    fill(mut value)\n",
        "fn main():\n",
        "    var outcome = make()\n",
        "    discard_result(outcome)\n",
        "    outer(mut outcome)\n",
        "    match outcome:\n",
        "        case Result.Ok(n):\n",
        "            print(n)\n",
        "        case Result.Err(n):\n",
        "            print(n)\n",
    ));
    assert_stdout("mut-forwarded-handled", &forwarded_handled, "7\n");
    // A mut receiver is not summarized: replacing a Result field
    // through `mut self` is aggregate-interior storage, accepted.
    assert_stdout(
        "mut-receiver-field-interior",
        concat!(
            "struct Holder:\n",
            "    value: Result[int, int]\n",
            "    fn set(mut self, take next: Result[int, int]):\n",
            "        self.value = next\n",
            "fn make() -> Result[int, int]:\n",
            "    return Result.Ok(7)\n",
            "fn main():\n",
            "    var holder = Holder { value: Result.Ok(1) }\n",
            "    var next = make()\n",
            "    holder.set(move next)\n",
            "    print(9)\n",
        ),
        "9\n",
    );
}

#[test]
fn independent_branches_stay_factored() {
    // Driver-level regression: many independent conditional
    // discards check cleanly (the per-origin fact-count bound
    // itself is asserted in the ownership unit test).
    assert_stdout(
        "independent-branches",
        concat!(
            "fn make(n: int) -> Result[int, int]:\n",
            "    return Result.Ok(n)\n",
            "fn exercise(flags: bool) -> int:\n",
            "    var a = make(1)\n",
            "    var b = make(2)\n",
            "    var c = make(3)\n",
            "    var d = make(4)\n",
            "    if flags:\n",
            "        discard_result(a)\n",
            "    if flags:\n",
            "        discard_result(b)\n",
            "    if flags:\n",
            "        discard_result(c)\n",
            "    if flags:\n",
            "        discard_result(d)\n",
            "    discard_result(a)\n",
            "    discard_result(b)\n",
            "    discard_result(c)\n",
            "    discard_result(d)\n",
            "    return 1\n",
            "fn main():\n",
            "    print(exercise(true))\n",
            "    print(exercise(false))\n",
        ),
        "1\n1\n",
    );
}

/// Builds a forwarding chain `w_{n-1} -> ... -> w0 -> fill`,
/// where `fill` assigns a fresh pending outcome into its `mut`
/// slot. The caller tail is appended verbatim.
fn chain_source(wrappers: usize, tail: &str) -> String {
    let mut source = String::from(concat!(
        "fn make() -> Result[int, int]:\n",
        "    return Result.Ok(7)\n",
        "fn fill(mut value: Result[int, int]):\n",
        "    value = make()\n",
    ));
    for index in 0..wrappers {
        let callee = if index == 0 {
            "fill".to_owned()
        } else {
            format!("w{}", index - 1)
        };
        source.push_str(&format!(
            "fn w{index}(mut value: Result[int, int]):\n    {callee}(mut value)\n"
        ));
    }
    source.push_str(tail);
    source
}

#[test]
fn deep_mut_forwarding_chain_propagates_replacement() {
    // 68 wrappers: propagation depth exceeds any fixed round
    // count that is not derived from the chain itself. The leaf
    // always replaces, so the top wrapper's summary is exactly
    // {ReplacedPending} with no stale Unchanged alternative.
    let lost = chain_source(
        68,
        concat!(
            "fn main():\n",
            "    var outcome = make()\n",
            "    discard_result(outcome)\n",
            "    w67(mut outcome)\n",
            "    print(1)\n",
        ),
    );
    assert_source_codes(&lost, "deep-chain-replacement-lost", &["E2025"]);
    let handled = chain_source(
        68,
        concat!(
            "fn main():\n",
            "    var outcome = make()\n",
            "    discard_result(outcome)\n",
            "    w67(mut outcome)\n",
            "    match outcome:\n",
            "        case Result.Ok(n):\n",
            "            print(n)\n",
            "        case Result.Err(n):\n",
            "            print(n)\n",
        ),
    );
    assert_stdout("deep-chain-replacement-handled", &handled, "7\n");
    // Pending old value + unconditional replacement + silent exit:
    // exactly two losses (old outcome retired at the call, pending
    // replacement lost at exit). A stale Unchanged alternative
    // would add a third (old outcome lost at exit).
    let pending_old = chain_source(
        3,
        concat!(
            "fn main():\n",
            "    var outcome = make()\n",
            "    w2(mut outcome)\n",
            "    print(1)\n",
        ),
    );
    assert_source_codes(&pending_old, "deep-chain-pending-old", &["E2025", "E2025"]);
}

#[test]
fn recursive_mut_forwarding_summarizes_to_fixed_point() {
    // Base case assigns; the recursive step forwards untouched.
    // Every normal return therefore replaces pending, with no
    // stale Unchanged alternative.
    let lost = concat!(
        "fn make() -> Result[int, int]:\n",
        "    return Result.Ok(7)\n",
        "fn rec(mut value: Result[int, int], n: int):\n",
        "    if n <= 0:\n",
        "        value = make()\n",
        "        return\n",
        "    rec(mut value, n - 1)\n",
        "fn main():\n",
        "    var outcome = make()\n",
        "    discard_result(outcome)\n",
        "    rec(mut outcome, 2)\n",
        "    print(1)\n",
    );
    assert_source_codes(lost, "recursive-replacement-lost", &["E2025"]);
    // Pending old value: retired at the call plus replacement
    // lost at exit — exactly two (a stale Unchanged branch would
    // also lose the old outcome at exit, giving three).
    let pending_old = concat!(
        "fn make() -> Result[int, int]:\n",
        "    return Result.Ok(7)\n",
        "fn rec(mut value: Result[int, int], n: int):\n",
        "    if n <= 0:\n",
        "        value = make()\n",
        "        return\n",
        "    rec(mut value, n - 1)\n",
        "fn main():\n",
        "    var outcome = make()\n",
        "    rec(mut outcome, 2)\n",
        "    print(1)\n",
    );
    assert_source_codes(
        pending_old,
        "recursive-replacement-pending-old",
        &["E2025", "E2025"],
    );
    let handled = concat!(
        "fn make() -> Result[int, int]:\n",
        "    return Result.Ok(7)\n",
        "fn rec(mut value: Result[int, int], n: int):\n",
        "    if n <= 0:\n",
        "        value = make()\n",
        "        return\n",
        "    rec(mut value, n - 1)\n",
        "fn main():\n",
        "    var outcome = make()\n",
        "    discard_result(outcome)\n",
        "    rec(mut outcome, 2)\n",
        "    match outcome:\n",
        "        case Result.Ok(n):\n",
        "            print(n)\n",
        "        case Result.Err(n):\n",
        "            print(n)\n",
    );
    assert_stdout("recursive-replacement-handled", handled, "7\n");
    // Recursive forwarding whose base leaves the slot unchanged
    // summarizes to Unchanged: a handled caller value needs no
    // second handling, and a pending one is still lost at exit.
    assert_stdout(
        "recursive-unchanged-handled",
        concat!(
            "fn make() -> Result[int, int]:\n",
            "    return Result.Ok(7)\n",
            "fn rec(mut value: Result[int, int], n: int):\n",
            "    if n <= 0:\n",
            "        return\n",
            "    rec(mut value, n - 1)\n",
            "fn main():\n",
            "    var outcome = make()\n",
            "    discard_result(outcome)\n",
            "    rec(mut outcome, 2)\n",
            "    print(1)\n",
        ),
        "1\n",
    );
    assert_source_codes(
        concat!(
            "fn make() -> Result[int, int]:\n",
            "    return Result.Ok(7)\n",
            "fn rec(mut value: Result[int, int], n: int):\n",
            "    if n <= 0:\n",
            "        return\n",
            "    rec(mut value, n - 1)\n",
            "fn main():\n",
            "    var outcome = make()\n",
            "    rec(mut outcome, 2)\n",
            "    print(1)\n",
        ),
        "recursive-unchanged-pending",
        &["E2025"],
    );
}
