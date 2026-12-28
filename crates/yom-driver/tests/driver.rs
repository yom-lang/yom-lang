//! Driver integration tests: check/build/run/link and the built-in test runner.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use yom_diagnostics::DiagnosticCode;
use yom_driver::{BuildOutcome, build_file, check_file, test_file};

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

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "yom-driver-{label}-{}-{counter}",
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

/// Names a built executable for spawning in tests: Windows
/// `CreateProcess` requires an `.exe` extension, so spawned outputs
/// always carry the host executable suffix.
fn executable_name(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    }
}

fn write_source(dir: &TempDir, name: &str, source: &str) -> PathBuf {
    let path = dir.join(name);
    fs::write(&path, source).expect("source writes");
    path
}

fn diagnostic_codes(diagnostics: &[yom_diagnostics::Diagnostic]) -> Vec<String> {
    diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str().to_owned())
        .collect()
}

fn nested_while_source(depth: usize) -> String {
    let mut source = String::from("fn main():\n");
    for level in 0..depth {
        source.push_str(&" ".repeat((level + 1) * 4));
        source.push_str("while true:\n");
    }
    source.push_str(&" ".repeat((depth + 1) * 4));
    source.push_str("break\n");
    source
}

fn diamond_source(up_to: usize) -> String {
    let mut source = String::from("struct D0:\n    v: int = 1\n");
    for index in 1..=up_to {
        source.push_str(&format!(
            "struct D{index}:\n    v: int = D{} {{}}.v + D{} {{}}.v\n",
            index - 1,
            index - 1
        ));
    }
    source.push_str(&format!(
        "fn main():\n    let top = D{up_to} {{}}\n    print(top.v)\n"
    ));
    source
}

fn deep_chain_predicate_source(count: usize) -> String {
    let mut source = String::new();
    for index in 0..count {
        source.push_str(&format!("struct S{index}:\n"));
        if index + 1 < count {
            source.push_str(&format!("    x: int = S{} {{}}.x\n", index + 1));
        } else {
            source.push_str("    x: int = 0\n");
        }
    }
    source.push_str("fn check() -> bool:\n    requires S0 {}.x == 0\n    return true\n");
    source.push_str("fn main():\n    print(1)\n");
    source
}

fn nested_array_type_source(depth: usize) -> String {
    let mut ty = String::from("int");
    for _ in 0..depth {
        ty = format!("[{ty}; 1]");
    }
    format!("fn main():\n    var xs: {ty}\n")
}

fn assert_output_alias_rejected(outcome: &BuildOutcome) {
    assert!(outcome.has_errors());
    assert!(!outcome.internal);
    assert!(outcome.artifact.is_none());
    assert_eq!(outcome.diagnostics.len(), 1);
    assert_eq!(
        outcome.diagnostics[0].code,
        DiagnosticCode::OUTPUT_ALIASES_SOURCE
    );
    let message = &outcome.diagnostics[0].message;
    assert!(message.contains("source"), "{message}");
    assert!(!message.contains("internal compiler error"), "{message}");
}

#[test]
fn valid_fixtures_check_cleanly() {
    for relative in [
        "valid/arith_control.yom",
        "valid/factorial.yom",
        "valid/hello.yom",
        "valid/print_builtins.yom",
        "valid/tests.yom",
    ] {
        let outcome = check_file(&fixture(relative));
        assert!(
            !outcome.has_errors(),
            "{relative} should check cleanly: {:?}",
            outcome.diagnostics
        );
        assert!(!outcome.internal);
    }
    for relative in ["invalid/div_zero.yom", "invalid/overflow_runtime.yom"] {
        let outcome = check_file(&fixture(relative));
        assert!(
            !outcome.has_errors(),
            "{relative} is type-correct: {:?}",
            outcome.diagnostics
        );
    }
}

#[test]
fn invalid_fixtures_report_expected_stage_codes() {
    let expectations = [
        ("invalid/type_mismatch.yom", DiagnosticCode::TYPE_MISMATCH),
        (
            "invalid/immutable_assign.yom",
            DiagnosticCode::IMMUTABLE_ASSIGNMENT,
        ),
        ("invalid/undefined_name.yom", DiagnosticCode::UNDEFINED_NAME),
        ("invalid/duplicate_name.yom", DiagnosticCode::DUPLICATE_NAME),
        (
            "invalid/overflow_literal.yom",
            DiagnosticCode::LITERAL_OUT_OF_RANGE,
        ),
        ("invalid/missing_return.yom", DiagnosticCode::MISSING_RETURN),
        (
            "invalid/member_index.yom",
            DiagnosticCode::INVALID_OPERATION,
        ),
    ];
    for (relative, code) in expectations {
        let outcome = check_file(&fixture(relative));
        assert!(outcome.has_errors(), "{relative} must fail");
        let codes = diagnostic_codes(&outcome.diagnostics);
        assert!(
            codes.contains(&code.as_str().to_owned()),
            "{relative} expected {} in {codes:?}",
            code.as_str()
        );
        assert!(!outcome.internal);
    }
}

#[test]
fn source_loading_errors_are_spanless_user_diagnostics() {
    let outcome = check_file(Path::new("definitely-missing-yom-file.yom"));
    assert!(outcome.has_errors());
    assert!(!outcome.internal);
    assert_eq!(
        outcome.diagnostics[0].code,
        DiagnosticCode::SOURCE_NOT_FOUND
    );
    assert!(outcome.diagnostics[0].span.is_none());
}

#[test]
fn deeply_nested_source_reports_nesting_limit_without_crashing() {
    let temp = TempDir::new("deep");
    let source = write_source(
        &temp,
        "deep.yom",
        &format!(
            "fn main():\n    let x = {}1{}\n",
            "(".repeat(1000),
            ")".repeat(1000)
        ),
    );
    let outcome = check_file(&source);
    assert!(outcome.has_errors());
    assert!(!outcome.internal);
    assert_eq!(
        outcome.diagnostics[0].code,
        DiagnosticCode::NESTING_TOO_DEEP
    );
    let message = &outcome.diagnostics[0].message;
    assert!(message.contains("nesting"), "{message}");
}

