# Yom guide for coding agents

This guide is for AI coding agents and new contributors working with the Yom
compiler and in Yom projects. It is bundled with the compiler as `AGENTS.md`
at the package root and as `docs/AI_AGENTS.md`. The compiler source
repository's own contributor guides govern work on the compiler itself; this
guide governs writing and running Yom programs with the installed toolchain.

All documentation files named in this guide live inside the installed `docs/`
directory (for example `docs/LANGUAGE.md` and `docs/stdlib/math.md`); the
archive root also carries `GETTING_STARTED.md`, `RELEASE_NOTES.md`,
`AGENTS.md` (a copy of `docs/AI_AGENTS.md`) and `README.md`. New projects
reference the absolute path of that installed `docs/` directory.

## Working alongside VS Code

Use the installed CLI to reproduce an editor diagnostic. Save the file
first, then run `yom check --json src/main.yom` from the project root.
The CLI reports UTF-8 byte offsets; VS Code shows the corresponding
text range. Fix the source, save again and check that the error clears.
Only run or test a program when the project is trusted.

If the terminal and editor disagree, compare `Get-Command yom` in
PowerShell (or `command -v yom` on Linux) with **Output → Yom**.
On Windows the standard per-user executable is
`%LOCALAPPDATA%\Programs\Yom\bin\yom.exe`. Ask the user to select the
intended executable in **User Settings** if necessary. Do not put
`yom.cliPath` in project settings or change workspace trust.

## Start every task with the installed docs

New projects created with `yom new <directory>` include an `AGENTS.md` that
points to the installed documentation directory. Read the relevant files
(under the installed `docs/` directory) before editing:

- `GETTING_STARTED.md` — Windows-first and Linux installation, linker
  prerequisites, VS Code setup, first commands and troubleshooting.
- `STDLIB.md` and `stdlib/*.md` — the 21 bundled modules, exact public
  signatures, failure behavior and limits.
- `LANGUAGE.md`, `GRAMMAR.md` and `TYPE_SYSTEM.md` — syntax, types,
  `Option`/`Result`, resources, `match`, loops, functions and contracts.
- `MEMORY_MODEL.md` and `ADR-005.md`, `ADR-009.md`, `ADR-019.md`,
  `ADR-021.md`, `ADR-023.md` — Copy/move/borrow rules, cleanup order,
  Result obligations, resources and scoped `with` blocks.
- `CONTRACTS.md` and `ADR-002.md` — `requires`, `ensures`, invariants,
  `old(...)`, Result outcome guards, purity and failure behavior.
- `DIAGNOSTICS.md` — stable diagnostic codes and what each one means.
- `TOOLCHAIN.md` — CLI commands, exit codes, default outputs, linker
  requirements and current limitations.
- `RUNTIME.md` — the embedded C runtime ABI and trap behavior.
- `ADR-027.md` — bundled standard-library conventions and assertion
  diagnostics.

Use `yom --help` and `yom <command> --help` for command syntax. Prefer exact
documented signatures over guessing an API.

## The shortest useful workflow

From a project directory containing `src/main.yom`:

```text
yom check src/main.yom     # lex, parse, resolve, type, ownership, MIR verify
yom test src/main.yom      # run declared tests in isolated subprocesses
yom run src/main.yom       # build a temporary executable and run it
yom build src/main.yom -o hello
```

On Windows use `-o hello.exe` for an executable you want to run directly.
`yom test`, `yom run` and `yom build` need a host C linker driver: `cc` on
Linux x86-64 GNU, or `cl.exe` from Visual Studio Build Tools (Desktop
development with C++ workload) on Windows. When `YOM_CC` is unset, Yom
automatically finds a standard Visual Studio/Build Tools installation and
initializes its x64 MSVC environment, so normal PowerShell or Command Prompt
works; set `YOM_CC` only to override that choice. A missing or unusable
toolchain is `E0106` (exit 1), not an internal error. `yom check` does not
compile native executables.

Exit codes are `0` success, `1` user compilation/test error, `2` CLI usage
(or a recognized unimplemented command), and `3` internal failure. A
successful `yom run` preserves the program's `0..255` exit status; a fatal
trap or signal maps to `1`. Diagnostics are human text on stderr by default,
or schema-v1 JSON on stdout with `--json`; stdout/stderr routing is stable.

## Language rules to remember

