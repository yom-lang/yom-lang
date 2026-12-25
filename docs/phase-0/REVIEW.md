# Phase 0 Review Report

Date: 2026-12-25
Scope: Phase 0 only — compiler workspace and foundational infrastructure.
Status: implemented and verified; awaiting Lead/owner review. Phase 1 has not
been started.

Normative sources: `docs/*.md` and `AGENTS.md`. The pre-implementation review,
contradiction list and task plan are in `docs/phase-0/PLAN.md`. The decisions
below marked **proposal** need owner/Lead confirmation during this review.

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
| 8 | Version and help commands | `yom --help`/`-h`/`help`, `yom help <command>`, `yom <command> --help` (exit 0, stdout); `yom --version`/`-V` prints `yom 0.1.0` (exit 0) | CLI integration tests; snapshot `help.txt`, `command_help_check.txt`, `version.txt`; remote smoke checks |
| 9 | Unit, integration and snapshot testing infrastructure | Unit tests in library modules; integration tests `source_loading.rs`, `render.rs`, `cli.rs`; `yom-test-support` snapshot helper with CRLF normalization and `UPDATE_SNAPSHOTS=1`; 14 checked-in snapshots; deterministic fixtures including raw CRLF and invalid UTF-8 bytes | `cargo test --workspace`: 64 tests passed (36 unit, 28 integration) |
| 10 | Formatting, linting and CI checks | `rbuild` profiles `fmt`, `clippy`, `test`, `check` in `.rbuild.json`; `.github/workflows/ci.yml` runs fmt, clippy, debug build/test and release build on Linux x86-64; `.gitattributes` protects fixture line endings | `rbuild --profile check`; exact four acceptance commands via rbuild; release build |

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
  code was added; `docs/ADR-001.md` and `docs/MEMORY_MODEL.md` are unchanged.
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

Test inventory from `cargo test --workspace` (64 passed, 0 failed, 0 ignored):

| Crate | Unit | Integration | Snapshot files | Notes |
|---|---|---|---|---|
| `yom-cli` | 4 | 11 | 8 (`tests/snapshots/`) | Binary spawning, exit codes, stdout/stderr separation, JSON parse-back |
| `yom-diagnostics` | 10 | 10 | 6 (`tests/snapshots/`) | Model, catalog, renderers, escaping, Unicode columns, spec example |
| `yom-source` | 20 | 7 | — (4 fixtures) | Spans, line/column, Unicode, CRLF, loading, errors, example fixture |
| `yom-test-support` | 2 | 0 | — | Newline normalization |
| `yom-lexer` | 0 | 0 | — | Scaffold only |

Failures encountered and fixed during implementation (all now green):
`json.rs` lifetime elision on `JsonSpan::new`; moved `String` in a diagnostics
test; line-number gutter alignment for two-digit lines in human output; an
integration test that matched the comment emoji instead of the line-3 emoji
and miscounted the trailing empty line. `rbuild --profile check` initially
failed because `bash -lc` did not inherit cargo's `PATH`; changed the profile
to `bash -c`.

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
   stderr; JSON diagnostics go to stdout only; logs never go to stdout. Unknown
   options after `--` are positional; `--json` is only honored before `--`.
   `yom_cli::run` maps stream write failures to exit 3.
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
7. **CI**: `.github/workflows/ci.yml` has a `check` job (fmt, clippy `-D
   warnings`, debug build, tests) and a `release-build` job, both on
   `ubuntu-latest` with stable Rust. `.gitattributes` keeps source/snapshots LF
   and marks the CRLF and invalid-UTF-8 fixtures as binary (`-text`).

Proposals awaiting Lead/owner confirmation (details in `PLAN.md` C2-C5):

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
- **CI workflow has not run on GitHub**: a local git repository was initialized
  and Phase 0 committed as `adc080b`, but no remote is configured, so the
  workflow was not executed by GitHub Actions. Its steps are the same commands
  verified through rbuild, plus a release build.
- **Toolchain version**: builder uses stable 1.100.1 while the latest stable is
  1.101.0; CI tracks `stable`. No `rust-toolchain.toml` or MSRV is declared.
- **Snapshot updates on the builder** require downloading the changed snapshot
  files and reviewing them; the workflow is documented in `README.md` and
  `AGENTS.md`.
- **License**: Apache-2.0 is proposed pending owner approval, so Cargo
  manifests omit `license`.

## 5. Remaining blockers and decisions for Phase 1

1. **Phase 0 sign-off**: Lead/owner acceptance of this report and proposals
   P1-P4.
2. **Phase 0 gate items from `docs/PHASES.md`** ("Freeze core grammar, ADR,
   workspace; review examples and ownership rules"):
   - confirm the core EBNF in `docs/GRAMMAR.md` and the example in
     `examples/hello.yom` as the frozen foundation;
   - confirm `ADR-001` ODARC baseline and ownership-rule review;
   - resolve the open extended-grammar gaps (generic bracket types such as
     `Shared[T]`/`Option[T]`/`Result[T,E]` cannot yet be expressed by
     `type = IDENT`; `match`, `for`, `with`, `?`, `unsafe`, `parallel`,
     `resource`, `extern "C"` lack formal core grammar) before the phases that
     need them.
3. **Spec cleanups**: `LANGUAGE.md` sentence about required return annotations
   should be clarified to "return annotation optional, omitted means void"
   (matches `GRAMMAR.md`); license approval (Apache-2.0).
4. **Repository/CI activation**: push commit `adc080b` (or its successor after
   review edits) to the hosting remote and observe the first green GitHub
   Actions run.
5. **Phase 1 work is intentionally unstarted**: lexer/tokens (INDENT/DEDENT,
   escapes, span preservation), parser/AST, type checker, MIR, Cranelift,
   runtime and real CLI commands await acceptance of Phase 0.
