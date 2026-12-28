//! Small shared descriptions of the targets Yom knows about.
//!
//! A [`Target`] separates the facts that differ between Linux x86-64 and
//! Windows x86-64 — data layout, calling convention, object format, runtime
//! archive naming and executable naming — from the code that consumes them.
//! Code generation, the driver and the CLI all read these facts from here
//! instead of hard-coding a triple, a suffix or an ABI at each call site.
//!
//! Emission is host-only (ADR-026, P3.21): [`Target::host`] selects the
//! target matching this compiler build (`x86_64` Linux GNU or `x86_64`
//! Windows MSVC, otherwise `None`), [`Target::DEFAULT`] is derived from
//! that selector, and the shared [`Target::native_emission_supported`]
//! predicate authorizes a descriptor only when it equals the host target.
//! A foreign descriptor, and any descriptor on an unsupported host, is
//! rejected before emission; the `None`-host fallback value of
//! [`Target::DEFAULT`] never authorizes emission by itself. There is no
//! cross-compilation: each host emits only its own format (ELF on Linux,
//! COFF on Windows). The shared `opt_level=speed` setting affects generated
//! instructions independently of host selection and ABI.

use std::fmt;
use std::str::FromStr;

/// Byte order of scalar values in memory and in object files.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Endianness {
    /// Least-significant byte first (both described x86-64 targets).
    Little,
    /// Most-significant byte first. No described target uses it yet.
    BigEndian,
}

/// The C calling convention a target uses for Yom's `extern "C"` helpers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CallingConvention {
    /// System V AMD64 convention (Linux x86-64).
    SystemV,
    /// Microsoft x64 calling convention (Windows x86-64).
    WindowsX64,
}

/// The relocatable object format emitted for a target.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ObjectFormat {
    /// ELF relocatable objects (`.o`).
    Elf,
    /// Windows COFF relocatable objects (`.obj`).
    Coff,
}

/// A target triple Yom can describe, select and validate.
///
/// The set is closed on purpose: [`Target::parse`] accepts exactly the
/// triples in [`Target::ALL`] and rejects everything else, so an unknown or
/// misspelled selection fails before any object is emitted or linked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Target {
    /// `x86_64-unknown-linux-gnu`: little-endian, 8-byte pointers, System V
    /// x64 C convention, ELF objects, `.o`/`.a` files and no executable
    /// suffix. Emittable on a matching Linux host; it is the
    /// [`Target::DEFAULT`] fallback value (see [`Target::DEFAULT`]).
    LinuxX86_64,
    /// `x86_64-pc-windows-msvc`: little-endian, 8-byte pointers, Windows x64
    /// calling convention, COFF objects and `.exe` executables. Emittable
    /// only on a matching Windows host (ADR-026).
    WindowsX86_64,
}

impl Target {
    /// The target selected when none is requested, derived from
    /// [`Target::host`]: the host target on a supported host. On an
    /// unsupported host (`host() == None`) this falls back to Linux x86-64
    /// as a plain value only — [`Target::native_emission_supported`] is
    /// still `false` for it there, so the fallback never authorizes
    /// emission; callers must not treat `DEFAULT` alone as support.
    pub const DEFAULT: Self = match Self::host() {
        Some(host) => host,
        None => Self::LinuxX86_64,
    };

    /// Every target triple this build can describe.
    pub const ALL: [Self; 2] = [Self::LinuxX86_64, Self::WindowsX86_64];

    /// Maps host architecture/OS/environment facts to the host target:
    /// `x86_64` Linux GNU selects Linux, `x86_64` Windows MSVC selects
    /// Windows, and every other combination (unsupported architecture,
    /// operating system or environment) selects `None`. Factored over
    /// booleans so unsupported-host combinations are testable without
    /// rebuilding for another host; [`Target::host`] supplies the facts
    /// from `cfg!(target_arch …)`, `cfg!(target_os …)` and
    /// `cfg!(target_env …)`.
    pub(crate) const fn host_from_parts(
        is_x86_64: bool,
        is_linux_gnu: bool,
        is_windows_msvc: bool,
    ) -> Option<Self> {
        if is_x86_64 && is_linux_gnu {
            Some(Self::LinuxX86_64)
        } else if is_x86_64 && is_windows_msvc {
            Some(Self::WindowsX86_64)
        } else {
            None
        }
    }

