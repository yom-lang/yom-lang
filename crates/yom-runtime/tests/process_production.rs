//! Host-side C probes for the production process adapter
//! (`yom_process_run`, `yom_process_stdout`, `yom_process_stderr`,
//! `yom_process_status`; P5.14, ADR-029, process-host.md Option B).
//!
//! The probes compile `src/runtime.c` directly together with tiny
//! C programs (`cc` on Linux or MSVC `cl.exe` `/MT` on native
//! Windows, matching the production archive flags) with
//! `YOM_PROCESS_TEST_WAIT_INJECTION` defined, so the test-only wait
//! scripts exist only in these probes, never in the production
//! archive. The probe binary
//! is dual-purpose: with no section argument it runs the parent
//! checks, and when the adapter spawns it as the child (first
//! argument `--yom-runtime-child`) it acts as the deterministic
//! child fixture instead - echoing length-prefixed argv with fixed
//! stderr bytes and exit 7, writing position-patterned streams of a
//! requested size on each pipe, reporting stdin length, showing cwd
//! and environment, exiting with a requested code, sleeping, raising
//! a signal (Unix), or spawning a silent grandchild that inherits
//! both pipes. Child mode prints no harness framing, so captured
//! bytes are exact. (Windows probes use `wmain` and convert wide
//! argv to UTF-8 so Unicode arguments round-trip byte-exactly.)
//!
//! Covered here: the exact -1/tag status contract and `*out`
//! clearing with balanced tracked allocations on every error;
//! validation precedence (absolute path, then Windows batch suffix,
//! then arguments before spawn); spawn failures as Launch; exact
//! argv/binary separation and fresh accessor copies; closed stdin;
//! inherited cwd/environment; explicit `run_with_limit` caps (zero,
//! small exact/overflow, INT64_MAX) at the limit and limit+1;
//! streamed-to-parent-stdio runs with empty retained buffers;
//! test-only wait injection (one scripted
//! interrupted retry, permanent failure after the real reap, and
//! Wait beating Capture); a descendant holding the pipes delaying
//! normal EOF and overflow cancellation returning promptly while
//! the grandchild still sleeps; and termination mapping including
//! Windows 0xFFFFFFFF. This proves the C adapter only: Yom-level
//! `std.process` binding and interpreter parity are separate work.
//!
//! The overflow-cancellation grandchild sleeps 12 seconds by
//! construction and is neither killed nor reaped by the adapter
//! (descendants are out of scope); it holds no file handles and
//! exits on its own after the probe has already returned.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "yom-runtime-process-production-{label}-{}-{counter}",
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
    // Compile the production shim source directly (matching the
    // build.rs platform flags) with the test-only wait injection
    // macro, so its symbols exist only in this probe binary.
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
void yom_string_drop(char *text);
int32_t yom_process_run_string(const char *, const void *, void **);
int32_t yom_process_spawn_string(const char *, const void *, void **);
char *yom_string_new(const char *data, uint64_t len, int64_t line,
                     int64_t column);
void *yom_buffer_new(int64_t line, int64_t column);
void yom_buffer_drop(void *buffer);
void yom_buffer_push(void *buffer, uint64_t value, int64_t line,
                     int64_t column);
uint64_t yom_buffer_len(const void *buffer);
uint64_t yom_buffer_get(const void *buffer, int64_t index, int64_t line,
                        int64_t column);
void yom_process_output_drop(void *output);
int32_t yom_process_run(const char *executable, const void *args,
                        void **out);
int32_t yom_process_run_with_limit(const char *executable, const void *args,
                                   int64_t max_bytes, void **out);
int32_t yom_process_run_streamed(const char *executable, const void *args,
                                 void **out);
void *yom_process_stdout(const void *output, int64_t line, int64_t column);
void *yom_process_stderr(const void *output, int64_t line, int64_t column);
int32_t yom_process_status(const void *output, int64_t *detail);
void yom_process_test_reset_wait(void);
void yom_process_test_set_wait_script(int32_t script);
int64_t yom_process_test_wait_calls(void);
int64_t yom_process_test_wait_reaps(void);
int64_t yom_live_allocations(void);
int64_t yom_monotonic_ns(int64_t line, int64_t column);
void yom_check_leaks(void);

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

#if !defined(_MSC_VER)
static char *duplicate_text(const char *text) {
    size_t length = strlen(text) + 1;
    char *copy = (char *)malloc(length);
    if (copy != NULL) {
        memcpy(copy, text, length);
    }
    return copy;
}
#endif

/* Environment values as owned UTF-8 (wide API on Windows so a
 * Unicode value is not mangled by the ANSI codepage in `getenv`). */
static char *probe_env_utf8(const char *name) {
#if defined(_MSC_VER)
    wchar_t wide_name[64];
    wchar_t *wide_value;
    char *result;
    uint64_t index = 0;
    DWORD size;
    DWORD written;
    while (name[index] != '\0') {
        if (index + 1 >= sizeof(wide_name) / sizeof(wide_name[0])) {
            return NULL;
        }
        wide_name[index] = (wchar_t)(unsigned char)name[index];
        index += 1;
    }
    wide_name[index] = 0;
    size = GetEnvironmentVariableW(wide_name, NULL, 0);
    if (size == 0) {
        return NULL;
    }
    wide_value = (wchar_t *)malloc((size_t)size * sizeof(wchar_t));
    if (wide_value == NULL) {
        return NULL;
    }
    wide_value[0] = 0;
    written = GetEnvironmentVariableW(wide_name, wide_value, size);
    if (written >= size) {
        free(wide_value);
        return NULL;
    }
    result = wide_to_utf8(wide_value);
    free(wide_value);
    return result;
#else
    const char *value = getenv(name);
    return value != NULL ? duplicate_text(value) : NULL;
#endif
}

