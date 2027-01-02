//! Core Applications 01: every program in `examples/core/` must behave
//! identically through the reference MIR interpreter and the native
//! Cranelift pipeline, and both backends must match the expected
//! output documented in `examples/core/README.md`.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use yom_driver::{build_file, check_file};
use yom_hir::lower_module as lower_hir;
use yom_lexer::lex;
use yom_mir::{ExecutionOutcome, Interpreter, VerifiedMir, lower_module, verify_module};
use yom_ownership::validate_module;
use yom_parser::parse;
use yom_resolve::resolve_module;
use yom_source::SourceMap;
use yom_types::check_module;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn run_example_test(file: &str) {
    let run = yom_driver::test_file(&examples_dir().join(file), None);
    assert!(
        !run.internal && !run.has_errors(),
        "{file}: {:?}",
        run.diagnostics
    );
    let report = run.report.expect("example tests ran");
    assert!(
        report.all_passed() && report.passed == 1,
        "{file}: {report:?}"
    );
}

#[test]
fn ex01_inventory_boundaries() {
    run_example_test("inventory_tracker.yom");
}

#[test]
fn ex01_core_boundaries() {
    for file in [
        "calculator.yom",
        "bank_account.yom",
        "loan_repayment.yom",
        "student_grades.yom",
        "shopping_cart.yom",
        "sorting_searching.yom",
    ] {
        run_example_test(file);
    }
}

#[test]
fn ex01_zero_sale_breaks_precondition() {
    let dir = TempDir::new("zero-sale");
    let path = dir.join("sale.yom");
    let source = fs::read_to_string(examples_dir().join("inventory_tracker.yom"))
        .unwrap()
        .replace("notebooks.try_sell(2)", "notebooks.try_sell(0)");
    fs::write(&path, &source).unwrap();
    let interpreted = Interpreter::new().run_main(&verified_module(&source, "sale.yom"));
    assert!(matches!(
        interpreted.outcome,
        ExecutionOutcome::Trapped {
            kind: yom_mir::TrapKind::PreconditionFailed,
            ..
        }
    ));
    let bin = dir.join(&executable_name("sale"));
    let build = build_file(&path, &bin);
    assert!(
        !build.has_errors() && !build.internal,
        "{:?}",
        build.diagnostics
    );
    let native = Command::new(bin).current_dir(&dir.path).output().unwrap();
    assert!(!native.status.success());
    let error = String::from_utf8_lossy(&native.stderr);
    assert!(
        error.contains("precondition failed") && error.contains("try_sell"),
        "{error}"
    );
}

fn examples_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("examples")
        .join("core")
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
            "yom-core-apps-{label}-{}-{counter}",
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

fn verified_module(source: &str, file_name: &str) -> VerifiedMir {
    let mut sources = SourceMap::new();
    let id = sources.add_file(file_name, source);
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
    yom_hir::monomorphize(&mut hir).expect("generic instances lower");
    let mir = lower_module(&hir).expect("MIR lowers");
    let ownership = validate_module(&mir);
    assert!(ownership.is_empty(), "ownership: {ownership:?}");
    let handling = yom_ownership::validate_result_handling(&mir);
    assert!(handling.is_empty(), "result handling: {handling:?}");
    verify_module(&mir).expect("MIR verifies")
}

fn assert_core_application(label: &str, file_name: &str, expected: &str) {
    let path = examples_dir().join(file_name);
    let source = fs::read_to_string(&path).expect("example readable");

    let checked = check_file(&path);
    assert!(
        !checked.has_errors(),
        "{label}: check failed: {:?}",
        checked.diagnostics
    );
    assert!(!checked.internal, "{label}: check must not be internal");

    let readme = fs::read_to_string(examples_dir().join("README.md")).expect("README readable");
    assert!(
        readme.contains(expected),
        "{label}: README does not contain the documented expected output"
    );

    let verified = verified_module(&source, file_name);
    let interpreted = Interpreter::new().run_main(&verified);
    assert_eq!(
        interpreted.outcome,
        ExecutionOutcome::Exited { code: 0 },
        "{label}: interpreter must exit 0"
    );
    assert_eq!(interpreted.stdout, expected, "{label}: interpreter stdout");

    let temp = TempDir::new(label);
    let executable = temp.join(&executable_name(&format!("{label}-bin")));
    let build = build_file(&path, &executable);
    assert!(
        !build.has_errors(),
        "{label}: native build failed: {:?}",
        build.diagnostics
    );
    assert!(!build.internal, "{label}: build must not be internal");
    let native = Command::new(&executable)
        .output()
        .expect("native executable runs");
    let native_stdout = String::from_utf8_lossy(&native.stdout).into_owned();
    let native_stderr = String::from_utf8_lossy(&native.stderr).into_owned();
    assert_eq!(
        interpreted.stdout, native_stdout,
        "{label}: native/interpreter stdout differ"
    );
    assert_eq!(
        native_stdout, expected,
        "{label}: native stdout differs from documented output"
    );
    assert_eq!(
        native.status.code(),
        Some(0),
        "{label}: native exit status differs (stderr: {native_stderr})"
    );
    assert!(
        native_stderr.is_empty(),
        "{label}: normal run wrote stderr: {native_stderr}"
    );
}

