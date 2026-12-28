//! Host-side tests for the Phase 2 C allocator interface (P2.02).
//!
//! The runtime archive is compiled by `build.rs`; these tests materialize it
//! and link a tiny C probe with the system `cc` on Linux, or with MSVC
//! `cl.exe` (`/MT`, matching the runtime archive) on native Windows
//! (ADR-026). Windows probes call `yom_runtime_init()` first.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use yom_runtime::runtime_archive;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "yom-runtime-{label}-{}-{counter}",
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
fn allocator_tracks_sizes_alignment_and_matching_deallocation() {
    let source = r#"
#include <stdint.h>
#include <stddef.h>

void *yom_alloc(uint64_t size, uint64_t align, int64_t line, int64_t column);
void yom_free(void *pointer);
int64_t yom_alloc_count(void);
int64_t yom_free_count(void);
int64_t yom_live_allocations(void);
void yom_runtime_init(void);

int main(void) {
#if defined(_MSC_VER)
    yom_runtime_init();
#endif
    void *a = yom_alloc(16, 8, 1, 1);
    void *b = yom_alloc(0, 64, 1, 1);
    if (a == NULL || b == NULL) return 1;
    if (((uintptr_t)a % 8) != 0) return 2;
    if (((uintptr_t)b % 64) != 0) return 3;
    if (yom_live_allocations() != 2) return 4;
    if (yom_alloc_count() < 2) return 5;
    yom_free(a);
    yom_free(NULL);
    if (yom_live_allocations() != 1) return 6;
    if (yom_free_count() < 1) return 7;
    yom_free(b);
    if (yom_live_allocations() != 0) return 8;
    if (yom_free_count() < 2) return 9;
    return 0;
}
"#;
    let (dir, binary) = compile_probe("alloc", source);
    let run = Command::new(&binary).output().expect("probe runs");
    let _ = fs::remove_dir_all(&dir);
    assert!(
        run.status.success(),
        "allocator probe failed with {:?}: stdout={} stderr={}",
        run.status.code(),
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
}

#[test]
fn oversized_allocation_traps_with_allocation_failed_category_and_location() {
    let source = r#"
#include <stdint.h>

void *yom_alloc(uint64_t size, uint64_t align, int64_t line, int64_t column);
void yom_runtime_init(void);

int main(void) {
#if defined(_MSC_VER)
    yom_runtime_init();
#endif
    (void)yom_alloc(UINT64_MAX - 15, 8, 7, 3);
    return 0;
}
"#;
    let (dir, binary) = compile_probe("alloc-fail", source);
    let run = Command::new(&binary).output().expect("probe runs");
    let _ = fs::remove_dir_all(&dir);
    assert!(!run.status.success(), "overflow allocation must abort");
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(
        stderr.contains("fatal error: allocation failed at line 7, column 3"),
        "stderr was: {stderr}"
    );
}
