# Phase 0 Plan — Specification Review and Implementation Plan

Status: Phase 0 working document (non-normative). It records the pre-implementation
review required before code was written. The normative specifications live in
`docs/*.md`; where this document proposes a detail the specifications do not
define, it is marked **proposal** and awaits Lead/owner acceptance. See section 7
for reconciliation with the adopted P0.01-P0.11 roadmap in `docs/PHASES.md` and
the `planning/` task ledger.

Note (contracts update, 2026-12-25): the roadmap was later extended to 219 work
packages by the Native Design by Contract specification (`docs/CONTRACTS.md`,
`docs/ADR-002.md`). The Phase 0 memory semantics freeze previously numbered
ADR-002 is now `docs/ADR-005.md`. Task counts recorded below are from the
Phase 0 approval at that time.

## 1. Specification review

Documents reviewed: `AGENTS.md`, `docs/README.md`, `PHASES.md`, `COMPILER.md`,
`DIAGNOSTICS.md`, `TOOLCHAIN.md`, `TESTING.md`, `GRAMMAR.md`, `LANGUAGE.md`,
`TYPE_SYSTEM.md`, `MEMORY_MODEL.md`, `ADR-001.md`, `DECISIONS.md`,
`CONCURRENCY.md`, `INTEROP.md`, `IR.md`, `MANIFESTO.md`, `RUNTIME.md`,
`STDLIB.md`.

Normative points that constrain Phase 0:

- **Toolchain/process**: stable Rust host compiler, Cargo workspace, pinned
  dependencies, reproducible metadata, Linux x86-64 first. Builds and tests run
  remotely through `rbuild` only. No dates promised; each phase needs green CI,
  examples, negative tests and updated spec.
- **Phase boundary**: Phase 0 delivers the workspace and foundational
  infrastructure. Phase 1 delivers lexer/parser/types/MIR/Cranelift/CLI
  behavior. Therefore no tokens, parser, type checker, compiler driver, runtime
  or language features may be implemented in Phase 0, and CLI commands other
  than help/version must fail explicitly because compilation is not available.
- **Compiler architecture** (`COMPILER.md`): pipeline is source -> tokens -> AST
  -> resolved typed HIR -> CFG MIR -> ownership/borrow validation -> drop
  elaboration -> RC insertion -> verification -> object emission -> link.
  Source spans are retained throughout. Compiler errors never emit an
  executable. No backend may bypass safety passes (not relevant until later
  phases, recorded here so no Phase 0 shortcut is taken).
- **Diagnostics** (`DIAGNOSTICS.md`): stable diagnostic codes, human message,
  structured JSON. UTF-8 byte offsets are half-open. Line/column are 1-based
  Unicode scalar positions. JSON schema version is `1`; the documented example
  carries `code`, `severity`, `message`, `span {file,start,end}`, `related []`,
  `fixes []`. Fixes carry replacement span/text and applicability; never claim a
  speculative repair is safe. JSON output goes to stdout only; logs go to
  stderr.
- **CLI/toolchain** (`TOOLCHAIN.md`): documented commands are `new`, `run`,
  `build`, `check`, `test`, `fmt`, `inspect` (later `add/update/doc/bench/lint`).
  Exit codes: 0 success, 1 user compilation/test error, 2 CLI usage, 3 internal
  failure. JSON output is stdout-only, logs are stderr. `yom.json` manifest and
  lockfile handling are not required for Phase 0 and must not be invented now.
- **Core grammar** (`GRAMMAR.md`): the foundation EBNF subset is the freeze
  candidate (`module`, `import`, `function`, `params`, `param`, `type = IDENT`,
  `test`, `block`, `statement`, `binding`, `assignment`, `expr`). Lexer rules
  include the INDENT/DEDENT stack, blank/comment-only line handling, pending
  DEDENT at EOF and string escapes. Implementation belongs to Phase 1.
- **Language** (`LANGUAGE.md`): `.yom` files are UTF-8; four spaces per
  indentation level, no tabs; `#` comments; identifiers are ASCII initially;
  newline terminates statements outside delimiters; no mandatory GC. Extended
  features (generics, `match`, `for`, `with`, `?`, `unsafe`, `parallel`,
  `async`, `extern "C"`, etc.) are normative intent for later phases.
