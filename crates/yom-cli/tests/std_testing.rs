//! Bundled `std.testing` CLI tests (ADR-017, P3.28; caller locations
//! and actual/expected values under ADR-027, P3.40): human and JSON
//! test reports for passing, multi-import and failing helpers, plus
//! the `E2010` wrong-arity diagnostic with entry-file identity.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;

static COUNTER: AtomicU64 = AtomicU64::new(0);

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

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("fixtures")
        .join("phase-3")
        .join("std_testing")
}

fn fixture(name: &str) -> String {
    fixtures_dir().join(name).to_string_lossy().into_owned()
}

/// 1-based line/column of `needle` (a qualified assertion call) in
/// `source`. The fixtures are ASCII, so byte and character columns
/// agree; the column is the call's first character.
fn call_position(source: &str, needle: &str) -> (usize, usize) {
    let start = source
        .find(needle)
        .unwrap_or_else(|| panic!("{needle:?} in fixture source"));
    let line = source[..start].matches('\n').count() + 1;
    let line_start = source[..start].rfind('\n').map_or(0, |index| index + 1);
    (line, start - line_start + 1)
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "yom-cli-std-testing-{label}-{}-{counter}",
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

fn parse_json(output: &Output) -> Value {
    serde_json::from_str(&stdout(output)).expect("stdout is valid JSON")
}

#[test]
fn test_command_reports_passing_and_multi_import_helpers() {
    let test = yom(&["test", &fixture("valid.yom")]);
    assert_eq!(test.status.code(), Some(0), "{}", stderr(&test));
    let out = stdout(&test);
    assert!(
        out.contains("test \"integer assertions pass\" ... ok"),
        "{out}"
    );
    assert!(out.contains("test result: ok. 1 passed; 0 failed"), "{out}");
    assert_eq!(stderr(&test), "");

    let test_json = yom(&["test", "--json", &fixture("valid.yom")]);
    assert_eq!(test_json.status.code(), Some(0), "{}", stderr(&test_json));
    let parsed = parse_json(&test_json);
    assert_eq!(parsed["passed"], 1);
    assert_eq!(parsed["failed"], 0);
    assert_eq!(parsed["tests"][0]["name"], "integer assertions pass");
    assert_eq!(parsed["tests"][0]["status"], "passed");
    assert_eq!(parsed["tests"][0]["message"], Value::Null);

    // Simultaneous `std.math` and `std.testing` imports in run and test.
    let multi = fixture("valid_multi_import.yom");
    let run = yom(&["run", &multi]);
    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    assert_eq!(stdout(&run), "4\n");

    let test = yom(&["test", &multi]);
    assert_eq!(test.status.code(), Some(0), "{}", stderr(&test));
    let out = stdout(&test);
    assert!(
        out.contains("test \"math and testing compose\" ... ok"),
        "{out}"
    );
    assert!(out.contains("test result: ok. 1 passed; 0 failed"), "{out}");
}

#[test]
fn test_command_reports_failures_at_the_caller_location_with_values() {
    let cases = [
        (
            "failing_eq.yom",
            "equal assertion fails",
            "testing.assert_eq_int(3, 4)",
            "actual 3, expected 4",
        ),
        (
            "failing_ne.yom",
            "not-equal assertion fails",
            "testing.assert_ne_int(3, 3)",
            "actual 3, expected different from 3",
        ),
    ];
    for (name, test_name, needle, detail) in cases {
        let source = fs::read_to_string(fixtures_dir().join(name)).expect("fixture source");
        let (line, column) = call_position(&source, needle);
        let expected_location =
            format!("assertion failed at line {line}, column {column}: {detail}");

        let test = yom(&["test", &fixture(name)]);
        assert_eq!(test.status.code(), Some(1), "{name}");
        let out = stdout(&test);
        assert!(
            out.contains(&format!("test \"{test_name}\" ... FAILED")),
            "{name}: {out}"
        );
        assert!(
            out.contains("test result: FAILED. 0 passed; 1 failed"),
            "{name}: {out}"
        );
        let err = stderr(&test);
        assert!(
            err.contains(&format!("test \"{test_name}\" failed:")),
            "{name}: {err}"
        );
        assert!(err.contains(&expected_location), "{name}: {err}");

        let test_json = yom(&["test", "--json", &fixture(name)]);
        assert_eq!(test_json.status.code(), Some(1), "{name}");
        let parsed = parse_json(&test_json);
        assert_eq!(parsed["passed"], 0, "{name}");
        assert_eq!(parsed["failed"], 1, "{name}");
        assert_eq!(parsed["tests"][0]["name"], test_name, "{name}");
        assert_eq!(parsed["tests"][0]["status"], "failed", "{name}");
        let message = parsed["tests"][0]["message"]
            .as_str()
            .expect("failure message");
        assert!(message.contains(&expected_location), "{name}: {message}");
    }
}

#[test]
fn check_reports_wrong_arity_with_entry_file_identity_and_no_artifact() {
    let wrong = fixture("wrong_arity.yom");
    let check = yom(&["check", "--json", &wrong]);
    assert_eq!(check.status.code(), Some(1));
    let parsed = parse_json(&check);
    let diagnostics = parsed["diagnostics"].as_array().expect("diagnostics");
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0]["code"], "E2010");
    assert_eq!(diagnostics[0]["severity"], "error");
    assert_eq!(diagnostics[0]["span"]["file"], wrong);

    let temp = TempDir::new("wrong-arity");
    let artifact = temp.join("program");
    let build = yom(&[
        "build",
        "-o",
        artifact.to_str().expect("utf8"),
        &fixture("wrong_arity.yom"),
    ]);
    assert_eq!(build.status.code(), Some(1));
    assert!(!artifact.exists(), "no artifact on error");
}
