//! Host-side C probe tests for Phase 2 runtime string, buffer and leak helpers.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use yom_runtime::runtime_archive;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "yom-runtime-p2-{label}-{}-{counter}",
        std::process::id()
    ));
    fs::create_dir_all(&path).expect("temp dir creates");
    path
}

fn compile_probe(label: &str, source: &str) -> (PathBuf, PathBuf) {
    let dir = temp_dir(label);
    let c_file = dir.join("probe.c");
    let archive = dir.join("libyom_runtime.a");
    let binary = dir.join("probe");
    fs::write(&c_file, source).expect("C source writes");
    fs::write(&archive, runtime_archive()).expect("archive writes");
    let output = Command::new("cc")
        .arg("-std=c11")
        .arg(&c_file)
        .arg(&archive)
        .arg("-o")
        .arg(&binary)
        .output()
        .expect("cc spawns");
    assert!(
        output.status.success(),
        "cc failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    (dir, binary)
}

#[test]
fn enum_descriptor_clone_drop_only_active_variant() {
    // Hand-built kind-5 descriptor (P3.06, ADR-012): header size=16
    // align=8 kind=5 a=variant_count=2 b=0; variant 0 (discriminant 5)
    // has one string child at offset 8, variant 1 (discriminant 3) is a
    // unit variant with no children.
    let source = r#"
#include <stdint.h>
#include <string.h>

void *yom_alloc(uint64_t size, uint64_t align, int64_t line, int64_t column);
char *yom_string_new(const char *data, uint64_t len, int64_t line, int64_t column);
void yom_drop_value(void *payload, const uint8_t *descriptor);
void *yom_clone_value(const void *payload, const uint8_t *descriptor,
                      int64_t line, int64_t column);
int64_t yom_live_allocations(void);
void yom_check_leaks(void);

static const unsigned char descriptor[] = {
    16, 0, 0, 0, 8, 0, 5, 0, 2, 0, 0, 0, 0, 0, 0, 0,
    5, 0, 0, 0, 1, 0, 0, 0, 8, 0, 0, 0, 16, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    3, 0, 0, 0, 0, 0, 0, 0,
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

int main(void) {
    /* Active string variant: clone deep-copies the string, drop frees
       the enum allocation and the active string only. */
    unsigned char *payload = (unsigned char *)yom_alloc(16, 8, 1, 1);
    store_u32(payload, 5);
    store_ptr(payload + 8, yom_string_new("hi", 2, 1, 1));
    if (yom_live_allocations() != 2) return 1;

    unsigned char *copy = (unsigned char *)yom_clone_value(payload, descriptor, 1, 1);
    if (copy == NULL || copy == payload) return 2;
    if (load_ptr(copy) == NULL) return 3;
    uint32_t tag = 0;
    memcpy(&tag, copy, sizeof(tag));
    if (tag != 5) return 4;
    char *original = (char *)load_ptr(payload + 8);
    char *cloned = (char *)load_ptr(copy + 8);
    if (cloned == original || strcmp(cloned, "hi") != 0) return 5;
    if (yom_live_allocations() != 4) return 6;

    yom_drop_value(payload, descriptor);
    if (yom_live_allocations() != 2) return 7;
    if (strcmp(cloned, "hi") != 0) return 8;
    yom_drop_value(copy, descriptor);
    if (yom_live_allocations() != 0) return 9;

    /* Unit variant: the inactive payload slot is never inspected, even
       when it holds a non-pointer bit pattern. */
    unsigned char *unit = (unsigned char *)yom_alloc(16, 8, 1, 1);
    store_u32(unit, 3);
    store_ptr(unit + 8, (void *)(uintptr_t)0xDEAD);
    unsigned char *unit_copy =
        (unsigned char *)yom_clone_value(unit, descriptor, 1, 1);
    if (unit_copy == NULL || unit_copy == unit) return 10;
    yom_drop_value(unit_copy, descriptor);
    yom_drop_value(unit, descriptor);
    if (yom_live_allocations() != 0) return 11;
    yom_check_leaks();
    return 0;
}
"#;
    let (dir, binary) = compile_probe("enum-kind5", source);
    let run = Command::new(&binary).output().expect("probe runs");
    let _ = fs::remove_dir_all(&dir);
    assert!(
        run.status.success(),
        "probe failed with {:?}: stdout={} stderr={}",
        run.status.code(),
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
}

#[test]
fn string_and_buffer_helpers_balance_allocations() {
    let source = r#"
#include <stdint.h>
#include <string.h>

char *yom_string_new(const char *data, uint64_t len, int64_t line, int64_t column);
void yom_string_drop(char *string);
char *yom_string_clone(const char *string, int64_t line, int64_t column);
char *yom_string_concat(const char *left, const char *right, int64_t line, int64_t column);
int64_t yom_string_len(const char *string);
void *yom_buffer_new(int64_t line, int64_t column);
void yom_buffer_push(void *buffer, uint64_t value, int64_t line, int64_t column);
uint64_t yom_buffer_len(const void *buffer);
uint64_t yom_buffer_get(const void *buffer, int64_t index, int64_t line, int64_t column);
void yom_buffer_drop(void *buffer);
void *yom_buffer_clone(const void *buffer, int64_t line, int64_t column);
int64_t yom_alloc_count(void);
int64_t yom_free_count(void);
int64_t yom_live_allocations(void);
void yom_check_leaks(void);

int main(void) {
    char *a = yom_string_new("hello", 5, 1, 1);
    if (a == NULL || yom_string_len(a) != 5) return 1;
    char *b = yom_string_clone(a, 1, 1);
    char *c = yom_string_concat(a, b, 1, 1);
    if (strcmp(c, "hellohello") != 0) return 2;
    if (yom_live_allocations() != 3) return 3;

    void *buf = yom_buffer_new(1, 1);
    for (uint64_t i = 0; i < 20; i += 1) {
        yom_buffer_push(buf, i, 1, 1);
    }
    if (yom_buffer_len(buf) != 20) return 4;
    if (yom_buffer_get(buf, 0, 1, 1) != 0) return 5;
    if (yom_buffer_get(buf, 19, 1, 1) != 19) return 6;
    void *copy = yom_buffer_clone(buf, 1, 1);
    yom_buffer_push(copy, 65, 1, 1);
    if (yom_buffer_len(buf) != 20 || yom_buffer_len(copy) != 21) return 7;
    if (yom_buffer_get(copy, 20, 1, 1) != 65) return 8;

    yom_buffer_drop(copy);
    yom_buffer_drop(buf);
    yom_string_drop(c);
    yom_string_drop(b);
    yom_string_drop(a);
    if (yom_live_allocations() != 0) return 9;
    if (yom_alloc_count() != yom_free_count()) return 10;
    if (yom_alloc_count() == 0) return 11;
    yom_check_leaks();
    return 0;
}
"#;
    let (dir, binary) = compile_probe("strings-buffers", source);
    let run = Command::new(&binary).output().expect("probe runs");
    let _ = fs::remove_dir_all(&dir);
    assert!(
        run.status.success(),
        "probe failed with {:?}: stdout={} stderr={}",
        run.status.code(),
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
}

#[test]
fn buffer_get_out_of_bounds_traps_with_location() {
    let source = r#"
#include <stdint.h>

void *yom_buffer_new(int64_t line, int64_t column);
void yom_buffer_push(void *buffer, uint64_t value, int64_t line, int64_t column);
uint64_t yom_buffer_get(const void *buffer, int64_t index, int64_t line, int64_t column);

int main(void) {
    void *buf = yom_buffer_new(1, 1);
    yom_buffer_push(buf, 7, 1, 1);
    (void)yom_buffer_get(buf, 1, 4, 9);
    return 0;
}
"#;
    let (dir, binary) = compile_probe("buffer-bounds", source);
    let run = Command::new(&binary).output().expect("probe runs");
    let _ = fs::remove_dir_all(&dir);
    assert!(!run.status.success());
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(
        stderr.contains("fatal error: index out of bounds at line 4, column 9"),
        "stderr was: {stderr}"
    );
}

#[test]
fn buffer_capacity_overflow_traps_as_allocation_failure() {
    let source = r#"
#include <stdint.h>

void *yom_buffer_new(int64_t line, int64_t column);
void yom_buffer_reserve(void *buffer, uint64_t needed, int64_t line, int64_t column);

int main(void) {
    void *buf = yom_buffer_new(1, 1);
    yom_buffer_reserve(buf, UINT64_MAX, 6, 2);
    return 0;
}
"#;
    let (dir, binary) = compile_probe("buffer-overflow", source);
    let run = Command::new(&binary).output().expect("probe runs");
    let _ = fs::remove_dir_all(&dir);
    assert!(!run.status.success());
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(
        stderr.contains("fatal error: allocation failed at line 6, column 2"),
        "stderr was: {stderr}"
    );
}

#[test]
fn check_leaks_aborts_on_live_allocations() {
    let source = r#"
#include <stdint.h>

void *yom_alloc(uint64_t size, uint64_t align, int64_t line, int64_t column);
void yom_check_leaks(void);

int main(void) {
    (void)yom_alloc(8, 8, 1, 1);
    yom_check_leaks();
    return 0;
}
"#;
    let (dir, binary) = compile_probe("check-leaks", source);
    let run = Command::new(&binary).output().expect("probe runs");
    let _ = fs::remove_dir_all(&dir);
    assert!(!run.status.success());
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(
        stderr.contains("fatal error: memory leak: 1 allocation(s) still live"),
        "stderr was: {stderr}"
    );
}