- **Memory** (`ADR-001.md`, `MEMORY_MODEL.md`): ODARC is the accepted baseline;
  no alternate memory modes, no tracing GC, no cycle collector. Phase 0
  implements none of it; no decision here may contradict it.
- **Testing** (`TESTING.md`): lexer/parser snapshots, negative cases with
  expected codes, deterministic fixtures, CI on Linux x86-64 debug/release. No
  phase is complete with failing conformance tests.
- **Licensing**: Apache-2.0 is proposed but pending owner approval
  (`docs/README.md`), so no Cargo `license` field is asserted in Phase 0.
- **rbuild workflow** (`AGENTS.md`): all cargo commands run on the remote
  builder through `rbuild`; `.rbuild.json` configures the Rust image and
  profiles used for formatting, linting, building and testing.

## 2. Identified contradictions and unresolved decisions

| # | Finding | Impact | Resolution in Phase 0 |
|---|---|---|---|
| C1 | `AGENTS.md` previously described an npm/TypeScript rbuild workflow (`rbuild npm ci`, `tsc`, `dist/cli.js`) while this repository is a Rust workspace with no `package.json` and no `.rbuild.json`. | Build/test instructions were unusable. | Set up `.rbuild.json` for `rbuild-rust:1` with `fmt`, `clippy`, `test`, `check` profiles and rewrote the rbuild section of `AGENTS.md` for cargo. All builds/tests run via rbuild. |
| C2 | `TOOLCHAIN.md` exit codes (0/1/2/3) do not define a code for "recognized command not implemented yet". | Phase 0 commands must fail explicitly without pretending to be user-code errors or crashes. | **Proposal — accepted by Lead for Phase 0 (2026-12-25)**: emit `E0001` and exit `2` (CLI cannot perform the requested invocation). Revisit when commands become real. |
| C3 | `DIAGNOSTICS.md` fixes the JSON example but not: `span` for spanless diagnostics, `severity` vocabulary, `related` entry shape, `fix` JSON shape, field-order/encoding guarantees. | Serialization must be implementable and testable. | **Proposal — accepted by Lead for Phase 0 (2026-12-25), schema_version 1**: `severity` is `error`, `warning` or `note`; `span` is always present and is `{file,start,end}` or `null`; `related` entries are `{message,span}`; `fixes` entries are `{message,span,replacement,applicability}` with applicability `machine_applicable`, `maybe_incorrect` or `unspecified`; JSON is compact, UTF-8, keys in the order shown in the spec example. |
| C4 | Only one diagnostic code is specified, `E2001` ("use after move", an example). No code catalog exists. | "Stable diagnostic codes" need a registry. | **Proposal — accepted by Lead for Phase 0 (2026-12-25)**: `E0xxx` driver/CLI/source loading; `E1xxx` lexer/parser; `E2xxx` types/ownership (keep `E2001` reserved for use-after-move as shown in the spec); `E9xxx` internal errors. Phase 0 allocates only `E0001` unimplemented command, `E0002` invalid CLI invocation, `E0100` source file not found, `E0101` source read failure, `E0102` source is not valid UTF-8. Codes are never reused. |
| C5 | `DIAGNOSTICS.md` does not define line-break bytes, CRLF treatment, combining marks, grapheme clusters, or offsets that fall inside a scalar. | Column mapping must be deterministic and Unicode-correct. | **Proposal — accepted by Lead for Phase 0 (2026-12-25)**: line breaks are `\n` only (CRLF line 2 starts after `\n`; `\r` stays a scalar of the preceding line); lines are 1-based and a trailing `\n` starts a new empty line; columns are 1-based counts of Unicode scalar values (`char`), so combining marks count separately and no grapheme segmentation is attempted; a byte offset inside a scalar floors to that scalar's start; out-of-range offsets clamp to EOF for mapping. Spans themselves are never modified. |
| C6 | `GRAMMAR.md` foundation `type = IDENT` cannot express `Shared[T]`, `Option[T]`, `Result[T,E]` from `TYPE_SYSTEM.md` / `MEMORY_MODEL.md`; `match`, `for`, `with`, `?`, `unsafe`, `parallel`, `resource`, `extern "C"` appear in other specs without complete grammar. | Ambiguity if Phase 0 tried to freeze or lex all syntax. | Phase 0 freezes only the core EBNF as review material and implements no lexer. Extended grammar remains an open design gate (`DECISIONS.md`) to resolve before phases 3-6. Not blocking Phase 0. |
| C7 | `LANGUAGE.md`: "Functions require parameter and return annotations (omitted return means void)" is self-contradictory on the return annotation. | Parser ambiguity in Phase 1. | Interpret as: parameter annotations required, return annotation optional with omitted meaning `void`; this matches `GRAMMAR.md` (`[ "->" type ]`). Reported for spec cleanup; no code affected in Phase 0. |
| C8 | `TOOLCHAIN.md` lists seven commands; Phase 0 requirements only mandate structure for `check`, `build`, `run`, `test`. | Extra commands should neither silently succeed nor look like typos. | Recognize all seven documented commands (`check`, `build`, `run`, `test`, `new`, `fmt`, `inspect`) and return explicit `E0001` errors for each; no command pretends to work. |
| C9 | `PHASES.md` originally scoped Phase 0 as "Freeze core grammar, ADR, workspace; review examples and ownership rules", broader than the workspace/infrastructure objective. The roadmap was subsequently replaced by 11 work packages (P0.01-P0.11) in `docs/PHASES.md`. | Workspace/infrastructure work covers only part of the new Phase 0 gate. | Delivered workspace/infrastructure (P0.01, P0.05-P0.11) and the remaining gate artifacts: grammar fixture corpus (P0.02, `fixtures/grammar/`), memory semantics freeze (P0.03, `docs/ADR-005.md`) and compiler architecture freeze (P0.04, `docs/ARCHITECTURE.md`). P0.02-P0.04 await independent review; no spec semantics were changed. |
| C10 | `docs/README.md` says Apache-2.0 is proposed pending owner approval. | Declaring a license in Cargo metadata would assert unapproved status. | Omit `license` from Cargo manifests; note pending approval in the review report. |
| C11 | `DIAGNOSTICS.md` mentions `yom inspect ... --json` while `TOOLCHAIN.md` says `inspect` arrives later; diagnostic **code** JSON and **query envelope** JSON are different shapes. | Could wrongly implement query envelope in Phase 0. | Phase 0 implements only the diagnostics envelope (`schema_version`, `diagnostics`). Query envelope waits for `inspect`. |
| C12 | `TOOLCHAIN.md` manifest/lockfile (`yom.json`, `yom.lock.json`) and exit code 3 internal failure have no Phase 0 trigger. | Avoid speculative implementation. | No manifest loading, no package manager, no artificial internal-failure path in Phase 0. |

