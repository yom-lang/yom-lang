//! Object materialization and system C linker invocation.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use yom_codegen::{EntryPoint, Target, emit_object_for_target};
use yom_mir::VerifiedMir;
use yom_source::SourceMap;

use crate::pipeline::{internal_diagnostic, output_alias_diagnostic};
use crate::target::{
    check_runtime_matches, ensure_native_emission_supported, runtime_build_triple,
};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn unique_suffix() -> String {
    let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{}-{counter}", std::process::id())
}

fn codegen_diagnostic(message: impl Into<String>) -> Box<yom_diagnostics::Diagnostic> {
    Box::new(internal_diagnostic(message))
}

fn toolchain_diagnostic(message: impl Into<String>) -> Box<yom_diagnostics::Diagnostic> {
    Box::new(yom_diagnostics::Diagnostic::error(
        yom_diagnostics::DiagnosticCode::HOST_LINKER_UNAVAILABLE,
        message,
    ))
}

/// One resolved host C linker program and any captured child environment.
struct LinkerCommand {
    program: OsString,
    environment: Vec<(OsString, OsString)>,
}

impl LinkerCommand {
    fn inherited(program: OsString) -> Self {
        Self {
            program,
            environment: Vec::new(),
        }
    }
}

/// How `link_entry_inner` obtains its host linker.
enum LinkerChoice<'a> {
    Production,
    #[cfg_attr(not(all(test, unix)), allow(dead_code))]
    Provided(&'a LinkerCommand),
}

/// External inputs to linking: the runtime triple to check against, the
/// host linker choice, and the directory for temporary object/archive files.
/// Production resolves the runtime triple and linker from the real
/// environment (`YOM_RUNTIME_TARGET_TRIPLE` via `yom-runtime`, `YOM_CC` or
/// platform discovery, and `std::env::temp_dir()`); tests inject isolated
/// values through this one struct instead of mutating process-global
/// environment variables.
struct LinkEnvironment<'a> {
    runtime_triple: &'a str,
    linker: LinkerChoice<'a>,
    temp_dir: PathBuf,
}

impl<'a> LinkEnvironment<'a> {
    fn production() -> Self {
        Self {
            runtime_triple: runtime_build_triple(),
            linker: LinkerChoice::Production,
            temp_dir: std::env::temp_dir(),
        }
    }
}

/// Resolves the host linker for production use. `YOM_CC` always wins as one
/// exact executable path. Otherwise Windows uses an already-initialized x64
/// MSVC developer environment or discovers the installed Build Tools; Linux
/// keeps the `cc` default.
fn resolve_production_linker(
    target: Target,
) -> Result<LinkerCommand, Box<yom_diagnostics::Diagnostic>> {
    let configured = std::env::var_os("YOM_CC");
    #[cfg(windows)]
    if target == Target::WindowsX86_64 && configured.is_none() {
        let toolchain = crate::msvc::resolve_default_linker()
            .map_err(|error| toolchain_diagnostic(error.to_string()))?;
        return Ok(LinkerCommand {
            program: toolchain.compiler,
            environment: toolchain.environment,
        });
    }
    Ok(LinkerCommand::inherited(default_compiler_for(
        target, configured,
    )))
}

/// Resolves the host link driver for `target`: `YOM_CC` when set (one
/// single executable path, never shell-split — `cl.exe`-compatible on
/// Windows, not raw `link.exe`), otherwise `cl` for a Windows target
/// and `cc` for a Linux target (ADR-026).
fn default_compiler_for(target: Target, cc_env: Option<OsString>) -> OsString {
    match cc_env {
        Some(value) => value,
        None if target == Target::WindowsX86_64 => OsString::from("cl"),
        None => OsString::from("cc"),
    }
}

#[cfg(test)]
pub(crate) fn link_entry_for_target(
    sources: &SourceMap,
    verified: &VerifiedMir,
    entry: EntryPoint,
    output: &Path,
    target: Target,
) -> Result<(), Box<yom_diagnostics::Diagnostic>> {
    link_entry_inner(
        sources,
        verified,
        entry,
        output,
        target,
        &[],
        &[],
        LinkEnvironment::production(),
    )
}

/// Links for `target` with validated native-package inputs
/// (ADR-034): each artifact is re-read and re-verified against its
/// descriptor digest immediately before staging, so a changed or
/// missing artifact fails before any linker invocation.
#[allow(clippy::too_many_arguments)]
pub(crate) fn link_entry_for_target_with_native(
    sources: &SourceMap,
    verified: &VerifiedMir,
    entry: EntryPoint,
    output: &Path,
    target: Target,
    protected_sources: &[PathBuf],
    native_inputs: &[crate::native::NativeLinkInput],
) -> Result<(), Box<yom_diagnostics::Diagnostic>> {
    link_entry_inner(
        sources,
        verified,
        entry,
        output,
        target,
        protected_sources,
        native_inputs,
        LinkEnvironment::production(),
    )
}