#[test]
fn deeply_nested_loops_check_at_100_and_report_e1108_at_150() {
    let temp = TempDir::new("deep-loops");

    let source = write_source(&temp, "deep100.yom", &nested_while_source(100));
    let outcome = check_file(&source);
    assert!(
        !outcome.has_errors(),
        "100 nested while blocks should check cleanly: {:?}",
        outcome.diagnostics
    );
    assert!(!outcome.internal);

    let source = write_source(&temp, "deep150.yom", &nested_while_source(150));
    let outcome = check_file(&source);
    assert!(outcome.has_errors());
    assert!(!outcome.internal);
    assert_eq!(
        diagnostic_codes(&outcome.diagnostics),
        vec![DiagnosticCode::NESTING_TOO_DEEP.as_str().to_owned()]
    );
    let message = &outcome.diagnostics[0].message;
    assert!(message.contains("block nesting"), "{message}");
}

#[test]
fn cyclic_field_default_reports_user_e2017_before_lowering() {
    let temp = TempDir::new("cyclic-default");
    let expected = concat!(
        "struct S:\n",
        "    x: int = S {}.x\n",
        "fn main():\n",
        "    let s = S {}\n",
    );
    let source = write_source(&temp, "cyclic.yom", expected);
    let outcome = check_file(&source);
    assert!(outcome.has_errors());
    assert!(!outcome.internal);
    assert_eq!(
        diagnostic_codes(&outcome.diagnostics),
        vec![DiagnosticCode::STRUCT_ERROR.as_str().to_owned()]
    );
    let diagnostic = &outcome.diagnostics[0];
    assert!(
        diagnostic.message.contains("cyclic field default"),
        "{}",
        diagnostic.message
    );
    let span = diagnostic.span.expect("cycle span");
    assert_eq!(&expected[span.start()..span.end()], "S {}");
}

#[test]
fn diamond_defaults_are_bounded_by_the_module_budget() {
    let temp = TempDir::new("diamond");

    let source = write_source(&temp, "small.yom", &diamond_source(3));
    let outcome = check_file(&source);
    assert!(
        !outcome.has_errors(),
        "small diamond should check cleanly: {:?}",
        outcome.diagnostics
    );
    assert!(!outcome.internal);

    // Each level doubles the expanded default size; by level 30 the
    // module budget is exceeded (while the expanded path is still
    // within its own limit), so the driver reports `E2017` and stops
    // before lowering.
    let expected = diamond_source(30);
    let source = write_source(&temp, "large.yom", &expected);
    let outcome = check_file(&source);
    assert!(outcome.has_errors());
    assert!(!outcome.internal);
    assert_eq!(
        diagnostic_codes(&outcome.diagnostics),
        vec![DiagnosticCode::STRUCT_ERROR.as_str().to_owned()]
    );
    let diagnostic = &outcome.diagnostics[0];
    assert!(
        diagnostic.message.contains("module budget"),
        "{}",
        diagnostic.message
    );
    let span = diagnostic.span.expect("budget span");
    assert_eq!(&expected[span.start()..span.end()], "D13 {}");
}

#[test]
fn deep_chain_in_predicate_is_rejected_before_purity_recursion() {
    let temp = TempDir::new("deep-predicate");
    let expected = deep_chain_predicate_source(5000);
    let source = write_source(&temp, "deep-predicate.yom", &expected);
    let outcome = check_file(&source);
    assert!(outcome.has_errors());
    assert!(!outcome.internal);
    assert_eq!(
        diagnostic_codes(&outcome.diagnostics),
        vec![DiagnosticCode::STRUCT_ERROR.as_str().to_owned()]
    );
    let diagnostic = &outcome.diagnostics[0];
    assert!(
        diagnostic.message.contains("depth"),
        "{}",
        diagnostic.message
    );
    let span = diagnostic.span.expect("depth span");
    assert_eq!(&expected[span.start()..span.end()], "S1 {}");
}

#[test]
fn nested_array_types_at_the_driver_boundary() {
    let temp = TempDir::new("deep-array-type");

    // 128 wrappers pass the parser limit; the type checker then rejects
    // nested array element types with its usual `E2006`.
    let source = write_source(&temp, "deep128.yom", &nested_array_type_source(128));
    let outcome = check_file(&source);
    assert!(outcome.has_errors());
    assert!(!outcome.internal);
    assert_eq!(
        diagnostic_codes(&outcome.diagnostics),
        vec![DiagnosticCode::UNKNOWN_TYPE.as_str().to_owned()]
    );
    assert!(
        outcome.diagnostics[0]
            .message
            .contains("array element type"),
        "{}",
        outcome.diagnostics[0].message
    );

    let source = write_source(&temp, "deep129.yom", &nested_array_type_source(129));
    let outcome = check_file(&source);
    assert!(outcome.has_errors());
    assert!(!outcome.internal);
    assert_eq!(
        diagnostic_codes(&outcome.diagnostics),
        vec![DiagnosticCode::NESTING_TOO_DEEP.as_str().to_owned()]
    );
    assert!(
        outcome.diagnostics[0]
            .message
            .contains("array type nesting"),
        "{}",
        outcome.diagnostics[0].message
    );
}

#[test]
fn syntax_errors_stop_before_semantic_stages() {
    let temp = TempDir::new("syntax");
    let source = write_source(&temp, "bad.yom", "fn main():\n    let x = 1 +\n");
    let outcome = check_file(&source);
    assert!(outcome.has_errors());
    assert!(!outcome.internal);
    assert!(
        outcome
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::EXPECTED_EXPRESSION)
    );
}

#[test]
fn builds_and_executes_hello_with_runtime_output() {
    let temp = TempDir::new("hello");
    let output = temp.join("nested").join(executable_name("hello-bin"));
    let outcome = build_file(&fixture("valid/hello.yom"), &output);
    assert!(
        !outcome.has_errors(),
        "build failed: {:?}",
        outcome.diagnostics
    );
    assert!(!outcome.internal);
    assert_eq!(outcome.artifact.as_deref(), Some(output.as_path()));
    assert!(output.is_file());

    let run = Command::new(&output).output().expect("run hello binary");
    assert!(run.status.success());
    assert_eq!(String::from_utf8_lossy(&run.stdout), "Yom\nYom\nYom\n");
    assert!(run.stderr.is_empty());
}

