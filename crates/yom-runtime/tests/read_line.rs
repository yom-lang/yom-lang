//! Host-side C probe tests for `yom_read_line` interruption and
//! stdout-failure handling (P3.23 review B1/B2).
//!
//! Probes link the real embedded runtime archive. The EINTR probe
//! installs a scripted `fopencookie` stream as stdin whose reads
//! return -1/EINTR at chosen points; the /dev/full probe attaches
//! stdout to `/dev/full` so a prior prompt flush fails stickily.
//! Every probe run is bounded: the parent polls with a deadline and
//! kills/reaps on timeout, so a spinning retry fails the test
//! instead of hanging the suite.

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use yom_runtime::runtime_archive;

static COUNTER: AtomicU64 = AtomicU64::new(0);
const TIMEOUT: Duration = Duration::from_secs(15);

fn temp_dir(label: &str) -> PathBuf {
    let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "yom-runtime-readline-{label}-{}-{counter}",
        std::process::id()
    ));
    fs::create_dir_all(&path).expect("temp dir creates");
    path
}

fn compile_probe(label: &str, source: &str) -> (PathBuf, PathBuf) {
    let dir = temp_dir(label);
    let c_file = dir.join("probe.c");
    let archive_name = if cfg!(windows) {
        "yom_runtime.lib"
    } else {
        "libyom_runtime.a"
    };
    let binary_name = if cfg!(windows) { "probe.exe" } else { "probe" };
    let archive = dir.join(archive_name);
    let binary = dir.join(binary_name);
    fs::write(&c_file, source).expect("C source writes");
    fs::write(&archive, runtime_archive()).expect("archive writes");
    let mut command = if cfg!(windows) {
        let mut command = Command::new("cl.exe");
        command
            .args(["/nologo", "/std:c11", "/O2", "/MT", "/W4"])
            .arg(&c_file)
            .arg(&archive)
            .arg(format!("/Fe{}", binary.display()))
            .args(["/link", "/INCREMENTAL:NO"]);
        command
    } else {
        let mut command = Command::new("cc");
        command
            .arg("-std=c11")
            .arg(&c_file)
            .arg(&archive)
            .arg("-o")
            .arg(&binary);
        command
    };
    let output = command.output().expect("probe compiler spawns");
    assert!(
        output.status.success(),
        "probe compile failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    (dir, binary)
}

/// Runs `child` to completion within `TIMEOUT`, killing and reaping
/// it (and failing) if it overruns.
fn run_bounded(mut child: Child) -> Output {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_status)) => {
                return child
                    .wait_with_output()
                    .expect("collect bounded probe output");
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    panic!("probe did not exit within {TIMEOUT:?} (killed)");
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(error) => panic!("waiting for probe failed: {error}"),
        }
    }
}

