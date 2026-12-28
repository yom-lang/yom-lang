//! P3.16 driver tests: resource lifecycle fixtures (ADR-024 section A).
//!
//! This file is the coverage index for the reusable mock-ticket
//! corpus. Every assertion compares the complete stdout string (or
//! the complete diagnostic-code list) on both backends, so a
//! duplicate, missing or reordered close fails the test — including
//! multiplicity: the same id printed twice (a callee-body read and a
//! drop, or two iterations of a loop) must appear exactly twice.
//! No compiler semantics are changed here; a mismatch is a compiler
//! defect to escalate, not a trace to accommodate.
//!
//! New fixtures in `fixtures/phase-3/resource-lifecycle/`:
//! `replace.yom` (`replace_fixture_exact_lines`) and `partial.yom`
//! (`partial_fixture_exact_lines` plus its success control).
//!
//! Cross-referenced canonical cases, re-run here through their
//! canonical paths instead of copied programs:
//!
//! * P3.13 cleanup edges (`cleanup_edges.rs`):
//!   `nested_fixture_continue_and_break_release_only_their_scopes`
//!   (`cleanup-edges/nested.yom`), the
//!   `transfer_fixture_returned_owner_outlives_the_scoped_close`
//!   family (`cleanup-edges/transfer.yom`), and
//!   `early_fixture_initializer_failure_releases_live_owners_only`
//!   (`cleanup-edges/early.yom`).
//! * P3.11 resources (`resources.rs`):
//!   `zero_field_resource_constructs_and_drops` (`resources/zero.yom`),
//!   `recursive_close_constructs_an_independent_owner` (inline
//!   program, re-run below), and
//!   `invalid_fixtures_have_stable_codes_and_no_artifact`
//!   (`resources/invalid_move.yom`, `E2001`).
//!
//! Cross-referenced instead of duplicated, following the P3.15
//! precedent: the P3.14 abort traces in `resource_abort.rs`
//! (`body_abort_skips_the_live_owner_close`,
//! `hook_abort_is_not_retried_and_skips_outer_owner_and_caller`,
//! `bounds_abort_reports_category_and_source_without_closing_ticket`)
//! alone pin trap kind, span and fatal line for
//! `resource-abort/{body,hook,bounds}.yom`. The P3.16 validation
//! command runs this suite together with `cleanup_edges`,
//! `resource_abort` and `destructor_validation`, so the indexed
//! homes are always exercised alongside this index. Hook-shape
//! validity itself is P3.15's `destructor_validation.rs`;
//! scoped-transfer semantics are P3.12's `scoped_resources.rs`.

use std::fs;
use std::path::{Path, PathBuf};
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

fn phase3_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("fixtures")
        .join("phase-3")
}

fn fixture_path(group: &str, fixture: &str) -> PathBuf {
    phase3_dir().join(group).join(fixture)
}

/// The canonical fixture files indexed by this corpus. The abort
/// fixtures are listed (and existence-checked) here even though
/// their traces are pinned by `resource_abort.rs`, so renaming or
/// deleting an indexed fixture breaks this suite instead of
/// silently shrinking the corpus.
const COVERAGE_FIXTURES: &[(&str, &str)] = &[
    ("resource-lifecycle", "replace.yom"),
    ("resource-lifecycle", "partial.yom"),
    ("cleanup-edges", "nested.yom"),
    ("cleanup-edges", "transfer.yom"),
    ("cleanup-edges", "early.yom"),
    ("resource-abort", "body.yom"),
    ("resource-abort", "hook.yom"),
    ("resource-abort", "bounds.yom"),
    ("resources", "zero.yom"),
    ("resources", "invalid_move.yom"),
];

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
            "yom-lifecycle-{label}-{}-{counter}",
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
    let id = sources.add_file("resource_lifecycle.yom", source);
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

