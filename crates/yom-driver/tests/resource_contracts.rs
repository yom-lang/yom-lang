//! P3.17 driver tests: resource invariant boundaries (ADR-024
//! section B).
//!
//! A resource `invariant` is checked after complete construction
//! (including zero-field allocation), at ordinary method entry
//! (before `requires`) and normal exit (after `ensures`, including
//! `Err` returns), and at function entry when passed as an
//! invariant-bearing parameter (ADR-028), never in the verified
//! destruction hook. External field mutation through a protected
//! path is `E2018`; shape defects keep `E2020`/`E2019`. Every runtime
//! case compares exact stdout, trap kind and clause span on the
//! interpreter and the native backend (the native binary runs as a
//! subprocess and aborts).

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
        .join("resource-contracts")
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
            "yom-resource-contracts-{label}-{}-{counter}",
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
    let id = sources.add_file("resource_contracts.yom", source);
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

/// Runs one source identically on both backends and returns the
/// interpreter result.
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

/// Asserts an abort on both backends: the interpreter traps with
/// `expected_kind` at a span whose text is exactly `expected_span_text`,
/// the native subprocess prints exactly `expected_stdout` and its
/// fatal line names the same category and the span's line/column.
fn assert_trap(
    label: &str,
    source: &str,
    expected_kind: TrapKind,
    expected_stdout: &str,
    expected_span_text: &str,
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
    let (_interpreted, native) = {
        let (result, output) = run_both(label, source);
        (result, output)
    };
    assert!(!native.status.success(), "{label}: native should abort");
    assert_eq!(
        String::from_utf8_lossy(&native.stdout),
        expected_stdout,
        "{label}: native stdout"
    );
    let stderr = String::from_utf8_lossy(&native.stderr).into_owned();
    let first_line = stderr.lines().next().unwrap_or("").to_owned();
    assert!(
        first_line.contains(expected_kind.message())
            && first_line.contains(&format!("at line {line}, column {column}")),
        "{label}: expected fatal line for {} at {line}:{column}, got {first_line:?}",
        expected_kind.message()
    );
}

fn assert_codes_span(label: &str, source: &str, code: &str, span_text: &str) {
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
    assert_eq!(diagnostic.code.as_str(), code, "{label}: {diagnostic:?}");
    let span = diagnostic.span.expect("diagnostic span");
    assert_eq!(&source[span.start()..span.end()], span_text, "{label}");
    let executable = temp.join(&executable_name("program-bin"));
    let built = build_file(&path, &executable);
    assert!(built.has_errors(), "{label}: build unexpectedly succeeded");
    assert!(built.artifact.is_none(), "{label}: artifact produced");
}

const TICKET: &str = concat!(
    "resource Ticket:\n",
    "    id: int\n",
    "    invariant self.id > 0\n",
    "\n",
    "    fn renumber(mut self, next: int):\n",
    "        requires next > 0\n",
    "        ensures self.id == next\n",
    "        self.id = next\n",
    "\n",
    "    fn close(mut self):\n",
    "        print(self.id)\n",
    "        self.id = 0\n",
    "\n",
);

#[test]
fn ticket_fixture_exact_lines() {
    // Construction (7), the checked renumber to 8, then the hook
    // printing 8 and clearing the field with no exit check.
    let source = fs::read_to_string(fixtures_dir().join("ticket.yom")).expect("fixture readable");
    assert_stdout("ticket-fixture", &source, "7\n8\n8\n");
}

#[test]
fn invalid_construction_traps_at_the_invariant_before_exposure() {
    let source = format!(
        "{TICKET}fn main():\n    print(1)\n    let ticket = Ticket {{ id: 0 }}\n    print(2)\n"
    );
    assert_trap(
        "invalid-construction",
        &source,
        TrapKind::InvariantFailed,
        "1\n",
        "invariant self.id > 0",
    );
}