#[test]
fn builds_and_executes_factorial_and_print_builtins() {
    let temp = TempDir::new("factorial");
    let output = temp.join(&executable_name("factorial"));
    let outcome = build_file(&fixture("valid/factorial.yom"), &output);
    assert!(
        !outcome.has_errors(),
        "build failed: {:?}",
        outcome.diagnostics
    );
    let run = Command::new(&output).output().expect("run factorial");
    assert!(run.status.success());
    assert_eq!(String::from_utf8_lossy(&run.stdout), "120\n");

    let output = temp.join(&executable_name("print-builtins"));
    let outcome = build_file(&fixture("valid/print_builtins.yom"), &output);
    assert!(
        !outcome.has_errors(),
        "build failed: {:?}",
        outcome.diagnostics
    );
    let run = Command::new(&output).output().expect("run print fixture");
    assert!(run.status.success());
    assert_eq!(
        String::from_utf8_lossy(&run.stdout),
        "text\ntrue\nfalse\n42\n-7\n-128\n18446744073709551615\n1.5\n"
    );
}

#[test]
fn builds_and_runs_control_flow_program() {
    let temp = TempDir::new("control");
    let output = temp.join(&executable_name("control"));
    let outcome = build_file(&fixture("valid/arith_control.yom"), &output);
    assert!(
        !outcome.has_errors(),
        "build failed: {:?}",
        outcome.diagnostics
    );
    let run = Command::new(&output).output().expect("run control binary");
    assert!(run.status.success());
    assert!(run.stdout.is_empty());
}

#[test]
fn native_main_exit_code_is_preserved() {
    let temp = TempDir::new("exit");
    let source = write_source(&temp, "exit.yom", "fn main() -> int:\n    return 7\n");
    let output = temp.join(&executable_name("exit"));
    let outcome = build_file(&source, &output);
    assert!(!outcome.has_errors(), "{:?}", outcome.diagnostics);
    let status = Command::new(&output).status().expect("run exit binary");
    assert_eq!(status.code(), Some(7));
}

#[test]
fn build_without_main_reports_missing_entry_point_as_user_error() {
    let temp = TempDir::new("missing-main");
    let source = write_source(&temp, "library.yom", "fn helper() -> int:\n    return 1\n");
    let checked = check_file(&source);
    assert!(
        !checked.has_errors(),
        "check accepts modules without main: {:?}",
        checked.diagnostics
    );
    assert!(!checked.internal);

    let output = temp.join("should-not-exist");
    let outcome = build_file(&source, &output);
    assert!(outcome.has_errors());
    assert!(!outcome.internal);
    assert!(outcome.artifact.is_none());
    assert!(!output.exists());
    assert_eq!(outcome.diagnostics.len(), 1);
    assert_eq!(
        outcome.diagnostics[0].code,
        DiagnosticCode::MISSING_ENTRY_POINT
    );
    let message = &outcome.diagnostics[0].message;
    assert!(message.contains("missing entry point"), "{message}");
    assert!(message.contains("`main`"), "{message}");
    assert!(!message.contains("internal compiler error"), "{message}");
}

#[test]
fn failed_compilation_does_not_create_output() {
    let temp = TempDir::new("failed");
    let output = temp.join("should-not-exist");
    let outcome = build_file(&fixture("invalid/type_mismatch.yom"), &output);
    assert!(outcome.has_errors());
    assert!(!outcome.internal);
    assert!(outcome.artifact.is_none());
    assert!(!output.exists());
}

#[test]
fn build_rejects_output_aliasing_source_and_preserves_source() {
    let temp = TempDir::new("alias-source");
    let expected = "fn main():\n    print(1)\n";
    let source = write_source(&temp, "sample.yom", expected);

    let outcome = build_file(&source, &source);
    assert_output_alias_rejected(&outcome);
    assert_eq!(
        fs::read_to_string(&source).expect("source remains"),
        expected
    );

    let dot_alias = PathBuf::from(format!("{}/./sample.yom", temp.path.display()));
    let outcome = build_file(&source, &dot_alias);
    assert_output_alias_rejected(&outcome);
    assert_eq!(
        fs::read_to_string(&source).expect("source remains"),
        expected
    );

    let missing_alias = temp.path.join("missing").join("..").join("sample.yom");
    let outcome = build_file(&source, &missing_alias);
    assert_output_alias_rejected(&outcome);
    assert!(!temp.path.join("missing").exists());
    assert_eq!(
        fs::read_to_string(&source).expect("source remains"),
        expected
    );

    let hard_link = temp.join("hardlink.yom");
    fs::hard_link(&source, &hard_link).expect("hard link creates");
    let outcome = build_file(&source, &hard_link);
    assert_output_alias_rejected(&outcome);
    assert_eq!(
        fs::read_to_string(&source).expect("source remains"),
        expected
    );
    assert_eq!(
        fs::read_to_string(&hard_link).expect("hard link remains"),
        expected
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;

        let source_metadata = fs::metadata(&source).expect("source metadata");
        let link_metadata = fs::metadata(&hard_link).expect("link metadata");
        assert_eq!(source_metadata.ino(), link_metadata.ino());
        assert_eq!(source_metadata.nlink(), 2);
    }

    let missing_hard_link = temp.path.join("missing").join("..").join("hardlink.yom");
    let outcome = build_file(&source, &missing_hard_link);
    assert_output_alias_rejected(&outcome);
    assert!(!temp.path.join("missing").exists());
    assert_eq!(
        fs::read_to_string(&hard_link).expect("hard link remains"),
        expected
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;

        let symlink_path = temp.join("symlink.yom");
        symlink(&source, &symlink_path).expect("symlink creates");
        let outcome = build_file(&source, &symlink_path);
        assert_output_alias_rejected(&outcome);
        assert_eq!(
            fs::read_to_string(&source).expect("source remains"),
            expected
        );
        assert!(
            fs::symlink_metadata(&symlink_path)
                .expect("symlink metadata")
                .file_type()
                .is_symlink()
        );

        let missing_symlink_alias = temp.path.join("missing").join("..").join("symlink.yom");
        let outcome = build_file(&source, &missing_symlink_alias);
        assert_output_alias_rejected(&outcome);
        assert!(!temp.path.join("missing").exists());

        let nested_dir = temp.join("nested").join("deep");
        fs::create_dir_all(&nested_dir).expect("nested dir creates");
        let dir_link = temp.join("link-dir");
        symlink(&nested_dir, &dir_link).expect("directory symlink creates");
        let via_link_parent = temp
            .path
            .join("missing")
            .join("..")
            .join("link-dir")
            .join("..")
            .join("sample.yom");
        let outcome = build_file(&source, &via_link_parent);
        assert!(!outcome.has_errors(), "{:?}", outcome.diagnostics);
        assert!(!outcome.internal);
        assert!(temp.join("nested").join("sample.yom").is_file());
        let run = Command::new(temp.join("nested").join("sample.yom"))
            .output()
            .expect("run binary");
        assert!(run.status.success());
        assert_eq!(String::from_utf8_lossy(&run.stdout), "1\n");
        assert_eq!(
            fs::read_to_string(&source).expect("source remains"),
            expected
        );
    }
}