No contradiction blocks Phase 0 implementation. Items C2-C5 are recorded in
`docs/ADR-003.md` as accepted baseline decisions; the grammar/ownership gate
(C9) is addressed by the P0.02-P0.04 artifacts listed in section 7 and passed
independent review.

## 3. Proposed workspace structure

```text
Cargo.toml                     workspace manifest (resolver 3, edition 2024, shared lints)
Cargo.lock                     committed lockfile pinning all dependencies
.rbuild.json                   remote builder config and cargo profiles
.github/workflows/ci.yml       Linux fmt + clippy + build + test (debug and release build)
.gitignore                     /target, build outputs
README.md                      project overview and Phase 0 commands
examples/hello.yom             core-grammar example (review fixture, not compiled yet)
docs/phase-0/PLAN.md           this document
docs/phase-0/REVIEW.md         post-implementation review report
crates/
  yom-source/                  source loading, SourceId, Span, SourceSpan, SourceFile, SourceMap
  yom-diagnostics/             DiagnosticCode, Diagnostic, JSON + human renderers
  yom-lexer/                   Phase 0 scaffold only; lexer starts in Phase 1
  yom-cli/                     `yom` binary + library entry point (help/version/command stubs)
  yom-test-support/            publish=false test helper for snapshot assertions (zero deps)
```

Dependency direction: `yom-diagnostics -> yom-source`; `yom-cli ->
yom-diagnostics, yom-source`; `yom-test-support` is a dev-dependency only.
`yom-lexer` has no dependencies yet and is not depended on by the CLI until
Phase 1. Compiler crates never depend on `yom-cli`.

