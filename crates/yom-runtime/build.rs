//! Build script: compile the C ABI runtime shim and archive it for embedding.

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=src/runtime.c");
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR is set by cargo"));
    let object = out_dir.join("yom_runtime.o");
    let archive = out_dir.join("libyom_runtime.a");

    let compile = Command::new("cc")
        .args([
            "-std=c11",
            "-O2",
            "-fPIC",
            "-Wall",
            "-Wextra",
            "-c",
            "src/runtime.c",
            "-o",
        ])
        .arg(&object)
        .status()
        .expect("failed to spawn `cc` to compile the Yom runtime");
    assert!(compile.success(), "`cc` failed to compile src/runtime.c");

    let _ = fs::remove_file(&archive);
    let archive_status = Command::new("ar")
        .arg("crs")
        .arg(&archive)
        .arg(&object)
        .status()
        .expect("failed to spawn `ar` to archive the Yom runtime");
    assert!(
        archive_status.success(),
        "`ar` failed to create libyom_runtime.a"
    );
}
