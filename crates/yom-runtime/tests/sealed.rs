//! Host-side C probes for sealed-owner storage (ADR-029 sealed storage
//! checkpoint).
//!
//! The probes materialize the embedded runtime archive and link tiny C
//! programs with `cc` on Linux or MSVC `cl.exe` (`/MT`, matching the
//! runtime archive) on native Windows. They exercise descriptor leaves
//! 6 (`Arguments`) and 7 (`ProcessOutput`) through
//! `yom_clone_value`/`yom_drop_value` — the only generated-code entry
//! in this checkpoint — plus the internal `yom_arguments_*` /
//! `yom_process_output_*` storage helpers directly: deep clones
//! outliving the destroyed original, capacity growth, negative and
//! past-end absence, empty and UTF-8 strings, independent binary
//! streams including zero bytes and empty streams, exit 2147483648,
//! signal 9, active-variant-only nested payloads, and balanced tracked
//! allocations through a final `yom_check_leaks`.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use yom_runtime::runtime_archive;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "yom-runtime-sealed-{label}-{}-{counter}",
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
            .current_dir(&dir)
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

#[test]
fn arguments_descriptor_clone_outlives_original_after_growth() {
    let source = r#"
#include <stdint.h>
#include <string.h>

char *yom_string_new(const char *data, uint64_t len, int64_t line, int64_t column);
void yom_string_drop(char *string);
void *yom_arguments_new(int64_t line, int64_t column);
void yom_arguments_append(void *arguments, char *value, int64_t line, int64_t column);
int64_t yom_arguments_count(const void *arguments);
char *yom_arguments_at(const void *arguments, int64_t index, int64_t line, int64_t column);
void *yom_clone_value(const void *payload, const uint8_t *descriptor,
                      int64_t line, int64_t column);
void yom_drop_value(void *payload, const uint8_t *descriptor);
int64_t yom_alloc_count(void);
int64_t yom_free_count(void);
int64_t yom_live_allocations(void);
void yom_check_leaks(void);
void yom_runtime_init(void);

/* Leaf kind 6 header only: size/align unused (0, like the string and
 * buffer leaves), a=b=0, no child records. */
static const unsigned char arguments_descriptor[] = {
    0, 0, 0, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0, 0, 0,
};

static int check_at(const void *arguments, int64_t index, const char *expected) {
    char *actual = yom_arguments_at(arguments, index, 1, 1);
    size_t expected_length = strlen(expected);
    size_t offset;
    if (actual == NULL) {
        return 1;
    }
    if (strlen(actual) != expected_length) {
        yom_string_drop(actual);
        return 1;
    }
    for (offset = 0; offset < expected_length; offset += 1) {
        if (actual[offset] != expected[offset]) {
            yom_string_drop(actual);
            return 1;
        }
    }
    yom_string_drop(actual);
    return 0;
}

static int check_missing(const void *arguments, int64_t index) {
    char *actual = yom_arguments_at(arguments, index, 1, 1);
    if (actual == NULL) {
        return 0;
    }
    yom_string_drop(actual);
    return 1;
}

int main(void) {
    static const char *expected[] = {
        "", "\xE9\x9B\xAA", "a b", "--", "only",
        "\"quoted\"", "trailing\\", "0", "2147483648", "last",
    };
    static const char *extra[] = {
        "extra-0", "extra-1", "extra-2", "extra-3",
        "extra-4", "extra-5", "extra-6",
    };
    void *arguments;
    void *cloned;
    void *first_copy;
    void *second_copy;
    uint64_t index;

#if defined(_MSC_VER)
    yom_runtime_init();
#endif
    arguments = yom_arguments_new(1, 1);
    if (arguments == NULL) return 1;
    if (yom_arguments_count(arguments) != 0) return 2;
    if (check_missing(arguments, 0) || check_missing(arguments, -1)) return 3;
    if (yom_live_allocations() != 1) return 4;

    for (index = 0; index < sizeof(expected) / sizeof(expected[0]); index += 1) {
        yom_arguments_append(arguments,
                             yom_string_new(expected[index],
                                            (uint64_t)strlen(expected[index]),
                                            1, 1),
                             1, 1);
    }
    if (yom_arguments_count(arguments) != 10) return 5;
    if (yom_live_allocations() != 12) return 6;
    for (index = 0; index < 10; index += 1) {
        if (check_at(arguments, (int64_t)index, expected[index])) {
            return 20 + (int)index;
        }
    }
    if (check_missing(arguments, -1) || check_missing(arguments, -100) ||
        check_missing(arguments, 10) || check_missing(arguments, 999)) {
        return 7;
    }

    first_copy = yom_arguments_at(arguments, 2, 1, 1);
    second_copy = yom_arguments_at(arguments, 2, 1, 1);
    if (first_copy == NULL || second_copy == NULL ||
        first_copy == second_copy ||
        strcmp((const char *)first_copy, "a b") != 0 ||
        strcmp((const char *)second_copy, "a b") != 0) {
        return 8;
    }
    yom_string_drop((char *)first_copy);
    yom_string_drop((char *)second_copy);
    if (yom_live_allocations() != 12) return 9;

    cloned = yom_clone_value(arguments, arguments_descriptor, 1, 1);
    if (cloned == NULL || cloned == arguments) return 10;
    if (yom_arguments_count(cloned) != 10) return 11;
    if (yom_live_allocations() != 24) return 12;
    yom_drop_value(arguments, arguments_descriptor);
    if (yom_live_allocations() != 12) return 13;
    for (index = 0; index < 10; index += 1) {
        if (check_at(cloned, (int64_t)index, expected[index])) {
            return 30 + (int)index;
        }
    }

    for (index = 0; index < sizeof(extra) / sizeof(extra[0]); index += 1) {
        yom_arguments_append(cloned,
                             yom_string_new(extra[index],
                                            (uint64_t)strlen(extra[index]),
                                            1, 1),
                             1, 1);
    }
    if (yom_arguments_count(cloned) != 17) return 14;
    if (check_at(cloned, 16, "extra-6")) return 15;
    if (check_at(cloned, 1, expected[1])) return 16;
    if (check_missing(cloned, 17) || check_missing(cloned, -1)) return 17;

    yom_drop_value(cloned, arguments_descriptor);
    if (yom_live_allocations() != 0) return 18;
    if (yom_alloc_count() != yom_free_count()) return 19;
    if (yom_alloc_count() == 0) return 20;
    yom_check_leaks();
    return 0;
}
"#;
    let (dir, binary) = compile_probe("arguments", source);
    let run = Command::new(&binary).output().expect("probe runs");
    let _ = fs::remove_dir_all(&dir);
    assert!(
        run.status.success(),
        "arguments probe failed with {:?}: stdout={} stderr={}",
        run.status.code(),
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(
        run.stdout.is_empty(),
        "arguments probe must not write to stdout: {}",
        String::from_utf8_lossy(&run.stdout)
    );
    assert!(
        run.stderr.is_empty(),
        "arguments probe must not write to stderr: {}",
        String::from_utf8_lossy(&run.stderr)
    );
}

#[test]
fn process_output_descriptor_clone_streams_and_termination() {
    let source = r#"
#include <stdint.h>
#include <string.h>

void *yom_buffer_new(int64_t line, int64_t column);
void yom_buffer_push(void *buffer, uint64_t value, int64_t line, int64_t column);
uint64_t yom_buffer_len(const void *buffer);
uint64_t yom_buffer_get(const void *buffer, int64_t index, int64_t line,
                        int64_t column);
void yom_buffer_drop(void *buffer);
void *yom_process_output_new(void *stdout_buffer, void *stderr_buffer,
                             int64_t termination_kind,
                             int64_t termination_value, int64_t line,
                             int64_t column);
void yom_process_output_drop(void *output);
void *yom_process_output_clone(const void *output, int64_t line, int64_t column);
void *yom_process_output_stdout(const void *output, int64_t line, int64_t column);
void *yom_process_output_stderr(const void *output, int64_t line, int64_t column);
int64_t yom_process_output_termination_kind(const void *output);
int64_t yom_process_output_termination_value(const void *output);
void *yom_clone_value(const void *payload, const uint8_t *descriptor,
                      int64_t line, int64_t column);
void yom_drop_value(void *payload, const uint8_t *descriptor);
int64_t yom_alloc_count(void);
int64_t yom_free_count(void);
int64_t yom_live_allocations(void);
void yom_check_leaks(void);
void yom_runtime_init(void);

/* Leaf kind 7 header only: size/align unused (0, like the string and
 * buffer leaves), a=b=0, no child records. */
static const unsigned char process_output_descriptor[] = {
    0, 0, 0, 0, 0, 0, 7, 0, 0, 0, 0, 0, 0, 0, 0, 0,
};

static int check_buffer(const void *buffer, const unsigned char *expected,
                        uint64_t length) {
    uint64_t index;
    if (buffer == NULL) {
        return 1;
    }
    if (yom_buffer_len(buffer) != length) {
        return 1;
    }
    for (index = 0; index < length; index += 1) {
        if (yom_buffer_get(buffer, (int64_t)index, 1, 1) !=
            (uint64_t)expected[index]) {
            return 1;
        }
    }
    return 0;
}

static int check_stream(const void *output, int use_stdout,
                        const unsigned char *expected, uint64_t length) {
    void *copy = use_stdout ? yom_process_output_stdout(output, 1, 1)
                            : yom_process_output_stderr(output, 1, 1);
    int failed = check_buffer(copy, expected, length);
    yom_buffer_drop(copy);
    return failed;
}

int main(void) {
    static const unsigned char stdout_bytes[] = {0, 65, 0, 255, 10};
    static const unsigned char stderr_bytes[] = {0, 0, 66, 13};
    static const unsigned char zero_byte[] = {0};
    void *stdout_buffer;
    void *stderr_buffer;
    void *output;
    void *cloned;
    void *stdout_copy;
    void *empty_stdout;
    void *stderr_zero;
    void *signaled;
    void *signaled_clone;
    uint64_t index;

#if defined(_MSC_VER)
    yom_runtime_init();
#endif
    stdout_buffer = yom_buffer_new(1, 1);
    for (index = 0; index < sizeof(stdout_bytes); index += 1) {
        yom_buffer_push(stdout_buffer, stdout_bytes[index], 1, 1);
    }
    stderr_buffer = yom_buffer_new(1, 1);
    for (index = 0; index < sizeof(stderr_bytes); index += 1) {
        yom_buffer_push(stderr_buffer, stderr_bytes[index], 1, 1);
    }
    output = yom_process_output_new(stdout_buffer, stderr_buffer, 0,
                                    INT64_C(2147483648), 1, 1);
    if (output == NULL) return 1;
    if (yom_process_output_termination_kind(output) != 0) return 2;
    if (yom_process_output_termination_value(output) !=
        INT64_C(2147483648)) {
        return 3;
    }
    if (yom_live_allocations() != 5) return 4;

    stdout_copy = yom_process_output_stdout(output, 1, 1);
    if (check_buffer(stdout_copy, stdout_bytes,
                     (uint64_t)sizeof(stdout_bytes))) {
        return 5;
    }
    yom_buffer_push(stdout_copy, 90, 1, 1);
    if (yom_buffer_len(stdout_copy) != 6) return 6;
    yom_buffer_drop(stdout_copy);
    if (check_stream(output, 1, stdout_bytes,
                     (uint64_t)sizeof(stdout_bytes))) {
        return 7;
    }
    if (check_stream(output, 0, stderr_bytes,
                     (uint64_t)sizeof(stderr_bytes))) {
        return 8;
    }

    cloned = yom_clone_value(output, process_output_descriptor, 1, 1);
    if (cloned == NULL || cloned == output) return 9;
    if (yom_process_output_termination_kind(cloned) != 0) return 10;
    if (yom_process_output_termination_value(cloned) !=
        INT64_C(2147483648)) {
        return 11;
    }
    yom_drop_value(output, process_output_descriptor);
    if (yom_live_allocations() != 5) return 12;
    if (check_stream(cloned, 1, stdout_bytes,
                     (uint64_t)sizeof(stdout_bytes))) {
        return 13;
    }
    if (check_stream(cloned, 0, stderr_bytes,
                     (uint64_t)sizeof(stderr_bytes))) {
        return 14;
    }
    yom_process_output_drop(cloned);
    if (yom_live_allocations() != 0) return 15;

    empty_stdout = yom_buffer_new(1, 1);
    stderr_zero = yom_buffer_new(1, 1);
    yom_buffer_push(stderr_zero, 0, 1, 1);
    signaled = yom_process_output_new(empty_stdout, stderr_zero, 1, 9, 1, 1);
    if (signaled == NULL) return 16;
    if (yom_process_output_termination_kind(signaled) != 1) return 17;
    if (yom_process_output_termination_value(signaled) != 9) return 18;
    if (check_stream(signaled, 1, zero_byte, 0)) return 19;
    if (check_stream(signaled, 0, zero_byte, 1)) return 20;

    signaled_clone = yom_process_output_clone(signaled, 1, 1);
    if (signaled_clone == NULL || signaled_clone == signaled) return 21;
    yom_process_output_drop(signaled);
    if (yom_process_output_termination_kind(signaled_clone) != 1) return 22;
    if (yom_process_output_termination_value(signaled_clone) != 9) return 23;
    if (check_stream(signaled_clone, 1, zero_byte, 0)) return 24;
    if (check_stream(signaled_clone, 0, zero_byte, 1)) return 25;
    yom_process_output_drop(signaled_clone);

    if (yom_live_allocations() != 0) return 26;
    if (yom_alloc_count() != yom_free_count()) return 27;
    if (yom_alloc_count() == 0) return 28;
    yom_check_leaks();
    return 0;
}
"#;
    let (dir, binary) = compile_probe("process-output", source);
    let run = Command::new(&binary).output().expect("probe runs");
    let _ = fs::remove_dir_all(&dir);
    assert!(
        run.status.success(),
        "process-output probe failed with {:?}: stdout={} stderr={}",
        run.status.code(),
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(
        run.stdout.is_empty(),
        "process-output probe must not write to stdout: {}",
        String::from_utf8_lossy(&run.stdout)
    );
    assert!(
        run.stderr.is_empty(),
        "process-output probe must not write to stderr: {}",
        String::from_utf8_lossy(&run.stderr)
    );
}

#[test]
fn sealed_children_inside_enum_descriptor_clone_only_active_variant() {
    // Hand-built kind-5 descriptor (ADR-012 shape): header size=24
    // align=8 kind=5 a=variant_count=2 b=0; variant 0 (discriminant
    // 10) carries an Arguments leaf (kind 6) at offset 8 and a
    // ProcessOutput leaf (kind 7) at offset 16; variant 1
    // (discriminant 20) is a unit variant with no children. This is
    // the runtime half of a nested active Result payload: only the
    // active variant's sealed children are cloned/dropped.
    let source = r#"
#include <stdint.h>
#include <string.h>

char *yom_string_new(const char *data, uint64_t len, int64_t line, int64_t column);
void yom_string_drop(char *string);
void *yom_alloc(uint64_t size, uint64_t align, int64_t line, int64_t column);
void *yom_arguments_new(int64_t line, int64_t column);
void yom_arguments_append(void *arguments, char *value, int64_t line, int64_t column);
int64_t yom_arguments_count(const void *arguments);
char *yom_arguments_at(const void *arguments, int64_t index, int64_t line, int64_t column);
void *yom_buffer_new(int64_t line, int64_t column);
void yom_buffer_push(void *buffer, uint64_t value, int64_t line, int64_t column);
void yom_buffer_drop(void *buffer);
uint64_t yom_buffer_len(const void *buffer);
uint64_t yom_buffer_get(const void *buffer, int64_t index, int64_t line,
                        int64_t column);
void *yom_process_output_new(void *stdout_buffer, void *stderr_buffer,
                             int64_t termination_kind,
                             int64_t termination_value, int64_t line,
                             int64_t column);
void *yom_process_output_stdout(const void *output, int64_t line, int64_t column);
int64_t yom_process_output_termination_kind(const void *output);
int64_t yom_process_output_termination_value(const void *output);
void *yom_clone_value(const void *payload, const uint8_t *descriptor,
                      int64_t line, int64_t column);
void yom_drop_value(void *payload, const uint8_t *descriptor);
int64_t yom_alloc_count(void);
int64_t yom_free_count(void);
int64_t yom_live_allocations(void);
void yom_check_leaks(void);
void yom_runtime_init(void);

static const unsigned char descriptor[] = {
    24, 0, 0, 0, 8, 0, 5, 0, 2, 0, 0, 0, 0, 0, 0, 0,
    10, 0, 0, 0, 2, 0, 0, 0,
    8, 0, 0, 0, 16, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    16, 0, 0, 0, 16, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 7, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    20, 0, 0, 0, 0, 0, 0, 0,
};

static void store_u32(unsigned char *at, uint32_t value) {
    memcpy(at, &value, sizeof(value));
}
static void store_ptr(unsigned char *at, void *value) {
    memcpy(at, &value, sizeof(value));
}
static void *load_ptr(const unsigned char *at) {
    void *value = NULL;
    memcpy(&value, at, sizeof(value));
    return value;
}

static int check_at(const void *arguments, int64_t index, const char *expected) {
    char *actual = yom_arguments_at(arguments, index, 1, 1);
    size_t expected_length = strlen(expected);
    size_t offset;
    if (actual == NULL) {
        return 1;
    }
    if (strlen(actual) != expected_length) {
        yom_string_drop(actual);
        return 1;
    }
    for (offset = 0; offset < expected_length; offset += 1) {
        if (actual[offset] != expected[offset]) {
            yom_string_drop(actual);
            return 1;
        }
    }
    yom_string_drop(actual);
    return 0;
}

static int check_stdout(const void *output) {
    void *copy = yom_process_output_stdout(output, 1, 1);
    int failed = copy == NULL || yom_buffer_len(copy) != 2 ||
                 yom_buffer_get(copy, 0, 1, 1) != 0 ||
                 yom_buffer_get(copy, 1, 1, 1) != 65;
    yom_buffer_drop(copy);
    return failed;
}

int main(void) {
    unsigned char *payload;
    unsigned char *copy;
    unsigned char *unit;
    unsigned char *unit_copy;
    void *arguments;
    void *output;
    void *stdout_buffer;
    void *stderr_buffer;
    void *cloned_arguments;
    void *cloned_output;
    uint32_t tag = 0;

#if defined(_MSC_VER)
    yom_runtime_init();
#endif
    payload = (unsigned char *)yom_alloc(24, 8, 1, 1);
    store_u32(payload, 10);
    arguments = yom_arguments_new(1, 1);
    yom_arguments_append(arguments, yom_string_new("x", 1, 1, 1), 1, 1);
    yom_arguments_append(arguments, yom_string_new("", 0, 1, 1), 1, 1);
    yom_arguments_append(arguments,
                         yom_string_new("\xE9\x9B\xAA", 3, 1, 1), 1, 1);
    store_ptr(payload + 8, arguments);
    stdout_buffer = yom_buffer_new(1, 1);
    yom_buffer_push(stdout_buffer, 0, 1, 1);
    yom_buffer_push(stdout_buffer, 65, 1, 1);
    stderr_buffer = yom_buffer_new(1, 1);
    output = yom_process_output_new(stdout_buffer, stderr_buffer, 0, 7, 1, 1);
    store_ptr(payload + 16, output);
    if (yom_live_allocations() != 10) return 1;

    copy = (unsigned char *)yom_clone_value(payload, descriptor, 1, 1);
    if (copy == NULL || copy == payload) return 2;
    memcpy(&tag, copy, sizeof(tag));
    if (tag != 10) return 3;
    cloned_arguments = load_ptr(copy + 8);
    cloned_output = load_ptr(copy + 16);
    if (cloned_arguments == NULL || cloned_arguments == arguments) return 4;
    if (cloned_output == NULL || cloned_output == output) return 5;
    if (yom_arguments_count(cloned_arguments) != 3) return 6;
    if (check_at(cloned_arguments, 0, "x")) return 7;
    if (check_at(cloned_arguments, 1, "")) return 8;
    if (check_at(cloned_arguments, 2, "\xE9\x9B\xAA")) return 9;
    if (yom_process_output_termination_kind(cloned_output) != 0) return 10;
    if (yom_process_output_termination_value(cloned_output) != 7) return 11;
    if (check_stdout(cloned_output)) return 12;

    yom_drop_value(payload, descriptor);
    if (yom_live_allocations() != 10) return 13;
    if (check_at(cloned_arguments, 0, "x")) return 14;
    if (check_stdout(cloned_output)) return 15;
    yom_drop_value(copy, descriptor);
    if (yom_live_allocations() != 0) return 16;

    unit = (unsigned char *)yom_alloc(24, 8, 1, 1);
    store_u32(unit, 20);
    store_ptr(unit + 8, (void *)(uintptr_t)0xDEAD);
    store_ptr(unit + 16, (void *)(uintptr_t)0xDEAD);
    unit_copy = (unsigned char *)yom_clone_value(unit, descriptor, 1, 1);
    if (unit_copy == NULL || unit_copy == unit) return 17;
    yom_drop_value(unit_copy, descriptor);
    yom_drop_value(unit, descriptor);
    if (yom_live_allocations() != 0) return 18;
    if (yom_alloc_count() != yom_free_count()) return 19;
    if (yom_alloc_count() == 0) return 20;
    yom_check_leaks();
    return 0;
}
"#;
    let (dir, binary) = compile_probe("enum-sealed-children", source);
    let run = Command::new(&binary).output().expect("probe runs");
    let _ = fs::remove_dir_all(&dir);
    assert!(
        run.status.success(),
        "enum sealed-children probe failed with {:?}: stdout={} stderr={}",
        run.status.code(),
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(
        run.stdout.is_empty(),
        "enum sealed-children probe must not write to stdout: {}",
        String::from_utf8_lossy(&run.stdout)
    );
    assert!(
        run.stderr.is_empty(),
        "enum sealed-children probe must not write to stderr: {}",
        String::from_utf8_lossy(&run.stderr)
    );
}