#[test]
#[cfg(unix)]
fn build_rejects_prospective_symlink_alias_through_missing_parent() {
    use std::os::unix::fs::symlink;

    let temp = TempDir::new("symlink-missing-parent");
    let expected = "fn main():\n    print(1)\n";
    let source = write_source(&temp, "sample.yom", expected);
    let alias = temp.join("alias.yom");
    let link_target = PathBuf::from("missing").join("..").join("sample.yom");
    symlink(&link_target, &alias).expect("symlink creates");

    let output = temp.path.join("missing").join("..").join("alias.yom");
    let outcome = build_file(&source, &output);
    assert_output_alias_rejected(&outcome);
    assert!(!temp.path.join("missing").exists());
    assert_eq!(
        fs::read_to_string(&source).expect("source remains"),
        expected
    );
    assert_eq!(
        fs::read_link(&alias).expect("symlink target remains"),
        link_target
    );
    assert!(
        fs::symlink_metadata(&alias)
            .expect("symlink remains")
            .file_type()
            .is_symlink()
    );

    let absolute_source = fs::canonicalize(&source).expect("source canonicalizes");
    let second = temp.join("second.yom");
    symlink(&absolute_source, &second).expect("absolute symlink creates");
    let chained = temp.join("chained.yom");
    symlink(Path::new("second.yom"), &chained).expect("relative symlink creates");
    let chained_output = temp.path.join("missing").join("..").join("chained.yom");
    let outcome = build_file(&source, &chained_output);
    assert_output_alias_rejected(&outcome);
    assert!(!temp.path.join("missing").exists());
    assert_eq!(
        fs::read_to_string(&source).expect("source remains"),
        expected
    );
    assert_eq!(
        fs::read_link(&chained).expect("chain target remains"),
        PathBuf::from("second.yom")
    );
}

#[test]
#[cfg(unix)]
fn build_allows_distinct_symlink_outputs_that_cannot_traverse() {
    use std::os::unix::fs::symlink;

    let temp = TempDir::new("symlink-blocked-output");
    let expected = "fn main():\n    print(1)\n";
    let source = write_source(&temp, "sample.yom", expected);

    let blocker = temp.join("blocker");
    fs::write(&blocker, "not a directory").expect("blocker writes");
    let blocked_alias = temp.join("blocked.yom");
    let blocked_target = PathBuf::from("blocker").join("..").join("sample.yom");
    symlink(&blocked_target, &blocked_alias).expect("blocked symlink creates");
    let outcome = build_file(&source, &blocked_alias);
    assert!(!outcome.has_errors(), "{:?}", outcome.diagnostics);
    assert!(!outcome.internal);
    let run = Command::new(&blocked_alias).output().expect("run binary");
    assert!(run.status.success());
    assert_eq!(String::from_utf8_lossy(&run.stdout), "1\n");
    assert_eq!(
        fs::read_to_string(&source).expect("source remains"),
        expected
    );
    assert_eq!(
        fs::read_to_string(&blocker).expect("blocker remains"),
        "not a directory"
    );

    let missing_alias = temp.join("missing-alias.yom");
    let missing_target = PathBuf::from("othermissing").join("..").join("sample.yom");
    symlink(&missing_target, &missing_alias).expect("missing symlink creates");
    let outcome = build_file(&source, &missing_alias);
    assert!(!outcome.has_errors(), "{:?}", outcome.diagnostics);
    assert!(!outcome.internal);
    let run = Command::new(&missing_alias).output().expect("run binary");
    assert!(run.status.success());
    assert_eq!(String::from_utf8_lossy(&run.stdout), "1\n");
    assert!(!temp.join("othermissing").exists());
    assert_eq!(
        fs::read_to_string(&source).expect("source remains"),
        expected
    );
}

#[test]
#[cfg(unix)]
fn build_allows_distinct_symlink_outputs_with_directory_only_targets() {
    use std::os::unix::fs::symlink;

    let temp = TempDir::new("symlink-directory-only");
    let expected = "fn main():\n    print(1)\n";
    let source = write_source(&temp, "sample.yom", expected);

    for (alias_name, target, missing_name) in [
        (
            "slash-alias.yom",
            PathBuf::from("sample.yom/"),
            "missing-slash",
        ),
        (
            "dot-alias.yom",
            PathBuf::from("sample.yom/."),
            "missing-dot",
        ),
    ] {
        let alias = temp.join(alias_name);
        symlink(&target, &alias).expect("symlink creates");
        let output = temp.path.join(missing_name).join("..").join(alias_name);
        let outcome = build_file(&source, &output);
        assert!(!outcome.has_errors(), "{:?}", outcome.diagnostics);
        assert!(!outcome.internal);
        assert!(alias.is_file());
        let run = Command::new(&alias).output().expect("run binary");
        assert!(run.status.success());
        assert_eq!(String::from_utf8_lossy(&run.stdout), "1\n");
        assert_eq!(
            fs::read_to_string(&source).expect("source remains"),
            expected
        );
    }
}

