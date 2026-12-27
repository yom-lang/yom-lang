//! Object materialization and system C linker invocation.

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use yom_codegen::{EntryPoint, Target, emit_object_for_target};
use yom_mir::VerifiedMir;
use yom_source::SourceMap;

use crate::pipeline::{internal_diagnostic, output_alias_diagnostic};
use crate::target::{
    DEFAULT_TARGET, check_runtime_matches, ensure_native_emission_supported, runtime_build_triple,
};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn unique_suffix() -> String {
    let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{}-{counter}", std::process::id())
}

fn codegen_diagnostic(message: impl Into<String>) -> Box<yom_diagnostics::Diagnostic> {
    Box::new(internal_diagnostic(message))
}

/// External inputs to linking: the runtime triple to check against, the C
/// compiler/linker command, and the directory for temporary object/archive
/// files. Production resolves all three from the real environment
/// (`YOM_RUNTIME_TARGET_TRIPLE` via `yom-runtime`, `YOM_CC`/`cc`, and
/// `std::env::temp_dir()`); tests inject isolated values through this one
/// struct instead of mutating process-global environment variables.
struct LinkEnvironment<'a> {
    runtime_triple: &'a str,
    compiler: &'a OsStr,
    temp_dir: PathBuf,
}

impl<'a> LinkEnvironment<'a> {
    fn production(compiler: &'a OsStr) -> Self {
        Self {
            runtime_triple: runtime_build_triple(),
            compiler,
            temp_dir: std::env::temp_dir(),
        }
    }
}

fn compiler_for_link() -> std::ffi::OsString {
    std::env::var_os("YOM_CC").unwrap_or_else(|| std::ffi::OsString::from("cc"))
}

pub(crate) fn link_entry_for_source(
    sources: &SourceMap,
    verified: &VerifiedMir,
    entry: EntryPoint,
    output: &Path,
    source: &Path,
) -> Result<(), Box<yom_diagnostics::Diagnostic>> {
    let compiler = compiler_for_link();
    link_entry_inner(
        sources,
        verified,
        entry,
        output,
        DEFAULT_TARGET,
        Some(source),
        LinkEnvironment::production(&compiler),
    )
}

pub(crate) fn link_entry_for_target(
    sources: &SourceMap,
    verified: &VerifiedMir,
    entry: EntryPoint,
    output: &Path,
    target: Target,
) -> Result<(), Box<yom_diagnostics::Diagnostic>> {
    let compiler = compiler_for_link();
    link_entry_inner(
        sources,
        verified,
        entry,
        output,
        target,
        None,
        LinkEnvironment::production(&compiler),
    )
}

