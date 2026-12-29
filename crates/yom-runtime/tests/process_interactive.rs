//! Host-side C probes for the interactive child process adapter
//! (`yom_process_spawn`, `yom_process_pump`, the chunk accessors,
//! `yom_process_close_stdin`, the flag queries, `yom_process_finish`,
//! `yom_process_cancel`, `yom_process_stdin_closed` and
//! `yom_child_drop`; ADR-031).
//!
//! The probes compile `src/runtime.c` directly together with tiny
//! C programs (`cc` on Linux or MSVC `cl.exe` `/MT` on native
//! Windows, matching the production archive flags). The probe
//! binary is dual-purpose: with no section argument it runs the
//! parent checks, and when the adapter spawns it as the child
//! (first argument `--yom-runtime-child`) it acts as the
//! deterministic child fixture instead - echoing each stdin line
//! back on stdout before reading the next, writing
//! position-patterned streams of a requested size, sleeping, or
//! exiting with a requested code. Child mode prints no harness
//! framing, so captured bytes are exact. (Windows probes use
//! `wmain` and convert wide argv to UTF-8.)
//!
//! Covered here: spawn validation tags and output clearing; a
//! two-request duplex exchange where the second request is only
//! written after the first echo is consumed; idempotent stdin
//! close; draining patterned output larger than a pipe buffer to
//! `done` plus the finish termination; invalid pump arguments
//! leaving the latest chunks untouched; a premature finish; a
//! zero-timeout poll on a live child; broken-stdin detection
//! without a Capture error, with final output retained under
//! `SIG_DFL` on Linux; positive-timeout expiry and an indefinite
//! pump; early EOF on one stream while the other stays open; a
//! descendant holding both pipes past direct exit, cancelled
//! promptly from the cached termination; scripted simultaneous
//! reader and status failures reporting Wait with retry and drop
//! cleanup still releasing the child; cancellation of a sleeping
//! child with all flags set and later mutations rejected; and
//! drop reaping a live child promptly. This proves the C adapter only: Yom-level
//! `std.process` binding and interpreter parity are separate work.
//!
//! The sleep fixtures run 5 seconds if cancellation ever fails to
//! terminate them, so a broken cancel fails the probe slowly
//! instead of hanging the harness forever.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "yom-runtime-process-interactive-{label}-{}-{counter}",
        std::process::id()
    ));
    fs::create_dir_all(&path).expect("temp dir creates");
    path
}

