//! Host-side single-translation-unit probe for the private bounded binary
//! file engine (`yom_os_read_bytes` with an explicit `limit` and
//! `yom_os_write_bytes`; F06-03A).
//!
//! `binary_io_private` compiles `tests/binary_io/probe.c` with `cc -std=c11`
//! on Linux or MSVC `cl.exe /std:c11 /MT` on native Windows. The probe
//! `#include <runtime.c>` from the crate's absolute `src` include directory,
//! so it exercises the exact production static loops and real OS callbacks
//! in one translation unit without linking an archive, replacing symbols,
//! installing global hooks or bypassing the production loops. Scripted
//! callbacks are local per-operation contexts passed through the same
//! production callback structs.
//!
//! The probe runs in an isolated temporary directory and is removed after
//! compilation or execution fails or succeeds. It verifies:
//! - real-file round trips for empty, `00 ff 80`, all 256 byte values and
//!   131073 bytes `i % 256`, shorter overwrite truncation, and removal after
//!   failed reads,
//! - limits 0, 3, 65535, 65536, 65537 at exact fit and one byte over,
//!   `INT64_MAX` with a tiny file, and a negative limit rejected with 4
//!   before path work against a missing path's nonnegative open error,
//! - both the production read and write loops with scripted callbacks for
//!   split progress, error after partial progress, zero progress, interrupted
//!   retries and flush failure, asserting exact bytes/prefixes, call traces,
//!   one close attempt per acquired handle, failure outputs, and allocation
//!   balance per case,
//! - the unchanged text wrapper validation and ownership on the same
//!   engine, while binary payloads skip UTF-8 validation.
//!
//! The existing archive-linked `os_production` tests stay unchanged.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_dir() -> PathBuf {
    let path = std::env::temp_dir().join(format!("yom-runtime-binary-io-{}", std::process::id()));
    let _ = fs::remove_dir_all(&path);
    fs::create_dir_all(&path).expect("temp dir creates");
    path
}

fn compile_failure(dir: &Path, compile: &std::process::Output) -> ! {
    let _ = fs::remove_dir_all(dir);
    panic!(
        "probe compile failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&compile.stdout),
        String::from_utf8_lossy(&compile.stderr)
    );
}

#[test]
fn binary_io_private() {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let include_dir = manifest.join("src");
    assert!(
        include_dir.is_absolute(),
        "runtime.c include directory must be absolute: {}",
        include_dir.display()
    );
    let probe_source = manifest.join("tests").join("binary_io").join("probe.c");
    let dir = temp_dir();
    let binary_name = if cfg!(windows) { "probe.exe" } else { "probe" };
    let binary = dir.join(binary_name);

    let mut command = if cfg!(windows) {
        let mut command = Command::new("cl.exe");
        let object = dir.join("probe.obj");
        command
            .current_dir(&dir)
            .args(["/nologo", "/std:c11", "/O2", "/MT", "/W4"])
            .arg(format!("/I{}", include_dir.display()))
            .arg(format!("/Fe{}", binary.display()))
            .arg(format!("/Fo{}", object.display()))
            .arg(&probe_source)
            .args(["/link", "/INCREMENTAL:NO"]);
        command
    } else {
        let mut command = Command::new("cc");
        command
            .current_dir(&dir)
            .args(["-std=c11", "-O2", "-Wall", "-Wextra"])
            .arg(format!("-I{}", include_dir.display()))
            .arg(&probe_source)
            .arg("-o")
            .arg(&binary);
        command
    };

    let compile = match command.output() {
        Ok(output) => output,
        Err(error) => {
            let _ = fs::remove_dir_all(&dir);
            panic!("probe compiler spawns: {error}");
        }
    };
    if !compile.status.success() {
        compile_failure(&dir, &compile);
    }

    let run = match Command::new(&binary).current_dir(&dir).output() {
        Ok(output) => output,
        Err(error) => {
            let _ = fs::remove_dir_all(&dir);
            panic!("probe runs: {error}");
        }
    };
    let _ = fs::remove_dir_all(&dir);
    assert!(
        run.status.success(),
        "binary-io probe failed with {:?}: stdout={} stderr={}",
        run.status.code(),
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(
        run.stdout.is_empty(),
        "binary-io probe must not write to stdout: {}",
        String::from_utf8_lossy(&run.stdout)
    );
    assert!(
        run.stderr.is_empty(),
        "binary-io probe must not write to stderr: {}",
        String::from_utf8_lossy(&run.stderr)
    );
}
