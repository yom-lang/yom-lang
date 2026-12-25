# Phase 0 Independent Review

Date: 2026-12-25
Scope: Phase 0 implementation (P0.01-P0.11), including the P0.02-P0.04 gate
artifacts in `review` state.
Reviewer verdict: **PASS with minor, non-blocking documentation findings.**

Note (contracts update, 2026-12-25): the roadmap was later extended to 219 work
packages by the Native Design by Contract specification (`docs/CONTRACTS.md`,
`docs/ADR-002.md`). The Phase 0 memory semantics freeze previously numbered
ADR-002 is now `docs/ADR-005.md`. Task counts below are from this review at
that time.

No correctness, safety or architecture defects were found in the Phase 0 code.
P0.02 and P0.03 pass independent review as delivered; P0.04 passes once the
factual error in `docs/ARCHITECTURE.md:97-98` is corrected (plus wording fixes
in `docs/phase-0/PLAN.md`). The P0 phase gate itself still requires explicit
Lead/owner sign-off and must stay `pending` in `planning/progress.json` until
then.

## Independent verification

All build/test commands ran through `rbuild` on the remote builder
(`rbuild-rust:1`), never locally.

| Check | Result |
|---|---|
| `rbuild --profile check` (fmt, clippy `-D warnings`, debug build, tests) | **Passed**, job `20261225T165949Z-373d5f57a85d`: 74 tests passed, 0 failed, 0 ignored |
| `rbuild cargo test --workspace --locked --release` | **Passed**, job `20261225T170120Z-5b6aded0dc0a`: same 74 tests passed |
| `rbuild env 'RUSTDOCFLAGS=-D warnings' cargo doc --workspace --no-deps --locked` | **Passed**, job `20261225T170054Z-d4bc698f6660` |
| `rbuild cargo run --locked -p yom-cli -- --help` | **Passed**, job `20261225T170120Z-4b5dad49b54e`: exit 0, help text as snapshotted |
| `rbuild cargo run --locked -p yom-cli -- --version` | **Passed**, job `20261225T170132Z-c0e4c98b7201`: exit 0, prints `yom 0.1.0` |
| `rbuild cargo run --locked -p yom-cli -- --help --json` | Job `20261225T170425Z-ada564fd380c`: exit 2, `E0002` JSON on stdout, stderr clean |
| `rbuild cargo run --locked -p yom-cli -- check --json -- --bogus` | Job `20261225T170436Z-e26bb46edd76`: exit 2, `E0001` JSON on stdout (`--bogus` treated as positional after `--`) |
| `rbuild cargo run --locked -p yom-cli -- help --json -- --json` | Job `20261225T170444Z-0bd825b07417`: exit 2, `E0002` JSON (`--json` as unknown help target) |
| `rbuild cargo metadata --locked --no-deps --format-version 1` | 5 workspace members; dependency edges as documented (see Finding 1) |
| `gh run list` / `gh run view` for `Niceiyke/yom-lang` | Runs `51812368822`, `51812640324`, `51817793782`, `51817931330` all **success**; `51817793782` ran both "fmt, clippy, build and test" and "release build and test" jobs |
| `gh repo view Niceiyke/yom-lang` | Private repository confirmed |
| `git ls-remote --tags https://github.com/actions/checkout.git "v7*"` | Tag `v7` exists (latest `v7.0.1`) |

Test inventory matches the report exactly: 41 unit + 33 integration = 74 tests;
14 snapshot files, all 14 referenced by tests; 4 source fixtures + 16 grammar
fixtures. Ledger checks: 195 task files parse, all 195 titles and acceptance
targets match `docs/PHASES.md`, the dependency chain is strictly sequential,
all 195 `required_phase_gate` values are correct, statuses are 8 `completed`,
3 `review`, 184 `pending`, matching `planning/progress.json`.

## Deliverable assessment

