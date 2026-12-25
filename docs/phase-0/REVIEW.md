# Phase 0 Review Report

Date: 2026-12-25
Scope: Phase 0 workspace, foundational infrastructure, and the P0.01-P0.11
roadmap gate artifacts (grammar fixtures, memory semantics freeze, compiler
architecture).
Status: P0.01 and P0.05-P0.11 are approved by independent review (`completed`);
P0.02, P0.03 and P0.04 are implemented and in `review`; proposals P1-P4 are
accepted by Lead for Phase 0. The P0 phase gate awaits independent approval of
P0.02-P0.04 and explicit gate sign-off. Phase 1 has not been started.

Normative sources: `docs/*.md` (including `docs/AGENTS.md`, updated
`docs/PHASES.md`, `docs/ADR-002.md` and `docs/ARCHITECTURE.md`) and root
`AGENTS.md`. The pre-implementation review, contradiction list and task plan
are in `docs/phase-0/PLAN.md`.

## Roadmap reconciliation (P0.01-P0.11)

The `planning/` ledger is authoritative for task state. After the first
independent review approved P0.01 and P0.05-P0.11, those eight tasks are
`completed` (`planning/progress.json` reports `completed: 8` of 195). P0.02,
P0.03 and P0.04 carry their deliverables and are set to `review`; the P0 phase
gate stays `pending` until they pass review and are explicitly approved.

| Task | Title | Ledger status | Evidence / what remains |
|---|---|---|---|
| P0.01 | Specification audit | `completed` | Contradictions C1-C12 recorded in `PLAN.md`; proposals P1-P4 accepted by Lead; review approved |
| P0.02 | Core grammar freeze | `review` | `fixtures/grammar/` manifest + 6 accept / 10 reject fixtures + README; 4 validation tests in `crates/yom-source/tests/grammar_fixtures.rs`; independent approval pending |
| P0.03 | Memory semantics freeze | `review` | `docs/ADR-002.md` freezes `INV-COPY`, `INV-MOVE`, `INV-BORROW`, `INV-DROP`, `INV-INIT`, `INV-SHARED`, `INV-ARENA` with validation obligations; independent approval pending |
| P0.04 | Compiler architecture | `review` | `docs/ARCHITECTURE.md` defines pipeline stages, per-crate interfaces, layered acyclic dependency graph and the `VerifiedMir` safety gate; independent approval pending |
| P0.05 | Repository initialization | `completed` | Private remote `Niceiyke/yom-lang`; clean-checkout GitHub Actions CI passed (runs `51812368822`, `51812640324`) |
| P0.06 | Source management | `completed` | `yom-source` IDs, loading, byte spans, Unicode scalar line/column mapping, Unicode/CRLF suites; cross-map `SourceId` contract documented |
| P0.07 | Diagnostics foundation | `completed` | Stable Phase 0 codes, human/JSON renderers, 6 diagnostic snapshots, spec-example conformance; UTF-8 wording distinguishes byte, multi-byte and truncated sequences |
| P0.08 | CLI foundation | `completed` | Help/version commands, `--` termination for `help`, explicit `E0001`/exit 2 for unimplemented commands, exit-3 write-failure tests; 19 CLI tests |
| P0.09 | Test infrastructure | `completed` | 74 tests (41 unit, 33 integration), 14 snapshots, 4 source fixtures + 16 grammar fixtures, exercised in CI debug and release |
| P0.10 | CI infrastructure | `completed` | `.github/workflows/ci.yml`: fmt, clippy, debug build/test, release build/test with `actions/checkout@v7`; both jobs green |
| P0.11 | Agent workflow | `completed` | `docs/AGENTS.md` and `docs/PHASES.md` governance; root `AGENTS.md` links the planning workflow and rbuild-only validation |

