//! P3.15 driver tests: destructor validation (ADR-021, ADR-024).
//!
//! The hook `fn close(mut self)` must be private, void-returning,
//! parameter-free besides the mutable receiver, and contract-free;
//! it runs only when the owner drops. Fallible work belongs in an
//! ordinary operation and must be handled inside the hook: a `match`
//! discharges it, losing it is `E2025`, and `?` cannot propagate out
//! of the void hook (`E2005`). Valid programs run identically in the
//! interpreter and natively; invalid ones keep the stable code at the
//! offending span and produce no artifact.
//!
//! Already proven in `resources.rs` and referenced here instead of
//! duplicated: `pub`, read-receiver, no-receiver, extra-parameter,
//! `int`-return and `requires` hook shapes, the missing hook, the
//! duplicate with an invalid second signature, recursive and
//! indirect hook calls, the direct call's whole-call span, the
//! ignored `Result[int, string]` inside a hook, and an ordinary
//! struct's callable `close`
//! (`resource_declaration_shape_errors_are_e2026`,
//! `explicit_hook_calls_are_e2026_by_identity`,
//! `e2026_spans_point_at_the_offending_site`,
//! `ignored_result_inside_the_hook_is_e2025`,
//! `ordinary_struct_close_and_identifier_controls_stay_ordinary`).

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use yom_diagnostics::Severity;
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
            "yom-destructor-{label}-{}-{counter}",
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
    let id = sources.add_file("destructor.yom", source);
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

fn assert_source_codes(source: &str, label: &str, expected: &[&str]) {
    let temp = TempDir::new(label);
    let path = temp.write("program.yom", source);
    let outcome = check_file(&path);
    let codes: Vec<String> = outcome
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str().to_owned())
        .collect();
    let messages: Vec<String> = outcome
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.message.clone())
        .collect();
    let expected: Vec<String> = expected.iter().map(|code| code.to_string()).collect();
    assert_eq!(codes, expected, "{label}: {messages:?}");
    assert!(
        !outcome.internal,
        "{label}: diagnostic must not be internal"
    );
    let executable = temp.join(&executable_name("program-bin"));
    let outcome = build_file(&path, &executable);
    assert!(
        outcome.has_errors(),
        "{label}: build unexpectedly succeeded"
    );
    assert!(outcome.artifact.is_none(), "{label}: artifact produced");
}

/// Asserts the single diagnostic is `E2026` (not internal, no
/// artifact) and its primary span slices exactly `expected_slice` of
/// the source, immediately following `expected_prefix`.
fn assert_source_e2026_span(
    source: &str,
    label: &str,
    expected_slice: &str,
    expected_prefix: &str,
) {
    let temp = TempDir::new(label);
    let path = temp.write("program.yom", source);
    let outcome = check_file(&path);
    let codes: Vec<String> = outcome
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str().to_owned())
        .collect();
    assert_eq!(codes, vec!["E2026".to_owned()], "{label}");
    assert!(
        !outcome.internal,
        "{label}: diagnostic must not be internal"
    );
    let diagnostic = &outcome.diagnostics[0];
    let span = diagnostic.span.expect("E2026 carries a span");
    let slice = &source[span.start()..span.end()];
    assert_eq!(slice, expected_slice, "{label}: span slice");
    assert!(
        source[..span.start()].ends_with(expected_prefix),
        "{label}: span site prefix"
    );
    let executable = temp.join(&executable_name("program-bin"));
    let build = build_file(&path, &executable);
    assert!(build.has_errors(), "{label}: build unexpectedly succeeded");
    assert!(build.artifact.is_none(), "{label}: artifact produced");
}

