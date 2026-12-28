# Windows x86-64 builder readiness

**Unconfirmed, 2026-12-28.** `rbuild --print-config` resolves to a Linux
container (`rbuild-rust:1`); `rbuild --help` (2.4.0) lists no native
Windows selector. Neither the editor profile nor the Ubuntu CI job runs
on Windows. This was a configuration inspection, not a remote build.

## Before dispatching P3.21

The owner needs to provide a native Windows x64 host or VM reachable by
rbuild and its invocation. Keep connection credentials outside the repo.
Use stable Rust for `x86_64-pc-windows-msvc`, rustfmt, Clippy, Visual Studio
x64 C++ Build Tools and a Windows SDK. Prepare a writable build directory,
access to locked Cargo dependencies and a separate clean installation path.

Run these metadata checks **inside the remote Windows rbuild job only**
in an x64 developer environment. Attach the job ID and log to P3.21.

```powershell
[System.Environment]::OSVersion.VersionString
[System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture
[System.Runtime.InteropServices.RuntimeInformation]::ProcessArchitecture
rustc -vV
cargo -V
rustup component list --installed
where.exe cl
where.exe link
where.exe lib
where.exe dumpbin
$env:VCToolsVersion
$env:WindowsSDKVersion
```

Require Windows, X64 host and process, MSVC host triple, native tool paths,
SDK and toolset versions. Record the source commit from the submitting
checkout and verify the synced lockfile. Write down the confirmed rbuild
invocation before dispatch. P3.19 must also be accepted.

## Handoff for implementation and validation

The runtime build currently uses Unix `cc`/`ar` flags and the driver
links with `cc -o`. P3.21 must support native MSVC compilation, archiving
and linking, and review Linux-specific test probes for native equivalents.
Use the same commit as Linux for debug and release builds and tests.
Check PE machine type with `dumpbin /headers`, then execute the generated
binary directly. Compare all seven examples, negative diagnostics and
contract exits. Exercise ADR-020 byte input including CRLF, lone CR, byte
0x1A within a line, EOF, prompt ordering and failed reads. Record results
before the [Alpha 1 clean-install checks](v0.1.0-alpha.1.md).
