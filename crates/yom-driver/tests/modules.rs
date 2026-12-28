//! Bundled-import driver tests (ADR-015, P3.26): the ADR example and
//! controls run identically through check/build/run/test, native
//! output is exact, and every negative fixture reports its stable code
//! and span with no artifact.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use yom_diagnostics::{Diagnostic, Severity};
use yom_driver::{build_file, check_file, test_file};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("fixtures")
        .join("phase-3")
        .join("modules")
}

fn fixture(name: &str) -> PathBuf {
    fixtures_dir().join(name)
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
            "yom-driver-modules-{label}-{}-{counter}",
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

fn span_text<'a>(source: &'a str, diagnostic: &Diagnostic) -> &'a str {
    let span = diagnostic.span.expect("diagnostic span");
    &source[span.start()..span.end()]
}

#[test]
fn adr_example_checks_with_separate_source_identities() {
    let outcome = check_file(&fixture("valid.yom"));
    assert!(!outcome.has_errors(), "{:?}", outcome.diagnostics);
    assert!(!outcome.internal);
    assert_eq!(outcome.sources.len(), 2, "entry plus one bundled source");
    assert_eq!(outcome.sources.files()[1].name(), "std/math.yom");
    assert_ne!(
        outcome.sources.files()[0].id(),
        outcome.sources.files()[1].id()
    );
    assert!(
        outcome.sources.files()[0].name().ends_with("valid.yom"),
        "{}",
        outcome.sources.files()[0].name()
    );
}

#[test]
fn adr_example_native_output_is_exact() {
    assert_eq!(run_native("valid", &fixture("valid.yom")), "3\n-2\n");
}

#[test]
fn equal_and_extreme_int_limits_are_exact() {
    assert_eq!(
        run_native("extremes", &fixture("valid_extremes.yom")),
        "5\n5\n-9223372036854775808\n9223372036854775807\n\
         -9223372036854775808\n9223372036854775807\n"
    );
}

#[test]
fn controls_run_natively_with_exact_output() {
    // User `min` and `math.min` coexist by resolved identity.
    assert_eq!(
        run_native("user-min", &fixture("user_min.yom")),
        "999\n3\n7\n"
    );
    // A local and a parameter named `math` shadow the qualifier only
    // inside their scopes.
    assert_eq!(
        run_native("shadow", &fixture("shadow_receiver.yom")),
        "42\n42\n3\n"
    );
    // Arguments evaluate left to right exactly once, and a forward
    // helper may call the bundled module.
    assert_eq!(
        run_native("forward", &fixture("forward_and_eval_order.yom")),
        "1\n2\n1\n4\n"
    );
}

#[test]
fn bundled_tests_run_through_the_driver_test_runner() {
    let outcome = test_file(&fixture("test_runner.yom"), None);
    assert!(!outcome.has_errors(), "{:?}", outcome.diagnostics);
    let report = outcome.report.expect("report");
    assert_eq!(report.passed, 2);
    assert_eq!(report.failed, 0);
    assert!(report.all_passed());
}

#[test]
fn warning_shadow_propagates_without_failing() {
    let path = fixture("warning_shadow.yom");
    let outcome = check_file(&path);
    assert!(!outcome.has_errors(), "{:?}", outcome.diagnostics);
    assert_eq!(outcome.diagnostics.len(), 1);
    assert_eq!(outcome.diagnostics[0].code.as_str(), "W2001");
    assert_eq!(outcome.diagnostics[0].severity, Severity::Warning);
    assert_eq!(run_native("warning", &path), "8\n");
}

#[test]
fn negative_fixtures_report_exact_code_span_and_no_artifact() {
    // (fixture, expected code, exact span text)
    let cases: [(&str, &str, &str); 12] = [
        ("missing_module.yom", "E2024", "import std.unknown"),
        ("unsupported_path.yom", "E2024", "import app.tools"),
        ("missing_export.yom", "E2024", "nope"),
        ("private_export.yom", "E2024", "less"),
        ("duplicate_import.yom", "E2003", "math"),
        ("collision_fn.yom", "E2003", "math"),
        ("collision_fn_before_import.yom", "E2003", "math"),
        ("collision_struct.yom", "E2003", "math"),
        ("bare_qualifier.yom", "E2010", "math"),
        ("module_call.yom", "E2010", "math"),
        ("unqualified_absent.yom", "E2002", "min"),
        ("wrong_arg_type.yom", "E2005", "\"a\""),
    ];
    for (name, code, expected_text) in cases {
        let path = fixture(name);
        let source = fs::read_to_string(&path).expect("fixture source");
        let outcome = check_file(&path);
        assert!(outcome.has_errors(), "{name}: expected an error");
        assert!(!outcome.internal, "{name}: must not be internal");
        assert_eq!(
            outcome.diagnostics.len(),
            1,
            "{name}: {:?}",
            outcome.diagnostics
        );
        let diagnostic = &outcome.diagnostics[0];
        assert_eq!(diagnostic.code.as_str(), code, "{name}");
        assert_eq!(diagnostic.severity, Severity::Error, "{name}");
        assert_eq!(span_text(&source, diagnostic), expected_text, "{name}");
        // The span lives in the entry file (source index 0), never the
        // bundled file.
        assert_eq!(diagnostic.span.expect("span").file().index(), 0, "{name}");

        let temp = TempDir::new("negative");
        let artifact = temp.join(&executable_name("program"));
        let built = build_file(&path, &artifact);
        assert!(built.has_errors(), "{name}: build must fail");
        assert_eq!(built.artifact, None, "{name}");
        assert!(!artifact.exists(), "{name}: no artifact may be produced");
    }
}

#[test]
fn duplicate_import_span_is_the_second_qualifier() {
    let path = fixture("duplicate_import.yom");
    let source = fs::read_to_string(&path).expect("fixture source");
    let outcome = check_file(&path);
    let span = outcome.diagnostics[0].span.expect("span");
    let first_at = source.find("import std.math").expect("first import");
    let first_end = first_at + "import std.math".len();
    assert!(
        span.start() >= first_end,
        "second qualifier at {span}, source {source:?}"
    );
}

#[test]
fn wrong_count_and_contract_call_fixtures() {
    for (name, code) in [
        ("wrong_arg_count.yom", "E2010"),
        ("contract_call.yom", "E2013"),
    ] {
        let outcome = check_file(&fixture(name));
        assert!(outcome.has_errors(), "{name}: {:?}", outcome.diagnostics);
        let codes: Vec<String> = outcome
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code.as_str().to_owned())
            .collect();
        assert_eq!(codes, [code], "{name}");
    }
    // The contract diagnostic points at the whole qualified call.
    let path = fixture("contract_call.yom");
    let source = fs::read_to_string(&path).expect("fixture source");
    let outcome = check_file(&path);
    assert_eq!(
        span_text(&source, &outcome.diagnostics[0]),
        "math.min(x, 0)"
    );
}
