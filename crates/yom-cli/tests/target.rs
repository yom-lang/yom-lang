//! CLI target fixtures: native output naming, explicit `-o` paths
//! (including spaces), the addition test through `yom test`, and proof that
//! no target flag was introduced.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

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

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).expect("output is valid UTF-8")
}

fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).expect("output is valid UTF-8")
}

fn hello_fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("fixtures")
        .join("phase-1")
        .join("valid")
        .join("hello.yom")
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "yom-cli-target-{label}-{}-{counter}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("temp dir creates");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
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

#[test]
fn default_build_uses_the_host_target_path_and_runs() {
    let temp = TempDir::new("default");
    let source = hello_fixture();
    let build = yom_in(temp.path(), &["build", source.to_str().expect("utf8 path")]);
    assert_eq!(build.status.code(), Some(0), "{}", stderr(&build));
    let relative = if cfg!(windows) {
        r"target\x86_64-pc-windows-msvc\debug\hello.exe"
    } else {
        "target/x86_64-unknown-linux-gnu/debug/hello"
    };
    let expected = temp.join(relative);
    assert!(expected.is_file(), "{}", expected.display());
    assert_eq!(stdout(&build), format!("built {relative}\n"));
    let run = Command::new(&expected).output().expect("run built binary");
    assert!(run.status.success());
    assert_eq!(stdout(&run), "Yom\nYom\nYom\n");
}

#[test]
fn explicit_output_with_spaces_is_used_unchanged() {
    let temp = TempDir::new("spaces");
    let dir = temp.join("output dir");
    fs::create_dir_all(&dir).expect("output dir creates");
    let output = dir.join(format!("hello bin{}", std::env::consts::EXE_SUFFIX));
    let source = hello_fixture();
    let build = yom(&[
        "build",
        "-o",
        output.to_str().expect("utf8 path"),
        source.to_str().expect("utf8 path"),
    ]);
    assert_eq!(build.status.code(), Some(0), "{}", stderr(&build));
    assert_eq!(stdout(&build), format!("built {}\n", output.display()));
    assert!(output.is_file());
    assert_eq!(fs::read_dir(&dir).expect("output files").count(), 1);
    let run = Command::new(&output).output().expect("run built binary");
    assert!(run.status.success());
    assert_eq!(stdout(&run), "Yom\nYom\nYom\n");
}

#[test]
fn addition_test_passes_through_the_test_command() {
    let temp = TempDir::new("addition");
    let source = temp.join("addition.yom");
    fs::write(
        &source,
        concat!(
            "fn add(a: int, b: int) -> int:\n",
            "    return a + b\n",
            "\n",
            "test \"addition\":\n",
            "    assert add(1, 2) == 3\n",
        ),
    )
    .expect("source writes");
    let output = yom(&["test", source.to_str().expect("utf8 path")]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(stdout(&output).contains("test \"addition\" ... ok"));
    assert!(stdout(&output).contains("test result: ok. 1 passed; 0 failed"));
}

#[test]
fn no_target_flag_was_introduced() {
    let temp = TempDir::new("no-flag");
    let source = hello_fixture();
    let build = yom_in(
        temp.path(),
        &[
            "build",
            "--target",
            "x86_64-pc-windows-msvc",
            source.to_str().expect("utf8 path"),
        ],
    );
    assert_eq!(build.status.code(), Some(2));
    assert_eq!(stdout(&build), "");
    let rendered = stderr(&build);
    assert!(rendered.contains("error[E0002]"), "{rendered}");
    assert!(rendered.contains("unknown option `--target`"), "{rendered}");
    assert!(
        !temp.path().join("target").exists(),
        "a rejected flag must create no build output"
    );
}
