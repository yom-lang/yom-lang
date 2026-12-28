//! Interactive `yom run`/`yom test` stream tests (ADR-020, P3.23).
//!
//! The real CLI binary is spawned with pipes. For `run`, stdout is
//! drained concurrently and the prompt line must arrive before any
//! stdin is written; every subprocess wait is bounded (30s, then
//! kill/reap and close pipes). For `test`, the parent stdin pipe is
//! held open while the test child must still see clean EOF from its
//! null stdin.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

static COUNTER: AtomicU64 = AtomicU64::new(0);

const TIMEOUT: Duration = Duration::from_secs(30);

fn examples_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("examples")
        .join("interactive")
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "yom-cli-interactive-{label}-{}-{counter}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("temp dir creates");
        Self { path }
    }

    fn write(&self, name: &str, source: &str) -> PathBuf {
        let path = self.path.join(name);
        fs::write(&path, source).expect("source writes");
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// A spawned CLI child with concurrent stdout-line and stderr-byte
/// collectors, so no pipe can deadlock the parent.
struct Spawned {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout_lines: mpsc::Receiver<Option<String>>,
    stderr_bytes: mpsc::Receiver<Vec<u8>>,
    /// Lines already consumed via `next_stdout_line`, kept so
    /// `finish` reports the child's complete stdout transcript.
    seen_stdout: String,
}

fn spawn_yom(args: &[&str]) -> Spawned {
    let mut child = Command::new(env!("CARGO_BIN_EXE_yom"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("yom spawns");
    let stdin = child.stdin.take();
    let mut stdout = BufReader::new(child.stdout.take().expect("piped stdout"));
    let (line_tx, line_rx) = mpsc::channel();
    std::thread::spawn(move || {
        loop {
            let mut line = String::new();
            match stdout.read_line(&mut line) {
                Ok(0) | Err(_) => {
                    let _ = line_tx.send(None);
                    break;
                }
                Ok(_) => {
                    if line_tx.send(Some(line)).is_err() {
                        break;
                    }
                }
            }
        }
    });
    let mut stderr = child.stderr.take().expect("piped stderr");
    let (byte_tx, byte_rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            match stderr.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(read) => bytes.extend_from_slice(&chunk[..read]),
            }
        }
        let _ = byte_tx.send(bytes);
    });
    Spawned {
        child,
        stdin,
        stdout_lines: line_rx,
        stderr_bytes: byte_rx,
        seen_stdout: String::new(),
    }
}

impl Spawned {
    fn next_stdout_line(&mut self) -> String {
        match self.stdout_lines.recv_timeout(TIMEOUT) {
            Ok(Some(line)) => {
                self.seen_stdout.push_str(&line);
                line
            }
            Ok(None) => panic!("child stdout closed before the expected line"),
            Err(error) => panic!("timed out waiting for child stdout: {error}"),
        }
    }

    fn write_stdin(&mut self, bytes: &[u8]) {
        let stdin = self.stdin.as_mut().expect("stdin still open");
        stdin.write_all(bytes).expect("stdin writes");
        stdin.flush().expect("stdin flushes");
    }

    fn close_stdin(&mut self) {
        drop(self.stdin.take());
    }

    /// Waits with a hard deadline, killing and reaping on timeout;
    /// pipes are closed first so collectors can finish.
    fn finish(mut self) -> (Output, String, String) {
        self.close_stdin();
        let deadline = Instant::now() + TIMEOUT;
        let status = loop {
            match self.child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = self.child.kill();
                        let _ = self.child.wait();
                        panic!("child did not exit within {TIMEOUT:?}");
                    }
                    std::thread::sleep(Duration::from_millis(25));
                }
                Err(error) => panic!("waiting for child failed: {error}"),
            }
        };
        let mut stdout = std::mem::take(&mut self.seen_stdout);
        while let Ok(Some(line)) = self.stdout_lines.recv_timeout(Duration::from_secs(5)) {
            stdout.push_str(&line);
        }
        let stderr = self
            .stderr_bytes
            .recv_timeout(Duration::from_secs(5))
            .unwrap_or_default();
        (
            Output {
                status,
                stdout: stdout.as_bytes().to_vec(),
                stderr: stderr.clone(),
            },
            stdout,
            String::from_utf8_lossy(&stderr).into_owned(),
        )
    }
}

