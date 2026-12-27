//! Small shared descriptions of the targets Yom knows about.
//!
//! A [`Target`] separates the facts that differ between Linux x86-64 and
//! Windows x86-64 — data layout, calling convention, object format, runtime
//! archive naming and executable naming — from the code that consumes them.
//! Code generation, the driver and the CLI all read these facts from here
//! instead of hard-coding a triple, a suffix or an ABI at each call site.
//!
//! Only Linux x86-64 can emit native objects today; that is the default and
//! its behaviour is unchanged. Windows x86-64 is described (triple, layout,
//! Windows x64 calling convention, COFF object format and `.exe` naming) but
//! native emission for it is rejected here: choosing a Windows toolchain is
//! later work (P3.21), and no Windows execution or cross-compilation is
//! promised by this description.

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
    /// suffix. This is the default target and the only one that can emit
    /// native objects in this release.
    LinuxX86_64,
    /// `x86_64-pc-windows-msvc`: little-endian, 8-byte pointers, Windows x64
    /// calling convention, COFF objects and `.exe` executables. Described
    /// only — native emission is rejected until P3.21.
    WindowsX86_64,
}

impl Target {
    /// The target selected when none is requested: Linux x86-64.
    pub const DEFAULT: Self = Self::LinuxX86_64;

    /// Every target triple this build can describe.
    pub const ALL: [Self; 2] = [Self::LinuxX86_64, Self::WindowsX86_64];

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
    /// on Windows. This is descriptive metadata only; no Windows archive is
    /// built or linked until P3.21 chooses a toolchain.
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

    /// Whether this build can emit native objects for the target. Only the
    /// default Linux target can; Windows is described but not enabled.
    pub const fn native_emission_supported(self) -> bool {
        match self {
            Self::LinuxX86_64 => true,
            Self::WindowsX86_64 => false,
        }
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