#[test]
fn fallible_result_return_and_ensures_hook_are_e2026_at_the_hook_name() {
    // A fallible `Result[void, int]` return is a non-void signature:
    // `E2026` at the hook name, even though the body returns the
    // declared type correctly.
    assert_source_e2026_span(
        concat!(
            "resource Ticket:\n",
            "    id: int\n",
            "\n",
            "    fn close(mut self) -> Result[void, int]:\n",
            "        return Result.Err(4)\n",
            "\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        "hook-result-return",
        "close",
        "fn ",
    );
    // An `ensures` clause is a contract clause like `requires` (the
    // `requires` shape is proven in `resources.rs`): also `E2026` at
    // the hook name.
    assert_source_e2026_span(
        concat!(
            "resource Ticket:\n",
            "    id: int\n",
            "\n",
            "    fn close(mut self):\n",
            "        ensures self.id > 0\n",
            "        print(self.id)\n",
            "\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        "hook-ensures",
        "close",
        "fn ",
    );
}

#[test]
fn duplicate_hook_first_invalid_is_validated_and_second_is_e2017() {
    // The first `close` is validated independently (`pub` is `E2026`
    // at the first name); the second, however well-formed, is the
    // existing duplicate-method `E2017` at the second name and is not
    // revalidated as a hook.
    let source = concat!(
        "resource Ticket:\n",
        "    id: int\n",
        "\n",
        "    pub fn close(mut self):\n",
        "        print(self.id)\n",
        "\n",
        "    fn close(mut self):\n",
        "        print(self.id)\n",
        "\n",
        "fn main():\n",
        "    print(1)\n",
    );
    let first = source.find("fn close").expect("first close") + 3;
    let second = source[first..].find("fn close").expect("second close") + first + 3;
    let temp = TempDir::new("duplicate-first-invalid");
    let path = temp.write("program.yom", source);
    let outcome = check_file(&path);
    let codes: Vec<String> = outcome
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str().to_owned())
        .collect();
    assert_eq!(
        codes,
        vec!["E2026".to_owned(), "E2017".to_owned()],
        "{:?}",
        outcome.diagnostics
    );
    assert!(!outcome.internal, "diagnostic must not be internal");
    for (diagnostic, expected_start) in outcome.diagnostics.iter().zip([first, second]) {
        let span = diagnostic.span.expect("diagnostic carries a span");
        assert_eq!(span.start(), expected_start, "span start");
        assert_eq!(&source[span.start()..span.end()], "close", "span slice");
    }
    let executable = temp.join(&executable_name("program-bin"));
    let build = build_file(&path, &executable);
    assert!(build.has_errors(), "build unexpectedly succeeded");
    assert!(build.artifact.is_none(), "artifact produced");
}

#[test]
fn direct_hook_call_is_e2026_at_the_call() {
    // The whole call expression is the offending span (the same site
    // is span-pinned in `resources.rs`); recursive and helper calls
    // are proven there by identity.
    assert_source_e2026_span(
        concat!(
            "resource Ticket:\n",
            "    id: int\n",
            "\n",
            "    fn close(mut self):\n",
            "        print(self.id)\n",
            "\n",
            "fn main():\n",
            "    var t = Ticket { id: 1 }\n",
            "    t.close()\n",
        ),
        "direct-hook-call",
        "t.close()",
        "\n    ",
    );
}

#[test]
fn hook_handles_a_result_by_match_and_prints_4_for_err() {
    // Handling a fallible operation inside the hook is legal: the
    // exhaustive `match` discharges the `Result`, the `Err` arm
    // prints its code `4` at drop time, and nothing else is printed.
    assert_stdout(
        "hook-handles-result",
        concat!(
            "fn flush() -> Result[void, int]:\n",
            "    return Result.Err(4)\n",
            "\n",
            "resource Ticket:\n",
            "    id: int\n",
            "\n",
            "    fn close(mut self):\n",
            "        match flush():\n",
            "            case Result.Ok:\n",
            "                print(0)\n",
            "            case Result.Err(code):\n",
            "                print(code)\n",
            "\n",
            "fn main():\n",
            "    let ticket = Ticket { id: 7 }\n",
        ),
        "4\n",
    );
}

#[test]
fn ignored_and_propagated_results_in_the_hook_are_rejected() {
    // A bare `flush()` loses the `Result[void, int]` outcome: the
    // mandatory handling rule applies inside the hook exactly as
    // elsewhere (`E2025`, no artifact). The `Result[int, string]`
    // variant is proven in `resources.rs`.
    assert_source_codes(
        concat!(
            "fn flush() -> Result[void, int]:\n",
            "    return Result.Err(4)\n",
            "\n",
            "resource Ticket:\n",
            "    id: int\n",
            "\n",
            "    fn close(mut self):\n",
            "        flush()\n",
            "\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        "hook-ignored-result-void",
        &["E2025"],
    );
    // `?` cannot propagate out of the void hook: there is no
    // enclosing `Result`-returning function, so it is the ordinary
    // `E2005` type mismatch with no artifact.
    assert_source_codes(
        concat!(
            "fn flush() -> Result[void, int]:\n",
            "    return Result.Err(4)\n",
            "\n",
            "resource Ticket:\n",
            "    id: int\n",
            "\n",
            "    fn close(mut self):\n",
            "        flush()?\n",
            "        print(self.id)\n",
            "\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        "hook-propagated-result",
        &["E2005"],
    );
}

#[test]
fn explicit_void_hook_and_ordinary_close_shape_controls_run() {
    // Spelling the void return explicitly is the valid hook: it runs
    // once at drop and prints the field.
    assert_stdout(
        "hook-explicit-void",
        concat!(
            "resource Ticket:\n",
            "    id: int\n",
            "\n",
            "    fn close(mut self) -> void:\n",
            "        print(self.id)\n",
            "\n",
            "fn main():\n",
            "    let ticket = Ticket { id: 7 }\n",
        ),
        "7\n",
    );
    // The shape that is invalid for a resource hook — `pub`, a
    // contract clause, and an `int` return — stays an ordinary
    // callable method on a plain struct: it prints `4` and returns
    // `4`, and the caller prints the returned value.
    assert_stdout(
        "ordinary-close-shaped-like-invalid-hook",
        concat!(
            "struct Plain:\n",
            "    id: int\n",
            "\n",
            "    pub fn close(mut self) -> int:\n",
            "        requires self.id > 0\n",
            "        print(self.id)\n",
            "        return self.id\n",
            "\n",
            "fn main():\n",
            "    var plain = Plain { id: 4 }\n",
            "    let value = plain.close()\n",
            "    print(value)\n",
        ),
        "4\n4\n",
    );
}
