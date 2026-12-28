//! P3.06 driver tests: enum construction executes identically in the
//! interpreter and native backends with leak-free exits, and negative
//! source programs keep stable user diagnostics with no artifact.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use yom_driver::{build_file, check_file};
use yom_hir::lower_module as lower_hir;
use yom_lexer::lex;
use yom_mir::{
    ExecutionOutcome, ExecutionResult, Interpreter, VerifiedMir, lower_module, verify_module,
};
use yom_ownership::validate_module;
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
        .join("enums")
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
            "yom-enums-{label}-{}-{counter}",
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
    let id = sources.add_file("enums.yom", source);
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
    assert!(ownership.is_empty(), "ownership: {:?}", ownership);
    let verified = verify_module(&mir).expect("MIR verifies");
    (sources, verified)
}

fn check_outcome(source: &str, label: &str) -> (Vec<String>, Vec<String>, bool) {
    let temp = TempDir::new(label);
    let path = temp.write("program.yom", source);
    let outcome = check_file(&path);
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

fn assert_codes(source: &str, label: &str, expected: &[&str]) {
    let (codes, _messages, internal) = check_outcome(source, label);
    let expected: Vec<String> = expected.iter().map(|code| code.to_string()).collect();
    assert_eq!(codes, expected, "{label}");
    assert!(!internal, "{label}: diagnostic must not be internal");
}

fn assert_code_and_message(source: &str, label: &str, code: &str, message: &str) {
    let (codes, messages, internal) = check_outcome(source, label);
    assert!(!internal, "{label}: diagnostic must not be internal");
    assert!(
        codes
            .iter()
            .zip(messages.iter())
            .any(|(c, m)| c == code && m == message),
        "{label}: expected {code} `{message}`, got {codes:?} {messages:?}"
    );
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

const PRELUDE: &str = concat!(
    "enum Color:\n",
    "    Red\n",
    "    Green\n",
    "    Blue\n",
    "enum Shape:\n",
    "    Circle(float)\n",
    "    Rect(float, float)\n",
    "    Empty\n",
    "enum Label:\n",
    "    Text(string)\n",
    "    Blank\n",
);

#[test]
fn valid_fixture_parity_and_leak_free_exit() {
    let source = fs::read_to_string(fixtures_dir().join("valid.yom")).expect("fixture readable");
    let result = run_source("valid-fixture", &source);
    assert_eq!(result.outcome, ExecutionOutcome::Exited { code: 0 });
    assert_eq!(result.stdout, "1\n2\n3\n7\n0\n");
}

#[test]
fn unit_and_payload_controls_execute_on_both_backends() {
    // Bare and `()` unit variants are equivalent; a Copy unit enum can be
    // held twice; read/mut enum parameters work like struct parameters.
    assert_stdout(
        "unit-copy",
        &[
            PRELUDE,
            "fn rank(c: Color) -> int:\n",
            "    return 1\n",
            "fn repaint(mut c: Color) -> int:\n",
            "    c = Color.Blue\n",
            "    return 2\n",
            "fn main():\n",
            "    var a = Color.Red\n",
            "    var b = Color.Red()\n",
            "    let a2 = a\n",
            "    print(rank(a))\n",
            "    print(rank(b))\n",
            "    print(rank(a2))\n",
            "    print(repaint(mut a))\n",
            "    print(rank(a))\n",
            "    print(live_allocations())\n",
        ]
        .concat(),
        "1\n1\n1\n2\n1\n3\n",
    );
    // Non-Copy string-payload enum: move and clone both work.
    assert_stdout(
        "string-move-clone",
        &[
            PRELUDE,
            "fn consume(take l: Label) -> int:\n",
            "    return 1\n",
            "fn main():\n",
            "    var a = Label.Text(\"hi\")\n",
            "    var b = clone(a)\n",
            "    print(consume(move a))\n",
            "    print(consume(move b))\n",
            "    print(live_allocations())\n",
        ]
        .concat(),
        "1\n1\n0\n",
    );
    // `var e: E` assigned before use, and scalar payloads.
    assert_stdout(
        "uninit-then-assign",
        &[
            PRELUDE,
            "fn rank(c: Color) -> int:\n",
            "    return 1\n",
            "fn main():\n",
            "    var e: Color\n",
            "    e = Color.Green\n",
            "    print(rank(e))\n",
            "    var s = Shape.Rect(2.0, 3.0)\n",
            "    print(live_allocations())\n",
        ]
        .concat(),
        "1\n2\n",
    );
    // Nested enum in a struct field: clone and drop through the struct.
    assert_stdout(
        "struct-nested-enum",
        &[
            PRELUDE,
            "struct Tagged:\n",
            "    label: Label\n",
            "fn consume(take t: Tagged) -> int:\n",
            "    return 1\n",
            "fn main():\n",
            "    var t = Tagged { label: Label.Text(\"x\") }\n",
            "    var t2 = clone(t)\n",
            "    print(consume(move t2))\n",
            "    print(consume(move t))\n",
            "    print(live_allocations())\n",
        ]
        .concat(),
        "1\n1\n0\n",
    );
}

#[test]
fn payload_arguments_evaluate_left_to_right_once() {
    assert_stdout(
        "args-left-to-right",
        concat!(
            "enum Pair:\n",
            "    Two(int, int)\n",
            "fn bump(mut n: int) -> int:\n",
            "    n += 1\n",
            "    print(n)\n",
            "    return n\n",
            "fn main():\n",
            "    var n = 0\n",
            "    var p = Pair.Two(bump(mut n), bump(mut n))\n",
            "    print(n)\n",
            "    print(live_allocations())\n",
        ),
        "1\n2\n2\n1\n",
    );
}

#[test]
fn enum_declaration_negatives_are_user_errors() {
    assert_code_and_message(
        "enum Color:\n    Red\n    Red\nfn main():\n    return\n",
        "dup-variant",
        "E2022",
        "duplicate variant `Red` in enum `Color`",
    );
    assert_code_and_message(
        "enum Status:\n    Ok = 1\n    Err = 1\nfn main():\n    return\n",
        "dup-discriminant",
        "E2022",
        "duplicate discriminant 1 in enum `Status`: variant `Err` repeats `Ok`",
    );
    assert_code_and_message(
        "enum Status:\n    Ok = 4294967296\nfn main():\n    return\n",
        "disc-range",
        "E2022",
        "discriminant 4294967296 of variant `Ok` is out of range for the enum discriminant type (0..=4294967295)",
    );
    assert_code_and_message(
        "enum Big:\n    Max = 4294967295\n    Blocked\nfn main():\n    return\n",
        "disc-overflow",
        "E2022",
        "implicit discriminant of variant `Blocked` overflows the enum discriminant type (0..=4294967295)",
    );
    assert_codes(
        "enum E:\n    V(Missing)\nfn main():\n    return\n",
        "unknown-payload",
        &["E2006"],
    );
    // Recursive enum and struct/enum cycles.
    let (codes, _m, internal) = check_outcome(
        "enum Node:\n    Leaf\n    Branch(Node)\nfn main():\n    return\n",
        "recursive-enum",
    );
    assert!(codes.contains(&"E2022".to_owned()), "{codes:?}");
    assert!(!internal);
    let (codes, _m, internal) = check_outcome(
        concat!(
            "struct S:\n",
            "    e: E\n",
            "enum E:\n",
            "    V(S)\n",
            "fn main():\n",
            "    return\n",
        ),
        "struct-enum-cycle",
    );
    assert!(codes.contains(&"E2022".to_owned()), "{codes:?}");
    assert!(!internal);
    // Duplicate enum name and enum/struct name share E2003.
    assert_codes(
        "enum Color:\n    Red\nenum Color:\n    Blue\nfn main():\n    return\n",
        "dup-enum-name",
        &["E2003"],
    );
    assert_codes(
        "struct Thing:\n    x: int\nenum Thing:\n    A\nfn main():\n    return\n",
        "dup-enum-struct-name",
        &["E2003"],
    );
}

#[test]
fn enum_construction_negatives_are_user_errors_without_artifact() {
    for (label, body, expected) in [
        ("unknown-variant", "    var c = Color.Purple\n", "E2022"),
        ("arity-empty", "    var s = Shape.Circle()\n", "E2010"),
        ("arity-unit-with-arg", "    var c = Color.Red(1)\n", "E2010"),
        ("payload-type", "    var s = Shape.Circle(true)\n", "E2005"),
        ("name-as-value", "    var c = Color\n", "E2010"),
        ("name-as-call", "    var c = Color()\n", "E2010"),
        (
            "bare-payload-variant",
            "    var s = Shape.Circle\n",
            "E2010",
        ),
    ] {
        let source = format!("{PRELUDE}fn main():\n{body}");
        assert_codes(&source, label, &[expected]);
    }
    assert_codes(
        &[
            PRELUDE,
            "fn main():\n",
            "    var c = Color.Red\n",
            "    print(c)\n",
        ]
        .concat(),
        "print-enum",
        &["E2010"],
    );
    assert_codes(
        &[
            PRELUDE,
            "fn main():\n",
            "    var c = Color.Red\n",
            "    var same = c == Color.Red\n",
        ]
        .concat(),
        "equality-enum",
        &["E2007"],
    );
    assert_codes(
        &[
            PRELUDE,
            "fn main():\n",
            "    var c = Color.Red\n",
            "    var x = c.Red\n",
        ]
        .concat(),
        "member-on-enum-value",
        &["E2007"],
    );
    // No artifact is produced for a rejected enum program.
    let temp = TempDir::new("no-artifact-enum");
    let path = temp.write(
        "program.yom",
        &format!("{PRELUDE}fn main():\n    var c = Color.Purple\n"),
    );
    let executable: PathBuf = temp.join(&executable_name("program-bin"));
    let outcome = build_file(&path, &executable);
    assert!(outcome.has_errors());
    assert!(outcome.artifact.is_none());
    assert!(!executable.exists(), "no artifact may be produced on error");
}

#[test]
fn enum_payload_mode_wrappers_are_e2010_without_artifact() {
    for (label, body) in [
        (
            "driver-mut-float",
            "    var x = 1.5\n    var s = Shape.Circle(mut x)\n",
        ),
        (
            "driver-move-expr",
            "    var x = 1.5\n    var s = Shape.Circle(move x + 1.0)\n",
        ),
        (
            "driver-mut-string",
            "    var s = \"hi\"\n    var l = Label.Text(mut s)\n",
        ),
        (
            "driver-move-string",
            "    var s = \"hi\"\n    var l = Label.Text(move s)\n",
        ),
    ] {
        let source = format!("{PRELUDE}fn main():\n{body}");
        assert_codes(&source, label, &["E2010"]);
    }
    // No artifact (and therefore no `E9000` path) for a wrapped payload.
    let temp = TempDir::new("no-artifact-wrapper");
    let path = temp.write(
        "program.yom",
        &format!("{PRELUDE}fn main():\n    var x = 1.5\n    var s = Shape.Circle(mut x)\n"),
    );
    let executable: PathBuf = temp.join(&executable_name("program-bin"));
    let outcome = build_file(&path, &executable);
    assert!(outcome.has_errors());
    assert!(outcome.artifact.is_none());
    assert!(!executable.exists(), "no artifact may be produced on error");
    let codes: Vec<String> = outcome
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str().to_owned())
        .collect();
    assert_eq!(codes, vec!["E2010".to_owned()]);
}

#[test]
fn enum_repeat_reports_only_e2006() {
    assert_codes(
        &[PRELUDE, "fn main():\n", "    let xs = [Label.Blank; 2]\n"].concat(),
        "driver-enum-repeat",
        &["E2006"],
    );
    let (codes, _messages, internal) = check_outcome(
        &[
            PRELUDE,
            "fn main():\n",
            "    var xs: [Label; 2] = [Label.Blank; 2]\n",
        ]
        .concat(),
        "driver-enum-repeat-annotated",
    );
    assert!(!internal);
    assert!(
        !codes.is_empty() && codes.iter().all(|code| code == "E2006"),
        "annotated repeat must be all E2006 (no E2016): {codes:?}"
    );
    assert_codes(
        &[
            PRELUDE,
            "fn main():\n",
            "    let xs = [Label.Text(\"a\"), Label.Text(\"b\")]\n",
        ]
        .concat(),
        "driver-enum-literal",
        &["E2006"],
    );
}

#[test]
fn ownership_and_borrow_regressions_with_enums() {
    // Use after move of a non-Copy enum stays E2001.
    assert_codes(
        &[
            PRELUDE,
            "fn consume(take l: Label) -> int:\n",
            "    return 1\n",
            "fn main():\n",
            "    var l = Label.Text(\"x\")\n",
            "    print(consume(move l))\n",
            "    print(consume(move l))\n",
        ]
        .concat(),
        "enum-use-after-move",
        &["E2001"],
    );
    // Reading an uninitialized enum local stays E2015.
    assert_codes(
        &[
            PRELUDE,
            "fn rank(c: Color) -> int:\n",
            "    return 1\n",
            "fn main():\n",
            "    var e: Color\n",
            "    print(rank(e))\n",
        ]
        .concat(),
        "enum-uninitialized-read",
        &["E2015"],
    );
    // Competing mut/read access to one enum binding in a call stays E2021.
    assert_codes(
        &[
            PRELUDE,
            "fn pair(mut a: Label, b: Label) -> int:\n",
            "    a = Label.Blank\n",
            "    return 1\n",
            "fn main():\n",
            "    var l = Label.Text(\"x\")\n",
            "    print(pair(mut l, l))\n",
        ]
        .concat(),
        "enum-mode-conflict",
        &["E2021"],
    );
    // A non-Copy aggregate rebuilt by repeat stays E2016 (types-level
    // implicit-copy rejection, here through a struct holding an enum).
    assert_codes(
        &[
            PRELUDE,
            "struct Tagged:\n",
            "    label: Label\n",
            "fn main():\n",
            "    var t = Tagged { label: Label.Text(\"x\") }\n",
            "    let xs = [t; 2]\n",
        ]
        .concat(),
        "enum-implicit-copy-repeat",
        &["E2016"],
    );
}
