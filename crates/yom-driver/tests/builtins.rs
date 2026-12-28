//! P3.25 driver tests: built-in type names are protected (`E2023`
//! for every primitive struct/enum declaration), user declarations
//! hiding built-in functions warn once (`W2001`) and keep their user
//! meaning on both backends, and warnings never block artifacts,
//! never suppress later errors, and never dispatch by spelling.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use yom_diagnostics::Severity;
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
use yom_types::{Primitive, check_module};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("fixtures")
        .join("phase-3")
        .join("builtins")
}

fn fixture(name: &str) -> PathBuf {
    fixtures_dir().join(name)
}

fn fixture_text(name: &str) -> String {
    fs::read_to_string(fixture(name)).expect("fixture readable")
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
            "yom-builtins-{label}-{}-{counter}",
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

fn verified_module(source: &str) -> VerifiedMir {
    let mut sources = SourceMap::new();
    let id = sources.add_file("builtins.yom", source);
    let file = sources.file(id).expect("file").clone();
    let lexed = lex(&file);
    assert!(lexed.diagnostics.is_empty(), "{:?}", lexed.diagnostics);
    let parsed = parse(&lexed.tokens);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let resolved = resolve_module(&parsed.module);
    assert!(!resolved.has_errors(), "{:?}", resolved.diagnostics);
    let checked = check_module(&parsed.module, &resolved.resolution);
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    let hir = lower_hir(&parsed.module, &resolved.resolution, &checked.info).expect("HIR lowers");
    let mir = lower_module(&hir).expect("MIR lowers");
    let ownership = validate_module(&mir);
    assert!(ownership.is_empty(), "ownership: {ownership:?}");
    verify_module(&mir).expect("MIR verifies")
}

fn span_text<'a>(source: &'a str, diagnostic: &yom_diagnostics::Diagnostic) -> &'a str {
    let span = diagnostic.span.expect("diagnostic span");
    &source[span.start()..span.end()]
}

/// Runs `source` on the interpreter and as a native binary built
/// through the driver, asserting identical stdout and exit code 0.
fn run_both_backends(label: &str, source: &str, expected_stdout: &str) {
    let temp = TempDir::new(label);
    let path = temp.write("program.yom", source);
    let verified = verified_module(source);
    let interpreted: ExecutionResult = Interpreter::new().run_main(&verified);
    assert_eq!(
        interpreted.outcome,
        ExecutionOutcome::Exited { code: 0 },
        "{label}: interpreter outcome"
    );
    assert_eq!(
        interpreted.stdout, expected_stdout,
        "{label}: interpreter stdout"
    );

    let executable = temp.join(&executable_name("program-bin"));
    let outcome = build_file(&path, &executable);
    assert!(
        !outcome.has_errors(),
        "{label}: build failed: {:?}",
        outcome.diagnostics
    );
    assert!(
        outcome.artifact.is_some(),
        "{label}: artifact on warning-only build"
    );
    let native = Command::new(&executable).output().expect("binary runs");
    assert_eq!(native.status.code(), Some(0), "{label}: native exit");
    assert_eq!(
        String::from_utf8_lossy(&native.stdout),
        expected_stdout,
        "{label}: native stdout"
    );
}

/// Asserts (code, severity, span text) triples for a check outcome.
fn assert_diagnostics(
    label: &str,
    source: &str,
    diagnostics: &[yom_diagnostics::Diagnostic],
    expected: &[(&str, Severity, &str)],
) {
    let actual: Vec<(String, Severity, String)> = diagnostics
        .iter()
        .map(|diagnostic| {
            (
                diagnostic.code.as_str().to_owned(),
                diagnostic.severity,
                span_text(source, diagnostic).to_owned(),
            )
        })
        .collect();
    let expected: Vec<(String, Severity, String)> = expected
        .iter()
        .map(|(code, severity, span)| (code.to_string(), *severity, span.to_string()))
        .collect();
    assert_eq!(actual, expected, "{label}");
}

#[test]
fn match_binding_shadows_builtin_only_inside_its_arm() {
    let source = "enum Amount:
    Value(int)
    Empty

fn main():
    match Amount.Value(7):
        case Amount.Value(len):
            print(len + len)
        case Amount.Empty:
            print(len([1]))
    print(len([1, 2]))
";
    let temp = TempDir::new("match-shadow");
    let checked = check_file(&temp.write("match.yom", source));
    assert_diagnostics(
        "match-shadow",
        source,
        &checked.diagnostics,
        &[("W2001", Severity::Warning, "len")],
    );
    run_both_backends("match-shadow", source, "14\n2\n");
}

fn assert_no_artifact(label: &str, path: &std::path::Path, temp: &TempDir) {
    let executable = temp.join(&executable_name("program-bin"));
    let outcome = build_file(path, &executable);
    assert!(outcome.has_errors(), "{label}: build must fail");
    assert!(outcome.artifact.is_none(), "{label}: no artifact on error");
    assert!(!executable.exists(), "{label}: no executable file on error");
}

#[test]
fn shadow_print_fixture_warns_once_and_runs_on_both_backends() {
    let source = fixture_text("valid_shadow_print.yom");
    let outcome = check_file(&fixture("valid_shadow_print.yom"));
    assert!(!outcome.has_errors(), "{:?}", outcome.diagnostics);
    assert_diagnostics(
        "shadow-print",
        &source,
        &outcome.diagnostics,
        &[("W2001", Severity::Warning, "print")],
    );
    assert!(
        outcome.diagnostics[0].message.contains("consider renaming"),
        "{}",
        outcome.diagnostics[0].message
    );
    run_both_backends("shadow-print", &source, "");
}

