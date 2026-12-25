# Yom

Yom is a statically typed, native-compiled programming language: Python-like
readability, Rust-inspired safety, Go-like build and deployment. The design
baseline lives in [`docs/`](docs/README.md); `docs/ADR-001.md` defines the ODARC
memory architecture and `docs/LANGUAGE.md` / `docs/GRAMMAR.md` govern source
syntax.

**Status: Phase 0 approved.** All 11 Phase 0 tasks (P0.01-P0.11) are complete
and the P0 gate is approved (`planning/progress.json`: `completed: 11`,
`phase_gates.P0: "approved"`). Independent review is in
`docs/phase-0/REVIEW-INDEPENDENT.md`; its documentation findings are resolved
in `docs/ARCHITECTURE.md`, `docs/phase-0/PLAN.md`, `docs/ADR-003.md` and the
planning ledger. There is no lexer, parser, type checker, code generator or
runtime yet. The CLI exposes help, version and the documented command
structure; all compiler commands return an explicit "not implemented"
diagnostic instead of reporting success. Phase 1 (lexer/parser/types/MIR/
Cranelift/CLI) is ready to start but has not been started.

## Workspace

| Crate | Purpose |
|---|---|
| `crates/yom-source` | `SourceFile`/`SourceMap` loading, `SourceId`, byte `Span`/`SourceSpan`, 1-based Unicode-scalar `LineColumn` mapping, `SourceError` |
| `crates/yom-diagnostics` | Stable `DiagnosticCode`s, `Diagnostic`/`Severity`/`Fix`, human renderer, schema-version-1 JSON renderer |
| `crates/yom-lexer` | Phase 0 scaffold only; the lexer is Phase 1 work |
| `crates/yom-cli` | `yom` binary and testable `yom_cli::run` library entry point |
| `crates/yom-test-support` | Internal (`publish = false`) snapshot assertion helper for tests |

Every crate sets `unsafe_code = "forbid"` through workspace lints. Compiler
crates never depend on `yom-cli`.

Supporting files:

- `examples/hello.yom` — core-grammar example from `docs/LANGUAGE.md` (review
  fixture, not compiled yet).
- `fixtures/grammar/` — Phase 0 core-grammar fixture corpus (`manifest.json`,
  6 accept and 10 reject fixtures, README) validated by
  `crates/yom-source/tests/grammar_fixtures.rs`.
- `docs/phase-0/PLAN.md` — specification review, contradictions, task
  breakdown, dependency justification and acceptance test plan (includes
  roadmap reconciliation).
- `docs/phase-0/REVIEW.md` — Phase 0 review report, review-finding resolutions
  and Phase 0 approval record.
- `docs/phase-0/REVIEW-INDEPENDENT.md` — independent Phase 0 review evidence.
- `docs/PHASES.md` — adopted Phase 0-9 roadmap (195 work packages and gates).
- `docs/AGENTS.md` — role and governance rules.
- `docs/ADR-002.md` — Phase 0 memory semantics freeze (copy/move/borrow/drop
  invariant IDs and validation obligations).
- `docs/ADR-003.md` — accepted Phase 0 baseline decisions (unimplemented command
  exit code, diagnostic JSON schema v1, diagnostic code ranges, newline/Unicode
  mapping).
- `docs/ARCHITECTURE.md` — compiler pipeline, crate interfaces and acyclic
  dependency graph.
- `planning/` — task ledger: `roadmap.json`, `progress.json`,
  `task.schema.json`, and `phase-00/P0.01.json` … `phase-09/P9.16.json`.
- `.github/workflows/ci.yml` — Linux CI: format check, clippy, debug build/test
  and release build/test.
- `.rbuild.json` — remote builder configuration and cargo profiles.

## Building and testing

All compilation and testing runs remotely through
[`rbuild`](AGENTS.md); never run cargo builds or tests locally.

```powershell
rbuild --profile check   # cargo fmt --check + clippy -D warnings + build + test
rbuild --profile fmt     # cargo fmt --all -- --check
rbuild --profile clippy  # cargo clippy --workspace --all-targets -- -D warnings
rbuild --profile test    # cargo test --workspace --locked
rbuild                   # cargo check --workspace --all-targets --locked
```

Run the CLI on the builder:

```powershell
rbuild cargo run --locked -p yom-cli -- --help
rbuild cargo run --locked -p yom-cli -- --version
```

## CLI behavior in Phase 0

- `yom --help`, `yom -h`, `yom help` and `yom <command> --help` exit `0` and
  write to stdout.
- `yom --version` / `yom -V` print `yom 0.1.0` and exit `0`.
- `check`, `build`, `run`, `test` (and the documented later commands `new`,
  `fmt`, `inspect`) are recognized but unimplemented. They emit diagnostic
  `E0001` and exit `2` (no output is written to stdout in human mode and none to
  stderr in `--json` mode).
- Invalid invocations emit diagnostic `E0002` and exit `2`.
- Exit codes follow `docs/TOOLCHAIN.md`: `0` success, `1` user compilation/test
  error (reserved), `2` CLI usage, `3` internal failure.

JSON diagnostics use the schema in `docs/DIAGNOSTICS.md`; the Phase 0 field
details are documented in `docs/phase-0/PLAN.md` and the crate docs of
`yom-diagnostics`.

## Snapshots

Snapshot tests compare checked-in files under `crates/*/tests/snapshots/` using
`yom-test-support`. Line endings are normalized to `\n`. To refresh snapshots
on the builder:

```powershell
rbuild env UPDATE_SNAPSHOTS=1 cargo test --workspace
rbuild --download crates
```

Review the downloaded diff before keeping it.

## License

Apache-2.0 is proposed but pending owner approval (`docs/README.md`); no license
is asserted in the Cargo manifests yet.
