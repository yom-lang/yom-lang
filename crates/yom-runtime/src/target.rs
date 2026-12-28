//! The target triple this runtime archive was built for.
//!
//! `build.rs` exports Cargo's `TARGET` for this build as
//! `YOM_RUNTIME_TARGET_TRIPLE`, and this module exposes it so the driver can
//! compare the selected target with the archive it is about to link. The
//! runtime deliberately reports only the triple string: target descriptors
//! live in `yom-codegen`, and the driver parses this string through them.
//! An unrecognized triple is therefore a mismatch the driver rejects, never
//! a silently assumed target.

/// The Rust target triple the embedded runtime archive was built for,
/// recorded by `build.rs` from Cargo's `TARGET`.
pub const BUILD_TARGET_TRIPLE: &str = env!("YOM_RUNTIME_TARGET_TRIPLE");

/// Returns the target triple recorded at build time for the embedded
/// runtime archive (for example `x86_64-unknown-linux-gnu` on Linux or
/// `x86_64-pc-windows-msvc` on native Windows MSVC).
pub fn build_target_triple() -> &'static str {
    BUILD_TARGET_TRIPLE
}