// The scripted stdin uses glibc fopencookie, so the EINTR cases stay
// Linux-only (ADR-026 retains them). Windows equivalents for raw
// CRLF/lone-CR/Ctrl-Z bytes, failed reads and failed prompt flushes
// are in tests/windows.rs; the /dev/full regression below stays Unix.
#[cfg(target_os = "linux")]
#[test]
fn read_line_retries_interruption_then_clean_eof() {
    let source = r#"
#define _GNU_SOURCE 1
#include <errno.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

int64_t yom_read_line(char **out, int64_t line, int64_t column);
void yom_string_drop(char *string);
void yom_runtime_init(void);

typedef struct {
    int case_id;
    int step;
} Script;

static void interrupt_once(void) {
    errno = EINTR;
}

static ssize_t script_read(void *cookie, char *buffer, size_t size) {
    Script *script = (Script *)cookie;
    (void)size;
    if (script->case_id == 1) {
        /* Interruption, then clean EOF. */
        if (script->step++ == 0) {
            interrupt_once();
            return -1;
        }
        return 0;
    }
    if (script->case_id == 2) {
        /* Partial bytes, interruption, then clean EOF. */
        if (script->step == 0) {
            script->step++;
            memcpy(buffer, "ab", 2);
            return 2;
        }
        if (script->step++ == 1) {
            interrupt_once();
            return -1;
        }
        return 0;
    }
    /* Case 3: interruption, then a complete terminated line, then EOF. */
    if (script->step == 0) {
        script->step++;
        interrupt_once();
        return -1;
    }
    if (script->step++ == 1) {
        memcpy(buffer, "xy\n", 3);
        return 3;
    }
    return 0;
}

static int script_close(void *cookie) {
    free(cookie);
    return 0;
}

static FILE *install_script(int case_id) {
    Script *script = (Script *)malloc(sizeof(Script));
    if (script == NULL) return NULL;
    script->case_id = case_id;
    script->step = 0;
    cookie_io_functions_t io = {0};
    io.read = script_read;
    io.close = script_close;
    FILE *stream = fopencookie(script, "r", io);
    if (stream != NULL) {
        stdin = stream;
    }
    return stream;
}

static int expect_status(const char *label, int64_t actual, int64_t expected) {
    if (actual != expected) {
        fprintf(stderr, "%s: status %lld, expected %lld\n", label,
                (long long)actual, (long long)expected);
        return 1;
    }
    return 0;
}

int main(void) {
#if defined(_MSC_VER)
    yom_runtime_init();
#endif
    char *out = NULL;
    int64_t status;
    int failures = 0;

    /* Case 1: EINTR, then clean EOF with no bytes -> EndOfInput (0),
       not a spin and not a sticky-error Io. */
    FILE *stream1 = install_script(1);
    if (stream1 == NULL) return 90;
    out = (char *)(uintptr_t)1;
    status = yom_read_line(&out, 1, 1);
    failures += expect_status("case1", status, 0);
    if (out != NULL) { failures += 1; fprintf(stderr, "case1: out not NULL\n"); }
    fclose(stream1);

    /* Case 2: partial bytes survive EINTR; the unterminated final
       line returns once, and the following read is clean EOF. */
    FILE *stream2 = install_script(2);
    if (stream2 == NULL) return 91;
    out = NULL;
    status = yom_read_line(&out, 1, 1);
    failures += expect_status("case2-first", status, -1);
    if (out == NULL || strcmp(out, "ab") != 0) {
        failures += 1;
        fprintf(stderr, "case2-first: out=%s\n", out == NULL ? "(null)" : out);
    }
    if (out != NULL) yom_string_drop(out);
    out = (char *)(uintptr_t)1;
    status = yom_read_line(&out, 1, 1);
    failures += expect_status("case2-second", status, 0);
    if (out != NULL) { failures += 1; fprintf(stderr, "case2-second: out not NULL\n"); }
    fclose(stream2);

    /* Case 3: EINTR, then a terminated line reads normally. */
    FILE *stream3 = install_script(3);
    if (stream3 == NULL) return 92;
    out = NULL;
    status = yom_read_line(&out, 1, 1);
    failures += expect_status("case3", status, -1);
    if (out == NULL || strcmp(out, "xy") != 0) {
        failures += 1;
        fprintf(stderr, "case3: out=%s\n", out == NULL ? "(null)" : out);
    }
    if (out != NULL) yom_string_drop(out);
    fclose(stream3);

    return failures == 0 ? 0 : 10;
}
"#;
    let (dir, binary) = compile_probe("eintr", source);
    let child = Command::new(&binary)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("eintr probe spawns");
    let run = run_bounded(child);
    let _ = fs::remove_dir_all(&dir);
    assert!(
        run.status.success(),
        "eintr probe failed with {:?}: stdout={} stderr={}",
        run.status.code(),
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
}

#[cfg(unix)]
#[test]
fn read_line_returns_io_on_sticky_stdout_failure_without_consuming() {
    let source = r#"
#include <stdint.h>
#include <stdio.h>
#include <string.h>

int64_t yom_read_line(char **out, int64_t line, int64_t column);
void yom_runtime_init(void);

/* stdout is /dev/full here: the prompt flush below fails and leaves
   the stdout error indicator sticky (the C print helpers ignore the
   flush result, exactly like a prior failed prompt print). The very
   next read must report Io immediately, without consuming stdin. */
int main(void) {
#if defined(_MSC_VER)
    yom_runtime_init();
#endif
    fputs("Score:\n", stdout);
    (void)fflush(stdout);
    if (!ferror(stdout)) {
        fprintf(stderr, "setup: expected sticky stdout error after /dev/full flush\n");
        return 90;
    }
    char *out = (char *)(uintptr_t)1;
    int64_t status = yom_read_line(&out, 7, 3);
    if (status != 1 || out != NULL) {
        fprintf(stderr, "status=%lld out=%p deferred-stdin-check\n",
                (long long)status, (void *)out);
        return 10;
    }
    /* Nothing was consumed: the piped line is still there to read. */
    char rest[32];
    size_t length = 0;
    int c;
    while ((c = fgetc(stdin)) != EOF && length + 1 < sizeof(rest)) {
        rest[length++] = (char)c;
    }
    rest[length] = '\0';
    if (strcmp(rest, "hello\n") != 0) {
        fprintf(stderr, "stdin was consumed or altered: [%s]\n", rest);
        return 11;
    }
    fprintf(stderr, "io-without-consumption ok\n");
    return 0;
}
"#;
    let (dir, binary) = compile_probe("dev-full", source);
    let mut child = Command::new(&binary)
        .stdin(Stdio::piped())
        .stdout(fs::File::create("/dev/full").expect("/dev/full opens"))
        .stderr(Stdio::piped())
        .spawn()
        .expect("dev-full probe spawns");
    child
        .stdin
        .as_mut()
        .expect("piped stdin")
        .write_all(b"hello\n")
        .expect("stdin writes");
    child.stdin.take();
    let run = run_bounded(child);
    let _ = fs::remove_dir_all(&dir);
    assert!(
        run.status.success(),
        "dev-full probe failed with {:?}: stderr={}",
        run.status.code(),
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(
        String::from_utf8_lossy(&run.stderr).contains("io-without-consumption ok"),
        "stderr was: {}",
        String::from_utf8_lossy(&run.stderr)
    );
}