/// Collects the unique host system library names declared by every native
/// input in first-occurrence order, defensively validating every name
/// (ADR-035). The descriptor loader already validated them; the linker never
/// trusts a `NativeLinkInput` that bypassed it.
fn collect_system_libraries(
    native_inputs: &[crate::native::NativeLinkInput],
) -> Result<Vec<String>, Box<yom_diagnostics::Diagnostic>> {
    let mut names: Vec<String> = Vec::new();
    for input in native_inputs {
        for name in &input.system_libraries {
            if !crate::native::is_valid_system_library_name(name) {
                return Err(codegen_diagnostic(format!(
                    "native package `{}` declares invalid system library name `{name}`: \
                     field `system_libraries` entries must match ^[A-Za-z][A-Za-z0-9_]*$",
                    input.package
                )));
            }
            if !names.contains(name) {
                names.push(name.clone());
            }
        }
    }
    Ok(names)
}

#[allow(clippy::too_many_arguments)]
fn link_entry_inner(
    sources: &SourceMap,
    verified: &VerifiedMir,
    entry: EntryPoint,
    output: &Path,
    target: Target,
    protected_sources: &[PathBuf],
    native_inputs: &[crate::native::NativeLinkInput],
    environment: LinkEnvironment<'_>,
) -> Result<(), Box<yom_diagnostics::Diagnostic>> {
    ensure_output_is_distinct(protected_sources, output)?;
    // Reject an unsupported selection or a mismatched runtime archive before
    // emission and before any output directory, temp file or linker run.
    ensure_native_emission_supported(target).map_err(codegen_diagnostic)?;
    check_runtime_matches(target, environment.runtime_triple).map_err(codegen_diagnostic)?;
    // ADR-035: validate every declared system library name before emission
    // or any temporary file/linker work, so an invalid input fails with a
    // codegen diagnostic and leaves no temporary files behind.
    let system_libraries = collect_system_libraries(native_inputs)?;
    let resolved_linker;
    let linker = match &environment.linker {
        LinkerChoice::Provided(linker) => *linker,
        LinkerChoice::Production => {
            resolved_linker = resolve_production_linker(target)?;
            &resolved_linker
        }
    };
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
    ensure_output_is_distinct(protected_sources, output)?;
    let temp_output = sibling_temp_output(output, &suffix, target)
        .ok_or_else(|| codegen_diagnostic("output path has no file name"))?;

    // ADR-034: re-read and re-verify every native artifact against
    // its descriptor digest, then stage the exact verified bytes in
    // unique temporary files. A missing or changed artifact fails
    // here, before the linker runs; staged files are cleaned on
    // every exit path below together with object/archive/output.
    let mut staged_natives: Vec<PathBuf> = Vec::new();
    for (index, input) in native_inputs.iter().enumerate() {
        let bytes = match fs::read(&input.path) {
            Ok(bytes) => bytes,
            Err(error) => {
                cleanup(&[&object_path, &archive_path, &temp_output]);
                cleanup_paths(&staged_natives);
                return Err(codegen_diagnostic(format!(
                    "cannot read native artifact for package `{}` at `{}`: {error}",
                    input.package,
                    input.path.display()
                )));
            }
        };
        let actual = crate::native::sha256_hex(&bytes);
        if actual != input.sha256 {
            cleanup(&[&object_path, &archive_path, &temp_output]);
            cleanup_paths(&staged_natives);
            return Err(codegen_diagnostic(format!(
                "native artifact for package `{}` changed since validation: \
                 descriptor sha256 {} does not match current bytes sha256 {actual}",
                input.package, input.sha256
            )));
        }
        if let Some(digest) = &input.plan_digest
            && let Err(error) = crate::native::schema4::marker(&bytes, digest)
        {
            cleanup(&[&object_path, &archive_path, &temp_output]);
            cleanup_paths(&staged_natives);
            return Err(codegen_diagnostic(format!(
                "native package `{}`: {error}",
                input.package
            )));
        }
        let suffix = match input.kind {
            crate::native::NativeArtifactKind::Object => target.object_suffix(),
            crate::native::NativeArtifactKind::Staticlib => target.runtime_archive_suffix(),
        };
        let staged = environment
            .temp_dir
            .join(format!("yom-native-{index}-{}{suffix}", unique_suffix()));
        staged_natives.push(staged.clone());
        if let Err(error) = fs::write(&staged, &bytes) {
            let _ = fs::remove_file(&staged);
            cleanup(&[&object_path, &archive_path, &temp_output]);
            cleanup_paths(&staged_natives);
            return Err(codegen_diagnostic(format!(
                "cannot stage native artifact for package `{}`: {error}",
                input.package
            )));
        }
    }

    let write_object = fs::write(&object_path, &artifact.bytes);
    if let Err(error) = write_object {
        cleanup(&[&object_path, &temp_output]);
        cleanup_paths(&staged_natives);
        return Err(codegen_diagnostic(format!(
            "cannot write temporary object file `{}`: {error}",
            object_path.display()
        )));
    }
    if let Err(error) = fs::write(&archive_path, yom_runtime::runtime_archive()) {
        cleanup(&[&object_path, &archive_path, &temp_output]);
        cleanup_paths(&staged_natives);
        return Err(codegen_diagnostic(format!(
            "cannot write temporary runtime archive `{}`: {error}",
            archive_path.display()
        )));
    }

    let link_result = run_linker(
        target,
        linker,
        &object_path,
        &archive_path,
        &staged_natives,
        &system_libraries,
        &temp_output,
    );
    cleanup(&[&object_path, &archive_path]);
    cleanup_paths(&staged_natives);
    cleanup_linker_artifacts(target, &temp_output);
    if let Err(diagnostic) = link_result {
        cleanup(&[&temp_output]);
        return Err(diagnostic);
    }
    // Check the exact artifact the linker was asked for: a driver that
    // exits 0 without producing it (or producing a directory) must not
    // be treated as a successful build.
    if !temp_output.is_file() {
        cleanup(&[&temp_output]);
        return Err(codegen_diagnostic(format!(
            "linker reported success but did not produce the expected \
             executable `{}`",
            temp_output.display()
        )));
    }
    if let Err(error) = fs::rename(&temp_output, output) {
        cleanup(&[&temp_output]);
        cleanup_linker_artifacts(target, &temp_output);
        return Err(codegen_diagnostic(format!(
            "cannot move linked executable to `{}`: {error}",
            output.display()
        )));
    }
    cleanup_linker_artifacts(target, &temp_output);
    if !output.is_file() {
        return Err(codegen_diagnostic(format!(
            "linker reported success but did not produce the expected \
             executable `{}`",
            output.display()
        )));
    }
    Ok(())
}