Workspace lints set `unsafe_code = "forbid"` for every crate; no `unsafe` is
permitted in Phase 0.

### Planned public APIs

- `yom-source`: `SourceId`, `Span` (half-open byte range, `start <= end`),
  `SourceSpan { file, span }`, `LineColumn { line, column }` (both 1-based),
  `SourceFile` (immutable name/text, precomputed line starts, `line_column`,
  `line_text`, `span`), `SourceMap` (`add_file`, `load_file`, `file`, `files`),
  `SourceError` (`Io { path, kind, message }`, `InvalidUtf8 { path,
  valid_up_to, error_len }`).
- `yom-diagnostics`: `DiagnosticCode` newtype + Phase 0 constants, `Severity`,
  `Applicability`, `Fix`, `RelatedDiagnostic`, `Diagnostic`, source-error
  conversion, `render_human`, `render_json` (schema version 1).
- `yom-cli`: `yom_cli::run(args, stdout, stderr) -> ExitCode`; thin
  `src/main.rs`; binary name `yom`; version from `CARGO_PKG_VERSION`.

## 4. Implementation task breakdown

| Task | Spec refs | Scope / allowed files | Inputs -> outputs | Acceptance tests | Depends on |
|---|---|---|---|---|---|
| T0 Workspace + rbuild | COMPILER, AGENTS | `Cargo.toml`, `.rbuild.json`, `.gitignore`, `AGENTS.md`, `.github/workflows/ci.yml` | Repo docs -> buildable workspace and remote gate | `rbuild --print-config`; `rbuild --profile fmt`; CI file syntax | - |
| T1 yom-source | DIAGNOSTICS, LANGUAGE, TESTING | `crates/yom-source/**` | Paths/strings -> `SourceFile`, IDs, spans, line/column, errors | Unit + integration: loading, IDs, spans, ASCII/Unicode/combining/CRLF/EOF, invalid UTF-8 fixture, missing file | T0 |
| T2 yom-diagnostics | DIAGNOSTICS, TOOLCHAIN, TESTING | `crates/yom-diagnostics/**` | Diagnostics + `SourceMap` -> human text / JSON document | Unit + snapshot: code catalog, JSON field order/escaping, parse back with serde_json, human span/no-span, related/fixes, source-error mapping | T1 |
| T3 yom-test-support | TESTING | `crates/yom-test-support/**` | Expected/actual text -> pass or diff panic; update mode | Helper tests (normalization); used by T2/T5 snapshots | T0 |
| T4 yom-lexer scaffold | PHASES, COMPILER | `crates/yom-lexer/**` | - -> compiling crate, no language features | Workspace build; crate docs state Phase 1 scope | T0 |
| T5 yom-cli | TOOLCHAIN, DIAGNOSTICS, PHASES | `crates/yom-cli/**` | argv + streams -> text/JSON, exit codes 0/2 | Integration: --help/-h, --version/-V, help [cmd], cmd --help, stub errors for all documented commands, --json stdout/stderr split, E0002 usage errors, snapshots | T1, T2, T3 |
| T6 Examples + docs | PHASES, GRAMMAR, TESTING | `examples/**`, `README.md`, `docs/phase-0/**` | Specs -> example fixture, plan, review report | Example matches LANGUAGE.md; docs accurate | T1-T5 |
| T7 Verification | AGENTS, TESTING | no source changes except fixes | Workspace -> gate results | `rbuild --profile check` (fmt, clippy -D warnings, build, test); release build; fix all failures | T0-T6 |

Tasks are implemented in order; each is small enough to review independently.

## 5. Dependency justification

| Dependency | Used by | Justification |
|---|---|---|
| `serde` `=1.0.230` | `yom-diagnostics` | Manual `Serialize` implementations for the diagnostics envelope and value types. The derive feature is not enabled. `Cargo.lock` lists `serde_derive` and its proc-macro dependencies only because `serde_core` references them behind an impossible `cfg(any())`; they are not compiled for normal targets. |
| `serde_json` `=1.0.157` | `yom-diagnostics` | Correct JSON string escaping and number/array/object encoding for the required machine-readable output; avoids a hand-rolled JSON writer. Also used in tests to parse the rendered JSON back. |
| `yom-test-support` (workspace, `publish = false`, zero external deps) | dev-dependency of `yom-diagnostics`, `yom-cli` | One shared deterministic snapshot assertion helper instead of duplicating test code or adding `insta` and its dependency tree. |

