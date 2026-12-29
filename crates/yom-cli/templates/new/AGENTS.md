# Working in __PROJECT_NAME__ with Yom

This folder is a Yom project. You are working with the Yom compiler and its
bundled standard library.

__DOCS_SECTION__

## Project layout

- `src/main.yom` — starter program and a passing test.
- `README.md` — quick commands for this project.
- `AGENTS.md` — this guide.

`src/main.yom` is the program entry point. Single-file projects need no
manifest; to add local project modules, create a `yom.toml` with
`[dependencies]` path entries and use `import name` (see the installed
`TOOLCHAIN.md` and `ADR-010.md`). Keep new behavior covered by
`test "...":` declarations in the same source file unless the project owner
asks for another layout.

## Commands

Run these from the project root with the installed `yom` executable on
`PATH`:

```text
yom check src/main.yom
yom test src/main.yom
yom run src/main.yom
yom build src/main.yom -o hello
```

On Windows use an `.exe` suffix for an executable you want to launch
directly, for example `yom build src/main.yom -o hello.exe`. Building and
running programs invokes the host C linker driver: `cc` on Linux x86-64 or
`cl.exe` from Visual Studio Build Tools on Windows. Yom automatically finds
a standard Visual Studio/Build Tools installation and initializes its x64
MSVC environment when `YOM_CC` is unset, so a normal PowerShell or Command
Prompt works. `yom check` does not link; `yom test`, `yom run` and
`yom build` do. Use `yom --help` or `yom <command> --help` for CLI usage.

## Language and ownership essentials

In the rules below, documentation file names such as `LANGUAGE.md` or
`ADR-021.md` refer to files inside the installed `docs/` directory described
above.

- Indentation uses four spaces per level; tabs are rejected. Function shape:
  `fn name(value: int) -> int:` with `return` on every non-void path.
  `let` is immutable, `var` is mutable, and `main()` is the program entry.
  See `LANGUAGE.md`, `GRAMMAR.md` and `TYPE_SYSTEM.md`.
- Common types are `int` (signed 64-bit), `bool`, `string`, `buffer`,
  `u8`/signed integer widths, fixed arrays `[T; N]`, structs, enums, and the
  compiler-known `Option[T]` and `Result[T, E]` specializations. Arrays have
  a fixed length; there are no general lists/maps/generics yet.
- Non-Copy values (including `string`, `buffer`, owned structs/enums and
  resources) move on assignment/argument passing/return. At call sites use
  `mut name` to loan a mutable binding and `move name` to transfer an owned
  value where a parameter requires it. `clone(value)` makes an explicit deep
  copy when both values are genuinely needed. Read parameters are borrowed
  for the call, and values are dropped exactly once on every normal exit.
  `resource` declarations with `fn close(mut self) -> void` close at scope
  end, and `with name = acquire():` scopes cleanup explicitly. See
  `MEMORY_MODEL.md`, `ADR-021.md` and `ADR-023.md`.
- Contracts are runtime checks: `requires`/`ensures` clauses (including
  multiline clauses, `old(...)` captures and `Result.Ok:`/`Result.Err:`
  guards) must stay pure and stay enabled. Do not remove or weaken a contract
  to make a program pass; fix the call or the invariant. See `CONTRACTS.md`.
- Fallible I/O/parsing returns `Result[T, InputError]`. Every outcome must be
  handled with `match`, returned/transferred, propagated with `?`, or
  explicitly acknowledged with `discard_result(value)`; silently dropping it
  is `E2025`. `?` preserves a matching `InputError`. Search helpers return
  `Option[T]`; match `Option.Some`/`Option.None` instead of inventing
  sentinels. See `ADR-018.md` and `ADR-019.md`.
- Standard library imports come only from the bundled explicit catalog, for
  example `import std.math`, `import std.string`, `import std.io`,
  `import std.convert` or `import std.testing`. The preview exposes 20
  modules; check `STDLIB.md`, `stdlib/*.md` and `DIAGNOSTICS.md` for exact
  signatures and failure behavior. Project-local imports use the nearest
  `yom.toml` `[dependencies]` path entries and never search the current
  directory. Use `std.env` for arguments after `yom run FILE --` and
  environment lookup, `std.fs` for bounded UTF-8 text files, and `std.json`
  for owned JSON values. Use `std.process` with an absolute executable
  path and an `Arguments` list. Handle launch errors and exit status separately.
- Diagnostics use stable codes such as `E2001` (use after move), `E2005`
  (type mismatch), `E2010` (invalid call), `E2025` (unhandled Result) and
  `E2024` (unknown module/export). Read the full diagnostic and the referenced
  documentation rather than guessing a workaround.

## Working rules for coding agents

1. Read the bundled documentation above before changing language-level
   behavior, ownership, contracts or standard-library usage.
2. Make the smallest focused edit in `src/main.yom`; keep names and output
   deterministic and easy for a human to review.
3. Run `yom check src/main.yom`, `yom test src/main.yom` and, when behavior
   changed, `yom run src/main.yom` after edits. Fix every error; do not silence
   tests, delete `requires`/`ensures` checks or use `discard_result` to hide a
   real failure.
4. If a feature is missing (for example generics or async),
   report that limitation and ask the owner instead of inventing syntax or
   bypassing the compiler.
5. Do not edit installed Yom documentation; treat it as read-only reference.
