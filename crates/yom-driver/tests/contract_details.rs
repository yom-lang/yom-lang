//! P3.33 driver tests (ADR-025): opt-in bounded contract detail for
//! failed top-level integer equalities in `requires`/`ensures`.
//!
//! The fatal contract line is preserved byte for byte in every
//! mode. Native detail is selected only by the exact
//! `YOM_CONTRACT_DETAILS=text|json` environment values on the child
//! process (the test process environment is never mutated);
//! interpreter detail is selected explicitly per run through
//! `run_main_with_details`. Both must produce the same structured
//! fields and the same encoded lines, and neither may change the
//! trap kind, span, stdout or abort behavior. Default output leaks
//! no values.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use yom_driver::build_file;
use yom_hir::lower_module as lower_hir;
use yom_lexer::lex;
use yom_mir::{
    ContractDetail, DetailMode, ExecutionOutcome, ExecutionResult, Interpreter, TrapKind,
    VerifiedMir, lower_module, verify_module,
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
        .join("contract-details")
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
            "yom-contract-details-{label}-{}-{counter}",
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
    let id = sources.add_file("contract_details.yom", source);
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
    assert!(ownership.is_empty(), "ownership: {ownership:?}");
    let handling = validate_result_handling(&mir);
    assert!(handling.is_empty(), "result handling: {handling:?}");
    let verified = verify_module(&mir).expect("MIR verifies");
    (sources, verified)
}

fn run_interpreter(
    source: &str,
    mode: DetailMode,
) -> (SourceMap, ExecutionResult, Option<ContractDetail>) {
    let (sources, verified) = verified_module(source);
    let (result, detail) = Interpreter::new().run_main_with_details(&verified, mode);
    (sources, result, detail)
}

fn line_column(sources: &SourceMap, detail: &ContractDetail) -> (usize, usize) {
    let file = sources.file(detail.span.file()).expect("span file exists");
    let position = file.line_column(detail.span.start());
    (position.line, position.column)
}

fn build_source(source: &str, label: &str) -> (TempDir, PathBuf) {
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
    (temp, executable)
}

fn build_fixture(name: &str, label: &str) -> (TempDir, PathBuf) {
    let temp = TempDir::new(label);
    let executable = temp.join(&executable_name("program"));
    let outcome = build_file(&fixtures_dir().join(name), &executable);
    assert!(
        !outcome.has_errors(),
        "{label}: build failed: {:?}",
        outcome.diagnostics
    );
    (temp, executable)
}

fn run_executable(executable: &PathBuf, mode: Option<&str>) -> Output {
    let mut command = Command::new(executable);
    match mode {
        Some(value) => {
            command.env("YOM_CONTRACT_DETAILS", value);
        }
        None => {
            command.env_remove("YOM_CONTRACT_DETAILS");
        }
    }
    command.output().expect("native executable runs")
}

fn stderr_lines(output: &Output) -> Vec<String> {
    String::from_utf8_lossy(&output.stderr)
        .lines()
        .map(str::to_owned)
        .collect()
}

/// Asserts native text/json lines equal the interpreter renderings
/// for one failing source, and that the default native stderr is
/// exactly the fatal line alone.
fn assert_native_matches_interpreter(
    source: &str,
    label: &str,
    expected_text: &str,
) -> ContractDetail {
    let (_sources, result, detail) = run_interpreter(source, DetailMode::Text);
    assert!(
        matches!(
            result.outcome,
            ExecutionOutcome::Trapped {
                kind: TrapKind::PreconditionFailed | TrapKind::PostconditionFailed,
                ..
            }
        ),
        "{label}: expected a contract trap, got {:?}",
        result.outcome
    );
    let detail = detail.unwrap_or_else(|| panic!("{label}: interpreter detail present"));
    assert_eq!(
        detail.render_text_line().as_deref(),
        Some(expected_text),
        "{label}: interpreter text line"
    );
    let (line, column) = line_column(&_sources, &detail);
    let json = detail
        .render_json_line(line, column)
        .unwrap_or_else(|| panic!("{label}: interpreter json line present"));

    let (_temp, executable) = build_source(source, label);
    let plain = run_executable(&executable, None);
    assert!(!plain.status.success(), "{label}: native should abort");
    let plain_lines = stderr_lines(&plain);
    assert_eq!(
        plain_lines.len(),
        1,
        "{label}: default stderr is fatal only"
    );

    let text = run_executable(&executable, Some("text"));
    assert_eq!(
        stderr_lines(&text),
        vec![plain_lines[0].clone(), expected_text.to_owned()],
        "{label}: native text stderr"
    );
    let json_output = run_executable(&executable, Some("json"));
    assert_eq!(
        stderr_lines(&json_output),
        vec![plain_lines[0].clone(), json],
        "{label}: native json stderr"
    );
    detail
}

