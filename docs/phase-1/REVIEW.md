# Phase 1 Native Compiler — Implementation and Validation Report

Date: 2026-12-25
Branch: `phase-1` (based on `main` at `771a95b` with the P0.12 contract update)
Status: **Phase 1 approved.** Findings F1-F5 from the first independent review
(`docs/phase-1/REVIEW-INDEPENDENT.md`) were resolved, the independent re-review
(`docs/phase-1/REVIEW-RECHECK.md`) returned PASS, residual non-blocking
follow-ups R1-R4 were addressed, and the owner approved the Phase 1 gate on
2026-12-25. All 30 Phase 1 tasks are `completed` in the planning ledger, and
`planning/progress.json` reports `completed: 42` of 219 with
`phase_gates.P1: "approved"`.

This report is the review/validation artifact for P1.24 and P1.30 and records
the actual test/CI evidence. No proof or benchmark claims are made.

## 1. Delivered pipeline

Workspace crates added in Phase 1 (per `docs/ARCHITECTURE.md` and ADR-004 D1):

| Crate | Role | Key tests |
|---|---|---|
| `yom-lexer` | Keywords/operators/literals, indentation INDENT/DEDENT, comments/blank lines, strings/escapes, contract keywords, lexical diagnostics E1001-E1008 | token snapshots, 16 grammar fixtures, contract keyword/lexer tests |
| `yom-ast` | Pure syntax nodes with spans for all foundation constructs plus `ContractClause`/`ContractKind` | AST construction/span tests |
| `yom-parser` | Module/function/test/statement parsing, Pratt expressions, grouping-aware comparison-chain rejection, contract prefix parsing/rejection, recovery | expression precedence snapshots, statements, modules/grammar fixtures, recovery, contract tests |
| `yom-resolve` | Symbol table/scopes, same-scope duplicate rejection, nested shadowing, forward/recursive function resolution, contract parameter scope and lazy read-only `result` pseudo-binding | scope/resolution and contract scope tests |
| `yom-types` | Primitive layouts/ranges/checked integer semantics, contextual literal typing, local inference, mutability, calls/builtin, all-path return, contract purity/bool typing | primitive/checking tests, contract manifest exact-code tests |
| `yom-hir` | Typed HIR with resolved symbols, call targets, typed constants, owner/ordinal/span contract clauses and `result_symbol` | HIR lowering and contract representation tests |
| `yom-mir` | Typed non-SSA CFG locals/blocks/instructions/terminators, HIR lowering, precondition/postcondition check lowering, verifier (`VerifiedMir` gate), reference interpreter with limits | lowering, verifier malformed-MIR, interpreter, contract pre/postcondition tests |
| `yom-codegen` | Pinned Cranelift `0.139.1` object emission for x86-64 Linux, checked arithmetic/traps, stack-slot locals, System V calls, runtime/contract trap calls, entry wrappers | ELF/object tests, ABI/control/arith coverage via driver/differential tests |
| `yom-runtime` | C ABI shim compiled by `build.rs` and embedded as `RUNTIME_ARCHIVE`: printing helpers, numeric trap and contract trap (clause kind, function name, line/column, flush + abort) | runtime formatting/message/archive-symbol tests |
| `yom-driver` | Pipeline orchestration, MIR/verified gate, object/materialization, linker invocation (`cc`/`YOM_CC`), check/build/run support, isolated subprocess test runner | driver build/link/execute, test runner, differential and contract runtime tests |
| `yom-cli` | `check`, `build`, `run`, `test` with `--json`, `-o`, `--filter`, `--`, exit codes/stream separation; `new`/`fmt`/`inspect` remain E0001/exit 2 | 8 unit + 29 CLI integration tests and snapshots |

## 2. Task ledger mapping

