# Phase 1 Native Compiler — Implementation and Validation Report

Date: 2026-12-25
Branch: `phase-1` (based on `main` at `771a95b` with the P0.12 contract update)
Status: **implementation complete, awaiting independent review and Phase 1 gate
approval.** P1.01-P1.30 are delivered and moved to `review` in the planning
ledger; they are not self-approved to `completed`. `planning/progress.json`
therefore reports `completed: 12` of 219 (the Phase 0 tasks including P0.12) with
`phase_gates.P1: "pending"`.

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
| P1.01-P1.02 | `crates/yom-lexer` | 4 token snapshots; lexer/diagnostic tests; 16 grammar fixtures |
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

Final workspace gate after contract implementation:

| Command | Result |
|---|---|
| `rbuild --profile check` (fmt, clippy `-D warnings`, debug build, all workspace tests) | **passed** — job `20261225T203621Z-d294934d99c5`; 315 tests passed (0 failed, 0 ignored) |
| `rbuild cargo test --workspace --locked --release` | **passed** — job `20261225T203659Z-d8bbf59f7cb8`; 315 tests passed (0 failed, 0 ignored) |
| `rbuild env 'RUSTDOCFLAGS=-D warnings' cargo doc --workspace --no-deps --locked` | **passed** — job `20261225T203659Z-569af4eb2bf2` |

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
  Native runtime prints `f32`/`f64` using C `%g`; the interpreter uses Rust
  `Display`. Differential fixtures use values where these coincide; exact
  float-format parity for arbitrary precision values is not claimed in Phase 1.
- Contract profile is limited to function `requires`/`ensures` over pure
  primitive predicates with `result`; `old`/`invariant` are reserved and
  rejected (`E1107`); resource/error/trait/async contracts, checked pure calls,
  `inspect --contracts`, static verification/proof status and proof-based check
  elimination belong to P2-P9. Contract failure is abort-only with no cleanup
  guarantee; passing tests are not proof.
- Independent review of P1.01-P1.30 and explicit owner approval of the Phase 1
  gate remain required before any Phase 1 task is marked `completed`.

## 6. Review status

All P1.01-P1.30 tasks are in `review` in `planning/phase-01/` with evidence.
The Phase 1 gate remains `pending` until independent review passes and the
owner/Lead approves the gate.
