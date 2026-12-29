//! Integration tests that execute the `yom` binary and check streams, exit
//! codes, diagnostics and test-runner reports.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;
use yom_test_support::assert_snapshot;

const SNAPSHOT_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/snapshots");
const DOCUMENTED_COMMANDS: [&str; 8] = [
    "check", "build", "run", "test", "new", "fmt", "lsp", "inspect",
];
const SOURCE_COMMANDS: [&str; 5] = ["check", "build", "run", "test", "fmt"];
const IMPLEMENTED_COMMANDS: [&str; 6] = ["check", "build", "run", "test", "new", "fmt"];
const UNIMPLEMENTED_COMMANDS: [&str; 1] = ["inspect"];

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn yom(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_yom"))
        .args(args)
        .output()
        .expect("failed to execute yom binary")
}

fn yom_in(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_yom"))
        .current_dir(dir)
        .args(args)
        .output()
        .expect("failed to execute yom binary")
}

fn yom_os(args: &[OsString]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_yom"))
        .args(args)
        .output()
        .expect("failed to execute yom binary")
}

fn yom_os_in(dir: &Path, args: &[OsString]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_yom"))
        .current_dir(dir)
        .args(args)
        .output()
        .expect("failed to execute yom binary")
}

/// A native argument unit that is not valid UTF-8 text: invalid
/// Linux bytes on Unix, an unpaired surrogate on Windows.
#[cfg(unix)]
fn invalid_native_unit() -> OsString {
    use std::os::unix::ffi::OsStringExt;

    OsString::from_vec(vec![0xFF, b'a', 0x80])
}

#[cfg(windows)]
fn invalid_native_unit() -> OsString {
    use std::os::windows::ffi::OsStringExt;

    OsString::from_wide(&[0xD800, 0x0041])
}

#[cfg(not(any(unix, windows)))]
fn invalid_native_unit() -> OsString {
    OsString::from("invalid-native-unit")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).expect("output is valid UTF-8")
}

fn stdout(output: &Output) -> String {
    text(&output.stdout)
}

fn stderr(output: &Output) -> String {
    text(&output.stderr)
}

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("fixtures")
        .join("phase-1")
}

fn fixture(relative: &str) -> String {
    fixtures_dir().join(relative).to_string_lossy().into_owned()
}

fn contract_fixture(relative: &str) -> String {
    fixtures_dir()
        .parent()
        .expect("fixtures directory has parent")
        .join("contracts")
        .join(relative)
        .to_string_lossy()
        .into_owned()
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("yom-cli-{label}-{}-{counter}", std::process::id()));
        fs::create_dir_all(&path).expect("temp dir creates");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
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

fn parse_json(output: &Output) -> Value {
    serde_json::from_str(&stdout(output)).expect("stdout is valid JSON")
}

#[test]
fn help_flags_and_help_command_print_the_same_text() {
    let help = yom(&["--help"]);
    assert_eq!(help.status.code(), Some(0));
    assert_eq!(stderr(&help), "");
    let help_text = stdout(&help);
    assert_snapshot(SNAPSHOT_DIR, "help.txt", &help_text);

    let short = yom(&["-h"]);
    assert_eq!(short.status.code(), Some(0));
    assert_eq!(stderr(&short), "");
    assert_eq!(stdout(&short), help_text);

    let help_command = yom(&["help"]);
    assert_eq!(help_command.status.code(), Some(0));
    assert_eq!(stderr(&help_command), "");
    assert_eq!(stdout(&help_command), help_text);
}

#[test]
fn command_help_is_available_for_every_documented_command() {
    let expected = yom(&["help", "check"]);
    assert_eq!(expected.status.code(), Some(0));
    assert_eq!(stderr(&expected), "");
    let expected_text = stdout(&expected);
    assert_snapshot(SNAPSHOT_DIR, "command_help_check.txt", &expected_text);

    for args in [
        vec!["check", "--help"],
        vec!["check", "-h"],
        vec!["help", "check"],
    ] {
        let output = yom(&args);
        assert_eq!(output.status.code(), Some(0), "args: {args:?}");
        assert_eq!(stderr(&output), "", "args: {args:?}");
        assert_eq!(stdout(&output), expected_text, "args: {args:?}");
    }

    for command in DOCUMENTED_COMMANDS {
        let output = yom(&[command, "--help"]);
        assert_eq!(output.status.code(), Some(0), "command: {command}");
        assert_eq!(stderr(&output), "", "command: {command}");
        let help = stdout(&output);
        if command == "new" {
            assert!(
                help.contains("Usage: yom new [OPTIONS] <DIRECTORY>"),
                "command: {command}: {help}"
            );
            assert!(!help.contains("not implemented yet"));
        } else if command == "lsp" {
            assert!(help.contains("Usage: yom lsp\n"));
            assert!(!help.contains("not implemented yet"));
        } else if IMPLEMENTED_COMMANDS.contains(&command) {
            assert!(
                help.contains(&format!("Usage: yom {command} [OPTIONS] <FILE>")),
                "command: {command}: {help}"
            );
            assert!(!help.contains("not implemented yet"));
        } else {
            assert!(
                help.contains(&format!("Usage: yom {command} [OPTIONS]")),
                "command: {command}: {help}"
            );
            assert!(help.contains("error E0001"));
        }
    }
}

#[test]
fn version_flags_print_the_compiler_version() {
    for flag in ["--version", "-V"] {
        let output = yom(&[flag]);
        assert_eq!(output.status.code(), Some(0), "flag: {flag}");
        assert_eq!(stderr(&output), "", "flag: {flag}");
        assert_eq!(
            stdout(&output),
            format!("yom {}\n", env!("CARGO_PKG_VERSION")),
            "flag: {flag}"
        );
        assert_snapshot(SNAPSHOT_DIR, "version.txt", &stdout(&output));
    }
}