#[test]
fn zero_field_false_invariant_traps_after_allocation() {
    let source = concat!(
        "resource Empty:\n",
        "    invariant false\n",
        "\n",
        "    fn close(mut self):\n",
        "        print(9)\n",
        "\n",
        "fn main():\n",
        "    print(1)\n",
        "    let e = Empty {}\n",
        "    print(2)\n",
    );
    assert_trap(
        "zero-field-invariant",
        source,
        TrapKind::InvariantFailed,
        "1\n",
        "invariant false",
    );
}

#[test]
fn method_returning_invalid_state_traps_at_the_exit_invariant() {
    let source = concat!(
        "resource Ticket:\n",
        "    id: int\n",
        "    invariant self.id > 0\n",
        "\n",
        "    fn spoil(mut self):\n",
        "        self.id = 0\n",
        "\n",
        "    fn close(mut self):\n",
        "        print(self.id)\n",
        "\n",
        "fn main():\n",
        "    print(1)\n",
        "    var ticket = Ticket { id: 7 }\n",
        "    ticket.spoil()\n",
        "    print(2)\n",
    );
    assert_trap(
        "exit-invariant",
        source,
        TrapKind::InvariantFailed,
        "1\n",
        "invariant self.id > 0",
    );
}

#[test]
fn failing_ensures_takes_precedence_over_the_exit_invariant() {
    let source = concat!(
        "resource Ticket:\n",
        "    id: int\n",
        "    invariant self.id > 0\n",
        "\n",
        "    fn bad(mut self):\n",
        "        ensures self.id > 100\n",
        "        self.id = 0\n",
        "\n",
        "    fn close(mut self):\n",
        "        print(self.id)\n",
        "\n",
        "fn main():\n",
        "    print(1)\n",
        "    var ticket = Ticket { id: 7 }\n",
        "    ticket.bad()\n",
        "    print(2)\n",
    );
    assert_trap(
        "ensures-precedence",
        source,
        TrapKind::PostconditionFailed,
        "1\n",
        "ensures self.id > 100",
    );
}

#[test]
fn entry_invariant_precedes_requires_on_reentry_while_invalid() {
    // `break_and_inspect` temporarily breaks the invariant through
    // its own `self`; the nested ordinary call traps at its entry
    // invariant, before its (also failing) precondition.
    let source = concat!(
        "resource Ticket:\n",
        "    id: int\n",
        "    invariant self.id > 0\n",
        "\n",
        "    fn inspect(self) -> int:\n",
        "        requires self.id > 100\n",
        "        return self.id\n",
        "\n",
        "    fn break_and_inspect(mut self):\n",
        "        self.id = 0\n",
        "        print(self.inspect())\n",
        "\n",
        "    fn close(mut self):\n",
        "        print(self.id)\n",
        "\n",
        "fn main():\n",
        "    var ticket = Ticket { id: 7 }\n",
        "    ticket.break_and_inspect()\n",
    );
    assert_trap(
        "reentry-entry-invariant",
        source,
        TrapKind::InvariantFailed,
        "",
        "invariant self.id > 0",
    );
}

#[test]
fn ordinary_calls_made_by_the_hook_keep_their_own_checks() {
    // The hook itself skips exit/entry checks (it may clear `id`),
    // but the ordinary `touch` call it makes is checked at its own
    // entry boundary and traps after the clear.
    let source = concat!(
        "resource Ticket:\n",
        "    id: int\n",
        "    invariant self.id > 0\n",
        "\n",
        "    fn touch(self):\n",
        "        print(99)\n",
        "\n",
        "    fn close(mut self):\n",
        "        self.id = 0\n",
        "        self.touch()\n",
        "\n",
        "fn main():\n",
        "    print(1)\n",
        "    let ticket = Ticket { id: 7 }\n",
        "    print(2)\n",
    );
    assert_trap(
        "hook-ordinary-call",
        source,
        TrapKind::InvariantFailed,
        "1\n2\n",
        "invariant self.id > 0",
    );
}