fn assert_fixture_stdout(group: &str, fixture: &str, expected: &str) {
    let source = fs::read_to_string(fixture_path(group, fixture)).expect("fixture readable");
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

fn assert_path_codes(path: &Path, label: &str, expected: &[&str]) {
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

#[test]
fn replace_fixture_exact_lines() {
    // The factory prints 7 while evaluating the assignment's
    // right-hand side; only then does the overwritten owner 1
    // close (ADR-021: RHS first, then the old value). The
    // replacement (2) is transferred by name into the scoped
    // owner, and at suite fallthrough the suite local 3 closes
    // before the scoped owner 2.
    assert_fixture_stdout("resource-lifecycle", "replace.yom", "7\n1\n3\n2\n");
}

#[test]
fn partial_fixture_exact_lines() {
    // The completed temporary 2 is held as the first (read)
    // argument when the second argument's `?` propagates `Err`
    // before the call: the held temporary drops on the `Err`
    // edge (one `2`, no callee-body read), then the outer owner
    // 1, then the caller prints 9 for the matched `Err`.
    assert_fixture_stdout("resource-lifecycle", "partial.yom", "2\n1\n9\n");
}

#[test]
fn partial_success_control_runs_the_callee_then_drops_temporary_and_outer() {
    // Success control for `partial.yom`: the same program with
    // the second argument succeeding. The callee body reads the
    // held temporary (`2`), the temporary then drops at the end
    // of the call statement (`2` again — multiplicity matters),
    // the outer owner drops on the return path (`1`), and the
    // caller prints the returned sum (`2 + 3`).
    let source = fs::read_to_string(fixture_path("resource-lifecycle", "partial.yom"))
        .expect("fixture readable");
    let controlled = source.replace("return Result.Err(\"no second\")", "return Result.Ok(3)");
    assert_ne!(
        controlled, source,
        "partial.yom: control changes the second argument"
    );
    assert_stdout("partial-success-control", &controlled, "2\n2\n1\n5\n");
}

#[test]
fn cleanup_edge_fixtures_keep_their_exact_traces() {
    // P3.13 canonical fixtures, re-asserted here so this index
    // pins the traces it references. `nested.yom` prints the
    // loop-local id in both iterations; `early.yom` repeats the
    // `2, 1` close pair before its success segment — exact
    // complete-output comparison catches any duplicate, missing
    // or reordered close.
    assert_fixture_stdout("cleanup-edges", "nested.yom", "4\n2\n4\n3\n9\n1\n");
    assert_fixture_stdout("cleanup-edges", "transfer.yom", "6\n9\n5\n");
    assert_fixture_stdout("cleanup-edges", "early.yom", "2\n1\n9\n3\n2\n1\n3\n");
}

#[test]
fn zero_field_fixture_from_p311_corpus() {
    // Canonical home: `resources.rs`
    // `zero_field_resource_constructs_and_drops`. A zero-field
    // owner is complete at allocation and still closes exactly
    // once, after the body's own print.
    assert_fixture_stdout("resources", "zero.yom", "made\nclosed\n");
}

#[test]
fn recursive_close_inline_program_from_p311_corpus() {
    // Canonical home: `resources.rs`
    // `recursive_close_constructs_an_independent_owner`. The
    // hook prints its own id (2), constructs an independent
    // owner whose normal drop prints 1, and nothing closes twice.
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
fn invalid_move_fixture_from_p311_corpus_is_e2001() {
    // Canonical home: `resources.rs`
    // `invalid_fixtures_have_stable_codes_and_no_artifact`.
    // Reading a ticket after it moved (`let last = first`) is
    // the stable `E2001` use-after-move, with no artifact.
    assert_path_codes(
        &fixture_path("resources", "invalid_move.yom"),
        "invalid-move",
        &["E2001"],
    );
}

#[test]
fn coverage_index_names_existing_canonical_fixtures() {
    for &(group, fixture) in COVERAGE_FIXTURES {
        let path = fixture_path(group, fixture);
        assert!(
            path.is_file(),
            "coverage index entry missing: {}",
            path.display()
        );
    }
}