#[test]
fn calculator_matches_interpreter_native_and_documented_output() {
    assert_core_application(
        "calculator",
        "calculator.yom",
        concat!(
            "20 + 6\n",
            "26\n",
            "20 - 6\n",
            "14\n",
            "20 * 6\n",
            "120\n",
            "20 / 6\n",
            "3\n",
            "20 % 6\n",
            "2\n",
            "20 / 0\n",
            "Error: division by zero\n",
            "Operation code: 9\n",
            "Error: unknown operation\n",
        ),
    );
}

#[test]
fn bank_account_matches_interpreter_native_and_documented_output() {
    assert_core_application(
        "bank-account",
        "bank_account.yom",
        concat!(
            "Amina\n",
            "Starting balance (cents): 12500\n",
            "Balance after deposit (cents): 15000\n",
            "Withdrew 4000 cents:\n",
            "true\n",
            "Balance after withdrawal (cents): 11000\n",
            "Withdrew 20000 cents:\n",
            "false\n",
            "Balance after failed withdrawal (cents): 11000\n",
        ),
    );
}

#[test]
fn student_grades_matches_interpreter_native_and_documented_output() {
    assert_core_application(
        "student-grades",
        "student_grades.yom",
        concat!(
            "Amina\n",
            "91\n",
            "A\n",
            "Ben\n",
            "82\n",
            "B\n",
            "Chidi\n",
            "73\n",
            "C\n",
            "Dana\n",
            "64\n",
            "D\n",
            "Eli\n",
            "55\n",
            "F\n",
            "Total score: 365\n",
            "Average score: 73\n",
            "Highest score: 91\n",
            "Lowest score: 55\n",
            "Invalid score: 105\n",
            "Error: score out of range\n",
        ),
    );
}

#[test]
fn inventory_tracker_matches_interpreter_native_and_documented_output() {
    assert_core_application(
        "inventory-tracker",
        "inventory_tracker.yom",
        concat!(
            "Sold 2 notebooks:\n",
            "true\n",
            "Sold 5 mugs:\n",
            "false\n",
            "Error: insufficient stock\n",
            "Inventory:\n",
            "Notebook\n",
            "10\n",
            "350\n",
            "Pen\n",
            "50\n",
            "125\n",
            "Backpack\n",
            "10\n",
            "4999\n",
            "Mug\n",
            "0\n",
            "899\n",
            "Total units: 70\n",
            "Total value (cents): 59740\n",
            "Low stock (5 or fewer):\n",
            "Mug\n",
            "0\n",
        ),
    );
}

#[test]
fn shopping_cart_matches_interpreter_native_and_documented_output() {
    assert_core_application(
        "shopping-cart",
        "shopping_cart.yom",
        concat!(
            "Shopping cart:\n",
            "Bread\n",
            "2\n",
            "250\n",
            "500\n",
            "Milk\n",
            "1\n",
            "199\n",
            "199\n",
            "Eggs\n",
            "1\n",
            "549\n",
            "549\n",
            "Subtotal (cents): 1248\n",
            "Requested discount (cents): 5000\n",
            "Error: discount exceeds subtotal\n",
            "Discount (cents): 200\n",
            "Tax (cents): 83\n",
            "Total (cents): 1131\n",
        ),
    );
}

#[test]
fn sorting_searching_matches_interpreter_native_and_documented_output() {
    assert_core_application(
        "sorting-searching",
        "sorting_searching.yom",
        concat!(
            "Original: 42\n",
            "17\n",
            "88\n",
            "5\n",
            "23\n",
            "Sorted: 5\n",
            "17\n",
            "23\n",
            "42\n",
            "88\n",
            "Search 23:\n",
            "Found at index: 2\n",
            "Search 99:\n",
            "Not found\n",
        ),
    );
}

#[test]
fn loan_repayment_matches_interpreter_native_and_documented_output() {
    assert_core_application(
        "loan-repayment",
        "loan_repayment.yom",
        concat!(
            "Principal (cents): 1200000\n",
            "Annual rate (basis points): 850\n",
            "Term (months): 12\n",
            "Monthly interest (cents): 8500\n",
            "Total interest (cents): 102000\n",
            "Total repayment (cents): 1302000\n",
            "Monthly payment (cents): 108500\n",
            "Invalid term (months): 0\n",
            "Error: term must be positive\n",
        ),
    );
}