#[test]
#[cfg(unix)]
fn build_allows_distinct_symlink_output_through_unsearchable_directory() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let temp = TempDir::new("symlink-unsearchable");
    let expected = "fn main():\n    print(1)\n";
    let source = write_source(&temp, "sample.yom", expected);
    let blocked = temp.join("blocked");
    fs::create_dir(&blocked).expect("blocked dir creates");
    let blocked_alias = temp.join("blocked-alias.yom");
    let blocked_target = PathBuf::from("blocked").join("..").join("sample.yom");
    symlink(&blocked_target, &blocked_alias).expect("symlink creates");
    let original_permissions = fs::metadata(&blocked)
        .expect("blocked metadata")
        .permissions();
    fs::set_permissions(&blocked, fs::Permissions::from_mode(0o600))
        .expect("blocked permissions set");
    if fs::metadata(blocked.join("..")).is_ok() {
        fs::set_permissions(&blocked, original_permissions).expect("permissions restore");
        return;
    }

    let output = temp
        .path
        .join("missing-perm")
        .join("..")
        .join("blocked-alias.yom");
    let outcome = build_file(&source, &output);
    fs::set_permissions(&blocked, original_permissions).expect("permissions restore");
    assert!(!outcome.has_errors(), "{:?}", outcome.diagnostics);
    assert!(!outcome.internal);
    let run = Command::new(&blocked_alias).output().expect("run binary");
    assert!(run.status.success());
    assert_eq!(String::from_utf8_lossy(&run.stdout), "1\n");
    assert_eq!(
        fs::read_to_string(&source).expect("source remains"),
        expected
    );
}

#[test]
fn build_preserves_directory_only_output_suffix_as_non_alias_error() {
    let temp = TempDir::new("output-directory-suffix");
    let expected = "fn main():\n    print(1)\n";
    let source = write_source(&temp, "sample.yom", expected);
    let outputs = [
        PathBuf::from(format!(
            "{}/missing-slash-out/../sample.yom/",
            temp.path.display()
        )),
        PathBuf::from(format!(
            "{}/missing-dot-out/../sample.yom/.",
            temp.path.display()
        )),
    ];
    for output in outputs {
        let outcome = build_file(&source, &output);
        assert!(outcome.has_errors());
        // Win32 can normalize a trailing dot or separator before opening
        // the path. A confirmed alias must then be rejected as E0104.
        #[cfg(windows)]
        if same_file::is_same_file(&source, &output).unwrap_or(false) {
            assert!(!outcome.internal);
            assert!(outcome.artifact.is_none());
            assert_eq!(
                outcome.diagnostics[0].code,
                DiagnosticCode::OUTPUT_ALIASES_SOURCE
            );
            assert_eq!(fs::read_to_string(&source).unwrap(), expected);
            continue;
        }
        assert!(outcome.internal);
        assert!(outcome.artifact.is_none());
        assert_eq!(outcome.diagnostics[0].code, DiagnosticCode::CODEGEN_ERROR);
        assert!(
            !outcome
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == DiagnosticCode::OUTPUT_ALIASES_SOURCE)
        );
        assert_eq!(
            fs::read_to_string(&source).expect("source remains"),
            expected
        );
    }
}

#[test]
#[cfg(unix)]
fn build_allows_replacing_symlink_chain_when_kernel_denies_target() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let temp = TempDir::new("symlink-chain-denied");
    let expected = "fn main():\n    print(1)\n";
    let source = write_source(&temp, "sample.yom", expected);
    let blocked = temp.join("blocked");
    fs::create_dir(&blocked).expect("blocked dir creates");
    let second = temp.join("second.yom");
    symlink(Path::new("blocked").join("..").join("sample.yom"), &second)
        .expect("target symlink creates");
    let first = temp.join("first.yom");
    let first_target = PathBuf::from("missing-chain").join("..").join("second.yom");
    symlink(&first_target, &first).expect("chain symlink creates");
    let original_permissions = fs::metadata(&blocked)
        .expect("blocked metadata")
        .permissions();
    fs::set_permissions(&blocked, fs::Permissions::from_mode(0o600))
        .expect("blocked permissions set");
    if fs::metadata(blocked.join("..")).is_ok() {
        fs::set_permissions(&blocked, original_permissions).expect("permissions restore");
        return;
    }

    let output = temp.path.join("missing-chain").join("..").join("first.yom");
    let outcome = build_file(&source, &output);
    fs::set_permissions(&blocked, original_permissions).expect("permissions restore");
    assert!(!outcome.has_errors(), "{:?}", outcome.diagnostics);
    assert!(!outcome.internal);
    let run = Command::new(&first).output().expect("run binary");
    assert!(run.status.success());
    assert_eq!(String::from_utf8_lossy(&run.stdout), "1\n");
    assert_eq!(
        fs::read_to_string(&source).expect("source remains"),
        expected
    );
}

#[test]
fn build_preserves_overlong_output_path_error() {
    let temp = TempDir::new("overlong-output");
    let expected = "fn main():\n    print(1)\n";
    let source = write_source(&temp, "sample.yom", expected);
    // Win32 normalizes redundant separators and `..` before lookup. Use
    // an actual oversized component that cannot be normalized away.
    let output = if cfg!(windows) {
        temp.path.join("x".repeat(33000))
    } else {
        PathBuf::from(format!(
            "{}/{}missing/../sample.yom",
            temp.path.display(),
            "/".repeat(5000)
        ))
    };
    let outcome = build_file(&source, &output);
    assert!(outcome.has_errors());
    assert!(outcome.artifact.is_none());
    assert!(
        outcome
            .diagnostics
            .iter()
            .all(|diagnostic| diagnostic.code != DiagnosticCode::OUTPUT_ALIASES_SOURCE),
        "{:?}",
        outcome.diagnostics
    );
    assert_eq!(
        fs::read_to_string(&source).expect("source remains"),
        expected
    );
}