| Tasks | Implementation | Evidence |
|---|---|---|
| P1.01-P1.02 | `crates/yom-lexer` | 5 token snapshot files across 4 token tests (`tokens_core`, `tokens_indent`, `tokens_eof_dedent`, `tokens_empty`, `tokens_literals`); lexer/diagnostic tests; 16 grammar fixtures |
| P1.03 | `crates/yom-ast` | AST span/construction tests |
| P1.04-P1.07 | `crates/yom-parser` | precedence/associativity + expression snapshots; statement/function/module grammar tests; recovery/junk/deep nesting tests |
| P1.08-P1.09 | `crates/yom-resolve` | scope/stack unit tests; undefined/duplicate/shadowing/recursive resolution tests |
| P1.10-P1.11 | `crates/yom-types` | primitive layout/range/checked-op tests; type-checking positive/negative tests |
| P1.12 | `crates/yom-hir` | typed HIR lowering tests (functions, tests, literals, calls, spans, contracts) |
| P1.13-P1.15 | `crates/yom-mir` | CFG lowering tests; 12 malformed-MIR verifier tests; 11 interpreter tests + contract pre/postcondition tests |
| P1.16-P1.19 | `crates/yom-codegen` | object ELF/entry tests; arithmetic/control/ABI exercised by native driver and differential tests |
| P1.20 | `crates/yom-runtime` | formatting/message tests and embedded archive symbol checks |
| P1.21 | `crates/yom-driver/linker.rs` + tests | link/execute hello/factorial/control/traps; linker failure tests; no artifact on compile error |
| P1.22 | `crates/yom-cli` | CLI check/build/run/JSON/usage/exit-code/stream tests and snapshots |
| P1.23 | `crates/yom-driver/test_runner.rs`, CLI tests | deterministic discovery/filter/isolation/JSON/human reports; contract-failure isolation |
| P1.24 | `crates/yom-driver/tests/differential.rs` | interpreter/native stdout, exit codes, trap categories across fixtures and custom programs |
| P1.25 | lexer/ast/parser + `crates/yom-parser/tests/contracts.rs` | 10 parser contract tests; 6 valid fixtures parse; parser-stage invalid fixtures exact codes; `contracts.snap` |
| P1.26 | resolve/HIR + `crates/yom-hir/tests/contracts.rs` | 8 HIR contract tests; owner IDs/ordinals/spans/result binding; scope fixtures exact codes |
| P1.27 | `crates/yom-types/src/check.rs` + `crates/yom-types/tests/contracts.rs` | 9 contract type/purity tests; all 24 manifest fixtures exact `expected_codes` through parse/resolve/types |
| P1.28 | MIR lowering/interpreter + codegen/runtime contract trap | precondition order/short-circuit/argument-effect/evaluation-trap tests; native exact contract fatal lines |
| P1.29 | shared MIR ensures block + result temporary | early returns, explicit/implicit/clauses-only void postconditions, return side effect once, postcondition after body effects, evaluation-trap skip |
| P1.30 | `crates/yom-driver/tests/contracts.rs`, CLI tests, this report | interpreter/native category/function/line/column/stdout equivalence; CLI run/test contract behavior; debug + release workspace tests |

## 3. Contract implementation notes

- `requires`/`ensures` clauses are parsed as a contiguous function-prefix;
  misplaced/out-of-order clauses are `E1106`, reserved `old`/`invariant` are
  `E1107`, missing predicate expression is `E1104`.
- `result` is resolved lazily as a read-only `SymbolKind::Result` only in
  non-void `ensures` (shadowing a parameter named `result`); unbound `result`
  outside that scope is `E2014`, body locals/undefined names are `E2002`.
- Contract predicates are checked before the function body: every call is
  `E2013` (no pure intrinsics in Phase 1); pure predicates must have type
  `bool` (`E2012`); member/index uses existing `E2007`. All 24 P0.12 contract
  fixtures match their manifest `expected_codes` exactly through the pipeline.
- MIR preconditions are sequential Branch + Trap blocks in the entry block
  before body instructions; postconditions use a single shared ensures block
  reached by every explicit return and implicit void fallthrough; non-void
  return values are copied once into a dedicated `$result` local before
  postcondition checks and returned after they pass.
- Native contract traps call `yom_contract_trap(kind, function-name pointer,
  line, column)` and abort after flushing stdout/stderr. Exact observed lines:
  - `fatal error: precondition failed in function \`withdraw\` at line 3, column 5`
  - `fatal error: postcondition failed in function \`broken\` at line 4, column 5`