#[test]
fn multiline_guards_explain_wrong_amount_and_propagated_error() {
    let transfer = fixture_source("../result-contracts/transfer.yom")
        .replace(
            "== old(sender.balance)",
            "==\n            old(sender.balance)",
        )
        .replace("-= amount", "-= amount + 1")
        .replace("+= amount", "+= amount + 1");
    let debit = assert_native_matches_interpreter(
        &transfer,
        "guarded-debit",
        "contract details: left=69 right=70 old(sender.balance)=100 amount=30",
    );
    assert_eq!(
        &transfer[debit.span.start()..debit.span.end()],
        "ensures Result.Ok: sender.balance ==\n            old(sender.balance) - amount"
    );

    let propagated = fixture_source("../result-contracts/propagated.yom").replace(
        "== old(sender.balance)",
        "==\n            old(sender.balance)",
    );
    let error = assert_native_matches_interpreter(
        &propagated,
        "guarded-propagation",
        "contract details: left=99 right=100 old(sender.balance)=100",
    );
    assert_eq!(
        &propagated[error.span.start()..error.span.end()],
        "ensures Result.Err: sender.balance ==\n            old(sender.balance)"
    );
}

#[test]
fn wrong_debit_fixture_exact_detail_in_both_modes() {
    let source = fixture_source("wrong-debit.yom");
    let expected_text = "contract details: left=69 right=70 old(sender.balance)=100 amount=30";

    // Interpreter: default entry point, Off, Text and Json all agree
    // on the execution outcome; only the capture differs.
    let (_sources, plain_result, plain_detail) = run_interpreter(&source, DetailMode::Off);
    assert_eq!(plain_detail, None);
    let (text_sources, text_result, text_detail) = run_interpreter(&source, DetailMode::Text);
    let (_json_sources, json_result, json_detail) = run_interpreter(&source, DetailMode::Json);
    assert_eq!(plain_result, text_result);
    assert_eq!(plain_result, json_result);
    assert_eq!(text_detail, json_detail);
    let detail = text_detail.expect("text detail present");
    assert_eq!(detail.kind.as_str(), "postcondition");
    assert_eq!(detail.function, "transfer");
    assert_eq!(detail.left, "69");
    assert_eq!(detail.right, "70");
    assert_eq!(
        detail.inputs,
        vec![
            yom_mir::ContractDetailInput {
                label: "old(sender.balance)".to_owned(),
                value: "100".to_owned(),
            },
            yom_mir::ContractDetailInput {
                label: "amount".to_owned(),
                value: "30".to_owned(),
            },
        ]
    );
    let span_text = &source[detail.span.start()..detail.span.end()];
    assert_eq!(
        span_text,
        "ensures sender.balance == old(sender.balance) - amount"
    );
    let (line, column) = line_column(&text_sources, &detail);
    assert_eq!(detail.render_text_line().as_deref(), Some(expected_text));
    let expected_json = format!(
        "{{\"v\":1,\"kind\":\"postcondition\",\"function\":\"transfer\",\"line\":{line},\"column\":{column},\"left\":\"69\",\"right\":\"70\",\"inputs\":[{{\"label\":\"old(sender.balance)\",\"value\":\"100\"}},{{\"label\":\"amount\",\"value\":\"30\"}}]}}"
    );
    assert_eq!(
        detail.render_json_line(line, column).as_deref(),
        Some(expected_json.as_str())
    );

    // Native: byte-identical fatal line in every mode, detail only
    // on opt-in.
    let (_temp, executable) = build_fixture("wrong-debit.yom", "wrong-debit");
    let plain = run_executable(&executable, None);
    assert!(!plain.status.success());
    assert!(plain.stdout.is_empty());
    let expected_fatal = format!(
        "fatal error: postcondition failed in function `transfer` at line {line}, column {column}"
    );
    assert_eq!(stderr_lines(&plain), vec![expected_fatal.clone()]);
    assert_eq!(
        String::from_utf8_lossy(&plain.stderr),
        format!("{expected_fatal}\n")
    );

    let text = run_executable(&executable, Some("text"));
    assert_eq!(
        stderr_lines(&text),
        vec![expected_fatal.clone(), expected_text.to_owned()]
    );
    let json = run_executable(&executable, Some("json"));
    assert_eq!(stderr_lines(&json), vec![expected_fatal, expected_json]);
}

