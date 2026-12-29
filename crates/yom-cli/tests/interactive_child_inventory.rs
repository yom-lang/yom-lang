//! End-to-end SQLite inventory report over ADR-031 interactive children.
//!
//! A detected Python 3 interpreter (absolute path, with `sqlite3`)
//! runs the persistent worker in `examples/sqlite_inventory`. The same
//! deterministic database is served three ways: the Python worker
//! directly as the protocol reference, the Yom program through the
//! native CLI (`yom run`), and the binary built by `yom build`. The
//! Yom legs must print each worker stderr note before the answer it
//! precedes, proving responses are consumed before the next request
//! is sent, then close stdin, consume the farewell, and finish.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

#[cfg(windows)]
const PYTHON_NAMES: &[&str] = &["python3.exe", "python.exe"];
#[cfg(not(windows))]
const PYTHON_NAMES: &[&str] = &["python3", "python"];

const EXPECTED_YOM: &str = concat!(
    "worker: total query ok\n",
    "Items: 4, units: 20\n",
    "worker: low query ok\n",
    "Low stock: LOW 5 Black tea=0,Sugar=3\n",
    "worker: value query ok\n",
    "Stock value: 130 dollars 80 cents\n",
    "worker: stdin closed\n",
    "Worker answered 3 requests\n",
    "Worker exited: 0\n",
);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "yom inventory child {label} {}-{counter}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("temp dir creates");
        Self { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn example_file(name: &str) -> PathBuf {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("examples")
        .join("sqlite_inventory")
        .join(name);
    assert!(path.is_file(), "example file missing: {}", path.display());
    path
}

fn usable_python(candidate: &Path) -> bool {
    // Require the marker so a Windows app-execution-alias stub that
    // exits without running the script never counts as usable.
    let output = Command::new(candidate)
        .args([
            "-c",
            "import sqlite3, sys; \
             assert sys.version_info >= (3, 8); print(\"yom-python-ok\")",
        ])
        .stdin(Stdio::null())
        .output();
    match output {
        Ok(output) => {
            output.status.success()
                && String::from_utf8_lossy(&output.stdout).trim() == "yom-python-ok"
        }
        Err(_) => false,
    }
}

/// Finds an absolute Python 3 executable with `sqlite3`, or fails
/// clearly. `YOM_PYTHON3` overrides the `PATH` search.
fn python3() -> PathBuf {
    if let Ok(override_path) = std::env::var("YOM_PYTHON3") {
        let candidate = PathBuf::from(&override_path);
        assert!(
            candidate.is_absolute(),
            "YOM_PYTHON3 must be an absolute path, got {override_path}"
        );
        assert!(
            usable_python(&candidate),
            "YOM_PYTHON3={override_path} is not a usable Python 3 \
             interpreter with the sqlite3 module"
        );
        return candidate;
    }
    let path_var = std::env::var_os("PATH").unwrap_or_default();
    for &name in PYTHON_NAMES {
        for dir in std::env::split_paths(&path_var) {
            let mut candidate = dir.join(name);
            if !candidate.is_absolute() {
                candidate = std::env::current_dir()
                    .expect("current dir reads")
                    .join(candidate);
            }
            if candidate.is_file() && usable_python(&candidate) {
                return candidate;
            }
        }
    }
    panic!(
        "no usable Python 3 interpreter with the sqlite3 module was \
         found on PATH; install Python 3 or set YOM_PYTHON3 to the \
         absolute path of a python3 executable"
    );
}

fn make_database(python: &Path, dir: &Path) -> PathBuf {
    let script = dir.join("make_db.py");
    fs::write(
        &script,
        concat!(
            "import sqlite3, sys\n",
            "conn = sqlite3.connect(sys.argv[1])\n",
            "conn.execute(",
            "\"CREATE TABLE items (name TEXT NOT NULL, \"",
            "quantity INTEGER NOT NULL, price_cents INTEGER NOT NULL)\")\n",
            "conn.executemany(\n",
            "    \"INSERT INTO items VALUES (?, ?, ?)\",\n",
            "    [\n",
            "        (\"Green tea\", 5, 1299),\n",
            "        (\"Black tea\", 0, 999),\n",
            "        (\"Cups\", 12, 499),\n",
            "        (\"Sugar\", 3, 199),\n",
            "    ],\n",
            ")\n",
            "conn.commit()\n",
            "conn.close()\n",
        ),
    )
    .expect("fixture script writes");
    let database = dir.join("inventory.db");
    let output = Command::new(python)
        .arg(&script)
        .arg(&database)
        .output()
        .expect("python fixture spawns");
    assert!(
        output.status.success(),
        "python fixture failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    database
}

#[test]
fn python_worker_answers_the_sqlite_requests_directly() {
    let python = python3();
    let temp = TempDir::new("reference");
    let database = make_database(&python, &temp.path);
    let mut child = Command::new(&python)
        .arg("-u")
        .arg(example_file("worker.py"))
        .arg(&database)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("worker spawns");
    {
        let mut stdin = child.stdin.take().expect("worker stdin");
        stdin
            .write_all(b"TOTAL\nLOW 5\nVALUE\n")
            .expect("requests write");
    }
    let output = child.wait_with_output().expect("worker exits");
    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "TOTAL 20 4\nLOW 5 Black tea=0,Sugar=3\nVALUE 13080\nBYE 3\n"
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "total query ok\nlow query ok\nvalue query ok\nstdin closed\n"
    );
}

fn build_inventory(temp: &Path) -> PathBuf {
    let exe = temp.join(format!("inventory{}", std::env::consts::EXE_SUFFIX));
    let output = Command::new(env!("CARGO_BIN_EXE_yom"))
        .arg("build")
        .arg("-o")
        .arg(&exe)
        .arg(example_file("main.yom"))
        .output()
        .expect("yom build spawns");
    assert!(
        output.status.success(),
        "yom build failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    exe
}

#[test]
fn inventory_report_runs_through_yom_run_and_the_built_binary() {
    let python = python3();
    let temp = TempDir::new("report");
    let database = make_database(&python, &temp.path);
    let worker = example_file("worker.py");

    let run_output = Command::new(env!("CARGO_BIN_EXE_yom"))
        .arg("run")
        .arg(example_file("main.yom"))
        .arg("--")
        .arg(&python)
        .arg(&worker)
        .arg(&database)
        .output()
        .expect("yom run spawns");
    assert!(
        run_output.status.success(),
        "yom run failed: stdout={} stderr={}",
        String::from_utf8_lossy(&run_output.stdout),
        String::from_utf8_lossy(&run_output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&run_output.stdout),
        EXPECTED_YOM,
        "yom run stdout"
    );
    assert_eq!(String::from_utf8_lossy(&run_output.stderr), "");

    let exe = build_inventory(&temp.path);
    let native_output = Command::new(&exe)
        .arg(&python)
        .arg(&worker)
        .arg(&database)
        .output()
        .expect("built inventory spawns");
    assert!(
        native_output.status.success(),
        "built binary failed: stdout={} stderr={}",
        String::from_utf8_lossy(&native_output.stdout),
        String::from_utf8_lossy(&native_output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&native_output.stdout),
        EXPECTED_YOM,
        "built binary stdout"
    );
    assert_eq!(String::from_utf8_lossy(&native_output.stderr), "");
}

#[test]
fn inventory_app_reports_usage_and_a_missing_database() {
    let python = python3();
    let temp = TempDir::new("negative");
    let exe = build_inventory(&temp.path);

    let usage = Command::new(&exe)
        .output()
        .expect("built inventory spawns");
    assert!(usage.status.success(), "usage run failed: {usage:?}");
    assert_eq!(
        String::from_utf8_lossy(&usage.stdout),
        "Usage: inventory PYTHON WORKER DB\n"
    );
    assert_eq!(String::from_utf8_lossy(&usage.stderr), "");

    let missing = temp.path.join("missing.db");
    let output = Command::new(&exe)
        .arg(&python)
        .arg(example_file("worker.py"))
        .arg(&missing)
        .output()
        .expect("built inventory spawns");
    assert!(output.status.success(), "missing-db run failed: {output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "worker: cannot open database\nWorker did not answer TOTAL.\n"
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}