fn compile_probe(label: &str, source: &str) -> (PathBuf, PathBuf) {
    let dir = temp_dir(label);
    let c_file = dir.join("probe.c");
    let binary_name = if cfg!(windows) { "probe.exe" } else { "probe" };
    let binary = dir.join(binary_name);
    // Compile the production shim source directly, matching the
    // build.rs platform flags, with the test-only wait/reader
    // injection seam enabled for the scripted precedence checks.
    let runtime_source = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join("runtime.c");
    fs::write(&c_file, source).expect("C source writes");
    let mut command = if cfg!(windows) {
        let mut command = Command::new("cl.exe");
        command
            .current_dir(&dir)
            .args([
                "/nologo",
                "/std:c11",
                "/O2",
                "/MT",
                "/W4",
                "/DYOM_PROCESS_TEST_WAIT_INJECTION=1",
            ])
            .arg(&c_file)
            .arg(&runtime_source)
            .arg(format!("/Fe{}", binary.display()))
            .args(["/link", "/INCREMENTAL:NO"]);
        command
    } else {
        let mut command = Command::new("cc");
        command
            .args([
                "-std=c11",
                "-O2",
                "-fPIC",
                "-Wall",
                "-Wextra",
                "-DYOM_PROCESS_TEST_WAIT_INJECTION=1",
            ])
            .arg(&c_file)
            .arg(&runtime_source)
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

const PROBE_SOURCE: &str = r#"
#define _POSIX_C_SOURCE 200809L
#include <errno.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#if defined(_MSC_VER)
#include <windows.h>
#else
#include <signal.h>
#include <time.h>
#include <unistd.h>
#endif

void yom_runtime_init(void);
void *yom_arguments_new(int64_t line, int64_t column);
void yom_arguments_append(void *arguments, char *value, int64_t line,
                          int64_t column);
void yom_arguments_drop(void *arguments);
char *yom_string_new(const char *data, uint64_t len, int64_t line,
                     int64_t column);
void *yom_buffer_new(int64_t line, int64_t column);
void yom_buffer_drop(void *buffer);
void yom_buffer_push(void *buffer, uint64_t value, int64_t line,
                     int64_t column);
uint64_t yom_buffer_len(const void *buffer);
uint64_t yom_buffer_get(const void *buffer, int64_t index, int64_t line,
                        int64_t column);
int32_t yom_process_spawn(const char *executable, const void *args,
                          void **out);
int32_t yom_process_pump(void *child, const void *input, int64_t offset,
                         int64_t timeout_ms, int64_t *out);
void *yom_process_stdout_chunk(const void *child, int64_t line,
                               int64_t column);
void *yom_process_stderr_chunk(const void *child, int64_t line,
                               int64_t column);
int32_t yom_process_close_stdin(void *child);
int32_t yom_process_exited(const void *child);
int32_t yom_process_done(const void *child);
int32_t yom_process_finish(void *child, int32_t *kind_out,
                           int64_t *detail_out);
int32_t yom_process_cancel(void *child, int32_t *kind_out,
                           int64_t *detail_out);
int32_t yom_process_stdin_closed(const void *child);
void yom_child_drop(void *child);
void yom_drop_value(void *payload, const uint8_t *descriptor);
int64_t yom_live_allocations(void);
int64_t yom_monotonic_ns(int64_t line, int64_t column);
void yom_process_test_reset_wait(void);
void yom_process_test_set_wait_script(int32_t script);
void yom_process_test_set_reader_error(int32_t script);

#define STDOUT_SEED 0xA5U
#define STDERR_SEED 0x5AU

static unsigned char pattern_byte(unsigned int seed, uint64_t offset) {
    return (unsigned char)(((offset * 31ULL) & 0xFFULL) ^ (uint64_t)seed);
}

static int write_all(int stream, const unsigned char *data, uint64_t length) {
    uint64_t offset = 0;
    while (offset < length) {
#if defined(_MSC_VER)
        HANDLE handle = GetStdHandle(stream ? STD_ERROR_HANDLE
                                            : STD_OUTPUT_HANDLE);
        uint64_t remaining = length - offset;
        DWORD wanted = remaining > 1073741824ULL
                           ? 1073741824UL
                           : (DWORD)remaining;
        DWORD written = 0;
        if (!WriteFile(handle, data + offset, wanted, &written, NULL)) {
            return -1;
        }
        if (written == 0) {
            return -1;
        }
        offset += written;
#else
        int descriptor = stream ? 2 : 1;
        ssize_t written = write(descriptor, data + offset,
                                (size_t)(length - offset));
        if (written < 0) {
            if (errno == EINTR) {
                continue;
            }
            return -1;
        }
        if (written == 0) {
            return -1;
        }
        offset += (uint64_t)written;
#endif
    }
    return 0;
}

static int write_text(int stream, const char *text) {
    return write_all(stream, (const unsigned char *)text,
                     (uint64_t)strlen(text));
}

static int write_pattern(uint64_t stdout_total, uint64_t stderr_total) {
    unsigned char chunk[8192];
    uint64_t stdout_offset = 0;
    uint64_t stderr_offset = 0;
    uint64_t index;
    while (stdout_offset < stdout_total || stderr_offset < stderr_total) {
        if (stdout_offset < stdout_total) {
            uint64_t amount = stdout_total - stdout_offset;
            if (amount > sizeof(chunk)) {
                amount = sizeof(chunk);
            }
            for (index = 0; index < amount; index += 1) {
                chunk[index] = pattern_byte(STDOUT_SEED,
                                            stdout_offset + index);
            }
            if (write_all(0, chunk, amount) != 0) {
                return 0;
            }
            stdout_offset += amount;
        }
        if (stderr_offset < stderr_total) {
            uint64_t amount = stderr_total - stderr_offset;
            if (amount > sizeof(chunk)) {
                amount = sizeof(chunk);
            }
            for (index = 0; index < amount; index += 1) {
                chunk[index] = pattern_byte(STDERR_SEED,
                                            stderr_offset + index);
            }
            if (write_all(1, chunk, amount) != 0) {
                return 0;
            }
            stderr_offset += amount;
        }
    }
    return 0;
}

static void sleep_seconds(int seconds) {
    int iteration;
    if (seconds < 0) {
        seconds = 0;
    }
    for (iteration = 0; iteration < seconds * 10; iteration += 1) {
#if defined(_MSC_VER)
        Sleep(100);
#else
        struct timespec delay;
        delay.tv_sec = 0;
        delay.tv_nsec = 100000000L;
        (void)nanosleep(&delay, NULL);
#endif
    }
}

#if defined(_MSC_VER)
static char *wide_to_utf8(const wchar_t *wide) {
    int length = WideCharToMultiByte(CP_UTF8, 0, wide, -1, NULL, 0, NULL,
                                     NULL);
    char *result;
    if (length <= 0) {
        return NULL;
    }
    result = (char *)malloc((size_t)length);
    if (result == NULL) {
        return NULL;
    }
    if (WideCharToMultiByte(CP_UTF8, 0, wide, -1, result, length, NULL,
                            NULL) != length) {
        free(result);
        return NULL;
    }
    return result;
}
#endif

#if defined(_MSC_VER)
static char *self_path_windows = NULL;
#else
static char self_path_buffer[4096];
#endif

static const char *probe_self_path(void) {
#if defined(_MSC_VER)
    if (self_path_windows == NULL) {
        wchar_t executable[4096];
        DWORD length = GetModuleFileNameW(
            NULL, executable,
            (DWORD)(sizeof(executable) / sizeof(executable[0])));
        if (length == 0 ||
            length >= sizeof(executable) / sizeof(executable[0])) {
            return "";
        }
        self_path_windows = wide_to_utf8(executable);
        if (self_path_windows == NULL) {
            return "";
        }
    }
    return self_path_windows;
#else
    ssize_t length = readlink("/proc/self/exe", self_path_buffer,
                              sizeof(self_path_buffer) - 1);
    if (length < 0 || (uint64_t)length >= sizeof(self_path_buffer)) {
        return "";
    }
    self_path_buffer[length] = '\0';
    return self_path_buffer;
#endif
}

#if defined(_MSC_VER)
static int wide_append_ascii(wchar_t *destination, uint64_t capacity,
                             uint64_t *position, const char *text) {
    while (text[0] != '\0') {
        if (*position + 1 >= capacity) {
            return -1;
        }
        destination[*position] = (wchar_t)(unsigned char)text[0];
        *position += 1;
        text += 1;
    }
    return 0;
}

static int wide_append_wide(wchar_t *destination, uint64_t capacity,
                            uint64_t *position, const wchar_t *text) {
    while (text[0] != 0) {
        if (*position + 1 >= capacity) {
            return -1;
        }
        destination[*position] = text[0];
        *position += 1;
        text += 1;
    }
    return 0;
}
#endif

static int spawn_grandchild(const char *self_path, const char *seconds) {
#if defined(_MSC_VER)
    wchar_t executable[4096];
    wchar_t command[8192];
    uint64_t position = 0;
    DWORD length = GetModuleFileNameW(NULL, executable,
                                      (DWORD)(sizeof(executable) /
                                              sizeof(executable[0])));
    STARTUPINFOW startup;
    PROCESS_INFORMATION info;
    (void)self_path;
    if (length == 0 || length >= sizeof(executable) / sizeof(executable[0])) {
        return -1;
    }
    if (wide_append_ascii(command, sizeof(command) / sizeof(command[0]),
                          &position, "\"") != 0 ||
        wide_append_wide(command, sizeof(command) / sizeof(command[0]),
                         &position, executable) != 0 ||
        wide_append_ascii(command, sizeof(command) / sizeof(command[0]),
                          &position, "\" --yom-runtime-child") != 0 ||
        wide_append_ascii(command, sizeof(command) / sizeof(command[0]),
                          &position, " grandchild-sleep ") != 0 ||
        wide_append_ascii(command, sizeof(command) / sizeof(command[0]),
                          &position, seconds) != 0) {
        return -1;
    }
    command[position] = 0;
    memset(&startup, 0, sizeof(startup));
    memset(&info, 0, sizeof(info));
    startup.cb = (DWORD)sizeof(startup);
    startup.dwFlags = STARTF_USESTDHANDLES;
    startup.hStdInput = GetStdHandle(STD_INPUT_HANDLE);
    startup.hStdOutput = GetStdHandle(STD_OUTPUT_HANDLE);
    startup.hStdError = GetStdHandle(STD_ERROR_HANDLE);
    if (!CreateProcessW(executable, command, NULL, NULL, TRUE, 0, NULL,
                        NULL, &startup, &info)) {
        return -1;
    }
    CloseHandle(info.hThread);
    CloseHandle(info.hProcess);
    return 0;
#else
    pid_t pid = fork();
    if (pid < 0) {
        return -1;
    }
    if (pid == 0) {
        char *grandchild_argv[] = {
            (char *)self_path, (char *)"--yom-runtime-child",
            (char *)"grandchild-sleep", (char *)seconds, NULL};
        execv(self_path, grandchild_argv);
        _exit(127);
    }
    return 0;
#endif
}

static int run_child(int argc, char **argv) {
    const char *mode = argv[2];
    (void)argc;
    if (strcmp(mode, "echo-line") == 0) {
        unsigned char line[1024];
        uint64_t length = 0;
        for (;;) {
            unsigned char byte = 0;
#if defined(_MSC_VER)
            DWORD got = 0;
            if (!ReadFile(GetStdHandle(STD_INPUT_HANDLE), &byte, 1, &got,
                          NULL) ||
                got == 0) {
                break;
            }
#else
            ssize_t got;
            do {
                got = read(0, &byte, 1);
            } while (got < 0 && errno == EINTR);
            if (got <= 0) {
                break;
            }
#endif
            if (byte == '\n') {
                if (write_text(0, "echo:") != 0) {
                    return 2;
                }
                if (length > 0 && write_all(0, line, length) != 0) {
                    return 2;
                }
                if (write_text(0, "\n") != 0) {
                    return 2;
                }
                length = 0;
                continue;
            }
            if (length + 1 < sizeof(line)) {
                line[length] = byte;
                length += 1;
            }
        }
        return 0;
    }
    if (strcmp(mode, "pattern") == 0) {
        uint64_t stdout_total = strtoull(argv[3], NULL, 10);
        uint64_t stderr_total = strtoull(argv[4], NULL, 10);
        int code = (int)strtol(argv[5], NULL, 10);
        (void)write_pattern(stdout_total, stderr_total);
        return code;
    }
    if (strcmp(mode, "write-exit") == 0) {
        if (write_text(0, "final-output\n") != 0 ||
            write_text(1, "final-error\n") != 0) {
            return 2;
        }
        return 6;
    }
    if (strcmp(mode, "early-eof") == 0) {
        if (write_text(0, "out-early\n") != 0) {
            return 2;
        }
#if defined(_MSC_VER)
        (void)CloseHandle(GetStdHandle(STD_OUTPUT_HANDLE));
#else
        (void)close(STDOUT_FILENO);
#endif
        sleep_seconds(2);
        if (write_text(1, "err-late\n") != 0) {
            return 2;
        }
        return 4;
    }
    if (strcmp(mode, "hold-pipe") == 0) {
        if (spawn_grandchild(argv[0], argv[3]) != 0) {
            return 2;
        }
        if (write_text(0, "direct-exited") != 0) {
            return 2;
        }
        return 5;
    }
    if (strcmp(mode, "exit-with") == 0) {
        return (int)strtol(argv[3], NULL, 10);
    }
    if (strcmp(mode, "grandchild-sleep") == 0) {
        sleep_seconds((int)strtol(argv[3], NULL, 10));
        return 0;
    }
    if (strcmp(mode, "sleep") == 0) {
        sleep_seconds((int)strtol(argv[3], NULL, 10));
        return 0;
    }
    return 2;
}

static char child_sentinel;

typedef struct {
    void *arguments;
    void *child;
    int64_t live_before;
    int32_t spawn_status;
} Session;

static void *make_arguments(const char *const *items, uint64_t count) {
    void *arguments = yom_arguments_new(1, 1);
    uint64_t index;
    for (index = 0; index < count; index += 1) {
        yom_arguments_append(
            arguments,
            yom_string_new(items[index], (uint64_t)strlen(items[index]),
                           1, 1),
            1, 1);
    }
    return arguments;
}

static void *make_text_buffer(const char *text) {
    void *buffer = yom_buffer_new(9, 9);
    uint64_t index;
    for (index = 0; text[index] != '\0'; index += 1) {
        yom_buffer_push(buffer, (uint64_t)(unsigned char)text[index], 9, 9);
    }
    return buffer;
}

static void *make_repeated_buffer(unsigned char byte, uint64_t count) {
    void *buffer = yom_buffer_new(9, 9);
    uint64_t index;
    for (index = 0; index < count; index += 1) {
        yom_buffer_push(buffer, (uint64_t)byte, 9, 9);
    }
    return buffer;
}

static void begin_session(Session *session, const char *executable,
                          const char *const *items, uint64_t count) {
    yom_process_test_reset_wait();
    yom_process_test_set_reader_error(0);
    session->live_before = yom_live_allocations();
    session->arguments = make_arguments(items, count);
    session->child = &child_sentinel;
    session->spawn_status =
        yom_process_spawn(executable, session->arguments, &session->child);
}

static int end_session(Session *session) {
    if (session->child != NULL && session->child != &child_sentinel) {
        yom_child_drop(session->child);
    }
    session->child = NULL;
    yom_arguments_drop(session->arguments);
    session->arguments = NULL;
    return yom_live_allocations() == session->live_before ? 0 : 1;
}

static int check_buffer_bytes(const void *buffer,
                              const unsigned char *expected,
                              uint64_t length, const char *label) {
    uint64_t index;
    if (buffer == NULL) {
        fprintf(stderr, "probe failure %s: NULL buffer\n", label);
        return 1;
    }
    if (yom_buffer_len(buffer) != length) {
        fprintf(stderr, "probe failure %s: length %llu, expected %llu\n",
                label, (unsigned long long)yom_buffer_len(buffer),
                (unsigned long long)length);
        return 1;
    }
    for (index = 0; index < length; index += 1) {
        if (yom_buffer_get(buffer, (int64_t)index, 1, 1) !=
            (uint64_t)expected[index]) {
            fprintf(stderr, "probe failure %s: byte %llu mismatch\n",
                    label, (unsigned long long)index);
            return 1;
        }
    }
    return 0;
}

static int check_buffer_text(const void *buffer, const char *expected,
                             const char *label) {
    return check_buffer_bytes(buffer, (const unsigned char *)expected,
                              (uint64_t)strlen(expected), label);
}

static int check_pattern_buffer(const void *buffer, unsigned int seed,
                                uint64_t length, const char *label) {
    uint64_t index;
    if (buffer == NULL || yom_buffer_len(buffer) != length) {
        fprintf(stderr, "probe failure %s: pattern length mismatch\n",
                label);
        return 1;
    }
    for (index = 0; index < length; index += 1) {
        if (yom_buffer_get(buffer, (int64_t)index, 1, 1) !=
            (uint64_t)pattern_byte(seed, index)) {
            fprintf(stderr, "probe failure %s: pattern byte %llu\n",
                    label, (unsigned long long)index);
            return 1;
        }
    }
    return 0;
}

static uint64_t buffer_total_length(const void *first, const void *second) {
    uint64_t total = 0;
    if (first != NULL) {
        total += yom_buffer_len(first);
    }
    if (second != NULL) {
        total += yom_buffer_len(second);
    }
    return total;
}

static int append_chunk_copy(void *accumulator, void *copy) {
    uint64_t length;
    uint64_t index;
    if (copy == NULL) {
        return 1;
    }
    length = yom_buffer_len(copy);
    for (index = 0; index < length; index += 1) {
        yom_buffer_push(accumulator,
                        yom_buffer_get(copy, (int64_t)index, 7, 3), 7, 3);
    }
    yom_buffer_drop(copy);
    return 0;
}

/* One pump whose fresh chunks are folded into the accumulators
 * (either may be NULL). Returns the raw pump status. */
static int32_t pump_once(void *child, const void *input, int64_t offset,
                         int64_t timeout_ms, void *acc_stdout,
                         void *acc_stderr, int64_t *accepted_out) {
    int64_t accepted = -777;
    int32_t status = yom_process_pump(child, input, offset, timeout_ms,
                                      &accepted);
    *accepted_out = accepted;
    if (status != -1) {
        return status;
    }
    if (acc_stdout != NULL &&
        append_chunk_copy(acc_stdout,
                          yom_process_stdout_chunk(child, 7, 3)) != 0) {
        return 900;
    }
    if (acc_stderr != NULL &&
        append_chunk_copy(acc_stderr,
                          yom_process_stderr_chunk(child, 7, 3)) != 0) {
        return 901;
    }
    return -1;
}

static int collect_until_done(void *child, const void *input, int64_t offset,
                              void *acc_stdout, void *acc_stderr) {
    int iterations = 0;
    int stalls = 0;
    while (!yom_process_done(child)) {
        uint64_t before = buffer_total_length(acc_stdout, acc_stderr);
        int64_t accepted = -1;
        int32_t status = pump_once(child, input, offset, 200, acc_stdout,
                                   acc_stderr, &accepted);
        if (status != -1) {
            fprintf(stderr, "probe failure collect: status %d\n",
                    (int)status);
            return 70;
        }
        if (accepted != 0) {
            fprintf(stderr, "probe failure collect: accepted %lld\n",
                    (long long)accepted);
            return 71;
        }
        if (buffer_total_length(acc_stdout, acc_stderr) == before &&
            !yom_process_done(child)) {
            stalls += 1;
            if (stalls > 50) {
                return 72;
            }
        } else {
            stalls = 0;
        }
        iterations += 1;
        if (iterations > 100000) {
            return 73;
        }
    }
    return 0;
}

static int collect_until_length(void *child, const void *input,
                                int64_t offset, void *acc_stdout,
                                uint64_t target, int64_t timeout_ms) {
    int iterations = 0;
    int stalls = 0;
    while (yom_buffer_len(acc_stdout) < target &&
           !yom_process_done(child)) {
        uint64_t before = yom_buffer_len(acc_stdout);
        int64_t accepted = -1;
        int32_t status = pump_once(child, input, offset, timeout_ms,
                                   acc_stdout, NULL, &accepted);
        if (status != -1) {
            fprintf(stderr, "probe failure collect-to: status %d\n",
                    (int)status);
            return 80;
        }
        if (accepted != 0) {
            fprintf(stderr, "probe failure collect-to: accepted %lld\n",
                    (long long)accepted);
            return 81;
        }
        if (yom_buffer_len(acc_stdout) == before) {
            stalls += 1;
            if (stalls > 50) {
                return 82;
            }
        } else {
            stalls = 0;
        }
        iterations += 1;
        if (iterations > 100000) {
            return 83;
        }
    }
    return yom_buffer_len(acc_stdout) >= target ? 0 : 84;
}

static int expect_spawn_error(const char *executable,
                              const char *const *items, uint64_t count,
                              int32_t expected, const char *label) {
    Session session;
    begin_session(&session, executable, items, count);
    if (session.spawn_status != expected || session.child != NULL) {
        fprintf(stderr,
                "probe failure %s: spawn status %d child %p, "
                "expected %d/NULL\n",
                label, (int)session.spawn_status, session.child,
                (int)expected);
        (void)end_session(&session);
        return 1;
    }
    if (end_session(&session) != 0) {
        fprintf(stderr, "probe failure %s: live allocations changed\n",
                label);
        return 1;
    }
    return 0;
}

static int section_validation(const char *self_path) {
    static const char *valid_items[] = {"--yom-runtime-child", "exit-with",
                                        "0"};
    static const char invalid_arg[] = {'a', (char)0xFF, 0};
    static const char invalid_abs_path[] = {'/', (char)0xFF, 'x', 0};
    static const char invalid_rel_path[] = {(char)0xFF, 'x', 0};
    static const char *invalid_items[] = {"--yom-runtime-child",
                                          "exit-with", "0", invalid_arg};
    uint64_t valid_count =
        (uint64_t)(sizeof(valid_items) / sizeof(valid_items[0]));
    uint64_t invalid_count =
        (uint64_t)(sizeof(invalid_items) / sizeof(invalid_items[0]));
#if defined(_MSC_VER)
    const char *missing = "C:\\nonexistent-yom-7f3a\\child.exe";
    const char *missing_bat = "C:\\nonexistent-yom-7f3a\\child.BAT";
    int32_t bat_expected = 1;
#else
    const char *missing = "/nonexistent-yom-7f3a/child";
    const char *missing_bat = "/nonexistent-yom-7f3a/child.BAT";
    int32_t bat_expected = 2;
#endif
    if (expect_spawn_error(NULL, valid_items, valid_count, 0,
                           "null exe") != 0) {
        return 10;
    }
    if (expect_spawn_error("", valid_items, valid_count, 0,
                           "empty exe") != 0) {
        return 11;
    }
    if (expect_spawn_error("relative-child", valid_items, valid_count, 0,
                           "relative exe") != 0) {
        return 12;
    }
    if (expect_spawn_error(missing, valid_items, valid_count, 2,
                           "missing exe") != 0) {
        return 13;
    }
    if (expect_spawn_error(missing_bat, valid_items, valid_count,
                           bat_expected, "batch exe") != 0) {
        return 14;
    }
    if (expect_spawn_error(self_path, invalid_items, invalid_count, 1,
                           "invalid arg valid exe") != 0) {
        return 15;
    }
    if (expect_spawn_error(missing, invalid_items, invalid_count, 1,
                           "invalid arg beats launch") != 0) {
        return 16;
    }
    if (expect_spawn_error(invalid_abs_path, valid_items, valid_count, 0,
                           "invalid utf8 absolute exe") != 0) {
        return 20;
    }
    if (expect_spawn_error(invalid_rel_path, valid_items, valid_count, 0,
                           "invalid utf8 relative exe") != 0) {
        return 21;
    }
    {
        int64_t before = yom_live_allocations();
        void *arguments = make_arguments(valid_items, valid_count);
        int32_t status = yom_process_spawn(self_path, arguments, NULL);
        yom_arguments_drop(arguments);
        if (status != 1 || yom_live_allocations() != before) {
            return 17;
        }
    }
    if (yom_process_exited(NULL) != 0 || yom_process_done(NULL) != 0 ||
        yom_process_stdin_closed(NULL) != 0 ||
        yom_process_stdout_chunk(NULL, 1, 1) != NULL ||
        yom_process_stderr_chunk(NULL, 1, 1) != NULL) {
        return 18;
    }
    if (yom_live_allocations() != 0) {
        return 19;
    }
    return 0;
}

static int section_duplex(const char *self_path) {
    static const char *items[] = {"--yom-runtime-child", "echo-line"};
    Session session;
    void *empty;
    void *line_one;
    void *line_two;
    void *accumulator;
    int64_t accepted = -1;
    int32_t status;
    int32_t kind = -9;
    int64_t detail = -9;
    begin_session(&session, self_path, items,
                  (uint64_t)(sizeof(items) / sizeof(items[0])));
    if (session.spawn_status != -1 || session.child == NULL ||
        session.child == &child_sentinel) {
        (void)end_session(&session);
        return 10;
    }
    empty = make_text_buffer("");
    line_one = make_text_buffer("one\n");
    line_two = make_text_buffer("two\n");
    accumulator = yom_buffer_new(9, 9);
    /* First request: written, then only its echo is collected
     * before the second request exists. */
    status = pump_once(session.child, line_one, 0, 2000, accumulator, NULL,
                       &accepted);
    if (status != -1 || accepted != 4) {
        goto fail_allocs;
    }
    /* The first echo is collected with an indefinite (-1) pump,
     * which must return on that progress rather than hang. */
    if (collect_until_length(session.child, empty, 0, accumulator,
                             (uint64_t)strlen("echo:one\n"), -1) != 0) {
        goto fail_allocs;
    }
    if (check_buffer_text(accumulator, "echo:one\n", "duplex first") != 0) {
        goto fail_allocs;
    }
    status = pump_once(session.child, line_two, 0, 2000, accumulator, NULL,
                       &accepted);
    if (status != -1 || accepted != 4) {
        goto fail_allocs;
    }
    if (collect_until_length(session.child, empty, 0, accumulator,
                             (uint64_t)strlen("echo:one\necho:two\n"),
                             2000) != 0) {
        goto fail_allocs;
    }
    if (check_buffer_text(accumulator, "echo:one\necho:two\n",
                          "duplex second") != 0) {
        goto fail_allocs;
    }
    /* Closing stdin is idempotent before finalization. */
    if (yom_process_close_stdin(session.child) != -1 ||
        yom_process_stdin_closed(session.child) != 1 ||
        yom_process_close_stdin(session.child) != -1 ||
        yom_process_stdin_closed(session.child) != 1) {
        goto fail_allocs;
    }
    if (collect_until_done(session.child, empty, 0, accumulator, NULL) !=
        0) {
        goto fail_allocs;
    }
    if (yom_process_finish(session.child, &kind, &detail) != -1 ||
        kind != 0 || detail != 0 || yom_process_exited(session.child) != 1 ||
        yom_process_done(session.child) != 1 ||
        yom_process_stdin_closed(session.child) != 1) {
        fprintf(stderr, "probe failure duplex finish\n");
        goto fail_allocs;
    }
    {
        void *chunk = yom_process_stdout_chunk(session.child, 7, 3);
        if (chunk == NULL) {
            goto fail_allocs;
        }
        yom_buffer_drop(chunk);
    }
    yom_buffer_drop(empty);
    yom_buffer_drop(line_one);
    yom_buffer_drop(line_two);
    yom_buffer_drop(accumulator);
    return end_session(&session) != 0 ? 90 : 0;
fail_allocs:
    yom_buffer_drop(empty);
    yom_buffer_drop(line_one);
    yom_buffer_drop(line_two);
    yom_buffer_drop(accumulator);
    (void)end_session(&session);
    return 91;
}

static int section_drain(const char *self_path) {
    static const char *items[] = {"--yom-runtime-child", "pattern",
                                  "150000", "70000", "7"};
    Session session;
    void *empty;
    void *acc_stdout;
    void *acc_stderr;
    int64_t accepted = -1;
    int32_t status;
    int32_t kind = 123;
    int64_t detail = 456;
    uint64_t first_stdout = 0;
    uint64_t first_stderr = 0;
    void *chunk;
    begin_session(&session, self_path, items,
                  (uint64_t)(sizeof(items) / sizeof(items[0])));
    if (session.spawn_status != -1 || session.child == NULL ||
        session.child == &child_sentinel) {
        (void)end_session(&session);
        return 10;
    }
    empty = make_text_buffer("");
    acc_stdout = yom_buffer_new(9, 9);
    acc_stderr = yom_buffer_new(9, 9);
    /* A premature finish changes nothing and zeroes its outputs. */
    if (yom_process_finish(session.child, &kind, &detail) != 1 ||
        kind != 0 || detail != 0) {
        goto fail_allocs;
    }
    /* The first pump reads at most one pipe-filling step; its
     * chunks must survive a rejected pump untouched. */
    status = pump_once(session.child, empty, 0, 5000, acc_stdout, acc_stderr,
                       &accepted);
    if (status != -1 || accepted != 0) {
        goto fail_allocs;
    }
    first_stdout = yom_buffer_len(acc_stdout);
    first_stderr = yom_buffer_len(acc_stderr);
    if (first_stdout == 0) {
        goto fail_allocs;
    }
    chunk = yom_process_stdout_chunk(session.child, 7, 3);
    if (chunk == NULL || yom_buffer_len(chunk) != first_stdout) {
        goto fail_allocs;
    }
    yom_buffer_drop(chunk);
    chunk = yom_process_stderr_chunk(session.child, 7, 3);
    if (chunk == NULL || yom_buffer_len(chunk) != first_stderr) {
        goto fail_allocs;
    }
    yom_buffer_drop(chunk);
    accepted = -55;
    if (yom_process_pump(session.child, empty, 99, 0, &accepted) != 1 ||
        accepted != 0) {
        goto fail_allocs;
    }
    chunk = yom_process_stdout_chunk(session.child, 7, 3);
    if (chunk == NULL || yom_buffer_len(chunk) != first_stdout) {
        goto fail_allocs;
    }
    yom_buffer_drop(chunk);
    chunk = yom_process_stderr_chunk(session.child, 7, 3);
    if (chunk == NULL || yom_buffer_len(chunk) != first_stderr) {
        goto fail_allocs;
    }
    yom_buffer_drop(chunk);
    if (collect_until_done(session.child, empty, 0, acc_stdout,
                           acc_stderr) != 0) {
        goto fail_allocs;
    }
    kind = -9;
    detail = -9;
    if (yom_process_finish(session.child, &kind, &detail) != -1 ||
        kind != 0 || detail != 7 || yom_process_exited(session.child) != 1 ||
        yom_process_done(session.child) != 1 ||
        yom_process_stdin_closed(session.child) != 1) {
        fprintf(stderr, "probe failure drain finish\n");
        goto fail_allocs;
    }
    if (check_pattern_buffer(acc_stdout, STDOUT_SEED, 150000,
                             "drain stdout") != 0 ||
        check_pattern_buffer(acc_stderr, STDERR_SEED, 70000,
                             "drain stderr") != 0) {
        goto fail_allocs;
    }
    yom_buffer_drop(empty);
    yom_buffer_drop(acc_stdout);
    yom_buffer_drop(acc_stderr);
    return end_session(&session) != 0 ? 90 : 0;
fail_allocs:
    yom_buffer_drop(empty);
    yom_buffer_drop(acc_stdout);
    yom_buffer_drop(acc_stderr);
    (void)end_session(&session);
    return 91;
}

static int section_broken(const char *self_path) {
    static const char *items[] = {"--yom-runtime-child", "write-exit"};
    Session session;
    void *input;
    void *acc_stdout;
    void *acc_stderr;
    int64_t offset = 0;
    int iterations = 0;
    int stalls = 0;
    int32_t kind = -9;
    int64_t detail = -9;
    begin_session(&session, self_path, items,
                  (uint64_t)(sizeof(items) / sizeof(items[0])));
    if (session.spawn_status != -1 || session.child == NULL ||
        session.child == &child_sentinel) {
        (void)end_session(&session);
        return 10;
    }
    /* Far more input than any pipe buffer, into a child that
     * writes its final output and exits without reading:
     * acceptance must stop at a broken pipe, the final output
     * must still drain, and (Linux) the host must survive the
     * EPIPE with SIGPIPE at its default disposition - the writer
     * masks the signal and consumes the pending delivery left by
     * restoring the mask, so this probe process is not killed. */
#if !defined(_MSC_VER)
    (void)signal(SIGPIPE, SIG_DFL);
#endif
    input = make_repeated_buffer('x', 200000);
    acc_stdout = yom_buffer_new(9, 9);
    acc_stderr = yom_buffer_new(9, 9);
    while (!yom_process_stdin_closed(session.child) && iterations < 1000) {
        int64_t before = offset;
        int64_t accepted = -1;
        int32_t status = pump_once(session.child, input, offset, 100,
                                   acc_stdout, acc_stderr, &accepted);
        iterations += 1;
        if (status != -1) {
            fprintf(stderr, "probe failure broken: status %d\n",
                    (int)status);
            goto fail_input;
        }
        if (accepted < 0 ||
            (uint64_t)accepted > (uint64_t)200000 - (uint64_t)offset) {
            goto fail_input;
        }
        offset += accepted;
        if (offset == before && !yom_process_stdin_closed(session.child)) {
            stalls += 1;
            if (stalls > 50) {
                break;
            }
        } else {
            stalls = 0;
        }
    }
    if (!yom_process_stdin_closed(session.child) || offset >= 200000) {
        fprintf(stderr,
                "probe failure broken: closed=%d offset=%lld\n",
                (int)yom_process_stdin_closed(session.child),
                (long long)offset);
        goto fail_input;
    }
    /* At the end of the input the pump only drains, to done; the
     * output written before the child exited is retained. */
    if (collect_until_done(session.child, input, 200000, acc_stdout,
                           acc_stderr) != 0) {
        goto fail_input;
    }
    if (check_buffer_text(acc_stdout, "final-output\n",
                          "broken retained stdout") != 0 ||
        check_buffer_text(acc_stderr, "final-error\n",
                          "broken retained stderr") != 0) {
        goto fail_input;
    }
    if (yom_process_finish(session.child, &kind, &detail) != -1 ||
        kind != 0 || detail != 6) {
        goto fail_input;
    }
    yom_buffer_drop(input);
    yom_buffer_drop(acc_stdout);
    yom_buffer_drop(acc_stderr);
    return end_session(&session) != 0 ? 90 : 0;
fail_input:
    yom_buffer_drop(input);
    yom_buffer_drop(acc_stdout);
    yom_buffer_drop(acc_stderr);
    (void)end_session(&session);
    return 91;
}

static int phase_timeout(const char *self_path) {
    static const char *items[] = {"--yom-runtime-child", "sleep", "1"};
    Session session;
    void *empty;
    int64_t accepted = -1;
    int64_t start;
    int64_t elapsed;
    int32_t kind = -9;
    int64_t detail = -9;
    begin_session(&session, self_path, items,
                  (uint64_t)(sizeof(items) / sizeof(items[0])));
    if (session.spawn_status != -1 || session.child == NULL ||
        session.child == &child_sentinel) {
        (void)end_session(&session);
        return 10;
    }
    empty = make_text_buffer("");
    /* Positive timeout expiry on a live, silent child. */
    start = yom_monotonic_ns(0, 0);
    if (yom_process_pump(session.child, empty, 0, 250, &accepted) != -1 ||
        accepted != 0) {
        goto fail_allocs;
    }
    elapsed = (yom_monotonic_ns(0, 0) - start) / 1000000LL;
    if (elapsed < 150 || elapsed >= 3000 ||
        yom_process_exited(session.child) != 0) {
        fprintf(stderr, "probe failure timeout expiry: elapsed %lld\n",
                (long long)elapsed);
        goto fail_allocs;
    }
    /* An indefinite pump waits for the remaining sleep. Closing the
     * pipes can wake poll before waitpid can observe direct exit. */
    start = yom_monotonic_ns(0, 0);
    accepted = -55;
    if (yom_process_pump(session.child, empty, 0, -1, &accepted) != -1 ||
        accepted != 0) {
        goto fail_allocs;
    }
    elapsed = (yom_monotonic_ns(0, 0) - start) / 1000000LL;
    if (elapsed < 400 || elapsed >= 4000) {
        fprintf(stderr, "probe failure indefinite pump: elapsed %lld\n",
                (long long)elapsed);
        goto fail_allocs;
    }
    if (collect_until_done(session.child, empty, 0, NULL, NULL) != 0 ||
        yom_process_exited(session.child) != 1) {
        goto fail_allocs;
    }
    if (yom_process_finish(session.child, &kind, &detail) != -1 ||
        kind != 0 || detail != 0) {
        goto fail_allocs;
    }
    yom_buffer_drop(empty);
    return end_session(&session) != 0 ? 90 : 0;
fail_allocs:
    yom_buffer_drop(empty);
    (void)end_session(&session);
    return 91;
}

static int phase_early_eof(const char *self_path) {
    static const char *items[] = {"--yom-runtime-child", "early-eof"};
    Session session;
    void *empty;
    void *acc_stdout;
    void *acc_stderr;
    int64_t accepted = -1;
    int32_t kind = -9;
    int64_t detail = -9;
    begin_session(&session, self_path, items,
                  (uint64_t)(sizeof(items) / sizeof(items[0])));
    if (session.spawn_status != -1 || session.child == NULL ||
        session.child == &child_sentinel) {
        (void)end_session(&session);
        return 10;
    }
    empty = make_text_buffer("");
    acc_stdout = yom_buffer_new(9, 9);
    acc_stderr = yom_buffer_new(9, 9);
    if (collect_until_length(session.child, empty, 0, acc_stdout,
                             (uint64_t)strlen("out-early\n"), 200) != 0) {
        goto fail_allocs;
    }
    /* One zero poll lets the stdout EOF transition land while
     * stderr is still open and the child is still sleeping:
     * early EOF on one stream is neither exit nor done. */
    if (pump_once(session.child, empty, 0, 0, acc_stdout, acc_stderr,
                  &accepted) != -1 ||
        accepted != 0 || yom_process_done(session.child) != 0 ||
        yom_process_exited(session.child) != 0 ||
        yom_buffer_len(acc_stderr) != 0) {
        goto fail_allocs;
    }
    if (collect_until_done(session.child, empty, 0, acc_stdout,
                           acc_stderr) != 0) {
        goto fail_allocs;
    }
    if (check_buffer_text(acc_stdout, "out-early\n",
                          "early-eof stdout") != 0 ||
        check_buffer_text(acc_stderr, "err-late\n",
                          "early-eof stderr") != 0 ||
        yom_process_finish(session.child, &kind, &detail) != -1 ||
        kind != 0 || detail != 4) {
        goto fail_allocs;
    }
    yom_buffer_drop(empty);
    yom_buffer_drop(acc_stdout);
    yom_buffer_drop(acc_stderr);
    return end_session(&session) != 0 ? 90 : 0;
fail_allocs:
    fprintf(stderr, "probe failure: early EOF progression\n");
    yom_buffer_drop(empty);
    yom_buffer_drop(acc_stdout);
    yom_buffer_drop(acc_stderr);
    (void)end_session(&session);
    return 91;
}

static int phase_descendant(const char *self_path) {
    static const char *items[] = {"--yom-runtime-child", "hold-pipe", "5"};
    Session session;
    void *empty;
    void *accumulator;
    int64_t accepted = -1;
    int64_t start;
    int64_t elapsed;
    int32_t kind = 123;
    int64_t detail = 456;
    int iterations = 0;
    begin_session(&session, self_path, items,
                  (uint64_t)(sizeof(items) / sizeof(items[0])));
    if (session.spawn_status != -1 || session.child == NULL ||
        session.child == &child_sentinel) {
        (void)end_session(&session);
        return 10;
    }
    empty = make_text_buffer("");
    accumulator = yom_buffer_new(9, 9);
    /* Exit may be observed between the stdout read and status poll. */
    while (!yom_process_exited(session.child) ||
           yom_buffer_len(accumulator) < (int64_t)(sizeof("direct-exited") - 1)) {
        int32_t status;
        iterations += 1;
        if (iterations > 200) {
            goto fail_allocs;
        }
        status = pump_once(session.child, empty, 0, 50, accumulator, NULL,
                           &accepted);
        if (status != -1 || accepted != 0) {
            goto fail_allocs;
        }
    }
    /* The direct child has exited (its termination is cached)
     * but a grandchild inherits both pipes, so EOF - and done -
     * cannot arrive. Cancellation must return that cached
     * termination promptly instead of waiting for pipe EOF, and
     * must not wait a second time for a second return. */
    if (yom_process_done(session.child) != 0 ||
        check_buffer_text(accumulator, "direct-exited",
                          "descendant stdout") != 0) {
        goto fail_allocs;
    }
    start = yom_monotonic_ns(0, 0);
    if (yom_process_cancel(session.child, &kind, &detail) != -1) {
        goto fail_allocs;
    }
    elapsed = (yom_monotonic_ns(0, 0) - start) / 1000000LL;
    if (elapsed >= 2000 || kind != 0 || detail != 5 ||
        yom_process_exited(session.child) != 1 ||
        yom_process_done(session.child) != 1 ||
        yom_process_stdin_closed(session.child) != 1) {
        fprintf(stderr,
                "probe failure descendant cancel: elapsed %lld "
                "kind %d detail %lld\n",
                (long long)elapsed, (int)kind, (long long)detail);
        goto fail_allocs;
    }
    kind = 123;
    detail = 456;
    if (yom_process_cancel(session.child, &kind, &detail) != 1 ||
        kind != 0 || detail != 0) {
        goto fail_allocs;
    }
    yom_buffer_drop(empty);
    yom_buffer_drop(accumulator);
    return end_session(&session) != 0 ? 90 : 0;
fail_allocs:
    fprintf(stderr, "probe failure: descendant progression\n");
    yom_buffer_drop(empty);
    yom_buffer_drop(accumulator);
    (void)end_session(&session);
    return 91;
}

static int section_progression(const char *self_path) {
    int result = phase_timeout(self_path);
    if (result != 0) {
        return result;
    }
    result = phase_early_eof(self_path);
    if (result != 0) {
        return result;
    }
    return phase_descendant(self_path);
}

static int section_cancel(const char *self_path) {
    static const char *items[] = {"--yom-runtime-child", "sleep", "5"};
    Session session;
    Session scripted;
    void *empty;
    void *short_input;
    int64_t accepted = -1;
    int64_t start;
    int64_t elapsed;
    int32_t kind = 123;
    int64_t detail = 456;
    void *chunk;
#if defined(_MSC_VER)
    int32_t expected_kind = 0;
    int64_t expected_detail = 1;
#else
    int32_t expected_kind = 1;
    int64_t expected_detail = 9;
#endif
    begin_session(&session, self_path, items,
                  (uint64_t)(sizeof(items) / sizeof(items[0])));
    if (session.spawn_status != -1 || session.child == NULL ||
        session.child == &child_sentinel) {
        (void)end_session(&session);
        return 10;
    }
    empty = make_text_buffer("");
    short_input = make_text_buffer("ab");
    /* A zero poll on a live child makes no progress. */
    if (yom_process_pump(session.child, empty, 0, 0, &accepted) != -1 ||
        accepted != 0 || yom_process_exited(session.child) != 0 ||
        yom_process_done(session.child) != 0 ||
        yom_process_stdin_closed(session.child) != 0) {
        goto fail_allocs;
    }
    /* A positive timeout on a live, silent child expires with
     * no progress instead of returning early or hanging. */
    start = yom_monotonic_ns(0, 0);
    accepted = -55;
    if (yom_process_pump(session.child, empty, 0, 250, &accepted) != -1 ||
        accepted != 0) {
        goto fail_allocs;
    }
    elapsed = (yom_monotonic_ns(0, 0) - start) / 1000000LL;
    if (elapsed < 150 || elapsed >= 3000 ||
        yom_process_exited(session.child) != 0 ||
        yom_process_done(session.child) != 0) {
        fprintf(stderr, "probe failure positive timeout: elapsed %lld\n",
                (long long)elapsed);
        goto fail_allocs;
    }
    /* Invalid offset and timeout are rejected before any I/O. */
    accepted = -55;
    if (yom_process_pump(session.child, short_input, 3, 0, &accepted) != 1 ||
        accepted != 0) {
        goto fail_allocs;
    }
    accepted = -55;
    if (yom_process_pump(session.child, short_input, 0, -2, &accepted) !=
            1 ||
        accepted != 0) {
        goto fail_allocs;
    }
    chunk = yom_process_stdout_chunk(session.child, 7, 3);
    if (chunk == NULL || yom_buffer_len(chunk) != 0) {
        goto fail_allocs;
    }
    yom_buffer_drop(chunk);
    /* Premature finish is rejected and zeroes its outputs. */
    if (yom_process_finish(session.child, &kind, &detail) != 1 ||
        kind != 0 || detail != 0) {
        goto fail_allocs;
    }
    start = yom_monotonic_ns(0, 0);
    kind = -9;
    detail = -9;
    if (yom_process_cancel(session.child, &kind, &detail) != -1) {
        goto fail_allocs;
    }
    elapsed = (yom_monotonic_ns(0, 0) - start) / 1000000LL;
    if (elapsed >= 4000 || kind != expected_kind ||
        detail != expected_detail ||
        yom_process_exited(session.child) != 1 ||
        yom_process_done(session.child) != 1 ||
        yom_process_stdin_closed(session.child) != 1) {
        fprintf(stderr,
                "probe failure cancel: elapsed %lld kind %d detail %lld\n",
                (long long)elapsed, (int)kind, (long long)detail);
        goto fail_allocs;
    }
    chunk = yom_process_stderr_chunk(session.child, 7, 3);
    if (chunk == NULL) {
        goto fail_allocs;
    }
    yom_buffer_drop(chunk);
    /* Every mutation after finalization is invalid. */
    accepted = -55;
    kind = 123;
    detail = 456;
    if (yom_process_pump(session.child, empty, 0, 0, &accepted) != 1 ||
        accepted != 0 ||
        yom_process_close_stdin(session.child) != 1 ||
        yom_process_finish(session.child, &kind, &detail) != 1 ||
        kind != 0 || detail != 0 ||
        yom_process_cancel(session.child, &kind, &detail) != 1) {
        goto fail_allocs;
    }
    /* Scripted simultaneous reader + status failures: the pump
     * records the reader failure sticky, still polls status, and
     * reports Wait (never Capture, never a write). Finalize then
     * reports Wait over the sticky Capture under script 2; a
     * retry cannot return the termination twice (Linux wait fails
     * on the already-reaped pid, Windows reports the sticky
     * Capture), and drop still releases everything. */
    {
        static const char *sleep_items[] = {"--yom-runtime-child", "sleep",
                                            "5"};
#if defined(_MSC_VER)
        int32_t retry_expected = 3;
#else
        int32_t retry_expected = 4;
#endif
        int32_t status;
        begin_session(&scripted, self_path, sleep_items,
                      (uint64_t)(sizeof(sleep_items) /
                                 sizeof(sleep_items[0])));
        if (scripted.spawn_status != -1 || scripted.child == NULL ||
            scripted.child == &child_sentinel) {
            (void)end_session(&scripted);
            goto fail_allocs;
        }
        yom_process_test_reset_wait();
        yom_process_test_set_wait_script(3);
        yom_process_test_set_reader_error(1);
        accepted = -55;
        status = yom_process_pump(scripted.child, short_input, 0, 0,
                                  &accepted);
        if (status != 4 || accepted != 0 ||
            yom_process_stdin_closed(scripted.child) != 0 ||
            yom_process_exited(scripted.child) != 0 ||
            yom_process_done(scripted.child) != 0) {
            fprintf(stderr,
                    "probe failure scripted simultaneous: status %d\n",
                    (int)status);
            goto fail_scripted;
        }
        chunk = yom_process_stdout_chunk(scripted.child, 7, 3);
        if (chunk == NULL || yom_buffer_len(chunk) != 0) {
            goto fail_scripted;
        }
        yom_buffer_drop(chunk);
        chunk = NULL;
        yom_process_test_reset_wait();
        yom_process_test_set_wait_script(2);
        kind = 123;
        detail = 456;
        start = yom_monotonic_ns(0, 0);
        status = yom_process_cancel(scripted.child, &kind, &detail);
        elapsed = (yom_monotonic_ns(0, 0) - start) / 1000000LL;
        if (status != 4 || kind != 0 || detail != 0 || elapsed >= 4000) {
            fprintf(stderr,
                    "probe failure scripted cancel: status %d elapsed %lld\n",
                    (int)status, (long long)elapsed);
            goto fail_scripted;
        }
        kind = 123;
        detail = 456;
        status = yom_process_cancel(scripted.child, &kind, &detail);
        if (status != retry_expected || kind != 0 || detail != 0) {
            fprintf(stderr,
                    "probe failure scripted retry: status %d "
                    "expected %d\n",
                    (int)status, (int)retry_expected);
            goto fail_scripted;
        }
        yom_process_test_reset_wait();
        yom_process_test_set_reader_error(0);
        yom_child_drop(scripted.child);
        scripted.child = NULL;
        if (end_session(&scripted) != 0) {
            goto fail_allocs;
        }
    }
    yom_buffer_drop(empty);
    yom_buffer_drop(short_input);
    return end_session(&session) != 0 ? 90 : 0;
fail_scripted:
    (void)end_session(&scripted);
fail_allocs:
    yom_buffer_drop(empty);
    yom_buffer_drop(short_input);
    (void)end_session(&session);
    return 91;
}

static int section_drop(const char *self_path) {
    static const char *items[] = {"--yom-runtime-child", "sleep", "5"};
    Session session;
    void *empty;
    int64_t accepted = -1;
    int64_t start;
    int64_t elapsed;
    begin_session(&session, self_path, items,
                  (uint64_t)(sizeof(items) / sizeof(items[0])));
    if (session.spawn_status != -1 || session.child == NULL ||
        session.child == &child_sentinel) {
        (void)end_session(&session);
        return 10;
    }
    empty = make_text_buffer("");
    if (yom_process_pump(session.child, empty, 0, 0, &accepted) != -1 ||
        accepted != 0) {
        yom_buffer_drop(empty);
        (void)end_session(&session);
        return 20;
    }
    start = yom_monotonic_ns(0, 0);
    /* Exercise the drop-only leaf used for active enum and struct fields. */
    static const uint8_t child_descriptor[16] = {0, 0, 0, 0, 0, 0, 9};
    yom_drop_value(session.child, child_descriptor);
    session.child = NULL;
    elapsed = (yom_monotonic_ns(0, 0) - start) / 1000000LL;
    yom_buffer_drop(empty);
    if (end_session(&session) != 0) {
        return 30;
    }
    if (elapsed >= 4000) {
        fprintf(stderr, "probe failure drop: elapsed %lld ms\n",
                (long long)elapsed);
        return 31;
    }
    return 0;
}

static int run_main(int argc, char **argv) {
    const char *self_path;
    yom_runtime_init();
    if (argc >= 3 && strcmp(argv[1], "--yom-runtime-child") == 0) {
        return run_child(argc, argv);
    }
    if (argc < 2) {
        return 2;
    }
    self_path = probe_self_path();
    if (self_path[0] == '\0') {
        fprintf(stderr, "probe failure: self path unavailable\n");
        return 3;
    }
    if (strcmp(argv[1], "validation") == 0) {
        return section_validation(self_path);
    }
    if (strcmp(argv[1], "duplex") == 0) {
        return section_duplex(self_path);
    }
    if (strcmp(argv[1], "drain") == 0) {
        return section_drain(self_path);
    }
    if (strcmp(argv[1], "broken") == 0) {
        return section_broken(self_path);
    }
    if (strcmp(argv[1], "progression") == 0) {
        return section_progression(self_path);
    }
    if (strcmp(argv[1], "cancel") == 0) {
        return section_cancel(self_path);
    }
    if (strcmp(argv[1], "drop") == 0) {
        return section_drop(self_path);
    }
    fprintf(stderr, "probe failure: unknown section %s\n", argv[1]);
    return 2;
}

#if defined(_MSC_VER)
int wmain(int argc, wchar_t **wide_argv) {
    char **argv = (char **)malloc((size_t)argc * sizeof(char *));
    int index;
    int result;
    if (argv == NULL) {
        return 2;
    }
    for (index = 0; index < argc; index += 1) {
        argv[index] = wide_to_utf8(wide_argv[index]);
        if (argv[index] == NULL) {
            int cleanup;
            for (cleanup = 0; cleanup < index; cleanup += 1) {
                free(argv[cleanup]);
            }
            free(argv);
            return 2;
        }
    }
    result = run_main(argc, argv);
    for (index = 0; index < argc; index += 1) {
        free(argv[index]);
    }
    free(argv);
    return result;
}
#else
int main(int argc, char **argv) {
    return run_main(argc, argv);
}
#endif
"#;

fn run_probe(label: &str, section: &str) -> std::process::Output {
    let (dir, binary) = compile_probe(label, PROBE_SOURCE);
    let output = Command::new(&binary)
        .arg(section)
        .output()
        .expect("probe runs");
    let _ = fs::remove_dir_all(&dir);
    output
}

fn assert_probe_success(section: &str, output: &std::process::Output) {
    assert!(
        output.status.success(),
        "{section} probe failed with {:?}: stdout={} stderr={}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stdout.is_empty(),
        "{section} probe must not write to stdout: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert!(
        output.stderr.is_empty(),
        "{section} probe must not write to stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn interactive_spawn_validation_tags() {
    let output = run_probe("validation", "validation");
    assert_probe_success("validation", &output);
}

#[test]
fn interactive_duplex_two_requests_and_close() {
    let output = run_probe("duplex", "duplex");
    assert_probe_success("duplex", &output);
}

#[test]
fn interactive_drain_pattern_and_finish() {
    let output = run_probe("drain", "drain");
    assert_probe_success("drain", &output);
}

#[test]
fn interactive_broken_stdin_closes_without_capture() {
    let output = run_probe("broken", "broken");
    assert_probe_success("broken", &output);
}

#[test]
fn interactive_timeout_progression_and_descendant_cancel() {
    let output = run_probe("progression", "progression");
    assert_probe_success("progression", &output);
}

#[test]
fn interactive_timeout_invalid_args_and_cancel() {
    let output = run_probe("cancel", "cancel");
    assert_probe_success("cancel", &output);
}

#[test]
fn interactive_drop_reaps_live_child() {
    let output = run_probe("drop", "drop");
    assert_probe_success("drop", &output);
}
