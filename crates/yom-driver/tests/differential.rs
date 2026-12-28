//! Differential tests: compare the reference MIR interpreter with the native
//! Cranelift pipeline on stdout, normal exit status and trap category.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use yom_driver::build_file;
use yom_hir::lower_module as lower_hir;
use yom_lexer::lex;
use yom_mir::{ExecutionOutcome, Interpreter, TrapKind, VerifiedMir, lower_module, verify_module};
use yom_parser::parse;
use yom_resolve::resolve_module;
use yom_source::{SourceId, SourceMap};
use yom_types::check_module;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("fixtures")
        .join("phase-1")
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
        let path =
            std::env::temp_dir().join(format!("yom-diff-{label}-{}-{counter}", std::process::id()));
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
    let id = sources.add_file("diff.yom", source);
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

fn compare_source(label: &str, source: &str) -> String {
    let temp = TempDir::new(label);
    let source_path = temp.join("program.yom");
    fs::write(&source_path, source).expect("source writes");
    compare_path(label, &source_path, source, &temp, None)
}

fn compare_fixture(label: &str, relative: &str) {
    let path = fixtures_dir().join(relative);
    let source = fs::read_to_string(&path).expect("fixture readable");
    let temp = TempDir::new(label);
    compare_path(label, &path, &source, &temp, None);
}

fn compare_path(
    label: &str,
    path: &Path,
    source: &str,
    temp: &TempDir,
    full_exit: Option<i32>,
) -> String {
    let (_sources, verified) = verified_module(source);
    let interpreted = Interpreter::new().run_main(&verified);

    let executable = temp.join(&executable_name(&format!("{label}-bin")));
    let build = build_file(path, &executable);
    assert!(
        !build.has_errors(),
        "{label}: native build failed: {:?}",
        build.diagnostics
    );
    let native = Command::new(&executable)
        .output()
        .expect("native executable runs");

    let native_stdout = String::from_utf8_lossy(&native.stdout).into_owned();
    let native_stderr = String::from_utf8_lossy(&native.stderr).into_owned();
    assert_eq!(
        interpreted.stdout, native_stdout,
        "{label}: native/interpreter stdout differ"
    );

    match &interpreted.outcome {
        ExecutionOutcome::Exited { code } => {
            // ADR-004: the interpreter models the Linux low byte. Windows
            // exposes the entire i32 returned by the native main wrapper.
            let expected = full_exit.unwrap_or(i32::from(*code));
            assert_eq!(expected as u8, *code);
            assert_eq!(
                native.status.code(),
                Some(if cfg!(windows) {
                    expected
                } else {
                    i32::from(*code)
                }),
                "{label}: exit status differ (stderr: {native_stderr})"
            );
            assert!(
                native_stderr.is_empty(),
                "{label}: normal run wrote stderr: {native_stderr}"
            );
        }
        ExecutionOutcome::Trapped { kind, .. } => {
            assert!(
                !native.status.success(),
                "{label}: native run should fail on trap {kind:?}"
            );
            let expected = format!("fatal error: {}", kind.message());
            assert!(
                native_stderr.contains(&expected),
                "{label}: expected {expected:?} in native stderr, got {native_stderr:?}"
            );
            assert!(
                native_stdout == interpreted.stdout,
                "{label}: stdout before trap differs"
            );
        }
        other => panic!("{label}: unexpected interpreter outcome {other:?}"),
    }

    interpreted.stdout
}

#[test]
fn interpreter_and_native_agree_on_canonical_float_printing() {
    let output = compare_source(
        "floats",
        concat!(
            "fn main():\n",
            "    print(1000000.0)\n",
            "    print(1.23456789)\n",
            "    let f: f32 = 1.23456789\n",
            "    print(f)\n",
            "    print(0.0001)\n",
            "    print(0.00001)\n",
            "    print(123456.0)\n",
            "    print(1234567.0)\n",
            "    print(-1.23456789)\n",
            "    print(-0.000012345678)\n",
            "    print(999999.9)\n",
            "    print(9.999999)\n",
            "    print(9.999994)\n",
            "    print(1.0 / 3.0)\n",
            "    print(2.0 / 3.0)\n",
        ),
    );
    assert_eq!(
        output,
        concat!(
            "1e+06\n",
            "1.23457\n",
            "1.23457\n",
            "0.0001\n",
            "1e-05\n",
            "123456\n",
            "1.23457e+06\n",
            "-1.23457\n",
            "-1.23457e-05\n",
            "1e+06\n",
            "10\n",
            "9.99999\n",
            "0.333333\n",
            "0.666667\n",
        )
    );
}

#[test]
fn interpreter_and_native_agree_on_core_fixtures() {
    for (label, relative) in [
        ("factorial", "valid/factorial.yom"),
        ("hello", "valid/hello.yom"),
        ("arith_control", "valid/arith_control.yom"),
        ("print_builtins", "valid/print_builtins.yom"),
    ] {
        compare_fixture(label, relative);
    }
}