Rejected/not added: `clap` (hand-written parser is smaller, gives exact control
over exit codes and JSON diagnostics, and Phase 0 has no complex options),
`anyhow`/`thiserror` (small error types implement `Display`/`Error` directly),
`insta` (custom snapshot helper is sufficient), `tempfile` (tests write a
uniquely named file under `std::env::temp_dir()` and remove it, or use
checked-in fixtures). `Cargo.lock` pins transitive crates; manifests pin the
direct versions above. No workspace crate uses a build script or procedural
macro. Pinned upstream dependencies ship their own build scripts (`serde`,
`serde_core`, `serde_json`), while `serde_derive` and other proc-macro crates
are not compiled because the derive feature is disabled.

## 6. Acceptance test plan

| Requirement | Verification |
|---|---|
| 1-2. Cargo workspace with yom-cli, yom-source, yom-diagnostics, yom-lexer | `cargo build --workspace --locked` via rbuild; `cargo metadata` workspace members listed; all crates compile with `unsafe_code = "forbid"`. |
| 3. Source loading and source identifiers | `yom-source` unit tests (`SourceId` allocation, `SourceMap::add_file`/`load_file`/`file`) and integration tests loading checked-in fixtures; missing file -> `SourceError::Io { kind: NotFound }`; invalid UTF-8 -> `InvalidUtf8` with offset; unique sequential IDs. |
| 4. Byte spans and line/column mapping | `Span` unit tests (ordering invariant, half-open containment, empty span); `SourceFile` tests for ASCII, multi-line, EOF, trailing newline, CRLF, out-of-range clamp, span bounds; Unicode tests for 2/3/4-byte scalars, emoji, CJK, combining marks, mid-scalar offsets, column vs byte distinction. |
| 5. Structured diagnostics and stable codes | `yom-diagnostics` unit tests for code format/constants, severity, builder methods, source-error mapping; snapshot of JSON envelope confirming field names/order; parse rendered JSON with `serde_json` and assert values. |
| 6. Human and JSON output | Snapshot tests: human output with span + source snippet, span-less diagnostic, related notes, fixes, multiple diagnostics, blank line separation; JSON with empty list, spanless diagnostic, related/fix entries, escaping of quotes/backslash/control characters/Unicode. |
| 7. CLI structure for check/build/run/test | `yom-cli` integration tests spawn the built `yom` binary: each documented command returns non-zero, emits explicit `E0001` diagnostic, never reports success; unknown command/option returns `E0002`; `--help` for each command exits 0. |
| 8. Version and help commands | Integration tests: `yom --help`, `yom -h`, `yom --version` (`yom 0.1.0`), `yom -V`, `yom help`, `yom help <cmd>`, `<cmd> --help` all exit 0 on stdout with empty stderr; snapshotted. |
| 9. Unit, integration, snapshot infrastructure | Unit tests in each library crate; integration test binaries per crate; snapshot helper + checked-in snapshot files; checked-in deterministic fixtures (valid UTF-8, Unicode, CRLF, invalid UTF-8 bytes); snapshot update mode documented. |
| 10. Formatting, linting, CI | `rbuild --profile fmt` (`cargo fmt --all -- --check`), `rbuild --profile clippy` (`-D warnings`), `.github/workflows/ci.yml` runs fmt, clippy, debug build/test and release build on Linux; all four acceptance commands run green through rbuild. |
| Unimplemented commands fail explicitly | CLI integration tests assert exit code 2, `E0001` code, `--json` emits diagnostics envelope on stdout with empty stderr, human mode emits stderr with empty stdout. |
| No GC / ODARC preserved / no speculative features | Review: no memory runtime, GC, lexer, parser, type system, manifest loader or package manager code exists in Phase 0. |

## 7. Amendment — adopted roadmap alignment (2026-12-25)

