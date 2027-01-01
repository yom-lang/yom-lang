//! Alpha 5 Stage 7 task-manager acceptance application.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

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

fn run_command(executable: &Path, dir: &Path, args: &[&str], expected: &str) {
    let output = Command::new(executable)
        .current_dir(dir)
        .env("TASK_MANAGER_FILE", "雪 tasks.csv")
        .args(args)
        .output()
        .expect("task manager runs");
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

    let first_exe = temp.path.join(executable_name());
    let second_exe = temp.path.join("second-task-manager");
    for output in [&first_exe, &second_exe] {
        let build = Command::new(yom)
            .args(["build", "-o"])
            .arg(output)
            .arg(&main)
            .output()
            .expect("yom build runs");
        assert_eq!(build.status.code(), Some(0), "{build:?}");
        assert!(build.stderr.is_empty(), "{build:?}");
    }

    let store = temp.path.join("雪 tasks.csv");
    run_command(
        &first_exe,
        &temp.path,
        &["list"],
        "No tasks.\n0 open, 0 done\n",
    );
    assert!(!store.exists(), "listing must not create the data file");

    run_command(
        &first_exe,
        &temp.path,
        &["add", "Write release notes", "2"],
        "Added task 1.\n",
    );
    run_command(
        &first_exe,
        &temp.path,
        &["add", "Ship \"v1\", carefully", "3"],
        "Added task 2.\n",
    );
    run_command(
        &first_exe,
        &temp.path,
        &["add", "Buy milk", "1"],
        "Added task 3.\n",
    );
    assert_eq!(
        fs::read_to_string(&store).expect("store readable"),
        "1,Write release notes,0,2\n2,\"Ship \"\"v1\"\", carefully\",0,3\n3,Buy milk,0,1"
    );

    run_command(
        &first_exe,
        &temp.path,
        &["add", "   ", "2"],
        "A task title is required.\n",
    );
    run_command(
        &first_exe,
        &temp.path,
        &["add", "Bad priority", "4"],
        "Priority must be an integer from 1 to 3.\n",
    );
    assert_eq!(
        fs::read_to_string(&store).expect("store readable"),
        "1,Write release notes,0,2\n2,\"Ship \"\"v1\"\", carefully\",0,3\n3,Buy milk,0,1"
    );

    run_command(
        &first_exe,
        &temp.path,
        &["list"],
        concat!(
            "#1 [ ] P2 Write release notes\n",
            "#2 [ ] P3 Ship \"v1\", carefully\n",
            "#3 [ ] P1 Buy milk\n",
            "3 open, 0 done\n"
        ),
    );
    run_command(
        &first_exe,
        &temp.path,
        &["done", "99"],
        "Task 99 not found.\n",
    );
    run_command(
        &first_exe,
        &temp.path,
        &["done", "abc"],
        "Task ID must be a positive integer.\n",
    );
    run_command(
        &first_exe,
        &temp.path,
        &["done", "2"],
        "Completed task 2.\n",
    );
    assert_eq!(
        fs::read_to_string(&store).expect("store readable"),
        "1,Write release notes,0,2\n2,\"Ship \"\"v1\"\", carefully\",1,3\n3,Buy milk,0,1"
    );
    run_command(
        &first_exe,
        &temp.path,
        &["done", "2"],
        "Task 2 is already done.\n",
    );
    run_command(
        &first_exe,
        &temp.path,
        &["search", "milk"],
        "#3 [ ] P1 Buy milk\n1 match(es).\n",
    );
    run_command(
        &first_exe,
        &temp.path,
        &["search", "Ship"],
        "#2 [x] P3 Ship \"v1\", carefully\n1 match(es).\n",
    );
    run_command(&first_exe, &temp.path, &["search", "zzz"], "0 match(es).\n");

    let stats = concat!(
        "Tasks: 3 total, 2 open, 1 done\n",
        "P1: 1\n",
        "P2: 1\n",
        "P3: 1\n",
        "Unique titles: 3\n",
        "Priority key sum: 6\n",
        "Highest priority: 3\n"
    );
    run_command(&first_exe, &temp.path, &["stats"], stats);
    run_command(&second_exe, &temp.path, &["stats"], stats);

    run_command(
        &first_exe,
        &temp.path,
        &["remove", "1"],
        "Removed task 1: Write release notes\n",
    );
    run_command(
        &first_exe,
        &temp.path,
        &["list"],
        concat!(
            "#2 [x] P3 Ship \"v1\", carefully\n",
            "#3 [ ] P1 Buy milk\n",
            "1 open, 1 done\n"
        ),
    );
    run_command(
        &first_exe,
        &temp.path,
        &["remove", "99"],
        "Task 99 not found.\n",
    );
    run_command(
        &first_exe,
        &temp.path,
        &["unknown"],
        "Usage: task add TITLE PRIORITY | list | done ID | remove ID | search TEXT | stats\n",
    );
    run_command(
        &first_exe,
        &temp.path,
        &[],
        "Usage: task add TITLE PRIORITY | list | done ID | remove ID | search TEXT | stats\n",
    );

    fs::write(&store, "bad").expect("corrupt store writes");
    run_command(
        &first_exe,
        &temp.path,
        &["list"],
        "Invalid saved task file.\n",
    );
    assert_eq!(fs::read_to_string(&store).expect("store readable"), "bad");

    let run = Command::new(yom)
        .current_dir(&temp.path)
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
