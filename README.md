# Yom

Yom is a statically typed, native-compiled programming language: Python-like
readability, Rust-inspired safety, Go-like build and deployment. The design
baseline lives in [`docs/`](docs/); `docs/ADR-001.md` defines the ODARC
memory architecture, `docs/LANGUAGE.md` / `docs/GRAMMAR.md` govern source
syntax, and `docs/CONTRACTS.md` / `docs/ADR-002.md` govern native Design by
Contract.

## Developer preview

The **Yom v0.1.0-alpha.4** developer preview supports native Linux x86-64 GNU
and Windows x86-64 MSVC. It adds practical applications on top of Alpha 3:
multi-file local projects (`yom.toml` path dependencies), command-line
arguments and environment lookup (`std.env`), bounded UTF-8 text files
(`std.fs`), owned JSON values (`std.json`), direct and interactive child
processes (`std.process`), and trusted project-aware editor diagnostics.
Alpha 3's single-file formatting (`yom fmt`) and live language server
(`yom lsp`) are retained for the manually installable VS Code extension
(`yom-0.3.0.vsix`), supplied separately from the compiler archive.
See [Getting started](docs/GETTING_STARTED.md) for installation, linker
prerequisites, the VSIX install and clean-install checks; [release
notes](docs/releases/v0.1.0-alpha.4.md) for what is included and known
limitations; the [VS Code extension README](editors/vscode/README.md) for
editor commands, live features, settings and troubleshooting; and the [AI
agent guide](docs/AI_AGENTS.md) (bundled as `AGENTS.md` in the release
archive) for rules and documentation references used by coding agents.
`yom new <DIRECTORY>` creates a starter project with its own `AGENTS.md`
referencing the installed documentation. The extension is not distributed
through the Marketplace; install it from the release VSIX after verifying
its checksum.

## Start here

- [Yom Core v0.1](docs/CORE.md) — the language and its memory rules.
- [Working plan](docs/WORKING_PLAN.md) — Alpha 4 practical applications, parallel work and later milestones.
- [Current work](planning/CURRENT.md) — active tasks, blockers and gates.

For historical context, P1.01-P1.30 are
`completed` in `planning/phase-01/`; see `docs/phase-1/REVIEW.md` for the
implementation, validation and approval report and
`docs/phase-1/REVIEW-INDEPENDENT.md` / `docs/phase-1/REVIEW-RECHECK.md` for the
independent review and re-review. Independent review evidence for P0.12 is in
`docs/phase-0/CONTRACTS_REVIEW.md`; Phase 0 review evidence is in
`docs/phase-0/REVIEW.md` and `docs/phase-0/REVIEW-INDEPENDENT.md`.

The Phase 1 native pipeline is implemented: indentation-aware lexer, parser and
error recovery, AST, name resolution/scopes, primitive type checker with
contextual literal typing, typed HIR, CFG MIR with verifier (`VerifiedMir`),
reference MIR interpreter, pinned Cranelift 0.139.1 x86-64 Linux and Windows
object emission, minimal embedded C-shim runtime, driver/linker, CLI `check` / `build`
/ `run` / `test` and isolated subprocess test runner. Native Design by Contract
`requires` / `ensures` clauses (with contextual `result`, purity/type checks,
runtime pre/postcondition checks and exact clause-kind/function/span fatal
lines) were implemented in Phase 1 (where `old` and `invariant` were reserved
and rejected with `E1107`); Phase 2 implements structure/loop invariants,
`invariant failed` traps, and `old(...)` scalar entry capture per
`docs/phase-2/REVIEW.md`.

## Workspace

