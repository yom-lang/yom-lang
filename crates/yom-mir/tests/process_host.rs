//! Portable deterministic child fixtures for the future `std.process`
//! adapter (P5.14 first checkpoint; see
//! `planning/phase-05/process-host.md` for the dispatch design).
//!
//! No adapter dispatch exists yet, so these tests exercise the host
//! primitives the adapter must compose — direct `Command` spawn with
//! piped stdout/stderr, closed stdin, inherited cwd/environment, exact
//! argv bytes, binary streams larger than a pipe buffer, nonzero and
//! platform-specific termination, and a descendant that keeps a pipe
//! open after the direct child exits. They prove the *child fixture*
//! is deterministic on Linux x64 and native Windows x64; they do not
//! prove any `process.run` mapping, cap, or error tag.
//!
//! The child is this test binary re-entered through `current_exe`
//! with the single `process_host_child_entry` test selected by
//! `--exact` (the pattern already used in `yom-driver` tests). The
//! mode travels in `YOM_PROCESS_HOST_MODE`; payload arguments follow
//! a literal `--` in argv. In a normal suite run the entry test sees
//! no marker and returns immediately. Child output on each stream is
//! framed by sentinel lines because the libtest harness prints its
//! own lines to the child's stdout; parent assertions extract the
//! segment between the sentinels. No shell is used anywhere: every
//! spawn is a direct executable `./current_exe` invocation.

use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::Duration;

const CHILD_TEST: &str = "process_host_child_entry";
const MODE_ENV: &str = "YOM_PROCESS_HOST_MODE";
const CONTEXT_ENV: &str = "YOM_PROCESS_HOST_CONTEXT";
const REMOVED_ENV: &str = "YOM_PROCESS_HOST_REMOVED";
const BEGIN: &[u8] = b"\nYOM-PROCESS-HOST-BEGIN\n";
const END: &[u8] = b"\nYOM-PROCESS-HOST-END\n";
const SMALL_STDOUT: &[u8] = &[
    0, 1, 2, 3, 250, 251, 252, 253, 254, 255, 10, 13, 0, 127, 128,
];
const SMALL_STDERR: &[u8] = &[255, 254, 0, 13, 10, b'E', b'y', b'o', b'm', 128, 0];
const STDOUT_SEED: u8 = 0xA5;
const STDERR_SEED: u8 = 0x5A;

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// One byte of the deterministic `binary-large` stream pattern. The
/// same function defines the child's output and the parent's expected
/// bytes, so parent assertions detect truncation, reordering, and
/// cross-stream mixing in transport — the properties a pipe fixture
/// can establish — not a typo in the pattern itself. The small
/// fixtures above use independent literal bytes instead.
fn pattern_byte(seed: u8, offset: usize) -> u8 {
    (offset.wrapping_mul(31) as u8) ^ seed
}

fn pattern_vec(seed: u8, total: usize) -> Vec<u8> {
    (0..total)
        .map(|offset| pattern_byte(seed, offset))
        .collect()
}

fn write_stdout(bytes: &[u8]) {
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(bytes);
    let _ = out.flush();
}

fn write_stderr(bytes: &[u8]) {
    let mut out = std::io::stderr().lock();
    let _ = out.write_all(bytes);
    let _ = out.flush();
}

fn emit_stdout(payload: &[u8]) {
    // One write for the whole frame so a concurrently starting
    // grandchild's harness line cannot split the segment.
    let mut framed = Vec::with_capacity(BEGIN.len() + payload.len() + END.len());
    framed.extend_from_slice(BEGIN);
    framed.extend_from_slice(payload);
    framed.extend_from_slice(END);
    write_stdout(&framed);
}

fn emit_stderr(payload: &[u8]) {
    let mut framed = Vec::with_capacity(BEGIN.len() + payload.len() + END.len());
    framed.extend_from_slice(BEGIN);
    framed.extend_from_slice(payload);
    framed.extend_from_slice(END);
    write_stderr(&framed);
}