#[test]
fn propagate_before_the_final_initializer_runs_no_invariant_or_hook() {
    let err_source = concat!(
        "resource Ticket:\n",
        "    id: int\n",
        "    dep: int\n",
        "    invariant self.id > 0\n",
        "\n",
        "    fn close(mut self):\n",
        "        print(self.id)\n",
        "\n",
        "fn fail() -> Result[int, string]:\n",
        "    return Result.Err(\"no\")\n",
        "\n",
        "fn make() -> Result[int, string]:\n",
        "    let ticket = Ticket { id: 1, dep: fail()? }\n",
        "    return Result.Ok(ticket.id)\n",
        "\n",
        "fn main():\n",
        "    match make():\n",
        "        case Result.Ok(n):\n",
        "            print(n)\n",
        "        case Result.Err(e):\n",
        "            print(9)\n",
    );
    // The shell is never allocated: no invariant and no hook line.
    assert_stdout("propagate-before-initializer", err_source, "9\n");

    let ok_source = err_source.replace("return Result.Err(\"no\")", "return Result.Ok(5)");
    assert_ne!(ok_source, err_source);
    // Passing control: construction checks the invariant, the
    // returned value is read, the drop closes once, caller prints.
    assert_stdout("propagate-before-initializer-ok", &ok_source, "1\n1\n");
}

#[test]
fn external_direct_and_nested_writes_are_e2018() {
    let direct =
        format!("{TICKET}fn main():\n    var ticket = Ticket {{ id: 7 }}\n    ticket.id = 8\n");
    assert_codes_span("external-direct", &direct, "E2018", "ticket.id");

    let compound =
        format!("{TICKET}fn main():\n    var ticket = Ticket {{ id: 7 }}\n    ticket.id += 1\n");
    assert_codes_span("external-compound", &compound, "E2018", "ticket.id");

    let outer = concat!(
        "struct Inner:\n",
        "    value: int\n",
        "    invariant self.value >= 0\n",
        "\n",
        "    fn set(mut self, v: int):\n",
        "        self.value = v\n",
        "\n",
        "resource Outer:\n",
        "    inner: Inner\n",
        "    invariant self.inner.value >= 0\n",
        "\n",
        "    fn close(mut self):\n",
        "        print(self.inner.value)\n",
        "\n",
        "fn main():\n",
        "    var o = Outer { inner: Inner { value: 1 } }\n",
        "    o.inner.value = -1\n",
    );
    assert_codes_span("external-nested", outer, "E2018", "o.inner");

    let method_through_field = outer.replace("o.inner.value = -1", "o.inner.set(-1)");
    assert_ne!(method_through_field, outer);
    assert_codes_span("external-method", &method_through_field, "E2018", "o.inner");
}

#[test]
fn invalid_invariant_shapes_keep_e2020_and_e2019() {
    let non_bool = concat!(
        "resource Ticket:\n",
        "    id: int\n",
        "    invariant self.id\n",
        "\n",
        "    fn close(mut self):\n",
        "        print(self.id)\n",
        "\n",
        "fn main():\n",
        "    print(1)\n",
    );
    assert_codes_span("invariant-non-bool", non_bool, "E2020", "self.id");

    let impure = concat!(
        "resource Ticket:\n",
        "    id: int\n",
        "    invariant print(self.id) == 0\n",
        "\n",
        "    fn close(mut self):\n",
        "        print(self.id)\n",
        "\n",
        "fn main():\n",
        "    print(1)\n",
    );
    assert_codes_span("invariant-impure", impure, "E2020", "print(self.id)");

    // Constructing a resource inside an invariant is impure at the
    // literal, exactly as in `requires`/`ensures`.
    let constructed = concat!(
        "resource Ticket:\n",
        "    id: int\n",
        "\n",
        "    fn close(mut self):\n",
        "        print(self.id)\n",
        "\n",
        "struct S:\n",
        "    x: int\n",
        "    invariant Ticket { id: 1 }.id > 0\n",
        "\n",
        "fn main():\n",
        "    print(1)\n",
    );
    assert_codes_span(
        "invariant-resource-literal",
        constructed,
        "E2020",
        "Ticket { id: 1 }",
    );

    // A whole-resource `old(...)` capture remains E2019.
    let whole_old = concat!(
        "resource Ticket:\n",
        "    id: int\n",
        "\n",
        "    fn close(mut self):\n",
        "        print(self.id)\n",
        "\n",
        "fn f(t: Ticket) -> bool:\n",
        "    ensures old(t) == result\n",
        "    return t.id == 1\n",
        "\n",
        "fn main():\n",
        "    print(1)\n",
    );
    let temp = TempDir::new("invariant-whole-old");
    let path = temp.write("program.yom", whole_old);
    let outcome = check_file(&path);
    let found: Vec<&str> = outcome
        .diagnostics
        .iter()
        .map(|d| d.code.as_str())
        .collect();
    assert_eq!(found, ["E2019"], "{found:?}");
}

