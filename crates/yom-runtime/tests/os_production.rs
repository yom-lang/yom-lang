//! Host-side C probes for the production OS adapters
//! (`yom_env_get`, `yom_fs_read_text`, `yom_fs_write_text`;
//! P5.11/P5.13, alpha4-interfaces F-A4-OS).
//!
//! The probes materialize the embedded runtime archive and link
//! tiny C programs with `cc` on Linux or MSVC `cl.exe` (`/MT`,
//! matching the runtime archive) on native Windows. They exercise
//! the exact private status contract (-1 success, -2 absent for
//! lookup only, otherwise the exact nonnegative EnvError/FileError
//! tag), `*out` clearing with no tracked string created on absence
//! or failure, one tracked owned string on success, strict
//! borrowed-input validation before any host effect, strict
//! Windows wide conversion of names and paths, host environment
//! case rules, the 8 MiB read cap with its probe byte, and scoped
//! file handles (a written file can be read, truncated and removed
//! again inside the same probe).

use std::ffi::OsString;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use yom_runtime::runtime_archive;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "yom-runtime-os-production-{label}-{}-{counter}",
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

#[cfg(unix)]
fn invalid_native_value() -> OsString {
    use std::os::unix::ffi::OsStringExt;

    OsString::from_vec(vec![b'a', 0xFF])
}

#[cfg(windows)]
fn invalid_native_value() -> OsString {
    use std::os::windows::ffi::OsStringExt;

    OsString::from_wide(&[0x0061, 0xD800])
}

#[cfg(not(any(unix, windows)))]
fn invalid_native_value() -> OsString {
    OsString::from("a")
}

