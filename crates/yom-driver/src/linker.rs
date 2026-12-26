//! Object materialization and system C linker invocation.

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use yom_codegen::{EntryPoint, emit_object};
use yom_mir::VerifiedMir;
use yom_source::SourceMap;

use crate::pipeline::{internal_diagnostic, output_alias_diagnostic};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn unique_suffix() -> String {
    let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{}-{counter}", std::process::id())
}

fn codegen_diagnostic(message: impl Into<String>) -> Box<yom_diagnostics::Diagnostic> {
    Box::new(internal_diagnostic(message))
}

pub(crate) fn link_entry(
    sources: &SourceMap,
    verified: &VerifiedMir,
    entry: EntryPoint,
    output: &Path,
) -> Result<(), Box<yom_diagnostics::Diagnostic>> {
    link_entry_inner(sources, verified, entry, output, None)
}

pub(crate) fn link_entry_for_source(
    sources: &SourceMap,
    verified: &VerifiedMir,
    entry: EntryPoint,
    output: &Path,
    source: &Path,
) -> Result<(), Box<yom_diagnostics::Diagnostic>> {
    link_entry_inner(sources, verified, entry, output, Some(source))
}

fn link_entry_inner(
    sources: &SourceMap,
    verified: &VerifiedMir,
    entry: EntryPoint,
    output: &Path,
    source: Option<&Path>,
) -> Result<(), Box<yom_diagnostics::Diagnostic>> {
    ensure_output_is_distinct(source, output)?;
    let artifact = emit_object(verified, entry, sources).map_err(|error| error.to_diagnostic())?;
    let suffix = unique_suffix();
    let temp_dir = std::env::temp_dir();
    let object_path = temp_dir.join(format!("yom-{suffix}.o"));
    let archive_path = temp_dir.join(format!("yom-runtime-{suffix}.a"));

    if let Some(parent) = output.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|error| {
            codegen_diagnostic(format!(
                "cannot create output directory `{}`: {error}",
                parent.display()
            ))
        })?;
    }
    // Re-check after directory creation: a path containing `..` or symlinks
    // can resolve to the source only once its missing parent exists.
    ensure_output_is_distinct(source, output)?;
    let file_name = output
        .file_name()
        .ok_or_else(|| codegen_diagnostic("output path has no file name"))?;
    let mut temp_output_name = std::ffi::OsString::from(".");
    temp_output_name.push(file_name);
    temp_output_name.push(format!(".tmp-{suffix}"));
    let temp_output = output.with_file_name(temp_output_name);

    let write_object = fs::write(&object_path, &artifact.bytes);
    if let Err(error) = write_object {
        cleanup(&[&object_path, &temp_output]);
        return Err(codegen_diagnostic(format!(
            "cannot write temporary object file `{}`: {error}",
            object_path.display()
        )));
    }
    if let Err(error) = fs::write(&archive_path, yom_runtime::runtime_archive()) {
        cleanup(&[&object_path, &archive_path, &temp_output]);
        return Err(codegen_diagnostic(format!(
            "cannot write temporary runtime archive `{}`: {error}",
            archive_path.display()
        )));
    }

    let compiler = std::env::var_os("YOM_CC").unwrap_or_else(|| std::ffi::OsString::from("cc"));
    let link_result = run_linker(&compiler, &object_path, &archive_path, &temp_output);
    cleanup(&[&object_path, &archive_path]);
    if let Err(message) = link_result {
        cleanup(&[&temp_output]);
        return Err(codegen_diagnostic(message));
    }
    if let Err(error) = fs::rename(&temp_output, output) {
        cleanup(&[&temp_output]);
        return Err(codegen_diagnostic(format!(
            "cannot move linked executable to `{}`: {error}",
            output.display()
        )));
    }
    Ok(())
}

fn ensure_output_is_distinct(
    source: Option<&Path>,
    output: &Path,
) -> Result<(), Box<yom_diagnostics::Diagnostic>> {
    if let Some(source) = source
        && let Some(diagnostic) = output_alias_diagnostic(source, output)
    {
        return Err(Box::new(diagnostic));
    }
    Ok(())
}

fn run_linker(
    compiler: &OsStr,
    object: &Path,
    archive: &Path,
    output: &Path,
) -> Result<(), String> {
    let result = Command::new(compiler)
        .arg("-o")
        .arg(output)
        .arg(object)
        .arg(archive)
        .output();
    match result {
        Ok(result) if result.status.success() => Ok(()),
        Ok(result) => {
            let stderr = String::from_utf8_lossy(&result.stderr);
            let stdout = String::from_utf8_lossy(&result.stdout);
            let detail = if !stderr.trim().is_empty() {
                stderr.trim().to_owned()
            } else if !stdout.trim().is_empty() {
                stdout.trim().to_owned()
            } else {
                format!("linker exited with status {}", result.status)
            };
            Err(format!("linking failed: {detail}"))
        }
        Err(error) => Err(format!(
            "failed to run C linker `{}`: {error}",
            compiler.to_string_lossy()
        )),
    }
}

fn cleanup(paths: &[&PathBuf]) {
    for path in paths {
        let _ = fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    use super::run_linker;
    use std::ffi::OsStr;
    use std::path::Path;

    #[test]
    fn missing_linker_is_reported_as_internal_failure_text() {
        let result = run_linker(
            OsStr::new("yom-linker-that-does-not-exist"),
            Path::new("object.o"),
            Path::new("runtime.a"),
            Path::new("output"),
        );
        let message = result.expect_err("missing linker must fail");
        assert!(message.contains("failed to run C linker"));
    }

    #[test]
    fn failing_linker_status_includes_output() {
        // `/bin/false` exists on Linux builders/CI and exits nonzero without output.
        let result = run_linker(
            OsStr::new("/bin/false"),
            Path::new("object.o"),
            Path::new("runtime.a"),
            Path::new("output"),
        );
        let message = result.expect_err("failing linker must fail");
        assert!(message.contains("linking failed"));
    }
}
