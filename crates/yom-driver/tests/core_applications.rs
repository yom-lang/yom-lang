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

fn examples_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("examples")
        .join("core")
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
    let hir = lower_hir(&parsed.module, &resolved.resolution, &checked.info).expect("HIR lowers");
    let mir = lower_module(&hir).expect("MIR lowers");
    let ownership = validate_module(&mir);
    assert!(ownership.is_empty(), "ownership: {ownership:?}");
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
    let executable = temp.join(&format!("{label}-bin"));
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
            "Operation code:\n",
            "9\n",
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
            "Starting balance (cents):\n",
            "12500\n",
            "Balance after deposit (cents):\n",
            "15000\n",
            "Withdrew 4000 cents:\n",
            "true\n",
            "Balance after withdrawal (cents):\n",
            "11000\n",
            "Withdrew 20000 cents:\n",
            "false\n",
            "Balance after failed withdrawal (cents):\n",
            "11000\n",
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
            "Total score:\n",
            "365\n",
            "Average score:\n",
            "73\n",
            "Highest score:\n",
            "91\n",
            "Lowest score:\n",
            "55\n",
            "Invalid score:\n",
            "105\n",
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
            "Total units:\n",
            "70\n",
            "Total value (cents):\n",
            "59740\n",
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
            "Subtotal (cents):\n",
            "1248\n",
            "Requested discount (cents):\n",
            "5000\n",
            "Error: discount exceeds subtotal\n",
            "Discount (cents):\n",
            "200\n",
            "Tax (cents):\n",
            "83\n",
            "Total (cents):\n",
            "1131\n",
        ),
    );
}

#[test]
fn sorting_searching_matches_interpreter_native_and_documented_output() {
    assert_core_application(
        "sorting-searching",
        "sorting_searching.yom",
        concat!(
            "Original:\n",
            "42\n",
            "17\n",
            "88\n",
            "5\n",
            "23\n",
            "Sorted:\n",
            "5\n",
            "17\n",
            "23\n",
            "42\n",
            "88\n",
            "Search 23:\n",
            "Found at index:\n",
            "2\n",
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
            "Principal (cents):\n",
            "1200000\n",
            "Annual rate (basis points):\n",
            "850\n",
            "Term (months):\n",
            "12\n",
            "Monthly interest (cents):\n",
            "8500\n",
            "Total interest (cents):\n",
            "102000\n",
            "Total repayment (cents):\n",
            "1302000\n",
            "Monthly payment (cents):\n",
            "108500\n",
            "Invalid term (months):\n",
            "0\n",
            "Error: term must be positive\n",
        ),
    );
}
