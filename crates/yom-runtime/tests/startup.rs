//! Host-side probes for the raw owned startup argument snapshot
//! (ADR-029).
//!
//! The probes materialize the embedded runtime archive and link tiny
//! C programs with `cc` on Linux or MSVC `cl.exe` (`/MT`, matching the
//! runtime archive) on native Windows. They exercise the internal
//! `yom_startup_*` C ABI directly — there is intentionally no Yom
//! builtin reading the snapshot in this checkpoint — with fabricated
//! argv arrays (empty/argv0-only/NULL slots, recapture, invalid Linux
//! bytes and unpaired Windows surrogates preserved raw) and with the
//! real process argv (proving the snapshot excludes argv[0]).
//! Release-before-leak-check accounting is asserted through
//! `yom_live_allocations` and a final `yom_check_leaks`.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use yom_runtime::runtime_archive;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "yom-runtime-startup-{label}-{}-{counter}",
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
fn startup_capture_copies_raw_units_recaptures_and_releases() {
    let source = r#"
#include <stddef.h>
#include <stdint.h>
#if defined(_MSC_VER)
#include <wchar.h>
typedef wchar_t YomUnit;
#define YOM_SNOW_LENGTH 1
#define YOM_INVALID_LENGTH 2
#else
typedef char YomUnit;
#define YOM_SNOW_LENGTH 3
#define YOM_INVALID_LENGTH 3
#endif

void *yom_alloc(uint64_t size, uint64_t align, int64_t line, int64_t column);
void yom_free(void *pointer);
void yom_runtime_init(void);
void yom_startup_capture(int argc, YomUnit **argv);
void yom_startup_release(void);
int64_t yom_startup_count(void);
const YomUnit *yom_startup_at(int64_t index);
int64_t yom_startup_length(int64_t index);
int64_t yom_live_allocations(void);
void yom_check_leaks(void);

static int check_at(int64_t index, const YomUnit *expected,
                    int64_t expected_length) {
    const YomUnit *actual = yom_startup_at(index);
    int64_t offset;
    if (actual == NULL) {
        return 1;
    }
    if (yom_startup_length(index) != expected_length) {
        return 1;
    }
    for (offset = 0; offset < expected_length; offset += 1) {
        if (actual[offset] != expected[offset]) {
            return 1;
        }
    }
    return actual[expected_length] != 0;
}

static int check_missing(int64_t index) {
    return yom_startup_at(index) != NULL || yom_startup_length(index) != -1;
}

int main(void) {
    static YomUnit program[] = {(YomUnit)'p', (YomUnit)'r', (YomUnit)'o',
                                (YomUnit)'g', 0};
    static YomUnit empty_text[] = {0};
#if defined(_MSC_VER)
    static YomUnit spaced[] = L"a b";
    static YomUnit dashdash[] = L"--";
    static YomUnit quote_text[] = L"a\"b";
    static YomUnit only[] = L"only";
    static YomUnit x_text[] = L"x";
    static YomUnit kept[] = L"kept";
    static YomUnit snow[] = {(YomUnit)0x96EA, 0};
    static YomUnit invalid[] = {(YomUnit)0xD800, (YomUnit)0x0041, 0};
#else
    static YomUnit spaced[] = "a b";
    static YomUnit dashdash[] = "--";
    static YomUnit quote_text[] = "a\"b";
    static YomUnit only[] = "only";
    static YomUnit x_text[] = "x";
    static YomUnit kept[] = "kept";
    static YomUnit snow[] = {(YomUnit)0xE9, (YomUnit)0x9B, (YomUnit)0xAA, 0};
    static YomUnit invalid[] = {(YomUnit)0xFF, (YomUnit)0xFE, (YomUnit)0x78, 0};
#endif
    YomUnit *program_only[] = {program};
    YomUnit *main_argv[] = {program, spaced, empty_text, dashdash,
                            snow, quote_text, invalid};
    YomUnit *only_argv[] = {program, only};
    YomUnit *null_argv[] = {program, NULL, x_text};
    YomUnit *kept_argv[] = {program, kept};
    void *user;

    yom_runtime_init();
    if (yom_startup_count() != 0 || check_missing(0) || check_missing(-1) ||
        yom_live_allocations() != 0) {
        return 10;
    }
    yom_startup_capture(0, NULL);
    if (yom_startup_count() != 0 || check_missing(0) ||
        yom_live_allocations() != 0) {
        return 11;
    }
    yom_startup_capture(1, program_only);
    if (yom_startup_count() != 0 || check_missing(0) ||
        yom_live_allocations() != 0) {
        return 12;
    }
    yom_startup_capture(7, main_argv);
    if (yom_startup_count() != 6) {
        return 13;
    }
    if (check_at(0, spaced, 3)) {
        return 14;
    }
    if (check_at(1, empty_text, 0)) {
        return 15;
    }
    if (check_at(2, dashdash, 2)) {
        return 16;
    }
    if (check_at(3, snow, YOM_SNOW_LENGTH)) {
        return 17;
    }
    if (check_at(4, quote_text, 3)) {
        return 18;
    }
    if (check_at(5, invalid, YOM_INVALID_LENGTH)) {
        return 19;
    }
    if (check_missing(6) || check_missing(-1) || check_missing(100)) {
        return 20;
    }
    if (yom_live_allocations() != 7) {
        return 21;
    }
    yom_startup_capture(2, only_argv);
    if (yom_startup_count() != 1 || check_at(0, only, 4) ||
        yom_live_allocations() != 2) {
        return 22;
    }
    yom_startup_capture(0, NULL);
    if (yom_startup_count() != 0 || yom_live_allocations() != 0) {
        return 23;
    }
    yom_startup_release();
    yom_startup_release();
    if (yom_startup_count() != 0 || check_missing(0) ||
        yom_live_allocations() != 0) {
        return 24;
    }
    yom_startup_capture(3, null_argv);
    if (yom_startup_count() != 2 || check_at(0, empty_text, 0) ||
        check_at(1, x_text, 1)) {
        return 25;
    }
    yom_startup_release();
    if (yom_live_allocations() != 0) {
        return 26;
    }
    user = yom_alloc(8, 8, 1, 1);
    if (user == NULL) {
        return 27;
    }
    yom_startup_capture(2, kept_argv);
    if (yom_startup_count() != 1 || check_at(0, kept, 4) ||
        yom_live_allocations() != 3) {
        return 28;
    }
    yom_free(user);
    yom_startup_release();
    if (yom_startup_count() != 0 || yom_live_allocations() != 0) {
        return 29;
    }
    yom_check_leaks();
    return 0;
}
"#;
    let (dir, binary) = compile_probe("capture", source, false);
    let run = Command::new(&binary).output().expect("probe runs");
    let _ = fs::remove_dir_all(&dir);
    assert!(
        run.status.success(),
        "startup capture probe failed with {:?}: stdout={} stderr={}",
        run.status.code(),
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(
        run.stdout.is_empty(),
        "capture/release must not write to stdout: {}",
        String::from_utf8_lossy(&run.stdout)
    );
    assert!(
        run.stderr.is_empty(),
        "capture/release must not write to stderr: {}",
        String::from_utf8_lossy(&run.stderr)
    );
}

#[test]
fn startup_capture_observes_real_argv_excluding_program() {
    let source = r#"
#include <stdint.h>
#include <stdio.h>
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
const YomUnit *yom_startup_at(int64_t index);
int64_t yom_startup_length(int64_t index);
int64_t yom_live_allocations(void);
void yom_check_leaks(void);

static int run_probe(int argc, YomUnit **argv) {
    int64_t count;
    int64_t index;
    yom_runtime_init();
    yom_startup_capture(argc, argv);
    count = yom_startup_count();
    printf("count=%lld\n", (long long)count);
    for (index = 0; index < count; index += 1) {
        const YomUnit *unit = yom_startup_at(index);
        int64_t length = yom_startup_length(index);
        int64_t offset;
        if (unit == NULL || length < 0) {
            return 30;
        }
        printf("%lld=%lld:", (long long)index, (long long)length);
        for (offset = 0; offset < length; offset += 1) {
#if defined(_MSC_VER)
            printf("%04x", (unsigned int)unit[offset]);
#else
            printf("%02x", (unsigned int)(unsigned char)unit[offset]);
#endif
        }
        printf("\n");
    }
    yom_startup_release();
    if (yom_startup_count() != 0 || yom_startup_length(0) != -1) {
        return 31;
    }
    if (yom_live_allocations() != 0) {
        return 32;
    }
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
        .args(["", "a b", "雪", "--", "--flag", "a\\"])
        .output()
        .expect("probe runs");
    let _ = fs::remove_dir_all(&dir);
    assert!(
        run.status.success(),
        "real-argv startup probe failed with {:?}: stdout={} stderr={}",
        run.status.code(),
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    let expected: &[u8] = if cfg!(windows) {
        b"count=6\n0=0:\n1=3:006100200062\n2=1:96ea\n3=2:002d002d\n4=6:002d002d0066006c00610067\n5=2:0061005c\n"
    } else {
        b"count=6\n0=0:\n1=3:612062\n2=3:e99baa\n3=2:2d2d\n4=6:2d2d666c6167\n5=2:615c\n"
    };
    assert!(
        run.stdout.as_slice() == expected,
        "snapshot stdout was: {}",
        String::from_utf8_lossy(&run.stdout)
    );
    assert!(
        run.stderr.is_empty(),
        "real-argv probe must not write to stderr: {}",
        String::from_utf8_lossy(&run.stderr)
    );
}
