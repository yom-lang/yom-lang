//! Target selection boundary shared by linking, test execution and the CLI.
//!
//! The descriptors themselves live in `yom-codegen` ([`Target`]); this module
//! is where the driver turns them into decisions: the default target, output
//! naming derived from a target, and the checks that reject an unsupported
//! requested target or a runtime archive built for a different target
//! *before* anything is emitted or linked. There is no target flag or config
//! at the CLI yet — the pipeline keeps selecting [`DEFAULT_TARGET`], which
//! `yom-codegen` derives from the actual compile-time host (ADR-026):
//! Linux x86-64 GNU on that host, Windows x86-64 MSVC on that host. A
//! foreign or unsupported descriptor is rejected by the shared native
//! emission predicate in `yom-codegen`, never by a fallback descriptor, so
//! a matching injected runtime triple alone cannot authorize emission.

use std::path::{Path, PathBuf};

pub use yom_codegen::{CallingConvention, Endianness, ObjectFormat, Target, TargetError};

/// The target used when none is selected: the host target derived by
/// `yom-codegen` from the compiler's own `target_arch`/`target_os`/
/// `target_env` (Linux x86-64 on a Linux GNU host, Windows x86-64 on a
/// Windows MSVC host, per ADR-026).
pub const DEFAULT_TARGET: Target = Target::DEFAULT;

/// Parses an exact target triple into a described [`Target`].
///
/// This is the driver's selection entry point: an unknown triple is an
/// error here, before any emission or linking can happen.
pub fn parse_target(triple: &str) -> Result<Target, TargetError> {
    Target::parse(triple)
}

/// Returns the triple the embedded runtime archive was built for, as
/// reported by `yom-runtime`.
pub fn runtime_build_triple() -> &'static str {
    yom_runtime::target::build_target_triple()
}

/// Parses the embedded runtime archive's build triple into a [`Target`].
pub fn runtime_target() -> Result<Target, TargetError> {
    Target::parse(runtime_build_triple())
}

/// Checks that `runtime_triple` describes the same target as `selected`.
///
/// This is the only runtime-compatibility gate: production linking passes
/// the real [`runtime_build_triple`], and linker tests inject a triple
/// through the same path. An unrecognised runtime triple and a
/// recognised-but-different one are both mismatches.
pub fn check_runtime_matches(selected: Target, runtime_triple: &str) -> Result<(), String> {
    match Target::parse(runtime_triple) {
        Ok(runtime) if runtime == selected => Ok(()),
        Ok(runtime) => Err(format!(
            "runtime archive target mismatch: selected target `{}` but the embedded \
             runtime archive was built for `{runtime}`",
            selected.triple()
        )),
        Err(error) => Err(format!(
            "runtime archive target mismatch: the embedded runtime archive was built \
             for unsupported target `{runtime_triple}` ({error}); selected target is `{}`",
            selected.triple()
        )),
    }
}

/// Checks that native emission for `target` is enabled on this host.
///
/// This delegates to the shared `yom-codegen` predicate, which requires
/// the selected target to be the actual host target (ADR-026): a foreign
/// descriptor (for example Windows x86-64 selected on a Linux host, or
/// the reverse) and every target on an unsupported host are rejected
/// here, before emission and before any linker invocation, even when an
/// injected runtime triple happens to match the foreign selection.
pub fn ensure_native_emission_supported(target: Target) -> Result<(), String> {
    if target.native_emission_supported() {
        Ok(())
    } else {
        Err(format!(
            "target `{}` is described but native emission is not enabled \
             for this host; a foreign or unsupported target requires a \
             matching native host",
            target.triple()
        ))
    }
}

/// Builds the executable file name for `stem` on `target`: the stem plus
/// the target's executable suffix (empty on Linux, `.exe` on Windows).
pub fn executable_file_name(target: Target, stem: &str) -> String {
    format!("{stem}{}", target.executable_suffix())
}

/// Returns the source file stem used for default output naming, falling back
/// to `program` when the source has no usable (UTF-8, non-empty) stem.
fn source_stem(source: &Path) -> &str {
    source
        .file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|stem| !stem.is_empty())
        .unwrap_or("program")
}

/// Returns the default output path for building `source` for `target`:
/// `target/<triple>/debug/<stem><suffix>`.
pub fn default_output_path_for_target(target: Target, source: &Path) -> PathBuf {
    Path::new("target")
        .join(target.triple())
        .join("debug")
        .join(executable_file_name(target, source_stem(source)))
}

/// Returns the default output path for building `source` with the default
/// (host) target: `target/<host-triple>/debug/<stem><suffix>` — on Linux
/// `target/x86_64-unknown-linux-gnu/debug/<stem>` exactly as before target
/// selection existed, and on Windows the same layout under
/// `x86_64-pc-windows-msvc` with an `.exe` suffix.
pub fn default_output_path(source: &Path) -> PathBuf {
    default_output_path_for_target(DEFAULT_TARGET, source)
}
