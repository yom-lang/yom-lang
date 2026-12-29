//! Host-side C probes for `yom_arguments_from_startup` (ADR-029
//! argument bindings checkpoint).
//!
//! The probes materialize the embedded runtime archive and link tiny
//! C programs with `cc` on Linux or MSVC `cl.exe` (`/MT`, matching the
//! runtime archive) on native Windows. They exercise the internal
//! decode of the raw startup snapshot into an owned `Arguments` list:
//! strict UTF-8 on Linux and strict UTF-16 on Windows (no replacement,
//! no normalization, CRT terminator excluded), zero-entry success,
//! independence of repeated calls and of later mutation/drop, and
//! atomic invalid-text failure — NULL with zero allocations created,
//! allocation counters untouched, raw snapshot preserved for repeated
//! calls — for an invalid sequence in the first, middle and last
//! argument position, followed by release-before-leak-check balance.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use yom_runtime::runtime_archive;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "yom-runtime-startup-arguments-{label}-{}-{counter}",
        std::process::id()
    ));
    fs::create_dir_all(&path).expect("temp dir creates");
    path
}

fn compile_probe(label: &str, source: &str, wide_entry: bool) -> (PathBuf, PathBuf) {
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
        if wide_entry {
            command.arg("/ENTRY:wmainCRTStartup");
        }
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
fn startup_arguments_decode_valid_snapshot_and_stay_independent() {
    let source = r#"
#include <stddef.h>
#include <stdint.h>
#include <string.h>
#if defined(_MSC_VER)
#include <wchar.h>
typedef wchar_t YomUnit;
#else
typedef char YomUnit;
#endif

char *yom_string_new(const char *data, uint64_t len, int64_t line,
                     int64_t column);
void yom_string_drop(char *string);
void yom_runtime_init(void);
void yom_startup_capture(int argc, YomUnit **argv);
void yom_startup_release(void);
int64_t yom_startup_count(void);
void *yom_arguments_from_startup(int64_t line, int64_t column);
void yom_arguments_drop(void *arguments);
void yom_arguments_append(void *arguments, char *value, int64_t line,
                          int64_t column);
int64_t yom_arguments_count(const void *arguments);
char *yom_arguments_at(const void *arguments, int64_t index, int64_t line,
                       int64_t column);
int64_t yom_alloc_count(void);
int64_t yom_free_count(void);
int64_t yom_live_allocations(void);
void yom_check_leaks(void);

static int check_at(const void *arguments, int64_t index,
                    const char *expected) {
    char *actual = yom_arguments_at(arguments, index, 3, 5);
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

int main(void) {
    static YomUnit program[] = {(YomUnit)'p', (YomUnit)'r', (YomUnit)'o',
                                (YomUnit)'g', 0};
    static YomUnit empty_text[] = {0};
#if defined(_MSC_VER)
    static YomUnit spaced[] = L"a b";
    static YomUnit dashdash[] = L"--";
    static YomUnit quoted[] = L"\"quoted\"";
    static YomUnit trailing[] = L"trailing\\";
    static YomUnit snow[] = {(YomUnit)0x96EA, 0};
    static YomUnit u0080[] = {(YomUnit)0x0080, 0};
    static YomUnit u07ff[] = {(YomUnit)0x07FF, 0};
    static YomUnit u0800[] = {(YomUnit)0x0800, 0};
    static YomUnit ud7ff[] = {(YomUnit)0xD7FF, 0};
    static YomUnit ue000[] = {(YomUnit)0xE000, 0};
    static YomUnit uffff[] = {(YomUnit)0xFFFF, 0};
    static YomUnit u10000[] = {(YomUnit)0xD800, (YomUnit)0xDC00, 0};
    static YomUnit u10ffff[] = {(YomUnit)0xDBFF, (YomUnit)0xDFFF, 0};
    static YomUnit emoji[] = {(YomUnit)0xD83D, (YomUnit)0xDE00, 0};
#else
    static YomUnit spaced[] = "a b";
    static YomUnit dashdash[] = "--";
    static YomUnit quoted[] = "\"quoted\"";
    static YomUnit trailing[] = "trailing\\";
    static YomUnit snow[] = {(YomUnit)0xE9, (YomUnit)0x9B, (YomUnit)0xAA, 0};
    static YomUnit u0080[] = {(YomUnit)0xC2, (YomUnit)0x80, 0};
    static YomUnit u07ff[] = {(YomUnit)0xDF, (YomUnit)0xBF, 0};
    static YomUnit u0800[] = {(YomUnit)0xE0, (YomUnit)0xA0, (YomUnit)0x80, 0};
    static YomUnit ud7ff[] = {(YomUnit)0xED, (YomUnit)0x9F, (YomUnit)0xBF, 0};
    static YomUnit ue000[] = {(YomUnit)0xEE, (YomUnit)0x80, (YomUnit)0x80, 0};
    static YomUnit uffff[] = {(YomUnit)0xEF, (YomUnit)0xBF, (YomUnit)0xBF, 0};
    static YomUnit u10000[] = {(YomUnit)0xF0, (YomUnit)0x90, (YomUnit)0x80,
                               (YomUnit)0x80, 0};
    static YomUnit u10ffff[] = {(YomUnit)0xF4, (YomUnit)0x8F, (YomUnit)0xBF,
                                (YomUnit)0xBF, 0};
    static YomUnit emoji[] = {(YomUnit)0xF0, (YomUnit)0x9F, (YomUnit)0x98,
                              (YomUnit)0x80, 0};
#endif
    static const char *expected[] = {
        "", "a b", "--", "\"quoted\"", "trailing\\",
        "\xE9\x9B\xAA", "\xC2\x80", "\xDF\xBF", "\xE0\xA0\x80",
        "\xED\x9F\xBF", "\xEE\x80\x80", "\xEF\xBF\xBF",
        "\xF0\x90\x80\x80", "\xF4\x8F\xBF\xBF", "\xF0\x9F\x98\x80",
    };
    YomUnit *program_only[] = {program};
    YomUnit *valid_argv[] = {program, empty_text, spaced, dashdash, quoted,
                             trailing, snow, u0080, u07ff, u0800, ud7ff,
                             ue000, uffff, u10000, u10ffff, emoji};
    void *empty;
    void *first;
    void *second;
    void *third;
    uint64_t index;
    uint64_t expected_count =
        (uint64_t)(sizeof(expected) / sizeof(expected[0]));

    yom_runtime_init();
    empty = yom_arguments_from_startup(3, 5);
    if (empty == NULL || yom_arguments_count(empty) != 0) return 1;
    if (yom_live_allocations() != 1) return 2;
    yom_arguments_drop(empty);
    if (yom_live_allocations() != 0) return 3;
    yom_startup_capture(1, program_only);
    empty = yom_arguments_from_startup(3, 5);
    if (empty == NULL || yom_arguments_count(empty) != 0) return 4;
    if (yom_live_allocations() != 1) return 5;
    yom_startup_release();
    yom_arguments_drop(empty);
    if (yom_live_allocations() != 0) return 6;

    yom_startup_capture(16, valid_argv);
    if (yom_startup_count() != 15) return 10;
    if (yom_live_allocations() != 16) return 11;
    first = yom_arguments_from_startup(3, 5);
    if (first == NULL) return 12;
    if (yom_arguments_count(first) != 15) return 13;
    if (yom_live_allocations() != 33) return 14;
    for (index = 0; index < expected_count; index += 1) {
        if (check_at(first, (int64_t)index, expected[index])) {
            return 100 + (int)index;
        }
    }
    if (yom_live_allocations() != 33) return 15;

    second = yom_arguments_from_startup(3, 5);
    if (second == NULL || second == first) return 16;
    if (yom_live_allocations() != 50) return 17;
    yom_arguments_append(second, yom_string_new("extra", 5, 3, 5), 3, 5);
    if (yom_arguments_count(second) != 16) return 18;
    if (yom_live_allocations() != 51) return 19;
    if (yom_arguments_count(first) != 15) return 20;
    if (check_at(second, 15, "extra")) return 21;
    if (check_at(first, 14, expected[14])) return 22;

    yom_arguments_drop(first);
    if (yom_live_allocations() != 34) return 23;
    for (index = 0; index < expected_count; index += 1) {
        if (check_at(second, (int64_t)index, expected[index])) {
            return 200 + (int)index;
        }
    }
    if (check_at(second, 15, "extra")) return 24;

    third = yom_arguments_from_startup(3, 5);
    if (third == NULL || third == second) return 25;
    if (yom_arguments_count(third) != 15) return 26;
    if (check_at(third, 5, expected[5])) return 27;
    if (yom_live_allocations() != 51) return 28;
    yom_arguments_drop(second);
    yom_arguments_drop(third);
    yom_startup_release();
    if (yom_startup_count() != 0) return 29;
    if (yom_live_allocations() != 0) return 30;
    if (yom_alloc_count() != yom_free_count()) return 31;
    if (yom_alloc_count() == 0) return 32;
    yom_check_leaks();
    return 0;
}
"#;
    let (dir, binary) = compile_probe("valid", source, false);
    let run = Command::new(&binary).output().expect("probe runs");
    let _ = fs::remove_dir_all(&dir);
    assert!(
        run.status.success(),
        "valid startup-arguments probe failed with {:?}: stdout={} stderr={}",
        run.status.code(),
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(
        run.stdout.is_empty(),
        "valid decode must not write to stdout: {}",
        String::from_utf8_lossy(&run.stdout)
    );
    assert!(
        run.stderr.is_empty(),
        "valid decode must not write to stderr: {}",
        String::from_utf8_lossy(&run.stderr)
    );
}

#[test]
fn startup_arguments_reject_invalid_snapshot_atomically_and_repeatedly() {
    let source = r#"
#include <stddef.h>
#include <stdint.h>
#include <string.h>
#if defined(_MSC_VER)
#include <wchar.h>
typedef wchar_t YomUnit;
#else
typedef char YomUnit;
#endif

void yom_string_drop(char *string);
void yom_runtime_init(void);
void yom_startup_capture(int argc, YomUnit **argv);
void yom_startup_release(void);
int64_t yom_startup_count(void);
void *yom_arguments_from_startup(int64_t line, int64_t column);
void yom_arguments_drop(void *arguments);
int64_t yom_arguments_count(const void *arguments);
char *yom_arguments_at(const void *arguments, int64_t index, int64_t line,
                       int64_t column);
int64_t yom_alloc_count(void);
int64_t yom_free_count(void);
int64_t yom_live_allocations(void);
void yom_check_leaks(void);

static int check_at(const void *arguments, int64_t index,
                    const char *expected) {
    char *actual = yom_arguments_at(arguments, index, 9, 4);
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

static int check_invalid(YomUnit **argv, int argc) {
    void *result;
    int64_t live_after_capture;
    int64_t allocs_after_capture;
    int64_t frees_after_capture;
    if (yom_live_allocations() != 0) return 1;
    yom_startup_capture(argc, argv);
    if (yom_startup_count() != (int64_t)(argc - 1)) return 2;
    live_after_capture = yom_live_allocations();
    allocs_after_capture = yom_alloc_count();
    frees_after_capture = yom_free_count();
    result = yom_arguments_from_startup(9, 4);
    if (result != NULL) {
        yom_arguments_drop(result);
        yom_startup_release();
        return 3;
    }
    if (yom_live_allocations() != live_after_capture) return 4;
    if (yom_alloc_count() != allocs_after_capture ||
        yom_free_count() != frees_after_capture) {
        return 5;
    }
    result = yom_arguments_from_startup(9, 4);
    if (result != NULL) {
        yom_arguments_drop(result);
        yom_startup_release();
        return 6;
    }
    if (yom_live_allocations() != live_after_capture) return 7;
    if (yom_alloc_count() != allocs_after_capture ||
        yom_free_count() != frees_after_capture) {
        return 8;
    }
    if (yom_startup_count() != (int64_t)(argc - 1)) return 9;
    yom_startup_release();
    if (yom_live_allocations() != 0) return 10;
    if (yom_alloc_count() != yom_free_count()) return 11;
    return 0;
}

int main(void) {
    static YomUnit program[] = {(YomUnit)'p', (YomUnit)'r', (YomUnit)'o',
                                (YomUnit)'g', 0};
#if defined(_MSC_VER)
    static YomUnit ok_text[] = L"ok";
    static YomUnit end_text[] = L"end";
    static YomUnit snow[] = {(YomUnit)0x96EA, 0};
    static YomUnit invalid_a[] = {(YomUnit)0xD800, 0};
    static YomUnit invalid_b[] = {(YomUnit)0xD800, (YomUnit)0x0041, 0};
    static YomUnit invalid_c[] = {(YomUnit)0xDC00, 0};
    static YomUnit invalid_d[] = {(YomUnit)0x0041, (YomUnit)0xDC00, 0};
    static YomUnit invalid_e[] = {(YomUnit)0xD800, (YomUnit)0xD800,
                                  (YomUnit)0xDC00, 0};
    static YomUnit invalid_f[] = {(YomUnit)0xDBFF, (YomUnit)0x96EA, 0};
    static YomUnit invalid_g[] = {(YomUnit)0x006F, (YomUnit)0x006B,
                                  (YomUnit)0xD83D, 0};
    static YomUnit invalid_h[] = {(YomUnit)0x0061, (YomUnit)0xDFFF,
                                  (YomUnit)0x0062, 0};
    static YomUnit *invalid[] = {invalid_a, invalid_b, invalid_c, invalid_d,
                                 invalid_e, invalid_f, invalid_g, invalid_h};
#else
    static YomUnit ok_text[] = "ok";
    static YomUnit end_text[] = "end";
    static YomUnit snow[] = {(YomUnit)0xE9, (YomUnit)0x9B, (YomUnit)0xAA, 0};
    static YomUnit invalid_a[] = "\xFF";
    static YomUnit invalid_b[] = "\x80";
    static YomUnit invalid_c[] = "\xC0\x80";
    static YomUnit invalid_d[] = "\xC1\xBF";
    static YomUnit invalid_e[] = "\xC2";
    static YomUnit invalid_f[] = "\xC2\x41";
    static YomUnit invalid_g[] = "\xE0\x80\x80";
    static YomUnit invalid_h[] = "\xE0\xA0";
    static YomUnit invalid_i[] = "\xE9\x9B";
    static YomUnit invalid_j[] = "\xED\xA0\x80";
    static YomUnit invalid_k[] = "\xED\xBF\xBF";
    static YomUnit invalid_l[] = "\xF0\x80\x80\x80";
    static YomUnit invalid_m[] = "\xF0\x9F\x98";
    static YomUnit invalid_n[] = "\xF4\x90\x80\x80";
    static YomUnit invalid_o[] = "\xF5\x80\x80\x80";
    static YomUnit invalid_p[] = "ok\xFF";
    static YomUnit invalid_q[] = "\xE9\xFF\xAA";
    static YomUnit *invalid[] = {invalid_a, invalid_b, invalid_c, invalid_d,
                                 invalid_e, invalid_f, invalid_g, invalid_h,
                                 invalid_i, invalid_j, invalid_k, invalid_l,
                                 invalid_m, invalid_n, invalid_o, invalid_p,
                                 invalid_q};
#endif
    YomUnit *valid_argv[] = {program, snow, ok_text};
    void *result;
    uint64_t candidate;
    int64_t position;
    uint64_t invalid_count =
        (uint64_t)(sizeof(invalid) / sizeof(invalid[0]));

    yom_runtime_init();
    for (candidate = 0; candidate < invalid_count; candidate += 1) {
        for (position = 0; position < 3; position += 1) {
            YomUnit *argv[4];
            argv[0] = program;
            argv[1] = ok_text;
            argv[2] = snow;
            argv[3] = end_text;
            argv[position + 1] = invalid[candidate];
            if (check_invalid(argv, 4)) {
                return 10 + (int)(candidate * 3 + (uint64_t)position);
            }
        }
    }

    yom_startup_capture(3, valid_argv);
    result = yom_arguments_from_startup(9, 4);
    if (result == NULL) return 90;
    if (yom_arguments_count(result) != 2) return 91;
    if (check_at(result, 0, "\xE9\x9B\xAA")) return 92;
    if (check_at(result, 1, "ok")) return 93;
    yom_arguments_drop(result);
    yom_startup_release();
    if (yom_live_allocations() != 0) return 94;
    if (yom_alloc_count() != yom_free_count()) return 95;
    yom_check_leaks();
    return 0;
}
"#;
    let (dir, binary) = compile_probe("invalid", source, false);
    let run = Command::new(&binary).output().expect("probe runs");
    let _ = fs::remove_dir_all(&dir);
    assert!(
        run.status.success(),
        "invalid startup-arguments probe failed with {:?}: stdout={} stderr={}",
        run.status.code(),
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(
        run.stdout.is_empty(),
        "invalid decode must not write to stdout: {}",
        String::from_utf8_lossy(&run.stdout)
    );
    assert!(
        run.stderr.is_empty(),
        "invalid decode must not write to stderr: {}",
        String::from_utf8_lossy(&run.stderr)
    );
}

#[test]
fn startup_arguments_decode_real_argv() {
    let source = r#"
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#if defined(_MSC_VER)
#include <wchar.h>
typedef wchar_t YomUnit;
#else
typedef char YomUnit;
#endif

void yom_runtime_init(void);
void yom_startup_capture(int argc, YomUnit **argv);
void yom_startup_release(void);
int64_t yom_startup_count(void);
void *yom_arguments_from_startup(int64_t line, int64_t column);
void yom_arguments_drop(void *arguments);
int64_t yom_arguments_count(const void *arguments);
char *yom_arguments_at(const void *arguments, int64_t index, int64_t line,
                       int64_t column);
void yom_string_drop(char *string);
int64_t yom_live_allocations(void);
void yom_check_leaks(void);

static int run_probe(int argc, YomUnit **argv) {
    void *arguments;
    int64_t count;
    int64_t index;
    yom_runtime_init();
    yom_startup_capture(argc, argv);
    arguments = yom_arguments_from_startup(42, 17);
    if (arguments == NULL) return 10;
    count = yom_arguments_count(arguments);
    printf("count=%lld\n", (long long)count);
    for (index = 0; index < count; index += 1) {
        char *value = yom_arguments_at(arguments, index, 42, 17);
        int64_t length;
        int64_t offset;
        if (value == NULL) return 11;
        length = (int64_t)strlen(value);
        printf("%lld=%lld:", (long long)index, (long long)length);
        for (offset = 0; offset < length; offset += 1) {
            printf("%02x", (unsigned int)(unsigned char)value[offset]);
        }
        printf("\n");
        yom_string_drop(value);
    }
    yom_arguments_drop(arguments);
    yom_startup_release();
    if (yom_startup_count() != 0) return 12;
    if (yom_live_allocations() != 0) return 13;
    yom_check_leaks();
    return 0;
}

#if defined(_MSC_VER)
int wmain(int argc, wchar_t *argv[]) {
    return run_probe(argc, argv);
}
#else
int main(int argc, char **argv) {
    return run_probe(argc, argv);
}
#endif
"#;
    let (dir, binary) = compile_probe("real-argv", source, true);
    let run = Command::new(&binary)
        .args(["", "a b", "雪", "😀", "--", "--flag", "a\"b", "a\\"])
        .output()
        .expect("probe runs");
    let _ = fs::remove_dir_all(&dir);
    assert!(
        run.status.success(),
        "real-argv startup-arguments probe failed with {:?}: stdout={} stderr={}",
        run.status.code(),
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    let expected: &[u8] = b"count=8\n0=0:\n1=3:612062\n2=3:e99baa\n\
3=4:f09f9880\n4=2:2d2d\n5=6:2d2d666c6167\n6=3:612262\n7=2:615c\n";
    assert!(
        run.stdout.as_slice() == expected,
        "decoded stdout was: {}",
        String::from_utf8_lossy(&run.stdout)
    );
    assert!(
        run.stderr.is_empty(),
        "real-argv decode must not write to stderr: {}",
        String::from_utf8_lossy(&run.stderr)
    );
}