#[test]
fn implemented_commands_require_a_source_file() {
    for command in SOURCE_COMMANDS {
        let human = yom(&[command]);
        assert_eq!(human.status.code(), Some(2), "command: {command}");
        assert_eq!(stdout(&human), "", "command: {command}");
        assert!(
            stderr(&human).contains("error[E0002]"),
            "command: {command}: {}",
            stderr(&human)
        );
        assert!(stderr(&human).contains("missing source file"));

        let json = yom(&[command, "--json"]);
        assert_eq!(json.status.code(), Some(2), "command: {command}");
        assert_eq!(stderr(&json), "", "command: {command}");
        let parsed = parse_json(&json);
        assert_eq!(parsed["diagnostics"][0]["code"], "E0002");
        assert_eq!(parsed["diagnostics"][0]["span"], Value::Null);
    }
}

#[test]
fn unimplemented_commands_fail_explicitly_in_human_mode() {
    for command in UNIMPLEMENTED_COMMANDS {
        let output = yom(&[command]);
        assert_eq!(output.status.code(), Some(2), "command: {command}");
        assert_eq!(stdout(&output), "", "command: {command}");
        assert_eq!(
            stderr(&output),
            format!(
                "error[E0001]: command `{command}` is not implemented yet in Yom {}\n",
                env!("CARGO_PKG_VERSION")
            ),
            "command: {command}"
        );
    }
}

#[test]
fn unimplemented_commands_fail_explicitly_in_json_mode() {
    let output = yom(&["inspect", "--json"]);
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(stderr(&output), "");
    let json = stdout(&output);
    assert_snapshot(SNAPSHOT_DIR, "unimplemented_inspect.json", &json);

    let parsed: Value = serde_json::from_str(&json).expect("stdout is valid JSON");
    assert_eq!(parsed["schema_version"], 1);
    assert_eq!(parsed["diagnostics"][0]["code"], "E0001");
    assert_eq!(parsed["diagnostics"][0]["severity"], "error");
    assert_eq!(parsed["diagnostics"][0]["span"], Value::Null);
    assert_eq!(
        parsed["diagnostics"][0]["related"],
        Value::Array(Vec::new())
    );
    assert_eq!(parsed["diagnostics"][0]["fixes"], Value::Array(Vec::new()));
}

#[test]
fn check_accepts_valid_sources_in_human_and_json_modes() {
    let source = fixture("valid/hello.yom");
    let human = yom(&["check", &source]);
    assert_eq!(human.status.code(), Some(0));
    assert_eq!(stdout(&human), "");
    assert_eq!(stderr(&human), "");

    let json = yom(&["check", "--json", &source]);
    assert_eq!(json.status.code(), Some(0));
    assert_eq!(stderr(&json), "");
    let parsed = parse_json(&json);
    assert_eq!(parsed["schema_version"], 1);
    assert_eq!(parsed["diagnostics"], Value::Array(Vec::new()));
}

#[test]
fn check_reports_type_errors_in_human_and_json_modes() {
    let source = fixture("invalid/immutable_assign.yom");
    let human = yom(&["check", &source]);
    assert_eq!(human.status.code(), Some(1));
    assert_eq!(stdout(&human), "");
    let rendered = stderr(&human);
    assert!(rendered.contains("error[E2004]"), "{rendered}");
    assert!(rendered.contains("immutable_assign.yom"), "{rendered}");
    assert!(rendered.contains("cannot assign to immutable binding `x`"));

    let json = yom(&["check", &source, "--json"]);
    assert_eq!(json.status.code(), Some(1));
    assert_eq!(stderr(&json), "");
    let parsed = parse_json(&json);
    assert_eq!(parsed["schema_version"], 1);
    assert_eq!(parsed["diagnostics"][0]["code"], "E2004");
    assert_eq!(parsed["diagnostics"][0]["severity"], "error");
    assert!(parsed["diagnostics"][0]["span"]["file"].is_string());
    assert!(parsed["diagnostics"][0]["span"]["start"].is_number());
}

#[test]
fn check_missing_source_is_a_user_error_not_usage() {
    let missing = "definitely-missing-yom-source-file.yom";
    let human = yom(&["check", missing]);
    assert_eq!(human.status.code(), Some(1));
    assert_eq!(stdout(&human), "");
    assert!(
        stderr(&human).contains("error[E0100]"),
        "{}",
        stderr(&human)
    );

    let json = yom(&["check", missing, "--json"]);
    assert_eq!(json.status.code(), Some(1));
    assert_eq!(stderr(&json), "");
    let parsed = parse_json(&json);
    assert_eq!(parsed["diagnostics"][0]["code"], "E0100");
    assert_eq!(parsed["diagnostics"][0]["span"], Value::Null);
}

#[test]
fn double_dash_stops_option_parsing_for_implemented_commands() {
    let temp = TempDir::new("double-dash");
    let source = fixture("valid/hello.yom");
    let as_file = temp.join("--json");
    fs::write(&as_file, "fn main():\n    return\n").expect("write source");

    let parsed_as_file = yom(&["check", "--", as_file.to_str().expect("utf8 path")]);
    assert_eq!(
        parsed_as_file.status.code(),
        Some(0),
        "{}",
        stderr(&parsed_as_file)
    );

    let json_after_dash = yom(&["check", "--", "--json"]);
    assert_eq!(json_after_dash.status.code(), Some(1));
    assert_eq!(stdout(&json_after_dash), "");
    assert!(stderr(&json_after_dash).contains("error[E0100]"));

    let json_before_dash = yom(&["check", "--json", "--", &source]);
    assert_eq!(json_before_dash.status.code(), Some(0));
    assert_eq!(stderr(&json_before_dash), "");
    assert_eq!(
        stdout(&json_before_dash),
        "{\"schema_version\":1,\"diagnostics\":[]}\n"
    );
}

