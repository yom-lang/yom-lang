# Getting started with Yom

This guide covers the **Yom v0.1.0-alpha.1** developer preview for native
Linux x86-64 GNU and Windows x86-64 MSVC.

## 1. Download and extract

Download the archive for your host from the release:

| Host | Archive |
|---|---|
| Linux x86-64 GNU | `yom-v0.1.0-alpha.1-linux-x86_64.tar.gz` |
| Windows x86-64 | `yom-v0.1.0-alpha.1-windows-x86_64.zip` |
| Checksums | `SHA256SUMS.txt` |

Verify the archive checksum before using it. `SHA256SUMS.txt` lists both host
archives; when only one host archive is downloaded, check the matching entry
only. On Linux:

```bash
sha256sum -c --ignore-missing SHA256SUMS.txt
```

On Windows PowerShell the archive contents are `SHA256`-hashed:

```powershell
Get-FileHash .\yom-v0.1.0-alpha.1-windows-x86_64.zip -Algorithm SHA256
```

Compare the result with the matching line in `SHA256SUMS.txt` (for example
with `Select-String 'windows-x86_64.zip$' SHA256SUMS.txt`).

Linux:

```bash
tar -xzf yom-v0.1.0-alpha.1-linux-x86_64.tar.gz
export PATH="$PWD/yom-v0.1.0-alpha.1-linux-x86_64/bin:$PATH"
yom --version
```

Windows PowerShell:

```powershell
Expand-Archive .\yom-v0.1.0-alpha.1-windows-x86_64.zip -DestinationPath .
$env:Path = "$PWD\yom-v0.1.0-alpha.1-windows-x86_64\bin;$env:Path"
yom --version
```

The preview reports `yom 0.1.0`. Keep `bin` on `PATH` or invoke `bin/yom`
(`bin\yom.exe`) by its full path.

## 2. Host prerequisites for building programs

The downloaded `yom` executable is self-contained: it embeds the matching Yom
runtime archive and the bundled standard library. A separate Yom runtime
installation is not required. `runtime/yom_runtime.c` is included in the
archive for transparency and audit.

Compiling and linking a Yom program into a native executable requires a host
C linker driver:

- **Linux x86-64 GNU:** a C11 compiler/linker available as `cc` (for example
  GCC or Clang with the system binutils/libc) and the standard C library.
  The preview binary is built on Ubuntu 24.04; use a glibc-compatible x86-64
  GNU Linux host.
- **Windows x86-64:** Visual Studio Build Tools with the **Desktop
  development with C++** workload, x64 MSVC tools and the Windows SDK. The
  preview uses `cl.exe` and the static `/MT` CRT. When `YOM_CC` is unset,
  `yom` automatically locates a standard Visual Studio or Build Tools
  installation and initializes its x64 MSVC environment, so `yom test`,
  `yom run` and `yom build` work from a normal PowerShell or Command Prompt.
  If no suitable installation is found, `yom` exits 1 with `E0106` and
  installation guidance; an already-initialized x64 developer environment is
  also accepted. `yom check` does not need the linker.
- `YOM_CC` may point to one compatible link driver path (`cc` or `cl.exe`).
  Setting `YOM_CC` disables Windows auto-discovery and uses that exact path.
  Do not set it to raw `link.exe`.

No Rust toolchain is needed to use the downloaded archive.

## 3. Run the first program

From anywhere, run the installed `yom` against the packaged examples. On
Linux:

```bash
yom check examples/hello.yom
yom run examples/hello.yom
yom test examples/hello.yom
yom build examples/hello.yom -o hello
./hello
```

On Windows (from PowerShell or Command Prompt with the extracted `bin`
directory on `PATH`):

```powershell
yom check examples\hello.yom
yom run examples\hello.yom
yom test examples\hello.yom
yom build examples\hello.yom -o hello.exe
.\hello.exe
```