- Evaluation traps inside predicates/return expressions keep their own category
  and innermost checked-expression span (e.g. `fatal error: division by zero at
  line 2, column 14` for `requires 1 / x > 0` with `x = 0`); postconditions do
  not run when return-expression evaluation traps.
- Runtime checks are unconditional in debug and release builds; the release
  test run below executes the same contract tests and asserts the same exact
  output/lines/spans. No compiler/runtime option disables checks.

## 4. Validation evidence (all commands via `rbuild`)

Final workspace gate after addressing the independent review findings and
recheck follow-ups R1-R4:

| Command | Result |
|---|---|
| `rbuild --profile check` (fmt, clippy `-D warnings`, debug build, all workspace tests) | **passed** - job `20261225T222508Z-67096ed59b1e`; 323 tests passed (0 failed, 0 ignored) |
| `rbuild cargo test --workspace --locked --release` | **passed** - job `20261225T222533Z-33635634a715`; 323 tests passed (0 failed, 0 ignored) |
| `rbuild env 'RUSTDOCFLAGS=-D warnings' cargo doc --workspace --no-deps --locked` | **passed** - job `20261225T222557Z-26e5820d414c` |

The F1-F5 fix gate before the R1-R4 follow-ups was `rbuild --profile check` job
`20261225T215629Z-005813e53aea` and release job
`20261225T215709Z-7d0192ed230b` (323 tests each); those results are superseded
by the runs above. Independent re-review reply jobs on HEAD `9918572` are
recorded in `docs/phase-1/REVIEW-RECHECK.md` (debug
`20261225T220355Z-83be16e94862`, release `20261225T220928Z-466a30f05064`, docs
`20261225T220503Z-ede6c37bc04d`, CI run `51854211787`). The earlier
implementation gate before review fixes was `rbuild --profile check` job
`20261225T203621Z-d294934d99c5` and release job
`20261225T203659Z-d8bbf59f7cb8` (315 tests each).

Targeted runs after the review fixes and R1-R4 follow-ups (all passed):

- `rbuild cargo test -p yom-parser --test recovery --locked -- --nocapture`
  (job `20261225T222446Z-1e08e0398d5c`): recovery suite 10/10 including
  depth-128 limit with exactly one `E1108` (no `E1101` cascade), depths up to
  20000, unary/binary/block limits, distinct expression-node-count message, and
  a later malformed statement still reporting its own `E1104`.
- `rbuild cargo test -p yom-driver -p yom-cli --locked` (job
  `20261225T215409Z-0db8f8e7f0ec`): 15 driver integration tests, 8 differential
  tests, 11 contract runtime tests, 2 linker unit tests, 8 CLI unit + 31 CLI
  integration tests, including canonical float parity, missing-main `E0103`,
  deep-nesting `E1108`, and `yom test` isolation.
- `rbuild cargo test -p yom-driver --test differential --locked` (job
  `20261225T215344Z-46396c2e6f0f`): 8 differential tests including the expanded
  canonical float matrix.
- `rbuild cargo test -p yom-parser -p yom-diagnostics -p yom-mir -p yom-runtime --locked`
  (job `20261225T215008Z-09e706705eed`): parser/recovery (including non-EOF
  slices and nesting limits), diagnostics catalog (`E1108`), MIR/interpreter
  (canonical float printing) and runtime tests green.
- `rbuild cargo test -p yom-parser --test recovery --locked nesting_beyond_the_limit_reports_e1108_without_hanging`
  (job `20261225T214812Z-6398f1cc66ae`): nesting limit test passed after tuning
  the parser limit to 128 levels for debug stack safety.

Earlier targeted runs during implementation (all passed):

- `rbuild cargo test -p yom-mir --locked` (job `20261225T202657Z-2bd102ecd393`):
  contract MIR/interpreter tests 11/11, existing MIR suites green.
- `rbuild cargo test -p yom-driver --locked` (job
  `20261225T202859Z-f580f368a09e`): 11 contract runtime/differential tests,
  7 differential tests, 13 driver tests, 2 linker unit tests.