#[test]
fn check_reports_nesting_limit_as_e1108_without_crashing() {
    let temp = TempDir::new("nesting");
    let moderate = temp.write(
        "moderate.yom",
        &format!(
            "fn main():\n    let x = {}1{}\n",
            "(".repeat(100),
            ")".repeat(100)
        ),
    );
    let ok = yom(&["check", moderate.to_str().expect("utf8 path")]);
    assert_eq!(ok.status.code(), Some(0), "{}", stderr(&ok));
    assert_eq!(stderr(&ok), "");

    let deep = temp.write(
        "deep.yom",
        &format!(
            "fn main():\n    let x = {}1{}\n",
            "(".repeat(20000),
            ")".repeat(20000)
        ),
    );
    let path = deep.to_str().expect("utf8 path");
    let human = yom(&["check", path]);
    assert_eq!(human.status.code(), Some(1));
    assert_eq!(stdout(&human), "");
    let rendered = stderr(&human);
    assert!(rendered.contains("error[E1108]"), "{rendered}");
    assert_eq!(rendered.matches("error[E1108]").count(), 1, "{rendered}");
    assert!(!rendered.contains("error[E1101]"), "{rendered}");
    assert!(!rendered.contains("stack overflow"), "{rendered}");
    assert!(!rendered.contains("E9002"), "{rendered}");

    let json = yom(&["check", "--json", path]);
    assert_eq!(json.status.code(), Some(1));
    assert_eq!(stderr(&json), "");
    let parsed = parse_json(&json);
    assert_eq!(parsed["diagnostics"][0]["code"], "E1108");
    assert_eq!(parsed["diagnostics"][0]["severity"], "error");
    assert!(parsed["diagnostics"][0]["span"]["file"].is_string());
}

#[test]
fn build_and_run_report_missing_main_as_e0103_user_error() {
    let temp = TempDir::new("missing-main");
    let source = temp.write("library.yom", "fn helper() -> int:\n    return 1\n");
    let path = source.to_str().expect("utf8 path");

    let check = yom(&["check", path]);
    assert_eq!(check.status.code(), Some(0), "{}", stderr(&check));
    assert_eq!(stdout(&check), "");
    assert_eq!(stderr(&check), "");

    let output = temp.join("library-bin");
    let build = yom(&["build", "-o", output.to_str().expect("utf8 path"), path]);
    assert_eq!(build.status.code(), Some(1));
    assert_eq!(stdout(&build), "");
    let rendered = stderr(&build);
    assert!(rendered.contains("error[E0103]"), "{rendered}");
    assert!(rendered.contains("missing entry point"), "{rendered}");
    assert!(rendered.contains("`main`"), "{rendered}");
    assert!(!rendered.contains("E9002"), "{rendered}");
    assert!(!rendered.contains("internal compiler error"), "{rendered}");
    assert!(!output.exists());

    let json = yom(&["build", "--json", path]);
    assert_eq!(json.status.code(), Some(1));
    assert_eq!(stderr(&json), "");
    let parsed = parse_json(&json);
    assert_eq!(parsed["schema_version"], 1);
    assert_eq!(
        parsed["diagnostics"].as_array().expect("diagnostics").len(),
        1
    );
    assert_eq!(parsed["diagnostics"][0]["code"], "E0103");
    assert_eq!(parsed["diagnostics"][0]["severity"], "error");
    assert_eq!(parsed["diagnostics"][0]["span"], Value::Null);
    let message = parsed["diagnostics"][0]["message"]
        .as_str()
        .expect("message");
    assert!(message.contains("missing entry point"), "{message}");
    assert!(!message.contains("internal compiler error"), "{message}");

    let run = yom(&["run", path]);
    assert_eq!(run.status.code(), Some(1));
    assert_eq!(stdout(&run), "");
    let rendered = stderr(&run);
    assert!(rendered.contains("error[E0103]"), "{rendered}");
    assert!(!rendered.contains("internal compiler error"), "{rendered}");

    let run_json = yom(&["run", "--json", path]);
    assert_eq!(run_json.status.code(), Some(1));
    assert_eq!(stderr(&run_json), "");
    assert_eq!(parse_json(&run_json)["diagnostics"][0]["code"], "E0103");
}

#[test]
fn missing_configured_linker_is_e0106_user_error_without_side_effects() {
    let temp = TempDir::new("missing-linker");
    let expected = "fn main():\n    print(1)\n\ntest \"addition\":\n    assert 2 + 3 == 5\n";
    temp.write("main.yom", expected);
    let missing = temp.join(if cfg!(windows) {
        "missing-cl.exe"
    } else {
        "missing-cc"
    });
    let yom_with_missing_linker = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_yom"))
            .current_dir(temp.path())
            .env("YOM_CC", &missing)
            .args(args)
            .output()
            .expect("failed to execute yom binary")
    };

    let build = yom_with_missing_linker(&["build", "-o", "built.bin", "main.yom"]);
    assert_eq!(build.status.code(), Some(1), "{}", stderr(&build));
    assert_eq!(stdout(&build), "");
    let rendered = stderr(&build);
    assert!(rendered.contains("error[E0106]"), "{rendered}");
    assert!(rendered.contains("failed to run C linker"), "{rendered}");
    assert!(rendered.contains("YOM_CC"), "{rendered}");
    assert!(!rendered.contains("E9002"), "{rendered}");
    assert!(!rendered.contains("internal compiler error"), "{rendered}");
    assert!(!temp.join("built.bin").exists());

    let json = yom_with_missing_linker(&["build", "--json", "-o", "built.bin", "main.yom"]);
    assert_eq!(json.status.code(), Some(1), "{}", stderr(&json));
    assert_eq!(stderr(&json), "");
    let parsed = parse_json(&json);
    assert_eq!(parsed["diagnostics"][0]["code"], "E0106");
    assert!(!temp.join("built.bin").exists());
    let message = parsed["diagnostics"][0]["message"]
        .as_str()
        .expect("message");
    assert!(message.contains("failed to run C linker"), "{message}");
    assert!(!message.contains("internal compiler error"), "{message}");

    let run = yom_with_missing_linker(&["run", "main.yom"]);
    assert_eq!(run.status.code(), Some(1), "{}", stderr(&run));
    let rendered = stderr(&run);
    assert!(rendered.contains("error[E0106]"), "{rendered}");
    assert!(!rendered.contains("internal compiler error"), "{rendered}");

    let test = yom_with_missing_linker(&["test", "main.yom"]);
    assert_eq!(test.status.code(), Some(1), "{}", stderr(&test));
    assert_eq!(stdout(&test), "");
    let rendered = stderr(&test);
    assert!(rendered.contains("error[E0106]"), "{rendered}");
    assert!(!rendered.contains("internal compiler error"), "{rendered}");

    let mut entries: Vec<String> = fs::read_dir(temp.path())
        .expect("temp dir lists")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    entries.sort();
    assert_eq!(entries, vec!["main.yom"]);
    assert_eq!(
        fs::read_to_string(temp.join("main.yom")).expect("source remains"),
        expected
    );
}

