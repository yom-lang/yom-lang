//! Windows x64 MSVC toolchain discovery and developer-environment capture.
//!
//! When `YOM_CC` is not set, the Windows linker driver locates an installed
//! Visual Studio or Build Tools instance through `vswhere.exe`, runs its
//! `vcvars64.bat` setup script, captures the resulting x64 environment, and
//! invokes `cl.exe` by absolute path. An already-initialized x64 developer
//! environment is used directly to avoid the setup-script overhead.

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::path::{Path, PathBuf};

#[cfg(windows)]
use std::process::Command;
#[cfg(windows)]
use std::sync::OnceLock;

#[cfg(windows)]
const VC_TOOLS_COMPONENT: &str = "Microsoft.VisualStudio.Component.VC.Tools.x86.x64";
const INSTALL_GUIDANCE: &str = "install Visual Studio Build Tools with the \
    'Desktop development with C++' workload (x64 MSVC tools and Windows SDK), \
    or run yom from an x64 Native Tools Command Prompt, or set YOM_CC to a \
    cl.exe-compatible compiler";

/// Resolved Windows linker command and any captured developer environment.
#[cfg(windows)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MsvcToolchain {
    pub(crate) compiler: OsString,
    pub(crate) environment: Vec<(OsString, OsString)>,
}

/// User-facing failure to find or initialize the x64 MSVC toolchain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MsvcDiscoveryError(String);

impl MsvcDiscoveryError {
    fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for MsvcDiscoveryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// Resolves the default Windows x64 linker.
///
/// An already-initialized x64 developer environment is used as-is. Otherwise
/// discovery is attempted once per process and the result (including the
/// actionable failure) is cached for repeated links in `yom test`.
#[cfg(windows)]
pub(crate) fn resolve_default_linker() -> Result<MsvcToolchain, MsvcDiscoveryError> {
    if inherited_environment_is_initialized() {
        return Ok(MsvcToolchain {
            compiler: OsString::from("cl"),
            environment: Vec::new(),
        });
    }
    static RESOLVED: OnceLock<Result<MsvcToolchain, MsvcDiscoveryError>> = OnceLock::new();
    RESOLVED.get_or_init(discover_msvc_toolchain).clone()
}

/// Whether the current process already has an initialized x64 MSVC
/// environment (`cl.exe` on `PATH`, `INCLUDE`, `LIB` and an x64 target).
#[cfg(windows)]
fn inherited_environment_is_initialized() -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    let Some(include) = std::env::var_os("INCLUDE") else {
        return false;
    };
    let Some(lib) = std::env::var_os("LIB") else {
        return false;
    };
    if include.is_empty() || lib.is_empty() {
        return false;
    }
    let x64_environment = ["VSCMD_ARG_TGT_ARCH", "Platform"].iter().any(|name| {
        std::env::var_os(name)
            .map(|value| value.to_string_lossy().eq_ignore_ascii_case("x64"))
            .unwrap_or(false)
    });
    x64_environment && find_executable_in_path(&path, "cl.exe").is_some()
}

/// Finds the default x64 MSVC toolchain and captures its environment.
#[cfg(windows)]
fn discover_msvc_toolchain() -> Result<MsvcToolchain, MsvcDiscoveryError> {
    let vswhere = locate_vswhere()?;
    let output = Command::new(&vswhere)
        .args([
            "-latest",
            "-products",
            "*",
            "-requires",
            VC_TOOLS_COMPONENT,
            "-property",
            "installationPath",
            "-utf8",
        ])
        .output()
        .map_err(|error| {
            MsvcDiscoveryError::new(format!(
                "cannot discover the x64 MSVC toolchain: failed to run `{}`: \
                 {error}; {INSTALL_GUIDANCE}",
                vswhere.display()
            ))
        })?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr);
        let detail = detail.trim();
        let suffix = if detail.is_empty() {
            String::new()
        } else {
            format!(": {detail}")
        };
        return Err(MsvcDiscoveryError::new(format!(
            "cannot discover the x64 MSVC toolchain: `{}` exited with status \
             {}{suffix}; {INSTALL_GUIDANCE}",
            vswhere.display(),
            output.status
        )));
    }
    let installation = parse_vswhere_installation(&output.stdout).ok_or_else(|| {
        MsvcDiscoveryError::new(format!(
            "cannot find an x64 MSVC toolchain: no Visual Studio installation \
             with C++ x64 tools was found by `{}`; {INSTALL_GUIDANCE}",
            vswhere.display()
        ))
    })?;
    let vcvars = installation
        .join("VC")
        .join("Auxiliary")
        .join("Build")
        .join("vcvars64.bat");
    if !vcvars.is_file() {
        return Err(MsvcDiscoveryError::new(format!(
            "cannot initialize the x64 MSVC toolchain: `{}` was not found; \
             {INSTALL_GUIDANCE}",
            vcvars.display()
        )));
    }
    capture_msvc_environment(&vcvars)
}