static char *probe_cwd_utf8(void) {
#if defined(_MSC_VER)
    DWORD size = GetCurrentDirectoryW(0, NULL);
    wchar_t *wide;
    char *result;
    if (size == 0) {
        return NULL;
    }
    wide = (wchar_t *)malloc((size_t)size * sizeof(wchar_t));
    if (wide == NULL) {
        return NULL;
    }
    if (GetCurrentDirectoryW(size, wide) == 0) {
        free(wide);
        return NULL;
    }
    result = wide_to_utf8(wide);
    free(wide);
    return result;
#else
    char buffer[4096];
    if (getcwd(buffer, sizeof(buffer)) == NULL) {
        return NULL;
    }
    return duplicate_text(buffer);
#endif
}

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

static int run_child(int argc, char **argv) {
    const char *mode = argv[2];
    if (strcmp(mode, "echo") == 0) {
        static const unsigned char fixed_stderr[] = {255, 254, 0, 13, 10,
                                                     'E', 'y', 'o', 'm',
                                                     128, 0};
        unsigned char prefix[4];
        uint32_t count = (uint32_t)(argc - 3);
        int index;
        prefix[0] = (unsigned char)(count & 0xFFU);
        prefix[1] = (unsigned char)((count >> 8) & 0xFFU);
        prefix[2] = (unsigned char)((count >> 16) & 0xFFU);
        prefix[3] = (unsigned char)((count >> 24) & 0xFFU);
        if (write_all(0, prefix, sizeof(prefix)) != 0) {
            return 2;
        }
        for (index = 3; index < argc; index += 1) {
            uint32_t length = (uint32_t)strlen(argv[index]);
            prefix[0] = (unsigned char)(length & 0xFFU);
            prefix[1] = (unsigned char)((length >> 8) & 0xFFU);
            prefix[2] = (unsigned char)((length >> 16) & 0xFFU);
            prefix[3] = (unsigned char)((length >> 24) & 0xFFU);
            if (write_all(0, prefix, sizeof(prefix)) != 0 ||
                write_all(0, (const unsigned char *)argv[index],
                          length) != 0) {
                return 2;
            }
        }
        if (write_all(1, fixed_stderr, sizeof(fixed_stderr)) != 0) {
            return 2;
        }
        return 7;
    }
    if (strcmp(mode, "pattern") == 0) {
        uint64_t stdout_total = strtoull(argv[3], NULL, 10);
        uint64_t stderr_total = strtoull(argv[4], NULL, 10);
        int code = (int)strtol(argv[5], NULL, 10);
        (void)write_pattern(stdout_total, stderr_total);
        return code;
    }
    if (strcmp(mode, "read-stdin") == 0) {
        unsigned char buffer[8192];
        uint64_t total = 0;
        char output[64];
        int written;
        for (;;) {
#if defined(_MSC_VER)
            DWORD got = 0;
            if (!ReadFile(GetStdHandle(STD_INPUT_HANDLE), buffer,
                          (DWORD)sizeof(buffer), &got, NULL)) {
                break;
            }
            if (got == 0) {
                break;
            }
            total += got;
#else
            ssize_t got = read(0, buffer, sizeof(buffer));
            if (got < 0) {
                if (errno == EINTR) {
                    continue;
                }
                break;
            }
            if (got == 0) {
                break;
            }
            total += (uint64_t)got;
#endif
        }
        written = snprintf(output, sizeof(output), "stdin=%llu\n",
                           (unsigned long long)total);
        if (written < 0) {
            return 2;
        }
        (void)write_all(0, (const unsigned char *)output,
                        (uint64_t)written);
        return 0;
    }
    if (strcmp(mode, "show-context") == 0) {
        char *cwd = probe_cwd_utf8();
        char *context = probe_env_utf8("YOM_PROCESS_PRODUCTION_CONTEXT");
        char *removed = probe_env_utf8("YOM_PROCESS_PRODUCTION_REMOVED");
        if (cwd == NULL) {
            return 2;
        }
        (void)write_text(0, "cwd=");
        (void)write_text(0, cwd);
        (void)write_text(0, "\ncontext=");
        (void)write_text(0, context != NULL ? context : "<absent>");
        (void)write_text(0, "\nremoved=");
        (void)write_text(0, removed != NULL ? removed : "<absent>");
        (void)write_text(0, "\n");
        free(cwd);
        free(context);
        free(removed);
        return 0;
    }
#if defined(_MSC_VER)
    if (strcmp(mode, "signal-event") == 0 && argc == 4) {
        (void)SetEvent((HANDLE)(uintptr_t)strtoull(argv[3], NULL, 10));
        return 0;
    }
#endif
    if (strcmp(mode, "exit-with") == 0) {
        return (int)strtol(argv[3], NULL, 10);
    }
    if (strcmp(mode, "signal-self") == 0) {
#if defined(_MSC_VER)
        (void)argv;
        return 2;
#else
        int signal_number = (int)strtol(argv[3], NULL, 10);
        (void)raise(signal_number);
        _exit(128 + signal_number);
#endif
    }
    if (strcmp(mode, "sleep") == 0 || strcmp(mode, "grandchild-sleep") == 0) {
        sleep_seconds((int)strtol(argv[3], NULL, 10));
        return 0;
    }
    if (strcmp(mode, "hold-pipe") == 0) {
        if (spawn_grandchild(argv[0], argv[3]) != 0) {
            return 2;
        }
        (void)write_text(0, "direct-child-exited");
        return 0;
    }
    if (strcmp(mode, "hold-pipe-overflow") == 0) {
        if (spawn_grandchild(argv[0], argv[3]) != 0) {
            return 2;
        }
        (void)write_pattern(strtoull(argv[4], NULL, 10), 0);
        return 0;
    }
    return 2;
}

static char out_sentinel;

typedef struct {
    void *arguments;
    void *output;
    int32_t status;
    int64_t live_before;
} ProbeRun;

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

static void begin_run(ProbeRun *run, const char *executable,
                      const char *const *items, uint64_t count,
                      int32_t script) {
    run->live_before = yom_live_allocations();
    run->arguments = make_arguments(items, count);
    run->output = &out_sentinel;
    yom_process_test_reset_wait();
    yom_process_test_set_wait_script(script);
    run->status = yom_process_run(executable, run->arguments,
                                  (void **)&run->output);
}

