//! `std.option` / `std.result` conformance tests (P3.40, ADR-027):
//! the concrete `Option[int]` / `Option[string]` and
//! `Result[int, InputError]` bundled shapes validate only in their
//! reviewed modules (the ADR-020 negative cases in `std.convert`
//! stay rejected), the checked-in `outcomes.yom` fixture runs its
//! exact `.stdout` through both the interpreter and a native
//! build, and a lost `Result` crossing the new helpers is still
//! `E2025` with no implicit handling.
//!
//! The end-to-end fixture tests import `std.option` and
//! `std.result` through the real catalog; the Lead registers those
//! catalog entries (`std/option.yom`, `std/result.yom`) when
//! integrating this work.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use yom_diagnostics::Severity;
use yom_mir::{ExecutionOutcome, Interpreter};
use yom_parser::{ParseResult, parse};
use yom_source::SourceMap;

use super::validate_bundled_module;
use crate::pipeline::{analyze_path, build_file, check_file};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("fixtures")
        .join("phase-3")
        .join("library")
}

fn parse_source(source: &str) -> ParseResult {
    let mut sources = SourceMap::new();
    let id = sources.add_file("test.yom", source);
    let file = sources.file(id).expect("file").clone();
    let lexed = yom_lexer::lex(&file);
    assert!(lexed.diagnostics.is_empty(), "{:?}", lexed.diagnostics);
    let parsed = parse(&lexed.tokens);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    parsed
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
            "yom-driver-option-result-{label}-{}-{counter}",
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

fn run_native(label: &str, source: &Path) -> String {
    let temp = TempDir::new(label);
    let executable = temp.join(&executable_name("program"));
    let outcome = build_file(source, &executable);
    assert!(
        !outcome.has_errors(),
        "{label}: build failed: {:?}",
        outcome.diagnostics
    );
    assert!(!outcome.internal, "{label}: build must not be internal");
    assert_eq!(outcome.artifact.as_deref(), Some(executable.as_path()));
    let output = Command::new(&executable)
        .output()
        .unwrap_or_else(|error| panic!("{label}: run failed: {error}"));
    assert_eq!(
        output.status.code(),
        Some(0),
        "{label}: {:?}",
        output.status
    );
    String::from_utf8(output.stdout).expect("utf8 stdout")
}

#[test]
fn bundled_option_and_result_sources_validate_in_their_modules() {
    let option_source = include_str!("../../../../stdlib/std/option.yom");
    let result_source = include_str!("../../../../stdlib/std/result.yom");
    assert!(
        validate_bundled_module("std.option", &parse_source(option_source)).is_empty(),
        "std.option source must validate"
    );
    assert!(
        validate_bundled_module("std.result", &parse_source(result_source)).is_empty(),
        "std.result source must validate"
    );
}

#[test]
fn reviewed_option_and_result_shapes_are_module_scoped() {
    // Allowed spellings: catalog-identity keyed, so an allowlisted
    // dotted name validates even before its catalog entry exists.
    let allowed: &[(&str, &str)] = &[
        (
            "std.option",
            "pub fn is_some_int(value: Option[int]) -> bool:\n    return true\n",
        ),
        (
            "std.option",
            "pub fn is_some_string(take value: Option[string]) -> bool:\n    return false\n",
        ),
        (
            "std.result",
            "pub fn to_option_int(value: Result[int, InputError]) -> Option[int]:\n    \
             return Option.None\n",
        ),
        (
            "std.string",
            "pub fn find(text: string) -> Option[int]:\n    return Option.None\n",
        ),
        (
            "std.string",
            "pub fn split_at(text: string, separator: string, index: int) -> Option[string]:\n    \
             return Option.None\n",
        ),
        (
            "std.bytes",
            "pub fn decode_utf8(data: buffer) -> Option[string]:\n    return Option.None\n",
        ),
        (
            "std.csv",
            "pub fn field_count(record: string) -> Option[int]:\n    return Option.None\n",
        ),
        (
            "std.io",
            "pub fn read_line() -> Result[string, InputError]:\n    return Result.Err(InputError.Io)\n\n\
             pub fn write(text: string) -> Result[int, InputError]:\n    return Result.Ok(0)\n\n\
             pub fn write_line(text: string) -> Result[int, InputError]:\n    return Result.Ok(0)\n",
        ),
        (
            "std.log",
            "pub fn warn(message: string) -> Result[int, InputError]:\n    return Result.Ok(0)\n",
        ),
    ];
    for (dotted, source) in allowed {
        let diagnostics = validate_bundled_module(dotted, &parse_source(source));
        assert!(
            diagnostics.is_empty(),
            "{dotted} {source:?} -> {diagnostics:?}"
        );
    }

    // Rejected spellings keep the original `E2024` fragments. The
    // ADR-020 negatives stay rejected (an `Option` or `Result`
    // parameter or an unreviewed `Result` return shape), and the
    // P3.40 table rejects unreviewed functions even in the modules
    // that own reviewed rows of the same shape.
    let rejected: &[(&str, &str, &str)] = &[
        (
            "std.testing",
            "pub fn h(a: int) -> Option[int]:\n    return Option.None\n",
            "return only primitive types",
        ),
        (
            "std.fake",
            "pub fn h(a: int) -> Option[string]:\n    return Option.None\n",
            "return only primitive types",
        ),
        (
            "std.string",
            "pub fn h(text: string) -> Option[int]:\n    return Option.None\n",
            "return only primitive types",
        ),
        (
            "std.fmt",
            "pub fn h(text: string) -> Option[string]:\n    return Option.None\n",
            "return only primitive types",
        ),
        (
            "std.collections",
            "pub fn h(key: int) -> Option[string]:\n    return Option.None\n",
            "return only primitive types",
        ),
        (
            "std.io",
            "pub fn h() -> Result[int, InputError]:\n    return Result.Ok(0)\n",
            "return only primitive types",
        ),
        (
            "std.io",
            "pub fn h() -> Result[string, InputError]:\n    return Result.Err(InputError.Io)\n",
            "return only primitive types",
        ),
        (
            "std.log",
            "pub fn h(message: string) -> Result[int, InputError]:\n    return Result.Ok(0)\n",
            "return only primitive types",
        ),
        (
            "std.option",
            "pub fn h(a: int) -> Option[bool]:\n    return Option.None\n",
            "return only primitive types",
        ),
        (
            "std.option",
            "pub fn h(a: int) -> Option[Option[int]]:\n    return Option.None\n",
            "return only primitive types",
        ),
        (
            "std.option",
            "pub fn h(value: Option[string]) -> bool:\n    return true\n",
            "take only primitive parameter types",
        ),
        (
            "std.option",
            "pub fn h(take value: Option[int]) -> bool:\n    return true\n",
            "take only primitive parameter types",
        ),
        (
            "std.option",
            "pub fn h(value: Option[int]) -> bool:\n    return true\n",
            "take only primitive parameter types",
        ),
        (
            "std.option",
            "pub fn h(take value: Option[string]) -> bool:\n    return false\n",
            "take only primitive parameter types",
        ),
        (
            "std.convert",
            "pub fn parse_int(text: string) -> Result[int, InputError]:\n    \
             return Result.Ok(0)\n\n\
             fn h(value: Option[int]) -> int:\n    return 0\n",
            "take only primitive parameter types",
        ),
        (
            "std.convert",
            "pub fn parse_int(text: string) -> Result[int, InputError]:\n    \
             return Result.Ok(0)\n\n\
             fn h(value: Result[int, InputError]) -> int:\n    return 0\n",
            "take only primitive parameter types",
        ),
        (
            "std.convert",
            "pub fn parse_int(text: string) -> Result[int, InputError]:\n    \
             return Result.Ok(0)\n\n\
             fn h(text: string) -> Result[string, InputError]:\n    \
             return Result.Err(InputError.Io)\n",
            "return only primitive types",
        ),
        (
            "std.convert",
            "pub fn parse_int(text: string) -> Result[int, InputError]:\n    \
             return Result.Ok(0)\n\n\
             fn h(text: string) -> Result[int, InputError]:\n    \
             return Result.Ok(0)\n",
            "return only primitive types",
        ),
        (
            "std.convert",
            "pub fn parse_int(text: string) -> Result[int, InputError]:\n    \
             return Result.Ok(0)\n\n\
             fn h(text: string) -> Option[int]:\n    return Option.None\n",
            "return only primitive types",
        ),
        (
            "std.result",
            "pub fn h(value: Option[int]) -> bool:\n    return true\n",
            "take only primitive parameter types",
        ),
        (
            "std.result",
            "pub fn h(value: Result[int, InputError]) -> bool:\n    return true\n",
            "take only primitive parameter types",
        ),
        (
            "std.result",
            "pub fn h(value: Result[string, InputError]) -> bool:\n    return true\n",
            "take only primitive parameter types",
        ),
        (
            "std.result",
            "pub fn h(value: Result[int, string]) -> bool:\n    return true\n",
            "take only primitive parameter types",
        ),
        (
            "std.math",
            "pub fn h(value: Result[int, InputError]) -> bool:\n    return true\n",
            "take only primitive parameter types",
        ),
    ];
    for (dotted, source, fragment) in rejected {
        let diagnostics = validate_bundled_module(dotted, &parse_source(source));
        assert!(
            diagnostics.iter().any(|diagnostic| {
                diagnostic.code.as_str() == "E2024" && diagnostic.message.contains(fragment)
            }),
            "{dotted} {source:?} -> {diagnostics:?}"
        );
    }
}

#[test]
fn outcomes_fixture_exact_stdout_on_both_backends() {
    let fixture = fixtures_dir().join("outcomes.yom");
    let expected =
        fs::read_to_string(fixtures_dir().join("outcomes.yom.stdout")).expect("stdout fixture");

    // Interpreter over the merged (real-catalog) program.
    let analysis = analyze_path(&fixture);
    assert!(!analysis.internal, "internal: {:?}", analysis.diagnostics);
    assert!(
        analysis
            .diagnostics
            .iter()
            .all(|diagnostic| diagnostic.severity != Severity::Error),
        "{:?}",
        analysis.diagnostics
    );
    let names: Vec<String> = analysis
        .sources
        .files()
        .iter()
        .map(|file| file.name().to_owned())
        .collect();
    assert_eq!(
        names.len(),
        4,
        "entry plus convert, option and result: {names:?}"
    );
    assert!(names[0].ends_with("outcomes.yom"), "{names:?}");
    assert_eq!(names[1], "std/convert.yom");
    assert_eq!(names[2], "std/option.yom");
    assert_eq!(names[3], "std/result.yom");
    let verified = analysis.verified.expect("verified MIR");
    // Merged function and enum symbols stay unique across modules.
    let module = verified.module();
    let mut symbols: Vec<_> = module
        .functions
        .iter()
        .filter_map(|function| function.symbol)
        .collect();
    symbols.extend(module.enums.iter().map(|enumeration| enumeration.symbol));
    let unique: HashSet<_> = symbols.iter().copied().collect();
    assert_eq!(unique.len(), symbols.len(), "merged symbols collide");
    for expected_name in [
        "std.option.some_int",
        "std.option.unwrap_or_string",
        "std.result.is_ok",
        "std.result.error_code_int",
        "std.result.to_option_int",
    ] {
        assert!(
            module
                .functions
                .iter()
                .any(|function| function.name == expected_name),
            "{expected_name} is bundled"
        );
    }
    let interpreted = Interpreter::new().run_main(&verified);
    assert_eq!(
        interpreted.outcome,
        ExecutionOutcome::Exited { code: 0 },
        "interpreter outcome"
    );
    assert_eq!(interpreted.stdout, expected, "interpreter stdout");

    // Native build of the same unmodified fixture.
    let native = run_native("outcomes", &fixture);
    assert_eq!(native, expected, "native stdout");
}

#[test]
fn lost_result_fixture_reports_e2025_and_no_artifact() {
    let path = fixtures_dir().join("outcomes_lost_result.yom");
    let outcome = check_file(&path);
    assert!(outcome.has_errors(), "expected an error");
    assert!(!outcome.internal, "must not be internal");
    assert!(
        outcome
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code.as_str() == "E2025"),
        "expected E2025, got {:?}",
        outcome.diagnostics
    );
    let analysis = analyze_path(&path);
    assert!(analysis.verified.is_none(), "no verified MIR on failure");

    let temp = TempDir::new("lost-result");
    let artifact = temp.join(&executable_name("program"));
    let built = build_file(&path, &artifact);
    assert!(built.has_errors(), "build must fail");
    assert_eq!(built.artifact, None, "{:?}", built.diagnostics);
    assert!(!artifact.exists(), "no artifact may be produced");
}