#[test]
fn env_get_present_empty_absent_invalid_and_host_case() {
    let source = r#"
#include <stddef.h>
#include <stdint.h>
#include <string.h>

void yom_runtime_init(void);
void yom_string_drop(char *string);
int64_t yom_env_get(const char *name, char **out, int64_t line,
                    int64_t column);
int64_t yom_live_allocations(void);
void yom_check_leaks(void);

static char sentinel_storage;

static int expect_get(const char *name, int64_t expected_status,
                      const char *expected_value) {
    char *out = &sentinel_storage;
    int64_t live_before = yom_live_allocations();
    int64_t status = yom_env_get(name, &out, 7, 11);
    if (status != expected_status) {
        return 1;
    }
    if (expected_status == -1) {
        size_t expected_length = strlen(expected_value);
        size_t offset;
        if (out == NULL || out == &sentinel_storage) {
            return 2;
        }
        if (yom_live_allocations() != live_before + 1) {
            return 3;
        }
        if (strlen(out) != expected_length) {
            yom_string_drop(out);
            return 4;
        }
        for (offset = 0; offset < expected_length; offset += 1) {
            if (out[offset] != expected_value[offset]) {
                yom_string_drop(out);
                return 5;
            }
        }
        yom_string_drop(out);
        if (yom_live_allocations() != live_before) {
            return 6;
        }
    } else {
        if (out != NULL) {
            return 7;
        }
        if (yom_live_allocations() != live_before) {
            return 8;
        }
    }
    return 0;
}

int main(void) {
    static const char invalid_name[] = {'A', (char)0xFF, 0};
    static const char unicode_name[] =
        "YOM_RUNTIME_OS_" "\xE9\x9B\xAA" "_7F3A";
    static const char *invalid_names[] = {"", "=", "A=B", "=A", "A=B=C"};
    char *first = NULL;
    char *second = NULL;
    uint64_t index;

    yom_runtime_init();
    if (expect_get("YOM_RUNTIME_OS_PRESENT_7F3A", -1,
                   "hello \xE9\x9B\xAA")) {
        return 10;
    }
    if (expect_get("YOM_RUNTIME_OS_EMPTY_7F3A", -1, "")) {
        return 11;
    }
    if (expect_get(unicode_name, -1, "unicode-name")) {
        return 12;
    }
    if (expect_get("YOM_RUNTIME_OS_ABSENT_7F3A", -2, NULL)) {
        return 13;
    }
    if (expect_get("YOM_RUNTIME_OS_CASE_7F3A", -1, "upper")) {
        return 14;
    }
#if defined(_MSC_VER)
    if (expect_get("yom_runtime_os_case_7f3a", -1, "upper")) {
        return 15;
    }
#else
    if (expect_get("yom_runtime_os_case_7f3a", -2, NULL)) {
        return 15;
    }
#endif
    if (expect_get("YOM_RUNTIME_OS_INVALID_7F3A", 1, NULL)) {
        return 16;
    }
    for (index = 0; index < 5; index += 1) {
        if (expect_get(invalid_names[index], 0, NULL)) {
            return 20 + (int)index;
        }
    }
    if (expect_get(NULL, 0, NULL)) {
        return 30;
    }
    if (expect_get(invalid_name, 0, NULL)) {
        return 31;
    }
    if (yom_env_get("YOM_RUNTIME_OS_PRESENT_7F3A", NULL, 7, 11) != 2) {
        return 32;
    }
    if (yom_env_get("YOM_RUNTIME_OS_PRESENT_7F3A", &first, 7, 11) != -1) {
        return 40;
    }
    if (yom_env_get("YOM_RUNTIME_OS_PRESENT_7F3A", &second, 7, 11) != -1) {
        yom_string_drop(first);
        return 41;
    }
    if (first == NULL || second == NULL || first == second) {
        return 42;
    }
    first[0] = 'H';
    if (strcmp(second, "hello \xE9\x9B\xAA") != 0) {
        yom_string_drop(first);
        yom_string_drop(second);
        return 43;
    }
    yom_string_drop(first);
    yom_string_drop(second);
    if (yom_live_allocations() != 0) {
        return 44;
    }
    yom_check_leaks();
    return 0;
}
"#;
    let (dir, binary) = compile_probe("env", source);
    let run = Command::new(&binary)
        .env("YOM_RUNTIME_OS_PRESENT_7F3A", "hello 雪")
        .env("YOM_RUNTIME_OS_EMPTY_7F3A", "")
        .env("YOM_RUNTIME_OS_雪_7F3A", "unicode-name")
        .env("YOM_RUNTIME_OS_CASE_7F3A", "upper")
        .env("YOM_RUNTIME_OS_INVALID_7F3A", invalid_native_value())
        .env_remove("YOM_RUNTIME_OS_ABSENT_7F3A")
        .output()
        .expect("probe runs");
    let _ = fs::remove_dir_all(&dir);
    assert!(
        run.status.success(),
        "env-get probe failed with {:?}: stdout={} stderr={}",
        run.status.code(),
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(
        run.stdout.is_empty(),
        "env-get probe must not write to stdout: {}",
        String::from_utf8_lossy(&run.stdout)
    );
    assert!(
        run.stderr.is_empty(),
        "env-get probe must not write to stderr: {}",
        String::from_utf8_lossy(&run.stderr)
    );
}

#[test]
fn fs_read_write_roundtrip_errors_and_truncation() {
    let source = r#"
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

void yom_runtime_init(void);
void yom_string_drop(char *string);
int64_t yom_fs_read_text(const char *path, char **out, int64_t line,
                         int64_t column);
int64_t yom_fs_write_text(const char *path, const char *text,
                          int64_t line, int64_t column);
int64_t yom_live_allocations(void);
void yom_check_leaks(void);

static char sentinel_storage;

static int expect_read(const char *path, int64_t expected_status,
                       const char *expected) {
    char *out = &sentinel_storage;
    int64_t live_before = yom_live_allocations();
    int64_t status = yom_fs_read_text(path, &out, 13, 3);
    if (status != expected_status) {
        return 1;
    }
    if (expected_status == -1) {
        if (out == NULL || out == &sentinel_storage) {
            return 2;
        }
        if (yom_live_allocations() != live_before + 1) {
            yom_string_drop(out);
            return 3;
        }
        if (strcmp(out, expected) != 0) {
            yom_string_drop(out);
            return 4;
        }
        yom_string_drop(out);
        if (yom_live_allocations() != live_before) {
            return 5;
        }
    } else {
        if (out != NULL) {
            return 6;
        }
        if (yom_live_allocations() != live_before) {
            return 7;
        }
    }
    return 0;
}

static int expect_write(const char *path, const char *text,
                        int64_t expected_status) {
    int64_t live_before = yom_live_allocations();
    int64_t status = yom_fs_write_text(path, text, 13, 3);
    if (status != expected_status) {
        return 1;
    }
    if (yom_live_allocations() != live_before) {
        return 2;
    }
    return 0;
}

int main(void) {
    static const char snow_path[] = {
        'd', 'a', 't', 'a', ' ', (char)0xE9, (char)0x9B, (char)0xAA,
        '/', 'a', ' ', 'b', '.', 'j', 's', 'o', 'n', 0};
    static const char invalid_path[] = {
        'b', 'a', 'd', (char)0xFF, '.', 't', 'x', 't', 0};
    static const char invalid_text[] = {'a', (char)0xFF, 0};
    char long_path[301];
    char *out = &sentinel_storage;

    yom_runtime_init();
    if (expect_write(snow_path, "first\r\n\xE9\x9B\xAA second\r\n", -1)) {
        return 10;
    }
    if (expect_read(snow_path, -1, "first\r\n\xE9\x9B\xAA second\r\n")) {
        return 11;
    }
    if (expect_write(snow_path, "short", -1)) {
        return 12;
    }
    if (expect_read(snow_path, -1, "short")) {
        return 13;
    }
    if (expect_write("empty.txt", "", -1)) {
        return 14;
    }
    if (expect_read("empty.txt", -1, "")) {
        return 15;
    }
    if (expect_read("missing.txt", 1, NULL)) {
        return 16;
    }
    if (yom_fs_read_text("missing.txt", NULL, 13, 3) != 5) {
        return 17;
    }
    if (expect_read("no-dir/file.txt", 1, NULL)) {
        return 18;
    }
    if (expect_write("no-dir/file.txt", "x", 1)) {
        return 19;
    }
    if (expect_read("subdir", 0, NULL)) {
        return 20;
    }
    if (expect_write("subdir", "x", 0)) {
        return 21;
    }
    if (expect_read(".", 0, NULL)) {
        return 22;
    }
    if (expect_write(".", "x", 0)) {
        return 23;
    }
    if (expect_read("", 0, NULL)) {
        return 24;
    }
    if (expect_write("", "x", 0)) {
        return 25;
    }
    if (expect_read(invalid_path, 0, NULL)) {
        return 26;
    }
    if (expect_write(invalid_path, "x", 0)) {
        return 27;
    }
    if (expect_read(NULL, 0, NULL)) {
        return 28;
    }
    if (expect_write(NULL, "x", 0)) {
        return 29;
    }
    if (expect_write("keep.txt", "keep", -1)) {
        return 30;
    }
    if (expect_write("keep.txt", NULL, 3)) {
        return 31;
    }
    if (expect_read("keep.txt", -1, "keep")) {
        return 32;
    }
    if (expect_write("invalid-write.txt", invalid_text, 3)) {
        return 33;
    }
    if (expect_write(snow_path, invalid_text, 3)) {
        return 34;
    }
    if (expect_read(snow_path, -1, "short")) {
        return 35;
    }
    if (expect_write("plain.txt", "x", -1)) {
        return 36;
    }
    if (expect_read("plain.txt/child.txt", 1, NULL)) {
        return 37;
    }
    if (expect_write("plain.txt/child.txt", "x", 1)) {
        return 38;
    }
    memset(long_path, 'x', 300);
    long_path[300] = '\0';
    if (expect_read(long_path, 0, NULL)) {
        return 39;
    }
    if (expect_write(long_path, "x", 0)) {
        return 40;
    }
#if defined(_MSC_VER)
    if (expect_read("bad<name", 0, NULL)) {
        return 41;
    }
    if (expect_write("bad<name", "x", 0)) {
        return 42;
    }
#endif
    if (expect_write("rename.txt", "before", -1)) {
        return 43;
    }
    if (expect_read("rename.txt", -1, "before")) {
        return 44;
    }
    if (remove("rename.txt") != 0) {
        return 45;
    }
    if (expect_write("rename.txt", "after", -1)) {
        return 46;
    }
    if (expect_read("rename.txt", -1, "after")) {
        return 47;
    }
    if (yom_fs_read_text("missing.txt", &out, 13, 3) != 1 || out != NULL) {
        return 48;
    }
    if (yom_live_allocations() != 0) {
        return 49;
    }
    yom_check_leaks();
    return 0;
}
"#;
    let (dir, binary) = compile_probe("fs-roundtrip", source);
    let data_dir = dir.join("data 雪");
    fs::create_dir_all(&data_dir).expect("data dir creates");
    fs::create_dir(dir.join("subdir")).expect("subdir creates");
    let run = Command::new(&binary)
        .current_dir(&dir)
        .output()
        .expect("probe runs");
    let snow_bytes = fs::read(data_dir.join("a b.json")).unwrap_or_default();
    let empty_bytes = fs::read(dir.join("empty.txt")).unwrap_or_default();
    let keep_bytes = fs::read(dir.join("keep.txt")).unwrap_or_default();
    let plain_bytes = fs::read(dir.join("plain.txt")).unwrap_or_default();
    let rename_bytes = fs::read(dir.join("rename.txt")).unwrap_or_default();
    let invalid_write_exists = dir.join("invalid-write.txt").exists();
    let missing_parent_exists = dir.join("no-dir").exists();
    let _ = fs::remove_dir_all(&dir);
    assert!(
        run.status.success(),
        "fs round-trip probe failed with {:?}: stdout={} stderr={}",
        run.status.code(),
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(
        run.stdout.is_empty(),
        "fs round-trip probe must not write to stdout: {}",
        String::from_utf8_lossy(&run.stdout)
    );
    assert!(
        run.stderr.is_empty(),
        "fs round-trip probe must not write to stderr: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(snow_bytes, b"short");
    assert_eq!(empty_bytes, b"");
    assert_eq!(keep_bytes, b"keep");
    assert_eq!(plain_bytes, b"x");
    assert_eq!(rename_bytes, b"after");
    assert!(!invalid_write_exists, "invalid text must not create a file");
    assert!(
        !missing_parent_exists,
        "failed write must not create a parent"
    );
}

#[test]
fn fs_read_invalid_text_bom_and_size_limits() {
    let source = r#"
#include <stddef.h>
#include <stdint.h>
#include <string.h>

void yom_runtime_init(void);
void yom_string_drop(char *string);
int64_t yom_fs_read_text(const char *path, char **out, int64_t line,
                         int64_t column);
int64_t yom_live_allocations(void);
void yom_check_leaks(void);

static char sentinel_storage;

static int expect_read(const char *path, int64_t expected_status,
                       const char *expected) {
    char *out = &sentinel_storage;
    int64_t live_before = yom_live_allocations();
    int64_t status = yom_fs_read_text(path, &out, 21, 9);
    if (status != expected_status) {
        return 1;
    }
    if (expected_status == -1) {
        if (out == NULL || out == &sentinel_storage) {
            return 2;
        }
        if (yom_live_allocations() != live_before + 1) {
            yom_string_drop(out);
            return 3;
        }
        if (strcmp(out, expected) != 0) {
            yom_string_drop(out);
            return 4;
        }
        yom_string_drop(out);
        if (yom_live_allocations() != live_before) {
            return 5;
        }
    } else {
        if (out != NULL) {
            return 6;
        }
        if (yom_live_allocations() != live_before) {
            return 7;
        }
    }
    return 0;
}

int main(void) {
    char *out = &sentinel_storage;
    int64_t live_before = yom_live_allocations();
    uint64_t offset;

    yom_runtime_init();
    if (expect_read("bad.txt", 3, NULL)) {
        return 10;
    }
    extern int64_t yom_string_len(const char *);
    extern char *yom_string_new(const char *, uint64_t, int64_t, int64_t);
    extern int64_t yom_fs_write_text_string(const char *, const char *, int64_t, int64_t);
    extern int64_t yom_fs_read_text_string(const char *, char **, int64_t, int64_t);
    extern int64_t yom_env_get_string(const char *, char **, int64_t, int64_t);
    char *bad = yom_string_new("nul.txt\0suffix", 14, 1, 1);
    char *good = yom_string_new("round.txt", 9, 1, 1);
    if (yom_fs_write_text_string(bad, good, 1, 1) != 0 ||
        yom_fs_read_text_string(bad, &out, 1, 1) != 0 || out ||
        yom_env_get_string(bad, &out, 1, 1) != 0 || out ||
        yom_fs_write_text_string(good, bad, 1, 1) != -1 ||
        yom_fs_read_text_string(good, &out, 1, 1) != -1 ||
        yom_string_len(out) != 14 || memcmp(out, bad, 14)) return 13;
    yom_string_drop(out);
    yom_string_drop(good);
    yom_string_drop(bad);
    if (yom_fs_read_text("nul.txt", &out, 21, 9) != -1 ||
        yom_string_len(out) != 3 || memcmp(out, "a\0b", 3) != 0) {
        return 11;
    }
    yom_string_drop(out);
    if (expect_read("bom.txt", -1, "\xEF\xBB\xBFhi\r\n")) {
        return 12;
    }
    if (yom_fs_read_text("exact.txt", &out, 21, 9) != -1) {
        return 20;
    }
    if (out == NULL || out == &sentinel_storage) {
        return 21;
    }
    if (yom_live_allocations() != live_before + 1) {
        yom_string_drop(out);
        return 22;
    }
    if ((uint64_t)strlen(out) != 8388608ULL) {
        yom_string_drop(out);
        return 23;
    }
    for (offset = 0; offset < 8388608ULL; offset += 1) {
        if (out[offset] != 'a') {
            yom_string_drop(out);
            return 24;
        }
    }
    yom_string_drop(out);
    if (yom_live_allocations() != live_before) {
        return 25;
    }
    if (expect_read("over.txt", 4, NULL)) {
        return 26;
    }
    if (expect_read("bom.txt", -1, "\xEF\xBB\xBFhi\r\n")) {
        return 27;
    }
    if (yom_live_allocations() != 0) {
        return 28;
    }
    yom_check_leaks();
    return 0;
}
"#;
    let (dir, binary) = compile_probe("fs-limits", source);
    fs::write(dir.join("bad.txt"), [0xFF, 0xFE]).expect("bad fixture writes");
    fs::write(dir.join("nul.txt"), b"a\0b").expect("nul fixture writes");
    fs::write(dir.join("bom.txt"), b"\xEF\xBB\xBFhi\r\n").expect("bom fixture writes");
    fs::write(dir.join("exact.txt"), vec![b'a'; 8_388_608]).expect("exact fixture writes");
    fs::write(dir.join("over.txt"), vec![0xFFu8; 8_388_609]).expect("over fixture writes");
    let run = Command::new(&binary)
        .current_dir(&dir)
        .output()
        .expect("probe runs");
    let _ = fs::remove_dir_all(&dir);
    assert!(
        run.status.success(),
        "fs limits probe failed with {:?}: stdout={} stderr={}",
        run.status.code(),
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(
        run.stdout.is_empty(),
        "fs limits probe must not write to stdout: {}",
        String::from_utf8_lossy(&run.stdout)
    );
    assert!(
        run.stderr.is_empty(),
        "fs limits probe must not write to stderr: {}",
        String::from_utf8_lossy(&run.stderr)
    );
}
