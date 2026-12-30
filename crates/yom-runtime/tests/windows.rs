//! Native Windows C probes (P3.21, ADR-026).
//!
//! Probes link the real embedded MSVC runtime archive with `cl.exe`
//! (`/MT`, matching the runtime build) and call `yom_runtime_init()`
//! first, exactly like generated Windows main/test wrappers. They pin
//! binary-mode raw byte semantics (CRLF input with the CR retained
//! unless it immediately precedes LF, lone CR and byte 0x1A as data,
//! exact LF output), explicit handling of invalid streams and failed
//! reads/flushes, and the fatal termination contract: traps and leak
//! failures exit with status 1 through the shared helper, while a
//! normal `return 3` still exits 3. All probe runs are bounded.

#[cfg(windows)]
mod probes {
    use std::fs::{self, OpenOptions};
    use std::io::Write;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Output, Stdio};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, Instant};

    use yom_runtime::runtime_archive;

    static COUNTER: AtomicU64 = AtomicU64::new(0);
    const TIMEOUT: Duration = Duration::from_secs(15);

    fn temp_dir(label: &str) -> PathBuf {
        let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "yom-runtime-windows-{label}-{}-{counter}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("temp dir creates");
        path
    }

    fn compile_probe(label: &str, source: &str) -> (PathBuf, PathBuf) {
        let dir = temp_dir(label);
        let c_file = dir.join("probe.c");
        let archive = dir.join("yom_runtime.lib");
        let binary = dir.join("probe.exe");
        fs::write(&c_file, source).expect("C source writes");
        fs::write(&archive, runtime_archive()).expect("archive writes");
        let output = Command::new("cl.exe")
            .current_dir(&dir)
            .args(["/nologo", "/std:c11", "/O2", "/MT", "/W4"])
            .arg(&c_file)
            .arg(&archive)
            .arg(format!("/Fe{}", binary.display()))
            .args(["/link", "/INCREMENTAL:NO"])
            .output()
            .expect("cl.exe spawns");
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

    fn run_with_stdin(binary: &Path, input: &[u8]) -> Output {
        let mut child = Command::new(binary)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("probe spawns");
        child
            .stdin
            .as_mut()
            .expect("piped stdin")
            .write_all(input)
            .expect("stdin writes");
        child.stdin.take();
        run_bounded(child)
    }

    #[test]
    fn runtime_init_sets_binary_streams_and_rejects_null_streams() {
        let source = r#"
#include <stdio.h>
#include <string.h>

void yom_runtime_init(void);

int main(int argc, char **argv) {
    if (argc > 1) {
        extern void yom_init_streams(FILE *, FILE *, FILE *);
        yom_init_streams(strcmp(argv[1], "null-stdin") ? stdin : NULL,
                         strcmp(argv[1], "null-stdout") ? stdout : NULL,
                         strcmp(argv[1], "null-stderr") ? stderr : NULL);
    } else {
        yom_runtime_init();
    }
    fprintf(stderr, "init returned\n");
    (void)fputs("ok\n", stdout);
    return 0;
}
"#;
        let (dir, binary) = compile_probe("init", source);

        let valid = Command::new(&binary).output().expect("valid probe runs");
        assert!(valid.status.success(), "valid streams must initialize");
        assert_eq!(
            valid.stdout.as_slice(),
            b"ok\n".as_slice(),
            "binary stdout must keep the explicit LF untranslated"
        );

        for case in ["null-stdin", "null-stdout"] {
            let run = Command::new(&binary)
                .arg(case)
                .output()
                .expect("null-stream probe runs");
            assert_eq!(run.status.code(), Some(1), "{case} must exit 1");
            assert_eq!(
                String::from_utf8_lossy(&run.stderr),
                "fatal error: runtime initialization failed\n",
                "{case} stderr was: {}",
                String::from_utf8_lossy(&run.stderr)
            );
            assert!(
                run.stdout.is_empty(),
                "{case} must not produce stdout: {}",
                String::from_utf8_lossy(&run.stdout)
            );
        }

        // stderr itself invalid: no diagnostic channel exists, but the
        // failure must still terminate immediately with status 1.
        let run = Command::new(&binary)
            .arg("null-stderr")
            .output()
            .expect("null-stderr probe runs");
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(run.status.code(), Some(1));
    }

    #[test]
    fn read_line_preserves_raw_bytes_and_crlf_rules() {
        let source = r#"
#include <stdint.h>
#include <stdio.h>
#include <string.h>

int64_t yom_read_line(char **out, int64_t line, int64_t column);
void yom_string_drop(char *string);
void yom_runtime_init(void);

int64_t yom_string_len(const char *);
static int check_bytes(char **out, const char *expected, size_t length) {
    int64_t status;
    *out = (char *)(uintptr_t)1;
    status = yom_read_line(out, 1, 1);
    if (status != -1 || *out == NULL || (size_t)yom_string_len(*out) != length ||
        memcmp(*out, expected, length) != 0) {
        return 1;
    }
    (void)fwrite(*out, 1, length, stdout);
    (void)fputc('|', stdout);
    yom_string_drop(*out);
    *out = NULL;
    return 0;
}

static int check_error(char **out, int64_t expected) {
    *out = (char *)(uintptr_t)1;
    if (yom_read_line(out, 1, 1) != expected || *out != NULL) {
        return 1;
    }
    return 0;
}

int main(void) {
    char *out = NULL;
    int failures = 0;
    yom_runtime_init();
    failures += check_bytes(&out, "a", 1);
    failures += check_bytes(&out, "b", 1);
    failures += check_bytes(&out, "c\rd\x1a" "Z", 5);
    failures += check_error(&out, 2);
    failures += check_bytes(&out, "x\0y", 3);
    failures += check_bytes(&out, "last", 4);
    failures += check_error(&out, 0);
    return failures == 0 ? 0 : 10;
}
"#;
        let (dir, binary) = compile_probe("raw-bytes", source);
        let input: &[u8] = b"a\r\nb\nc\rd\x1aZ\n\xff\nx\0y\nlast";
        let run = run_with_stdin(&binary, input);
        let _ = fs::remove_dir_all(&dir);
        assert!(
            run.status.success(),
            "raw-bytes probe failed with {:?}: stdout={} stderr={}",
            run.status.code(),
            String::from_utf8_lossy(&run.stdout),
            String::from_utf8_lossy(&run.stderr)
        );
        assert_eq!(
            run.stdout.as_slice(),
            b"a|b|c\rd\x1aZ|x\0y|last|".as_slice(),
            "stdout was: {}",
            String::from_utf8_lossy(&run.stdout)
        );
        assert!(run.stderr.is_empty(), "stderr must stay empty");
    }

    #[test]
    fn fatal_traps_exit_1_but_normal_return_3_stays_3() {
        let source = r#"
#include <stdint.h>
#include <stdio.h>
#include <string.h>

void *yom_alloc(uint64_t size, uint64_t align, int64_t line, int64_t column);
void yom_check_leaks(void);
void yom_trap(int64_t kind, int64_t line, int64_t column);
void yom_runtime_init(void);

int main(int argc, char **argv) {
    yom_runtime_init();
    if (argc > 1 && strcmp(argv[1], "trap") == 0) {
        (void)fputs("before\n", stdout);
        yom_trap(2, 4, 9);
        return 0;
    }
    if (argc > 1 && strcmp(argv[1], "leak") == 0) {
        (void)yom_alloc(8, 8, 1, 1);
        yom_check_leaks();
        return 0;
    }
    if (argc > 1 && strcmp(argv[1], "normal") == 0) {
        (void)fputs("before\n", stdout);
        return 3;
    }
    return 20;
}
"#;
        let (dir, binary) = compile_probe("fatal-status", source);

        let trap = Command::new(&binary)
            .arg("trap")
            .output()
            .expect("trap probe runs");
        assert_eq!(trap.status.code(), Some(1), "trap must exit 1 on MSVC");
        assert_eq!(trap.stdout.as_slice(), b"before\n".as_slice());
        assert_eq!(
            String::from_utf8_lossy(&trap.stderr),
            "fatal error: division by zero at line 4, column 9\n"
        );

        let leak = Command::new(&binary)
            .arg("leak")
            .output()
            .expect("leak probe runs");
        assert_eq!(leak.status.code(), Some(1), "leak failure must exit 1");
        assert_eq!(
            String::from_utf8_lossy(&leak.stderr),
            "fatal error: memory leak: 1 allocation(s) still live\n"
        );

        let normal = Command::new(&binary)
            .arg("normal")
            .output()
            .expect("normal probe runs");
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(normal.status.code(), Some(3), "normal return 3 stays 3");
        assert_eq!(normal.stdout.as_slice(), b"before\n".as_slice());
        assert!(normal.stderr.is_empty(), "normal exit must be silent");
    }

    #[test]
    fn read_line_reports_io_for_write_only_stdin() {
        let source = r#"
#include <stdint.h>
#include <stdio.h>

int64_t yom_read_line(char **out, int64_t line, int64_t column);
void yom_runtime_init(void);

int main(void) {
    char *out = (char *)(uintptr_t)1;
    int64_t status;
    yom_runtime_init();
    status = yom_read_line(&out, 1, 1);
    if (status == 1 && out == NULL) {
        (void)fputs("io\n", stderr);
        return 0;
    }
    fprintf(stderr, "status=%lld\n", (long long)status);
    return 10;
}
"#;
        let (dir, binary) = compile_probe("write-only-stdin", source);
        let stdin_path = dir.join("stdin-write-only");
        let stdin_file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&stdin_path)
            .expect("write-only stdin file opens");
        let child = Command::new(&binary)
            .stdin(Stdio::from(stdin_file))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("probe spawns");
        let run = run_bounded(child);
        let _ = fs::remove_dir_all(&dir);
        assert!(
            run.status.success(),
            "write-only stdin probe failed with {:?}: stderr={}",
            run.status.code(),
            String::from_utf8_lossy(&run.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&run.stderr), "io\n");
    }

    #[test]
    fn read_line_reports_io_on_failed_prompt_flush_without_consuming() {
        // Equivalent native probe for ADR-026's broken-pipe case: stdout
        // is a read-only file handle, so the prompt flush fails and the
        // stdout error indicator is sticky, exactly as with /dev/full on
        // Unix. The read must report Io without consuming stdin.
        let source = r#"
#include <stdint.h>
#include <stdio.h>
#include <string.h>

int64_t yom_read_line(char **out, int64_t line, int64_t column);
void yom_runtime_init(void);

int main(void) {
    char *out;
    int64_t status;
    char rest[32];
    size_t length = 0;
    int c;
    yom_runtime_init();
    (void)fputs("Score:\n", stdout);
    (void)fflush(stdout);
    if (!ferror(stdout)) {
        (void)fputs("setup: expected sticky stdout error\n", stderr);
        return 90;
    }
    out = (char *)(uintptr_t)1;
    status = yom_read_line(&out, 7, 3);
    if (status != 1 || out != NULL) {
        fprintf(stderr, "status=%lld\n", (long long)status);
        return 10;
    }
    while ((c = fgetc(stdin)) != EOF && length + 1 < sizeof(rest)) {
        rest[length++] = (char)c;
    }
    rest[length] = '\0';
    if (strcmp(rest, "hello\n") != 0) {
        fprintf(stderr, "stdin was consumed or altered: [%s]\n", rest);
        return 11;
    }
    (void)fputs("io-without-consumption ok\n", stderr);
    return 0;
}
"#;
        let (dir, binary) = compile_probe("failed-flush", source);
        let stdout_path = dir.join("stdout-read-only");
        fs::write(&stdout_path, b"").expect("read-only stdout file writes");
        let stdout_file = OpenOptions::new()
            .read(true)
            .open(&stdout_path)
            .expect("read-only stdout file opens");
        let mut child = Command::new(&binary)
            .stdin(Stdio::piped())
            .stdout(Stdio::from(stdout_file))
            .stderr(Stdio::piped())
            .spawn()
            .expect("probe spawns");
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
            "failed-flush probe failed with {:?}: stderr={}",
            run.status.code(),
            String::from_utf8_lossy(&run.stderr)
        );
        assert!(
            String::from_utf8_lossy(&run.stderr).contains("io-without-consumption ok"),
            "stderr was: {}",
            String::from_utf8_lossy(&run.stderr)
        );
    }
}