#[test]
fn run_shows_the_prompt_before_waiting_for_input() {
    let source = examples_dir().join("student_grades.yom");
    let source_text = source.to_string_lossy().into_owned();
    let mut spawned = spawn_yom(&["run", &source_text]);
    assert_eq!(spawned.next_stdout_line(), "Score:\n");
    spawned.write_stdin(b"+90\n");
    assert_eq!(spawned.next_stdout_line(), "A\n");
    let (output, stdout, stderr) = spawned.finish();
    assert_eq!(output.status.code(), Some(0), "stderr: {stderr}");
    assert_eq!(stdout, "Score:\nA\n");
    assert_eq!(stderr, "");
}

#[test]
fn run_reads_eof_after_the_first_line() {
    let source = examples_dir().join("calculator.yom");
    let source_text = source.to_string_lossy().into_owned();
    let mut spawned = spawn_yom(&["run", &source_text]);
    assert_eq!(spawned.next_stdout_line(), "Dividend:\n");
    spawned.write_stdin(b"12\n");
    assert_eq!(spawned.next_stdout_line(), "Divisor:\n");
    // Closing stdin is EOF for the second read.
    let (output, stdout, stderr) = spawned.finish();
    assert_eq!(output.status.code(), Some(0), "stderr: {stderr}");
    assert_eq!(stdout, "Dividend:\nDivisor:\nend of input\n");
    assert_eq!(stderr, "");
}

#[test]
fn run_with_immediate_eof_reports_end_of_input() {
    let source = examples_dir().join("student_grades.yom");
    let source_text = source.to_string_lossy().into_owned();
    let spawned = spawn_yom(&["run", &source_text]);
    let (output, stdout, stderr) = spawned.finish();
    assert_eq!(output.status.code(), Some(0), "stderr: {stderr}");
    assert_eq!(stdout, "Score:\nend of input\n");
    assert_eq!(stderr, "");
}

#[test]
fn test_children_see_eof_while_parent_stdin_is_held_open() {
    let temp = TempDir::new("test-eof");
    let source = temp.write(
        "eof.yom",
        concat!(
            "import std.io\n\n",
            "test \"stdin is at EOF\":\n",
            "    match io.read_line():\n",
            "        case Result.Ok(text):\n",
            "            assert string_len(text) < 0\n",
            "        case Result.Err(error):\n",
            "            match error:\n",
            "                case InputError.EndOfInput:\n",
            "                    assert true\n",
            "                case InputError.Io:\n",
            "                    assert false\n",
            "                case InputError.InvalidText:\n",
            "                    assert false\n",
            "                case InputError.LineTooLong:\n",
            "                    assert false\n",
            "                case InputError.InvalidInteger:\n",
            "                    assert false\n",
            "                case InputError.Overflow:\n",
            "                    assert false\n",
        ),
    );
    let source_text = source.to_string_lossy().into_owned();
    // The parent stdin handle stays open (never written, never
    // closed) until after the child exits: the grandchild test
    // process must still see clean EOF from its own null stdin.
    let mut spawned = spawn_yom(&["test", &source_text]);
    let deadline = Instant::now() + TIMEOUT;
    let status = loop {
        match spawned.child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = spawned.child.kill();
                    let _ = spawned.child.wait();
                    panic!("yom test did not exit within {TIMEOUT:?}");
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(error) => panic!("waiting for yom test failed: {error}"),
        }
    };
    assert_eq!(status.code(), Some(0));
    assert!(
        spawned.stdin.is_some(),
        "parent stdin was held open throughout"
    );
    let (_output, stdout, stderr) = spawned.finish();
    assert!(
        stdout.contains("stdin is at EOF") && stdout.contains("ok"),
        "stdout: {stdout}"
    );
    assert_eq!(stderr, "");
}