#[test]
fn signed_minimum_and_unsigned_maximum_are_lossless() {
    let signed = fixture_source("signed-min.yom");
    let detail = assert_native_matches_interpreter(
        &signed,
        "signed-min",
        "contract details: left=-9223372036854775808 right=0 value=-9223372036854775808",
    );
    assert_eq!(detail.kind.as_str(), "precondition");
    assert_eq!(detail.left, "-9223372036854775808");

    let unsigned = fixture_source("unsigned-max.yom");
    let detail = assert_native_matches_interpreter(
        &unsigned,
        "unsigned-max",
        "contract details: left=18446744073709551615 right=0 value=18446744073709551615",
    );
    assert_eq!(detail.left, "18446744073709551615");
    assert_eq!(detail.inputs[0].value, "18446744073709551615");
}

#[test]
fn small_integer_widths_extend_at_their_signedness() {
    for (label, ty, argument, expected) in [
        (
            "i8-min",
            "i8",
            "-128",
            "contract details: left=-128 right=0 value=-128",
        ),
        (
            "u8-max",
            "u8",
            "255",
            "contract details: left=255 right=0 value=255",
        ),
        (
            "i32-min",
            "i32",
            "-2147483648",
            "contract details: left=-2147483648 right=0 value=-2147483648",
        ),
        (
            "u32-max",
            "u32",
            "4294967295",
            "contract details: left=4294967295 right=0 value=4294967295",
        ),
    ] {
        let source = format!(
            "fn check(value: {ty}):\n    requires value == 0\n    print(\"unreachable\")\n\nfn main():\n    check({argument})\n"
        );
        assert_native_matches_interpreter(&source, label, expected);
    }
}

#[test]
fn duplicate_and_fifth_inputs_follow_predicate_use_order() {
    // Use order is a, b (left side), then e and d (first distinct
    // right-side names); c is the fifth distinct input and the
    // repeated b/a add nothing.
    let source = concat!(
        "fn f(a: int, b: int, c: int, d: int, e: int, g: int) -> int:\n",
        "    ensures a + b == e + d + c + b + a\n",
        "    return a\n",
        "\n",
        "fn main():\n",
        "    print(f(1, 2, 3, 4, 5, 6))\n",
    );
    let detail = assert_native_matches_interpreter(
        source,
        "fifth-input",
        "contract details: left=3 right=15 a=1 b=2 e=5 d=4",
    );
    assert_eq!(detail.left, "3");
    assert_eq!(detail.right, "15");
}

#[test]
fn old_inputs_follow_use_order_not_entry_capture_order() {
    // The first clause captures old(sender.balance) at entry, but
    // the failing clause uses old(receiver.balance) first.
    let source = concat!(
        "struct Account:\n",
        "    balance: int\n",
        "\n",
        "fn f(mut sender: Account, mut receiver: Account, amount: int):\n",
        "    ensures old(sender.balance) >= 0\n",
        "    ensures sender.balance + receiver.balance == old(receiver.balance) + old(sender.balance) + amount\n",
        "    print(\"body\")\n",
        "\n",
        "fn main():\n",
        "    var sender = Account { balance: 100 }\n",
        "    var receiver = Account { balance: 20 }\n",
        "    f(mut sender, mut receiver, 30)\n",
    );
    assert_native_matches_interpreter(
        source,
        "old-order",
        "contract details: left=120 right=150 old(receiver.balance)=20 old(sender.balance)=100 amount=30",
    );
}

#[test]
fn result_and_projection_and_indexing_loads_are_excluded() {
    let result_source = concat!(
        "fn f(amount: int) -> int:\n",
        "    ensures result == amount\n",
        "    return amount + 1\n",
        "\n",
        "fn main():\n",
        "    print(f(41))\n",
    );
    let detail = assert_native_matches_interpreter(
        result_source,
        "result-excluded",
        "contract details: left=42 right=41 amount=41",
    );
    assert_eq!(detail.inputs.len(), 1);

    let index_source = concat!(
        "fn f(values: [int; 3], amount: int):\n",
        "    requires values[1] == amount\n",
        "    print(\"body\")\n",
        "\n",
        "fn main():\n",
        "    f([10, 20, 30], 99)\n",
    );
    let detail = assert_native_matches_interpreter(
        index_source,
        "index-excluded",
        "contract details: left=20 right=99 amount=99",
    );
    assert_eq!(detail.inputs.len(), 1);
    assert_eq!(detail.inputs[0].label, "amount");
}

