//! Contract runtime/diagnostic tests (P1.28-P1.30): interpreter/native
//! equivalence for preconditions/postconditions, failure category, function
//! name and span, evaluation order, return-value-once semantics and CLI-facing
//! behavior.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use yom_driver::{build_file, check_file, test_file};
use yom_hir::lower_module as lower_hir;
use yom_lexer::lex;
use yom_mir::{
    ExecutionOutcome, ExecutionResult, Interpreter, TrapKind, VerifiedMir, lower_module,
    verify_module,
};
use yom_parser::parse;
use yom_resolve::resolve_module;
use yom_source::{SourceFile, SourceId, SourceMap};
use yom_types::check_module;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("fixtures")
        .join("phase-1")
}

fn fixture(relative: &str) -> PathBuf {
    fixtures_dir().join(relative)
}

fn fixture_source(relative: &str) -> String {
    fs::read_to_string(fixture(relative)).expect("fixture readable")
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
            "yom-contract-{label}-{}-{counter}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("temp dir creates");
        Self { path }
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
    let id = sources.add_file("contract.yom", source);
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
    let mut hir =
        lower_hir(&parsed.module, &resolved.resolution, &checked.info).expect("HIR lowers");
    yom_hir::monomorphize(&mut hir).expect("specializations lower");
    let mir = lower_module(&hir).expect("MIR lowers");
    assert!(yom_ownership::validate_module(&mir).is_empty());
    let verified = verify_module(&mir).expect("MIR verifies");
    (sources, verified)
}

fn span_line_column(sources: &SourceMap, span: yom_source::SourceSpan) -> (usize, usize) {
    let file: &SourceFile = sources.file(span.file()).expect("span file exists");
    let position = file.line_column(span.start());
    (position.line, position.column)
}