After the workspace/infrastructure implementation, `docs/PHASES.md` was replaced
with the detailed Phase 0-9 roadmap (195 tasks, exit gates) and `docs/AGENTS.md`
plus the `planning/` ledger (`roadmap.json`, `progress.json`, `task.schema.json`,
`phase-NN/Px.yy.json`) were added. The ledger is the current work-order tracker;
this section maps the already implemented work to its Phase 0 IDs.

| Task | Title | Ledger state (2026-12-25) | Evidence / remaining work |
|---|---|---|---|
| P0.01 | Specification audit | `completed` | Contradictions C1-C12; proposals P1-P4 recorded in `docs/ADR-003.md`; approved |
| P0.02 | Core grammar freeze | `completed` | `fixtures/grammar/` corpus (6 accept, 10 reject) + `manifest.json` + README; 4 tests in `crates/yom-source/tests/grammar_fixtures.rs`; independent review passed |
| P0.03 | Memory semantics freeze | `completed` | `docs/ADR-005.md` freezes `INV-COPY`, `INV-MOVE`, `INV-BORROW`, `INV-DROP`, `INV-INIT`, `INV-SHARED`, `INV-ARENA`; independent review passed |
| P0.04 | Compiler architecture | `completed` | `docs/ARCHITECTURE.md` pipeline, per-crate interfaces, layered acyclic dependency graph and safety gate; independent review Finding 1 corrected |
| P0.05 | Repository initialization | `completed` | Clean-checkout GitHub Actions CI green (`51812368822`, `51812640324`, `51817793782`, `51817931330`); private remote `Niceiyke/yom-lang` |
| P0.06 | Source management | `completed` | `yom-source` spans, map-local IDs, loading, Unicode/CRLF mapping tests; `SourceId` cross-map contract documented |
| P0.07 | Diagnostics foundation | `completed` | `yom-diagnostics` stable codes, human/JSON snapshots, spec-example conformance; UTF-8 wording variants; related-note missing-file fallback and CRLF caret clamp tested |
| P0.08 | CLI foundation | `completed` | `yom-cli` help/version, explicit `E0001`/exit 2 for unimplemented commands, help `--` termination, exit-3 write-failure tests |
| P0.09 | Test infrastructure | `completed` | 76 tests (41 unit, 35 integration), 14 snapshots, 4 source fixtures + 16 grammar fixtures, CI execution (debug and release) |
| P0.10 | CI infrastructure | `completed` | `.github/workflows/ci.yml` fmt, clippy, debug build/test, release build/test; both jobs green |
| P0.11 | Agent workflow | `completed` | `docs/AGENTS.md` + `docs/PHASES.md` governance; root `AGENTS.md` points to planning workflow and rbuild-only commands; task files carry `evidence` |

All eleven Phase 0 tasks are `completed` with evidence entries in the ledger;
the ledger reports `completed: 11` of 195 and the owner approved the P0 phase
gate (`phase_gates.P0: "approved"`) on 2026-12-25. Independent review evidence
is in `docs/phase-0/REVIEW-INDEPENDENT.md`; dispositions are in `REVIEW.md`
sections 6-7. Phase 1 has not been started.

Planning audit findings from this reconciliation:

- All 195 task JSON files parse, match `task.schema.json`, match the 195 rows in
  `docs/PHASES.md`, and form a strict sequential dependency chain with
  `required_phase_gate` set to the preceding phase for phases 1-9.
- `roadmap.json`, `progress.json` and the task files agree on totals and
  completed counts (11 completed: P0.01-P0.11).
- The JSON work orders were Phase 0 starter templates: they share phase-level
  specification lists and the four cargo validation commands. At Phase 0 the
  schema had only an optional `evidence` field; `planning/task.schema.json` now
  also defines optional `allowed_files`, `inputs`, `outputs`, `fixtures` and
  `unresolved_semantics`, and the refined Phase 1 work orders use them. Lead
  must still refine each later-phase work order per task before implementation
  starts.
- Roadmap items that need specification/ADR updates before their phase:
  P4.17 "cycle diagnostics" (beyond "cycles may leak; no claim of leak freedom"),
  P5.19/P5.20 Git dependencies and lockfile (TOOLCHAIN only promises local path
  dependencies first, registry later; package registry protocol is an open design
  gate in `DECISIONS.md`).