#[test]
fn scalar_old_capture_is_allowed_and_plain_resources_still_mutate() {
    let with_old = concat!(
        "resource Ticket:\n",
        "    id: int\n",
        "    invariant self.id > 0\n",
        "\n",
        "    fn bump(mut self):\n",
        "        ensures self.id == old(self.id) + 1\n",
        "        self.id += 1\n",
        "\n",
        "    fn close(mut self):\n",
        "        print(self.id)\n",
        "\n",
        "fn main():\n",
        "    var ticket = Ticket { id: 7 }\n",
        "    ticket.bump()\n",
        "    print(ticket.id)\n",
    );
    assert_stdout("scalar-old", with_old, "8\n8\n");

    // A resource without invariants keeps ordinary field mutation.
    let plain = concat!(
        "resource Plain:\n",
        "    id: int\n",
        "\n",
        "    fn close(mut self):\n",
        "        print(self.id)\n",
        "\n",
        "fn main():\n",
        "    var p = Plain { id: 7 }\n",
        "    p.id = 8\n",
        "    print(p.id)\n",
    );
    assert_stdout("plain-resource-mutation", plain, "8\n8\n");
}

#[test]
fn ordinary_struct_close_method_still_checks_invariants() {
    // An ordinary struct may define and call `close`; it is not the
    // destruction hook, so its exit invariant still traps.
    let trap = concat!(
        "struct Token:\n",
        "    id: int\n",
        "    invariant self.id > 0\n",
        "\n",
        "    fn close(mut self):\n",
        "        self.id = 0\n",
        "\n",
        "fn main():\n",
        "    print(1)\n",
        "    var t = Token { id: 1 }\n",
        "    t.close()\n",
        "    print(2)\n",
    );
    assert_trap(
        "ordinary-close-exit",
        trap,
        TrapKind::InvariantFailed,
        "1\n",
        "invariant self.id > 0",
    );

    let passing = trap.replace("        self.id = 0\n", "        print(self.id)\n");
    assert_ne!(passing, trap);
    assert_stdout("ordinary-close-ok", &passing, "1\n1\n2\n");
}

// The resource is freshly constructed inside `make` and returned once;
// the return transfer adds no recheck (ADR-028 checks parameters at the
// callee entry, not return values of free functions), and the single
// owner still closes exactly once.
#[test]
fn returned_owner_is_not_rechecked_and_closes_once() {
    let source = concat!(
        "resource Ticket:\n",
        "    id: int\n",
        "    invariant self.id > 0\n",
        "\n",
        "    fn close(mut self):\n",
        "        print(self.id)\n",
        "\n",
        "fn make() -> Ticket:\n",
        "    return Ticket { id: 3 }\n",
        "\n",
        "fn main():\n",
        "    let ticket = make()\n",
        "    print(ticket.id)\n",
    );
    assert_stdout("return-transfer-no-recheck", source, "3\n3\n");
}
