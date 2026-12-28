//! Bundled-import CLI tests (ADR-015, P3.26): check/run/build/test on
//! the ADR example, JSON diagnostics with separate file identity, a
//! warning that still succeeds, and a conflicting working-directory
//! `std/math.yom` that must be ignored.

use std::fs;
use std::path::{Path, PathBuf};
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

fn yom_in(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_yom"))
        .current_dir(dir)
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

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("fixtures")
        .join("phase-3")
        .join("modules")
}

fn fixture(name: &str) -> String {
    fixtures_dir().join(name).to_string_lossy().into_owned()
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "yom-cli-modules-{label}-{}-{counter}",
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
fn check_run_build_and_test_on_the_adr_example() {
    let valid = fixture("valid.yom");

    let check = yom(&["check", &valid]);
    assert_eq!(check.status.code(), Some(0), "{}", text(&check.stderr));
    assert_eq!(stdout(&check), "");

    let run = yom(&["run", &valid]);
    assert_eq!(run.status.code(), Some(0), "{}", text(&run.stderr));
    assert_eq!(stdout(&run), "3\n-2\n");

    let temp = TempDir::new("build");
    let executable = temp.join(&format!("program{}", std::env::consts::EXE_SUFFIX));
    let build = yom(&["build", "-o", executable.to_str().expect("utf8"), &valid]);
    assert_eq!(build.status.code(), Some(0), "{}", text(&build.stderr));
    assert!(executable.exists());
    let ran = Command::new(&executable).output().expect("runs");
    assert_eq!(ran.status.code(), Some(0));
    assert_eq!(text(&ran.stdout), "3\n-2\n");

    let test = yom(&["test", &fixture("test_runner.yom")]);
    assert_eq!(test.status.code(), Some(0), "{}", text(&test.stderr));
    let out = stdout(&test);
    assert!(
        out.contains("test \"min picks the smaller\" ... ok"),
        "{out}"
    );
    assert!(
        out.contains("test \"max handles extremes\" ... ok"),
        "{out}"
    );
    assert!(out.contains("test result: ok. 2 passed; 0 failed"), "{out}");

    let test_json = yom(&["test", "--json", &fixture("test_runner.yom")]);
    assert_eq!(test_json.status.code(), Some(0));
    let parsed = parse_json(&test_json);
    assert_eq!(parsed["passed"], 2);
    assert_eq!(parsed["failed"], 0);
}

#[test]
fn negative_json_diagnostic_carries_entry_file_identity() {
    let missing = fixture("missing_module.yom");
    let check = yom(&["check", "--json", &missing]);
    assert_eq!(check.status.code(), Some(1));
    let parsed = parse_json(&check);
    let diagnostics = parsed["diagnostics"].as_array().expect("diagnostics");
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0]["code"], "E2024");
    assert_eq!(diagnostics[0]["severity"], "error");
    assert_eq!(diagnostics[0]["span"]["file"], missing);

    let temp = TempDir::new("negative-build");
    let artifact = temp.join("program");
    let build = yom(&[
        "build",
        "-o",
        artifact.to_str().expect("utf8"),
        &fixture("wrong_arg_type.yom"),
    ]);
    assert_eq!(build.status.code(), Some(1));
    assert!(!artifact.exists(), "no artifact on error");
}

#[test]
fn warning_still_succeeds_with_json_severity() {
    let check = yom(&["check", "--json", &fixture("warning_shadow.yom")]);
    assert_eq!(check.status.code(), Some(0), "{}", text(&check.stderr));
    let parsed = parse_json(&check);
    let diagnostics = parsed["diagnostics"].as_array().expect("diagnostics");
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0]["code"], "W2001");
    assert_eq!(diagnostics[0]["severity"], "warning");

    let run = yom(&["run", &fixture("warning_shadow.yom")]);
    assert_eq!(run.status.code(), Some(0));
    assert_eq!(stdout(&run), "8\n");
}

#[test]
fn conflicting_working_directory_module_is_ignored() {
    // A poisoned `std/math.yom` in the working directory (invalid
    // syntax, wrong answers) must never be consulted: only the bundled
    // catalog entry loads.
    let temp = TempDir::new("cwd-poison");
    let poison_dir = temp.join("std");
    fs::create_dir_all(&poison_dir).expect("poison dir creates");
    fs::write(
        poison_dir.join("math.yom"),
        "pub fn min(a: int, b: int) -> int:\n    return 999\nthis is not valid yom at all\n",
    )
    .expect("poison writes");

    let run = yom_in(&temp.path, &["run", &fixture("valid.yom")]);
    assert_eq!(run.status.code(), Some(0), "{}", text(&run.stderr));
    assert_eq!(stdout(&run), "3\n-2\n");
}