/// Payload arguments are everything after the first literal `--` in
/// the raw argv. The libtest harness's own options precede it; user
/// arguments may themselves be `--` and stay literal because only
/// the first separator is consumed.
fn payload_args() -> Vec<OsString> {
    let all: Vec<OsString> = std::env::args_os().skip(1).collect();
    let separator = all
        .iter()
        .position(|arg| arg.to_str() == Some("--"))
        .expect("child is always spawned with a -- separator");
    all[separator + 1..].to_vec()
}

#[cfg(unix)]
fn arg_bytes(arg: &OsString) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;

    arg.as_os_str().as_bytes().to_vec()
}

#[cfg(windows)]
fn arg_bytes(arg: &OsString) -> Vec<u8> {
    arg.to_str()
        .expect("fixture arguments are valid text")
        .as_bytes()
        .to_vec()
}

#[cfg(not(any(unix, windows)))]
fn arg_bytes(arg: &OsString) -> Vec<u8> {
    arg.to_string_lossy().into_owned().into_bytes()
}

fn env_or_absent(name: &str) -> String {
    match std::env::var_os(name) {
        Some(value) => value.to_string_lossy().into_owned(),
        None => "<absent>".to_owned(),
    }
}

/// Child entry point. Modes:
/// `echo-argv` (length-prefixed argv echo, fixed stderr bytes,
/// exit 7), `binary-small`, `binary-large <total-bytes>`,
/// `read-stdin`, `show-context`, `exit-with <code>`, `sleep`,
/// `hold-pipe` (spawn a silent grandchild inheriting both pipes,
/// then exit 0 without waiting), and `grandchild` (sleep 5s).
#[test]
fn process_host_child_entry() {
    let Some(mode) = std::env::var_os(MODE_ENV) else {
        return;
    };
    match mode.to_string_lossy().as_ref() {
        "echo-argv" => {
            let args = payload_args();
            let mut framed = Vec::new();
            let user_args = &args[1..];
            framed.extend_from_slice(&(user_args.len() as u32).to_le_bytes());
            for arg in user_args {
                let bytes = arg_bytes(arg);
                framed.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
                framed.extend_from_slice(&bytes);
            }
            emit_stdout(&framed);
            emit_stderr(SMALL_STDERR);
            std::process::exit(7);
        }
        "binary-small" => {
            emit_stdout(SMALL_STDOUT);
            emit_stderr(SMALL_STDERR);
        }
        "binary-large" => {
            let args = payload_args();
            let total: usize = args[1]
                .to_str()
                .expect("decimal size")
                .parse()
                .expect("decimal size");
            write_stdout(BEGIN);
            write_stderr(BEGIN);
            let mut offset = 0;
            while offset < total {
                let end = (offset + 8192).min(total);
                let stdout_chunk: Vec<u8> = (offset..end)
                    .map(|i| pattern_byte(STDOUT_SEED, i))
                    .collect();
                let stderr_chunk: Vec<u8> = (offset..end)
                    .map(|i| pattern_byte(STDERR_SEED, i))
                    .collect();
                write_stdout(&stdout_chunk);
                write_stderr(&stderr_chunk);
                offset = end;
            }
            write_stdout(END);
            write_stderr(END);
        }
        "read-stdin" => {
            let mut stdin = Vec::new();
            let _ = std::io::stdin().lock().read_to_end(&mut stdin);
            let mut payload = format!("{}\n", stdin.len()).into_bytes();
            payload.extend_from_slice(&stdin);
            emit_stdout(&payload);
        }
        "show-context" => {
            let cwd = std::env::current_dir().expect("cwd resolves");
            let payload = format!(
                "cwd={}\ncontext={}\nremoved={}\n",
                cwd.display(),
                env_or_absent(CONTEXT_ENV),
                env_or_absent(REMOVED_ENV)
            );
            emit_stdout(payload.as_bytes());
        }
        "exit-with" => {
            let args = payload_args();
            let code: i64 = args[1]
                .to_str()
                .expect("decimal code")
                .parse()
                .expect("decimal code");
            write_stdout(BEGIN);
            write_stdout(END);
            std::process::exit(code as i32);
        }
        "sleep" => {
            for _ in 0..300 {
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        "hold-pipe" => {
            let mut grandchild = Command::new(std::env::current_exe().expect("current exe"));
            grandchild
                .arg(CHILD_TEST)
                .arg("--exact")
                .arg("--nocapture")
                .env(MODE_ENV, "grandchild")
                .stdin(Stdio::null())
                .stdout(Stdio::inherit())
                .stderr(Stdio::inherit());
            // Emit before spawning: the grandchild's harness lines
            // then necessarily land after the END sentinel.
            emit_stdout(b"direct-child-exited");
            let _grandchild = grandchild.spawn().expect("grandchild spawns");
            std::process::exit(0);
        }
        "grandchild" => {
            for _ in 0..50 {
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        _ => std::process::exit(2),
    }
}

fn child_command(mode: &str, args: &[&str]) -> Command {
    let mut command = Command::new(std::env::current_exe().expect("current exe"));
    command
        .arg(CHILD_TEST)
        .arg("--exact")
        .arg("--nocapture")
        .arg("--")
        .arg(mode)
        .args(args)
        .env(MODE_ENV, mode)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

fn temp_dir(label: &str) -> PathBuf {
    let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "yom-process-host-{label}-{}-{counter}",
        std::process::id()
    ));
    std::fs::create_dir_all(&path).expect("temp dir creates");
    path
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> usize {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
        .expect("sentinel present in child output")
}

fn segment(bytes: &[u8]) -> &[u8] {
    let start = find_subslice(bytes, BEGIN) + BEGIN.len();
    let end = start + find_subslice(&bytes[start..], END);
    &bytes[start..end]
}

fn assert_segment_equals(bytes: &[u8], expected: &[u8]) {
    let start = find_subslice(bytes, BEGIN) + BEGIN.len();
    assert_eq!(&bytes[start..start + expected.len()], expected);
    let end = start + expected.len();
    assert_eq!(&bytes[end..end + END.len()], END);
}

struct RunOutput {
    status: ExitStatus,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

fn drain<R: Read + Send + 'static>(mut pipe: R) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        pipe.read_to_end(&mut bytes).expect("pipe reads to EOF");
        bytes
    })
}

/// Reference run shape the future adapter must reproduce: both pipes
/// drained by reader threads owned until EOF while the main thread
/// reaps the child, so a child filling both pipes cannot deadlock.
fn run_to_completion(mut command: Command) -> RunOutput {
    let mut child = command.spawn().expect("child spawns");
    let stdout_pipe = child.stdout.take().expect("stdout is piped");
    let stderr_pipe = child.stderr.take().expect("stderr is piped");
    let stdout_reader = drain(stdout_pipe);
    let stderr_reader = drain(stderr_pipe);
    let status = child.wait().expect("child reaps");
    RunOutput {
        status,
        stdout: stdout_reader.join().expect("stdout reader finishes"),
        stderr: stderr_reader.join().expect("stderr reader finishes"),
    }
}

fn run_child(mode: &str, args: &[&str]) -> RunOutput {
    run_to_completion(child_command(mode, args))
}

fn decode_echo(payload: &[u8]) -> Vec<Vec<u8>> {
    let count = u32::from_le_bytes(payload[0..4].try_into().expect("count prefix"));
    let mut cursor = 4;
    let mut decoded = Vec::new();
    for _ in 0..count {
        let len_bytes: [u8; 4] = payload[cursor..cursor + 4].try_into().expect("len prefix");
        let len = u32::from_le_bytes(len_bytes) as usize;
        cursor += 4;
        decoded.push(payload[cursor..cursor + len].to_vec());
        cursor += len;
    }
    assert_eq!(cursor, payload.len());
    decoded
}

#[test]
fn echoes_exact_argv_with_fixed_stderr_and_exit_7() {
    let args = [
        "",
        "a b",
        "\"quoted\"",
        "trailing\\",
        "C:\\dir with space\\",
        "雪",
        "--flag",
        "--",
        "-n",
        "tab\targ",
    ];
    let output = run_child("echo-argv", &args);
    assert_eq!(output.status.code(), Some(7));
    assert_eq!(segment(&output.stderr), SMALL_STDERR);
    let expected: Vec<Vec<u8>> = args.iter().map(|arg| arg.as_bytes().to_vec()).collect();
    assert_eq!(decode_echo(segment(&output.stdout)), expected);
}

#[test]
fn binary_small_streams_are_exact_and_separate() {
    let output = run_child("binary-small", &[]);
    assert!(output.status.success());
    assert_eq!(segment(&output.stdout), SMALL_STDOUT);
    assert_eq!(segment(&output.stderr), SMALL_STDERR);
}

#[test]
fn large_simultaneous_output_on_both_pipes_is_exact() {
    // 1 MiB per stream far exceeds any platform pipe buffer, so the
    // child can only finish if both pipes drain concurrently. The
    // parameter also serves the future 8 MiB cap-boundary tests.
    let total = 1usize << 20;
    let size_arg = total.to_string();
    let output = run_child("binary-large", &[size_arg.as_str()]);
    assert!(output.status.success());
    assert_segment_equals(&output.stdout, &pattern_vec(STDOUT_SEED, total));
    assert_segment_equals(&output.stderr, &pattern_vec(STDERR_SEED, total));
}

#[test]
fn closed_stdin_is_immediate_eof() {
    let output = run_child("read-stdin", &[]);
    assert!(output.status.success());
    assert_eq!(segment(&output.stdout), b"0\n");
}

#[test]
fn child_inherits_cwd_and_environment_only() {
    let temp = temp_dir("context");
    let work = temp.join("work dir");
    std::fs::create_dir(&work).expect("work dir creates");
    let mut command = child_command("show-context", &[]);
    command
        .current_dir(&work)
        .env(CONTEXT_ENV, "ctx-雪-123")
        .env_remove(REMOVED_ENV);
    let output = run_to_completion(command);
    assert!(output.status.success());
    let text = std::str::from_utf8(segment(&output.stdout)).expect("context is text");
    let field = |name: &str| {
        text.lines()
            .find_map(|line| line.strip_prefix(name))
            .unwrap_or_else(|| panic!("{name} line present"))
    };
    let reported_cwd = Path::new(field("cwd="));
    assert_eq!(
        std::fs::canonicalize(reported_cwd).expect("reported cwd resolves"),
        std::fs::canonicalize(&work).expect("work dir resolves")
    );
    assert_eq!(field("context="), "ctx-雪-123");
    assert_eq!(field("removed="), "<absent>");
    std::fs::remove_dir_all(&temp).expect("remove context fixture");
}

#[test]
fn exit_codes_are_preserved_per_platform() {
    let zero = run_child("exit-with", &["0"]);
    assert!(zero.status.success());
    let max_byte = run_child("exit-with", &["255"]);
    assert_eq!(max_byte.status.code(), Some(255));
    let high_bit = run_child("exit-with", &["-1"]);
    #[cfg(unix)]
    assert_eq!(high_bit.status.code(), Some(255));
    #[cfg(windows)]
    {
        use std::os::windows::process::ExitStatusExt;
        assert_eq!(high_bit.status.code(), Some(-1));
        assert_eq!(
            high_bit.status,
            std::process::ExitStatus::from_raw(u32::MAX)
        );
        assert_eq!(high_bit.status.code().unwrap() as u32, u32::MAX);
    }
    #[cfg(not(any(unix, windows)))]
    assert!(!high_bit.status.success());
}

#[test]
fn missing_absolute_executable_fails_to_launch() {
    let temp = temp_dir("missing");
    let missing = temp.join("yom-no-such-executable");
    let result = Command::new(&missing)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let _ = std::fs::remove_dir_all(&temp);
    match result {
        Err(error) => assert_eq!(error.kind(), std::io::ErrorKind::NotFound),
        Ok(_) => panic!("missing executable must not spawn"),
    }
}

#[test]
fn killed_child_reports_signal_on_unix() {
    let mut child = child_command("sleep", &[]).spawn().expect("child spawns");
    let _ = child.kill();
    let status = child.wait().expect("child reaps");
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;

        assert_eq!(status.signal(), Some(9));
        assert_eq!(status.code(), None);
    }
    #[cfg(not(unix))]
    assert!(!status.success());
}

/// The descendant case the cancellation design must answer: the
/// direct child exits and is reaped while its silent grandchild
/// still holds inherited copies of both pipes, so readers see no
/// EOF until the grandchild exits (~5s by construction, which is
/// what makes the no-EOF window assertion deterministic rather
/// than a sleep-based guess).
#[test]
fn descendant_holding_pipe_delays_eof_after_direct_child_reaped() {
    let mut child = child_command("hold-pipe", &[])
        .spawn()
        .expect("child spawns");
    let stdout_pipe = child.stdout.take().expect("stdout is piped");
    let stderr_pipe = child.stderr.take().expect("stderr is piped");
    let (stdout_tx, stdout_rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut pipe = stdout_pipe;
        let mut bytes = Vec::new();
        let _ = pipe.read_to_end(&mut bytes);
        let _ = stdout_tx.send(bytes);
    });
    let (stderr_tx, stderr_rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut pipe = stderr_pipe;
        let mut bytes = Vec::new();
        let _ = pipe.read_to_end(&mut bytes);
        let _ = stderr_tx.send(bytes);
    });
    let (status_tx, status_rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = status_tx.send(child.wait());
    });
    let status = status_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("direct child reaps while descendant holds pipes")
        .expect("wait succeeds");
    assert!(status.success());
    assert!(
        matches!(
            stdout_rx.recv_timeout(Duration::from_millis(500)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ),
        "stdout pipe must stay open while the grandchild lives"
    );
    let stdout = stdout_rx
        .recv_timeout(Duration::from_secs(20))
        .expect("stdout EOF after grandchild exits");
    let _stderr = stderr_rx
        .recv_timeout(Duration::from_secs(20))
        .expect("stderr EOF after grandchild exits");
    assert_eq!(segment(&stdout), b"direct-child-exited");
}