fn link_entry_inner(
    sources: &SourceMap,
    verified: &VerifiedMir,
    entry: EntryPoint,
    output: &Path,
    target: Target,
    source: Option<&Path>,
    environment: LinkEnvironment<'_>,
) -> Result<(), Box<yom_diagnostics::Diagnostic>> {
    ensure_output_is_distinct(source, output)?;
    // Reject an unsupported selection or a mismatched runtime archive before
    // emission and before any output directory, temp file or linker run.
    ensure_native_emission_supported(target).map_err(codegen_diagnostic)?;
    check_runtime_matches(target, environment.runtime_triple).map_err(codegen_diagnostic)?;
    let artifact = emit_object_for_target(verified, entry, sources, target)
        .map_err(|error| error.to_diagnostic())?;
    let suffix = unique_suffix();
    let object_path = environment
        .temp_dir
        .join(format!("yom-{suffix}{}", target.object_suffix()));
    let archive_path = environment.temp_dir.join(format!(
        "yom-runtime-{suffix}{}",
        target.runtime_archive_suffix()
    ));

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

    let link_result = run_linker(
        environment.compiler,
        &object_path,
        &archive_path,
        &temp_output,
    );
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
    use super::{
        LinkEnvironment, link_entry_for_target, link_entry_inner, run_linker, unique_suffix,
    };
    use std::ffi::OsStr;
    use std::fs;
    use std::path::{Path, PathBuf};

    use yom_codegen::{EntryPoint, Target};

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

    #[test]
    fn windows_target_is_rejected_before_linking_without_an_artifact() {
        let dir = std::env::temp_dir().join(format!("yom-linker-target-{}", unique_suffix()));
        fs::create_dir_all(&dir).expect("temp dir creates");
        let source = dir.join("hello.yom");
        let expected = "fn main():\n    print(1)\n";
        fs::write(&source, expected).expect("source writes");
        let analysis = crate::pipeline::analyze_path(&source);
        assert!(
            analysis.diagnostics.is_empty(),
            "{:?}",
            analysis.diagnostics
        );
        let verified = analysis.verified.as_ref().expect("verified MIR");
        let output = dir.join("hello.exe");
        let error = link_entry_for_target(
            &analysis.sources,
            verified,
            EntryPoint::Main,
            &output,
            Target::WindowsX86_64,
        )
        .expect_err("described-but-not-enabled Windows target must be rejected");
        assert!(
            error.message.contains("x86_64-pc-windows-msvc"),
            "{}",
            error.message
        );
        assert!(error.message.contains("not enabled"), "{}", error.message);
        assert!(!output.exists(), "rejected target must produce no artifact");
        assert_eq!(
            fs::read_to_string(&source).expect("source remains"),
            expected
        );
        let _ = fs::remove_dir_all(&dir);
    }

    /// An isolated case with a marker-creating sentinel linker, an injected
    /// link-temp directory, and an output under a missing parent directory.
    /// `YOM_CC`/`TMPDIR` are never mutated: the sentinel and temp dir are
    /// injected through [`LinkEnvironment`], so cases cannot race globals.
    #[cfg(unix)]
    struct SentinelCase {
        dir: PathBuf,
        source: PathBuf,
        source_text: &'static str,
        marker: PathBuf,
        sentinel: PathBuf,
        link_temp: PathBuf,
    }

    #[cfg(unix)]
    impl SentinelCase {
        fn new(label: &str) -> Self {
            let dir = std::env::temp_dir()
                .join(format!("yom-linker-sentinel-{label}-{}", unique_suffix()));
            fs::create_dir_all(&dir).expect("case dir creates");
            let source_text = "fn main():\n    print(1)\n";
            let source = dir.join("hello.yom");
            fs::write(&source, source_text).expect("source writes");
            let marker = dir.join("linker-invoked.marker");
            let sentinel = dir.join("sentinel-linker.sh");
            fs::write(
                &sentinel,
                format!("#!/bin/sh\ntouch '{}'\ntouch \"$2\"\n", marker.display()),
            )
            .expect("sentinel writes");
            fs::set_permissions(
                &sentinel,
                std::os::unix::fs::PermissionsExt::from_mode(0o755),
            )
            .expect("sentinel becomes executable");
            let link_temp = dir.join("link-tmp");
            fs::create_dir_all(&link_temp).expect("link temp dir creates");
            Self {
                dir,
                source,
                source_text,
                marker,
                sentinel,
                link_temp,
            }
        }

        fn output(&self) -> PathBuf {
            self.dir.join("missing-parent").join("hello-bin")
        }

        fn run(&self, target: Target, runtime_triple: &str) -> String {
            let analysis = crate::pipeline::analyze_path(&self.source);
            assert!(
                analysis.diagnostics.is_empty(),
                "{:?}",
                analysis.diagnostics
            );
            let verified = analysis.verified.as_ref().expect("verified MIR");
            let environment = LinkEnvironment {
                runtime_triple,
                compiler: self.sentinel.as_os_str(),
                temp_dir: self.link_temp.clone(),
            };
            let error = link_entry_inner(
                &analysis.sources,
                verified,
                EntryPoint::Main,
                &self.output(),
                target,
                Some(&self.source),
                environment,
            )
            .expect_err("the injected case must be rejected");
            error.message
        }

        fn assert_no_side_effects(&self) {
            assert!(!self.marker.exists(), "the linker must not be invoked");
            assert!(!self.output().exists(), "no artifact may be produced");
            assert!(
                !self.dir.join("missing-parent").exists(),
                "no output parent may be created"
            );
            assert_eq!(
                fs::read_dir(&self.link_temp)
                    .expect("link temp dir lists")
                    .count(),
                0,
                "no temporary object or archive may be written"
            );
            assert_eq!(
                fs::read_to_string(&self.source).expect("source remains"),
                self.source_text,
                "source bytes must be unchanged"
            );
        }

        fn cleanup(&self) {
            fs::remove_dir_all(&self.dir).expect("case dir cleans up");
            assert!(!self.dir.exists(), "case dir is removed");
        }
    }

    #[cfg(unix)]
    #[test]
    fn sentinel_linker_positive_control_creates_marker_and_output() {
        let case = SentinelCase::new("control");
        let output = case.dir.join("linked-bin");
        run_linker(
            case.sentinel.as_os_str(),
            &case.dir.join("object.o"),
            &case.dir.join("runtime.a"),
            &output,
        )
        .expect("sentinel linker succeeds");
        assert!(case.marker.exists(), "the sentinel records invocation");
        assert!(output.is_file(), "the sentinel creates its output");
        case.cleanup();
    }

    #[cfg(unix)]
    #[test]
    fn linux_selection_rejects_a_windows_runtime_before_linking() {
        let case = SentinelCase::new("windows-runtime");
        let message = case.run(Target::LinuxX86_64, "x86_64-pc-windows-msvc");
        assert!(message.contains("mismatch"), "{message}");
        assert!(message.contains("x86_64-unknown-linux-gnu"), "{message}");
        assert!(message.contains("x86_64-pc-windows-msvc"), "{message}");
        case.assert_no_side_effects();
        case.cleanup();
    }

    #[cfg(unix)]
    #[test]
    fn linux_selection_rejects_a_bogus_runtime_before_linking() {
        let case = SentinelCase::new("bogus-runtime");
        let message = case.run(Target::LinuxX86_64, "bogus-runtime-triple");
        assert!(message.contains("bogus-runtime-triple"), "{message}");
        assert!(message.contains("unsupported"), "{message}");
        case.assert_no_side_effects();
        case.cleanup();
    }

    #[cfg(unix)]
    #[test]
    fn windows_selection_is_rejected_before_linking() {
        let case = SentinelCase::new("windows-selection");
        // A matching Windows runtime isolates the emission-support gate.
        let message = case.run(Target::WindowsX86_64, "x86_64-pc-windows-msvc");
        assert!(message.contains("x86_64-pc-windows-msvc"), "{message}");
        assert!(message.contains("not enabled"), "{message}");
        case.assert_no_side_effects();
        case.cleanup();
    }
}
