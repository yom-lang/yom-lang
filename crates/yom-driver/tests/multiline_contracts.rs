//! P3.31 driver tests (ADR-025): multiline contract clauses run
//! identically in the interpreter and natively, clause failures keep
//! the keyword-line span, traps on a continuation line keep the
//! subexpression span, and missing/misindented operands fail with
//! stable diagnostics and no artifact.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use yom_diagnostics::{render_human, render_json};
use yom_driver::{build_file, check_file};
use yom_hir::lower_module as lower_hir;
use yom_lexer::lex;
use yom_mir::{
    ExecutionOutcome, ExecutionResult, Interpreter, TrapKind, VerifiedMir, lower_module,
    verify_module,
};
use yom_parser::parse;
use yom_resolve::resolve_module;
use yom_source::{SourceFile, SourceMap};
use yom_types::check_module;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("fixtures")
        .join("phase-3")
        .join("multiline-contracts")
}

fn fixture_source(name: &str) -> String {
    fs::read_to_string(fixtures_dir().join(name)).expect("fixture readable")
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
            "yom-multiline-{label}-{}-{counter}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("temp dir creates");
        Self { path }
    }

    fn join(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }

    fn write(&self, name: &str, source: &str) -> PathBuf {
        let path = self.join(name);
        fs::write(&path, source).expect("source writes");
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn verified_module(source: &str) -> (SourceMap, VerifiedMir) {
    let mut sources = SourceMap::new();
    let id = sources.add_file("multiline.yom", source);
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
    let verified = verify_module(&mir).expect("MIR verifies");
    (sources, verified)
}

fn span_line_column(sources: &SourceMap, span: yom_source::SourceSpan) -> (usize, usize) {
    let file: &SourceFile = sources.file(span.file()).expect("span file exists");
    let position = file.line_column(span.start());
    (position.line, position.column)
}

fn interpret(source: &str) -> (ExecutionResult, (usize, usize)) {
    let (sources, verified) = verified_module(source);
    let result = Interpreter::new().run_main(&verified);
    let line_column = match &result.outcome {
        ExecutionOutcome::Trapped {
            span: Some(span), ..
        } => span_line_column(&sources, *span),
        _ => (0, 0),
    };
    (result, line_column)
}

/// Runs the interpreter and returns its trap kind, span and stdout.
fn trapped(source: &str) -> (TrapKind, yom_source::SourceSpan, String) {
    let (_sources, verified) = verified_module(source);
    let result = Interpreter::new().run_main(&verified);
    match result.outcome {
        ExecutionOutcome::Trapped {
            kind,
            span: Some(span),
        } => (kind, span, result.stdout),
        other => panic!("expected an interpreter trap, got {other:?}"),
    }
}

fn build_and_run(source: &str, label: &str) -> (Output, TempDir) {
    let temp = TempDir::new(label);
    let source_path = temp.write("program.yom", source);
    let executable = temp.join(&executable_name("program"));
    let outcome = build_file(&source_path, &executable);
    assert!(
        !outcome.has_errors(),
        "{label}: build failed: {:?}",
        outcome.diagnostics
    );
    let output = Command::new(&executable)
        .output()
        .expect("native executable runs");
    (output, temp)
}

fn first_line(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .lines()
        .next()
        .unwrap_or("")
        .to_owned()
}

fn assert_output(source: &str, label: &str, expected: &str) {
    let (native, _temp) = build_and_run(source, label);
    assert!(native.status.success(), "{label}: {native:?}");
    assert_eq!(
        String::from_utf8_lossy(&native.stdout),
        expected,
        "{label}: native"
    );
    assert!(native.stderr.is_empty(), "{label}: native stderr");

    let (interpreted, _) = interpret(source);
    assert!(
        matches!(interpreted.outcome, ExecutionOutcome::Exited { code: 0 }),
        "{label}: interpreter outcome {:?}",
        interpreted.outcome
    );
    assert_eq!(interpreted.stdout, expected, "{label}: interpreter");
}

/// Asserts a contract-clause failure identically on both backends at
/// the clause keyword's span (the first physical line of a split
/// clause).
fn assert_clause_failure(
    source: &str,
    label: &str,
    expected_stdout: &str,
    category: &str,
    expected_kind: TrapKind,
    expected_function: &str,
    (expected_line, expected_column): (usize, usize),
) {
    let (native, _temp) = build_and_run(source, label);
    assert!(!native.status.success(), "{label}: native should abort");
    assert_eq!(
        String::from_utf8_lossy(&native.stdout),
        expected_stdout,
        "{label}: native stdout"
    );
    assert_eq!(
        first_line(&native.stderr),
        format!(
            "fatal error: {category} failed in function `{expected_function}` \
             at line {expected_line}, column {expected_column}"
        ),
        "{label}: native fatal line"
    );

    let (interpreted, (line, column)) = interpret(source);
    assert_eq!(
        interpreted.stdout, expected_stdout,
        "{label}: interpreter stdout"
    );
    match interpreted.outcome {
        ExecutionOutcome::Trapped { kind, span } => {
            assert_eq!(kind, expected_kind, "{label}: interpreter trap kind");
            assert_eq!(
                (line, column),
                (expected_line, expected_column),
                "{label}: interpreter span"
            );
            assert!(span.is_some(), "{label}: interpreter trap span");
        }
        other => panic!("{label}: expected interpreter trap, got {other:?}"),
    }
}

fn keyword_line(source: &str, keyword: &str) -> usize {
    let at = source
        .find(keyword)
        .unwrap_or_else(|| panic!("source has a `{keyword}` clause"));
    source[..at].matches('\n').count() + 1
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

#[test]
fn transfer_one_line_split_and_grouped_agree_on_both_backends() {
    for name in [
        "transfer_one_line.yom",
        "transfer_split.yom",
        "transfer_grouped.yom",
    ] {
        assert_output(&fixture_source(name), name, "Ok\n70\n50\n");
    }

    // The split clause also runs on the Err exit, where the unchanged
    // balances still satisfy conservation.
    let split = fixture_source("transfer_split.yom");
    let rejected = split.replace("receiver, 30", "receiver, 101");
    assert_output(&rejected, "split-err", "InsufficientFunds\n100\n20\n");

    // CRLF line endings split and run exactly like LF.
    let crlf = split.replace('\n', "\r\n");
    assert_output(&crlf, "split-crlf", "Ok\n70\n50\n");
}

#[test]
fn split_clause_failures_anchor_at_the_keyword_line() {
    // Removing the credit breaks conservation on the Ok return.
    let split = fixture_source("transfer_split.yom");
    let broken = split.replace("    receiver.balance += amount\n", "");
    assert_ne!(broken, split);
    assert_clause_failure(
        &broken,
        "split-postcondition",
        "",
        "postcondition",
        TrapKind::PostconditionFailed,
        "transfer",
        (keyword_line(&broken, "ensures"), 5),
    );

    // A split `requires` that fails reports its keyword line too.
    let requires = fixture_source("requires_split.yom");
    assert_output(&requires, "requires-split-ok", "42\n");
    let rejected = requires.replace("adjusted(40, 2)", "adjusted(101, 2)");
    assert_clause_failure(
        &rejected,
        "split-precondition",
        "",
        "precondition",
        TrapKind::PreconditionFailed,
        "adjusted",
        (keyword_line(&rejected, "requires"), 5),
    );
}

#[test]
fn trap_on_the_continuation_line_keeps_the_subexpression_span() {
    let source = fixture_source("requires_trap.yom");
    let (native, _temp) = build_and_run(&source, "trap-line");
    assert!(!native.status.success(), "native should abort: {native:?}");
    assert_eq!(String::from_utf8_lossy(&native.stdout), "");
    let stderr = first_line(&native.stderr);
    assert_eq!(
        stderr, "fatal error: division by zero at line 3, column 13",
        "native trap line"
    );
    assert!(!stderr.contains("precondition failed"), "{stderr}");

    let (interpreted, (line, column)) = interpret(&source);
    assert_eq!((line, column), (3, 13), "interpreter trap span");
    assert_eq!(interpreted.stdout, "");
    assert!(matches!(
        interpreted.outcome,
        ExecutionOutcome::Trapped {
            kind: TrapKind::DivideByZero,
            ..
        }
    ));
}

#[test]
fn split_invariants_run_and_keep_their_clause_spans() {
    assert_output(
        &fixture_source("invariant_split.yom"),
        "invariants-ok",
        "41\n3\n",
    );

    // A failing split loop invariant traps with the whole multiline
    // clause as its span on both backends.
    let loop_fail = concat!(
        "fn main():\n",
        "    print(\"start\")\n",
        "    var i = 0\n",
        "    while i < 3:\n",
        "        invariant i >= 0 and\n",
        "            i < 2\n",
        "        i += 1\n",
        "    print(\"end\")\n",
    );
    let (kind, span, stdout) = trapped(loop_fail);
    assert_eq!(kind, TrapKind::InvariantFailed);
    assert_eq!(stdout, "start\n");
    assert_eq!(
        &loop_fail[span.start()..span.end()],
        "invariant i >= 0 and\n            i < 2"
    );
    assert_clause_failure(
        loop_fail,
        "loop-invariant-fail",
        "start\n",
        "invariant",
        TrapKind::InvariantFailed,
        "main",
        (keyword_line(loop_fail, "invariant"), 9),
    );

    // A failing split structure invariant keeps the whole clause span
    // in the interpreter; natively it is the same category at the same
    // line and column (the enclosing synthetic shape is not asserted).
    let struct_fail = concat!(
        "struct Counter:\n",
        "    value: int\n",
        "    invariant self.value >= 0 and\n",
        "            self.value < 1000\n",
        "\n",
        "fn main():\n",
        "    let counter = Counter { value: 1000 }\n",
        "    print(counter.value)\n",
    );
    let (kind, span, stdout) = trapped(struct_fail);
    assert_eq!(kind, TrapKind::InvariantFailed);
    assert_eq!(stdout, "");
    assert_eq!(
        &struct_fail[span.start()..span.end()],
        "invariant self.value >= 0 and\n            self.value < 1000"
    );
    let (native, _temp) = build_and_run(struct_fail, "struct-invariant-fail");
    assert!(!native.status.success(), "native should abort: {native:?}");
    let stderr = first_line(&native.stderr);
    assert!(stderr.contains("invariant failed"), "{stderr}");
    assert!(stderr.contains("line 3, column 5"), "{stderr}");
}

#[test]
fn comments_blank_lines_and_crlf_run_identically() {
    let source = concat!(
        "fn f(x: int) -> int:\n",
        "    requires x > 0 and # trailing comment\n",
        "\n",
        "    # intervening comment line\n",
        "        x < 10\n",
        "    ensures result ==\n",
        "        old(x) + 1\n",
        "    return x + 1\n",
        "\n",
        "fn main():\n",
        "    print(f(2))\n",
    );
    assert_output(source, "comments-lf", "3\n");
    let crlf = source.replace('\n', "\r\n");
    assert_output(&crlf, "comments-crlf", "3\n");
}

#[test]
fn missing_operand_fixtures_are_single_e1104_without_an_artifact() {
    for name in [
        "missing_operand_next_clause.yom",
        "missing_operand_dedent.yom",
        "missing_operand_eof.yom",
    ] {
        assert_source_codes(&fixture_source(name), name, &["E1104"]);
    }

    // The diagnostic renders identically in human and JSON form.
    let source = fixture_source("missing_operand_next_clause.yom");
    let temp = TempDir::new("missing-render");
    let path = temp.write("program.yom", &source);
    let outcome = check_file(&path);
    let human = render_human(&outcome.diagnostics, &outcome.sources);
    let json = render_json(&outcome.diagnostics, &outcome.sources);
    assert!(human.contains("error[E1104]"), "{human}");
    assert!(json.contains("\"code\":\"E1104\""), "{json}");
}

#[test]
fn misindented_continuations_keep_e1003_and_e1002() {
    for (name, code) in [
        ("misindent_shallow.yom", "E1003"),
        ("misindent_tab.yom", "E1002"),
    ] {
        assert_source_codes(&fixture_source(name), name, &[code]);
    }

    let temp = TempDir::new("misindent-message");
    let path = temp.write("program.yom", &fixture_source("misindent_shallow.yom"));
    let (codes, messages, internal) = check_path(&path);
    assert_eq!(codes, vec!["E1003".to_owned()], "{messages:?}");
    assert!(!internal);
    assert!(messages[0].contains("four spaces"), "{messages:?}");
}