enum ReaderOutcome {
    Overflow,
    Finished,
}

fn drain_capped<R: Read + Send + 'static>(
    mut pipe: R,
    cap: usize,
    tx: mpsc::Sender<ReaderOutcome>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut total = 0usize;
        let mut chunk = [0u8; 8192];
        loop {
            match pipe.read(&mut chunk) {
                Ok(0) => {
                    let _ = tx.send(ReaderOutcome::Finished);
                    return;
                }
                Ok(read) => {
                    total += read;
                    if total > cap {
                        let _ = tx.send(ReaderOutcome::Overflow);
                        return;
                    }
                }
                Err(_) => {
                    let _ = tx.send(ReaderOutcome::Overflow);
                    return;
                }
            }
        }
    })
}

/// Reference cancellation sequence for the capture-overflow path at
/// a small harness cap: first reader overflow signals the main
/// thread, which kills the direct child; both readers finish, the
/// readers are joined, and the child is reaped. No partial output
/// is exposed. What this cannot prove with std-only readers is
/// cancellation while a *descendant* holds a pipe — see the design
/// document.
#[test]
fn overflow_cancels_readers_kills_and_reaps_child() {
    const CAP: usize = 64 * 1024;
    let total = (256 * 1024).to_string();
    let mut child = child_command("binary-large", &[total.as_str()])
        .spawn()
        .expect("child spawns");
    let stdout_pipe = child.stdout.take().expect("stdout is piped");
    let stderr_pipe = child.stderr.take().expect("stderr is piped");
    let (tx, rx) = mpsc::channel();
    let readers = vec![
        drain_capped(stdout_pipe, CAP, tx.clone()),
        drain_capped(stderr_pipe, CAP, tx),
    ];
    let mut overflow = false;
    let mut finished = 0;
    while finished < 2 {
        match rx.recv_timeout(Duration::from_secs(10)) {
            Ok(ReaderOutcome::Overflow) => {
                if !overflow {
                    overflow = true;
                    let _ = child.kill();
                }
                finished += 1;
            }
            Ok(ReaderOutcome::Finished) => finished += 1,
            Err(error) => panic!("reader outcome timed out: {error:?}"),
        }
    }
    for reader in readers {
        reader.join().expect("reader finishes");
    }
    let _status = child.wait().expect("child reaps after overflow");
    assert!(overflow, "256 KiB against a 64 KiB cap must overflow");
}