Planning consistency checks performed on 2026-12-25: all 195 task JSON files
parse and satisfy `planning/task.schema.json`; IDs, phases, titles, acceptance
targets and exit gates match `docs/PHASES.md`; `roadmap.json`/`progress.json`
totals and completed counts match the task files; dependencies form a strict
sequential chain (P0.01 has none, the first task of each later phase depends on
the previous phase's final task, all other tasks depend on the preceding task);
`required_phase_gate` is `null` for Phase 0 and the preceding phase for phases
1-9; no cycles or forward references.

## 1. Completed requirements

| # | Requirement | Implementation | Verification |
|---|---|---|---|
| 1 | Rust Cargo workspace | Root `Cargo.toml`: resolver 3, edition 2024, shared package metadata, workspace dependencies, `unsafe_code = "forbid"`, `missing_docs = "warn"`; committed `Cargo.lock` | `cargo build --workspace`, `cargo metadata` build in gate |
| 2 | Initial crates `yom-cli`, `yom-source`, `yom-diagnostics`, `yom-lexer` | `crates/yom-cli` (lib + `yom` bin), `crates/yom-source`, `crates/yom-diagnostics`, `crates/yom-lexer` (Phase 0 scaffold); internal `crates/yom-test-support` (`publish = false`) | Workspace build/clippy/test |
| 3 | Source file loading and identifiers | `yom_source::SourceId` (sequential, map-scoped), `SourceFile::new`, `SourceMap::{add_file, load_file, file, files}`, `SourceError::{Io, InvalidUtf8}` with offsets; failed loads do not modify the map | Unit tests `file.rs`, `map.rs`, `error.rs`; integration `source_loading.rs` (valid, missing, invalid UTF-8, truncated UTF-8, CRLF, Unicode, example fixture) |
| 4 | Byte-based spans and line/column mapping | `Span` (half-open byte range, invariant `start <= end`, private fields), `SourceSpan` (file + span), `LineColumn` (1-based line/scalar column), `SourceFile::{line_column, line_text, line_start, span, contains}` | Unit tests `span.rs`, `file.rs`; integration `source_loading.rs`; snapshot tests exercising locations and carets |
| 5 | Structured diagnostics with stable codes | `DiagnosticCode` newtype + catalog `E0001`, `E0002`, `E0100`, `E0101`, `E0102`; `Severity`, `Applicability`, `RelatedDiagnostic`, `Fix`, `Diagnostic`, `Diagnostic::from_source_error` | Unit tests `code.rs`, `diagnostic.rs` (format, uniqueness, builder, error conversion); snapshots |
| 6 | Human-readable and JSON output | `render_human` (header, location, source line + caret, related notes, help/fix lines, blank line between diagnostics) and `render_json` (schema version 1 envelope, stable key order, compact UTF-8, one trailing newline) | Snapshot tests + `serde_json` parse-back, escaping tests, Unicode column test, spec-example conformance test |
| 7 | CLI structure for check, build, run, test | `yom_cli::run` dispatch; `Command::{Check, Build, Run, Test, New, Fmt, Inspect}` recognized from `docs/TOOLCHAIN.md`; all unimplemented commands emit explicit `E0001` and exit 2 | Integration `cli.rs`: every command exits 2, writes `E0001` in human mode (stderr) or JSON mode (stdout, empty stderr), positional args never fake success |
| 8 | Version and help commands | `yom --help`/`-h`/`help`, `yom help <command>`, `yom <command> --help` (exit 0, stdout); `yom --version`/`-V` prints `yom 0.1.0` (exit 0); `help` parses options with the same `--` termination as commands | CLI integration tests; snapshot `help.txt`, `command_help_check.txt`, `version.txt`; remote smoke checks |
| 9 | Unit, integration and snapshot testing infrastructure | Unit tests in library modules; integration tests `source_loading.rs`, `grammar_fixtures.rs`, `render.rs`, `cli.rs`; `yom-test-support` snapshot helper with CRLF normalization and `UPDATE_SNAPSHOTS=1`; 14 checked-in snapshots; deterministic fixtures including raw CRLF, invalid UTF-8 bytes and 16 core-grammar fixtures | `cargo test --workspace` (debug and release): 74 tests passed (41 unit, 33 integration) |
| 10 | Formatting, linting and CI checks | `rbuild` profiles `fmt`, `clippy`, `test`, `check` in `.rbuild.json`; `.github/workflows/ci.yml` runs fmt, clippy, debug build/test and release build/test on Linux x86-64; `.gitattributes` protects fixture line endings | `rbuild --profile check`; exact four acceptance commands via rbuild; release build and release tests; rustdoc with warnings denied |

Architectural constraints check:

- **Stable Rust**: edition 2024, no nightly features. Builder toolchain
  `rustc 1.100.1` / `cargo 1.100.1`; local toolchain 1.97.1 was not used for
  builds.
- **JSON for machine-readable config/output**: `.rbuild.json`, diagnostic JSON
  schema version 1.
- **Avoid unnecessary dependencies**: runtime dependencies are only `serde`
  and `serde_json`; no CLI/parser/error/snapshot crates added.
- **No unsafe Rust**: `unsafe_code = "forbid"` workspace lint; no `unsafe`
  anywhere.
- **Preserve spans**: `Span`/`SourceSpan` are copyable, immutable (private
  fields) and carried on diagnostics; renderers never rewrite offsets.
- **Compiler logic independent of CLI**: dependency direction is
  `yom-cli -> yom-diagnostics -> yom-source`; no compiler crate depends on the
  CLI; `yom_cli::run` only parses arguments and renders diagnostics.
- **No garbage collector / ODARC preserved**: no memory-management or runtime
  code was added; `docs/ADR-001.md` and `docs/MEMORY_MODEL.md` are unchanged;
  `docs/ADR-002.md` only codifies their existing invariants for the Phase 0
  freeze.
- **No speculative features**: no lexer tokens, parser, type checker, manifest
  loader, package manager or runtime exists yet.
- **Unimplemented commands fail explicitly**: `E0001`, exit 2, no false
  success.

## 2. Commands run and test results

All commands ran remotely through `rbuild` on the persistent builder container
(`rbuild-rust:1`, `rustc 1.100.1`). The builder initially lacked `rustfmt` and
`clippy`; both were installed into the persistent container with
`rbuild rustup component add rustfmt clippy`.

| Command | Result |
|---|---|
| `rbuild --profile check` | passed (job `20261225T160322Z-b8a032aa903c`) — fmt, clippy `-D warnings`, debug build, full test suite |
| `rbuild cargo fmt --all -- --check` | passed (job `20261225T160343Z-b86f8c13db0a`) |
| `rbuild cargo clippy --workspace --all-targets -- -D warnings` | passed (job `20261225T160359Z-39f11a249ebc`) |
| `rbuild cargo test --workspace` | passed (job `20261225T160415Z-85c5609d6076`) |
| `rbuild cargo build --workspace` | passed (job `20261225T160431Z-c09177d08afc`) |
| `rbuild cargo build --workspace --locked --release` | passed (job `20261225T160047Z-bf61d40bfa86`) |
| `rbuild env 'RUSTDOCFLAGS=-D warnings' cargo doc --workspace --no-deps --locked` | passed (job `20261225T160246Z-9825b0dcdbff`) |
| `rbuild cargo run --locked -p yom-cli -- --help` | passed (job `20261225T160129Z-469e6612df39`); output verified |
| `rbuild cargo run --locked -p yom-cli -- --version` | passed (job `20261225T160129Z-c0b7492fdbf6`); prints `yom 0.1.0` |
| `rbuild --profile test` | passed (job `20261225T155749Z-fccaefbde570`) |
| `rbuild --profile clippy` | passed (job `20261225T160230Z-3a1d708d61a7`) |
| `rbuild --profile fmt` | passed (job `20261225T155955Z-ad64a0286fff`) |
| `rbuild --profile check` (after roadmap reconciliation) | passed (job `20261225T162816Z-ee66c0cc1e55`) |
| `rbuild --profile check` (after review findings and P0.02-P0.04 artifacts) | passed (job `20261225T164750Z-d6791dff98de`) — fmt, clippy `-D warnings`, debug build, 74 tests |
| `rbuild cargo test --workspace --locked --release` | passed (job `20261225T164842Z-32a37eb8fc37`) — 74 tests in release |
| `rbuild env 'RUSTDOCFLAGS=-D warnings' cargo doc --workspace --no-deps --locked` (after changes) | passed (job `20261225T164909Z-c04f29c6e1f5`) |
| GitHub Actions `CI` (push to private `Niceiyke/yom-lang`) | passed — run `51812368822` (initial push), run `51812640324` (`actions/checkout@v7` workflow update), run `51817793782` (review fixes + remaining Phase 0 artifacts, debug tests and release build/test) |

Test inventory from `cargo test --workspace` (74 passed, 0 failed, 0 ignored;
identical counts in `--release`):

| Crate | Unit | Integration | Snapshot files | Notes |
|---|---|---|---|---|
| `yom-cli` | 7 | 12 | 8 (`tests/snapshots/`) | Binary spawning, exit codes, stdout/stderr separation, JSON parse-back, help `--` termination, exit-3 write-failure tests |
| `yom-diagnostics` | 12 | 10 | 6 (`tests/snapshots/`) | Model, catalog, renderers, escaping, Unicode columns, spec example, UTF-8 error wording variants |
| `yom-source` | 20 | 11 | — (4 source + 16 grammar fixtures) | Spans, line/column, Unicode, CRLF, loading, errors, example fixture; 4 tests validate `fixtures/grammar/` manifest/corpus |
| `yom-test-support` | 2 | 0 | — | Newline normalization |
| `yom-lexer` | 0 | 0 | — | Scaffold only |

Failures encountered and fixed during implementation (all now green):
`json.rs` lifetime elision on `JsonSpan::new`; moved `String` in a diagnostics
test; line-number gutter alignment for two-digit lines in human output; an
integration test that matched the comment emoji instead of the line-3 emoji
and miscounted the trailing empty line; clippy `len_zero` in the grammar
fixture test. `rbuild --profile check` initially failed because `bash -lc` did
not inherit cargo's `PATH`; changed the profile to `bash -c`.

## 3. Architectural decisions

Implemented decisions:

1. **Source model (`yom-source`)**: immutable `SourceFile` with precomputed
   `line_starts`; IDs allocated sequentially from 0 per `SourceMap`;
   half-open byte `Span` with enforced `start <= end`; `SourceSpan` pairs file
   and span. Loading reads bytes and validates UTF-8 before adding anything to
   the map. `line_text` strips `\n`/`\r\n` for display without changing offsets.
2. **Diagnostics (`yom-diagnostics`)**: pure renderers take `&[Diagnostic]` and
   `&SourceMap`; `render_json` uses manual `serde::Serialize` implementations
   for deterministic field order without derive/proc-macro compilation. The
   spec example renders byte-for-byte (`json_basic.json` / unit assertion).
   Unresolvable span file IDs render as `<unknown>` rather than panicking.
3. **CLI (`yom-cli`)**: testable `yom_cli::run(args, stdout, stderr) -> ExitCode`
   with a thin `main.rs`. Help/version go to stdout; human diagnostics go to
   stderr; JSON diagnostics go to stdout only; logs never go to stdout. Options
   after `--` are positional and `--json` is only honored before `--` for both
   commands and `help`; `yom help --bogus` reports an unknown option.
   `yom_cli::run` maps stream write failures to exit 3 (unit-tested for help,
   human diagnostics and JSON diagnostics).
4. **Snapshot testing**: `yom-test-support` provides
   `assert_snapshot(dir, name, actual)` with LF normalization, readable
   mismatch output and `UPDATE_SNAPSHOTS=1`; snapshots live beside the tests
   that own them.
5. **rbuild workflow**: `.rbuild.json` uses `rbuild-rust:1`, persistent
   `rbuild-cargo-home` and `rbuild-yom-target` volumes, `--locked` commands and
   `fmt`/`clippy`/`test`/`check` profiles. `AGENTS.md` was updated from the
   stale npm/TypeScript workflow to the cargo/rbuild workflow, including
   builder component installation and remote file-ownership notes.
6. **Dependencies**: `serde = "=1.0.230"` and `serde_json = "=1.0.157"` are
   pinned in `Cargo.toml` and locked in `Cargo.lock` (transitive: `serde_core`,
   `itoa`, `memchr`, `zmij`). `Cargo.lock` also lists `serde_derive` and its
   proc-macro dependencies because `serde_core` references them behind an
   impossible `cfg(any())`; they are not compiled for normal targets (confirmed
   by the build output). No crate uses a build script.
7. **Repository and CI**: the workspace is private at
   <https://github.com/Niceiyke/yom-lang> with `origin` configured. The CI
   workflow has a `check` job (fmt, clippy `-D warnings`, debug build, tests)
   and a `release-build` job (release build and `cargo test --release`), both on
   `ubuntu-latest` with stable Rust and `actions/checkout@v7`; the v7 workflow
   passed in run `51812640324` (the earlier run `51812368822` used
   `actions/checkout@v4`). `.gitattributes` keeps source/snapshots LF and marks
   the CRLF and invalid-UTF-8 fixtures as binary (`-text`).
8. **Grammar freeze fixtures (P0.02)**: `fixtures/grammar/manifest.json` lists
   16 fixtures (6 `accept`, 10 `reject`) covering indentation, statements,
   expressions, precedence, postfix chains, strings and lexical rules of the
   core EBNF. `crates/yom-source/tests/grammar_fixtures.rs` validates the
   corpus in Phase 0 (schema, uniqueness, UTF-8 loading, four-space
   indentation, declared defects); Phase 1 lexer/parser tests must consume the
   same manifest for accept/reject assertions.
9. **Memory semantics freeze (P0.03)**: `docs/ADR-002.md` records stable
   invariant IDs (`INV-COPY`, `INV-MOVE`, `INV-BORROW`, `INV-DROP`, `INV-INIT`,
   `INV-SHARED`, `INV-ARENA`) with roadmap validation obligations; it codifies
   `ADR-001`/`MEMORY_MODEL.md`/`TYPE_SYSTEM.md` without changing semantics.
10. **Compiler architecture freeze (P0.04)**: `docs/ARCHITECTURE.md` documents
    the pipeline, per-crate interfaces, an eleven-layer acyclic dependency
    graph (every edge points to a lower layer), runtime isolation and the
    `VerifiedMir` safety gate that prevents codegen from consuming raw MIR.
11. **Source ID contract**: `SourceId` is explicitly documented as map-local
    (not globally unique); `SourceMap::file` explains that an in-range index
    from another map resolves to this map's file at that index, so callers must
    never mix IDs across maps.

Proposals accepted by Lead for Phase 0 (2026-12-25; details in `PLAN.md`
C2-C5):

- **P1 — exit code for unimplemented commands**: `E0001` exits with code 2
  (CLI usage), because `docs/TOOLCHAIN.md` defines no dedicated code.
- **P2 — JSON schema details**: `severity` is `error`/`warning`/`note`; `span`
  is always present and is `{file,start,end}` or `null`; `related` entries are
  `{message,span}`; `fixes` entries are `{message,span,replacement,applicability}`
  with `machine_applicable`/`maybe_incorrect`/`unspecified`; compact UTF-8 with
  stable key order and one trailing newline.
- **P3 — diagnostic code ranges**: `E0xxx` driver/CLI/source, `E1xxx`
  lexer/parser, `E2xxx` types/ownership (`E2001` reserved for use-after-move),
  `E9xxx` internal. Phase 0 allocates only `E0001`, `E0002`, `E0100`, `E0101`,
  `E0102`.
- **P4 — newline/Unicode mapping**: `\n` is the only line break (CRLF: `\r`
  stays on the preceding line); 1-based lines with a trailing empty line after
  a final `\n`; columns count Unicode scalar values (combining marks count
  separately, no graphemes); mid-scalar offsets floor to scalar start;
  out-of-range offsets clamp to EOF for mapping only.

## 4. Known limitations

- **No compiler yet**: `yom-lexer` is intentionally an empty crate (docs only);
  there is no lexer, parser, AST, type checker, MIR, codegen, runtime or driver
  crate. `check`/`build`/`run`/`test` return `E0001` by design.
- **No manifest/package handling**: `yom.json`, `yom.lock.json`, `yom new`,
  `fmt`, `inspect` and query envelopes are deferred (C11, C12).
- **Diagnostic catalog is minimal**: only Phase 0 codes exist. `Severity::
  Warning`/`Note` and arbitrary codes (`W0001`/`N0001` in renderer tests) are
  supported by the model but not yet registered as stable codes.
- **Human output is not a stable interface**: only JSON schema v1 and
  diagnostic codes are stable; caret alignment assumes one terminal column per
  Unicode scalar, so wide CJK/emoji or combining marks can look visually
  misaligned even though the reported column and byte span are correct.
- **Unicode identifiers** are not implemented (language spec keeps identifiers
  ASCII initially); Unicode handling in Phase 0 covers UTF-8 loading and
  scalar-based columns.
- **Toolchain version**: builder uses stable 1.100.1 while the latest stable is
  1.101.0; CI tracks `stable`. No `rust-toolchain.toml` or MSRV is declared.
- **Snapshot updates on the builder** require downloading the changed snapshot
  files and reviewing them; the workflow is documented in `README.md` and
  `AGENTS.md`.
- **License**: Apache-2.0 is proposed pending owner approval, so Cargo
  manifests omit `license`.

## 5. Remaining blockers and decisions before Phase 1

1. **Independent review of P0.02-P0.04**: these three tasks are delivered and in
   `review`; P0.01 and P0.05-P0.11 are approved (`completed`, 8/195 in
   `planning/progress.json`).
2. **P0 phase gate approval**: once P0.02-P0.04 pass review, the Lead/owner must
   explicitly approve the P0 phase gate (currently `pending` in
   `planning/progress.json`) before Phase 1 starts. Proposals P1-P4 are
   accepted by Lead for Phase 0.
3. **Spec cleanups and roadmap gaps** (not blocking the P0 artifacts, required
   before the affected phases):
   - `LANGUAGE.md` sentence about required return annotations should be clarified
     to "return annotation optional, omitted means void" (matches `GRAMMAR.md`);
     license approval (Apache-2.0).
   - Extended-grammar gaps (generic bracket types such as
     `Shared[T]`/`Option[T]`/`Result[T,E]` cannot yet be expressed by
     `type = IDENT`; `match`, `for`, `with`, `?`, `unsafe`, `parallel`,
     `resource`, `extern "C"` lack formal core grammar) must be resolved before
     the phases that need them.
   - Roadmap additions needing spec/ADR updates before their phase: P4.17 cycle
     diagnostics, P5.19/P5.20 Git dependencies and lockfile (package registry
     protocol is an open design gate).
   - The 195 JSON work orders are starter templates: they lack task-specific
     `allowed_files`, `inputs`/`outputs`, fixtures and unresolved-semantics notes
     (and `task.schema.json` has no fields for them). Lead must refine each work
     order before implementation, as required by `docs/PHASES.md`.
4. **Phase 1 work is intentionally unstarted**: lexer/tokens (INDENT/DEDENT,
   escapes, span preservation), parser/AST, type checker, MIR, Cranelift,
   runtime and real CLI commands await approval of the Phase 0 gate.

## 6. Independent review findings and resolutions

The independent review approved P0.01 and P0.05-P0.11 with no blocking defects
and six findings; all six are resolved:

| # | Finding | Resolution | Verification |
|---|---|---|---|
| 1 | CI release job built but did not test release mode (`TESTING.md` requires debug/release) | Added `cargo test --workspace --locked --release` to the `release-build` job (now "release build and test") | `rbuild cargo test --workspace --locked --release` passed (74 tests); CI job updated |
| 2 | `yom help` ignored `--` positioning and mislabelled `--bogus` as an unknown command | `dispatch_help` now parses options with the same `--` termination as commands; `--bogus` reports unknown option, `help -- --json` treats `--json` as a help target (unknown command) | New CLI integration test `help_command_terminates_options_with_double_dash`; remote smoke check |
| 3 | `SourceId` lookup could not detect IDs from another `SourceMap` despite "if it belongs to this map" wording | Documented the map-local contract on `SourceId`, `SourceMap::file` and `SourceFile::contains`: IDs are not globally unique, never mix them across maps | Doc tests compile under `-D warnings` rustdoc; review of API docs |
| 4 | Invalid-UTF-8 diagnostic always said "invalid byte at offset" regardless of `error_len` | Message now distinguishes a single invalid byte, an N-byte invalid sequence (`Some(n > 1)`) and an incomplete sequence at end of input (`None`) | Unit tests for `Some(1)`, `Some(3)` and `None` |
| 5 | Exit code 3 path (stream write failure) had no test | Added `write_failure_on_help_returns_internal_exit_code`, `write_failure_on_human_diagnostic_returns_internal_exit_code` and `write_failure_on_json_diagnostic_returns_internal_exit_code` unit tests | `yom-cli` unit tests (7 total) |
| 6 | Review evidence cited run `51812368822`, which used `actions/checkout@v4`, for the v7 workflow | Report now cites run `51812640324` for the `actions/checkout@v7` workflow and keeps `51812368822` only as the initial-push run | This report; GitHub Actions run `51812640324` verified green |
