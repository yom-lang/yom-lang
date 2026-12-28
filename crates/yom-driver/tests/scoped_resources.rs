//! P3.12 driver tests: scoped resource blocks (ADR-023).
//!
//! Valid programs run identically in the interpreter and natively
//! (both through the enforcing driver pipeline): the scoped owner
//! closes exactly once at suite exit — fallthrough, return, `?`
//! propagation, break and continue — after the suite locals, and
//! before postconditions on the shared exit path. Invalid programs
//! keep stable diagnostics: `E2026` for scoped transfer,
//! replacement and non-resource/void acquisition, `E2001` for
//! borrowed acquisition and source reuse after transfer, with no
//! artifact. The one bundled-import fixture (`bundled.yom`) runs
//! natively through the full pipeline; the other fixtures run on
//! both backends through the single-module harness below.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use yom_diagnostics::{Severity, render_human, render_json};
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
        .join("scoped-resources")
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
            "yom-scoped-{label}-{}-{counter}",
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
    let id = sources.add_file("scoped.yom", source);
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

/// Native-only run through the full driver pipeline (bundled
/// imports included), for fixtures the single-module harness
/// cannot resolve.
fn run_fixture_native(fixture: &str, expected: &str) {
    let path = fixtures_dir().join(fixture);
    let (codes, messages, internal) = check_path(&path);
    assert!(codes.is_empty(), "{fixture}: {messages:?}");
    assert!(!internal, "{fixture}: diagnostic must not be internal");
    let temp = TempDir::new(fixture.trim_end_matches(".yom"));
    let executable = temp.join(&executable_name("program-bin"));
    let outcome = build_file(&path, &executable);
    assert!(
        !outcome.has_errors(),
        "{fixture}: build failed: {:?}",
        outcome.diagnostics
    );
    let native = Command::new(&executable).output().expect("binary runs");
    assert_eq!(
        String::from_utf8_lossy(&native.stdout),
        expected,
        "{fixture}: native stdout"
    );
    assert_eq!(native.status.code(), Some(0), "{fixture}: exit status");
    assert!(
        String::from_utf8_lossy(&native.stderr).is_empty(),
        "{fixture}: stderr not empty"
    );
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

/// Asserts the single diagnostic is `code` (not internal, no
/// artifact) and its primary span slices exactly `expected_slice`
/// of the source, immediately following `expected_prefix`.
fn assert_single_code_span(
    source: &str,
    label: &str,
    code: &str,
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
    assert_eq!(codes, vec![code.to_owned()], "{label}");
    assert!(
        !outcome.internal,
        "{label}: diagnostic must not be internal"
    );
    let diagnostic = &outcome.diagnostics[0];
    let span = diagnostic.span.expect("diagnostic carries a span");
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

fn first_line(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .lines()
        .next()
        .unwrap_or("")
        .to_owned()
}

/// Asserts a runtime postcondition failure identically on both
/// backends: the interpreter traps with `PostconditionFailed` at
/// the expected clause span, and the native binary aborts with the
/// exact `fatal error: postcondition failed ...` first stderr
/// line, after printing exactly `expected_stdout` (the scoped
/// owner's close output therefore precedes the abort).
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

fn ensures_line(source: &str) -> usize {
    let at = source
        .find("ensures")
        .expect("source has an ensures clause");
    source[..at].matches('\n').count() + 1
}

const TICKET_DECL: &str = concat!(
    "resource Ticket:\n",
    "    id: int\n",
    "\n",
    "    fn close(mut self):\n",
    "        print(self.id)\n",
    "\n",
);

/// The hook prints its id and then clears it, so a returned scalar
/// snapshot (still the original id) is distinguishable from a
/// late read of the cleared owner.
const TICKET_CLEAR_DECL: &str = concat!(
    "resource Ticket:\n",
    "    id: int\n",
    "\n",
    "    fn close(mut self):\n",
    "        print(self.id)\n",
    "        self.id = 0\n",
    "\n",
);

fn ticket_source(rest: &str) -> String {
    format!("{TICKET_DECL}{rest}")
}

#[test]
fn plain_local_vs_with_block_release_timing() {
    // Without `with` the owner lives to function exit (`7, 9, 7`);
    // with `with` it closes at the end of the suite (`7, 7, 9`).
    assert_stdout(
        "plain-local",
        &ticket_source(concat!(
            "fn main():\n",
            "    let ticket = Ticket { id: 7 }\n",
            "    print(ticket.id)\n",
            "    print(9)\n",
        )),
        "7\n9\n7\n",
    );
    assert_stdout(
        "with-block",
        &ticket_source(concat!(
            "fn main():\n",
            "    with ticket = Ticket { id: 7 }:\n",
            "        print(ticket.id)\n",
            "    print(9)\n",
        )),
        "7\n7\n9\n",
    );
}

#[test]
fn order_fixture_closes_locals_then_inner_then_outer() {
    // Factory prints 1 once and returns ticket 2 (mutated to 3 by
    // loan); the suite local 5 and the inner scoped owner 4 close
    // before the outer owner 3.
    assert_fixture_stdout("order.yom", "1\n5\n4\n3\n9\n");
}

#[test]
fn exits_fixture_covers_return_propagate_and_initializer_failure() {
    // Scoped 1 returns its id snapshot (close prints 1, the caller
    // prints the result 1); scoped 2 propagates `Err` (close
    // prints 2, the caller prints 9); the initializer field `?`
    // exits before acquiring ticket 3 (no close, the caller
    // prints 8). Ensures clauses run on every path.
    assert_fixture_stdout("exits.yom", "1\n1\n2\n9\n8\n");
}

#[test]
fn initializer_failure_releases_existing_owners_but_acquires_nothing() {
    // A `?` in an inner initializer exits before the inner owner
    // exists (no hook for it), while the already-live outer owner
    // still drops exactly once on the propagation path.
    assert_stdout(
        "initializer-failure-existing-owners",
        &ticket_source(concat!(
            "fn boom_id() -> Result[int, string]:\n",
            "    return Result.Err(\"no id\")\n",
            "\n",
            "fn run(code: int) -> Result[int, string]:\n",
            "    ensures code >= 0\n",
            "    with outer = Ticket { id: 8 }:\n",
            "        with inner = Ticket { id: boom_id()? }:\n",
            "            return Result.Ok(inner.id)\n",
            "\n",
            "fn main():\n",
            "    match run(0):\n",
            "        case Result.Ok(n):\n",
            "            print(n)\n",
            "        case Result.Err(e):\n",
            "            print(9)\n",
        )),
        "8\n9\n",
    );
}

#[test]
fn loops_fixture_inner_control_never_closes_the_outer_owner() {
    // Per-iteration owners 2 (continue) and 3 (break) release
    // inside the loop; the outer owner 1 survives both and closes
    // only at suite fallthrough.
    assert_fixture_stdout("loops.yom", "2\n3\n1\n");
}

#[test]
fn bundled_fixture_exercises_math_in_initializer_and_suite_natively() {
    run_fixture_native("bundled.yom", "10\n3\n3\n4\n");
}

#[test]
fn ordinary_owner_and_take_parameter_acquisition_transfer_once() {
    // Transfer from an ordinary owned name: the source is consumed
    // by the scoped binding and the hook runs once at suite exit.
    assert_stdout(
        "acquire-ordinary",
        &ticket_source(concat!(
            "fn main():\n",
            "    let owned = Ticket { id: 5 }\n",
            "    with copy = owned:\n",
            "        print(copy.id)\n",
        )),
        "5\n5\n",
    );
    // Transfer from a `take` parameter inside the callee: the
    // scoped copy closes at suite exit; the moved take parameter
    // does not drop again at callee exit.
    assert_stdout(
        "acquire-take",
        &ticket_source(concat!(
            "fn consume(take ticket: Ticket):\n",
            "    with copy = ticket:\n",
            "        print(copy.id)\n",
            "\n",
            "fn main():\n",
            "    let made = Ticket { id: 6 }\n",
            "    consume(move made)\n",
        )),
        "6\n6\n",
    );
    // The initializer evaluates in the enclosing scope before the
    // scoped binding shadows the same spelling: it transfers the
    // outer ticket, and only the inner binding is readable inside.
    assert_stdout(
        "acquire-same-spelling",
        &ticket_source(concat!(
            "fn main():\n",
            "    let ticket = Ticket { id: 7 }\n",
            "    with ticket = ticket:\n",
            "        print(ticket.id)\n",
            "    print(9)\n",
        )),
        "7\n7\n9\n",
    );
}

#[test]
fn field_mutation_mut_method_and_mut_loan_all_apply() {
    let source = concat!(
        "resource Ticket:\n",
        "    id: int\n",
        "\n",
        "    fn close(mut self):\n",
        "        print(self.id)\n",
        "\n",
        "    fn rename(mut self, id: int):\n",
        "        self.id = id\n",
        "\n",
        "    fn show(self):\n",
        "        print(self.id)\n",
        "\n",
        "fn bump(mut ticket: Ticket):\n",
        "    ticket.id += 1\n",
        "\n",
        "fn main():\n",
        "    with ticket = Ticket { id: 1 }:\n",
        "        ticket.id = 41\n",
        "        ticket.id += 1\n",
        "        ticket.show()\n",
        "        ticket.rename(9)\n",
        "        bump(mut ticket)\n",
        "        print(ticket.id)\n",
    );
    assert_stdout("scoped-mutation", source, "42\n10\n10\n");
}

#[test]
fn nested_scopes_shadow_by_symbol_and_restore_the_outer_owner() {
    // The suite reads the scoped ticket (2); a nested block's own
    // ticket (3) shadows it there and closes there; afterwards
    // the scoped ticket is visible again, and after the suite the
    // distinct ordinary outer ticket (1) is the one that remains.
    assert_stdout(
        "scoped-shadowing",
        &ticket_source(concat!(
            "fn main():\n",
            "    let ticket = Ticket { id: 1 }\n",
            "    with ticket = Ticket { id: 2 }:\n",
            "        print(ticket.id)\n",
            "        if true:\n",
            "            let ticket = Ticket { id: 3 }\n",
            "            print(ticket.id)\n",
            "        print(ticket.id)\n",
            "    print(ticket.id)\n",
        )),
        "2\n3\n3\n2\n2\n1\n1\n",
    );
}

#[test]
fn method_take_argument_still_consumes_an_ordinary_owner() {
    // Positive control for the method `take` path: an ordinary
    // owner moves into the method and drops at callee exit.
    assert_stdout(
        "method-take-positive",
        &ticket_source(concat!(
            "struct Consumer:\n",
            "    tag: int\n",
            "\n",
            "    fn consume(self, take ticket: Ticket):\n",
            "        print(ticket.id)\n",
            "\n",
            "fn main():\n",
            "    let consumer = Consumer { tag: 1 }\n",
            "    let ticket = Ticket { id: 4 }\n",
            "    consumer.consume(move ticket)\n",
        )),
        "4\n4\n",
    );
}

#[test]
fn scoped_close_precedes_a_failing_postcondition_on_success_and_err() {
    // Success return: the return snapshot is taken, the scoped
    // owner closes (printing 1 and clearing its id), and only then
    // does the failing `ensures` abort — on both backends.
    let success = format!(
        "{TICKET_CLEAR_DECL}fn run() -> int:\n    ensures result == 999\n    with ticket = Ticket {{ id: 1 }}:\n        return ticket.id\n\nfn main():\n    print(run())\n"
    );
    assert_postcondition_failure(
        &success,
        "ensures-after-scoped-close-success",
        "1\n",
        "run",
        ensures_line(&success),
        5,
    );
    // Propagated `Err`: the scoped owner closes (printing 2) on
    // the `?` exit path before the shared-exit postcondition
    // aborts, and the caller's Err arm never runs.
    let propagated = format!(
        "{TICKET_CLEAR_DECL}fn boom() -> Result[int, string]:\n    return Result.Err(\"boom\")\n\nfn run(code: int) -> Result[int, string]:\n    ensures code >= 0\n    with ticket = Ticket {{ id: 2 }}:\n        let value = boom()?\n        return Result.Ok(value)\n\nfn main():\n    match run(-1):\n        case Result.Ok(n):\n            print(n)\n        case Result.Err(e):\n            print(e)\n"
    );
    assert_postcondition_failure(
        &propagated,
        "ensures-after-scoped-close-err",
        "2\n",
        "run",
        ensures_line(&propagated),
        5,
    );
}

#[test]
fn passing_postcondition_reads_still_owned_take_before_its_own_close() {
    // Order on the shared exit path: the return snapshot, then the
    // scoped owner closes (1), then `ensures` reads the still-owned
    // `take` parameter (id 7, passing), then the take parameter
    // itself drops (7), and the caller prints the result (7).
    assert_stdout(
        "ensures-take-order",
        &format!(
            "{TICKET_CLEAR_DECL}fn run(take ticket: Ticket) -> int:\n    ensures ticket.id == 7\n    with scoped = Ticket {{ id: 1 }}:\n        return ticket.id\n\nfn main():\n    let ticket = Ticket {{ id: 7 }}\n    print(run(move ticket))\n"
        ),
        "1\n7\n7\n",
    );
}

#[test]
fn non_resource_and_void_initializers_are_e2026_at_the_initializer() {
    // Ordinary non-void value: `E2026` on the whole initializer,
    // naming the proposed binding and suggesting `let`.
    assert_single_code_span(
        &ticket_source("fn main():\n    with ticket = 42:\n        print(1)\n"),
        "init-int",
        "E2026",
        "42",
        "with ticket = ",
    );
    let rendered = messages_for(
        &ticket_source("fn main():\n    with ticket = 42:\n        print(1)\n"),
        "init-int-message",
    );
    assert!(rendered.contains("`ticket`"), "{rendered}");
    assert!(rendered.contains("let ticket"), "{rendered}");
    assert!(rendered.contains("error[E2026]"), "{rendered}");
    assert!(rendered.contains("\"code\":\"E2026\""), "{rendered}");

    // An ordinary struct is not a resource even with a callable
    // `close` method; the suite still type-checks against it.
    let plain = concat!(
        "struct Plain:\n",
        "    id: int\n",
        "\n",
        "    fn close(mut self):\n",
        "        print(self.id)\n",
        "\n",
        "fn main():\n",
        "    with plain = Plain { id: 1 }:\n",
        "        plain.close()\n",
    );
    assert_single_code_span(
        plain,
        "init-ordinary-struct",
        "E2026",
        "Plain { id: 1 }",
        "with plain = ",
    );

    // Void: `E2026` at the initializer, naming the binding and
    // suggesting calling the expression separately.
    let void_source = concat!(
        "fn setup():\n",
        "    print(9)\n",
        "\n",
        "fn main():\n",
        "    with ticket = setup():\n",
        "        print(1)\n",
    );
    assert_single_code_span(
        void_source,
        "init-void",
        "E2026",
        "setup()",
        "with ticket = ",
    );
    let rendered = messages_for(void_source, "init-void-message");
    assert!(rendered.contains("`ticket`"), "{rendered}");
    assert!(rendered.contains("no resource"), "{rendered}");
    assert!(rendered.contains("call it separately"), "{rendered}");

    // A borrowed non-resource source is the non-resource defect
    // (`E2026` suggesting `let`), not a borrowed acquisition: an
    // owned `int` initializer would be rejected the same way.
    assert_single_code_span(
        concat!(
            "fn acquire(value: int):\n",
            "    with copy = value:\n",
            "        print(copy)\n",
            "\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        "init-borrowed-non-resource",
        "E2026",
        "value",
        "with copy = ",
    );
}

#[test]
fn borrowed_acquisition_is_e2001_at_the_source_name() {
    // Read parameter.
    let read_param = ticket_source(concat!(
        "fn acquire(ticket: Ticket):\n",
        "    with copy = ticket:\n",
        "        print(copy.id)\n",
        "\n",
        "fn main():\n",
        "    print(1)\n",
    ));
    assert_single_code_span(
        &read_param,
        "acquire-read-param",
        "E2001",
        "ticket",
        "with copy = ",
    );
    let rendered = messages_for(&read_param, "acquire-read-message");
    assert!(rendered.contains("`copy`"), "{rendered}");
    assert!(rendered.contains("`ticket`"), "{rendered}");
    assert!(rendered.contains("without `with`"), "{rendered}");

    // Mutable parameter.
    assert_single_code_span(
        &ticket_source(concat!(
            "fn acquire(mut ticket: Ticket):\n",
            "    with copy = ticket:\n",
            "        print(copy.id)\n",
            "\n",
            "fn main():\n",
            "    print(1)\n",
        )),
        "acquire-mut-param",
        "E2001",
        "ticket",
        "with copy = ",
    );

    // Read receiver.
    assert_single_code_span(
        concat!(
            "resource Ticket:\n",
            "    id: int\n",
            "\n",
            "    fn close(mut self):\n",
            "        print(self.id)\n",
            "\n",
            "    fn probe(self):\n",
            "        with copy = self:\n",
            "            print(copy.id)\n",
            "\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        "acquire-read-self",
        "E2001",
        "self",
        "with copy = ",
    );

    // Mutable receiver.
    assert_single_code_span(
        concat!(
            "resource Ticket:\n",
            "    id: int\n",
            "\n",
            "    fn close(mut self):\n",
            "        print(self.id)\n",
            "\n",
            "    fn probe(mut self):\n",
            "        with copy = self:\n",
            "            print(copy.id)\n",
            "\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        "acquire-mut-self",
        "E2001",
        "self",
        "with copy = ",
    );
}

#[test]
fn source_reuse_after_transfer_is_e2001() {
    assert_source_codes(
        &ticket_source(concat!(
            "fn main():\n",
            "    let owned = Ticket { id: 1 }\n",
            "    with copy = owned:\n",
            "        print(copy.id)\n",
            "    print(owned.id)\n",
        )),
        "source-reuse",
        &["E2001"],
    );
}

#[test]
fn scoped_escapes_are_e2026_at_the_offending_use() {
    let cases: [(&str, String, &str, &str); 8] = [
        (
            "escape-let",
            ticket_source(concat!(
                "fn main():\n",
                "    with ticket = Ticket { id: 1 }:\n",
                "        let escaped = ticket\n",
                "        print(escaped.id)\n",
            )),
            "ticket",
            "let escaped = ",
        ),
        (
            "escape-let-parenthesized",
            ticket_source(concat!(
                "fn main():\n",
                "    with ticket = Ticket { id: 1 }:\n",
                "        let escaped = (ticket)\n",
                "        print(escaped.id)\n",
            )),
            "ticket",
            "let escaped = (",
        ),
        (
            "escape-assign-rhs",
            ticket_source(concat!(
                "fn main():\n",
                "    var other = Ticket { id: 9 }\n",
                "    with ticket = Ticket { id: 1 }:\n",
                "        other = ticket\n",
            )),
            "ticket",
            "other = ",
        ),
        (
            "escape-return",
            ticket_source(concat!(
                "fn escape() -> Ticket:\n",
                "    with ticket = Ticket { id: 1 }:\n",
                "        return ticket\n",
                "\n",
                "fn main():\n",
                "    print(1)\n",
            )),
            "ticket",
            "return ",
        ),
        (
            "escape-nested-with",
            ticket_source(concat!(
                "fn main():\n",
                "    with ticket = Ticket { id: 1 }:\n",
                "        with copy = ticket:\n",
                "            print(copy.id)\n",
            )),
            "ticket",
            "with copy = ",
        ),
        (
            "escape-take-function",
            ticket_source(concat!(
                "fn consume(take ticket: Ticket):\n",
                "    print(ticket.id)\n",
                "\n",
                "fn main():\n",
                "    with ticket = Ticket { id: 1 }:\n",
                "        consume(move ticket)\n",
            )),
            "move ticket",
            "consume(",
        ),
        (
            "escape-take-method",
            ticket_source(concat!(
                "struct Consumer:\n",
                "    tag: int\n",
                "\n",
                "    fn consume(self, take ticket: Ticket):\n",
                "        print(ticket.id)\n",
                "\n",
                "fn main():\n",
                "    let consumer = Consumer { tag: 1 }\n",
                "    with ticket = Ticket { id: 1 }:\n",
                "        consumer.consume(move ticket)\n",
            )),
            "move ticket",
            "consumer.consume(",
        ),
        (
            "escape-take-nested-call",
            ticket_source(concat!(
                "fn consume_and_id(take ticket: Ticket) -> int:\n",
                "    return ticket.id\n",
                "\n",
                "fn main():\n",
                "    with ticket = Ticket { id: 1 }:\n",
                "        print(consume_and_id(move ticket))\n",
            )),
            "move ticket",
            "print(consume_and_id(",
        ),
    ];
    for (label, source, slice, prefix) in &cases {
        assert_single_code_span(source, label, "E2026", slice, prefix);
    }

    // Messages name the scoped binding and offer borrowing or an
    // ordinary owner.
    let rendered = messages_for(
        &ticket_source(concat!(
            "fn main():\n",
            "    with ticket = Ticket { id: 1 }:\n",
            "        let escaped = ticket\n",
        )),
        "escape-message",
    );
    assert!(rendered.contains("`ticket`"), "{rendered}");
    assert!(rendered.contains("borrow"), "{rendered}");
    assert!(rendered.contains("ordinary owner"), "{rendered}");
    assert!(!rendered.contains("E9000"), "{rendered}");

    // A parenthesised return escapes the same way.
    assert_source_codes(
        &ticket_source(concat!(
            "fn escape() -> Ticket:\n",
            "    with ticket = Ticket { id: 1 }:\n",
            "        return (ticket)\n",
            "\n",
            "fn main():\n",
            "    print(1)\n",
        )),
        "escape-return-parenthesized",
        &["E2026"],
    );
}

#[test]
fn replacement_and_self_assignment_report_only_the_target() {
    assert_single_code_span(
        &ticket_source(concat!(
            "fn main():\n",
            "    with ticket = Ticket { id: 1 }:\n",
            "        ticket = Ticket { id: 9 }\n",
            "        print(ticket.id)\n",
        )),
        "replace-scoped",
        "E2026",
        "ticket",
        "\n        ",
    );
    // The target diagnostic is the only one: the right-hand side
    // of a self-assignment is not reported a second time.
    assert_single_code_span(
        &ticket_source(concat!(
            "fn main():\n",
            "    with ticket = Ticket { id: 1 }:\n",
            "        ticket = ticket\n",
        )),
        "replace-scoped-self-assign",
        "E2026",
        "ticket",
        "\n        ",
    );
}

#[test]
fn explicit_close_clone_and_storage_keep_the_original_e2026() {
    // `owner.close()` as an initializer: only the hook-call error,
    // no additional void-acquisition diagnostic.
    assert_source_codes(
        &ticket_source(concat!(
            "fn main():\n",
            "    let owned = Ticket { id: 1 }\n",
            "    with ticket = owned.close():\n",
            "        print(1)\n",
        )),
        "init-close-call",
        &["E2026"],
    );
    // `clone(owner)` as an initializer: only the clone error.
    assert_source_codes(
        &ticket_source(concat!(
            "fn main():\n",
            "    let owned = Ticket { id: 1 }\n",
            "    with ticket = clone(owned):\n",
            "        print(1)\n",
        )),
        "init-clone-call",
        &["E2026"],
    );
    // Explicit close and builtin clone of the scoped owner itself
    // keep their ADR-021 diagnostics (single `E2026` each).
    assert_source_codes(
        &ticket_source(concat!(
            "fn main():\n",
            "    with ticket = Ticket { id: 1 }:\n",
            "        ticket.close()\n",
        )),
        "scoped-close-call",
        &["E2026"],
    );
    assert_source_codes(
        &ticket_source(concat!(
            "fn main():\n",
            "    with ticket = Ticket { id: 1 }:\n",
            "        let copy = clone(ticket)\n",
            "        print(1)\n",
        )),
        "scoped-clone-call",
        &["E2026"],
    );
    // Storing the scoped owner in an `Option` payload keeps the
    // single nested-storage diagnostic.
    assert_source_codes(
        &ticket_source(concat!(
            "fn main():\n",
            "    with ticket = Ticket { id: 1 }:\n",
            "        let maybe = Option.Some(ticket)\n",
            "        print(1)\n",
        )),
        "scoped-option-storage",
        &["E2026"],
    );
    // Storing the scoped owner in an array element likewise keeps
    // the single nested-storage diagnostic.
    assert_source_codes(
        &ticket_source(concat!(
            "fn main():\n",
            "    with ticket = Ticket { id: 1 }:\n",
            "        let xs = [ticket]\n",
            "        print(1)\n",
        )),
        "scoped-array-storage",
        &["E2026"],
    );
}

#[test]
fn post_block_name_is_undefined_and_same_suite_duplicate_is_e2003() {
    assert_source_codes(
        &ticket_source(concat!(
            "fn main():\n",
            "    with ticket = Ticket { id: 1 }:\n",
            "        print(ticket.id)\n",
            "    print(ticket.id)\n",
        )),
        "post-block-name",
        &["E2002"],
    );
    assert_source_codes(
        &ticket_source(concat!(
            "fn main():\n",
            "    with ticket = Ticket { id: 1 }:\n",
            "        let ticket = Ticket { id: 2 }\n",
            "        print(ticket.id)\n",
        )),
        "same-suite-duplicate",
        &["E2003"],
    );
}

#[test]
fn borrow_conflicts_and_ignored_results_inside_with_are_preserved() {
    // `E2021` whole-root overlap in the suite: the exclusive
    // `mut n` operand conflicts with the wrapped later read.
    assert_source_codes(
        concat!(
            "fn pair(mut x: int, y: int) -> int:\n",
            "    return y\n",
            "\n",
            "resource Ticket:\n",
            "    id: int\n",
            "\n",
            "    fn close(mut self):\n",
            "        print(self.id)\n",
            "\n",
            "fn main():\n",
            "    var n = 1\n",
            "    with ticket = Ticket { id: 1 }:\n",
            "        let value = pair(mut n, n + 0)\n",
            "        print(value)\n",
        ),
        "suite-borrow-conflict",
        &["E2021"],
    );
    // The same conflict inside the initializer is walked too.
    assert_source_codes(
        concat!(
            "fn pair(mut x: int, y: int) -> int:\n",
            "    return y\n",
            "\n",
            "resource Ticket:\n",
            "    id: int\n",
            "\n",
            "    fn close(mut self):\n",
            "        print(self.id)\n",
            "\n",
            "fn main():\n",
            "    var n = 1\n",
            "    with ticket = Ticket { id: pair(mut n, n + 0) }:\n",
            "        print(ticket.id)\n",
        ),
        "initializer-borrow-conflict",
        &["E2021"],
    );
    // A `Result` bound in the suite and never handled is lost at
    // suite exit (`E2025`), exactly as in an ordinary block.
    assert_source_codes(
        &ticket_source(concat!(
            "fn quantity() -> Result[int, string]:\n",
            "    return Result.Ok(1)\n",
            "\n",
            "fn main():\n",
            "    with ticket = Ticket { id: 1 }:\n",
            "        let outcome = quantity()\n",
            "        print(ticket.id)\n",
        )),
        "suite-ignored-result",
        &["E2025"],
    );
}

#[test]
fn default_expansion_budget_counts_selections_inside_the_suite() {
    // `D.x` carries a 60-term default (119 expanded nodes); each
    // `D {}` construction in the suite selects it once. 900
    // selections exceed the 100,000-node module budget only when
    // the suite walker counts them, so this fails closed with
    // `E2017` exactly when `with` suites are walked.
    let mut source = String::from("struct D:\n    x: int = ");
    source.push_str(&vec!["1"; 60].join(" + "));
    source.push_str("\n\n");
    source.push_str(TICKET_DECL);
    source.push_str("fn main():\n    with ticket = Ticket { id: 1 }:\n");
    for index in 0..900 {
        source.push_str(&format!("        let d{index} = D {{}}\n"));
    }
    source.push_str("        print(ticket.id)\n");

    let temp = TempDir::new("suite-default-budget");
    let path = temp.write("program.yom", &source);
    let (codes, messages, internal) = check_path(&path);
    assert_eq!(codes, vec!["E2017".to_owned()], "{messages:?}");
    assert!(!internal, "diagnostic must not be internal");
    assert!(messages[0].contains("budget"), "{messages:?}");
}
