# Yom v0.1.0-alpha.1 developer preview

Yom is a statically typed, native-compiled programming language with
Python-like readability, explicit ownership, native contracts and a bundled
standard library. This archive is the developer preview for native
**Linux x86-64 GNU** and **Windows x86-64 MSVC**.

## Start here

- `GETTING_STARTED.md` — extract the archive, install the `yom` executable on
  `PATH`, check host linker prerequisites and run the first programs.
- `RELEASE_NOTES.md` — what is included in this preview, verification gates
  and known limitations.
- `AGENTS.md` — guide for AI coding agents (also at `docs/AI_AGENTS.md`),
  covering language, ownership, contract, error-handling and standard-library
  rules.
- `docs/` — full documentation, including `STDLIB.md`, `stdlib/*.md`,
  `LANGUAGE.md`, `GRAMMAR.md`, `CONTRACTS.md`, `DIAGNOSTICS.md`, `TOOLCHAIN.md`,
  `RUNTIME.md` and ADRs.
- `examples/` — `hello.yom`, seven Core programs and two interactive examples.
- `bin/yom` (`bin\yom.exe` on Windows) — the compiler CLI.
- `runtime/yom_runtime.c` — runtime source for transparency; the matching
  archive is already embedded in the compiler.
- `stdlib/std/*.yom` — bundled standard-library sources for reference; imports
  resolve from the compiler's embedded catalog.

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
prerequisites.

This is an alpha preview: `std.env`, `std.fs` and `std.process` are not yet
available, and licensing/known limitations are listed in `RELEASE_NOTES.md`.