- Use four spaces per indentation level; tabs are `E1002`, indentation that is
  not a multiple of four is `E1003`, and an inconsistent dedent is `E1004`.
  Comments start with `#`.
- Functions are `fn name(value: int) -> int:` with indented blocks and
  `return` on every non-void path. `main()` is the entry point and may return
  `int` for an exit code or be `void`.
- `let` binds immutably; `var` binds mutably. `=` reassigns a `var`; `+=`,
  `-=`, `*=` and `%=` are also available. Assignment is a statement, not an
  expression.
- Types include `bool`, signed/unsigned integer widths (`int` is signed
  64-bit), `f32`/`f64`, `string`, `buffer`, fixed arrays `[T; N]`, user
  `struct`/`enum`/`resource` declarations, and the compiler-known
  `Option[T]` and `Result[T, E]` specializations. There are no general
  generics, traits, lists or maps in this preview.
- `while`, `if`/`else if`/`else`, `break`, `continue` and statement-level
  `match` are supported. `match` arms must exhaust every enum variant; `_`
  may ignore an unused payload. `for` loops do not exist.
- Integers are checked: overflow, division by zero and out-of-range literals
  are caught. Quotient `/` truncates toward zero and `%` takes the dividend's
  sign; `std.math` exposes checked, saturating and floor/ceil variants.
- Strings are UTF-8, immutable and concatenated with `+`; `string_len` counts
  bytes and `to_string(int)` converts an integer. String literals accept
  `\"`, `\\`, `\n` and `\t`; there is no interpolation or indexing syntax.
- `print(value)` takes exactly one value. `len(array)` returns a fixed array's
  element count. `clone(value)` explicitly deep-copies an owned value.
- Bundled imports are direct: `import std.math` and then
  `math.min(a, b)`. Project-local modules use `yom.toml` `[dependencies]`
  path entries and `import name` (see `TOOLCHAIN.md` and `ADR-010.md`); there
  is no general package manager or registry. In trusted VS Code workspaces
  the language server resolves the same project graph; otherwise editor/LSP
  queries remain single-file. This preview also supports command-line
  arguments and environment lookup through `std.env`, bounded UTF-8 text
  files through `std.fs`, owned JSON values through `std.json`, and direct
  and interactive child processes through `std.process`.

## Ownership and cleanup

Yom is statically typed with explicit ownership and no garbage collector.
The compiler rejects use-after-move, uninitialized use, overlapping
mutable/read borrows and escapes.

- Scalars, `bool`, and `Option[int]` are Copy. Strings, buffers, owned
  structs/enums with owned fields and resources are non-Copy: assignment,
  passing to a `take` parameter or returning transfers ownership. Use
  `clone(x)` when two independent owners are genuinely needed, never as a
  default fix for a moved value.
- A `mut name` call argument lends a mutable binding to a `mut` parameter;
  a `move name` call argument transfers into a `take` parameter. Ordinary
  read arguments borrow for the call. Follow the diagnostic's stated mode;
  do not add `mut` or `move` blindly.
- Normal scope exit, `return`, `?` error exit, `break` and `continue` drop
  live owners exactly once in reverse declaration order. Fatal traps and
  contract failures abort without further cleanup.
- `resource` types declare a single private
  `fn close(mut self) -> void` cleanup hook; they cannot be copied, cloned or
  stored in aggregates. `with name = acquire():` runs the cleanup hook on
  every normal exit from the suite. Prefer `with` for scoped acquisitions.
- Read `docs/MEMORY_MODEL.md` and the ADR documents in your installed `docs/`
  directory before changing ownership behavior or working around `E2001`,
  `E2006`, `E2021` or `E2026`.

## Contracts and errors

- `requires` and `ensures` are runtime checks that remain enabled in debug
  and release builds. `result` is available in `ensures`; `old(expr)`
  captures scalar values at entry; `invariant` appears on structs and loops.
  Predicate expressions must be pure and `bool`-typed; imported, builtin and
  impure calls and mutation in contracts are rejected
  (`E2013`/`E2020`/`E2019`). A same-module helper whose entire body is a
  single `return` of a simple boolean expression over its scalar parameters
  can be accepted as a checked predicate helper; see `docs/CONTRACTS.md` for
  the exact eligibility rules.
- Contract failures are fatal traps, not catchable exceptions. Keep
  contracts true and do not weaken them to hide a bug.