#[test]
fn moved_owner_old_capture_is_read_from_the_snapshot_not_the_owner() {
    let source = fixture_source("moved-owner.yom");
    let detail = assert_native_matches_interpreter(
        &source,
        "moved-owner",
        "contract details: left=7 right=999 old(box.n)=7",
    );
    assert_eq!(detail.function, "consume");
    assert_eq!(detail.kind.as_str(), "postcondition");
}

#[test]
fn no_detail_for_other_comparisons_types_or_nested_equalities() {
    let cases: [(&str, &str, TrapKind); 8] = [
        (
            "range",
            concat!(
                "fn f(amount: int):\n",
                "    requires amount > 0\n",
                "    print(\"body\")\n\n",
                "fn main():\n    f(0)\n",
            ),
            TrapKind::PreconditionFailed,
        ),
        (
            "inequality",
            concat!(
                "fn f(amount: int):\n",
                "    requires amount != 30\n",
                "    print(\"body\")\n\n",
                "fn main():\n    f(30)\n",
            ),
            TrapKind::PreconditionFailed,
        ),
        (
            "string-eq",
            concat!(
                "fn f(text: string):\n",
                "    requires text == \"expected\"\n",
                "    print(\"body\")\n\n",
                "fn main():\n    f(\"other\")\n",
            ),
            TrapKind::PreconditionFailed,
        ),
        (
            "float-eq",
            concat!(
                "fn f(x: float):\n",
                "    requires x == 1.5\n",
                "    print(\"body\")\n\n",
                "fn main():\n    f(2.5)\n",
            ),
            TrapKind::PreconditionFailed,
        ),
        (
            "bool-eq",
            concat!(
                "fn f(flag: bool):\n",
                "    requires flag == true\n",
                "    print(\"body\")\n\n",
                "fn main():\n    f(false)\n",
            ),
            TrapKind::PreconditionFailed,
        ),
        (
            "nested-and",
            concat!(
                "fn f(amount: int):\n",
                "    requires amount == 30 and amount > 0\n",
                "    print(\"body\")\n\n",
                "fn main():\n    f(0)\n",
            ),
            TrapKind::PreconditionFailed,
        ),
        (
            "postcondition-range",
            concat!(
                "fn f(amount: int) -> int:\n",
                "    ensures result > 100\n",
                "    return amount\n\n",
                "fn main():\n    print(f(5))\n",
            ),
            TrapKind::PostconditionFailed,
        ),
        (
            "invariant-eq",
            concat!(
                "struct Guard:\n",
                "    n: int\n",
                "    invariant self.n == 0\n\n",
                "fn main():\n",
                "    let g = Guard { n: 1 }\n",
                "    print(g.n)\n",
            ),
            TrapKind::InvariantFailed,
        ),
    ];
    for (label, source, expected_kind) in cases {
        for mode in [DetailMode::Text, DetailMode::Json] {
            let (_sources, result, detail) = run_interpreter(source, mode);
            assert_eq!(detail, None, "{label}: {mode:?} detail must be absent");
            match &result.outcome {
                ExecutionOutcome::Trapped { kind, .. } => {
                    assert_eq!(*kind, expected_kind, "{label}: trap kind");
                }
                other => panic!("{label}: expected trap, got {other:?}"),
            }
        }
        let (_temp, executable) = build_source(source, label);
        let plain = run_executable(&executable, None);
        let text = run_executable(&executable, Some("text"));
        let json = run_executable(&executable, Some("json"));
        assert!(!plain.status.success(), "{label}: native should abort");
        assert_eq!(text.stderr, plain.stderr, "{label}: text adds nothing");
        assert_eq!(json.stderr, plain.stderr, "{label}: json adds nothing");
        assert_eq!(stderr_lines(&plain).len(), 1, "{label}: fatal line only");
    }
}

#[test]
fn arithmetic_trap_inside_an_equality_keeps_its_own_category() {
    let source = concat!(
        "fn f(amount: int, divisor: int):\n",
        "    requires amount == 10 / divisor\n",
        "    print(\"body\")\n\n",
        "fn main():\n    f(1, 0)\n",
    );
    let (_sources, result, detail) = run_interpreter(source, DetailMode::Json);
    assert_eq!(detail, None);
    assert!(matches!(
        result.outcome,
        ExecutionOutcome::Trapped {
            kind: TrapKind::DivideByZero,
            ..
        }
    ));
    let (_temp, executable) = build_source(source, "eq-arith-trap");
    for mode in [None, Some("text"), Some("json")] {
        let output = run_executable(&executable, mode);
        assert!(!output.status.success());
        let lines = stderr_lines(&output);
        assert_eq!(lines.len(), 1, "{mode:?}: fatal line only");
        assert!(
            lines[0].contains("division by zero"),
            "{mode:?}: {}",
            lines[0]
        );
        assert!(!lines[0].contains("precondition failed"));
    }
}