#[test]
#[cfg(unix)]
fn build_rejects_alias_through_relative_and_proc_cwd_with_restricted_ancestor() {
    if !Path::new("/proc/self/cwd").exists() {
        return;
    }
    let temp = TempDir::new("restricted-ancestor");
    let guard = temp.join("guard");
    let workdir = guard.join("cwd");
    fs::create_dir_all(&workdir).expect("restricted workdir creates");
    let expected = "fn main():\n    print(1)\n";
    fs::write(workdir.join("sample.yom"), expected).expect("source writes");
    let child = Command::new(std::env::current_exe().expect("current exe"))
        .arg("restricted_ancestor_child")
        .arg("--exact")
        .arg("--nocapture")
        .current_dir(&workdir)
        .env("YOM_RESTRICTED_ANCESTOR_GUARD", &guard)
        .output()
        .expect("restricted child runs");
    assert!(
        child.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&child.stdout),
        String::from_utf8_lossy(&child.stderr)
    );
}

#[test]
#[cfg(unix)]
fn restricted_ancestor_child() {
    use std::os::unix::fs::PermissionsExt;

    let Ok(guard) = std::env::var("YOM_RESTRICTED_ANCESTOR_GUARD") else {
        return;
    };
    let guard = PathBuf::from(guard);
    let original_permissions = fs::metadata(&guard).expect("guard metadata").permissions();
    fs::set_permissions(&guard, fs::Permissions::from_mode(0o600)).expect("guard permissions set");
    let probe = guard.join("cwd").join("sample.yom");
    if fs::metadata(&probe).is_ok() {
        fs::set_permissions(&guard, original_permissions).expect("guard permissions restore");
        return;
    }

    let expected = "fn main():\n    print(1)\n";
    let relative_output = Path::new("missing/../sample.yom");
    let outcome = build_file(Path::new("sample.yom"), relative_output);
    let missing_created = Path::new("missing").exists();
    let proc_output = PathBuf::from("/proc/self/cwd/missing-proc/../sample.yom");
    let proc_outcome = build_file(Path::new("sample.yom"), &proc_output);
    let proc_missing_created = Path::new("missing-proc").exists();
    fs::set_permissions(&guard, original_permissions).expect("guard permissions restore");

    assert_output_alias_rejected(&outcome);
    assert!(!missing_created);
    assert_output_alias_rejected(&proc_outcome);
    assert!(!proc_missing_created);
    assert_eq!(
        fs::read_to_string("sample.yom").expect("source remains"),
        expected
    );
}

#[test]
#[cfg(unix)]
fn build_rejects_equivalent_prospective_prefix_aliases() {
    if !Path::new("/proc/self/cwd").exists() {
        return;
    }
    let temp = TempDir::new("prospective-prefix-matrix");
    let expected = "fn main():\n    print(1)\n";
    fs::write(temp.join("sample.yom"), expected).expect("source writes");
    fs::create_dir(temp.join("dir")).expect("dir creates");
    std::os::unix::fs::symlink(".", temp.join("via")).expect("via symlink creates");
    let child = Command::new(std::env::current_exe().expect("current exe"))
        .arg("prospective_prefix_matrix_child")
        .arg("--exact")
        .arg("--nocapture")
        .current_dir(&temp.path)
        .env("YOM_PROSPECTIVE_PREFIX_MATRIX", "1")
        .output()
        .expect("matrix child runs");
    assert!(
        child.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&child.stdout),
        String::from_utf8_lossy(&child.stderr)
    );
}

#[test]
#[cfg(unix)]
fn prospective_prefix_matrix_child() {
    if std::env::var_os("YOM_PROSPECTIVE_PREFIX_MATRIX").is_none() {
        return;
    }
    let expected = "fn main():\n    print(1)\n";
    let cwd = std::env::current_dir().expect("cwd resolves");
    let absolute_prefix = format!("{}/", cwd.display());
    let prefixes = [
        "",
        "./",
        absolute_prefix.as_str(),
        "dir/../",
        "via/",
        "/proc/self/cwd/",
    ];
    for (prefix_index, prefix) in prefixes.iter().enumerate() {
        for (target_index, target_prefix) in prefixes.iter().enumerate() {
            for (depth, suffix) in [(1usize, "pending/../"), (2usize, "pending/nested/../../")] {
                let alias_name = format!("alias-{prefix_index}-{target_index}-{depth}.yom");
                let alias_path = PathBuf::from(&alias_name);
                let target = PathBuf::from(format!("{target_prefix}{suffix}sample.yom"));
                std::os::unix::fs::symlink(&target, &alias_path).expect("matrix symlink creates");
                let output = PathBuf::from(format!("{prefix}{suffix}{alias_name}"));
                let outcome = build_file(Path::new("sample.yom"), &output);
                assert_output_alias_rejected(&outcome);
                assert!(
                    !Path::new("pending").exists(),
                    "prefix {prefix:?} target {target_prefix:?} depth {depth}"
                );
                assert_eq!(
                    fs::read_to_string("sample.yom").expect("source remains"),
                    expected
                );
                let _ = fs::remove_file(&alias_path);
            }
        }
    }
}

#[test]
fn build_allows_distinct_outputs_with_same_basename() {
    let temp = TempDir::new("distinct-output");
    let expected = "fn main():\n    print(1)\n";
    let source_dir = temp.join("source");
    let output_dir = temp.join("output");
    fs::create_dir_all(&source_dir).expect("source dir creates");
    fs::create_dir_all(&output_dir).expect("output dir creates");
    let source = source_dir.join("sample.yom");
    fs::write(&source, expected).expect("source writes");
    let existing_output = output_dir.join(executable_name("sample.yom"));
    fs::write(&existing_output, "stale artifact").expect("existing output writes");

    let outcome = build_file(&source, &existing_output);
    assert!(!outcome.has_errors(), "{:?}", outcome.diagnostics);
    assert!(!outcome.internal);
    assert_eq!(outcome.artifact.as_deref(), Some(existing_output.as_path()));
    let run = Command::new(&existing_output).output().expect("run binary");
    assert!(run.status.success());
    assert_eq!(String::from_utf8_lossy(&run.stdout), "1\n");
    assert_eq!(
        fs::read_to_string(&source).expect("source remains"),
        expected
    );

    let nested_output = temp.join("new-parent").join(executable_name("sample.yom"));
    let outcome = build_file(&source, &nested_output);
    assert!(!outcome.has_errors(), "{:?}", outcome.diagnostics);
    assert!(!outcome.internal);
    assert!(nested_output.is_file());
    let run = Command::new(&nested_output).output().expect("run binary");
    assert!(run.status.success());
    assert_eq!(String::from_utf8_lossy(&run.stdout), "1\n");
    assert_eq!(
        fs::read_to_string(&source).expect("source remains"),
        expected
    );
}