- `rbuild cargo test -p yom-cli --locked` (job
  `20261225T203328Z-6b859353d7b8`): 8 unit + 29 CLI integration tests.
- `rbuild cargo test -p yom-resolve -p yom-types -p yom-hir --locked` (job
  `20261225T202128Z-ccf30c01d620`): contract resolution/type/HIR tests green.
- `rbuild cargo test -p yom-lexer -p yom-ast -p yom-parser -p yom-diagnostics --locked`
  (job `20261225T201548Z-1769323ce3eb`): lexer/parser/contract tests green.

`fixtures/phase-1/valid/hello.yom` (byte-identical to `examples/hello.yom`) is
built and executed natively in driver/CLI/differential tests with output
`Yom\nYom\nYom\n` and exit 0. Factorial prints `120` and exits 0. The
differential suite compares native and interpreter stdout, exit codes and trap
categories for core fixtures, arithmetic widths, calls/short-circuit, control
flow and traps; contract tests compare exact failure category, function name,
line/column and stdout before failure.

## 5. Constraints, known limitations and remaining risks

- Linux x86-64 ELF is the only codegen/link target in Phase 1; linking requires
  a system `cc` (overridable via `YOM_CC`) and the embedded runtime archive.
- CLI commands require an explicit `.yom` source file; `yom.json` manifest
  discovery, `new`, `fmt`, `inspect` and `--release` profile handling remain
  later work. `new`/`fmt`/`inspect` still return E0001/exit 2.
- Imports are parsed/preserved but not loaded until P5.09; `pub` has no
  visibility enforcement until modules; member access/indexing parse but are
  rejected semantically in Phase 1 (including inside contracts).
- Strings are immutable NUL-terminated literal pointers in Phase 1; owned
  strings/destruction/aggregates/generics/borrowing/resources are later phases.
- Float printing uses canonical C `%g` precision 6 in both the native runtime
  and the interpreter (`format_float_g`), with differential tests for
  large/small values, `f32`/`f64` and values with more than six significant
  digits.
- Parser nesting is bounded: expression/block recursion depth and expression
  node count are limited to 128 (diagnostic `E1108`); `yom_parser::parse`
  appends a synthetic trailing EOF when a library token slice lacks
  `TokenKind::Eof`.
- Contract profile is limited to function `requires`/`ensures` over pure
  primitive predicates with `result`; `old`/`invariant` are reserved and
  rejected (`E1107`); resource/error/trait/async contracts, checked pure calls,
  `inspect --contracts`, static verification/proof status and proof-based check
  elimination belong to P2-P9. Contract failure is abort-only with no cleanup
  guarantee; passing tests are not proof.
- Independent review and re-review of P1.01-P1.30 passed (re-review PASS in
  `docs/phase-1/REVIEW-RECHECK.md`); the owner approved the Phase 1 gate on
  2026-12-25 and all 30 P1 tasks are `completed` (section 9).

## 6. Review status

All P1.01-P1.30 tasks are `completed` in `planning/phase-01/` with evidence.
The independent re-review after F1-F5 returned **PASS** with non-blocking
follow-ups R1-R4, all addressed in section 8. The owner approved the Phase 1
gate on 2026-12-25 (section 9); `phase_gates.P1` is `"approved"` and no Phase 2
work has been started.

## 7. Independent review findings and resolutions

The first independent Phase 1 review (`docs/phase-1/REVIEW-INDEPENDENT.md`)
returned **Changes requested** with four concrete findings (F1-F4) and minor
documentation/dead-code findings (F5). All are addressed as follows; no task
or gate has been self-approved.