    /// The single host selector (ADR-026): the target matching this
    /// compiler build's `target_arch`, `target_os` and `target_env`, or
    /// `None` on an unsupported host. Both the driver and direct codegen
    /// require `Target::host() == Some(selected)` — through
    /// [`Target::native_emission_supported`] — before emission, so a
    /// foreign descriptor or a matching injected runtime archive can
    /// never authorize emission on the wrong host.
    pub const fn host() -> Option<Self> {
        Self::host_from_parts(
            cfg!(target_arch = "x86_64"),
            cfg!(all(target_os = "linux", target_env = "gnu")),
            cfg!(all(target_os = "windows", target_env = "msvc")),
        )
    }

    /// Parses an exact target triple.
    ///
    /// Only the canonical triples in [`Target::ALL`] are accepted; case,
    /// whitespace and every other triple (including other Windows ABIs such
    /// as `x86_64-pc-windows-gnu`) are rejected as unknown.
    pub fn parse(triple: &str) -> Result<Self, TargetError> {
        match triple {
            "x86_64-unknown-linux-gnu" => Ok(Self::LinuxX86_64),
            "x86_64-pc-windows-msvc" => Ok(Self::WindowsX86_64),
            other => Err(TargetError::UnknownTarget(other.to_owned())),
        }
    }

    /// The canonical Rust-style target triple for this target.
    pub const fn triple(self) -> &'static str {
        match self {
            Self::LinuxX86_64 => "x86_64-unknown-linux-gnu",
            Self::WindowsX86_64 => "x86_64-pc-windows-msvc",
        }
    }

    /// Size in bytes of a pointer (and of pointer-sized handles) on this
    /// target. Both described targets are 64-bit, so this is 8.
    pub const fn pointer_bytes(self) -> usize {
        match self {
            Self::LinuxX86_64 | Self::WindowsX86_64 => 8,
        }
    }

    /// Byte order of this target. Both described targets are little-endian.
    pub const fn endian(self) -> Endianness {
        match self {
            Self::LinuxX86_64 | Self::WindowsX86_64 => Endianness::Little,
        }
    }

    /// C calling convention used for runtime helpers on this target.
    pub const fn calling_convention(self) -> CallingConvention {
        match self {
            Self::LinuxX86_64 => CallingConvention::SystemV,
            Self::WindowsX86_64 => CallingConvention::WindowsX64,
        }
    }

    /// Relocatable object format emitted for this target.
    pub const fn object_format(self) -> ObjectFormat {
        match self {
            Self::LinuxX86_64 => ObjectFormat::Elf,
            Self::WindowsX86_64 => ObjectFormat::Coff,
        }
    }

    /// File-name suffix of a relocatable object: `.o` on Linux, `.obj` on
    /// Windows.
    pub const fn object_suffix(self) -> &'static str {
        match self {
            Self::LinuxX86_64 => ".o",
            Self::WindowsX86_64 => ".obj",
        }
    }

    /// File-name suffix of the static runtime archive: `.a` on Linux, `.lib`
    /// on Windows.
    pub const fn runtime_archive_suffix(self) -> &'static str {
        match self {
            Self::LinuxX86_64 => ".a",
            Self::WindowsX86_64 => ".lib",
        }
    }

    /// File-name suffix appended to executable names: empty on Linux, `.exe`
    /// on Windows.
    pub const fn executable_suffix(self) -> &'static str {
        match self {
            Self::LinuxX86_64 => "",
            Self::WindowsX86_64 => ".exe",
        }
    }

    /// The shared native-support predicate: `host == Some(self)`.
    ///
    /// Factored over an explicit `host` value so the unsupported-host
    /// (`None`) and foreign-target rows are testable on any build host;
    /// [`Target::native_emission_supported`] passes [`Target::host`].
    const fn supported_on(host: Option<Self>, target: Self) -> bool {
        matches!(
            (host, target),
            (Some(Self::LinuxX86_64), Self::LinuxX86_64)
                | (Some(Self::WindowsX86_64), Self::WindowsX86_64)
        )
    }

    /// Whether this build can emit native objects for the target *on this
    /// host*: exactly when `Target::host() == Some(self)` (ADR-026).
    /// A foreign descriptor is rejected even though it is described, and
    /// every descriptor is rejected on an unsupported host.
    pub const fn native_emission_supported(self) -> bool {
        Self::supported_on(Self::host(), self)
    }
}

