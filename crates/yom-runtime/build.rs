//! Build script: compile the C ABI runtime shim and archive it for embedding.
//!
//! Linux GNU builds keep the existing `cc`/`ar` path (`libyom_runtime.a`).
//! The native Windows MSVC build (`x86_64-pc-windows-msvc`, ADR-026) uses
//! `cl.exe`/`lib.exe` from the initialized x64 MSVC developer environment
//! and archives `yom_runtime.lib`. Both sides build for the static CRT
//! (`/MT` on MSVC) so generated programs link one consistent CRT; the
//! MSVC branch keys on Cargo's `TARGET`, matching the archive name
//! `src/lib.rs` embeds for that target.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=src/runtime.c");
    // Report the exact triple this runtime is being built for, so the driver
    // can reject a selected target that does not match the embedded archive
    // before emission or linking. See `src/target.rs`.
    let target_triple = env::var("TARGET").expect("TARGET is set by cargo for build scripts");
    println!("cargo:rustc-env=YOM_RUNTIME_TARGET_TRIPLE={target_triple}");
    println!("cargo:rerun-if-env-changed=TARGET");
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR is set by cargo"));
    if target_triple == "x86_64-pc-windows-msvc" {
        build_windows_msvc(&out_dir);
    } else {
        build_cc_ar(&out_dir);
    }
}

fn build_cc_ar(out_dir: &Path) {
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

fn build_windows_msvc(out_dir: &Path) {
    let object = out_dir.join("yom_runtime.obj");
    let archive = out_dir.join("yom_runtime.lib");
    let object_arg = format!("/Fo{}", object.display());

    let compile = Command::new("cl.exe")
        .args([
            "/nologo",
            "/std:c11",
            "/O2",
            "/MT",
            "/W4",
            "/c",
            "src/runtime.c",
        ])
        .arg(&object_arg)
        .status()
        .expect(
            "failed to spawn `cl.exe` to compile the Yom runtime; \
             initialize the x64 MSVC developer environment first",
        );
    assert!(
        compile.success(),
        "`cl.exe` failed to compile src/runtime.c"
    );

    let _ = fs::remove_file(&archive);
    let archive_arg = format!("/OUT:{}", archive.display());
    let archive_status = Command::new("lib.exe")
        .arg("/nologo")
        .arg(&archive_arg)
        .arg(&object)
        .status()
        .expect(
            "failed to spawn `lib.exe` to archive the Yom runtime; \
             initialize the x64 MSVC developer environment first",
        );
    assert!(
        archive_status.success(),
        "`lib.exe` failed to create yom_runtime.lib"
    );
}