/// The sibling temporary the linker writes before the verified rename
/// to the exact `output`: `.<name>.tmp-<suffix>` on Linux, and the same
/// name with the target executable suffix appended on Windows
/// (`.<name>.tmp-<suffix>.exe`), so `cl`/`link` produces a PE image even
/// when the exact output has no extension (ADR-026). The exact output
/// spelling (spaces, extensionless, or `.exe`) is preserved by the
/// rename that follows.
fn sibling_temp_output(output: &Path, suffix: &str, target: Target) -> Option<PathBuf> {
    let file_name = output.file_name()?;
    let mut temp_output_name = OsString::from(".");
    temp_output_name.push(file_name);
    temp_output_name.push(format!(".tmp-{suffix}"));
    temp_output_name.push(target.executable_suffix());
    Some(output.with_file_name(temp_output_name))
}

fn ensure_output_is_distinct(
    protected_sources: &[PathBuf],
    output: &Path,
) -> Result<(), Box<yom_diagnostics::Diagnostic>> {
    for source in protected_sources {
        if let Some(diagnostic) = output_alias_diagnostic(source, output)? {
            return Err(Box::new(diagnostic));
        }
    }
    Ok(())
}

/// Builds the exact argument vector for the host link driver: the
/// preserved `cc -o <output> <object> <archive>` line on Linux, and a
/// `cl.exe`-compatible line on Windows (ADR-026): `/MT` (the static
/// runtime the embedded archive is built with), `/Fe<output>` naming
/// the sibling `.exe` temporary, the object and runtime archive as
/// separate arguments (never shell-joined, so paths with spaces stay
/// single arguments), then `/link` options that disable incremental
/// linking, select a console subsystem, suppress debug/PDB output
/// files, require the x64 machine type, and select
/// `wmainCRTStartup` explicitly (ADR-029) so the wide CRT startup —
/// not the narrow `mainCRTStartup` — calls the generated `wmain`
/// with wide argument units. Staged native artifacts (ADR-034) follow
/// the runtime archive, and declared system libraries (ADR-035) follow
/// them as `<name>.lib` before `/link` on Windows or `-l<name>` on
/// Linux.
fn linker_args(
    target: Target,
    object: &Path,
    archive: &Path,
    native_artifacts: &[PathBuf],
    system_libraries: &[String],
    output: &Path,
) -> Vec<OsString> {
    if target == Target::WindowsX86_64 {
        let mut fe_output = OsString::from("/Fe");
        fe_output.push(output.as_os_str());
        let mut args = vec![
            OsString::from("/MT"),
            OsString::from("/nologo"),
            fe_output,
            object.as_os_str().to_os_string(),
            archive.as_os_str().to_os_string(),
        ];
        // ADR-034: staged verified native artifacts after the
        // runtime archive and before the `/link` options. No search
        // paths, extra flags or environment changes are ever added.
        args.extend(
            native_artifacts
                .iter()
                .map(|path| path.as_os_str().to_os_string()),
        );
        // ADR-035: declared host system libraries follow the staged native
        // artifacts and precede `/link` as `<name>.lib`. No search paths,
        // extra flags or environment changes are ever added.
        args.extend(
            system_libraries
                .iter()
                .map(|name| OsString::from(format!("{name}.lib"))),
        );
        args.extend([
            OsString::from("/link"),
            OsString::from("/INCREMENTAL:NO"),
            OsString::from("/SUBSYSTEM:CONSOLE"),
            OsString::from("/DEBUG:NONE"),
            OsString::from("/MACHINE:X64"),
            OsString::from("/ENTRY:wmainCRTStartup"),
        ]);
        args
    } else {
        let mut args = vec![
            OsString::from("-o"),
            output.as_os_str().to_os_string(),
            object.as_os_str().to_os_string(),
            archive.as_os_str().to_os_string(),
        ];
        args.extend(
            native_artifacts
                .iter()
                .map(|path| path.as_os_str().to_os_string()),
        );
        // ADR-035: declared host system libraries follow the staged native
        // artifacts as `-l<name>`. No search paths, extra flags or
        // environment changes are ever added.
        args.extend(
            system_libraries
                .iter()
                .map(|name| OsString::from(format!("-l{name}"))),
        );
        args
    }
}