- Recoverable failures use `Result[T, InputError]`, shared by `std.io` and
  `std.convert` (and checked writes/logging). `InputError` variants in tag
  order are `EndOfInput`, `Io`, `InvalidText`, `LineTooLong`,
  `InvalidInteger`, `Overflow`.
- Handle every `Result` with `match`, return/transfer it, propagate with `?`
  (same error type), or explicitly acknowledge it with `discard_result(x)`.
  Losing an outcome is `E2025`. Do not use `discard_result` to hide an error
  the user needs to handle.
- `Option[T]` is constructed and matched as `Option.Some(value)` or
  `Option.None`; match it rather than using magic sentinel values.
  `std.option` and `std.result` provide small concrete helpers for
  `Option[int]`, `Option[string]` and `Result[int, InputError]`.

## Bundled standard library

Imports resolve only from the compiler's embedded catalog. The 21 public
modules are:

- Text/data: `std.string`, `std.bytes`, `std.convert`, `std.fmt`, `std.csv`,
  `std.json`.
- Computation: `std.math`, `std.decimal`, `std.random`, `std.time`.
- Outcomes/tests: `std.option`, `std.result`, `std.testing`.
- Byte collections: `std.collections`, `std.sort`.
- Streams/paths: `std.io`, `std.log`, `std.path`.
- Host services: `std.env`, `std.fs`, `std.process`.

`std.string` offsets are UTF-8 bytes; `std.string.split_at` selects a field
without allocating a list; trimming is ASCII-only. `std.io.write` and
`std.log.info|warn|error` return `Result[int, InputError]` for byte count and
stream failures; `std.io.read_line` distinguishes EOF, I/O failure, invalid
text and line length. `std.time` uses integer nanoseconds with separate
monotonic and Unix clocks; do not mix clocks. `std.random` is deterministic
Park-Miller sampling, not cryptography. `std.testing.assert_eq_int` and
`assert_ne_int` trap at the caller with actual/expected values on both
backends.

Use `env.args()`, `env.count()`, `env.at()` and `env.get()` as shown in
[`examples/restock`](../examples/restock/) and `docs/stdlib/env.md`, and
`fs.read_text`/`fs.write_text` from `docs/stdlib/fs.md`. Use direct or
interactive child execution via [std.process](stdlib/process.md).
Networking remains unavailable.
Do not invent calls for them; explain the limitation. Read `STDLIB.md` and
each `stdlib/*.md` page for exact functions, preconditions, return types and
boundaries.

## Diagnostics and testing

- Stable codes identify root causes: `E1101` syntax, `E2002` undefined name,
  `E2003` duplicate, `E2005` type mismatch, `E2010` invalid call,
  `E2017` struct/layout, `E2021` borrow conflict, `E2022` enum/match,
  `E2024` bundled module/export/shape, `E2025` unhandled Result,
  `E2026` resource/scope misuse. The complete list is in `DIAGNOSTICS.md`.
- Add or update `test "name":` blocks for changed behavior and run
  `yom test src/main.yom`. Tests run in isolated subprocesses; one failing
  contract or assertion does not hide the other tests.
- Keep output deterministic. Examples use fixed inputs or scripted stdin;
  avoid printing host-dependent paths, addresses or clock readings.
- When a change affects the compiler itself, follow the repository's own
  `AGENTS.md`, `docs/AGENTS.md`, task ledger and review rules; use the build
  workflow required there rather than local cargo commands.

## Preview limits

This preview is `v0.1.0-alpha.4`. `yom new` creates a starter
project; `yom fmt` formats a single file (`--check` reports differences
without writing), and `yom lsp` serves completion, hover, definitions,
signature help, formatting and live diagnostics over stdio. Alpha 4 also
supports local project modules through `yom.toml` and
`[dependencies]` path entries (see `TOOLCHAIN.md` and `ADR-010.md`); there is
no general package manager or registry. `inspect` is still recognized but
returns `E0001` (exit 2). The VS Code extension is a separate manual VSIX
(`yom-0.3.0.vsix`) that speaks LSP to the installed CLI and has no Marketplace
listing. There are no traits, generics, async/concurrency, networking or
foreign-function interface in this preview. Native Linux x86-64 GNU and
Windows x86-64 MSVC are the supported build hosts; generated programs
require a compatible host linker toolchain as described in
`GETTING_STARTED.md`.