#[test]
fn build_creates_and_runs_an_executable_with_custom_output() {
    let temp = TempDir::new("build-o");
    let output = temp.join(&format!("hello-bin{}", std::env::consts::EXE_SUFFIX));
    let source = fixture("valid/hello.yom");
    let build = yom(&["build", "-o", output.to_str().expect("utf8 path"), &source]);
    assert_eq!(build.status.code(), Some(0), "{}", stderr(&build));
    assert_eq!(stdout(&build), format!("built {}\n", output.display()));
    assert_eq!(stderr(&build), "");
    assert!(output.is_file());

    let run = Command::new(&output).output().expect("run built binary");
    assert!(run.status.success());
    assert_eq!(stdout(&run), "Yom\nYom\nYom\n");
}

#[test]
fn build_rejects_output_aliasing_source_in_human_and_json_modes() {
    let temp = TempDir::new("alias-output");
    let expected = "fn main():\n    print(1)\n";
    let source = temp.write("sample.yom", expected);
    let source_path = source.to_string_lossy().into_owned();

    let human = yom(&["build", "-o", &source_path, &source_path]);
    assert_eq!(human.status.code(), Some(1));
    assert_eq!(stdout(&human), "");
    let rendered = stderr(&human);
    assert!(rendered.contains("error[E0104]"), "{rendered}");
    assert!(rendered.contains("sample.yom"), "{rendered}");
    assert_eq!(
        fs::read_to_string(&source).expect("source remains"),
        expected
    );

    let missing_alias = temp.join("missing").join("..").join("sample.yom");
    let missing_alias_path = missing_alias.to_string_lossy().into_owned();
    let json = yom(&["build", "--json", "-o", &missing_alias_path, &source_path]);
    assert_eq!(json.status.code(), Some(1));
    assert_eq!(stderr(&json), "");
    let parsed = parse_json(&json);
    assert_eq!(parsed["schema_version"], 1);
    assert_eq!(parsed["diagnostics"][0]["code"], "E0104");
    assert_eq!(parsed["diagnostics"][0]["severity"], "error");
    assert_eq!(parsed["diagnostics"][0]["span"], Value::Null);
    assert!(!temp.join("missing").exists());
    assert_eq!(
        fs::read_to_string(&source).expect("source remains"),
        expected
    );

    let hard_link = temp.join("hardlink.yom");
    fs::hard_link(&source, &hard_link).expect("hard link creates");
    let missing_hard_link = temp.join("missing").join("..").join("hardlink.yom");
    let missing_hard_link_path = missing_hard_link.to_string_lossy().into_owned();
    let hard_link_build = yom(&["build", "-o", &missing_hard_link_path, &source_path]);
    assert_eq!(hard_link_build.status.code(), Some(1));
    assert!(stderr(&hard_link_build).contains("error[E0104]"));
    assert!(!temp.join("missing").exists());
    assert_eq!(
        fs::read_to_string(&hard_link).expect("hard link remains"),
        expected
    );

    let distinct_dir = temp.join("distinct");
    fs::create_dir_all(&distinct_dir).expect("distinct dir creates");
    let distinct_output = distinct_dir.join("sample.yom");
    let distinct_path = distinct_output.to_string_lossy().into_owned();
    let build = yom(&["build", "-o", &distinct_path, &source_path]);
    assert_eq!(build.status.code(), Some(0), "{}", stderr(&build));
    assert_eq!(stderr(&build), "");
    let run = Command::new(&distinct_output).output().expect("run binary");
    assert!(run.status.success());
    assert_eq!(stdout(&run), "1\n");
    assert_eq!(
        fs::read_to_string(&source).expect("source remains"),
        expected
    );
}

#[test]
fn build_json_output_is_diagnostics_envelope_and_artifact_is_runnable() {
    let temp = TempDir::new("build-json");
    let output = temp.join(&format!("factorial-bin{}", std::env::consts::EXE_SUFFIX));
    let source = fixture("valid/factorial.yom");
    let build = yom(&[
        "build",
        "--json",
        "-o",
        output.to_str().expect("utf8 path"),
        &source,
    ]);
    assert_eq!(build.status.code(), Some(0), "{}", stderr(&build));
    assert_eq!(stderr(&build), "");
    let parsed = parse_json(&build);
    assert_eq!(parsed["schema_version"], 1);
    assert_eq!(parsed["diagnostics"], Value::Array(Vec::new()));
    let run = Command::new(&output).output().expect("run built binary");
    assert!(run.status.success());
    assert_eq!(stdout(&run), "120\n");
}

#[test]
fn build_uses_default_target_path_relative_to_working_directory() {
    let temp = TempDir::new("default-target");
    let source = fixture("valid/hello.yom");
    let build = yom_in(temp.path(), &["build", &source]);
    assert_eq!(build.status.code(), Some(0), "{}", stderr(&build));
    let relative = if cfg!(windows) {
        r"target\x86_64-pc-windows-msvc\debug\hello.exe"
    } else {
        "target/x86_64-unknown-linux-gnu/debug/hello"
    };
    let default_output = temp.join(relative);
    assert!(default_output.is_file(), "{}", default_output.display());
    assert_eq!(stdout(&build), format!("built {relative}\n"));
    let run = Command::new(&default_output).output().expect("run binary");
    assert!(run.status.success());
    assert_eq!(stdout(&run), "Yom\nYom\nYom\n");
}

#[test]
fn build_failure_reports_diagnostics_and_creates_no_artifact() {
    let temp = TempDir::new("build-fail");
    let output = temp.join("should-not-exist");
    let source = fixture("invalid/type_mismatch.yom");
    let build = yom(&["build", "-o", output.to_str().expect("utf8 path"), &source]);
    assert_eq!(build.status.code(), Some(1));
    assert_eq!(stdout(&build), "");
    assert!(stderr(&build).contains("error[E2005]"));
    assert!(!output.exists());

    let json = yom(&["build", "--json", &source]);
    assert_eq!(json.status.code(), Some(1));
    assert_eq!(stderr(&json), "");
    assert_eq!(parse_json(&json)["diagnostics"][0]["code"], "E2005");
}