#[test]
fn local_len_warns_once_and_fallback_works_outside_the_scope() {
    let source = fixture_text("valid_shadow_local.yom");
    let outcome = check_file(&fixture("valid_shadow_local.yom"));
    assert!(!outcome.has_errors(), "{:?}", outcome.diagnostics);
    assert_diagnostics(
        "shadow-local",
        &source,
        &outcome.diagnostics,
        &[("W2001", Severity::Warning, "len")],
    );
    run_both_backends("shadow-local", &source, "");
}

#[test]
fn members_and_primitive_named_values_do_not_warn() {
    let source = fixture_text("valid_members.yom");
    let outcome = check_file(&fixture("valid_members.yom"));
    assert!(
        outcome.diagnostics.is_empty(),
        "field `int`, method `len` and local `int` must not warn: {:?}",
        outcome.diagnostics
    );
    run_both_backends("members", &source, "");
}

#[test]
fn parameter_clone_and_local_to_string_warn_at_declarations() {
    let source = fixture_text("valid_shadow_param_local.yom");
    let outcome = check_file(&fixture("valid_shadow_param_local.yom"));
    assert!(!outcome.has_errors(), "{:?}", outcome.diagnostics);
    assert_diagnostics(
        "shadow-param-local",
        &source,
        &outcome.diagnostics,
        &[
            ("W2001", Severity::Warning, "clone"),
            ("W2001", Severity::Warning, "to_string"),
            ("W2001", Severity::Warning, "to_string"),
        ],
    );
    run_both_backends("shadow-param-local", &source, "42\nx\n");
}

#[test]
fn every_primitive_struct_and_enum_name_is_e2023_with_no_artifact() {
    for primitive in Primitive::ALL {
        let name = primitive.name();
        for (kind, source) in [
            (
                "struct",
                format!("struct {name}:\n    value: int\nfn main():\n    let x = 1\n"),
            ),
            (
                "enum",
                format!("enum {name}:\n    Empty\nfn main():\n    let x = 1\n"),
            ),
        ] {
            let label = format!("{kind}-{name}");
            let temp = TempDir::new(&label.replace('/', "-"));
            let path = temp.write("program.yom", &source);
            let outcome = check_file(&path);
            assert!(outcome.has_errors(), "{label}: {:?}", outcome.diagnostics);
            assert!(!outcome.internal, "{label}: must be a user diagnostic");
            assert_diagnostics(
                &label,
                &source,
                &outcome.diagnostics,
                &[("E2023", Severity::Error, name)],
            );
            assert_no_artifact(&label, &path, &temp);
        }
    }
}

#[test]
fn primitive_fixtures_are_e2023() {
    for (name, span) in [
        ("invalid_primitive_struct.yom", "int"),
        ("invalid_primitive_enum.yom", "string"),
    ] {
        let source = fixture_text(name);
        let temp = TempDir::new(name);
        let path = temp.write("program.yom", &source);
        let outcome = check_file(&path);
        assert_diagnostics(
            name,
            &source,
            &outcome.diagnostics,
            &[("E2023", Severity::Error, span)],
        );
        assert_no_artifact(name, &path, &temp);
    }
}

#[test]
fn duplicate_user_print_warns_once_then_errors_without_artifact() {
    let source = fixture_text("invalid_duplicate_print.yom");
    let temp = TempDir::new("duplicate-print");
    let path = temp.write("program.yom", &source);
    let outcome = check_file(&path);
    assert_diagnostics(
        "duplicate-print",
        &source,
        &outcome.diagnostics,
        &[
            ("W2001", Severity::Warning, "print"),
            ("E2003", Severity::Error, "print"),
        ],
    );
    assert_no_artifact("duplicate-print", &path, &temp);
}

#[test]
fn calling_the_shadowed_integer_warns_and_errors_without_artifact() {
    let source = fixture_text("invalid_local_len_call.yom");
    let temp = TempDir::new("local-len-call");
    let path = temp.write("program.yom", &source);
    let outcome = check_file(&path);
    assert_diagnostics(
        "local-len-call",
        &source,
        &outcome.diagnostics,
        &[
            ("W2001", Severity::Warning, "len"),
            ("E2010", Severity::Error, "len"),
        ],
    );
    assert_no_artifact("local-len-call", &path, &temp);
}

#[test]
fn shadowed_print_still_fails_contract_purity_without_artifact() {
    let source = fixture_text("invalid_shadow_print_contract.yom");
    let temp = TempDir::new("shadow-print-contract");
    let path = temp.write("program.yom", &source);
    let outcome = check_file(&path);
    assert_diagnostics(
        "shadow-print-contract",
        &source,
        &outcome.diagnostics,
        &[
            ("W2001", Severity::Warning, "print"),
            ("E2013", Severity::Error, "print(x)"),
        ],
    );
    assert_no_artifact("shadow-print-contract", &path, &temp);
}

#[test]
fn warning_only_build_keeps_the_warning_and_produces_an_artifact() {
    let temp = TempDir::new("warning-artifact");
    let executable = temp.join(&executable_name("program-bin"));
    let outcome = build_file(&fixture("valid_shadow_print.yom"), &executable);
    assert!(!outcome.has_errors(), "{:?}", outcome.diagnostics);
    assert_eq!(outcome.diagnostics.len(), 1);
    assert_eq!(outcome.diagnostics[0].code.as_str(), "W2001");
    assert_eq!(outcome.diagnostics[0].severity, Severity::Warning);
    assert!(outcome.artifact.is_some());
    assert!(executable.exists());
}