| Crate | Purpose |
|---|---|
| `crates/yom-source` | `SourceFile`/`SourceMap` loading, `SourceId`, byte `Span`/`SourceSpan`, 1-based Unicode-scalar `LineColumn` mapping, `SourceError` |
| `crates/yom-diagnostics` | Stable diagnostic codes, `Diagnostic`/`Severity`/`Fix`/`RelatedDiagnostic`, human renderer, schema-v1 JSON renderer |
| `crates/yom-lexer` | Indentation-aware lexer (INDENT/DEDENT, newlines in delimiters, comments, string escapes, contract keywords), diagnostics E1001-E1008 |
| `crates/yom-ast` | Pure syntax nodes with spans, including contract clauses |
| `crates/yom-parser` | Module/function/test/statement/expression parser, contract prefix grammar, recovery |
| `crates/yom-resolve` | Symbol tables, scopes, shadowing, name resolution, contract `result` scope |
| `crates/yom-types` | Primitive layouts/ranges/checked arithmetic, inference/type checking, contract purity/bool rules |
| `crates/yom-hir` | Typed HIR with resolved symbols, types, call targets, contract owner/ordinal/span metadata |
| `crates/yom-mir` | CFG MIR, ownership validation consumer, verifier -> opaque `VerifiedMir`, reference interpreter, contract/invariant/old lowering |
| `crates/yom-ownership` | Path-sensitive move, initialization, aggregate-part and borrowed-escape validation over MIR CFGs (`E2001`/`E2015`/`E2016`) |
| `crates/yom-codegen` | Cranelift x86-64 Linux and Windows ELF/COFF object emission from `VerifiedMir` only |
| `crates/yom-runtime` | Minimal runtime C shim embedded as a static archive (printing, traps, allocator/counters/leak check, strings, buffers, descriptor clone/drop) |
| `crates/yom-driver` | Pipeline orchestration, linking with the system `cc`/`cl.exe` driver, test subprocess runner |
| `crates/yom-cli` | `yom` binary and testable `yom_cli::run` library entry point |
| `crates/yom-test-support` | Internal (`publish = false`) snapshot assertion helper for tests |

Every production crate forbids `unsafe_code` through workspace lints; the
runtime C shim's C ABI invariants are documented in `src/runtime.c`.

## Fixtures and supporting files

- `examples/hello.yom` - core-grammar example; byte-identical to
  `fixtures/phase-1/valid/hello.yom`, compiled and executed natively in tests
  (prints `Yom` three times and exits 0).
- `fixtures/grammar/` - Phase 0 core-grammar corpus (6 accept, 10 reject).
- `fixtures/contracts/` - P0.12 contract corpus (6 accept, 18 reject, manifest
  with exact expected diagnostic codes and README); consumed by P1.25-P1.27.
- `fixtures/phase-1/` - semantic/native/runtime fixtures for arithmetic,
  factorial, hello, printing, tests, traps and runtime contracts.
- `fixtures/phase-2/` - owned-memory fixtures for structs/methods, owned
  strings, arrays/bounds, buffers, move/init/drop/instrumentation, invariants
  and `old(...)` plus negative diagnostics/traps.
- `docs/phase-0/` - specification audit, review reports, independent review and
  P0.12 contract review.
- `docs/phase-1/PLAN.md` - refined P1.01-P1.30 work orders.
- `docs/phase-1/REVIEW.md` - Phase 1 implementation and validation report.
- `docs/phase-2/PLAN.md` - refined P2.01-P2.18 work orders and notes.
- `docs/phase-2/REVIEW.md` - Phase 2 implementation and validation report
  (pending independent review).
- `docs/ADR-002.md` - Native Design by Contract decision (P0.12 approval).
- `docs/ADR-003.md` - Phase 0 baseline JSON/diagnostic/newline decisions.
- `docs/ADR-004.md` - Phase 1 compiler decisions (crate edges, diagnostic
  catalog, MIR/runtime/CLI behavior).
- `docs/ADR-005.md` - Phase 0 memory semantics freeze (copy/move/borrow/drop
  invariant IDs and validation obligations).
- `docs/ARCHITECTURE.md` - compiler pipeline, crate interfaces and acyclic
  dependency graph.
- `planning/` - task ledger (`roadmap.json`, `progress.json`,
  `task.schema.json`, `phase-00/` .. `phase-09/`).