`examples/core/` contains seven fixed-input programs; `examples/interactive/`
contains two scripted stdin programs. Their expected output and transcripts
are documented in `examples/core/README.md` and
`examples/interactive/README.md`. You can run them directly or build them to
an executable; `yom <command> --help` prints CLI options.

## 4. Create a new project

Use `yom new` to create a starter folder:

```text
yom new my_project
```

This refuses to overwrite an existing path and creates:

```text
my_project/
  AGENTS.md       guide for coding agents, referencing the installed docs
  README.md       quick commands for the project
  src/main.yom    starter program with a passing test
```

`AGENTS.md` and `README.md` include the path to the documentation bundled with
your Yom installation. The installed documentation directory contains
`AI_AGENTS.md` (also at the archive root as `AGENTS.md`), `GETTING_STARTED.md`,
`STDLIB.md`, `LANGUAGE.md`, `CONTRACTS.md`, `DIAGNOSTICS.md`, `TOOLCHAIN.md`,
`RUNTIME.md`, the `stdlib/` module references, ADRs and other language
documentation.

Work inside the new project:

```bash
cd my_project
yom check src/main.yom
yom test src/main.yom
yom run src/main.yom
```

`yom check` succeeds silently for valid programs. `yom test` runs declared
tests in isolated subprocesses and exits 1 if one fails. `yom run` builds a
temporary executable and runs it with inherited stdin/stdout/stderr; it
returns the program's exit status (or 1 for a fatal trap/signal). `yom build
-o <path>` writes the executable at the exact path; on Windows use `.exe` for
an executable you want to launch directly.

## 5. What is in the preview

- Native compiler for Linux x86-64 GNU and Windows x86-64 MSVC; Cranelift
  `speed` optimization is the default and safety/contract checks remain
  enabled.
- Static typing, bounded integers, UTF-8 strings, fixed arrays, structs,
  enums, methods, `Option[T]`, `Result[T, E]`, `?`, `match`, `test`,
  ownership/move rules, resources and scoped `with` cleanup.
- Native Design by Contract: `requires`, `ensures`, `old(...)`, structure and
  loop invariants, and Result outcome guards.
- 18 bundled standard-library modules: `std.math`, `std.testing`,
  `std.string`, `std.bytes`, `std.option`, `std.result`, `std.io`,
  `std.convert`, `std.fmt`, `std.decimal`, `std.random`, `std.sort`,
  `std.collections`, `std.path`, `std.time`, `std.log`, `std.csv` and
  `std.json`. See `STDLIB.md` and `stdlib/*.md` for exact functions and limits.
- `yom new` project scaffolding with an agent guide. `fmt` and `inspect` are
  recognized but not implemented in this preview (`E0001`, exit 2).

Important preview limitations:

- Programs are single-file and imports resolve only to the bundled catalog.
  There is no project manifest loader, package manager, user module graph,
  general generics/traits, dynamic lists/maps, async/concurrency, networking
  or FFI yet.
- `std.env`, `std.fs` and `std.process` are not available.
- Contract failures and runtime safety traps abort the process with a
  diagnostic; recoverable I/O/parsing failures use `Result[int/string,
  InputError]` and must be handled (`?`, `match`, `discard_result`).
- For coding agents, read `AI_AGENTS.md` (root `AGENTS.md` in the archive)
  and the generated project `AGENTS.md`.

## 6. Clean install self-check

The release workflow extracts each archive outside the source checkout, puts
only the extracted `bin` directory on `PATH`, and runs `yom new`, `yom check`,
`yom test`, `yom run` and `yom build` on the packaged examples and a generated
project. It also checks scripted stdin (CRLF, EOF, invalid integers,
recoverable errors and overflow) and direct execution of built executables on
both native Linux and Windows runners. The Windows job intentionally starts
without `cl.exe`, `INCLUDE` or `LIB` so automatic MSVC discovery is exercised
from a normal PowerShell session. See the release notes
(`RELEASE_NOTES.md`) and the release checklist `planning/releases/v0.1.0-alpha.1.md`
in the source repository.