#[test]
fn missing_source_error_precedes_output_alias_check() {
    let temp = TempDir::new("missing-source-alias");
    let missing = temp.join("missing.yom");
    let outcome = build_file(&missing, &missing);
    assert!(outcome.has_errors());
    assert!(!outcome.internal);
    assert!(outcome.artifact.is_none());
    assert_eq!(outcome.diagnostics.len(), 1);
    assert_eq!(
        outcome.diagnostics[0].code,
        DiagnosticCode::SOURCE_NOT_FOUND
    );
}

#[test]
fn runtime_traps_abort_with_diagnostics_and_flush_output() {
    let temp = TempDir::new("traps");
    let output = temp.join(&executable_name("div-zero"));
    let outcome = build_file(&fixture("invalid/div_zero.yom"), &output);
    assert!(!outcome.has_errors(), "{:?}", outcome.diagnostics);
    let run = Command::new(&output).output().expect("run div-zero binary");
    assert!(!run.status.success());
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(stderr.contains("fatal error: division by zero"), "{stderr}");

    let output = temp.join(&executable_name("overflow"));
    let outcome = build_file(&fixture("invalid/overflow_runtime.yom"), &output);
    assert!(!outcome.has_errors(), "{:?}", outcome.diagnostics);
    let run = Command::new(&output).output().expect("run overflow binary");
    assert!(!run.status.success());
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(stderr.contains("fatal error: integer overflow"), "{stderr}");

    let source = write_source(
        &temp,
        "assert.yom",
        "fn main():\n    print(\"before\")\n    assert false\n    print(\"after\")\n",
    );
    let output = temp.join(&executable_name("assert"));
    let outcome = build_file(&source, &output);
    assert!(!outcome.has_errors(), "{:?}", outcome.diagnostics);
    let run = Command::new(&output).output().expect("run assert binary");
    assert!(!run.status.success());
    assert_eq!(String::from_utf8_lossy(&run.stdout), "before\n");
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(stderr.contains("fatal error: assertion failed"), "{stderr}");
}

#[test]
fn built_in_test_runner_discovers_isolates_and_reports_tests() {
    let outcome = test_file(&fixture("valid/tests.yom"), None);
    assert!(!outcome.has_errors(), "{:?}", outcome.diagnostics);
    assert!(!outcome.internal);
    let report = outcome.report.expect("report");
    assert_eq!(report.passed, 3);
    assert_eq!(report.failed, 1);
    let names: Vec<&str> = report.tests.iter().map(|test| test.name.as_str()).collect();
    assert_eq!(
        names,
        vec!["adds", "fails intentionally", "still runs", "loop"]
    );
    assert!(report.tests[0].passed);
    assert!(!report.tests[1].passed);
    let message = report.tests[1].message.as_deref().unwrap_or("");
    assert!(message.contains("assertion failed"), "{message}");
    assert!(message.contains("line 8"), "{message}");
    assert!(report.tests[2].passed);
    assert!(report.tests[3].passed);
    assert_eq!(report.tests[0].index, 0);
    assert_eq!(report.tests[3].index, 3);
}

#[test]
fn test_runner_supports_filters_and_empty_runs() {
    let filtered = test_file(&fixture("valid/tests.yom"), Some("still"));
    assert!(!filtered.has_errors(), "{:?}", filtered.diagnostics);
    let report = filtered.report.expect("report");
    assert_eq!(report.tests.len(), 1);
    assert_eq!(report.tests[0].name, "still runs");
    assert_eq!(report.passed, 1);
    assert_eq!(report.failed, 0);

    let no_match = test_file(&fixture("valid/tests.yom"), Some("does-not-exist"));
    let report = no_match.report.expect("report");
    assert!(report.tests.is_empty());
    assert_eq!(report.passed, 0);
    assert_eq!(report.failed, 0);

    let hello = test_file(&fixture("valid/hello.yom"), None);
    let report = hello.report.expect("report");
    assert_eq!(report.tests.len(), 1);
    assert_eq!(report.tests[0].name, "addition");
    assert_eq!(report.passed, 1);

    let none = test_file(&fixture("valid/factorial.yom"), None);
    let report = none.report.expect("report");
    assert!(report.tests.is_empty());

    let broken = test_file(&fixture("invalid/type_mismatch.yom"), None);
    assert!(broken.has_errors());
    assert!(broken.report.is_none());
    assert!(!broken.internal);
}

#[test]
fn runner_continues_after_a_failing_trap_test() {
    let temp = TempDir::new("trap-order");
    let source = write_source(
        &temp,
        "tests.yom",
        concat!(
            "test \"first fails\":\n",
            "    assert false\n",
            "test \"second passes\":\n",
            "    assert true\n",
            "test \"third fails\":\n",
            "    assert 1 == 2\n",
        ),
    );
    let outcome = test_file(&source, None);
    assert!(!outcome.has_errors(), "{:?}", outcome.diagnostics);
    let report = outcome.report.expect("report");
    assert_eq!(report.passed, 1);
    assert_eq!(report.failed, 2);
    let states: Vec<bool> = report.tests.iter().map(|test| test.passed).collect();
    assert_eq!(states, vec![false, true, false]);
}