static void begin_run_limit(ProbeRun *run, const char *executable,
                            const char *const *items, uint64_t count,
                            int32_t script, int64_t max_bytes) {
    run->live_before = yom_live_allocations();
    run->arguments = make_arguments(items, count);
    run->output = &out_sentinel;
    yom_process_test_reset_wait();
    yom_process_test_set_wait_script(script);
    run->status = yom_process_run_with_limit(executable, run->arguments,
                                             max_bytes,
                                             (void **)&run->output);
}

static void begin_run_streamed(ProbeRun *run, const char *executable,
                               const char *const *items, uint64_t count,
                               int32_t script) {
    run->live_before = yom_live_allocations();
    run->arguments = make_arguments(items, count);
    run->output = &out_sentinel;
    yom_process_test_reset_wait();
    yom_process_test_set_wait_script(script);
    run->status = yom_process_run_streamed(executable, run->arguments,
                                           (void **)&run->output);
}

static int end_run(ProbeRun *run) {
    if (run->output != NULL && run->output != &out_sentinel) {
        yom_process_output_drop(run->output);
    }
    run->output = NULL;
    yom_arguments_drop(run->arguments);
    run->arguments = NULL;
    return yom_live_allocations() == run->live_before ? 0 : 1;
}

static int expect_success(ProbeRun *run, int32_t kind, int64_t detail,
                          const char *label) {
    int64_t actual_detail = -9999;
    int32_t actual_kind;
    if (run->status != -1) {
        fprintf(stderr, "probe failure %s: status %d, expected -1\n",
                label, (int)run->status);
        return 1;
    }
    if (run->output == NULL || run->output == &out_sentinel) {
        fprintf(stderr, "probe failure %s: no output on success\n", label);
        return 1;
    }
    actual_kind = yom_process_status(run->output, &actual_detail);
    if (actual_kind != kind || actual_detail != detail) {
        fprintf(stderr,
                "probe failure %s: status kind %d detail %lld, "
                "expected kind %d detail %lld\n",
                label, (int)actual_kind, (long long)actual_detail,
                (int)kind, (long long)detail);
        return 1;
    }
    return 0;
}