| Task | Result | Evidence |
|---|---|---|
| P0.01 Specification audit | **Pass** | `docs/phase-0/PLAN.md` C1-C12; spot-checked claims are accurate (serde_core's `[target."cfg(any())".dependencies.serde_derive]` confirmed in registry source; JSON schema matches `docs/DIAGNOSTICS.md`; newline/column rules match implementation) |
| P0.02 Core grammar freeze | **Pass** | 16 fixtures (6 accept / 10 reject) match `docs/GRAMMAR.md` and `docs/LANGUAGE.md`; all 16 files, manifest, README and raw bytes (tab, 2-space, 6-space dedent, CRLF, invalid UTF-8) inspected; 4 validation tests pass |
| P0.03 Memory semantics freeze | **Pass** | `docs/ADR-005.md` invariants (`INV-COPY`, `INV-MOVE`, `INV-BORROW`, `INV-DROP`, `INV-INIT`, `INV-SHARED`, `INV-ARENA`) faithfully codify `docs/ADR-001.md`, `docs/MEMORY_MODEL.md`, `docs/TYPE_SYSTEM.md`; no new semantics |
| P0.04 Compiler architecture | **Pass after one doc fix** | Pipeline, crate interfaces and 11-layer dependency graph in `docs/ARCHITECTURE.md`; every edge points to a lower layer (acyclic). See Finding 1 |
| P0.05 Repository initialization | **Pass** | Workspace, committed `Cargo.lock`, private remote, green CI on clean checkout |
| P0.06 Source management | **Pass** | `yom-source`: 20 unit + 7 integration tests; `Span`/`SourceSpan` private invariants, map-local `SourceId`, 1-based Unicode-scalar `LineColumn`, `\n`-only line breaks, CRLF handling, UTF-8 errors with offsets |
| P0.07 Diagnostics foundation | **Pass** | `yom-diagnostics`: 12 unit + 10 integration tests, 6 snapshots; JSON schema v1 matches `docs/DIAGNOSTICS.md` example byte-for-byte; codes `E0001`, `E0002`, `E0100`, `E0101`, `E0102` |
| P0.08 CLI foundation | **Pass** | `yom-cli`: 7 unit + 12 integration tests, 8 snapshots; help/version exit 0 on stdout; unimplemented commands `E0001`/exit 2; invalid usage `E0002`/exit 2; write failures exit 3; `--` and `--json` stream separation verified |
| P0.09 Test infrastructure | **Pass** | 74 tests (41 unit, 33 integration), 14 snapshots, 4 source + 16 grammar fixtures, `yom-test-support` snapshot helper with LF normalization and `UPDATE_SNAPSHOTS=1` |
| P0.10 CI infrastructure | **Pass** | `.github/workflows/ci.yml` runs fmt, clippy `-D warnings`, debug build/test and release build/test on `ubuntu-latest`; both jobs green in verified runs |
| P0.11 Agent workflow | **Pass** | `docs/AGENTS.md`, `docs/PHASES.md`, root `AGENTS.md`; state machine and gate rules present; no Phase 1 work started |
| Phase 0 exit gate | **Conditions met** | Approved grammar corpus, ownership ADR, workspace builds/tests clean, green CI, CLI help/version work; no Phase 1 features leaked (`yom-lexer` is docs-only, commands return explicit `E0001`) |

### Safety and architecture checks

- No `unsafe` anywhere; workspace lint `unsafe_code = "forbid"` applied by all
  five crates (`[lints] workspace = true` in every `Cargo.toml`).
- No compiler crate depends on `yom-cli`; dependency graph is acyclic and
  matches `docs/ARCHITECTURE.md` except Finding 1.
- `Span`/`SourceSpan` are immutable with private fields; renderers never
  rewrite offsets.
- JSON diagnostics go to stdout only, human diagnostics to stderr only; JSON
  schema version 1 matches the documented example exactly.
- No GC/runtime/manifest/package code was added; `docs/ADR-001.md` and
  `docs/MEMORY_MODEL.md` are unchanged and not contradicted.
- Only pinned dependencies (`serde =1.0.230`, `serde_json =1.0.157`) are used;
  no CLI/parser/error/snapshot crates added.

## Findings

1. **Minor (docs) — `docs/ARCHITECTURE.md:97-98` states a dependency that does
   not exist.** It says `yom-test-support` is a dev-dependency of
   `yom-diagnostics`, `yom-cli` and "(for fixture manifest parsing)
   `yom-source`". Actual: `crates/yom-source/Cargo.toml` has only `serde_json`
   as a dev-dependency, `cargo metadata` reports
   `yom-source: deps=[serde_json:dev]`, and
   `crates/yom-source/tests/grammar_fixtures.rs` uses `serde_json`, not
   `yom_test_support`. Fix: state that `yom-source` uses `serde_json` as a
   dev-dependency to parse the manifest, and `yom-test-support` is a
   dev-dependency of `yom-diagnostics` and `yom-cli` only.

2. **Minor (docs) — `docs/phase-0/PLAN.md:161` says "No build scripts or
   procedural macros are used."** The workspace crates have none, but the
   pinned dependencies do: `serde 1.0.230`, `serde_core 1.0.230` and
   `serde_json 1.0.157` each declare `build = "build.rs"`. The surrounding
   claim that `serde_derive`/proc-macro crates are not compiled is accurate
   (verified `serde_core`'s `cfg(any())` dependency). Fix the sentence to scope
   it to workspace crates / enabled features.

3. **Minor (docs) — `docs/phase-0/PLAN.md:158-159` says tests write to "a
   unique directory under `std::env::temp_dir()`".**
   `crates/yom-source/tests/source_loading.rs:122-124` writes a unique *file*
   (`yom-source-incomplete-{pid}.yom`) directly in `temp_dir`. Trivial wording
   fix.

4. **Minor (cosmetic, human renderer) — `crates/yom-diagnostics/src/human.rs`.**
   - Lines 40-48: a related note whose span file is missing from the
     `SourceMap` silently drops its location, while the primary span renders
     `<unknown>:bytes ...` (`render_span`, lines 56-64) and JSON renders
     `"file":"<unknown>"` (`json.rs:86-89`). Consider a consistent fallback.
   - Lines 89-101: `line_text` strips `\r\n`, but `line_column` counts the
     `\r`/`\n` scalars, so a span pointing at the terminator of a CRLF line
     places the caret past the visible end of the line. Human output is
     documented as unstable and the reported span/column is correct, so this is
     cosmetic only.

5. **Minor (process) — accepted Phase 0 proposals live in
   `PLAN.md`/`REVIEW.md`, not an ADR.** C2-C5 (exit code 2 for unimplemented
   commands, JSON field shapes, code-range registry, newline/Unicode mapping)
   are marked "accepted by Lead", but `docs/PHASES.md` governance says
   contradictions are resolved "through ADRs". Consider recording them in an
   ADR (for example ADR-003) so the accepted baseline is discoverable outside
   the phase-0 working document.

6. **Minor (process) — task ledger files carry no evidence.** Root `AGENTS.md`
   says to update the task file with evidence when a task moves state, but
   `planning/phase-00/P0.02.json`-`P0.04.json` (and the completed ones) still
   contain only the generic starter fields; `planning/task.schema.json` has no
   evidence field. Evidence exists only in `docs/phase-0/REVIEW.md`. This is
   already acknowledged in `PLAN.md` section 7 and `REVIEW.md` section 5, but
   it means the ledger alone is not auditable.

7. **Observation — historical claims not independently reproducible.** The
   current tree, remote gates and GitHub CI runs were verified. Claims about
   authoring order (PLAN written before code), the previous npm-based
   `AGENTS.md`, and the local toolchain 1.97.1 not being used cannot be
   verified from the current checkout; nothing in the repository contradicts
   them.

## Recommendation

- P0.02 and P0.03: accept as complete.
- P0.04: accept after correcting `docs/ARCHITECTURE.md:97-98` (Finding 1) and
  the two `PLAN.md` wording issues (Findings 2-3).
- P0 gate: keep `pending` in `planning/progress.json` until the Lead/owner
  explicitly approves the gate; do not begin Phase 1 work before that approval.
- None of the findings are safety or correctness blockers; no code changes are
  required for Phase 0 to be sound.

## Raw command outputs

### `rbuild --profile check` (job `20261225T165949Z-373d5f57a85d`)

```text
    Finished `test` profile [unoptimized + debuginfo] target(s) in 0.03s
...
test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.08s
test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 20 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
upload=2.7s queue=0.005s sync=0.12s build=3.29s publish=0s build_exit=0 job=passed
Job passed: 20261225T165949Z-373d5f57a85d
```

### `rbuild cargo test --workspace --locked --release` (job `20261225T170120Z-5b6aded0dc0a`)

```text
test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.13s
test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
test result: ok. 20 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
upload=2.3s queue=0.002s sync=0.079s build=2.811s publish=0s build_exit=0 job=passed
Job passed: 20261225T170120Z-5b6aded0dc0a
```

### `rbuild env 'RUSTDOCFLAGS=-D warnings' cargo doc --workspace --no-deps --locked` (job `20261225T170054Z-d4bc698f6660`)

```text
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.05s
   Generated /workspace/target/doc/yom_cli/index.html and 5 other files
upload=3.1s queue=4.419s sync=0.431s build=4.199s publish=0s build_exit=0 job=passed
Job passed: 20261225T170054Z-d4bc698f6660
```

### `rbuild cargo run --locked -p yom-cli -- --help` (job `20261225T170120Z-4b5dad49b54e`)

```text
yom 0.1.0
Statically typed, native-compiled programming language

Usage: yom <COMMAND> [OPTIONS]

Commands:
  check    Type-check the current project (not implemented yet)
  build    Build the current project (not implemented yet)
  run      Build and run the current project (not implemented yet)
  test     Build and run the project's tests (not implemented yet)
  new      Create a new project (not implemented yet)
  fmt      Format source files (not implemented yet)
  inspect  Inspect compiler data (not implemented yet)
  help     Print this help or help for a command

Options:
  -h, --help     Print help
  -V, --version  Print version
upload=2.5s queue=2.597s sync=0.093s build=3.395s publish=0s build_exit=0 job=passed
Job passed: 20261225T170120Z-4b5dad49b54e
```

### `rbuild cargo run --locked -p yom-cli -- --version` (job `20261225T170132Z-c0e4c98b7201`)

```text
yom 0.1.0
upload=2.8s queue=0.003s sync=0.095s build=1.791s publish=0s build_exit=0 job=passed
Job passed: 20261225T170132Z-c0e4c98b7201
```

### CLI edge probes

```text
$ rbuild cargo run --locked -p yom-cli -- --help --json
{"schema_version":1,"diagnostics":[{"code":"E0002","severity":"error","message":"unexpected argument `--json` after `--help`; run `yom --help` for usage","span":null,"related":[],"fixes":[]}]}
build_exit=2 job=failed (job 20261225T170425Z-ada564fd380c)

$ rbuild cargo run --locked -p yom-cli -- check --json -- --bogus
{"schema_version":1,"diagnostics":[{"code":"E0001","severity":"error","message":"command `check` is not implemented yet in Yom 0.1.0","span":null,"related":[],"fixes":[]}]}
build_exit=2 job=failed (job 20261225T170436Z-e26bb46edd76)

$ rbuild cargo run --locked -p yom-cli -- help --json -- --json
{"schema_version":1,"diagnostics":[{"code":"E0002","severity":"error","message":"unknown command `--json`; run `yom --help` for usage","span":null,"related":[],"fixes":[]}]}
build_exit=2 job=failed (job 20261225T170444Z-0bd825b07417)
```

(`job=failed` is rbuild reporting the designed non-zero program exit code 2;
output and exit codes match the documented CLI contract.)

### `rbuild cargo metadata --locked --no-deps --format-version 1`

```text
workspace_members: path+file:///workspace/crates/yom-cli#0.1.0, path+file:///workspace/crates/yom-diagnostics#0.1.0, path+file:///workspace/crates/yom-source#0.1.0, path+file:///workspace/crates/yom-test-support#0.1.0, path+file:///workspace/crates/yom-lexer#0.1.0
yom-cli: deps=[yom-diagnostics:, yom-source:, serde_json:dev, yom-test-support:dev]
yom-diagnostics: deps=[serde:, serde_json:, yom-source:, yom-test-support:dev]
yom-source: deps=[serde_json:dev]
yom-test-support: deps=[]
yom-lexer: deps=[]
```

### GitHub Actions (via `gh`)

```text
completed	success	docs: cite CI run for Phase 0 completion commit	CI	main	push	51817931330	32s	2026-12-25T16:55:41Z
completed	success	Complete Phase 0 gate artifacts and address review findings	CI	main	push	51817793782	38s	2026-12-25T16:54:32Z
completed	success	ci: use actions/checkout@v7 and record private remote	CI	main	push	51812640324	29s	2026-12-25T16:12:47Z
completed	success	docs: note local repository state in Phase 0 review	CI	main	push	51812368822	29s	2026-12-25T16:10:36Z

✓ main CI · 51817793782
JOBS
✓ fmt, clippy, build and test (Linux x86-64) in 23s (ID 160197447926)
✓ release build and test (Linux x86-64) in 28s (ID 160197448331)
```

### Ledger consistency checks

```text
PHASES.md phase rows: 195
All titles and acceptance targets match PHASES.md
All 195 required_phase_gate values correct
completed: 8
review: 3
pending: 184
Strict sequential dependency chain verified for all 195 tasks
roadmap ids: 195; unique: 195
```