#[test]
#[cfg(windows)]
fn windows_case_dot_and_missing_parent_aliases_are_e0104() {
    let temp = TempDir::new("windows-aliases");
    let expected = "fn main():\n    print(1)\n";
    let source = write_source(&temp, "sample.yom", expected);

    // Case-insensitive NTFS spelling of the source file.
    let outcome = build_file(&source, &temp.path.join("SAMPLE.YOM"));
    assert_output_alias_rejected(&outcome);

    // Dot components still identify the source.
    let dot_alias = PathBuf::from(format!("{}/./sample.yom", temp.path.display()));
    let outcome = build_file(&source, &dot_alias);
    assert_output_alias_rejected(&outcome);

    // The same alias through a missing parent must be confirmed
    // prospectively, without creating the missing directory.
    let missing_alias = temp.path.join("missing").join("..").join("SAMPLE.YOM");
    let outcome = build_file(&source, &missing_alias);
    assert_output_alias_rejected(&outcome);
    assert!(!temp.path.join("missing").exists());
    assert_eq!(
        fs::read_to_string(&source).expect("source remains"),
        expected
    );
}

#[test]
#[cfg(windows)]
fn windows_symlink_aliases_are_e0104() {
    let temp = TempDir::new("windows-symlink-alias");
    let expected = "fn main():\n    print(1)\n";
    let source = write_source(&temp, "sample.yom", expected);

    // Creating a Windows symlink needs a privilege or developer mode;
    // when the host refuses, this control is skipped rather than failed.
    let link = temp.path.join("link.yom");
    if std::os::windows::fs::symlink_file(&source, &link).is_err() {
        eprintln!("skipping symlink alias control: symlink creation refused");
        return;
    }
    let outcome = build_file(&source, &link);
    assert_output_alias_rejected(&outcome);

    // A dangling prospective symlink whose target resolves to the
    // source only once its missing parent exists is still an alias.
    let prospective = temp.path.join("prospective.yom");
    let target = Path::new("missing").join("..").join("sample.yom");
    if std::os::windows::fs::symlink_file(&target, &prospective).is_err() {
        eprintln!("skipping prospective symlink control: creation refused");
        return;
    }
    let output = temp.path.join("missing").join("..").join("prospective.yom");
    let outcome = build_file(&source, &output);
    assert_output_alias_rejected(&outcome);
    assert!(!temp.path.join("missing").exists());
    assert_eq!(
        fs::read_to_string(&source).expect("source remains"),
        expected
    );
    assert_eq!(
        fs::read_link(&prospective).expect("symlink target remains"),
        target
    );
}

#[test]
#[cfg(windows)]
fn windows_locked_existing_output_is_e9002_and_preserves_everything() {
    use std::os::windows::fs::OpenOptionsExt;

    let temp = TempDir::new("windows-locked-output");
    let expected = "fn main():\n    print(1)\n";
    let source = write_source(&temp, "sample.yom", expected);
    let output = temp.path.join(executable_name("locked-bin"));
    fs::write(&output, "stale artifact").expect("existing output writes");
    // Hold the output with no sharing at all, so the handle-identity
    // lookup itself fails with a sharing violation.
    let locked = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(0)
        .open(&output)
        .expect("output locks");

    let outcome = build_file(&source, &output);
    assert!(outcome.has_errors(), "{:?}", outcome.diagnostics);
    assert!(
        outcome.internal,
        "E9002 must map to exit 3: {:?}",
        outcome.diagnostics
    );
    assert!(outcome.artifact.is_none());
    assert_eq!(outcome.diagnostics.len(), 1);
    assert_eq!(outcome.diagnostics[0].code, DiagnosticCode::CODEGEN_ERROR);
    let message = &outcome.diagnostics[0].message;
    assert!(message.contains("locked-bin"), "{message}");
    assert!(message.contains("retry"), "{message}");
    assert!(!message.contains("refers to the source file"), "{message}");
    drop(locked);

    assert_eq!(
        fs::read_to_string(&source).expect("source remains"),
        expected
    );
    assert_eq!(
        fs::read_to_string(&output).expect("locked output remains"),
        "stale artifact"
    );
    let mut names: Vec<String> = fs::read_dir(&temp.path)
        .expect("temp dir lists")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(
        names,
        vec![executable_name("locked-bin"), "sample.yom".to_owned()],
        "no directories, temp files, or linker artifacts may be created"
    );
}

#[test]
#[cfg(windows)]
fn windows_missing_parent_distinct_output_builds_and_runs() {
    let temp = TempDir::new("windows-missing-parent-distinct");
    let expected = "fn main():\n    print(1)\n";
    let source = write_source(&temp, "sample.yom", expected);
    let output = temp
        .path
        .join("missing")
        .join("new-parent")
        .join(executable_name("sample.yom"));
    let outcome = build_file(&source, &output);
    assert!(!outcome.has_errors(), "{:?}", outcome.diagnostics);
    assert!(!outcome.internal);
    assert!(output.is_file());
    let run = Command::new(&output).output().expect("run binary");
    assert!(run.status.success());
    assert_eq!(String::from_utf8_lossy(&run.stdout), "1\n");
    assert_eq!(
        fs::read_to_string(&source).expect("source remains"),
        expected
    );
}

#[test]
#[cfg(windows)]
fn windows_extensionless_exact_output_is_a_pe_artifact() {
    // The exact `-o` spelling stays extensionless; the sibling
    // temporary carries `.exe` for the linker and is renamed onto it.
    // Launching the extensionless result is a host restriction
    // (`CreateProcess` appends `.exe`), so this asserts the PE header
    // instead of spawning it.
    let temp = TempDir::new("windows-extensionless");
    let source = write_source(&temp, "sample.yom", "fn main():\n    print(1)\n");
    let output = temp.path.join("exact-output");
    let outcome = build_file(&source, &output);
    assert!(!outcome.has_errors(), "{:?}", outcome.diagnostics);
    assert_eq!(outcome.artifact.as_deref(), Some(output.as_path()));
    let bytes = fs::read(&output).expect("artifact reads");
    assert_eq!(
        &bytes[..2],
        b"MZ",
        "extensionless output must be a PE image"
    );
    let names: Vec<String> = fs::read_dir(&temp.path)
        .expect("temp dir lists")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains(".tmp-") || name.ends_with(".pdb") || name.ends_with(".ilk"))
        .collect();
    assert!(
        names.is_empty(),
        "no linker temp artifacts may remain: {names:?}"
    );
}