#[test]
fn first_failing_clause_detail_skips_later_trapping_clauses() {
    let source = concat!(
        "fn f(amount: int):\n",
        "    requires amount == 999\n",
        "    requires amount == 10 / 0\n",
        "    print(\"body\")\n\n",
        "fn main():\n    f(1)\n",
    );
    let detail = assert_native_matches_interpreter(
        source,
        "clause-short-circuit",
        "contract details: left=1 right=999 amount=1",
    );
    assert_eq!(detail.left, "1");
}

#[test]
fn successful_equality_has_no_detail_in_any_mode() {
    let source = concat!(
        "fn f(amount: int):\n",
        "    requires amount == 30\n",
        "    print(\"body\")\n\n",
        "fn main():\n    f(30)\n",
    );
    for mode in [DetailMode::Off, DetailMode::Text, DetailMode::Json] {
        let (_sources, result, detail) = run_interpreter(source, mode);
        assert_eq!(
            result.outcome,
            ExecutionOutcome::Exited { code: 0 },
            "{mode:?}"
        );
        assert_eq!(result.stdout, "body\n");
        assert_eq!(detail, None, "{mode:?}");
    }
    let (_temp, executable) = build_source(source, "success");
    for mode in [None, Some("text"), Some("json")] {
        let output = run_executable(&executable, mode);
        assert!(output.status.success(), "{mode:?}");
        assert_eq!(String::from_utf8_lossy(&output.stdout), "body\n");
        assert!(output.stderr.is_empty(), "{mode:?}: no stderr on success");
    }
}

#[test]
fn unknown_native_mode_values_are_off_and_default_output_is_unmodified() {
    let (_temp, executable) = build_fixture("wrong-debit.yom", "unknown-mode");
    let plain = run_executable(&executable, None);
    assert!(!plain.status.success());
    for value in ["", "TEXT", "Json", "json ", " text", "yaml", "1", "true"] {
        let output = run_executable(&executable, Some(value));
        assert!(!output.status.success(), "{value:?}");
        assert_eq!(
            output.stderr, plain.stderr,
            "{value:?}: unknown mode must be byte-identical to default"
        );
        assert_eq!(output.stdout, plain.stdout, "{value:?}: stdout unchanged");
    }
    // The pure env-value mapping the native runtime applies.
    assert_eq!(DetailMode::from_env_value("text"), DetailMode::Text);
    assert_eq!(DetailMode::from_env_value("json"), DetailMode::Json);
    for value in ["", "TEXT", "Json", "json ", " text", "yaml", "1", "true"] {
        assert_eq!(
            DetailMode::from_env_value(value),
            DetailMode::Off,
            "{value:?}"
        );
    }
}

#[test]
fn overlong_label_is_omitted_not_truncated() {
    let long = format!("v{}", "x".repeat(128));
    assert_eq!(long.len(), 129);
    let source = format!(
        "fn f({long}: int):\n    requires {long} == 0\n    print(\"body\")\n\nfn main():\n    f(3)\n"
    );
    let detail = assert_native_matches_interpreter(
        &source,
        "overlong-label",
        "contract details: left=3 right=0",
    );
    assert!(detail.inputs.is_empty());
}

#[test]
fn oversized_json_line_falls_back_while_text_still_emits() {
    let long_function = format!("f{}", "x".repeat(2100));
    let source = format!(
        "fn {long_function}(value: int):\n    requires value == 0\n    print(\"body\")\n\nfn main():\n    {long_function}(3)\n"
    );
    let (sources, _result, detail) = run_interpreter(&source, DetailMode::Json);
    let detail = detail.expect("structured detail present");
    assert_eq!(detail.function, long_function);
    assert_eq!(
        detail.render_text_line().as_deref(),
        Some("contract details: left=3 right=0 value=3")
    );
    let (line, column) = line_column(&sources, &detail);
    assert_eq!(detail.render_json_line(line, column), None);

    let (_temp, executable) = build_source(&source, "oversized-json");
    let plain = run_executable(&executable, None);
    let json = run_executable(&executable, Some("json"));
    assert_eq!(
        json.stderr, plain.stderr,
        "oversized json detail emits no second line"
    );
    let text = run_executable(&executable, Some("text"));
    assert_eq!(
        stderr_lines(&text),
        vec![
            stderr_lines(&plain)[0].clone(),
            "contract details: left=3 right=0 value=3".to_owned(),
        ]
    );
}
