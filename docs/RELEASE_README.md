# Yom v0.1.0-alpha.4 developer preview

Yom is a statically typed, native-compiled programming language with
Python-like readability, explicit ownership, native contracts and a bundled
standard library. This preview provides the compiler for native **Linux
x86-64 GNU** and **Windows x86-64 MSVC**, multi-file local projects,
command-line arguments and environment lookup, bounded UTF-8 text files,
owned JSON values, direct and interactive child processes, single-file
formatting (`yom fmt`), a live language server (`yom lsp`), plus a
separate, manually installed **VS Code extension** package
(`yom-0.3.0.vsix`). The extension is not part of this archive and is not
listed in the Marketplace.

## Start here

- `GETTING_STARTED.md` — install the archive on `PATH`, set up the host
  linker, install the VSIX, create a first project and troubleshoot. Also
  bundled as `docs/GETTING_STARTED.md`.
- `RELEASE_NOTES.md` — what this preview includes, checksums guidance,
  requirements and known limitations.
- `AGENTS.md` — guide for AI coding agents (also at `docs/AI_AGENTS.md`),
  covering language, ownership, contract, error-handling and standard-library
  rules.
- `docs/` — full documentation, including `STDLIB.md`, `stdlib/*.md`,
  `LANGUAGE.md`, `GRAMMAR.md`, `CONTRACTS.md`, `DIAGNOSTICS.md`, `TOOLCHAIN.md`,
  `RUNTIME.md` and ADRs.
- `examples/` — `hello.yom`, seven Core programs, two interactive examples
  and the Restock and `sqlite_inventory` applications.
- `bin/yom` (`bin\yom.exe` on Windows) — the compiler CLI.
- `runtime/yom_runtime.c` — runtime source for transparency; the matching
  archive is already embedded in the compiler.
- `stdlib/std/*.yom` — bundled standard-library sources for reference; imports
  resolve from the compiler's embedded catalog.

The VS Code extension is downloaded separately as `yom-0.3.0.vsix` and
installed with **Install from VSIX…** or `code --install-extension`; see
`GETTING_STARTED.md` section 3. It needs VS Code 1.85 or newer and uses the
installed `yom` CLI. Highlighting, snippets and indentation work without the
CLI; live diagnostics, completion, hover, go-to-definition, signature help,
formatting and commands need it.

## First commands

```text
yom --version
yom run examples/hello.yom
yom new my_project
cd my_project
yom check src/main.yom
yom test src/main.yom
yom run src/main.yom
```

On Windows use `.exe` names for executables you want to launch directly.
With Visual Studio Build Tools installed (`Desktop development with C++`),
`yom` automatically locates the x64 MSVC toolchain and initializes its
developer environment, so linking commands work from a normal PowerShell or
Command Prompt. `yom check` alone does not need the linker; `yom test`,
`yom run` and `yom build` do. If discovery fails, `yom` reports `E0106` with
setup guidance. The `yom new` command creates `src/main.yom`, `README.md` and
`AGENTS.md`; the generated guide references the installed documentation
directory. Existing paths are rejected with `E0105` without overwriting them.

The compiler embeds the runtime archive and bundled standard library. See
`GETTING_STARTED.md` for full installation, checksum verification and host
prerequisites, and verify every download against the supplied
`SHA256SUMS.txt` before extracting or installing it.

Alpha 4 builds practical applications: argument access and environment
lookup through `std.env`, bounded UTF-8 text files through `std.fs`, owned
JSON values through `std.json`, direct and interactive child processes
through `std.process`, local multi-file projects through `yom.toml`, and
trusted project-aware editor diagnostics. The extension does not provide
a debugger; editor queries are project-aware in trusted workspaces and
otherwise single-file. See `RELEASE_NOTES.md` for the exact limits,
including unavailable `yom inspect`/incremental analysis and automated fixes.
Licensing and further limitations are listed in `RELEASE_NOTES.md`.