fn source_line_column(source: &str, byte_offset: usize) -> (usize, usize) {
    let file = SourceFile::new(SourceId::from_index(0), "contract.yom", source);
    let position = file.line_column(byte_offset);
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

fn build_and_run(source: &str, label: &str) -> (Output, TempDir) {
    let temp = TempDir::new(label);
    let source_path = temp.join("program.yom");
    fs::write(&source_path, source).expect("source writes");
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

fn assert_native_contract_failure(
    source: &str,
    label: &str,
    expected_stdout: &str,
    expected_category: &str,
    expected_function: &str,
    expected_line: usize,
    expected_column: usize,
) {
    let (native, _temp) = build_and_run(source, label);
    assert!(!native.status.success(), "{label}: native should abort");
    assert_eq!(
        String::from_utf8_lossy(&native.stdout),
        expected_stdout,
        "{label}: stdout"
    );
    let stderr_line = first_line(&native.stderr);
    let expected = format!(
        "fatal error: {expected_category} failed in function `{expected_function}` at line {expected_line}, column {expected_column}"
    );
    assert_eq!(stderr_line, expected, "{label}: fatal line");

    let (interpreted, (line, column)) = interpret(source);
    assert_eq!(
        interpreted.stdout, expected_stdout,
        "{label}: interpreter stdout"
    );
    let expected_kind = match expected_category {
        "precondition" => TrapKind::PreconditionFailed,
        "postcondition" => TrapKind::PostconditionFailed,
        "invariant" => TrapKind::InvariantFailed,
        other => panic!("unexpected category {other}"),
    };
    match interpreted.outcome {
        ExecutionOutcome::Trapped { kind, span } => {
            assert_eq!(kind, expected_kind, "{label}: interpreter trap kind");
            assert!(span.is_some(), "{label}: interpreter trap span");
            assert_eq!(
                (line, column),
                (expected_line, expected_column),
                "{label}: interpreter span line/column"
            );
        }
        other => panic!("{label}: expected interpreter trap, got {other:?}"),
    }
}

const TRANSFER: &str = include_str!("../../../fixtures/phase-3/transfer/transfer.yom");

fn assert_transfer_output(source: &str, expected: &str) {
    let (native, _temp) = build_and_run(source, "transfer");
    assert!(native.status.success(), "{native:?}");
    assert_eq!(native.stdout, expected.as_bytes());
    assert!(native.stderr.is_empty());
    let (result, _) = interpret(source);
    assert!(matches!(
        result.outcome,
        ExecutionOutcome::Exited { code: 0 }
    ));
    assert_eq!(result.stdout, expected);
}

#[test]
fn transfer_success_and_recoverable_errors() {
    assert_transfer_output(TRANSFER, "Ok\n70\n50\n");
    assert_transfer_output(
        &TRANSFER.replace("receiver, 30", "receiver, 101"),
        "InsufficientFunds\n100\n20\n",
    );
    assert_transfer_output(
        &TRANSFER.replace("balance: 20", "balance: 999999971"),
        "Overflow\n100\n999999971\n",
    );
    assert_transfer_output(
        &TRANSFER.replace("balance: 20", "balance: 999999970"),
        "Ok\n70\n1000000000\n",
    );
}

#[test]
fn transfer_invalid_amount_never_enters_body() {
    let marked = TRANSFER.replace("    if sender", "    print(\"entered\")\n    if sender");
    for amount in [0, -1] {
        let source = marked.replace("receiver, 30", &format!("receiver, {amount}"));
        assert_native_contract_failure(&source, "amount", "", "precondition", "transfer", 13, 5);
    }
}

#[test]
fn transfer_conservation_checked_on_ok_and_err() {
    for source in [
        TRANSFER.replace("receiver.balance += amount", "receiver.balance += amount + 1"),
        TRANSFER.replace("receiver.balance += amount", ""),
        TRANSFER.replace("receiver, 30", "receiver, 101").replace(
            "        return Result.Err(TransferError.InsufficientFunds)",
            "        sender.balance -= 1\n        return Result.Err(TransferError.InsufficientFunds)",
        ),
    ] {
        assert_native_contract_failure(&source, "balance", "", "postcondition", "transfer", 14, 5);
    }
}

#[test]
fn transfer_conservation_alone_misses_wrong_amount() {
    let wrong = TRANSFER
        .replace("-= amount", "-= amount + 1")
        .replace("+= amount", "+= amount + 1");
    assert_transfer_output(&wrong, "Ok\n69\n51\n");

    // Given conservation, checking the sender's exact change fixes both balances.
    let strengthen = |source: &str| {
        source.replace(
            "    if sender.balance < amount:",
            concat!(
                "    ensures (old(sender.balance) < amount or ",
                "old(receiver.balance) > 1000000000 - amount or ",
                "sender.balance == old(sender.balance) - amount)\n",
                "    ensures ((old(sender.balance) >= amount and ",
                "old(receiver.balance) <= 1000000000 - amount) or ",
                "sender.balance == old(sender.balance))\n\n",
                "    if sender.balance < amount:",
            ),
        )
    };
    assert_transfer_output(&strengthen(TRANSFER), "Ok\n70\n50\n");
    let rejected = strengthen(TRANSFER).replace("receiver, 30", "receiver, 101");
    assert_transfer_output(&rejected, "InsufficientFunds\n100\n20\n");
    let changed_on_error = rejected.replace(
        "        return Result.Err(TransferError.InsufficientFunds)",
        "        sender.balance -= 1\n        receiver.balance += 1\n        return Result.Err(TransferError.InsufficientFunds)",
    );
    assert_native_contract_failure(
        &changed_on_error,
        "changed-on-error",
        "",
        "postcondition",
        "transfer",
        17,
        5,
    );
    assert_native_contract_failure(
        &strengthen(&wrong),
        "wrong-amount",
        "",
        "postcondition",
        "transfer",
        16,
        5,
    );
}

#[test]
fn contract_runtime_fixtures_check_cleanly_and_build() {
    for relative in [
        "valid/contract_preconditions.yom",
        "valid/contract_postconditions.yom",
        "invalid/contract_precondition_fail.yom",
        "invalid/contract_postcondition_fail.yom",
    ] {
        let outcome = check_file(&fixture(relative));
        assert!(
            !outcome.has_errors(),
            "{relative} should check cleanly: {:?}",
            outcome.diagnostics
        );
    }
}

#[test]
fn valid_contract_fixtures_run_natively_with_expected_output() {
    let temp = TempDir::new("valid-contracts");
    for (relative, expected_stdout) in [
        ("valid/contract_preconditions.yom", "7\n5\n2\n"),
        (
            "valid/contract_postconditions.yom",
            "7\neval\n5\n0\n10\n4\n",
        ),
    ] {
        let executable = temp.join(&executable_name(&relative.replace('/', "-")));
        let outcome = build_file(&fixture(relative), &executable);
        assert!(
            !outcome.has_errors(),
            "{relative}: build failed: {:?}",
            outcome.diagnostics
        );
        let output = Command::new(&executable)
            .output()
            .expect("native executable runs");
        assert!(output.status.success(), "{relative} should succeed");
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            expected_stdout,
            "{relative}"
        );
        assert!(
            output.stderr.is_empty(),
            "{relative}: stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn precondition_failure_matches_interpreter_and_exact_native_line() {
    let source = fixture_source("invalid/contract_precondition_fail.yom");
    assert_native_contract_failure(
        &source,
        "precondition-fail",
        "before\n",
        "precondition",
        "withdraw",
        3,
        5,
    );
}

#[test]
fn postcondition_failure_matches_interpreter_and_exact_native_line() {
    let source = fixture_source("invalid/contract_postcondition_fail.yom");
    assert_native_contract_failure(
        &source,
        "postcondition-fail",
        "start\n",
        "postcondition",
        "broken",
        4,
        5,
    );
}

#[test]
fn private_generic_contracts_relocate_with_their_module() {
    let temp = TempDir::new("generic-relocation");
    fs::create_dir_all(temp.join("lib/src")).unwrap();
    fs::create_dir_all(temp.join("src")).unwrap();
    let manifest = "schema_version = 1\n[package]\nversion = \"0.1.0\"\n";
    fs::write(
        temp.join("lib/yom.toml"),
        format!("{manifest}name = \"counts\"\nentry = \"src/lib.yom\"\n"),
    )
    .unwrap();
    fs::write(
        temp.join("yom.toml"),
        format!(
            "{manifest}name = \"app\"\nentry = \"src/main.yom\"\n[dependencies]\ncounts = {{ path = \"lib\" }}\n"
        ),
    )
    .unwrap();
    fs::write(
        temp.join("lib/src/lib.yom"),
        concat!(
            "fn positive(n: int) -> bool:\n    return n > 0\n",
            "fn checked[T](x: T, n: int) -> int:\n",
            "    requires positive(n)\n    ensures result == old(n)\n",
            "    ensures result < 10\n    var total = n - 1\n    total = total + 1\n    return total\n",
            "fn id[T](x: T) -> T:\n    return x\n",
            "fn replace[T](mut dst: T, take src: T):\n    dst = src\n",
            "fn forward[T](x: T, n: int) -> int:\n    var arg = 0\n    let input = n\n",
            "    replace(mut arg, move input)\n    let local: T = x\n",
            "    let answer = id(checked(Option.Some(local), id(arg)))\n    return answer\n",
            "struct Box[T]:\n    value: T\n    tag: int\n",
            "fn unpack[T](x: Box[T]) -> T:\n    requires x.tag == 7\n    return x.value\n",
            "fn wrap[T](x: T) -> Box[T]:\n    ensures result.tag == 7\n",
            "    return Box { value: x, tag: 7 }\n",
            "enum Item[T]:\n    Value(T) = 7\n",
            "fn event[T](x: T) -> Item[T]:\n    return Item.Value(x)\n",
            "fn unwrap_item[T](take item: Item[T]) -> T:\n",
            "    match item:\n        case Item.Value(v):\n            return v\n",
            "pub fn count(n: int) -> int:\n    let boxed = id(wrap(n))\n",
            "    let item = event(unpack(boxed))\n",
            "    return forward(true, unwrap_item(move item))\n",
        ),
    )
    .unwrap();
    let main = temp.join("src/main.yom");
    fs::write(
        &main,
        concat!(
            "import counts\n",
            "fn checked[T](x: T, n: int) -> int:\n    return n\n",
            "struct Box[T]:\n    flag: bool\n    value: T\n",
            "enum Item[T]:\n    Value(T) = 3\n",
            "fn main():\n    let b = Box { flag: true, value: 12 }\n",
            "    match Item.Value(b.value):\n        case Item.Value(k):\n            print(checked(b, k))\n    print(counts.count(10))\n",
        ),
    )
    .unwrap();
    let exe = temp.join(&executable_name("relocation"));
    let built = build_file(&main, &exe);
    assert!(!built.has_errors(), "{:?}", built.diagnostics);
    let output = Command::new(exe).output().unwrap();
    assert!(!output.status.success());
    assert_eq!(output.stdout, b"12\n");
    assert_eq!(
        first_line(&output.stderr),
        "fatal error: postcondition failed in function `counts.checked` at line 6, column 5"
    );
}

#[test]
fn nominal_forwarding_checks_inner_contract_at_declaration() {
    let source = concat!(
        "struct Box[T]:\n    value: T\n",
        "fn read[T](x: Box[T], n: int) -> T:\n    requires n > 0\n    return x.value\n",
        "fn relay[T](x: Box[T]) -> T:\n    return read(x, 0)\n",
        "fn main():\n    print(relay(Box { value: 9 }))\n",
    );
    assert_native_contract_failure(source, "nominal_call", "", "precondition", "read", 4, 5);
}

#[test]
fn generic_body_checks_concrete_helper_contract() {
    let source = concat!(
        "fn step(n: int) -> int:\n    requires n > 0\n    return n + 1\n",
        "fn run[T](x: T, n: int) -> int:\n    return step(n) + 1\n",
        "fn main():\n    print(run(true, 0))\n",
    );
    assert_native_contract_failure(source, "step", "", "precondition", "step", 2, 5);
}

#[test]
fn generic_forwarding_keeps_callee_contract_span() {
    let source = concat!(
        "fn accept[T](take x: T, n: int):\n    requires n > 0\n    print(n)\n",
        "fn relay[T](take x: T):\n    accept(move x, 0)\n",
        "fn main():\n    let text = \"owned\"\n    relay(move text)\n",
    );
    assert_native_contract_failure(source, "relay", "", "precondition", "accept", 2, 5);
}

#[test]
fn generic_procedure_checks_postconditions_on_both_exits() {
    for (flag, stdout) in [("true", ""), ("false", "1\n")] {
        let source = format!(
            "fn log[T](x: T, early: bool):\n    ensures false\n    if early:\n        return\n    print(1)\nfn main():\n    log(7, {flag})\n"
        );
        assert_native_contract_failure(&source, "procedure", stdout, "postcondition", "log", 2, 5);
    }
}

#[test]
fn generic_loop_condition_rechecks_the_callee_contract() {
    let source = concat!(
        "fn below[T](x: T, i: int) -> bool:\n    requires i < 2\n    return i < 3\n",
        "fn advance[T](x: T) -> T:\n    var i = 0\n    while below(x, i):\n",
        "        i += 1\n    return x\nfn main():\n    print(advance(true))\n",
    );
    assert_native_contract_failure(source, "loop_call", "", "precondition", "below", 2, 5);
}

#[test]
fn generic_loop_checks_invariant_on_continue() {
    let source = concat!(
        "fn advance[T](x: T) -> T:\n    var i = 0\n    while i < 2:\n",
        "        invariant i == 0\n        i += 1\n        continue\n    return x\n",
        "fn main():\n    print(advance(true))\n",
    );
    assert_native_contract_failure(source, "loop_continue", "", "invariant", "advance", 4, 9);
}

#[test]
fn generic_contract_fields_keep_original_clause_spans() {
    let source = concat!(
        "struct Tagged[T]:\n    item: T\n    tag: int\n",
        "fn keep[T](take x: Tagged[T]) -> Tagged[T]:\n",
        "    requires x.tag >= 0\n    ensures result.tag > old(x.tag)\n    return x\n",
        "fn main():\n    let input = Tagged { item: \"owned\", tag: 5 }\n",
        "    let output = keep(move input)\n    print(output.item)\n",
    );
    assert_native_contract_failure(source, "field_post", "", "postcondition", "keep", 6, 5);
    assert_native_contract_failure(
        &source.replace("tag: 5", "tag: -1"),
        "field_pre",
        "",
        "precondition",
        "keep",
        5,
        5,
    );
}

#[test]
fn template_enum_literals_check_payload_contracts_in_order() {
    let source = concat!(
        "enum Event[T]:\n    Pair(T, T)\n",
        "fn log[T](x: T, n: int) -> T:\n    requires n > 0\n    print(n)\n    return x\n",
        "fn pair[T](x: T) -> Event[T]:\n    return Event.Pair(log(x, 1), log(x, 0))\n",
        "fn main():\n    let e = pair(true)\n",
    );
    assert_native_contract_failure(source, "enum_order", "1\n", "precondition", "log", 4, 5);
}

#[test]
fn inherited_trait_contracts_run_once_with_trait_spans_and_impl_name() {
    let source = concat!(
        "trait Scored:\n",
        "    fn score(self, bonus: int) -> int\n",
        "        requires bonus >= 0\n",
        "        ensures result >= bonus\n",
        "        ensures result <= 100\n",
        "struct Exam:\n",
        "    correct: int\n",
        "impl Scored for Exam:\n",
        "    fn score(self, delta: int) -> int:\n",
        "        requires delta >= 0\n",
        "        ensures result >= 10\n",
        "        return self.correct + delta\n",
        "fn main():\n",
        "    let exam = Exam { correct: 7 }\n",
        "    print(exam.score(3))\n",
    );
    assert_native_contract_failure(
        &source.replace("score(3)", "score(-1)"),
        "trait-pre",
        "",
        "precondition",
        "Exam.score",
        3,
        9,
    );
    assert_native_contract_failure(
        &source
            .replace("correct: 7", "correct: -5")
            .replace("score(3)", "score(0)"),
        "trait-ensures",
        "",
        "postcondition",
        "Exam.score",
        4,
        9,
    );
    assert_native_contract_failure(
        &source
            .replace("correct: 7", "correct: 5")
            .replace("score(3)", "score(0)"),
        "additive-ensures",
        "",
        "postcondition",
        "Exam.score",
        11,
        9,
    );
}

#[test]
fn protocol_impl_additive_ensures_runs_for_concrete_and_generic_calls() {
    let concrete = concat!(
        "struct S:\n",
        "    n: int\n",
        "impl Display for S:\n",
        "    fn to_text(self) -> string:\n",
        "        ensures result != \"bad\"\n",
        "        return \"bad\"\n",
        "fn main():\n",
        "    let s = S { n: 1 }\n",
        "    print(s)\n",
    );
    assert_native_contract_failure(
        concrete,
        "protocol-ensures-concrete",
        "",
        "postcondition",
        "S.to_text",
        5,
        9,
    );
    let generic = concat!(
        "struct S:\n",
        "    n: int\n",
        "impl Display for S:\n",
        "    fn to_text(self) -> string:\n",
        "        ensures result != \"bad\"\n",
        "        return \"bad\"\n",
        "fn show[T: Display](x: T) -> string:\n",
        "    return to_string(x)\n",
        "fn main():\n",
        "    let s = S { n: 1 }\n",
        "    print(show(s))\n",
    );
    assert_native_contract_failure(
        generic,
        "protocol-ensures-generic",
        "",
        "postcondition",
        "S.to_text",
        5,
        9,
    );
}

#[test]
fn inherited_trait_contracts_check_fixed_fields_of_generic_structs() {
    let source = concat!(
        "struct Box[T]:\n",
        "    tag: int\n",
        "    value: T\n",
        "trait Tagged:\n",
        "    fn read(self, b: Box[int]) -> int\n",
        "        requires b.tag >= 0\n",
        "        ensures result >= b.tag\n",
        "struct S:\n",
        "    base: int\n",
        "impl Tagged for S:\n",
        "    fn read(self, b: Box[int]) -> int:\n",
        "        return b.tag\n",
        "fn main():\n",
        "    print(S { base: 0 }.read(Box { tag: -1, value: 9 }))\n",
    );
    assert_native_contract_failure(
        source,
        "trait-field-pre",
        "",
        "precondition",
        "S.read",
        6,
        9,
    );
}

#[test]
fn generic_implementation_inherits_trait_contracts() {
    let source = concat!(
        "trait Scored:\n",
        "    fn score(self, bonus: int) -> int\n",
        "        requires bonus >= 0\n",
        "        ensures result >= bonus\n",
        "struct Exam:\n",
        "    correct: int\n",
        "impl Scored for Exam:\n",
        "    fn score(self, bonus: int) -> int:\n",
        "        return self.correct + bonus\n",
        "struct Box[T]:\n",
        "    value: T\n",
        "impl[T: Scored] Scored for Box[T]:\n",
        "    fn score(self, bonus: int) -> int:\n",
        "        return self.value.score(bonus)\n",
        "fn main():\n",
        "    let boxed = Box { value: Exam { correct: 7 } }\n",
        "    print(boxed.score(-1))\n",
    );
    assert_native_contract_failure(
        source,
        "generic-trait-contract",
        "",
        "precondition",
        "Box.score",
        3,
        9,
    );
}

#[test]
fn template_struct_literals_check_invariants_after_ordered_fields() {
    let source = concat!(
        "struct Tagged[T]:\n    item: T\n    tag: int\n    invariant self.tag >= 0\n",
        "fn log[T](x: T, n: int) -> T:\n    print(n)\n    return x\n",
        "fn make[T](x: T) -> Tagged[T]:\n",
        "    return Tagged { tag: log(-1, 1), item: log(x, 2) }\n",
        "fn main():\n    let t = make(true)\n    print(t.tag)\n",
    );
    assert_native_contract_failure(
        source,
        "template_fields",
        "1\n2\n",
        "invariant",
        "make",
        4,
        5,
    );
}

#[test]
fn generic_invariant_uses_each_concrete_receiver_and_original_span() {
    let source = concat!(
        "struct Tagged[T]:\n    item: T\n    tag: int\n    invariant self.tag >= 0\n",
        "struct Row:\n    first: Tagged[bool]\n",
        "fn main():\n    let first = Tagged { item: true, tag: 7 }\n",
        "    print(first.tag)\n",
        "    let second = Tagged { item: [1, 2, 3], tag: -1 }\n",
        "    print(second.tag)\n",
    );
    assert_native_contract_failure(
        source,
        "generic_invariant",
        "7\n",
        "invariant",
        "main",
        4,
        5,
    );
    assert_native_contract_failure(
        &source.replace("tag: 7", "tag: -1"),
        "early_generic_invariant",
        "",
        "invariant",
        "main",
        4,
        5,
    );
}

#[test]
fn generic_variant_arguments_run_in_written_order() {
    let source = concat!(
        "enum Event[T]:\n    Pair(T, T)\n",
        "fn left[T](x: T, n: int) -> T:\n    requires n > 0\n    return x\n",
        "fn right[T](x: T, n: int) -> T:\n    requires n > 0\n    return x\n",
        "fn main():\n    let e = Event.Pair(left(1, 0), right[u8](2, 0))\n",
    );
    assert_native_contract_failure(source, "variant_order", "", "precondition", "left", 4, 5);
}

#[test]
fn generic_fields_run_in_written_order_before_construction() {
    let source = concat!(
        "struct Duo[T]:\n    a: T\n    b: T\n",
        "fn left[T](x: T, n: int) -> T:\n    requires n > 0\n    return x\n",
        "fn right[T](x: T, n: int) -> T:\n    requires n > 0\n    return x\n",
        "fn main():\n    let d = Duo { b: left(1, 0), a: right[u8](2, 0) }\n",
    );
    assert_native_contract_failure(source, "field_order", "", "precondition", "left", 5, 5);
}

#[test]
fn nested_generic_arguments_run_in_source_order_despite_inference_order() {
    let source = concat!(
        "fn left[T](x: T, n: int) -> T:\n    requires n > 0\n    return x\n",
        "fn right[T](x: T, n: int) -> T:\n    requires n > 0\n    return x\n",
        "fn first[T](x: T, y: T) -> T:\n    return x\n",
        "fn wrap[T](x: T) -> T:\n",
        "    let a = first(left(1, 0), right[u8](2, 0))\n    return x\n",
        "fn main():\n    print(wrap(true))\n",
    );
    assert_native_contract_failure(source, "nested_order", "", "precondition", "left", 2, 5);
}

#[test]
fn early_generic_return_checks_postconditions() {
    let source = concat!(
        "fn adjust[T](x: T, n: int) -> int:\n",
        "    ensures result >= 0\n",
        "    if n == 0:\n        return n - 1\n    return n\n",
        "fn main():\n    print(adjust(true, 0))\n",
    );
    assert_native_contract_failure(source, "early", "", "postcondition", "adjust", 2, 5);
}

#[test]
fn generic_contract_failures_keep_declaration_names_and_spans() {
    let header = concat!(
        "fn forward[T](x: T, n: int) -> int:\n    return checked(x, n)\n",
        "fn checked[T](x: T, n: int) -> int:\n",
        "    requires n >= 0\n",
        "    ensures result == old(n)\n",
        "    ensures result < 10\n",
        "    return n\n",
        "fn main():\n    print(checked(true, 2))\n",
    );
    for (call, category, line) in [
        ("checked(7, -1)", "precondition", 4),
        ("forward(7, 10)", "postcondition", 6),
    ] {
        assert_native_contract_failure(
            &format!("{header}    print({call})\n"),
            category,
            "2\n",
            category,
            "checked",
            line,
            5,
        );
    }
}

#[test]
fn native_precondition_order_argument_effects_and_short_circuit() {
    // Argument effects occur before precondition checks; body does not run.
    let argument_effects = concat!(
        "fn side() -> int:\n",
        "    print(\"arg\")\n",
        "    return 0\n",
        "\n",
        "fn f(x: int):\n",
        "    requires x > 0\n",
        "    print(\"body\")\n",
        "\n",
        "fn main():\n",
        "    f(side())\n",
    );
    let (native, _temp) = build_and_run(argument_effects, "arg-effects");
    assert!(!native.status.success());
    assert_eq!(String::from_utf8_lossy(&native.stdout), "arg\n");
    assert_eq!(
        first_line(&native.stderr),
        "fatal error: precondition failed in function `f` at line 6, column 5"
    );

    // First false requires skips later clauses and body; later `1 / 0` is not
    // evaluated and the failure stays a precondition failure.
    let short_circuit = concat!(
        "fn f():\n",
        "    requires false\n",
        "    requires 1 / 0 == 0\n",
        "    print(\"body\")\n",
        "\n",
        "fn main():\n",
        "    f()\n",
    );
    let (native, _temp) = build_and_run(short_circuit, "pre-short-circuit");
    assert!(!native.status.success());
    assert_eq!(String::from_utf8_lossy(&native.stdout), "");
    assert_eq!(
        first_line(&native.stderr),
        "fatal error: precondition failed in function `f` at line 2, column 5"
    );
    assert!(!String::from_utf8_lossy(&native.stderr).contains("division by zero"));

    // Second requires failure reports the second clause span, not the first.
    let second_clause = concat!(
        "fn f(x: int):\n",
        "    requires x > 0\n",
        "    requires x < 5\n",
        "    print(\"body\")\n",
        "\n",
        "fn main():\n",
        "    f(7)\n",
    );
    let (native, _temp) = build_and_run(second_clause, "pre-second-clause");
    assert!(!native.status.success());
    assert_eq!(
        first_line(&native.stderr),
        "fatal error: precondition failed in function `f` at line 3, column 5"
    );
}

#[test]
fn evaluation_trap_inside_contract_keeps_underlying_category_and_span() {
    let precondition = concat!(
        "fn f(x: int):\n",
        "    requires 1 / x > 0\n",
        "    print(\"body\")\n",
        "\n",
        "fn main():\n",
        "    f(0)\n",
    );
    let (native, _temp) = build_and_run(precondition, "pre-eval-trap");
    assert!(!native.status.success());
    assert_eq!(
        first_line(&native.stderr),
        "fatal error: division by zero at line 2, column 14"
    );
    assert!(!String::from_utf8_lossy(&native.stderr).contains("precondition failed"));
    let (interpreted, (line, column)) = interpret(precondition);
    assert_eq!(line, 2);
    assert_eq!(column, 14);
    assert!(matches!(
        interpreted.outcome,
        ExecutionOutcome::Trapped {
            kind: TrapKind::DivideByZero,
            ..
        }
    ));

    // A trap evaluating the return expression skips postconditions.
    let return_trap = concat!(
        "fn f() -> int:\n",
        "    ensures false\n",
        "    return 1 / 0\n",
        "\n",
        "fn main():\n",
        "    print(f())\n",
    );
    let (native, _temp) = build_and_run(return_trap, "return-eval-trap");
    assert!(!native.status.success());
    assert_eq!(
        first_line(&native.stderr),
        "fatal error: division by zero at line 3, column 12"
    );
    assert!(!String::from_utf8_lossy(&native.stderr).contains("postcondition failed"));
}

#[test]
fn native_postconditions_run_on_every_return_and_void_fallthrough() {
    let passing = concat!(
        "fn clamp(value: int, low: int, high: int) -> int:\n",
        "    ensures result >= low\n",
        "    ensures result <= high\n",
        "    if value < low:\n",
        "        return low\n",
        "    if value > high:\n",
        "        return high\n",
        "    return value\n",
        "\n",
        "fn explicit_void(x: int):\n",
        "    ensures x > 0\n",
        "    return\n",
        "\n",
        "fn implicit_void(x: int):\n",
        "    ensures x > 0\n",
        "    let copy = x\n",
        "\n",
        "fn clauses_only(x: int):\n",
        "    ensures x > 0\n",
        "\n",
        "fn main():\n",
        "    print(clamp(-3, 0, 10))\n",
        "    explicit_void(1)\n",
        "    implicit_void(2)\n",
        "    clauses_only(3)\n",
    );
    let (native, _temp) = build_and_run(passing, "post-pass");
    assert!(native.status.success(), "{}", first_line(&native.stderr));
    assert_eq!(String::from_utf8_lossy(&native.stdout), "0\n");

    for (label, source, expected_line) in [
        (
            "implicit",
            concat!(
                "fn implicit_void(x: int):\n",
                "    ensures x > 0\n",
                "    let copy = x\n",
                "\n",
                "fn main():\n",
                "    implicit_void(0)\n",
            ),
            2,
        ),
        (
            "explicit",
            concat!(
                "fn explicit_void(x: int):\n",
                "    ensures x > 0\n",
                "    return\n",
                "\n",
                "fn main():\n",
                "    explicit_void(0)\n",
            ),
            2,
        ),
        (
            "clauses-only",
            concat!(
                "fn clauses_only(x: int):\n",
                "    ensures x > 0\n",
                "\n",
                "fn main():\n",
                "    clauses_only(0)\n",
            ),
            2,
        ),
    ] {
        let (native, _temp) = build_and_run(source, label);
        assert!(!native.status.success(), "{label}");
        let function = if label == "implicit" {
            "implicit_void"
        } else if label == "explicit" {
            "explicit_void"
        } else {
            "clauses_only"
        };
        assert_eq!(
            first_line(&native.stderr),
            format!(
                "fatal error: postcondition failed in function `{function}` at line {expected_line}, column 5"
            ),
            "{label}"
        );
    }
}

#[test]
fn return_value_is_evaluated_once_and_postcondition_runs_after_body_effects() {
    let once = concat!(
        "fn five() -> int:\n",
        "    print(\"eval\")\n",
        "    return 5\n",
        "\n",
        "fn f() -> int:\n",
        "    ensures result == 5\n",
        "    ensures result > 0\n",
        "    return five()\n",
        "\n",
        "fn main():\n",
        "    print(f())\n",
    );
    let (native, _temp) = build_and_run(once, "eval-once");
    assert!(native.status.success());
    assert_eq!(String::from_utf8_lossy(&native.stdout), "eval\n5\n");

    let after_body = concat!(
        "fn f() -> int:\n",
        "    ensures result > 100\n",
        "    print(\"body\")\n",
        "    return 5\n",
        "\n",
        "fn main():\n",
        "    print(\"before\")\n",
        "    print(f())\n",
        "    print(\"after\")\n",
    );
    let (native, _temp) = build_and_run(after_body, "post-after-body");
    assert!(!native.status.success());
    assert_eq!(String::from_utf8_lossy(&native.stdout), "before\nbody\n");
    assert_eq!(
        first_line(&native.stderr),
        "fatal error: postcondition failed in function `f` at line 2, column 5"
    );
}

#[test]
fn ensures_short_circuits_on_first_false_clause_and_span_anchor_is_keyword() {
    let source = concat!(
        "fn f() -> int:\n",
        "    ensures false\n",
        "    ensures 1 / 0 == 0\n",
        "    return 1\n",
        "\n",
        "fn main():\n",
        "    print(\"before\")\n",
        "    print(f())\n",
        "    print(\"after\")\n",
    );
    let (native, _temp) = build_and_run(source, "post-short-circuit");
    assert!(!native.status.success());
    assert_eq!(String::from_utf8_lossy(&native.stdout), "before\n");
    assert_eq!(
        first_line(&native.stderr),
        "fatal error: postcondition failed in function `f` at line 2, column 5"
    );
    assert!(!String::from_utf8_lossy(&native.stderr).contains("division by zero"));
}

#[test]
fn source_line_column_helper_agrees_with_clause_anchor() {
    let source = "fn f(x: int) -> int:\n    ensures result == x\n    return x\n";
    let offset = source.find("ensures").expect("ensures present");
    assert_eq!(source_line_column(source, offset), (2, 5));
}

#[test]
fn test_runner_isolates_contract_failures_between_tests() {
    let temp = TempDir::new("runner-contracts");
    let source_path = temp.join("tests.yom");
    fs::write(
        &source_path,
        concat!(
            "fn positive(x: int) -> int:\n",
            "    requires x > 0\n",
            "    ensures result == x\n",
            "    return x\n",
            "\n",
            "test \"passes\":\n",
            "    assert positive(3) == 3\n",
            "\n",
            "test \"contract fails\":\n",
            "    let value = positive(0)\n",
            "    assert value == 0\n",
            "\n",
            "test \"still runs\":\n",
            "    assert true\n",
        ),
    )
    .expect("test source writes");
    let outcome = test_file(&source_path, None);
    assert!(!outcome.has_errors(), "{:?}", outcome.diagnostics);
    let report = outcome.report.expect("report");
    assert_eq!(report.passed, 2);
    assert_eq!(report.failed, 1);
    assert!(report.tests[0].passed);
    assert!(!report.tests[1].passed);
    let message = report.tests[1].message.as_deref().unwrap_or("");
    assert!(
        message.contains("precondition failed in function `positive` at line 2, column 5"),
        "{message}"
    );
    assert!(report.tests[2].passed);
}
