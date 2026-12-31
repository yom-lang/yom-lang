//! Host-side C probes for the ADR-041 iteration writeback helper.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use yom_runtime::runtime_archive;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn compile_probe(label: &str, source: &str) -> (PathBuf, PathBuf) {
    let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "yom-runtime-iter-{label}-{}-{counter}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).expect("temp dir creates");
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
fn array_write_back_bounds_check_prevents_out_of_range_writes() {
    let source = r#"
#include <stdint.h>

void yom_array_write_back(void *array, int64_t length, int64_t slot_index,
                          const void *value, uint64_t elem_size,
                          const uint8_t *elem_desc, uint32_t elem_desc_len);

void yom_runtime_init(void);

int main(void) {
#if defined(_MSC_VER)
    yom_runtime_init();
#endif
    int64_t values[2] = {10, 20};
    int64_t update = 99;

    /* Valid boundary: the last slot. */
    yom_array_write_back(values, 2, 1, &update, sizeof(int64_t), 0, 0);
    if (values[0] != 10 || values[1] != 99) return 1;

    /* Out-of-range slots and negative lengths must leave every slot intact. */
    int64_t candidate = 777;
    yom_array_write_back(values, 2, 2, &candidate, sizeof(int64_t), 0, 0);
    yom_array_write_back(values, 2, 3, &candidate, sizeof(int64_t), 0, 0);
    yom_array_write_back(values, 2, -1, &candidate, sizeof(int64_t), 0, 0);
    yom_array_write_back(values, 2, (int64_t)0x7fffffffffffffffLL,
                         &candidate, sizeof(int64_t), 0, 0);
    yom_array_write_back(values, -1, 0, &candidate, sizeof(int64_t), 0, 0);
    yom_array_write_back(0, 2, 0, &candidate, sizeof(int64_t), 0, 0);
    if (values[0] != 10 || values[1] != 99) return 2;

    /* Valid boundary: the first slot. */
    int64_t first = 42;
    yom_array_write_back(values, 2, 0, &first, sizeof(int64_t), 0, 0);
    if (values[0] != 42 || values[1] != 99) return 3;
    return 0;
}
"#;
    let (dir, binary) = compile_probe("array-write-back", source);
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