#[test]
fn run_executes_program_and_preserves_its_exit_status() {
    let temp = TempDir::new("run");
    let hello = fixture("valid/hello.yom");
    let run = yom(&["run", &hello]);
    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    assert_eq!(stdout(&run), "Yom\nYom\nYom\n");
    assert_eq!(stderr(&run), "");

    for status in [1, 3, 7] {
        let program = format!("fn main() -> int:\n    return {status}\n");
        let source = temp.write("exit.yom", &program);
        let run = yom(&["run", source.to_str().expect("utf8 path")]);
        assert_eq!(run.status.code(), Some(status));
        assert_eq!(stdout(&run), "");
        assert_eq!(stderr(&run), "");
    }
}

#[test]
fn run_reports_compile_errors_and_runtime_traps_with_correct_codes() {
    let temp = TempDir::new("run-errors");
    let invalid = fixture("invalid/immutable_assign.yom");
    let json = yom(&["run", "--json", &invalid]);
    assert_eq!(json.status.code(), Some(1));
    assert_eq!(stderr(&json), "");
    assert_eq!(parse_json(&json)["diagnostics"][0]["code"], "E2004");

    let trap = temp.write(
        "trap.yom",
        "fn main():\n    print(\"before\")\n    assert false\n    print(\"after\")\n",
    );
    let run = yom(&["run", trap.to_str().expect("utf8 path")]);
    assert_eq!(run.status.code(), Some(1));
    assert_eq!(stdout(&run), "before\n");
    assert!(stderr(&run).contains("fatal error: assertion failed"));
}

#[test]
fn test_command_reports_human_results_and_failure_details() {
    let source = fixture("valid/tests.yom");
    let output = yom(&["test", &source]);
    assert_eq!(output.status.code(), Some(1));
    let out = stdout(&output);
    assert!(out.contains("test \"adds\" ... ok"), "{out}");
    assert!(
        out.contains("test \"fails intentionally\" ... FAILED"),
        "{out}"
    );
    assert!(out.contains("test \"still runs\" ... ok"), "{out}");
    assert!(out.contains("test \"loop\" ... ok"), "{out}");
    assert!(
        out.contains("test result: FAILED. 3 passed; 1 failed"),
        "{out}"
    );
    let err = stderr(&output);
    assert!(
        err.contains("test \"fails intentionally\" failed:"),
        "{err}"
    );
    assert!(err.contains("assertion failed"), "{err}");
}