#[cfg(windows)]
fn locate_vswhere() -> Result<PathBuf, MsvcDiscoveryError> {
    let mut candidates = Vec::new();
    for variable in ["ProgramFiles(x86)", "ProgramFiles", "ProgramW6432"] {
        let Some(root) = std::env::var_os(variable) else {
            continue;
        };
        let candidate = PathBuf::from(root)
            .join("Microsoft Visual Studio")
            .join("Installer")
            .join("vswhere.exe");
        if !candidates.contains(&candidate) {
            candidates.push(candidate);
        }
    }
    candidates
        .into_iter()
        .find(|path| path.is_file())
        .ok_or_else(|| {
            MsvcDiscoveryError::new(format!(
                "cannot find the x64 MSVC toolchain: `vswhere.exe` was not found; \
             {INSTALL_GUIDANCE}"
            ))
        })
}

fn parse_vswhere_installation(stdout: &[u8]) -> Option<PathBuf> {
    let text = String::from_utf8_lossy(stdout);
    text.trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(PathBuf::from)
}

#[cfg(windows)]
fn capture_msvc_environment(vcvars: &Path) -> Result<MsvcToolchain, MsvcDiscoveryError> {
    use std::os::windows::process::CommandExt;

    let vcvars_text = validate_batch_path(vcvars)?;
    let script = format!("call \"{vcvars_text}\" >nul && set");
    let output = Command::new("cmd.exe")
        .args(["/d", "/u", "/s", "/c"])
        .raw_arg(script)
        .output()
        .map_err(|error| {
            MsvcDiscoveryError::new(format!(
                "cannot initialize the x64 MSVC toolchain with `{}`: \
                 {error}; {INSTALL_GUIDANCE}",
                vcvars.display()
            ))
        })?;
    if !output.status.success() {
        let stderr = decode_cmd_output(&output.stderr);
        let stdout = decode_cmd_output(&output.stdout);
        let detail = if stderr.trim().is_empty() {
            stdout.trim()
        } else {
            stderr.trim()
        };
        let suffix = if detail.is_empty() {
            String::new()
        } else {
            format!(": {detail}")
        };
        return Err(MsvcDiscoveryError::new(format!(
            "cannot initialize the x64 MSVC toolchain with `{}` (exit \
             status {}){suffix}; {INSTALL_GUIDANCE}",
            vcvars.display(),
            output.status
        )));
    }
    let environment = parse_set_output_utf16(&output.stdout).map_err(|error| {
        MsvcDiscoveryError::new(format!(
            "cannot initialize the x64 MSVC toolchain with `{}`: {error}; \
             {INSTALL_GUIDANCE}",
            vcvars.display()
        ))
    })?;
    let include = env_value(&environment, "INCLUDE");
    let lib = env_value(&environment, "LIB");
    let path = env_value(&environment, "PATH");
    if include.is_none_or(OsStr::is_empty)
        || lib.is_none_or(OsStr::is_empty)
        || path.is_none_or(OsStr::is_empty)
    {
        return Err(MsvcDiscoveryError::new(format!(
            "cannot initialize the x64 MSVC toolchain with `{}`: the setup \
             script did not set INCLUDE, LIB and PATH; {INSTALL_GUIDANCE}",
            vcvars.display()
        )));
    }
    let compiler = find_executable_in_path(path.expect("checked PATH above"), "cl.exe")
        .ok_or_else(|| {
            MsvcDiscoveryError::new(format!(
                "cannot initialize the x64 MSVC toolchain with `{}`: `cl.exe` \
                 was not found in the captured PATH; {INSTALL_GUIDANCE}",
                vcvars.display()
            ))
        })?;
    Ok(MsvcToolchain {
        compiler: compiler.into_os_string(),
        environment,
    })
}