#[test]
fn interpreter_and_native_agree_on_arithmetic_widths_and_logic() {
    compare_source(
        "arith",
        concat!(
            "fn main():\n",
            "    let a: i8 = 127\n",
            "    let b: i8 = -128\n",
            "    let c: u8 = 255\n",
            "    let d: u16 = 65535\n",
            "    let e: i64 = 9223372036854775807\n",
            "    print(a - 1)\n",
            "    print(b + 1)\n",
            "    print(c - 1)\n",
            "    print(d - 1)\n",
            "    print(e - 1)\n",
            "    print(17 % 5)\n",
            "    print(-(-7))\n",
            "    print(3.75 - 1.5)\n",
            "    print(1.5 * 2.0)\n",
            "    print(\"abc\" == \"abc\")\n",
            "    print(\"abc\" != \"abd\")\n",
            "    print(not (1 > 2))\n",
        ),
    );
}

#[test]
fn interpreter_and_native_agree_on_short_circuit_and_calls() {
    compare_source(
        "calls",
        concat!(
            "fn bump(value: int) -> bool:\n",
            "    print(value)\n",
            "    return value > 0\n",
            "\n",
            "fn add(a: int, b: int) -> int:\n",
            "    return a + b\n",
            "\n",
            "fn five() -> int:\n",
            "    print(5)\n",
            "    return 5\n",
            "\n",
            "fn main():\n",
            "    let a = false and bump(1)\n",
            "    let b = true or bump(2)\n",
            "    let c = bump(3) and bump(-4)\n",
            "    let d = add(five(), 1)\n",
            "    print(a)\n",
            "    print(b)\n",
            "    print(c)\n",
            "    print(d)\n",
        ),
    );
}

#[test]
fn interpreter_and_native_agree_on_traps_and_exit_codes() {
    for (label, relative) in [
        ("div_zero", "invalid/div_zero.yom"),
        ("overflow_runtime", "invalid/overflow_runtime.yom"),
    ] {
        compare_fixture(label, relative);
    }
    compare_source(
        "assert",
        "fn main():\n    print(\"before\")\n    assert 1 == 2\n",
    );
    compare_source(
        "signed_min_div",
        "fn main():\n    let a: i8 = -128\n    let b: i8 = -1\n    print(a / b)\n",
    );
    compare_source(
        "unsigned_underflow",
        "fn main():\n    let a: u8 = 0\n    let b: u8 = 1\n    print(a - b)\n",
    );
    compare_source(
        "float_div_zero",
        "fn main():\n    let a = 1.5\n    let b = 0.0\n    print(a / b)\n",
    );
    compare_source("exit_7", "fn main() -> int:\n    return 7\n");
    let temp = TempDir::new("exit_257");
    let path = temp.join("program.yom");
    let source = "fn main() -> int:\n    return 257\n";
    fs::write(&path, source).expect("source writes");
    compare_path("exit_257", &path, source, &temp, Some(257));
}

#[test]
fn interpreter_and_native_agree_on_control_flow_with_prints() {
    compare_source(
        "control",
        concat!(
            "fn classify(n: int) -> int:\n",
            "    if n < 0:\n",
            "        print(\"negative\")\n",
            "        return -1\n",
            "    else:\n",
            "        if n == 0:\n",
            "            print(\"zero\")\n",
            "            return 0\n",
            "        else:\n",
            "            print(\"positive\")\n",
            "            return 1\n",
            "\n",
            "fn main():\n",
            "    var i = 0\n",
            "    while i < 5:\n",
            "        i += 1\n",
            "        if i == 2:\n",
            "            continue\n",
            "        if i == 4:\n",
            "            break\n",
            "        print(classify(i - 3))\n",
        ),
    );
}

#[test]
fn trap_kinds_are_stable_between_modes() {
    // Direct check that the interpreter classifies each trap category used by
    // the native differential tests above.
    for (source, expected) in [
        ("fn main():\n    let a = 1 / 0\n", TrapKind::DivideByZero),
        (
            "fn main():\n    let a: i8 = 127\n    let b: i8 = 1\n    let c = a + b\n",
            TrapKind::Overflow,
        ),
        ("fn main():\n    assert false\n", TrapKind::AssertionFailed),
    ] {
        let (_sources, verified) = verified_module(source);
        let result = Interpreter::new().run_main(&verified);
        match result.outcome {
            ExecutionOutcome::Trapped { kind, span } => {
                assert_eq!(kind, expected);
                assert!(span.is_some());
            }
            other => panic!("expected trap, got {other:?}"),
        }
    }
}

#[test]
fn source_id_used_by_differential_helper_is_zero() {
    // Sanity guard so fixture-path diagnostics use map-local id 0.
    assert_eq!(SourceId::from_index(0).index(), 0);
}