fn cleanup_paths(paths: &[PathBuf]) {
    for path in paths {
        let _ = fs::remove_file(path);
    }
}

/// Whether `compiler` names the raw MSVC linker (`link`/`link.exe`, in
/// any directory or case), which cannot accept the `cl` driver options
/// this module passes on Windows.
fn is_raw_linker_compiler(compiler: &OsStr) -> bool {
    Path::new(compiler)
        .file_stem()
        .map(|stem| stem.to_string_lossy().eq_ignore_ascii_case("link"))
        .unwrap_or(false)
}

fn run_linker(
    target: Target,
    linker: &LinkerCommand,
    object: &Path,
    archive: &Path,
    native_artifacts: &[PathBuf],
    system_libraries: &[String],
    output: &Path,
) -> Result<(), Box<yom_diagnostics::Diagnostic>> {
    for name in system_libraries {
        if !crate::native::is_valid_system_library_name(name) {
            return Err(codegen_diagnostic(format!(
                "invalid system library name `{name}`: field `system_libraries` \
                 entries must match ^[A-Za-z][A-Za-z0-9_]*$"
            )));
        }
    }
    let compiler = linker.program.as_os_str();
    if target == Target::WindowsX86_64 && is_raw_linker_compiler(compiler) {
        return Err(toolchain_diagnostic(format!(
            "refusing to use `{}` as the Windows link driver: YOM_CC must \
             name a cl.exe-compatible link driver, not raw link.exe; set \
             YOM_CC to the path of cl.exe (or unset YOM_CC to auto-detect \
             Visual Studio Build Tools)",
            compiler.to_string_lossy()
        )));
    }
    let mut command = Command::new(compiler);
    command.args(linker_args(
        target,
        object,
        archive,
        native_artifacts,
        system_libraries,
        output,
    ));
    for (name, value) in &linker.environment {
        command.env(name, value);
    }
    let result = command.output();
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
            Err(codegen_diagnostic(format!("linking failed: {detail}")))
        }
        Err(error) => {
            let guidance = if target == Target::WindowsX86_64 {
                "install Visual Studio Build Tools with the 'Desktop \
                 development with C++' workload (x64 MSVC tools and Windows \
                 SDK), run yom from an x64 Native Tools Command Prompt, or \
                 set YOM_CC to a cl.exe-compatible compiler"
            } else {
                "install a C compiler/linker such as `cc` or set YOM_CC to a \
                 compatible compiler"
            };
            Err(toolchain_diagnostic(format!(
                "failed to run C linker `{}`: {error}; {guidance}",
                compiler.to_string_lossy()
            )))
        }
    }
}

fn cleanup(paths: &[&PathBuf]) {
    for path in paths {
        let _ = fs::remove_file(path);
    }
}