#[cfg(windows)]
fn decode_cmd_output(bytes: &[u8]) -> String {
    if bytes.len().is_multiple_of(2) {
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect();
        if let Ok(text) = String::from_utf16(&units) {
            return text.trim_end_matches('\0').to_owned();
        }
    }
    String::from_utf8_lossy(bytes)
        .trim_end_matches('\0')
        .to_owned()
}

/// Validates a batch path embedded in one `cmd.exe /c` command string.
fn validate_batch_path(path: &Path) -> Result<&str, MsvcDiscoveryError> {
    let Some(text) = path.to_str() else {
        return Err(MsvcDiscoveryError::new(format!(
            "cannot use `{}` as the MSVC setup script: the path is not valid \
             Unicode; {INSTALL_GUIDANCE}",
            path.display()
        )));
    };
    if text.contains('"') || text.contains('%') || text.chars().any(char::is_control) {
        return Err(MsvcDiscoveryError::new(format!(
            "cannot use `{}` as the MSVC setup script: the path contains \
             unsupported cmd.exe characters; {INSTALL_GUIDANCE}",
            path.display()
        )));
    }
    Ok(text)
}

/// Parses the UTF-16LE `NAME=VALUE` lines printed by `cmd /u /c ... && set`.
fn parse_set_output_utf16(bytes: &[u8]) -> Result<Vec<(OsString, OsString)>, MsvcDiscoveryError> {
    if !bytes.len().is_multiple_of(2) {
        return Err(MsvcDiscoveryError::new(
            "the developer-environment output had an odd byte length",
        ));
    }
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    let text = String::from_utf16(&units).map_err(|_| {
        MsvcDiscoveryError::new("the developer-environment output was not valid UTF-16")
    })?;
    let mut environment = Vec::new();
    for line in text.lines() {
        let line = line.strip_suffix('\r').unwrap_or(line);
        // Skip cmd's hidden per-drive current-directory entries (`=C:=...`).
        if line.is_empty() || line.starts_with('=') {
            continue;
        }
        let Some((name, value)) = line.split_once('=') else {
            continue;
        };
        if name.is_empty() {
            continue;
        }
        environment.push((OsString::from(name), OsString::from(value)));
    }
    Ok(environment)
}

fn env_value<'a>(environment: &'a [(OsString, OsString)], name: &str) -> Option<&'a OsStr> {
    environment.iter().find_map(|(key, value)| {
        key.to_string_lossy()
            .eq_ignore_ascii_case(name)
            .then_some(value.as_os_str())
    })
}

fn trim_path_quotes(entry: PathBuf) -> PathBuf {
    let Some(text) = entry.to_str() else {
        return entry;
    };
    let trimmed = text.trim().trim_matches('"');
    if trimmed == text {
        entry
    } else {
        PathBuf::from(trimmed)
    }
}