#[test]
fn result_obligation_and_call_shape_negatives() {
    let temp = TempDir::new("negatives");
    let cases: &[(&str, &str, &str)] = &[
        (
            // A Copy Result read parameter starts a fresh callee
            // obligation (ADR-019); ignoring it is E2025 even
            // though the caller's call discharged the caller's
            // copy. No implicit handling is added for imported
            // shapes.
            "ignored_param.yom",
            "import std.convert\n\n\
             fn ignore(value: Result[int, InputError]) -> int:\n    return 0\n\n\
             fn main():\n    print(ignore(convert.parse_int(\"1\")))\n",
            "E2025",
        ),
        (
            "wrong_result_arg.yom",
            "import std.result\n\n\
             fn main():\n    print(result.is_ok(7))\n",
            "E2005",
        ),
        (
            "wrong_option_arg.yom",
            "import std.option\n\n\
             fn main():\n    print(option.unwrap_or_int(option.some_int(1), \"x\"))\n",
            "E2005",
        ),
        (
            "wrong_result_arity.yom",
            "import std.convert\nimport std.result\n\n\
             fn main():\n    \
             print(result.is_ok(convert.parse_int(\"1\"), convert.parse_int(\"2\")))\n",
            "E2010",
        ),
    ];
    for (name, source, code) in cases {
        let path = temp.write(name, source);
        let analysis = analyze_path(&path);
        assert!(!analysis.internal, "{name}: {:?}", analysis.diagnostics);
        let codes: Vec<String> = analysis
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code.as_str().to_owned())
            .collect();
        assert!(
            codes.iter().any(|found| found == code),
            "{name}: expected {code}, got {codes:?}"
        );
        assert!(analysis.verified.is_none(), "{name}: no verified MIR");
    }

    // A consumed `Option[string]` cannot be used again: the
    // second `take` inspection of the moved binding is an
    // ownership error in the ordinary checker.
    let path = temp.write(
        "moved_string_option.yom",
        "import std.option\n\n\
         fn main():\n    \
         var value = option.some_string(\"x\")\n    \
         print(option.is_some_string(move value))\n    \
         print(option.is_some_string(move value))\n",
    );
    let analysis = analyze_path(&path);
    assert!(!analysis.internal, "{:?}", analysis.diagnostics);
    assert!(
        analysis
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.severity == Severity::Error),
        "expected an ownership error, got {:?}",
        analysis.diagnostics
    );
    assert!(analysis.verified.is_none());
}
