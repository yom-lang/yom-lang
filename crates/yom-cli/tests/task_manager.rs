//! Alpha 5 Stage 7 task-manager acceptance application.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use task_manager_fixture::{
    make_readonly, permission_failure_is_enforced, restore_permissions, run_task_manager_scenario,
};

mod task_manager_fixture {
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../yom-driver/tests/fixtures/task_manager.rs"
    ));
}

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "yom-task-manager-{label}-{}-{counter}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("temp dir creates");
        Self { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn example_main() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/task_manager/src/main.yom")
}

fn executable_name() -> &'static str {
    if cfg!(windows) {
        "task_manager.exe"
    } else {
        "task_manager"
    }
}

#[cfg(unix)]
fn invalid_env_value() -> OsString {
    use std::os::unix::ffi::OsStringExt;
    OsString::from_vec(vec![0xff])
}

#[cfg(windows)]
fn invalid_env_value() -> OsString {
    use std::os::windows::ffi::OsStringExt;
    OsString::from_wide(&[0xd800])
}

fn run_program(executable: &Path, dir: &Path, env_file: Option<&OsStr>, args: &[&str]) -> Output {
    let mut command = Command::new(executable);
    command.current_dir(dir).args(args);
    match env_file {
        Some(value) => {
            command.env("TASK_MANAGER_FILE", value);
        }
        None => {
            command.env_remove("TASK_MANAGER_FILE");
        }
    }
    command.output().expect("task manager runs")
}

