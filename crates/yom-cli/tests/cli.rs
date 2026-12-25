//! Integration tests that execute the `yom` binary and check streams and exit codes.

use std::process::{Command, Output};

use serde_json::Value;
use yom_test_support::assert_snapshot;

const SNAPSHOT_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/snapshots");
const DOCUMENTED_COMMANDS: [&str; 7] = ["check", "build", "run", "test", "new", "fmt", "inspect"];

fn yom(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_yom"))
        .args(args)
        .output()
        .expect("failed to execute yom binary")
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
        assert!(
            stdout(&output).contains(&format!("Usage: yom {command} [OPTIONS]")),
            "command: {command}"
        );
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
fn documented_commands_fail_explicitly_in_human_mode() {
    for command in DOCUMENTED_COMMANDS {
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

    let build = yom(&["build"]);
    assert_snapshot(SNAPSHOT_DIR, "unimplemented_build.txt", &stderr(&build));
}

#[test]
fn unimplemented_commands_fail_explicitly_in_json_mode() {
    let output = yom(&["check", "--json"]);
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(stderr(&output), "");
    let json = stdout(&output);
    assert_snapshot(SNAPSHOT_DIR, "unimplemented_check.json", &json);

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
fn unimplemented_commands_with_path_arguments_still_fail_explicitly() {
    let human = yom(&["build", "src/main.yom"]);
    assert_eq!(human.status.code(), Some(2));
    assert_eq!(stdout(&human), "");
    assert!(stderr(&human).contains("error[E0001]"));
    assert!(stderr(&human).contains("command `build` is not implemented yet"));

    let json = yom(&["build", "--json", "src/main.yom"]);
    assert_eq!(json.status.code(), Some(2));
    assert_eq!(stderr(&json), "");
    let parsed: Value = serde_json::from_str(&stdout(&json)).expect("stdout is valid JSON");
    assert_eq!(parsed["diagnostics"][0]["code"], "E0001");
}

#[test]
fn double_dash_stops_option_parsing() {
    let output = yom(&["check", "--", "--json"]);
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(stdout(&output), "");
    assert!(stderr(&output).starts_with("error[E0001]: command `check` is not implemented yet"));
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