| Finding | Resolution | Verification |
|---|---|---|
| **F1 (Blocking)** Missing `main` reported as internal `E9002` exit 3 instead of `E0103` exit 1 | `yom-driver` `build_file` checks the verified module for `main` before calling codegen/linker and returns spanless user diagnostic `E0103` ("missing entry point: function `main` was not found") with `internal: false`, no artifact; `check_file` still accepts modules without `main`; `run` inherits `E0103` exit 1 | Driver test `build_without_main_reports_missing_entry_point_as_user_error`; CLI tests `build_and_run_report_missing_main_as_e0103_user_error` (human + JSON for `build`/`run`, excluding `E9002`/internal wording, no artifact) in job `20261225T215409Z-0db8f8e7f0ec`; full debug/release gates 323 tests |
| **F2 (High)** Native `%g` and interpreter Rust `Display` disagreed on float printing | Defined canonical float print format in `docs/ADR-004.md` D3: C `printf("%g")` precision 6, six significant digits, trailing fractional zeros removed, fixed notation for decimal exponents -4..=5, signed two-digit exponent otherwise, `f32` exactly promoted to `f64`; interpreter `format_float_g` implements this and the C shim comment documents it; unused duplicate Rust float helpers were removed from `yom-runtime` during recheck follow-up R3 | MIR test `float_printing_uses_canonical_g_format`; differential test `interpreter_and_native_agree_on_canonical_float_printing` covers `1000000.0`, `1.23456789`, `f32` `1.23456789`, `0.0001`, `0.00001`, `123456.0`, `1234567.0`, negatives, `999999.9`, `9.999999`, `9.999994`, `1.0/3.0`, `2.0/3.0` (job `20261225T215344Z-46396c2e6f0f`); final debug/release gates `20261225T222508Z-67096ed59b1e` / `20261225T222533Z-33635634a715` |
| **F3 (Medium)** `yom_parser::parse` hangs on a non-empty token slice without trailing `Eof` | `parse` now appends a synthetic trailing `Eof` at the last token's span end whenever the final token is not `Eof` (empty slice still gets EOF at offset 0); doc comment updated | Parser recovery test `non_eof_terminated_token_slices_terminate` with `Newline`, `Fn` keyword and identifier slices; parser suite green in `20261225T215629Z-005813e53aea` |
| **F4 (Medium)** Deeply nested expressions abort via stack overflow instead of a diagnostic | Added stable parser diagnostic `E1108` (`NESTING_TOO_DEEP`) and explicit 128-level bounds for expression recursion, block nesting and expression node count, guarding grouping, unary recursion, postfix chains, binary chains and nested blocks; parser truncates safely at the limit so AST depth passed to later recursive passes is bounded; recheck follow-up R1 makes diagnostics linear and R2 gives the node limit its own message | Parser recovery tests cover allowed depths 64/100/127 and rejected depths 128/300/1000/5000/20000 with exactly one `E1108`, plus unary/binary/block nesting; driver `deeply_nested_source_reports_nesting_limit_without_crashing`; CLI `check_reports_nesting_limit_as_e1108_without_crashing` checks depth 100 succeeds and depth 20000 returns one `E1108` exit 1 without stack overflow; debug and release gates 323 tests |
| **F5 (Minor)** Documentation inaccuracies/dead code | Removed unused `yom-codegen::type_name`; updated `docs/phase-1/PLAN.md` (P1.25-P1.30 status, P1.20 runtime names/fatal format/C `abort`, P1.21 embedded archive/missing-main, P1.04 bounded nesting, P1.24 float tests), `docs/phase-1/REVIEW.md` token snapshot count and float limitation text, `docs/ARCHITECTURE.md` driver runtime/version wording, `docs/phase-0/PLAN.md` schema fields, and documented `yom-runtime/build.rs` `cc`/`ar` behavior (PATH tools, `-Wall -Wextra`, no `-Werror` or `CC`/`AR` override) in `docs/ADR-004.md` D5 and `docs/phase-1/PLAN.md` | Documentation diff reviewed; clippy/doc gates passed in jobs `20261225T215629Z-005813e53aea` and `20261225T215758Z-326865ba277e` |

The independent review's own pre-fix evidence remains in
`docs/phase-1/REVIEW-INDEPENDENT.md` for traceability. No proof or benchmark
claims are made from passing tests; the Phase 1 gate approval is recorded in
section 9.

## 8. Independent re-review PASS and residual follow-ups

`docs/phase-1/REVIEW-RECHECK.md` records the independent re-review of commit
`9918572`: **PASS**, all F1-F5 findings resolved and independently reproduced
(PASS gates on that commit: debug job `20261225T220355Z-83be16e94862`, release
job `20261225T220928Z-466a30f05064`, docs job `20261225T220503Z-ede6c37bc04d`,
CI run `51854211787`). The recheck noted four non-blocking follow-ups; all are
addressed:

| Follow-up | Resolution | Verification |
|---|---|---|
| **R1** Deep-nesting diagnostics cascade (`E1108` plus one `E1101` per unwound level; very deep input rendered thousands of diagnostics slowly) | On expression depth-limit recovery the parser now sets `suppress_cascades`, skips the rest of the offending line while retaining the newline, and emits a single `E1108`; cascade suppression is cleared at the next declaration/statement/contract/expression boundary, so later constructs still report their own diagnostics | Parser test asserts exactly one `E1108` for depths 128/300/1000/5000/20000 and for unary/binary/block limits, and that a later malformed statement still reports `E1104`; CLI test uses depth 20000 and asserts one `E1108`, no `E1101`, no stack overflow; recovery suite job `20261225T222446Z-1e08e0398d5c` finished in 0.24s; debug/release gates `20261225T222508Z-67096ed59b1e` / `20261225T222533Z-33635634a715` |
| **R2** Expression-node limit message/ADR wording said only "nesting" | `make_expr` now reports `E1108` with "expression node count exceeds the Phase 1 limit of 128 nodes"; depth limits report "expression nesting ..." / "block nesting ..."; `docs/ADR-004.md` `E1108` row now says "Expression or block nesting, or expression node count, exceeds the Phase 1 parser limit (128)" | Parser test verifies distinct messages for expression nesting, expression node count (flat binary chain) and block nesting; job `20261225T222446Z-1e08e0398d5c` and final gates |
| **R3** Duplicated `format_float_g` in `yom-mir` and `yom-runtime` | Removed the unused `format_f32`/`format_f64` Rust helpers and duplicate `format_float_g` from `yom-runtime`; canonical float formatting is implemented once in the MIR interpreter and independently by the C shim, with native/interpreter differential tests keeping them aligned; runtime docs updated accordingly | `crates/yom-runtime/src/lib.rs` no longer contains a duplicate formatter; final debug/release gates 323 tests include canonical float MIR/differential tests; docs job `20261225T222557Z-26e5820d414c` |
| **R4** Stale test counts and README review wording | Updated `planning/phase-01/P1.07.json` to 10 recovery tests and `P1.22.json` to 31 CLI integration tests; `README.md` records independent review + re-review PASS and the final approved status (section 9); added R1-R4 evidence to affected task files | Planning validator 0 issues/0 warnings/0 mismatches; README updated; final gates `20261225T222508Z-67096ed59b1e` / `20261225T222533Z-33635634a715` |

Final state after these follow-ups and the owner's approval: all 323 tests pass
in debug and release, rustdoc passes with `-D warnings`, the Phase 1 gate is
approved, all 30 Phase 1 tasks are `completed`, and
`planning/progress.json` reports `completed: 42` of 219.

## 9. Approval and ledger record

- **Owner decision:** the owner replied `approved` on 2026-12-25, approving the
  Phase 1 gate.
- **Independent review:** initial review returned Changes requested with F1-F5;
  all findings were resolved and the independent re-review returned **PASS**
  (`docs/phase-1/REVIEW-RECHECK.md`). Residual non-blocking follow-ups R1-R4
  were then addressed (section 8).
- **Task ledger:** P1.01-P1.30 moved from `review` to `completed` with evidence
  appended; `planning/progress.json` reports `completed: 42` of 219 (P0.01-P0.12
  and P1.01-P1.30) and `phase_gates.P1: "approved"`.
- **Validation on the final tree:** `rbuild --profile check` passed (job
  `20261225T222508Z-67096ed59b1e`, 323 tests); release workspace tests passed
  (job `20261225T222533Z-33635634a715`, 323 tests); rustdoc passed with
  `-D warnings` (job `20261225T222557Z-26e5820d414c`); planning validator
  reports 0 issues, 0 warnings, 0 mismatches.
- **Next phase:** Phase 2 has not been started. P2.01 remains `pending` with
  `required_phase_gate: "P1"`; its work order must be refined and validated
  before implementation as usual.
