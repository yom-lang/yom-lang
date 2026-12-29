# Windows x86-64 builder readiness

**Confirmed 2026-12-28:** [native Windows preflight](https://github.com/yom-lang/yom-lang/actions/runs/52210059162/job/161451634491)
passed in 31 seconds on PR #1 at `94cc9d0`. Toolchain versions and the
tested merge SHA are recorded in [P3.21](../phase-03/P3.21.json).
Use a standard GitHub-hosted `windows-2025` x64 runner. The public
`yom-lang/yom-lang` repository qualifies for free standard hosted runner
compute. Keep everyday Linux validation on rbuild (`rbuild-rust:1`).

## Optional toolchain diagnosis

The [preflight workflow](../../.github/workflows/windows-readiness.yml)
is manual only. For a runner image or toolchain issue, use
Actions → Windows builder readiness → Run workflow, or
`gh workflow run windows-readiness.yml --ref main`.
Record the run URL, job ID, SHA, image and tool versions in the active work order.
The preflight checks the host, MSVC tools, SDK and stable Rust with rustfmt
and Clippy without checking out or building Yom. P3.17–19 must also be accepted.
Initialize the x64 developer environment again in the actual build step;
PowerShell process environment changes do not persist between steps.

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