impl fmt::Display for Target {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.triple())
    }
}

impl FromStr for Target {
    type Err = TargetError;

    fn from_str(triple: &str) -> Result<Self, Self::Err> {
        Target::parse(triple)
    }
}

/// Failure to recognise a requested target triple.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TargetError {
    /// The triple is not one of the described targets.
    UnknownTarget(String),
}

impl fmt::Display for TargetError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownTarget(triple) => {
                write!(formatter, "unknown target `{triple}`")
            }
        }
    }
}

impl std::error::Error for TargetError {}

#[cfg(test)]
mod tests {
    use super::Target;

    #[test]
    fn host_from_parts_selects_only_the_two_supported_hosts() {
        // (is_x86_64, is_linux_gnu, is_windows_msvc) -> selected host.
        let cases: [(bool, bool, bool, Option<Target>); 8] = [
            (true, true, false, Some(Target::LinuxX86_64)),
            (true, false, true, Some(Target::WindowsX86_64)),
            // Unsupported architecture (e.g. aarch64), either OS/environment.
            (false, true, false, None),
            (false, false, true, None),
            // Unsupported OS/environment on x86_64 (e.g. macOS, Windows GNU,
            // Linux musl): neither supported combination holds.
            (true, false, false, None),
            (false, false, false, None),
            // Unreachable in practice (one OS at a time); Linux wins by
            // arm order so the function stays total and deterministic.
            (true, true, true, Some(Target::LinuxX86_64)),
            (false, true, true, None),
        ];
        for (arch, linux_gnu, windows_msvc, expected) in cases {
            assert_eq!(
                Target::host_from_parts(arch, linux_gnu, windows_msvc),
                expected,
                "x86_64={arch} linux_gnu={linux_gnu} windows_msvc={windows_msvc}"
            );
        }
    }

    #[test]
    fn supported_on_authorizes_only_the_matching_host_target() {
        for target in Target::ALL {
            assert!(Target::supported_on(Some(target), target), "{target}");
            // Unsupported host: no descriptor is authorized, including the
            // Target::DEFAULT fallback value.
            assert!(!Target::supported_on(None, target), "{target}");
        }
        assert!(!Target::supported_on(
            Some(Target::LinuxX86_64),
            Target::WindowsX86_64
        ));
        assert!(!Target::supported_on(
            Some(Target::WindowsX86_64),
            Target::LinuxX86_64
        ));
    }

    #[test]
    fn host_and_default_agree_with_the_compiling_target() {
        let expected = if cfg!(all(
            target_arch = "x86_64",
            target_os = "linux",
            target_env = "gnu"
        )) {
            Some(Target::LinuxX86_64)
        } else if cfg!(all(
            target_arch = "x86_64",
            target_os = "windows",
            target_env = "msvc"
        )) {
            Some(Target::WindowsX86_64)
        } else {
            None
        };
        assert_eq!(Target::host(), expected);
        // DEFAULT is the host target where supported, else the Linux
        // fallback value (which the predicate still rejects there).
        assert_eq!(Target::DEFAULT, expected.unwrap_or(Target::LinuxX86_64));
        for target in Target::ALL {
            assert_eq!(
                target.native_emission_supported(),
                expected == Some(target),
                "{target}"
            );
        }
    }
}
