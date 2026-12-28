//! P3.13 driver tests: cleanup control flow (ADR-024 section A).
//!
//! Valid programs run identically in the interpreter and natively
//! (both through the enforcing driver pipeline): every normal edge
//! — fallthrough, `return`, `?` propagation, `break` and
//! `continue` — releases exactly the live owners whose scopes it
//! leaves, in reverse declaration order, exactly once. A loop
//! control never closes an owner outside its loop boundary, a
//! returned local owner is transferred (never dropped by the
//! callee's cleanup and never reusable by the caller under its old
//! name), and a failing `?` in a field initializer releases the
//! already-live owners without ever closing the absent resource.
//! Invalid reuse of a transferred owner keeps the stable `E2001`
//! diagnostic with no artifact.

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

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("fixtures")
        .join("phase-3")
        .join("cleanup-edges")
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
            "yom-cleanup-{label}-{}-{counter}",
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
    let id = sources.add_file("cleanup.yom", source);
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

const TICKET_DECL: &str = concat!(
    "resource Ticket:\n",
    "    id: int\n",
    "\n",
    "    fn close(mut self):\n",
    "        print(self.id)\n",
    "\n",
);

fn ticket_source(rest: &str) -> String {
    format!("{TICKET_DECL}{rest}")
}

#[test]
fn nested_fixture_continue_and_break_release_only_their_scopes() {
    // Iteration 1 (`continue`): the inner local 4 closes before the
    // per-iteration scoped owner 2, and the outer owner 1 stays
    // live. Iteration 2 (`break`): inner 4 then scoped 3. The loop
    // exit prints 9 inside the outer suite, and the outer owner 1
    // closes only at suite fallthrough.
    assert_fixture_stdout("nested.yom", "4\n2\n4\n3\n9\n1\n");
}

#[test]
fn transfer_fixture_returned_owner_outlives_the_scoped_close() {
    // The return operand (local ticket 5) is snapshotted before
    // cleanup, so the scoped owner 6 closes first; the caller then
    // prints 9 while holding the transferred owner, which drops
    // (5) only at the caller's exit. The callee never drops the
    // transferred value itself.
    assert_fixture_stdout("transfer.yom", "6\n9\n5\n");
}

#[test]
fn transfer_through_an_ensures_exit_path_keeps_the_same_order() {
    // Same transfer, but the shared exit path (postconditions) is
    // present, so the return value moves into the result local
    // before the scoped close. The observable order is unchanged:
    // scoped 6, caller's 9, transferred owner 5.
    assert_stdout(
        "transfer-ensures",
        &ticket_source(concat!(
            "fn make() -> Ticket:\n",
            "    ensures result.id == 5\n",
            "    let ticket = Ticket { id: 5 }\n",
            "    with scoped = Ticket { id: 6 }:\n",
            "        return ticket\n",
            "\n",
            "fn main():\n",
            "    let returned = make()\n",
            "    print(9)\n",
        )),
        "6\n9\n5\n",
    );
}

#[test]
fn transfer_fixture_variants_keep_the_same_order() {
    // The transferred ticket is an ordinary local declared inside
    // the suite: the return move retires it, the scoped owner 6
    // closes, and the caller prints 9 before the transferred 5.
    assert_stdout(
        "transfer-defined-inside",
        &ticket_source(concat!(
            "fn make() -> Ticket:\n",
            "    with scoped = Ticket { id: 6 }:\n",
            "        let ticket = Ticket { id: 5 }\n",
            "        return ticket\n",
            "\n",
            "fn main():\n",
            "    let returned = make()\n",
            "    print(9)\n",
        )),
        "6\n9\n5\n",
    );
    // The transferred ticket is constructed inline in the return
    // operand: its temporary moves into the result (or is returned
    // directly) and is never dropped by the callee's cleanup.
    assert_stdout(
        "transfer-inline-construction",
        &ticket_source(concat!(
            "fn make() -> Ticket:\n",
            "    with scoped = Ticket { id: 6 }:\n",
            "        return Ticket { id: 5 }\n",
            "\n",
            "fn main():\n",
            "    let returned = make()\n",
            "    print(9)\n",
        )),
        "6\n9\n5\n",
    );
}

#[test]
fn transferred_owner_reuse_is_e2001() {
    // `ticket` moves into `outgoing`; reading it afterwards is a
    // use after move (`E2001`), rejected with no artifact.
    assert_source_codes(
        &ticket_source(concat!(
            "fn make() -> Ticket:\n",
            "    let ticket = Ticket { id: 5 }\n",
            "    with scoped = Ticket { id: 6 }:\n",
            "        let outgoing = ticket\n",
            "        print(ticket.id)\n",
            "        return outgoing\n",
            "\n",
            "fn main():\n",
            "    print(9)\n",
        )),
        "transferred-reuse",
        &["E2001"],
    );
}

#[test]
fn void_return_and_nested_with_break_release_only_crossed_scopes() {
    // A bare `return` inside a loop inside nested `with` suites
    // drops every crossed scope in reverse order (inner 4, scoped
    // iter 2, outer 1); the caller then prints 9.
    assert_stdout(
        "void-return-from-loop",
        &ticket_source(concat!(
            "fn run():\n",
            "    with outer = Ticket { id: 1 }:\n",
            "        var i = 0\n",
            "        while i < 10:\n",
            "            with iter = Ticket { id: 2 }:\n",
            "                let inner = Ticket { id: 4 }\n",
            "                return\n",
            "\n",
            "fn main():\n",
            "    run()\n",
            "    print(9)\n",
        )),
        "4\n2\n1\n9\n",
    );
    // `break` inside a `with` nested in another `with` inside the
    // loop drops the suite local (4), the inner scoped owner (3)
    // and the middle scoped owner (2), but not the outer owner
    // (1), which survives until suite fallthrough after print(9).
    assert_stdout(
        "nested-with-break",
        &ticket_source(concat!(
            "fn main():\n",
            "    with outer = Ticket { id: 1 }:\n",
            "        var i = 0\n",
            "        while i < 1:\n",
            "            with mid = Ticket { id: 2 }:\n",
            "                with inner_scoped = Ticket { id: 3 }:\n",
            "                    let local = Ticket { id: 4 }\n",
            "                    i += 1\n",
            "                    break\n",
            "        print(9)\n",
        )),
        "4\n3\n2\n9\n1\n",
    );
}

