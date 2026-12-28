//! P3.11 driver tests: resource declarations (ADR-021).
//!
//! Valid programs execute identically in the interpreter and native
//! backends (both through the enforcing driver pipeline): destruction
//! hooks run exactly once on normal drops, before field release, with
//! a zero live-allocation delta after every owner is gone. Invalid
//! programs keep stable diagnostics (E2026 for resource-shape errors,
//! existing codes elsewhere) in human and JSON rendering and produce
//! no artifact. The one bundled-import fixture (`ticket.yom`) runs
//! natively through the full pipeline; its import-free twin runs on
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
        .join("resources")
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
            "yom-resources-{label}-{}-{counter}",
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
    let id = sources.add_file("resources.yom", source);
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

/// Native-only run through the full driver pipeline (bundled imports
/// included), for fixtures the single-module harness cannot resolve.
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

fn assert_fixture_codes(fixture: &str, expected: &[&str]) {
    let path = fixtures_dir().join(fixture);
    assert_source_path_codes(&path, fixture, expected);
}

fn assert_source_codes(source: &str, label: &str, expected: &[&str]) {
    let temp = TempDir::new(label);
    let path = temp.write("program.yom", source);
    assert_source_path_codes(&path, label, expected);
}

fn assert_source_path_codes(path: &Path, label: &str, expected: &[&str]) {
    let (codes, messages, internal) = check_path(path);
    let expected: Vec<String> = expected.iter().map(|code| code.to_string()).collect();
    assert_eq!(codes, expected, "{label}: {messages:?}");
    assert!(!internal, "{label}: diagnostic must not be internal");
    let temp = TempDir::new(&format!("{label}-build"));
    let executable = temp.join(&executable_name("program-bin"));
    let outcome = build_file(path, &executable);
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

const TICKET_DECL: &str = concat!(
    "resource Ticket:\n",
    "    id: int\n",
    "\n",
    "    fn close(mut self):\n",
    "        print(self.id)\n",
    "\n",
);

/// Composes a test source from the shared `Ticket` resource
/// declaration prefix plus the variant body.
fn ticket_source(rest: &str) -> String {
    format!("{TICKET_DECL}{rest}")
}

#[test]
fn ticket_fixture_runs_natively_with_bundled_import() {
    run_fixture_native("ticket.yom", "7\n7\n7\n");
}

#[test]
fn ticket_example_runs_on_both_backends() {
    let source = &ticket_source(concat!(
        "fn show(ticket: Ticket):\n",
        "    print(ticket.id)\n",
        "\n",
        "fn main():\n",
        "    let first = Ticket { id: 7 }\n",
        "    show(first)\n",
        "    let last = first\n",
        "    show(last)\n",
    ));
    assert_stdout("ticket-example", source, "7\n7\n7\n");
}

#[test]
fn owners_fixture_closes_in_order_with_zero_delta() {
    assert_fixture_stdout("owners.yom", "A\nB\nD\nC\n0\n");
}

#[test]
fn partial_fixture_runs_no_hook_and_frees_the_string() {
    assert_fixture_stdout("partial.yom", "error\n0\n");
}

#[test]
fn partial_paired_success_closes_once() {
    let source = concat!(
        "resource Partial:\n",
        "    label: string\n",
        "    value: int\n",
        "\n",
        "    fn close(mut self):\n",
        "        print(self.label)\n",
        "\n",
        "fn succeed() -> Result[int, string]:\n",
        "    return Result.Ok(7)\n",
        "\n",
        "fn run() -> Result[int, string]:\n",
        "    let p = Partial { label: \"made\", value: succeed()? }\n",
        "    return Result.Ok(p.value)\n",
        "\n",
        "fn main():\n",
        "    match run():\n",
        "        case Result.Ok(n):\n",
        "            print(n)\n",
        "        case Result.Err(e):\n",
        "            print(e)\n",
    );
    assert_stdout("partial-success", source, "made\n7\n");
}

#[test]
fn allocation_probe_observes_live_owner_and_string_in_close() {
    assert_fixture_stdout("allocation.yom", "2\nlive\n0\n");
}

#[test]
fn zero_field_resource_constructs_and_drops() {
    assert_fixture_stdout("zero.yom", "made\nclosed\n");
}

#[test]
fn initialized_var_replacement_closes_both_owners_once() {
    let source = concat!(
        "resource Ticket:\n",
        "    label: string\n",
        "\n",
        "    fn close(mut self):\n",
        "        print(self.label)\n",
        "\n",
        "fn main():\n",
        "    var t = Ticket { label: \"first\" }\n",
        "    t = Ticket { label: \"second\" }\n",
    );
    assert_stdout("var-replacement", source, "first\nsecond\n");
}

#[test]
fn temporary_resource_closes_at_statement_end() {
    let source = &ticket_source(concat!(
        "fn show(ticket: Ticket):\n",
        "    print(ticket.id)\n",
        "\n",
        "fn main():\n",
        "    show(Ticket { id: 9 })\n",
    ));
    assert_stdout("temporary", source, "9\n9\n");
}

#[test]
fn mutable_field_update_is_visible_to_the_hook() {
    let source = &ticket_source(concat!(
        "fn main():\n",
        "    var t = Ticket { id: 1 }\n",
        "    t.id = 41\n",
        "    t.id += 1\n",
        "    print(t.id)\n",
    ));
    assert_stdout("mutable-field", source, "42\n42\n");
}

#[test]
fn returned_owner_transfers_and_take_consumes_once() {
    let source = &ticket_source(concat!(
        "fn make() -> Ticket:\n",
        "    return Ticket { id: 3 }\n",
        "\n",
        "fn consume(take t: Ticket):\n",
        "    print(t.id)\n",
        "\n",
        "fn main():\n",
        "    let t = make()\n",
        "    consume(move t)\n",
    ));
    assert_stdout("take-return", source, "3\n3\n");
}

#[test]
fn snapshot_reads_field_before_later_mutation() {
    let source = concat!(
        "resource Pair:\n",
        "    a: int\n",
        "    b: int\n",
        "\n",
        "    fn close(mut self):\n",
        "        print(self.a)\n",
        "        print(self.b)\n",
        "\n",
        "fn bump(mut n: int) -> int:\n",
        "    n += 1\n",
        "    return n\n",
        "\n",
        "fn main():\n",
        "    var x = 1\n",
        "    let p = Pair { a: x, b: bump(mut x) }\n",
    );
    assert_stdout("snapshot", source, "1\n2\n");
}

#[test]
fn outer_temporary_closes_before_inner_initializer_owner() {
    // Deferred allocation creates the outer shell after the inner
    // initializer owner, so reverse creation order drops the outer
    // temporary first (printing 105 via its hook arithmetic).
    let source = concat!(
        "resource Inner:\n",
        "    id: int\n",
        "\n",
        "    fn close(mut self):\n",
        "        print(self.id)\n",
        "\n",
        "resource Outer:\n",
        "    n: int\n",
        "\n",
        "    fn close(mut self):\n",
        "        print(self.n + 100)\n",
        "\n",
        "fn describe(outer: Outer):\n",
        "    print(outer.n)\n",
        "\n",
        "fn main():\n",
        "    describe(Outer { n: Inner { id: 5 }.id })\n",
    );
    assert_stdout("outer-inner", source, "5\n105\n5\n");
}

#[test]
fn recursive_close_constructs_an_independent_owner() {
    let source = concat!(
        "resource Node:\n",
        "    id: int\n",
        "\n",
        "    fn close(mut self):\n",
        "        print(self.id)\n",
        "        if self.id == 2:\n",
        "            let inner = Node { id: 1 }\n",
        "\n",
        "fn main():\n",
        "    let n = Node { id: 2 }\n",
    );
    assert_stdout("recursive-close", source, "2\n1\n");
}

#[test]
fn ordinary_struct_close_and_identifier_controls_stay_ordinary() {
    // An ordinary struct may define and call `close`.
    assert_stdout(
        "plain-close",
        concat!(
            "struct Plain:\n",
            "    id: int\n",
            "\n",
            "    fn close(mut self):\n",
            "        print(self.id)\n",
            "\n",
            "fn main():\n",
            "    var p = Plain { id: 4 }\n",
            "    p.close()\n",
        ),
        "4\n",
    );
    // A struct literally named `resource` keeps its ordinary meaning.
    assert_stdout(
        "struct-named-resource",
        concat!(
            "struct resource:\n",
            "    value: int\n",
            "\n",
            "fn main():\n",
            "    let r = resource { value: 6 }\n",
            "    print(r.value)\n",
        ),
        "6\n",
    );
    // A function named `resource` is an ordinary function.
    assert_stdout(
        "fn-named-resource",
        concat!(
            "fn resource() -> int:\n",
            "    return 11\n",
            "\n",
            "fn main():\n",
            "    print(resource())\n",
        ),
        "11\n",
    );
    // A local named `resource` is an ordinary binding.
    assert_stdout(
        "local-named-resource",
        concat!(
            "fn main():\n",
            "    let resource = 12\n",
            "    print(resource + 1)\n",
        ),
        "13\n",
    );
    // A user-defined `clone` shadows the builtin and stays ordinary
    // (with the usual W2001 shadow warning, not an error).
    assert_stdout(
        "user-clone",
        &ticket_source(concat!(
            "fn clone(t: Ticket) -> int:\n",
            "    return t.id\n",
            "\n",
            "fn main():\n",
            "    let t = Ticket { id: 8 }\n",
            "    print(clone(t))\n",
        )),
        "8\n8\n",
    );
}

#[test]
fn invalid_fixtures_have_stable_codes_and_no_artifact() {
    assert_fixture_codes("invalid_clone.yom", &["E2026"]);
    assert_fixture_codes("invalid_move.yom", &["E2001"]);
    assert_fixture_codes("invalid_close.yom", &["E2026"]);
}

#[test]
fn uninitialized_resource_bindings_are_e2026() {
    // Followed by a whole assignment.
    assert_source_codes(
        &ticket_source(concat!(
            "fn main():\n",
            "    var t: Ticket\n",
            "    t = Ticket { id: 7 }\n",
            "    print(t.id)\n",
        )),
        "uninit-whole-assign",
        &["E2026"],
    );
    // Followed by a field assignment.
    assert_source_codes(
        &ticket_source(concat!(
            "fn main():\n",
            "    var t: Ticket\n",
            "    t.id = 7\n",
        )),
        "uninit-field-assign",
        &["E2026"],
    );
    // No later use at all.
    assert_source_codes(
        &ticket_source(concat!(
            "fn main():\n",
            "    var t: Ticket\n",
            "    print(1)\n",
        )),
        "uninit-unused",
        &["E2026"],
    );
    // Zero-field types need an initializer too.
    assert_source_codes(
        concat!(
            "resource Empty:\n",
            "    fn close(mut self):\n",
            "        print(1)\n",
            "\n",
            "fn main():\n",
            "    var e: Empty\n",
            "    print(2)\n",
        ),
        "uninit-zero-field",
        &["E2026"],
    );
}

#[test]
fn resource_declaration_shape_errors_are_e2026() {
    // Missing hook: E2026 on the type name.
    assert_source_codes(
        concat!(
            "resource Ticket:\n",
            "    id: int\n",
            "\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        "missing-hook",
        &["E2026"],
    );
    // A resource `invariant` is no longer E2026: since P3.17 it is
    // checked at construction and ordinary method boundaries (see
    // `resource_contracts.rs` for the positive and negative coverage
    // that replaces this temporary-ban expectation).
    // Invalid hook shapes: each is E2026 at the hook name.
    for (label, hook) in [
        (
            "hook-pub",
            "    pub fn close(mut self):\n        print(self.id)\n",
        ),
        (
            "hook-read-receiver",
            "    fn close(self):\n        print(self.id)\n",
        ),
        ("hook-no-receiver", "    fn close():\n        print(1)\n"),
        (
            "hook-extra-param",
            "    fn close(mut self, extra: int):\n        print(self.id)\n",
        ),
        (
            "hook-return",
            "    fn close(mut self) -> int:\n        return self.id\n",
        ),
        (
            "hook-clause",
            "    fn close(mut self):\n        requires self.id > 0\n        print(self.id)\n",
        ),
    ] {
        let source = format!("resource Ticket:\n    id: int\n\n{hook}\nfn main():\n    print(1)\n");
        assert_source_codes(&source, label, &["E2026"]);
    }
    // Duplicate close: E2017 on the later name, even when the later
    // signature is itself invalid; the first hook is not revalidated.
    assert_source_codes(
        concat!(
            "resource Ticket:\n",
            "    id: int\n",
            "\n",
            "    fn close(mut self):\n",
            "        print(self.id)\n",
            "\n",
            "    fn close(self):\n",
            "        print(self.id)\n",
            "\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        "duplicate-close-invalid-second",
        &["E2017"],
    );
    // Duplicate top-level name across struct/resource kinds: E2003.
    assert_source_codes(
        concat!(
            "struct Ticket:\n",
            "    id: int\n",
            "\n",
            "resource Ticket:\n",
            "    id: int\n",
            "\n",
            "    fn close(mut self):\n",
            "        print(self.id)\n",
            "\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        "duplicate-top-level",
        &["E2003"],
    );
}

#[test]
fn explicit_hook_calls_are_e2026_by_identity() {
    // Recursive call inside the hook itself.
    assert_source_codes(
        concat!(
            "resource Ticket:\n",
            "    id: int\n",
            "\n",
            "    fn close(mut self):\n",
            "        self.close()\n",
            "\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        "hook-self-call",
        &["E2026"],
    );
    // Indirect call through an ordinary helper.
    assert_source_codes(
        &ticket_source(concat!(
            "fn helper(t: Ticket):\n",
            "    t.close()\n",
            "\n",
            "fn main():\n",
            "    print(1)\n",
        )),
        "hook-indirect-call",
        &["E2026"],
    );
}

#[test]
fn nested_resource_storage_is_e2026() {
    // Ordinary struct field, through a forward reference.
    assert_source_codes(
        concat!(
            "struct Holder:\n",
            "    ticket: Ticket\n",
            "\n",
            "resource Ticket:\n",
            "    id: int\n",
            "\n",
            "    fn close(mut self):\n",
            "        print(self.id)\n",
            "\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        "nested-struct-field-forward",
        &["E2026"],
    );
    // Resource field holding a resource.
    assert_source_codes(
        concat!(
            "resource Outer:\n",
            "    inner: Ticket\n",
            "\n",
            "    fn close(mut self):\n",
            "        print(1)\n",
            "\n",
            "resource Ticket:\n",
            "    id: int\n",
            "\n",
            "    fn close(mut self):\n",
            "        print(self.id)\n",
            "\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        "nested-resource-field",
        &["E2026"],
    );
    // Fixed-array element as a parameter type.
    assert_source_codes(
        &ticket_source(concat!(
            "fn f(xs: [Ticket; 2]):\n",
            "    print(1)\n",
            "\n",
            "fn main():\n",
            "    print(1)\n",
        )),
        "nested-array-element",
        &["E2026"],
    );
    // Enum payload.
    assert_source_codes(
        &ticket_source(concat!(
            "enum Wrapper:\n",
            "    Wrap(Ticket)\n",
            "\n",
            "fn main():\n",
            "    print(1)\n",
        )),
        "nested-enum-payload",
        &["E2026"],
    );
    // Option payload as a struct field.
    assert_source_codes(
        concat!(
            "struct Holder:\n",
            "    maybe: Option[Ticket]\n",
            "\n",
            "resource Ticket:\n",
            "    id: int\n",
            "\n",
            "    fn close(mut self):\n",
            "        print(self.id)\n",
            "\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        "nested-option-payload",
        &["E2026"],
    );
    // Both Result slots as parameter types.
    assert_source_codes(
        &ticket_source(concat!(
            "fn f(r: Result[Ticket, int]):\n",
            "    print(1)\n",
            "\n",
            "fn main():\n",
            "    print(1)\n",
        )),
        "nested-result-ok",
        &["E2026"],
    );
    assert_source_codes(
        &ticket_source(concat!(
            "fn f(r: Result[int, Ticket]):\n",
            "    print(1)\n",
            "\n",
            "fn main():\n",
            "    print(1)\n",
        )),
        "nested-result-err",
        &["E2026"],
    );
}

#[test]
fn inferred_option_and_array_storage_is_single_e2026() {
    // Inferred `Option.Some` payloads (local and literal) must not
    // intern a resource specialization that slips past the annotation
    // guard into MIR verification as an internal E9000.
    assert_source_codes(
        &ticket_source(concat!(
            "fn main():\n",
            "    let t = Ticket { id: 1 }\n",
            "    let maybe = Option.Some(t)\n",
            "    print(1)\n",
        )),
        "inferred-option-local",
        &["E2026"],
    );
    assert_source_codes(
        &ticket_source(concat!(
            "fn main():\n",
            "    let maybe = Option.Some(Ticket { id: 1 })\n",
            "    print(1)\n",
        )),
        "inferred-option-literal",
        &["E2026"],
    );
    // Annotated storage diagnoses once at the annotation, with no
    // second storage diagnostic from the inferred payload.
    assert_source_codes(
        &ticket_source(concat!(
            "fn main():\n",
            "    let maybe: Option[Ticket] = Option.Some(Ticket { id: 1 })\n",
            "    print(1)\n",
        )),
        "annotated-option-some",
        &["E2026"],
    );
    // Inferred array literals: local, literal, and multiple elements
    // (still exactly one E2026).
    assert_source_codes(
        &ticket_source(concat!(
            "fn main():\n",
            "    let t = Ticket { id: 1 }\n",
            "    let xs = [t]\n",
            "    print(1)\n",
        )),
        "inferred-array-local",
        &["E2026"],
    );
    assert_source_codes(
        &ticket_source(concat!(
            "fn main():\n",
            "    let xs = [Ticket { id: 1 }]\n",
            "    print(1)\n",
        )),
        "inferred-array-literal",
        &["E2026"],
    );
    assert_source_codes(
        &ticket_source(concat!(
            "fn main():\n",
            "    let t = Ticket { id: 1 }\n",
            "    let xs = [t, Ticket { id: 2 }]\n",
            "    print(1)\n",
        )),
        "inferred-array-multiple",
        &["E2026"],
    );
    // Nested inferred forms diagnose once at the innermost element.
    assert_source_codes(
        &ticket_source(concat!(
            "fn main():\n",
            "    let xs = [[Ticket { id: 1 }]]\n",
            "    print(1)\n",
        )),
        "inferred-array-nested",
        &["E2026"],
    );
    assert_source_codes(
        &ticket_source(concat!(
            "fn main():\n",
            "    let t = Ticket { id: 1 }\n",
            "    let maybe = Option.Some([t])\n",
            "    print(1)\n",
        )),
        "inferred-option-of-array",
        &["E2026"],
    );
    // Array repeats are resource storage (E2026), never the non-Copy
    // repeat diagnostic (E2016): inferred literal, inferred local,
    // and annotated forms (annotation diagnoses once).
    assert_source_codes(
        &ticket_source(concat!(
            "fn main():\n",
            "    let xs = [Ticket { id: 1 }; 2]\n",
            "    print(1)\n",
        )),
        "inferred-repeat-literal",
        &["E2026"],
    );
    assert_source_codes(
        &ticket_source(concat!(
            "fn main():\n",
            "    let t = Ticket { id: 1 }\n",
            "    let xs = [t; 2]\n",
            "    print(1)\n",
        )),
        "inferred-repeat-local",
        &["E2026"],
    );
    assert_source_codes(
        &ticket_source(concat!(
            "fn main():\n",
            "    let xs: [Ticket; 2] = [Ticket { id: 1 }; 2]\n",
            "    print(1)\n",
        )),
        "annotated-repeat",
        &["E2026"],
    );
    // Annotated normal array literal: the annotation diagnoses once.
    assert_source_codes(
        &ticket_source(concat!(
            "fn main():\n",
            "    let xs: [Ticket; 2] = [Ticket { id: 1 }, Ticket { id: 2 }]\n",
            "    print(1)\n",
        )),
        "annotated-array-literal",
        &["E2026"],
    );
    // Annotated nested forms diagnose once at the annotation; the
    // nested literals under recovery do not cascade.
    assert_source_codes(
        &ticket_source(concat!(
            "fn main():\n",
            "    let xs: [[Ticket; 1]; 1] = [[Ticket { id: 1 }]]\n",
            "    print(1)\n",
        )),
        "annotated-nested-array",
        &["E2026"],
    );
    assert_source_codes(
        &ticket_source(concat!(
            "fn main():\n",
            "    let m: Option[Option[Ticket]] = Option.Some(Option.Some(Ticket { id: 1 }))\n",
            "    print(1)\n",
        )),
        "annotated-nested-option",
        &["E2026"],
    );
    // Inline inferred storage in a return: the declared return
    // annotation already carries the storage error, so the literal
    // adds no cascade.
    assert_source_codes(
        &ticket_source(concat!(
            "fn make() -> [Ticket; 1]:\n",
            "    return [Ticket { id: 1 }]\n",
            "\n",
            "fn main():\n",
            "    print(1)\n",
        )),
        "inferred-array-return",
        &["E2026"],
    );
    // A resource element against a non-resource expected element type
    // is the ordinary expected-type mismatch (single E2005, no
    // storage type formed, no artifact) — storage diagnostics stay
    // reserved for positions that would actually store the resource.
    assert_source_codes(
        &ticket_source(concat!(
            "fn take(xs: [int; 1]):\n",
            "    print(1)\n",
            "\n",
            "fn main():\n",
            "    let t = Ticket { id: 1 }\n",
            "    take([t])\n",
        )),
        "inferred-array-argument-mismatch",
        &["E2005"],
    );
    // The single diagnostic renders identically in human and JSON.
    let rendered = messages_for(
        &ticket_source(concat!(
            "fn main():\n",
            "    let maybe = Option.Some(Ticket { id: 1 })\n",
            "    print(1)\n",
        )),
        "inferred-option-render",
    );
    assert!(rendered.contains("error[E2026]"), "{rendered}");
    assert!(rendered.contains("\"code\":\"E2026\""), "{rendered}");
    assert!(!rendered.contains("E9000"), "{rendered}");
}

#[test]
fn inferred_option_and_array_positive_controls() {
    assert_stdout(
        "option-some-int",
        concat!(
            "fn main():\n",
            "    let maybe = Option.Some(7)\n",
            "    match maybe:\n",
            "        case Option.Some(n):\n",
            "            print(n)\n",
            "        case Option.None:\n",
            "            print(0)\n",
        ),
        "7\n",
    );
    assert_stdout(
        "array-int",
        concat!(
            "fn main():\n",
            "    let xs = [1, 2, 3]\n",
            "    print(xs[0] + xs[2])\n",
        ),
        "4\n",
    );
    assert_stdout(
        "array-repeat-int",
        concat!(
            "fn main():\n",
            "    let xs = [7; 3]\n",
            "    print(xs[1])\n",
        ),
        "7\n",
    );
}

#[test]
fn resource_self_assignment_is_use_after_move() {
    assert_source_codes(
        &ticket_source(concat!(
            "fn main():\n",
            "    var t = Ticket { id: 1 }\n",
            "    t = t\n",
        )),
        "resource-self-assign",
        &["E2001"],
    );
}

#[test]
fn mut_whole_owner_replacement_is_e2026() {
    assert_source_codes(
        &ticket_source(concat!(
            "fn replace(mut t: Ticket):\n",
            "    t = Ticket { id: 2 }\n",
            "\n",
            "fn main():\n",
            "    var t = Ticket { id: 1 }\n",
            "    replace(mut t)\n",
        )),
        "mut-replacement",
        &["E2026"],
    );
}

#[test]
fn contract_effects_and_old_capture_keep_existing_codes() {
    // Resource construction in a contract predicate implies cleanup:
    // impure like a call (E2013).
    assert_source_codes(
        &ticket_source(concat!(
            "fn f() -> bool:\n",
            "    requires Ticket { id: 1 }.id == 1\n",
            "    return true\n",
            "\n",
            "fn main():\n",
            "    print(1)\n",
        )),
        "predicate-resource-literal",
        &["E2013"],
    );
    // Selected through an omitted field default in an invariant
    // (E2020, at the default's literal).
    assert_source_codes(
        &ticket_source(concat!(
            "struct S:\n",
            "    x: int = Ticket { id: 3 }.id\n",
            "    invariant S { }.x == 3\n",
            "\n",
            "fn main():\n",
            "    print(1)\n",
        )),
        "invariant-resource-default",
        &["E2020"],
    );
    // Whole-resource `old(...)` capture stays E2019.
    assert_source_codes(
        &ticket_source(concat!(
            "fn f(t: Ticket) -> bool:\n",
            "    ensures old(t) == result\n",
            "    return t.id == 1\n",
            "\n",
            "fn main():\n",
            "    print(1)\n",
        )),
        "old-whole-resource",
        &["E2019"],
    );
    // A borrowing transfer attempt keeps the existing escape code.
    assert_source_codes(
        &ticket_source(concat!(
            "fn leak(t: Ticket) -> Ticket:\n",
            "    return t\n",
            "\n",
            "fn main():\n",
            "    print(1)\n",
        )),
        "borrowed-return-escape",
        &["E2001"],
    );
}

#[test]
fn ignored_result_inside_the_hook_is_e2025() {
    assert_source_codes(
        concat!(
            "resource Ticket:\n",
            "    id: int\n",
            "\n",
            "    fn close(mut self):\n",
            "        fail()\n",
            "\n",
            "fn fail() -> Result[int, string]:\n",
            "    return Result.Ok(1)\n",
            "\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        "hook-ignored-result",
        &["E2025"],
    );
}

/// Asserts the single diagnostic is `E2026` (not internal, no
/// artifact) and its primary span slices exactly `expected_slice` of
/// the source, optionally immediately following `expected_prefix`.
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
fn e2026_messages_name_the_resource_not_internal_ids() {
    // Field, enum-payload, and forward-reference storage diagnostics
    // are emitted before checked struct metadata exists; the message
    // must still name the resource, never an internal `struct#sym#N`.
    let cases: [(&str, String); 6] = [
        (
            "msg-field-forward",
            concat!(
                "struct Holder:\n",
                "    ticket: Ticket\n",
                "\n",
                "resource Ticket:\n",
                "    id: int\n",
                "\n",
                "    fn close(mut self):\n",
                "        print(self.id)\n",
                "\n",
                "fn main():\n",
                "    print(1)\n",
            )
            .to_owned(),
        ),
        (
            "msg-enum-payload",
            format!("{TICKET_DECL}enum Wrapper:\n    Wrap(Ticket)\n\nfn main():\n    print(1)\n"),
        ),
        (
            "msg-option-field",
            concat!(
                "struct Holder:\n",
                "    maybe: Option[Ticket]\n",
                "\n",
                "resource Ticket:\n",
                "    id: int\n",
                "\n",
                "    fn close(mut self):\n",
                "        print(self.id)\n",
                "\n",
                "fn main():\n",
                "    print(1)\n",
            )
            .to_owned(),
        ),
        (
            "msg-result-ok",
            format!(
                "{TICKET_DECL}fn f(r: Result[Ticket, int]):\n    print(1)\n\nfn main():\n    print(1)\n"
            ),
        ),
        (
            "msg-result-err",
            format!(
                "{TICKET_DECL}fn f(r: Result[int, Ticket]):\n    print(1)\n\nfn main():\n    print(1)\n"
            ),
        ),
        (
            "msg-array-param",
            format!(
                "{TICKET_DECL}fn f(xs: [Ticket; 2]):\n    print(1)\n\nfn main():\n    print(1)\n"
            ),
        ),
    ];
    for (label, source) in &cases {
        let rendered = messages_for(source, label);
        assert!(
            rendered.contains("resource `Ticket`"),
            "{label}: message must name the resource: {rendered}"
        );
        assert!(
            !rendered.contains("struct#sym"),
            "{label}: message must not leak internal ids: {rendered}"
        );
        assert_source_codes(source, label, &["E2026"]);
    }
}

#[test]
fn e2026_spans_point_at_the_offending_site() {
    // Missing hook: the resource type name.
    assert_source_e2026_span(
        "resource Ticket:\n    id: int\n\nfn main():\n    print(1)\n",
        "span-missing-hook",
        "Ticket",
        "resource ",
    );
    // Invalid hook: the hook method name.
    assert_source_e2026_span(
        concat!(
            "resource Ticket:\n",
            "    id: int\n",
            "\n",
            "    pub fn close(mut self):\n",
            "        print(self.id)\n",
            "\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        "span-bad-hook",
        "close",
        "pub fn ",
    );
    // (The former resource-invariant E2026 span case moved with the
    // P3.17 semantics: invariant trap spans are pinned in
    // `resource_contracts.rs`.)
    // Explicit hook call: the whole call expression.
    assert_source_e2026_span(
        &ticket_source(concat!(
            "fn main():\n",
            "    var t = Ticket { id: 1 }\n",
            "    t.close()\n",
        )),
        "span-hook-call",
        "t.close()",
        "\n    ",
    );
    // Builtin clone call: the whole call expression.
    assert_source_e2026_span(
        &ticket_source(concat!(
            "fn main():\n",
            "    let t = Ticket { id: 1 }\n",
            "    let copy = clone(t)\n",
            "    print(copy.id)\n",
        )),
        "span-clone-call",
        "clone(t)",
        "let copy = ",
    );
    // Nested storage: the offending type occurrence.
    assert_source_e2026_span(
        concat!(
            "struct Holder:\n",
            "    ticket: Ticket\n",
            "\n",
            "resource Ticket:\n",
            "    id: int\n",
            "\n",
            "    fn close(mut self):\n",
            "        print(self.id)\n",
            "\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        "span-nested-field",
        "Ticket",
        "ticket: ",
    );
    assert_source_e2026_span(
        &format!("{TICKET_DECL}enum Wrapper:\n    Wrap(Ticket)\n\nfn main():\n    print(1)\n"),
        "span-nested-payload",
        "Ticket",
        "Wrap(",
    );
    assert_source_e2026_span(
        &format!("{TICKET_DECL}fn f(xs: [Ticket; 2]):\n    print(1)\n\nfn main():\n    print(1)\n"),
        "span-nested-array",
        "Ticket",
        "[",
    );
    // Uninitialized binding: the type annotation.
    assert_source_e2026_span(
        &ticket_source(concat!(
            "fn main():\n",
            "    var t: Ticket\n",
            "    print(1)\n",
        )),
        "span-uninitialized",
        "Ticket",
        "var t: ",
    );
    // Mutable whole-owner replacement: the target binding.
    assert_source_e2026_span(
        &ticket_source(concat!(
            "fn replace(mut t: Ticket):\n",
            "    t = Ticket { id: 2 }\n",
            "\n",
            "fn main():\n",
            "    print(1)\n",
        )),
        "span-mut-target",
        "t",
        "\n    ",
    );
}

#[test]
fn resource_literal_predicate_message_names_cleanup_effect() {
    // A resource literal in a predicate is impure because cleanup
    // would run its hook — the message must say so, not blame a call.
    let rendered = messages_for(
        &ticket_source(concat!(
            "fn f() -> bool:\n",
            "    requires Ticket { id: 1 }.id == 1\n",
            "    return true\n",
            "\n",
            "fn main():\n",
            "    print(1)\n",
        )),
        "predicate-resource-message",
    );
    assert!(rendered.contains("error[E2013]"), "{rendered}");
    assert!(
        rendered.contains("destruction hook") && rendered.contains("cleanup"),
        "{rendered}"
    );
    assert!(!rendered.contains("calls are not allowed"), "{rendered}");

    // Ordinary ineligible calls keep the existing generic purity
    // wording (plus the checked-helper exception). `g` is made
    // ineligible with an extra statement: a lone `return true` would
    // now be an eligible checked predicate helper (P3.19).
    let rendered = messages_for(
        concat!(
            "fn g() -> bool:\n",
            "    print(9)\n",
            "    return true\n",
            "\n",
            "fn f() -> bool:\n",
            "    requires g()\n",
            "    return true\n",
            "\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        "predicate-call-message",
    );
    assert!(rendered.contains("error[E2013]"), "{rendered}");
    assert!(rendered.contains("calls are not allowed"), "{rendered}");
    assert!(
        rendered.contains("only checked predicate helpers"),
        "{rendered}"
    );
}

#[test]
fn e2026_renders_in_human_and_json() {
    let rendered = messages_for(
        &ticket_source(concat!(
            "fn main():\n",
            "    var t: Ticket\n",
            "    print(1)\n",
        )),
        "e2026-render",
    );
    assert!(rendered.contains("error[E2026]"), "{rendered}");
    assert!(rendered.contains("\"code\":\"E2026\""), "{rendered}");
    assert!(rendered.contains("Ticket"), "{rendered}");
}