fn find_executable_in_path(path_value: &OsStr, executable: &str) -> Option<PathBuf> {
    for entry in std::env::split_paths(path_value) {
        let entry = trim_path_quotes(entry);
        if entry.as_os_str().is_empty() {
            continue;
        }
        let candidate = entry.join(executable);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::{
        env_value, find_executable_in_path, parse_set_output_utf16, parse_vswhere_installation,
        validate_batch_path,
    };

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn utf16le(text: &str) -> Vec<u8> {
        let mut bytes = Vec::new();
        for unit in text.encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn set_output_parsing_handles_crlf_equals_and_hidden_entries() {
        let text = "=C:=C:\\work\r\nPATH=C:\\Tools\\bin;C:\\Other\r\n\
                    INCLUDE=C:\\SDK\\include\r\nLIB=C:\\SDK\\lib\r\n\
                    ODD=a=b=c\r\nEMPTY=\r\n";
        let environment = parse_set_output_utf16(&utf16le(text)).expect("valid UTF-16 set output");
        assert_eq!(
            env_value(&environment, "path"),
            Some(OsStr::new("C:\\Tools\\bin;C:\\Other"))
        );
        assert_eq!(
            env_value(&environment, "INCLUDE"),
            Some(OsStr::new("C:\\SDK\\include"))
        );
        assert_eq!(env_value(&environment, "ODD"), Some(OsStr::new("a=b=c")));
        assert_eq!(env_value(&environment, "EMPTY"), Some(OsStr::new("")));
        assert!(
            environment
                .iter()
                .all(|(name, _)| !name.to_string_lossy().starts_with('='))
        );
    }

    #[test]
    fn set_output_rejects_odd_length_and_invalid_utf16() {
        for bytes in [b"A".as_slice(), &[0x00, 0xD8]] {
            let error = parse_set_output_utf16(bytes).expect_err("invalid UTF-16 must fail");
            assert!(!error.to_string().is_empty());
        }
    }

    #[test]
    fn path_search_ignores_missing_dirs_and_quoted_entries() {
        let dir = std::env::temp_dir().join(format!(
            "yom-msvc-path-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).expect("temp dir creates");
        let executable = dir.join("cl.exe");
        fs::write(&executable, b"placeholder").expect("placeholder writes");
        let missing = dir.join("missing");
        let separator = if cfg!(windows) { ";" } else { ":" };
        let path_value = format!("{}{separator}\"{}\"", missing.display(), dir.display());
        let found = find_executable_in_path(OsStr::new(&path_value), "cl.exe")
            .expect("quoted executable directory is found");
        assert_eq!(found, executable);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn vswhere_installation_parsing_skips_bom_and_blank_lines() {
        assert_eq!(
            parse_vswhere_installation("\u{feff}\r\n C:\\VS\\2022\\Community \r\n".as_bytes()),
            Some(PathBuf::from(r"C:\VS\2022\Community"))
        );
        assert_eq!(parse_vswhere_installation(b" \r\n\t\r\n"), None);
    }

    #[test]
    fn batch_path_validation_rejects_cmd_meta_characters() {
        assert_eq!(
            validate_batch_path(Path::new(r"C:\Program Files\VS\vcvars64.bat"))
                .expect("normal path is accepted"),
            r"C:\Program Files\VS\vcvars64.bat"
        );
        for path in [
            PathBuf::from("C:\\bad\\\"quote\\vcvars64.bat"),
            PathBuf::from(r"C:\bad\%TEMP%\vcvars64.bat"),
            PathBuf::from("C:\\bad\nnewline\\vcvars64.bat"),
        ] {
            let error = validate_batch_path(&path).expect_err("unsafe path must fail");
            assert!(error.to_string().contains("unsupported cmd.exe characters"));
        }
    }

    #[cfg(windows)]
    #[test]
    fn discovers_the_installed_x64_msvc_toolchain() {
        let toolchain = super::discover_msvc_toolchain().expect("discover x64 MSVC");
        assert!(
            Path::new(&toolchain.compiler)
                .file_name()
                .map(|name| name.to_string_lossy().eq_ignore_ascii_case("cl.exe"))
                .unwrap_or(false),
            "resolved compiler was {}",
            Path::new(&toolchain.compiler).display()
        );
        assert!(Path::new(&toolchain.compiler).is_file());
        assert!(
            env_value(&toolchain.environment, "INCLUDE")
                .map(|value| !value.is_empty())
                .unwrap_or(false)
        );
        assert!(
            env_value(&toolchain.environment, "LIB")
                .map(|value| !value.is_empty())
                .unwrap_or(false)
        );
        assert!(
            env_value(&toolchain.environment, "PATH")
                .map(|value| !value.is_empty())
                .unwrap_or(false)
        );
        assert_eq!(super::MsvcDiscoveryError::new("test").to_string(), "test");
    }
}