#[test]
fn initializer_failure_with_earlier_field_temporary_releases_only_live_owners() {
    // The first field's string temporary is already evaluated when
    // the second field's `?` fails: that temporary is cleaned up
    // silently, the not-yet-constructed `Pair` never acquires a
    // shell (no close prints an uninitialized id), the live scoped
    // owner 1 still drops, and the caller prints 9.
    assert_stdout(
        "initializer-failure-earlier-temporary",
        concat!(
            "resource Ticket:\n",
            "    id: int\n",
            "\n",
            "    fn close(mut self):\n",
            "        print(self.id)\n",
            "\n",
            "resource Pair:\n",
            "    label: string\n",
            "    id: int\n",
            "\n",
            "    fn close(mut self):\n",
            "        print(self.id)\n",
            "\n",
            "fn make_label() -> string:\n",
            "    return \"x\"\n",
            "\n",
            "fn fail_id() -> Result[int, string]:\n",
            "    return Result.Err(\"no id\")\n",
            "\n",
            "fn run() -> Result[int, string]:\n",
            "    with scoped = Ticket { id: 1 }:\n",
            "        let pair = Pair { label: make_label(), id: fail_id()? }\n",
            "        return Result.Ok(pair.id)\n",
            "\n",
            "fn main():\n",
            "    match run():\n",
            "        case Result.Ok(n):\n",
            "            print(n)\n",
            "        case Result.Err(e):\n",
            "            print(9)\n",
        ),
        "1\n9\n",
    );
}

#[test]
fn early_fixture_initializer_failure_releases_live_owners_only() {
    // Failing `?` in the third ticket's field initializer: the
    // already-live local 2 and scoped owner 1 drop in reverse
    // order, there is no close for the never-acquired third
    // ticket, and the caller matches `Err` and prints 9. The
    // successful control falls through the suite instead: third
    // 3, local 2, scoped 1 close in order and the caller prints
    // the returned 3.
    assert_fixture_stdout("early.yom", "2\n1\n9\n3\n2\n1\n3\n");
}

#[test]
fn return_from_inside_a_loop_releases_every_crossed_scope() {
    // The return snapshot (inner id 4) is taken first, then the
    // crossed scopes drop in reverse order: inner local 4,
    // per-iteration scoped owner 2, outer owner 1. The caller
    // prints the returned snapshot 4.
    assert_stdout(
        "return-from-loop",
        &ticket_source(concat!(
            "fn run() -> int:\n",
            "    with outer = Ticket { id: 1 }:\n",
            "        var i = 0\n",
            "        while i < 10:\n",
            "            with iter = Ticket { id: 2 }:\n",
            "                let inner = Ticket { id: 4 }\n",
            "                return inner.id\n",
            "    return 0\n",
            "\n",
            "fn main():\n",
            "    print(run())\n",
        )),
        "4\n2\n1\n4\n",
    );
}

#[test]
fn error_from_inside_a_loop_releases_every_crossed_scope() {
    // A propagated `Err` is a normal return: the live owners drop
    // in reverse order (inner 4, scoped iter 2, outer 1), the
    // pending `?` result is never produced, and the caller matches
    // `Err` and prints 9.
    assert_stdout(
        "error-from-loop",
        &ticket_source(concat!(
            "fn boom() -> Result[int, string]:\n",
            "    return Result.Err(\"boom\")\n",
            "\n",
            "fn run() -> Result[int, string]:\n",
            "    with outer = Ticket { id: 1 }:\n",
            "        var i = 0\n",
            "        while i < 1:\n",
            "            with iter = Ticket { id: 2 }:\n",
            "                let inner = Ticket { id: 4 }\n",
            "                i += 1\n",
            "                let value = boom()?\n",
            "                return Result.Ok(value)\n",
            "    return Result.Ok(0)\n",
            "\n",
            "fn main():\n",
            "    match run():\n",
            "        case Result.Ok(n):\n",
            "            print(n)\n",
            "        case Result.Err(e):\n",
            "            print(9)\n",
        )),
        "4\n2\n1\n9\n",
    );
}

#[test]
fn inner_loop_break_leaves_the_outer_loop_scopes_live() {
    // Breaking the inner loop releases only the inner loop body's
    // local (5); the enclosing iteration's local (4), its scoped
    // owner (2) and the outer owner (1) all stay live, so the
    // suite prints 9 before the outer break drops 4 then 2 and
    // the outer suite fallthrough drops 1.
    assert_stdout(
        "nested-loop-break",
        &ticket_source(concat!(
            "fn main():\n",
            "    with outer = Ticket { id: 1 }:\n",
            "        var i = 0\n",
            "        while i < 1:\n",
            "            with iter = Ticket { id: 2 }:\n",
            "                let inner = Ticket { id: 4 }\n",
            "                var j = 0\n",
            "                while j < 1:\n",
            "                    let loop_inner = Ticket { id: 5 }\n",
            "                    j += 1\n",
            "                    break\n",
            "                print(9)\n",
            "                i += 1\n",
            "                break\n",
        )),
        "5\n9\n4\n2\n1\n",
    );
}