fn run_command(
    executable: &Path,
    dir: &Path,
    env_file: Option<&OsStr>,
    args: &[&str],
    expected: &str,
) {
    let output = run_program(executable, dir, env_file, args);
    assert_eq!(
        output.status.code(),
        Some(0),
        "args {args:?}: stdout {:?}, stderr {:?}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout).expect("utf8 stdout"),
        expected,
        "args {args:?}"
    );
    assert!(
        output.stderr.is_empty(),
        "args {args:?}: {:?}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn build_project(yom: &str, main: &Path, dir: &Path, name: &str) -> PathBuf {
    let executable = dir.join(name);
    let build = Command::new(yom)
        .args(["build", "-o"])
        .arg(&executable)
        .arg(main)
        .output()
        .expect("yom build runs");
    assert_eq!(
        build.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );
    assert!(build.stderr.is_empty(), "{build:?}");
    executable
}

fn scenario_with_env_file(executable: &Path, dir: &Path) {
    fs::create_dir_all(dir).expect("scenario dir creates");
    let store = dir.join("雪 tasks.csv");
    run_task_manager_scenario(
        |args| {
            let output = run_program(executable, dir, Some(OsStr::new("雪 tasks.csv")), args);
            assert_eq!(
                output.status.code(),
                Some(0),
                "args {args:?}: {:?}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(
                output.stderr.is_empty(),
                "args {args:?}: {:?}",
                String::from_utf8_lossy(&output.stderr)
            );
            String::from_utf8(output.stdout).expect("utf8 stdout")
        },
        &store,
    );
}

#[test]
fn task_manager_project_checks_tests_builds_and_persists() {
    let temp = TempDir::new("cli");
    let main = example_main();
    let yom = env!("CARGO_BIN_EXE_yom");

    let check = Command::new(yom)
        .args(["check"])
        .arg(&main)
        .output()
        .expect("yom check runs");
    assert_eq!(check.status.code(), Some(0), "{check:?}");
    assert!(check.stdout.is_empty(), "{check:?}");
    assert!(check.stderr.is_empty(), "{check:?}");

    let tests = Command::new(yom)
        .args(["test"])
        .arg(&main)
        .output()
        .expect("yom test runs");
    assert_eq!(tests.status.code(), Some(0), "{tests:?}");
    let test_stdout = String::from_utf8(tests.stdout).expect("utf8 test stdout");
    assert!(test_stdout.contains("2 passed"), "{test_stdout:?}");

    let first_exe = build_project(yom, &main, &temp.path, executable_name());
    let second_exe = build_project(yom, &main, &temp.path, "second-task-manager");

    scenario_with_env_file(&first_exe, &temp.path.join("first"));
    scenario_with_env_file(&second_exe, &temp.path.join("second"));

    let cross_dir = temp.path.join("cross");
    fs::create_dir_all(&cross_dir).unwrap();
    let shared = Some(OsStr::new("雪 tasks.csv"));
    run_command(
        &first_exe,
        &cross_dir,
        shared,
        &["add", "Shared task", "2"],
        "Added task 1.\n",
    );
    run_command(
        &second_exe,
        &cross_dir,
        shared,
        &["done", "1"],
        "Completed task 1.\n",
    );
    run_command(
        &first_exe,
        &cross_dir,
        shared,
        &["list"],
        "#1 [x] P2 Shared task\n0 open, 1 done\n",
    );
    assert_eq!(
        fs::read_to_string(cross_dir.join("雪 tasks.csv")).unwrap(),
        "1,Shared task,1,2"
    );

    let default_dir = temp.path.join("default");
    fs::create_dir_all(&default_dir).unwrap();
    run_command(
        &first_exe,
        &default_dir,
        None,
        &["list"],
        "No tasks.\n0 open, 0 done\n",
    );
    assert!(!default_dir.join("tasks.csv").exists());
    run_command(
        &first_exe,
        &default_dir,
        None,
        &["add", "Default task", "1"],
        "Added task 1.\n",
    );
    assert_eq!(
        fs::read_to_string(default_dir.join("tasks.csv")).unwrap(),
        "1,Default task,0,1"
    );
    run_command(
        &first_exe,
        &default_dir,
        None,
        &["list"],
        "#1 [ ] P1 Default task\n1 open, 0 done\n",
    );

    let empty_env_dir = temp.path.join("empty-env");
    fs::create_dir_all(&empty_env_dir).unwrap();
    run_command(
        &first_exe,
        &empty_env_dir,
        Some(OsStr::new("")),
        &["list"],
        "Invalid task file path.\n",
    );
    assert!(!empty_env_dir.join("tasks.csv").exists());

    let invalid_env_dir = temp.path.join("invalid-env");
    fs::create_dir_all(&invalid_env_dir).unwrap();
    let invalid_env = invalid_env_value();
    assert_eq!(
        run_program(&first_exe, &invalid_env_dir, Some(&invalid_env), &["list"]).stdout,
        b"Could not read TASK_MANAGER_FILE.\n"
    );
    assert!(!invalid_env_dir.join("tasks.csv").exists());

    if permission_failure_is_enforced(&temp.path.join("readonly-probe")) {
        let readonly_dir = temp.path.join("readonly");
        fs::create_dir_all(&readonly_dir).unwrap();
        let store = readonly_dir.join("雪 tasks.csv");
        run_command(
            &first_exe,
            &readonly_dir,
            shared,
            &["add", "Keep me", "2"],
            "Added task 1.\n",
        );
        let permissions = make_readonly(&store);
        let output = run_program(&first_exe, &readonly_dir, shared, &["remove", "1"]);
        assert_eq!(output.status.code(), Some(0));
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            "Cannot access the task file.\n"
        );
        assert_eq!(fs::read_to_string(&store).unwrap(), "1,Keep me,0,2");
        restore_permissions(&store, permissions);
    }

    let run_dir = temp.path.join("yom-run");
    fs::create_dir_all(&run_dir).unwrap();
    fs::write(run_dir.join("雪 tasks.csv"), "bad").unwrap();
    let run = Command::new(yom)
        .current_dir(&run_dir)
        .env("TASK_MANAGER_FILE", "雪 tasks.csv")
        .args(["run"])
        .arg(&main)
        .args(["--", "list"])
        .output()
        .expect("yom run runs");
    assert_eq!(run.status.code(), Some(0), "{run:?}");
    assert_eq!(
        String::from_utf8(run.stdout).expect("utf8 run stdout"),
        "Invalid saved task file.\n"
    );
}