#[test]
fn test_command_json_reports_schema_and_escapes_results() {
    let source = fixture("valid/tests.yom");
    let output = yom(&["test", "--json", &source]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(stderr(&output), "");
    let parsed = parse_json(&output);
    assert_eq!(parsed["schema_version"], 1);
    assert_eq!(parsed["passed"], 3);
    assert_eq!(parsed["failed"], 1);
    let tests = parsed["tests"].as_array().expect("tests array");
    assert_eq!(tests.len(), 4);
    assert_eq!(tests[0]["name"], "adds");
    assert_eq!(tests[0]["status"], "passed");
    assert_eq!(tests[0]["message"], Value::Null);
    assert_eq!(tests[1]["status"], "failed");
    assert!(
        tests[1]["message"]
            .as_str()
            .expect("message")
            .contains("assertion failed")
    );
    assert_eq!(tests[2]["status"], "passed");
    assert_eq!(tests[3]["status"], "passed");
}

#[test]
fn test_command_supports_filter_usage_errors_and_success_codes() {
    let source = fixture("valid/tests.yom");
    let filtered = yom(&["test", "--filter", "still", &source]);
    assert_eq!(filtered.status.code(), Some(0), "{}", stderr(&filtered));
    let out = stdout(&filtered);
    assert!(out.contains("test \"still runs\" ... ok"));
    assert!(!out.contains("test \"adds\""));
    assert!(out.contains("test result: ok. 1 passed; 0 failed"));
    assert_eq!(stderr(&filtered), "");

    let json = yom(&["test", "--json", "--filter", "loop", &source]);
    assert_eq!(json.status.code(), Some(0));
    let parsed = parse_json(&json);
    assert_eq!(parsed["passed"], 1);
    assert_eq!(parsed["failed"], 0);
    assert_eq!(parsed["tests"].as_array().expect("tests").len(), 1);
    assert_eq!(parsed["tests"][0]["name"], "loop");

    let no_match = yom(&["test", "--json", "--filter", "absent", &source]);
    assert_eq!(no_match.status.code(), Some(0));
    let parsed = parse_json(&no_match);
    assert_eq!(parsed["passed"], 0);
    assert_eq!(parsed["failed"], 0);
    assert_eq!(parsed["tests"], Value::Array(Vec::new()));

    let missing_value = yom(&["test", &source, "--filter"]);
    assert_eq!(missing_value.status.code(), Some(2));
    assert!(stderr(&missing_value).contains("error[E0002]"));

    let none = yom(&["test", &fixture("valid/factorial.yom")]);
    assert_eq!(none.status.code(), Some(0));
    assert!(stdout(&none).contains("test result: ok. 0 passed; 0 failed"));
}

#[test]
fn test_command_compile_errors_use_diagnostics_in_both_modes() {
    let source = fixture("invalid/type_mismatch.yom");
    let human = yom(&["test", &source]);
    assert_eq!(human.status.code(), Some(1));
    assert_eq!(stdout(&human), "");
    assert!(stderr(&human).contains("error[E2005]"));

    let json = yom(&["test", "--json", &source]);
    assert_eq!(json.status.code(), Some(1));
    assert_eq!(stderr(&json), "");
    assert_eq!(parse_json(&json)["diagnostics"][0]["code"], "E2005");
}

#[test]
fn missing_command_is_a_usage_error() {
    let output = yom(&[]);
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(stdout(&output), "");
    assert_snapshot(SNAPSHOT_DIR, "usage_missing_command.txt", &stderr(&output));
}

#[test]
fn unknown_command_and_unknown_option_are_usage_errors() {
    let unknown_command = yom(&["frobnicate"]);
    assert_eq!(unknown_command.status.code(), Some(2));
    assert_eq!(stdout(&unknown_command), "");
    assert_snapshot(
        SNAPSHOT_DIR,
        "usage_unknown_command.txt",
        &stderr(&unknown_command),
    );

    let unknown_option = yom(&["--bogus"]);
    assert_eq!(unknown_option.status.code(), Some(2));
    assert_eq!(stdout(&unknown_option), "");
    assert_eq!(
        stderr(&unknown_option),
        "error[E0002]: unknown option `--bogus`; run `yom --help` for usage\n"
    );

    let json = yom(&["frobnicate", "--json"]);
    assert_eq!(json.status.code(), Some(2));
    assert_eq!(stderr(&json), "");
    let parsed: Value = serde_json::from_str(&stdout(&json)).expect("stdout is valid JSON");
    assert_eq!(parsed["diagnostics"][0]["code"], "E0002");
    assert_eq!(
        parsed["diagnostics"][0]["message"],
        "unknown command `frobnicate`; run `yom --help` for usage"
    );
}

#[test]
fn unknown_command_option_supports_json_output() {
    let human = yom(&["check", "--bogus"]);
    assert_eq!(human.status.code(), Some(2));
    assert_eq!(stdout(&human), "");
    assert_eq!(
        stderr(&human),
        "error[E0002]: unknown option `--bogus` for command `check`; run `yom check --help` for usage\n"
    );

    let json = yom(&["check", "--bogus", "--json"]);
    assert_eq!(json.status.code(), Some(2));
    assert_eq!(stderr(&json), "");
    let rendered = stdout(&json);
    assert_snapshot(SNAPSHOT_DIR, "usage_unknown_option.json", &rendered);

    let parsed: Value = serde_json::from_str(&rendered).expect("stdout is valid JSON");
    assert_eq!(parsed["diagnostics"][0]["code"], "E0002");
    assert_eq!(parsed["diagnostics"][0]["severity"], "error");
    assert_eq!(parsed["diagnostics"][0]["span"], Value::Null);
}

#[test]
fn extra_positional_arguments_are_usage_errors() {
    let source = fixture("valid/hello.yom");
    let output = yom(&["check", &source, "extra"]);
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(stdout(&output), "");
    assert!(stderr(&output).contains("unexpected argument `extra`"));
}

#[test]
fn run_help_documents_the_program_argument_tail() {
    for args in [vec!["run", "--help"], vec!["help", "run"]] {
        let output = yom(&args);
        assert_eq!(output.status.code(), Some(0), "args: {args:?}");
        assert_eq!(stderr(&output), "", "args: {args:?}");
        let help = stdout(&output);
        assert!(
            help.contains("Usage: yom run [OPTIONS] <FILE> [-- <PROGRAM-ARGS>...]"),
            "args: {args:?}: {help}"
        );
        assert!(
            help.contains("Forward arguments after the post-source `--` verbatim"),
            "args: {args:?}: {help}"
        );
    }
}

#[test]
fn run_forwards_native_tail_after_the_post_source_delimiter() {
    let temp = TempDir::new("run-tail");
    let source = temp.write(
        "exit.yom",
        "fn main() -> int:\n    print(\"ran\")\n    return 7\n",
    );
    let path = source.to_string_lossy().into_owned();

    // Empty tail: the delimiter alone is accepted and forwards nothing.
    let output = yom(&["run", &path, "--"]);
    assert_eq!(output.status.code(), Some(7), "{}", stderr(&output));
    assert_eq!(stdout(&output), "ran\n");
    assert_eq!(stderr(&output), "");

    // One tail carries an empty argument, a spaced argument, Unicode,
    // compiler-flag lookalikes, a literal `--` and help lookalikes;
    // none of them may change how `yom` itself parses the command.
    let output = yom(&[
        "run", &path, "--", "", "a b", "雪", "--flag", "--json", "--", "-h", "--help",
    ]);
    assert_eq!(output.status.code(), Some(7), "{}", stderr(&output));
    assert_eq!(stdout(&output), "ran\n");
    assert_eq!(stderr(&output), "");

    // An invalid native unit in the tail reaches the binary (and its
    // launch of the built program) without lossy replacement; the
    // built program records its exit status either way.
    let argv: Vec<OsString> = vec![
        OsString::from("run"),
        OsString::from(path.as_str()),
        OsString::from("--"),
        invalid_native_unit(),
        OsString::from("a b"),
    ];
    let output = yom_os(&argv);
    assert_eq!(output.status.code(), Some(7), "{}", stderr(&output));
    assert_eq!(stdout(&output), "ran\n");
    assert_eq!(stderr(&output), "");

    // A `--` before the source only ends `yom` options: a source file
    // literally named `--json` still runs, and the post-source `--`
    // starts its program tail.
    temp.write(
        "--json",
        "fn main() -> int:\n    print(\"dash\")\n    return 3\n",
    );
    let output = yom_in(temp.path(), &["run", "--", "--json", "--", "x"]);
    assert_eq!(output.status.code(), Some(3), "{}", stderr(&output));
    assert_eq!(stdout(&output), "dash\n");
    assert_eq!(stderr(&output), "");
}

#[test]
fn run_tail_usage_errors_never_launch_the_program() {
    let temp = TempDir::new("run-tail-errors");
    let source = temp.write("main.yom", "fn main():\n    print(\"ran\")\n");
    let path = source.to_string_lossy().into_owned();

    // Missing source, with and without a pre-source delimiter. In
    // JSON mode the error stays on stdout with empty stderr.
    for argv in [vec!["run"], vec!["run", "--"]] {
        let output = yom(&argv);
        assert_eq!(output.status.code(), Some(2), "args: {argv:?}");
        assert_eq!(stdout(&output), "", "args: {argv:?}");
        assert!(
            stderr(&output).contains("missing source file"),
            "args: {argv:?}: {}",
            stderr(&output)
        );
    }
    let output = yom(&["run", "--json", "--"]);
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(stderr(&output), "");
    assert_eq!(parse_json(&output)["diagnostics"][0]["code"], "E0002");

    // Extra positionals before any post-source delimiter are usage
    // errors — including after a pre-source `--`, and including one
    // that appears before a later delimiter.
    for argv in [
        vec!["run", path.as_str(), "extra"],
        vec!["run", "--", path.as_str(), "extra"],
        vec!["run", path.as_str(), "extra", "--", "x"],
    ] {
        let output = yom(&argv);
        assert_eq!(output.status.code(), Some(2), "args: {argv:?}");
        assert_eq!(stdout(&output), "", "args: {argv:?}");
        assert!(
            stderr(&output).contains("unexpected argument `extra`"),
            "args: {argv:?}: {}",
            stderr(&output)
        );
    }

    // After a pre-source `--`, `--json` names a (missing) source file
    // rather than enabling JSON output.
    let output = yom_in(temp.path(), &["run", "--", "--json"]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(stdout(&output), "");
    assert!(stderr(&output).contains("error[E0100]"));

    // An invalid native unit as an extra positional is a usage error,
    // not a lossy-conversion panic.
    let argv: Vec<OsString> = vec![
        OsString::from("run"),
        OsString::from(path.as_str()),
        invalid_native_unit(),
    ];
    let output = yom_os_in(temp.path(), &argv);
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(stdout(&output), "");
    assert!(stderr(&output).contains("error[E0002]"));
}

#[test]
fn check_accepts_valid_contract_fixtures_and_reports_contract_codes() {
    for relative in [
        "valid/withdraw.yom",
        "valid/void_contracts.yom",
        "valid/early_return.yom",
        "valid/contracts_only.yom",
    ] {
        let source = contract_fixture(relative);
        let output = yom(&["check", "--json", &source]);
        assert_eq!(
            output.status.code(),
            Some(0),
            "{relative}: {}",
            stderr(&output)
        );
        assert_eq!(stderr(&output), "");
        assert_eq!(parse_json(&output)["diagnostics"], Value::Array(Vec::new()));
    }

    for (relative, code) in [
        ("invalid/old_capture_p1.yom", "E2019"),
        ("invalid/result_in_requires.yom", "E2014"),
        ("invalid/non_bool_requires.yom", "E2012"),
        ("invalid/print_in_ensures.yom", "E2013"),
        ("invalid/requires_after_ensures.yom", "E1106"),
        ("invalid/member_access_in_contract.yom", "E2007"),
    ] {
        let source = contract_fixture(relative);
        let output = yom(&["check", "--json", &source]);
        assert_eq!(output.status.code(), Some(1), "{relative}");
        assert_eq!(stderr(&output), "");
        let parsed = parse_json(&output);
        assert_eq!(
            parsed["diagnostics"].as_array().expect("diagnostics").len(),
            1,
            "{relative}"
        );
        assert_eq!(parsed["diagnostics"][0]["code"], code, "{relative}");
    }
}

#[test]
fn run_reports_contract_violations_with_exact_function_and_span() {
    let precondition = fixture("invalid/contract_precondition_fail.yom");
    let output = yom(&["run", &precondition]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(stdout(&output), "before\n");
    assert_eq!(
        stderr(&output),
        "fatal error: precondition failed in function `withdraw` at line 3, column 5\n"
    );

    let postcondition = fixture("invalid/contract_postcondition_fail.yom");
    let output = yom(&["run", &postcondition]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(stdout(&output), "start\n");
    assert_eq!(
        stderr(&output),
        "fatal error: postcondition failed in function `broken` at line 4, column 5\n"
    );
}

#[test]
fn test_command_isolates_contract_failures_and_reports_spans() {
    let temp = TempDir::new("cli-contracts");
    let source = temp.write(
        "tests.yom",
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
    );
    let path = source.to_string_lossy().into_owned();

    let human = yom(&["test", &path]);
    assert_eq!(human.status.code(), Some(1));
    let out = stdout(&human);
    assert!(out.contains("test \"passes\" ... ok"), "{out}");
    assert!(out.contains("test \"contract fails\" ... FAILED"), "{out}");
    assert!(out.contains("test \"still runs\" ... ok"), "{out}");
    assert!(
        out.contains("test result: FAILED. 2 passed; 1 failed"),
        "{out}"
    );
    let err = stderr(&human);
    assert!(err.contains("test \"contract fails\" failed:"), "{err}");
    assert!(
        err.contains("precondition failed in function `positive` at line 2, column 5"),
        "{err}"
    );

    let json = yom(&["test", "--json", &path]);
    assert_eq!(json.status.code(), Some(1));
    assert_eq!(stderr(&json), "");
    let parsed = parse_json(&json);
    assert_eq!(parsed["passed"], 2);
    assert_eq!(parsed["failed"], 1);
    let tests = parsed["tests"].as_array().expect("tests");
    assert_eq!(tests[1]["status"], "failed");
    assert!(
        tests[1]["message"]
            .as_str()
            .expect("message")
            .contains("precondition failed in function `positive` at line 2, column 5")
    );
    assert_eq!(tests[2]["status"], "passed");
}

#[test]
fn help_command_terminates_options_with_double_dash() {
    let after_double_dash = yom(&["help", "--", "--json"]);
    assert_eq!(after_double_dash.status.code(), Some(2));
    assert_eq!(stdout(&after_double_dash), "");
    assert_eq!(
        stderr(&after_double_dash),
        "error[E0002]: unknown command `--json`; run `yom --help` for usage\n"
    );

    let target_after_double_dash = yom(&["help", "--", "check"]);
    let direct = yom(&["help", "check"]);
    assert_eq!(target_after_double_dash.status.code(), Some(0));
    assert_eq!(stderr(&target_after_double_dash), "");
    assert_eq!(stdout(&target_after_double_dash), stdout(&direct));

    let unknown_option = yom(&["help", "--bogus"]);
    assert_eq!(unknown_option.status.code(), Some(2));
    assert_eq!(stdout(&unknown_option), "");
    assert_eq!(
        stderr(&unknown_option),
        "error[E0002]: unknown option `--bogus` for `yom help`; run `yom --help` for usage\n"
    );

    let json = yom(&["help", "--bogus", "--json"]);
    assert_eq!(json.status.code(), Some(2));
    assert_eq!(stderr(&json), "");
    let parsed: Value = serde_json::from_str(&stdout(&json)).expect("stdout is valid JSON");
    assert_eq!(parsed["diagnostics"][0]["code"], "E0002");
    assert_eq!(
        parsed["diagnostics"][0]["message"],
        "unknown option `--bogus` for `yom help`; run `yom --help` for usage"
    );
}

#[test]
fn misplaced_help_arguments_are_usage_errors() {
    let help_unknown = yom(&["help", "bogus"]);
    assert_eq!(help_unknown.status.code(), Some(2));
    assert_eq!(stdout(&help_unknown), "");
    assert_eq!(
        stderr(&help_unknown),
        "error[E0002]: unknown command `bogus`; run `yom --help` for usage\n"
    );

    let help_extra = yom(&["help", "check", "extra"]);
    assert_eq!(help_extra.status.code(), Some(2));
    assert_eq!(stdout(&help_extra), "");
    assert_eq!(
        stderr(&help_extra),
        "error[E0002]: unexpected argument `extra` after `yom help`; run `yom --help` for usage\n"
    );

    let version_extra = yom(&["--version", "extra"]);
    assert_eq!(version_extra.status.code(), Some(2));
    assert_eq!(stdout(&version_extra), "");
    assert_eq!(
        stderr(&version_extra),
        "error[E0002]: unexpected argument `extra` after `--version`; run `yom --help` for usage\n"
    );
}

#[test]
fn shadow_warning_succeeds_in_text_and_json_with_artifact() {
    // P3.25: `W2001` exits 0, carries rename guidance in both
    // renderings, and never blocks the build or the program output.
    let temp = TempDir::new("shadow-warning");
    let source = temp.write(
        "shadow.yom",
        concat!(
            "fn main():\n",
            "    let values: [int; 2] = [1, 2]\n",
            "    print(len(values))\n",
            "    let len = 100\n",
            "    print(len + len)\n",
        ),
    );
    let source_path = source.to_string_lossy().into_owned();

    let check = yom(&["check", &source_path]);
    assert_eq!(check.status.code(), Some(0), "{}", stderr(&check));
    assert_eq!(stdout(&check), "");
    let rendered = stderr(&check);
    assert!(rendered.contains("warning[W2001]"), "{rendered}");
    assert!(rendered.contains("hides the built-in `len`"), "{rendered}");
    assert!(
        rendered.contains("consider renaming this declaration"),
        "{rendered}"
    );

    let check_json = yom(&["check", "--json", &source_path]);
    assert_eq!(check_json.status.code(), Some(0), "{}", stderr(&check_json));
    assert_eq!(stderr(&check_json), "");
    let parsed = parse_json(&check_json);
    let diagnostics = parsed["diagnostics"].as_array().expect("diagnostics");
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0]["code"], "W2001");
    assert_eq!(diagnostics[0]["severity"], "warning");
    assert!(
        diagnostics[0]["message"]
            .as_str()
            .expect("message")
            .contains("renaming"),
        "{parsed}"
    );

    let output = temp.join("shadow-bin");
    let output_path = output.to_string_lossy().into_owned();
    let build = yom(&["build", "-o", &output_path, &source_path]);
    assert_eq!(build.status.code(), Some(0), "{}", stderr(&build));
    assert!(stdout(&build).contains("built"), "{}", stdout(&build));
    assert!(
        stderr(&build).contains("warning[W2001]"),
        "{}",
        stderr(&build)
    );
    assert!(output.is_file());

    let json_output = temp.join("shadow-json-bin");
    let json_output_path = json_output.to_string_lossy().into_owned();
    let build_json = yom(&["build", "--json", "-o", &json_output_path, &source_path]);
    assert_eq!(build_json.status.code(), Some(0), "{}", stderr(&build_json));
    assert_eq!(stderr(&build_json), "");
    let parsed = parse_json(&build_json);
    assert_eq!(parsed["diagnostics"][0]["code"], "W2001");
    assert_eq!(parsed["diagnostics"][0]["severity"], "warning");
    assert!(json_output.is_file());

    let run = yom(&["run", &source_path]);
    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    assert_eq!(stdout(&run), "2\n200\n");
    assert!(stderr(&run).contains("warning[W2001]"), "{}", stderr(&run));

    // `yom test` keeps its report and exit code; the warning rides
    // along on stderr.
    let test_source = temp.write(
        "shadow_test.yom",
        "test \"shadow\":\n    let len = 100\n    assert len + len == 200\n",
    );
    let test_path = test_source.to_string_lossy().into_owned();
    let test = yom(&["test", &test_path]);
    assert_eq!(test.status.code(), Some(0), "{}", stderr(&test));
    assert!(
        stdout(&test).contains("test result: ok. 1 passed; 0 failed"),
        "{}",
        stdout(&test)
    );
    assert!(
        stderr(&test).contains("warning[W2001]"),
        "{}",
        stderr(&test)
    );
}

#[test]
fn builtin_type_name_is_an_error_with_no_artifact() {
    let temp = TempDir::new("builtin-type");
    let source = temp.write(
        "bad.yom",
        "struct int:\n    value: int\nfn main():\n    let x = 1\n",
    );
    let source_path = source.to_string_lossy().into_owned();

    let check = yom(&["check", &source_path]);
    assert_eq!(check.status.code(), Some(1));
    assert_eq!(stdout(&check), "");
    assert!(
        stderr(&check).contains("error[E2023]"),
        "{}",
        stderr(&check)
    );

    let output = temp.join("bad-bin");
    let output_path = output.to_string_lossy().into_owned();
    let build_json = yom(&["build", "--json", "-o", &output_path, &source_path]);
    assert_eq!(build_json.status.code(), Some(1));
    assert_eq!(stderr(&build_json), "");
    let parsed = parse_json(&build_json);
    assert_eq!(parsed["diagnostics"][0]["code"], "E2023");
    assert_eq!(parsed["diagnostics"][0]["severity"], "error");
    assert!(!output.exists());
}