- [Native CI](.github/workflows/windows-native.yml) - Windows and Linux
  checks for compiler changes. See [workflow triggers](docs/TESTING.md#github-actions-triggers)
  for packaging, benchmarks and manual runs.
- `.rbuild.json` - remote builder configuration and cargo profiles.

## Building and testing

All compilation and testing runs remotely through [`rbuild`](AGENTS.md); never
run cargo builds or tests locally.

```powershell
rbuild --profile check   # cargo fmt --check + clippy -D warnings + build + test
rbuild --profile fmt     # cargo fmt --all -- --check
rbuild --profile clippy  # cargo clippy --workspace --all-targets -- -D warnings
rbuild --profile test    # cargo test --workspace --locked
rbuild cargo test --workspace --locked --release
rbuild env 'RUSTDOCFLAGS=-D warnings' cargo doc --workspace --no-deps --locked
rbuild                   # cargo check --workspace --all-targets --locked
```

Run the CLI on the builder:

```powershell
rbuild cargo run --locked -p yom-cli -- --help
rbuild cargo run --locked -p yom-cli -- --version
rbuild cargo run --locked -p yom-cli -- check fixtures/phase-1/valid/hello.yom
rbuild cargo run --locked -p yom-cli -- run fixtures/phase-1/valid/hello.yom
```

## CLI behavior

- `yom check <FILE> [--json]` lexes, parses, resolves, type-checks and verifies
  MIR. Exit `0` success, `1` user compile/source error, `3` internal error.
- `yom build <FILE> [-o <OUTPUT>] [--json]` emits a native executable for the
  host (default `target/<host-triple>/debug/<stem>`, with `.exe` on Windows).
  Failed compilation or linking never leaves an executable artifact.
- `yom run <FILE> [--json]` builds to a temporary executable, runs it and
  preserves a successful program's exit status `0-255`; a program terminated by
  a trap/signal returns `1`. Program stdout/stderr pass through.
- `yom test <FILE> [--filter <SUBSTRING>] [--json]` compiles and runs each
  selected test in an isolated subprocess in source order, reports human or
  JSON results, and returns `1` if any test fails.
- Compile diagnostics go to human stderr by default, or schema-v1 JSON on
  stdout with `--json`. Successful JSON `check`/`build` emit an empty
  diagnostics envelope. `yom test --json` emits its test report schema.
- `new <DIRECTORY>` creates a new starter project (`src/main.yom`, `README.md`
  and `AGENTS.md`); an existing path is `E0105`, exit `1`.
- `fmt <FILE> [--check] [--json]` formats one file in place (or reports
  differences without writing with `--check`); invalid syntax leaves the file
  untouched. `lsp` serves editor requests over stdio. Trusted projects can
  read manifests and dependencies beneath granted roots and overlay unsaved
  changes. Untrusted and untitled buffers use only their own text.
  `inspect` remains recognized but unimplemented: diagnostic `E0001`, exit
  `2`.
- Invalid invocations emit `E0002`, exit `2`. Exit codes follow
  `docs/TOOLCHAIN.md`: `0` success, `1` user compilation/test error, `2` CLI
  usage, `3` internal failure (plus `yom run` program exit statuses).
- Contracts: `requires`/`ensures` clauses run in interpreter and native builds
  in debug and release; false clauses native-fail with
  `fatal error: <precondition|postcondition> failed in function \`<name>\` at
  line L, column C` and abort after flushing stdout. Checks cannot be disabled.

## Snapshots

Snapshot tests compare checked-in files under `crates/*/tests/snapshots/` using
`yom-test-support`. Line endings are normalized to `\n`. To refresh snapshots
on the builder:

```powershell
rbuild env UPDATE_SNAPSHOTS=1 cargo test --workspace --locked
rbuild --no-sync chown -R 1002:1002 /workspace
rbuild --download crates
```

Review the downloaded diff before keeping it.

## License

Apache-2.0 is proposed but pending owner approval; no license is asserted in
the Cargo manifests yet.