static int expect_error(ProbeRun *run, int32_t expected, const char *label) {
    if (run->status != expected || run->output != NULL) {
        fprintf(stderr,
                "probe failure %s: status %d output %p, expected %d/NULL\n",
                label, (int)run->status, run->output, (int)expected);
        return 1;
    }
    return 0;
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

static int buffer_read_u32(const void *buffer, uint64_t cursor,
                           uint32_t *out_value) {
    if (cursor + 4 > yom_buffer_len(buffer)) {
        return 1;
    }
    *out_value =
        (uint32_t)yom_buffer_get(buffer, (int64_t)cursor, 1, 1) |
        ((uint32_t)yom_buffer_get(buffer, (int64_t)(cursor + 1), 1, 1)
         << 8) |
        ((uint32_t)yom_buffer_get(buffer, (int64_t)(cursor + 2), 1, 1)
         << 16) |
        ((uint32_t)yom_buffer_get(buffer, (int64_t)(cursor + 3), 1, 1)
         << 24);
    return 0;
}

static int check_echo_buffer(const void *buffer, const char *const *payload,
                             uint64_t count, const char *label) {
    uint32_t actual_count = 0;
    uint64_t cursor = 0;
    uint64_t index;
    if (buffer == NULL || buffer_read_u32(buffer, cursor, &actual_count) != 0 ||
        actual_count != count) {
        fprintf(stderr, "probe failure %s: echo count mismatch\n", label);
        return 1;
    }
    cursor += 4;
    for (index = 0; index < count; index += 1) {
        uint32_t length = 0;
        uint64_t offset;
        if (buffer_read_u32(buffer, cursor, &length) != 0) {
            return 1;
        }
        cursor += 4;
        if (length != strlen(payload[index]) ||
            cursor + length > yom_buffer_len(buffer)) {
            fprintf(stderr, "probe failure %s: echo arg %llu length\n",
                    label, (unsigned long long)index);
            return 1;
        }
        for (offset = 0; offset < length; offset += 1) {
            if (yom_buffer_get(buffer, (int64_t)(cursor + offset), 1, 1) !=
                (uint64_t)(unsigned char)payload[index][offset]) {
                fprintf(stderr, "probe failure %s: echo arg %llu byte\n",
                        label, (unsigned long long)index);
                return 1;
            }
        }
        cursor += length;
    }
    if (cursor != yom_buffer_len(buffer)) {
        fprintf(stderr, "probe failure %s: echo trailing bytes\n", label);
        return 1;
    }
    return 0;
}

static int section_echo(const char *self_path) {
    static const char *items[] = {
        "--yom-runtime-child", "echo", "",           "a b",
        "\"quoted\"",          "trailing\\", "C:\\dir with space\\",
        "\xE9\x9B\xAA",        "--flag",     "--",
        "-n",                  "tab\targ"};
    static const char *stdin_items[] = {"--yom-runtime-child",
                                        "read-stdin"};
    static const unsigned char expected_stderr[] = {255, 254, 0, 13, 10,
                                                    'E', 'y', 'o', 'm',
                                                    128, 0};
    ProbeRun run;
    void *copy1;
    void *copy2;
    void *copy3;
    void *accessor;
    int64_t detail = -7;
    begin_run(&run, self_path, items,
              (uint64_t)(sizeof(items) / sizeof(items[0])), 0);
    if (expect_success(&run, 0, 7, "echo") != 0) {
        return 10;
    }
    if (yom_process_status(NULL, &detail) != -1 || detail != 0) {
        return 11;
    }
    if (yom_process_status(run.output, NULL) != 0) {
        return 12;
    }
    copy1 = yom_process_stdout(run.output, 3, 5);
    copy2 = yom_process_stdout(run.output, 3, 5);
    if (copy1 == NULL || copy2 == NULL || copy1 == copy2) {
        return 13;
    }
    if (check_echo_buffer(copy2, items + 2,
                          (uint64_t)(sizeof(items) / sizeof(items[0])) - 2,
                          "echo stdout") != 0) {
        return 14;
    }
    yom_buffer_push(copy1, 0xEE, 3, 5);
    yom_buffer_drop(copy1);
    copy3 = yom_process_stdout(run.output, 3, 5);
    if (copy3 == NULL ||
        check_echo_buffer(copy3, items + 2,
                          (uint64_t)(sizeof(items) / sizeof(items[0])) - 2,
                          "echo stdout independent") != 0) {
        return 15;
    }
    yom_buffer_drop(copy2);
    yom_buffer_drop(copy3);
    accessor = yom_process_stderr(run.output, 3, 5);
    if (check_buffer_bytes(accessor, expected_stderr,
                           sizeof(expected_stderr), "echo stderr") != 0) {
        return 16;
    }
    yom_buffer_drop(accessor);
    if (yom_process_stdout(NULL, 1, 1) != NULL ||
        yom_process_stderr(NULL, 1, 1) != NULL) {
        return 17;
    }
    if (end_run(&run) != 0) {
        return 18;
    }
    begin_run(&run, self_path, stdin_items,
              (uint64_t)(sizeof(stdin_items) / sizeof(stdin_items[0])), 0);
    if (expect_success(&run, 0, 0, "read-stdin") != 0) {
        return 20;
    }
    accessor = yom_process_stdout(run.output, 3, 5);
    if (check_buffer_text(accessor, "stdin=0\n", "stdin stdout") != 0) {
        return 21;
    }
    yom_buffer_drop(accessor);
    accessor = yom_process_stderr(run.output, 3, 5);
    if (accessor == NULL || yom_buffer_len(accessor) != 0) {
        return 22;
    }
    yom_buffer_drop(accessor);
    if (end_run(&run) != 0) {
        return 23;
    }
    return 0;
}

static int section_context(const char *self_path) {
    static const char *items[] = {"--yom-runtime-child", "show-context"};
    char *cwd = probe_cwd_utf8();
    char *context = probe_env_utf8("YOM_PROCESS_PRODUCTION_CONTEXT");
    char *removed = probe_env_utf8("YOM_PROCESS_PRODUCTION_REMOVED");
    char expected[8192];
    int written;
    ProbeRun run;
    void *accessor;
    if (cwd == NULL) {
        return 10;
    }
    written = snprintf(expected, sizeof(expected),
                       "cwd=%s\ncontext=%s\nremoved=%s\n", cwd,
                       context != NULL ? context : "<absent>",
                       removed != NULL ? removed : "<absent>");
    free(context);
    free(removed);
    if (written < 0 || (uint64_t)written >= sizeof(expected)) {
        free(cwd);
        return 11;
    }
    begin_run(&run, self_path, items,
              (uint64_t)(sizeof(items) / sizeof(items[0])), 0);
    if (expect_success(&run, 0, 0, "show-context") != 0) {
        free(cwd);
        return 12;
    }
    accessor = yom_process_stdout(run.output, 3, 5);
    if (check_buffer_text(accessor, expected, "context stdout") != 0) {
        free(cwd);
        return 13;
    }
    yom_buffer_drop(accessor);
    free(cwd);
    if (end_run(&run) != 0) {
        return 14;
    }
    return 0;
}

static int expect_error_run(const char *executable,
                            const char *const *items, uint64_t count,
                            int32_t expected, const char *label) {
    ProbeRun run;
    begin_run(&run, executable, items, count, 0);
    if (expect_error(&run, expected, label) != 0) {
        (void)end_run(&run);
        return 1;
    }
    if (end_run(&run) != 0) {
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
    static const char *invalid_items[] = {"--yom-runtime-child",
                                          "exit-with", "0", invalid_arg};
    uint64_t valid_count =
        (uint64_t)(sizeof(valid_items) / sizeof(valid_items[0]));
    uint64_t invalid_count =
        (uint64_t)(sizeof(invalid_items) / sizeof(invalid_items[0]));
#if defined(_MSC_VER)
    const char *dot_relative = ".\\child.exe";
    const char *drive_relative = "C:child.exe";
    const char *missing = "C:\\nonexistent-yom-7f3a\\child.exe";
    const char *missing_bat = "C:\\nonexistent-yom-7f3a\\child.BAT";
    const char *missing_cmd = "C:\\nonexistent-yom-7f3a\\child.Cmd";
    const char *directory = "C:\\";
    {
        SECURITY_ATTRIBUTES attrs = {sizeof(SECURITY_ATTRIBUTES), NULL, TRUE};
        HANDLE event = CreateEventW(&attrs, TRUE, FALSE, NULL);
        char token[32];
        const char *items[] = {"--yom-runtime-child", "signal-event", token};
        ProbeRun run;
        if (!event) return 80;
        snprintf(token, sizeof(token), "%llu", (unsigned long long)(uintptr_t)event);
        begin_run(&run, self_path, items, 3, 0);
        DWORD state = WaitForSingleObject(event, 0);
        CloseHandle(event);
        if (expect_success(&run, 0, 0, "handle isolation") != 0 ||
            end_run(&run) != 0 || state != WAIT_TIMEOUT) return 81;
    }
#else
    const char *dot_relative = "./child";
    const char *drive_relative = "child";
    const char *missing = "/nonexistent-yom-7f3a/child";
    const char *missing_bat = "/nonexistent-yom-7f3a/child.BAT";
    const char *missing_cmd = "/nonexistent-yom-7f3a/child.Cmd";
    const char *directory = "/";
#endif
    if (expect_error_run(NULL, valid_items, valid_count, 0, "null exe") != 0) {
        return 10;
    }
    if (expect_error_run("", valid_items, valid_count, 0, "empty exe") != 0) {
        return 11;
    }
    if (expect_error_run("yom-runtime-child-missing", valid_items,
                         valid_count, 0, "bare relative exe") != 0) {
        return 12;
    }
    if (expect_error_run(dot_relative, valid_items, valid_count, 0,
                         "dot relative exe") != 0) {
        return 13;
    }
    if (expect_error_run(drive_relative, valid_items, valid_count, 0,
                         "drive relative exe") != 0) {
        return 14;
    }
#if defined(_MSC_VER)
    if (expect_error_run(missing_bat, valid_items, valid_count, 1,
                         "absolute missing BAT") != 0) {
        return 15;
    }
    if (expect_error_run(missing_cmd, valid_items, valid_count, 1,
                         "absolute missing Cmd") != 0) {
        return 16;
    }
#else
    if (expect_error_run(missing_bat, valid_items, valid_count, 2,
                         "absolute missing BAT on unix") != 0) {
        return 15;
    }
    if (expect_error_run(missing_cmd, valid_items, valid_count, 2,
                         "absolute missing Cmd on unix") != 0) {
        return 16;
    }
#endif
    if (expect_error_run(missing, valid_items, valid_count, 2,
                         "absolute missing exe") != 0) {
        return 17;
    }
    if (expect_error_run(directory, valid_items, valid_count, 2,
                         "directory exe") != 0) {
        return 18;
    }
    if (expect_error_run("child.bat", valid_items, valid_count, 0,
                         "relative batch name") != 0) {
        return 19;
    }
    if (expect_error_run(missing, invalid_items, invalid_count, 1,
                         "invalid arg beats launch") != 0) {
        return 20;
    }
    if (expect_error_run(self_path, invalid_items, invalid_count, 1,
                         "invalid arg with valid exe") != 0) {
        return 21;
    }
    {
        int64_t before = yom_live_allocations();
        void *output = &out_sentinel;
        int32_t status =
            yom_process_run("relative-child", NULL, (void **)&output);
        if (status != 0 || output != NULL ||
            yom_live_allocations() != before) {
            return 22;
        }
        output = &out_sentinel;
        status = yom_process_run(missing, NULL, (void **)&output);
        if (status != 2 || output != NULL ||
            yom_live_allocations() != before) {
            return 23;
        }
    }
    {
        int64_t before = yom_live_allocations();
        void *arguments = make_arguments(valid_items, valid_count);
        int32_t status = yom_process_run(self_path, arguments, NULL);
        yom_arguments_drop(arguments);
        if (status != 1 || yom_live_allocations() != before) {
            return 24;
        }
    }
    if (yom_live_allocations() != 0) {
        return 25;
    }
    return 0;
}

static int expect_pattern_success(const char *self_path,
                                  uint64_t stdout_total,
                                  uint64_t stderr_total,
                                  const char *exit_text,
                                  int64_t expected_exit, int code,
                                  int use_limit, int64_t limit) {
    char stdout_text[24];
    char stderr_text[24];
    const char *items[5];
    ProbeRun run;
    void *accessor;
    (void)snprintf(stdout_text, sizeof(stdout_text), "%llu",
                   (unsigned long long)stdout_total);
    (void)snprintf(stderr_text, sizeof(stderr_text), "%llu",
                   (unsigned long long)stderr_total);
    items[0] = "--yom-runtime-child";
    items[1] = "pattern";
    items[2] = stdout_text;
    items[3] = stderr_text;
    items[4] = exit_text;
    if (use_limit) {
        begin_run_limit(&run, self_path, items, 5, 0, limit);
    } else {
        begin_run(&run, self_path, items, 5, 0);
    }
    if (expect_success(&run, 0, expected_exit, "pattern run") != 0) {
        return code;
    }
    accessor = yom_process_stdout(run.output, 3, 5);
    if (check_pattern_buffer(accessor, STDOUT_SEED, stdout_total,
                             "pattern stdout") != 0) {
        return code + 1;
    }
    yom_buffer_drop(accessor);
    accessor = yom_process_stderr(run.output, 3, 5);
    if (check_pattern_buffer(accessor, STDERR_SEED, stderr_total,
                             "pattern stderr") != 0) {
        return code + 2;
    }
    yom_buffer_drop(accessor);
    if (end_run(&run) != 0) {
        return code + 3;
    }
    return 0;
}

static int expect_pattern_capture(const char *self_path,
                                  uint64_t stdout_total,
                                  uint64_t stderr_total, int code,
                                  int64_t limit) {
    char stdout_text[24];
    char stderr_text[24];
    const char *items[5];
    ProbeRun run;
    (void)snprintf(stdout_text, sizeof(stdout_text), "%llu",
                   (unsigned long long)stdout_total);
    (void)snprintf(stderr_text, sizeof(stderr_text), "%llu",
                   (unsigned long long)stderr_total);
    items[0] = "--yom-runtime-child";
    items[1] = "pattern";
    items[2] = stdout_text;
    items[3] = stderr_text;
    items[4] = "0";
    begin_run_limit(&run, self_path, items, 5, 0, limit);
    if (expect_error(&run, 3, "pattern capture") != 0) {
        (void)end_run(&run);
        return code;
    }
    if (end_run(&run) != 0) {
        return code + 1;
    }
    return 0;
}

static int section_caps(const char *self_path) {
    int result;
    result = expect_pattern_success(self_path, 1048576ULL, 1048576ULL, "0",
                                    0, 50, 0, 0);
    if (result != 0) {
        return result;
    }
    result = expect_pattern_success(self_path, 8388608ULL, 0, "3", 3, 10, 1,
                                    8388608LL);
    if (result != 0) {
        return result;
    }
    result = expect_pattern_success(self_path, 0, 8388608ULL, "0", 0, 20, 1,
                                    8388608LL);
    if (result != 0) {
        return result;
    }
    result = expect_pattern_capture(self_path, 8388609ULL, 0, 30, 8388608LL);
    if (result != 0) {
        return result;
    }
    result = expect_pattern_capture(self_path, 0, 8388609ULL, 40, 8388608LL);
    if (result != 0) {
        return result;
    }
    return 0;
}

static int expect_wait_case(const char *self_path, int32_t script,
                            const char *const *items, uint64_t count,
                            int32_t expected_status, int32_t expected_kind,
                            int64_t expected_detail, int64_t expected_calls,
                            int64_t expected_reaps, const char *label,
                            int code, int use_limit, int64_t limit) {
    ProbeRun run;
    int64_t calls;
    int64_t reaps;
    if (use_limit) {
        begin_run_limit(&run, self_path, items, count, script, limit);
    } else {
        begin_run(&run, self_path, items, count, script);
    }
    calls = yom_process_test_wait_calls();
    reaps = yom_process_test_wait_reaps();
    if (expected_status == -1) {
        if (expect_success(&run, expected_kind, expected_detail, label) != 0) {
            return code;
        }
    } else if (expect_error(&run, expected_status, label) != 0) {
        return code;
    }
    if (calls != expected_calls || reaps != expected_reaps) {
        fprintf(stderr,
                "probe failure %s: wait calls %lld reaps %lld, "
                "expected %lld/%lld\n",
                label, (long long)calls, (long long)reaps,
                (long long)expected_calls, (long long)expected_reaps);
        return code + 1;
    }
    if (end_run(&run) != 0) {
        return code + 2;
    }
    return 0;
}

static int section_wait(const char *self_path) {
    static const char *echo_items[] = {"--yom-runtime-child", "echo",
                                       "wait-probe"};
    char big_text[] = "8519680";
    const char *overflow_items[] = {"--yom-runtime-child", "pattern",
                                    big_text, "0", "0"};
    int result;
    result = expect_wait_case(
        self_path, 1, echo_items,
        (uint64_t)(sizeof(echo_items) / sizeof(echo_items[0])), -1, 0, 7,
        2, 1, "interrupt once then success", 10, 0, 0);
    if (result != 0) {
        return result;
    }
    result = expect_wait_case(
        self_path, 2, echo_items,
        (uint64_t)(sizeof(echo_items) / sizeof(echo_items[0])), 4, 0, 0,
        1, 1, "permanent wait failure after reap", 20, 0, 0);
    if (result != 0) {
        return result;
    }
    result = expect_wait_case(self_path, 2, overflow_items, 5, 4, 0, 0, 1,
                              1, "wait beats capture", 30, 1, 8388608LL);
    if (result != 0) {
        return result;
    }
    result = expect_wait_case(self_path, 1, overflow_items, 5, 3, 0, 0, 2,
                              1, "interrupt then capture", 40, 1,
                              8388608LL);
    if (result != 0) {
        return result;
    }
    yom_process_test_reset_wait();
    return 0;
}

static int64_t elapsed_ms_since(int64_t start_ns) {
    return (yom_monotonic_ns(0, 0) - start_ns) / 1000000LL;
}

static int section_descendant(const char *self_path) {
    static const char *hold_items[] = {"--yom-runtime-child", "hold-pipe",
                                       "2"};
    static const char *overflow_items[] = {
        "--yom-runtime-child", "hold-pipe-overflow", "12", "8519680"};
    ProbeRun run;
    int64_t start;
    int64_t elapsed;
    void *accessor;
    start = yom_monotonic_ns(0, 0);
    begin_run(&run, self_path, hold_items,
              (uint64_t)(sizeof(hold_items) / sizeof(hold_items[0])), 0);
    elapsed = elapsed_ms_since(start);
    if (expect_success(&run, 0, 0, "descendant normal") != 0) {
        return 10;
    }
    if (elapsed < 1500 || elapsed > 15000) {
        fprintf(stderr, "probe failure descendant normal: elapsed %lld ms\n",
                (long long)elapsed);
        return 11;
    }
    accessor = yom_process_stdout(run.output, 3, 5);
    if (check_buffer_text(accessor, "direct-child-exited",
                          "descendant stdout") != 0) {
        return 12;
    }
    yom_buffer_drop(accessor);
    accessor = yom_process_stderr(run.output, 3, 5);
    if (accessor == NULL || yom_buffer_len(accessor) != 0) {
        return 13;
    }
    yom_buffer_drop(accessor);
    if (end_run(&run) != 0) {
        return 14;
    }
    start = yom_monotonic_ns(0, 0);
    begin_run_limit(&run, self_path, overflow_items,
                    (uint64_t)(sizeof(overflow_items) /
                               sizeof(overflow_items[0])),
                    0, 8388608LL);
    elapsed = elapsed_ms_since(start);
    if (expect_error(&run, 3, "descendant overflow capture") != 0) {
        (void)end_run(&run);
        return 20;
    }
    if (elapsed >= 8000) {
        fprintf(stderr,
                "probe failure descendant overflow: elapsed %lld ms\n",
                (long long)elapsed);
        (void)end_run(&run);
        return 21;
    }
    if (end_run(&run) != 0) {
        return 22;
    }
    return 0;
}

static int expect_limit_error_run(const char *executable,
                                  const char *const *items, uint64_t count,
                                  int64_t limit, int32_t expected,
                                  const char *label) {
    ProbeRun run;
    begin_run_limit(&run, executable, items, count, 0, limit);
    if (expect_error(&run, expected, label) != 0) {
        (void)end_run(&run);
        return 1;
    }
    if (end_run(&run) != 0) {
        fprintf(stderr, "probe failure %s: live allocations changed\n",
                label);
        return 1;
    }
    return 0;
}

static int section_limit(const char *self_path) {
    static const char *valid_items[] = {"--yom-runtime-child", "exit-with",
                                        "0"};
    static const char *empty_pattern[] = {"--yom-runtime-child", "pattern",
                                          "0", "0", "0"};
    static const char *one_pattern[] = {"--yom-runtime-child", "pattern",
                                        "1", "0", "0"};
    static const char *exact_items[] = {"--yom-runtime-child", "pattern",
                                        "5", "0", "3"};
    static const char *over_stderr_items[] = {"--yom-runtime-child",
                                              "pattern", "0", "5", "0"};
    static const char *huge_items[] = {"--yom-runtime-child", "pattern",
                                       "5", "5", "0"};
    ProbeRun run;
    void *accessor;
#if defined(_MSC_VER)
    const char *missing = "C:\\nonexistent-yom-7f3a\\child.exe";
#else
    const char *missing = "/nonexistent-yom-7f3a/child";
#endif
    begin_run_limit(&run, self_path, empty_pattern,
                    (uint64_t)(sizeof(empty_pattern) /
                               sizeof(empty_pattern[0])),
                    0, 0);
    if (expect_success(&run, 0, 0, "zero limit empty") != 0) {
        return 10;
    }
    accessor = yom_process_stdout(run.output, 3, 5);
    if (accessor == NULL || yom_buffer_len(accessor) != 0) {
        return 11;
    }
    yom_buffer_drop(accessor);
    accessor = yom_process_stderr(run.output, 3, 5);
    if (accessor == NULL || yom_buffer_len(accessor) != 0) {
        return 12;
    }
    yom_buffer_drop(accessor);
    if (end_run(&run) != 0) {
        return 13;
    }
    if (expect_limit_error_run(self_path, one_pattern,
                               (uint64_t)(sizeof(one_pattern) /
                                          sizeof(one_pattern[0])),
                               0, 3, "zero limit overflow") != 0) {
        return 14;
    }
    begin_run_limit(&run, self_path, exact_items,
                    (uint64_t)(sizeof(exact_items) /
                               sizeof(exact_items[0])),
                    0, 5);
    if (expect_success(&run, 0, 3, "exact small limit") != 0) {
        return 20;
    }
    accessor = yom_process_stdout(run.output, 3, 5);
    if (check_pattern_buffer(accessor, STDOUT_SEED, 5,
                             "exact limit stdout") != 0) {
        return 21;
    }
    yom_buffer_drop(accessor);
    if (end_run(&run) != 0) {
        return 22;
    }
    if (expect_limit_error_run(self_path, over_stderr_items,
                               (uint64_t)(sizeof(over_stderr_items) /
                                          sizeof(over_stderr_items[0])),
                               4, 3, "small limit stderr overflow") != 0) {
        return 23;
    }
    begin_run_limit(&run, self_path, huge_items,
                    (uint64_t)(sizeof(huge_items) / sizeof(huge_items[0])),
                    0, INT64_MAX);
    if (expect_success(&run, 0, 0, "INT64_MAX limit") != 0) {
        return 30;
    }
    accessor = yom_process_stdout(run.output, 3, 5);
    if (check_pattern_buffer(accessor, STDOUT_SEED, 5,
                             "INT64_MAX stdout") != 0) {
        return 31;
    }
    yom_buffer_drop(accessor);
    accessor = yom_process_stderr(run.output, 3, 5);
    if (check_pattern_buffer(accessor, STDERR_SEED, 5,
                             "INT64_MAX stderr") != 0) {
        return 32;
    }
    yom_buffer_drop(accessor);
    if (end_run(&run) != 0) {
        return 33;
    }
    if (expect_limit_error_run("relative-child", valid_items,
                               (uint64_t)(sizeof(valid_items) /
                                          sizeof(valid_items[0])),
                               -1, 0, "negative limit relative") != 0) {
        return 40;
    }
    if (expect_limit_error_run(missing, valid_items,
                               (uint64_t)(sizeof(valid_items) /
                                          sizeof(valid_items[0])),
                               -1, 1, "negative limit beats launch") != 0) {
        return 41;
    }
    if (expect_limit_error_run(self_path, valid_items,
                               (uint64_t)(sizeof(valid_items) /
                                          sizeof(valid_items[0])),
                               -1, 1, "negative limit valid exe") != 0) {
        return 42;
    }
    return 0;
}

static int expect_streamed_error_run(const char *executable,
                                     const char *const *items,
                                     uint64_t count, int32_t expected,
                                     const char *label) {
    ProbeRun run;
    begin_run_streamed(&run, executable, items, count, 0);
    if (expect_error(&run, expected, label) != 0) {
        (void)end_run(&run);
        return 1;
    }
    if (end_run(&run) != 0) {
        fprintf(stderr, "probe failure %s: live allocations changed\n",
                label);
        return 1;
    }
    return 0;
}

static int section_streamed(const char *self_path) {
    static const char *echo_items[] = {"--yom-runtime-child", "echo",
                                       "streamed"};
    static const char *valid_items[] = {"--yom-runtime-child", "exit-with",
                                        "0"};
    ProbeRun run;
    void *accessor;
#if defined(_MSC_VER)
    const char *missing = "C:\\nonexistent-yom-7f3a\\child.exe";
#else
    const char *missing = "/nonexistent-yom-7f3a/child";
#endif
    begin_run_streamed(&run, self_path, echo_items,
                       (uint64_t)(sizeof(echo_items) /
                                  sizeof(echo_items[0])),
                       0);
    if (expect_success(&run, 0, 7, "streamed echo") != 0) {
        return 10;
    }
    accessor = yom_process_stdout(run.output, 3, 5);
    if (accessor == NULL || yom_buffer_len(accessor) != 0) {
        return 11;
    }
    yom_buffer_drop(accessor);
    accessor = yom_process_stderr(run.output, 3, 5);
    if (accessor == NULL || yom_buffer_len(accessor) != 0) {
        return 12;
    }
    yom_buffer_drop(accessor);
    if (end_run(&run) != 0) {
        return 13;
    }
    if (expect_streamed_error_run("relative-child", valid_items,
                                  (uint64_t)(sizeof(valid_items) /
                                             sizeof(valid_items[0])),
                                  0, "streamed relative") != 0) {
        return 20;
    }
    if (expect_streamed_error_run(missing, valid_items,
                                  (uint64_t)(sizeof(valid_items) /
                                             sizeof(valid_items[0])),
                                  2, "streamed missing") != 0) {
        return 21;
    }
#ifndef _MSC_VER
    {
        static const char *signal_items[] = {"--yom-runtime-child",
                                             "signal-self", "9"};
        begin_run_streamed(&run, self_path, signal_items,
                           (uint64_t)(sizeof(signal_items) /
                                      sizeof(signal_items[0])),
                           0);
        if (expect_success(&run, 1, 9, "streamed signal") != 0) {
            return 30;
        }
        if (end_run(&run) != 0) {
            return 31;
        }
    }
#endif
    return 0;
}

static int expect_exit_code(const char *self_path, const char *code_text,
                            int32_t kind, int64_t detail, int code) {
    const char *items[] = {"--yom-runtime-child", "exit-with", code_text};
    ProbeRun run;
    begin_run(&run, self_path, items,
              (uint64_t)(sizeof(items) / sizeof(items[0])), 0);
    if (expect_success(&run, kind, detail, "exit mapping") != 0) {
        return code;
    }
    if (end_run(&run) != 0) {
        return code + 1;
    }
    return 0;
}

static int section_termination(const char *self_path) {
    int result;
    result = expect_exit_code(self_path, "0", 0, 0, 10);
    if (result != 0) {
        return result;
    }
    result = expect_exit_code(self_path, "255", 0, 255, 20);
    if (result != 0) {
        return result;
    }
#if defined(_MSC_VER)
    result = expect_exit_code(self_path, "-1", 0, 4294967295LL, 30);
#else
    result = expect_exit_code(self_path, "-1", 0, 255, 30);
#endif
    if (result != 0) {
        return result;
    }
#ifndef _MSC_VER
    {
        static const char *signal_items[] = {"--yom-runtime-child",
                                             "signal-self", "9"};
        ProbeRun run;
        begin_run(&run, self_path, signal_items,
                  (uint64_t)(sizeof(signal_items) /
                             sizeof(signal_items[0])),
                  0);
        if (expect_success(&run, 1, 9, "signal mapping") != 0) {
            return 40;
        }
        if (end_run(&run) != 0) {
            return 41;
        }
    }
#endif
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
    if (strcmp(argv[1], "nul") == 0) {
        void *arguments = yom_arguments_new(1, 1);
        void *output = NULL;
        yom_arguments_append(arguments, yom_string_new("a\0b", 3, 1, 1), 1, 1);
        int32_t status = yom_process_run(self_path, arguments, &output);
        yom_arguments_drop(arguments);
        if (status != 1 || output != NULL) return 11;
#if defined(_MSC_VER)
        const char path[] = "C:\\missing-yom-probe.exe\0suffix";
#else
        const char path[] = "/missing-yom-probe\0suffix";
#endif
        char *exe = yom_string_new(path, sizeof(path) - 1, 1, 1);
        if (yom_process_run_string(exe, NULL, &output) != 0 || output ||
            yom_process_spawn_string(exe, NULL, &output) != 0 || output) return 12;
        yom_string_drop(exe);
        return yom_live_allocations() != 0;
    }
    if (strcmp(argv[1], "echo") == 0) {
        return section_echo(self_path);
    }
    if (strcmp(argv[1], "context") == 0) {
        return section_context(self_path);
    }
    if (strcmp(argv[1], "validation") == 0) {
        return section_validation(self_path);
    }
    if (strcmp(argv[1], "caps") == 0) {
        return section_caps(self_path);
    }
    if (strcmp(argv[1], "wait") == 0) {
        return section_wait(self_path);
    }
    if (strcmp(argv[1], "descendant") == 0) {
        return section_descendant(self_path);
    }
    if (strcmp(argv[1], "limit") == 0) {
        return section_limit(self_path);
    }
    if (strcmp(argv[1], "streamed") == 0) {
        return section_streamed(self_path);
    }
    if (strcmp(argv[1], "termination") == 0) {
        return section_termination(self_path);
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

fn run_probe(
    label: &str,
    section: &str,
    cwd: Option<&Path>,
    context: bool,
) -> std::process::Output {
    let (dir, binary) = compile_probe(label, PROBE_SOURCE);
    let mut command = Command::new(&binary);
    command.arg(section);
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    if context {
        command
            .env("YOM_PROCESS_PRODUCTION_CONTEXT", "ctx-雪-123")
            .env_remove("YOM_PROCESS_PRODUCTION_REMOVED");
    }
    let output = command.output().expect("probe runs");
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
fn process_run_echo_accessors_and_closed_stdin() {
    let output = run_probe("echo", "echo", None, false);
    assert_probe_success("echo", &output);
}

#[test]
fn process_run_inherits_cwd_and_environment() {
    let dir = temp_dir("context-cwd");
    let work = dir.join("work dir");
    fs::create_dir(&work).expect("work dir creates");
    let output = run_probe("context", "context", Some(&work), true);
    let _ = fs::remove_dir_all(&dir);
    assert_probe_success("context", &output);
}

#[test]
fn native_string_boundary_rejects_embedded_nul_before_spawn() {
    let output = run_probe("nul", "nul", None, false);
    assert_probe_success("nul", &output);
}

#[test]
fn process_run_validation_and_launch_tags() {
    let output = run_probe("validation", "validation", None, false);
    assert_probe_success("validation", &output);
}

#[test]
fn process_capture_caps_at_and_over_limit() {
    let output = run_probe("caps", "caps", None, false);
    assert_probe_success("caps", &output);
}

#[test]
fn process_run_with_limit_zero_negative_and_no_ceiling() {
    let output = run_probe("limit", "limit", None, false);
    assert_probe_success("limit", &output);
}

#[test]
fn process_run_streamed_inherits_parent_stdio() {
    let output = run_probe("streamed", "streamed", None, false);
    assert!(
        output.status.success(),
        "streamed probe failed with {:?}: stdout={} stderr={}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let mut expected_stdout = Vec::new();
    expected_stdout.extend_from_slice(&1u32.to_le_bytes());
    expected_stdout.extend_from_slice(&8u32.to_le_bytes());
    expected_stdout.extend_from_slice(b"streamed");
    assert_eq!(output.stdout, expected_stdout);
    assert_eq!(
        output.stderr,
        [255, 254, 0, 13, 10, b'E', b'y', b'o', b'm', 128, 0]
    );
}

#[test]
fn process_wait_injection_retries_and_precedence() {
    let output = run_probe("wait", "wait", None, false);
    assert_probe_success("wait", &output);
}

#[test]
fn process_descendant_delays_and_overflow_cancellation() {
    let started = Instant::now();
    let output = run_probe("descendant", "descendant", None, false);
    assert_probe_success("descendant", &output);
    assert!(
        started.elapsed().as_secs() < 20,
        "descendant probe must return promptly after overflow cancellation, took {:?}",
        started.elapsed()
    );
}

#[test]
fn process_termination_mapping() {
    let output = run_probe("termination", "termination", None, false);
    assert_probe_success("termination", &output);
}