/// Removes extra files a Windows link may leave beside the sibling
/// temporary (PDB/incremental/export artifacts sharing its stem). On
/// Linux the `cc` line produces no such siblings, so this is a no-op
/// there and the preserved command line stays exactly as before.
fn cleanup_linker_artifacts(target: Target, temp_output: &Path) {
    if target != Target::WindowsX86_64 {
        return;
    }
    for extension in ["pdb", "ilk", "exp", "lib"] {
        let _ = fs::remove_file(temp_output.with_extension(extension));
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use super::{LinkEnvironment, LinkerChoice, link_entry_inner};
    use super::{
        LinkerCommand, collect_system_libraries, default_compiler_for, link_entry_for_target,
        linker_args, run_linker, sibling_temp_output, unique_suffix,
    };
    use crate::native::{NativeArtifactKind, NativeLinkInput};
    use std::ffi::OsString;
    use std::fs;
    use std::path::{Path, PathBuf};

    use yom_codegen::{EntryPoint, Target};

    #[test]
    fn missing_linker_is_reported_as_toolchain_failure_text() {
        let linker = LinkerCommand::inherited(OsString::from("yom-linker-that-does-not-exist"));
        let diagnostic = run_linker(
            Target::LinuxX86_64,
            &linker,
            Path::new("object.o"),
            Path::new("runtime.a"),
            &[],
            &[],
            Path::new("output"),
        )
        .expect_err("missing linker must fail");
        assert_eq!(
            diagnostic.code,
            yom_diagnostics::DiagnosticCode::HOST_LINKER_UNAVAILABLE
        );
        assert!(diagnostic.message.contains("failed to run C linker"));
        assert!(diagnostic.message.contains("YOM_CC"));
    }

    #[test]
    fn missing_windows_linker_is_reported_as_toolchain_failure_text() {
        let linker = LinkerCommand::inherited(OsString::from("yom-cl-that-does-not-exist"));
        let diagnostic = run_linker(
            Target::WindowsX86_64,
            &linker,
            Path::new("object.obj"),
            Path::new("runtime.lib"),
            &[],
            &[],
            Path::new("output.exe"),
        )
        .expect_err("missing `cl` must fail");
        assert_eq!(
            diagnostic.code,
            yom_diagnostics::DiagnosticCode::HOST_LINKER_UNAVAILABLE
        );
        assert!(diagnostic.message.contains("failed to run C linker"));
        assert!(
            diagnostic.message.contains("yom-cl-that-does-not-exist"),
            "{}",
            diagnostic.message
        );
        assert!(diagnostic.message.contains("Visual Studio Build Tools"));
    }

    #[cfg(unix)]
    #[test]
    fn failing_linker_status_includes_output() {
        // `/bin/false` exists on Linux builders/CI and exits nonzero without output.
        let linker = LinkerCommand::inherited(OsString::from("/bin/false"));
        let diagnostic = run_linker(
            Target::LinuxX86_64,
            &linker,
            Path::new("object.o"),
            Path::new("runtime.a"),
            &[],
            &[],
            Path::new("output"),
        )
        .expect_err("failing linker must fail");
        assert_eq!(
            diagnostic.code,
            yom_diagnostics::DiagnosticCode::CODEGEN_ERROR
        );
        assert!(diagnostic.message.contains("linking failed"));
    }

    #[test]
    fn default_compiler_is_cl_on_windows_and_cc_on_linux_unless_yom_cc_set() {
        assert_eq!(
            default_compiler_for(Target::LinuxX86_64, None),
            OsString::from("cc")
        );
        assert_eq!(
            default_compiler_for(Target::WindowsX86_64, None),
            OsString::from("cl")
        );
        // `YOM_CC` is one single executable path, preserved verbatim
        // (including spaces) for either target.
        let custom = OsString::from("C:\\Program Files\\Custom\\cl.exe");
        assert_eq!(
            default_compiler_for(Target::WindowsX86_64, Some(custom.clone())),
            custom
        );
        assert_eq!(
            default_compiler_for(Target::LinuxX86_64, Some(custom.clone())),
            custom
        );
    }

    #[test]
    fn linux_linker_args_are_the_preserved_cc_command() {
        let args = linker_args(
            Target::LinuxX86_64,
            Path::new("dir with spaces/object.o"),
            Path::new("dir with spaces/runtime.a"),
            &[],
            &[],
            Path::new("dir with spaces/hello-bin"),
        );
        assert_eq!(
            args,
            vec![
                OsString::from("-o"),
                OsString::from("dir with spaces/hello-bin"),
                OsString::from("dir with spaces/object.o"),
                OsString::from("dir with spaces/runtime.a"),
            ]
        );
    }

    #[test]
    fn windows_linker_args_use_cl_mt_console_wmain_entry_without_incremental_linking() {
        let output = Path::new("dir with spaces/.hello.tmp-7.exe");
        let args = linker_args(
            Target::WindowsX86_64,
            Path::new("dir with spaces/object.obj"),
            Path::new("dir with spaces/runtime.lib"),
            &[],
            &[],
            output,
        );
        let mut fe_output = OsString::from("/Fe");
        fe_output.push(output.as_os_str());
        assert_eq!(
            args,
            vec![
                OsString::from("/MT"),
                OsString::from("/nologo"),
                fe_output,
                OsString::from("dir with spaces/object.obj"),
                OsString::from("dir with spaces/runtime.lib"),
                OsString::from("/link"),
                OsString::from("/INCREMENTAL:NO"),
                OsString::from("/SUBSYSTEM:CONSOLE"),
                OsString::from("/DEBUG:NONE"),
                OsString::from("/MACHINE:X64"),
                OsString::from("/ENTRY:wmainCRTStartup"),
            ]
        );
    }

    #[test]
    fn linux_linker_args_append_native_artifacts_then_system_libraries() {
        let args = linker_args(
            Target::LinuxX86_64,
            Path::new("obj/object.o"),
            Path::new("obj/runtime.a"),
            &[
                PathBuf::from("tmp/staged-http-demo.a"),
                PathBuf::from("tmp/staged-other.a"),
            ],
            &["ssl".to_owned(), "crypto".to_owned()],
            Path::new("bin/hello"),
        );
        assert_eq!(
            args,
            vec![
                OsString::from("-o"),
                OsString::from("bin/hello"),
                OsString::from("obj/object.o"),
                OsString::from("obj/runtime.a"),
                OsString::from("tmp/staged-http-demo.a"),
                OsString::from("tmp/staged-other.a"),
                OsString::from("-lssl"),
                OsString::from("-lcrypto"),
            ]
        );
    }

    #[test]
    fn windows_linker_args_place_native_artifacts_then_system_libraries_before_link() {
        let output = Path::new("bin/.hello.tmp-7.exe");
        let args = linker_args(
            Target::WindowsX86_64,
            Path::new("obj/object.obj"),
            Path::new("obj/runtime.lib"),
            &[PathBuf::from("tmp/staged-http-demo.lib")],
            &["ws2_32".to_owned(), "advapi32".to_owned()],
            output,
        );
        let mut fe_output = OsString::from("/Fe");
        fe_output.push(output.as_os_str());
        assert_eq!(
            args,
            vec![
                OsString::from("/MT"),
                OsString::from("/nologo"),
                fe_output,
                OsString::from("obj/object.obj"),
                OsString::from("obj/runtime.lib"),
                OsString::from("tmp/staged-http-demo.lib"),
                OsString::from("ws2_32.lib"),
                OsString::from("advapi32.lib"),
                OsString::from("/link"),
                OsString::from("/INCREMENTAL:NO"),
                OsString::from("/SUBSYSTEM:CONSOLE"),
                OsString::from("/DEBUG:NONE"),
                OsString::from("/MACHINE:X64"),
                OsString::from("/ENTRY:wmainCRTStartup"),
            ]
        );
    }

    #[test]
    fn collect_system_libraries_dedupes_across_inputs_in_first_occurrence_order() {
        let input = |package: &str, libraries: &[&str]| NativeLinkInput {
            package: package.to_owned(),
            path: PathBuf::from(format!("{package}/lib.a")),
            sha256: "00".to_owned(),
            kind: NativeArtifactKind::Staticlib,
            plan_digest: None,
            system_libraries: libraries.iter().map(|name| (*name).to_owned()).collect(),
        };
        let inputs = vec![
            input("a", &["ws2_32", "advapi32", "ws2_32"]),
            input("b", &["bcrypt", "advapi32", "userenv"]),
        ];
        assert_eq!(
            collect_system_libraries(&inputs).expect("names are valid"),
            vec!["ws2_32", "advapi32", "bcrypt", "userenv"]
        );
    }

    #[test]
    fn raw_link_exe_is_rejected_as_the_windows_link_driver() {
        for compiler in ["link", "link.exe", "/opt/msvc/LINK.EXE"] {
            let linker = LinkerCommand::inherited(OsString::from(compiler));
            let diagnostic = run_linker(
                Target::WindowsX86_64,
                &linker,
                Path::new("object.obj"),
                Path::new("runtime.lib"),
                &[],
                &[],
                Path::new("output.exe"),
            )
            .expect_err("raw link.exe must be rejected before invocation");
            assert_eq!(
                diagnostic.code,
                yom_diagnostics::DiagnosticCode::HOST_LINKER_UNAVAILABLE
            );
            let message = &diagnostic.message;
            assert!(message.contains("YOM_CC"), "{compiler}: {message}");
            assert!(message.contains("cl.exe"), "{compiler}: {message}");
            assert!(message.contains("link.exe"), "{compiler}: {message}");
        }
    }

    #[test]
    fn sibling_temp_output_is_exe_suffixed_only_on_windows() {
        assert_eq!(
            sibling_temp_output(Path::new("a/b/hello"), "7", Target::LinuxX86_64),
            Some(PathBuf::from("a/b/.hello.tmp-7"))
        );
        assert_eq!(
            sibling_temp_output(Path::new("a/b/hello"), "7", Target::WindowsX86_64),
            Some(PathBuf::from("a/b/.hello.tmp-7.exe"))
        );
        assert_eq!(
            sibling_temp_output(Path::new("a/b/hello.exe"), "7", Target::WindowsX86_64),
            Some(PathBuf::from("a/b/.hello.exe.tmp-7.exe"))
        );
        assert_eq!(
            sibling_temp_output(Path::new(".."), "7", Target::WindowsX86_64),
            None
        );
    }

    #[test]
    fn foreign_target_is_rejected_before_linking_without_an_artifact() {
        // The non-host target: Windows on a Linux host, Linux on a
        // Windows host. Production linking would also see a runtime
        // archive built for this host, but the emission gate must reject
        // the foreign selection here regardless (ADR-026); the sentinel
        // cases below isolate the same gate with a *matching* injected
        // runtime triple.
        #[cfg(windows)]
        let foreign = Target::LinuxX86_64;
        #[cfg(not(windows))]
        let foreign = Target::WindowsX86_64;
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
        let output = dir.join("hello-bin");
        let error = link_entry_for_target(
            &analysis.sources,
            verified,
            EntryPoint::Main,
            &output,
            foreign,
        )
        .expect_err("foreign target must be rejected before linking");
        assert!(
            error.message.contains(foreign.triple()),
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
            Self::with_script(label, None)
        }

        fn with_script(label: &str, script: Option<String>) -> Self {
            let dir = std::env::temp_dir()
                .join(format!("yom-linker-sentinel-{label}-{}", unique_suffix()));
            fs::create_dir_all(&dir).expect("case dir creates");
            let source_text = "fn main():\n    print(1)\n";
            let source = dir.join("hello.yom");
            fs::write(&source, source_text).expect("source writes");
            let marker = dir.join("linker-invoked.marker");
            let sentinel = dir.join("sentinel-linker.sh");
            let script = script
                .unwrap_or_else(|| "#!/bin/sh\ntouch '{marker}'\ntouch \"$2\"\n".to_owned())
                .replace("{marker}", &marker.display().to_string());
            fs::write(&sentinel, script).expect("sentinel writes");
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
            let linker = LinkerCommand::inherited(self.sentinel.as_os_str().to_os_string());
            let environment = LinkEnvironment {
                runtime_triple,
                linker: LinkerChoice::Provided(&linker),
                temp_dir: self.link_temp.clone(),
            };
            let error = link_entry_inner(
                &analysis.sources,
                verified,
                EntryPoint::Main,
                &self.output(),
                target,
                std::slice::from_ref(&self.source),
                &[],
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
    fn output_aliasing_a_protected_native_input_is_refused_before_linking() {
        // ADR-034/YC-01 #5: an output that aliases a protected
        // native input is refused with E0104 before the linker runs;
        // the sentinel is never invoked and the protected bytes are
        // unchanged.
        let case = SentinelCase::new("protected-native");
        let analysis = crate::pipeline::analyze_path(&case.source);
        assert!(
            analysis.diagnostics.is_empty(),
            "{:?}",
            analysis.diagnostics
        );
        let verified = analysis.verified.as_ref().expect("verified MIR");
        let protected = case.dir.join("bytecount.native-artifact");
        let protected_bytes = b"protected native artifact bytes";
        fs::write(&protected, protected_bytes).expect("protected file writes");
        let linker = LinkerCommand::inherited(case.sentinel.as_os_str().to_os_string());
        let environment = LinkEnvironment {
            runtime_triple: "x86_64-unknown-linux-gnu",
            linker: LinkerChoice::Provided(&linker),
            temp_dir: case.link_temp.clone(),
        };
        let output = protected.clone();
        let error = link_entry_inner(
            &analysis.sources,
            verified,
            EntryPoint::Main,
            &output,
            Target::LinuxX86_64,
            std::slice::from_ref(&protected),
            &[],
            environment,
        )
        .expect_err("aliased protected output must be refused");
        assert_eq!(
            error.code,
            yom_diagnostics::DiagnosticCode::OUTPUT_ALIASES_SOURCE
        );
        assert_eq!(error.code.as_str(), "E0104");
        assert!(
            !case.marker.exists(),
            "the sentinel linker must not be invoked"
        );
        assert_eq!(
            fs::read(&protected).expect("protected file remains"),
            protected_bytes,
            "protected bytes must be unchanged"
        );
        assert_eq!(
            fs::read_dir(&case.link_temp)
                .expect("link temp dir lists")
                .count(),
            0,
            "no temporary object or archive may be written"
        );
        case.cleanup();
    }

    #[cfg(unix)]
    #[test]
    fn invalid_system_library_name_is_rejected_with_codegen_diagnostic_before_linking() {
        let case = SentinelCase::new("invalid-system-library");
        let analysis = crate::pipeline::analyze_path(&case.source);
        assert!(
            analysis.diagnostics.is_empty(),
            "{:?}",
            analysis.diagnostics
        );
        let verified = analysis.verified.as_ref().expect("verified MIR");
        let artifact = case.dir.join("native-artifact.a");
        let bytes = b"native artifact bytes";
        fs::write(&artifact, bytes).expect("artifact writes");
        let input = NativeLinkInput {
            package: "http_demo".to_owned(),
            path: artifact,
            sha256: crate::native::sha256_hex(bytes),
            kind: NativeArtifactKind::Staticlib,
            plan_digest: None,
            system_libraries: vec!["-lssl".to_owned()],
        };
        let linker = LinkerCommand::inherited(case.sentinel.as_os_str().to_os_string());
        let environment = LinkEnvironment {
            runtime_triple: "x86_64-unknown-linux-gnu",
            linker: LinkerChoice::Provided(&linker),
            temp_dir: case.link_temp.clone(),
        };
        let error = link_entry_inner(
            &analysis.sources,
            verified,
            EntryPoint::Main,
            &case.output(),
            Target::LinuxX86_64,
            std::slice::from_ref(&case.source),
            std::slice::from_ref(&input),
            environment,
        )
        .expect_err("invalid system library name must be rejected");
        assert_eq!(error.code, yom_diagnostics::DiagnosticCode::CODEGEN_ERROR);
        assert!(
            error.message.contains("system_libraries"),
            "{}",
            error.message
        );
        assert!(error.message.contains("-lssl"), "{}", error.message);
        case.assert_no_side_effects();
        case.cleanup();
    }

    #[cfg(unix)]
    #[test]
    fn sentinel_linker_positive_control_creates_marker_and_output() {
        let case = SentinelCase::new("control");
        let output = case.dir.join("linked-bin");
        let linker = LinkerCommand::inherited(case.sentinel.as_os_str().to_os_string());
        run_linker(
            Target::LinuxX86_64,
            &linker,
            &case.dir.join("object.o"),
            &case.dir.join("runtime.a"),
            &[],
            &[],
            &output,
        )
        .expect("sentinel linker succeeds");
        assert!(case.marker.exists(), "the sentinel records invocation");
        assert!(output.is_file(), "the sentinel creates its output");
        case.cleanup();
    }

    #[cfg(unix)]
    #[test]
    fn linker_success_without_the_exact_artifact_is_an_error_and_cleans_up() {
        // The sentinel records invocation and exits 0 but never creates
        // the requested sibling temporary: the build must fail rather
        // than rename a missing artifact, and must leave no temp files.
        let case = SentinelCase::with_script(
            "no-output",
            Some("#!/bin/sh\ntouch '{marker}'\nexit 0\n".to_owned()),
        );
        let message = case.run(Target::LinuxX86_64, "x86_64-unknown-linux-gnu");
        assert!(message.contains("did not produce"), "{message}");
        assert!(message.contains(".hello-bin.tmp-"), "{message}");
        assert!(case.marker.exists(), "the sentinel was invoked");
        assert!(!case.output().exists(), "no artifact may be produced");
        assert_eq!(
            fs::read_dir(&case.link_temp)
                .expect("link temp dir lists")
                .count(),
            0,
            "temporary object and archive must be cleaned up"
        );
        let leftovers: Vec<_> = fs::read_dir(case.dir.join("missing-parent"))
            .expect("output parent lists")
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp-"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "no sibling temp may remain: {leftovers:?}"
        );
        assert_eq!(
            fs::read_to_string(&case.source).expect("source remains"),
            case.source_text,
            "source bytes must be unchanged"
        );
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
