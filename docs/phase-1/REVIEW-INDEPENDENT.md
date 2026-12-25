# Phase 1 Independent Review — Native Compiler + Contracts (P1.01–P1.30)

Date: 2026-12-25
Scope: Phase 1 implementation on branch `phase-1` at commit `1dede45`
(`ddb1778` plus the planning-only follow-up), covering P1.01–P1.24 and the
P0.12 contract profile P1.25–P1.30.
Reviewer verdict: **Changes requested.** The implementation is broad, mostly
correct, and all 315 tests pass in debug and release, but there are four
concrete defects (two functional/parity, two robustness) plus minor
documentation inaccuracies. The Phase 1 gate should not be approved until at
least F1–F2 are fixed.

## 1. Independently verified

All builds/tests were run through `rbuild` on the remote builder
(`rbuild-rust:1`), never with a local toolchain.

| Check | Result |
|---|---|
| `rbuild --profile check` (fmt, clippy `-D warnings`, debug build, all tests) | **Passed** — job `20261225T212037Z-fe9d2204b149`; 315 tests passed, 0 failed, 0 ignored |
| `rbuild cargo test --workspace --locked --release` | **Passed** — job `20261225T205743Z-0a81c012b397`; same 315 tests |
| `rbuild env 'RUSTDOCFLAGS=-D warnings' cargo doc --workspace --no-deps --locked` | **Passed** — job `20261225T212100Z-f7231040a9d7` |
| `rbuild cargo metadata --locked --no-deps --format-version 1` | 14 workspace members; dependency edges match `docs/ADR-004.md` D1; `yom-codegen` uses Cranelift `=0.139.1` |
| GitHub Actions `CI` (verified with `gh`) | `51845119596` (commit `ddb1778`) and `51847355635` (HEAD `1dede45`) both **success**; both jobs ("fmt, clippy, build and test" and "release build and test") green |
| Native vs interpreter probes (see section 5) | Agreement on arithmetic across widths, ABI for all primitives/string, short-circuiting, recursion, shadowing, unreachable blocks, traps with exact line/column, and contract pre/postconditions |

Test inventory matches `docs/phase-1/REVIEW.md`: 315 tests across 14 crates
(56 unit, 259 integration), 21 snapshot files, all referenced by tests. Per
crate: yom-ast 3, yom-cli 37 (8+29), yom-codegen 10, yom-diagnostics 25
(13+12), yom-driver 33 (2+11+7+13), yom-hir 15 (8+7), yom-lexer 19 (15+4),
yom-mir 43 (11+11+9+12), yom-parser 41 (10+9+7+8+7), yom-resolve 14 (3+11),
yom-runtime 4, yom-source 36 (20+5+4+7), yom-test-support 2, yom-types 33
(1+12+9+11).

Ledger: 219 task files parse; all 219 titles match `docs/PHASES.md`; statuses
are 12 `completed`, 30 `review`, 177 `pending`; `planning/progress.json`
reports `completed: 12`, `total: 219`, `phase_gates.P0: "approved"`,
`phase_gates.P1: "pending"`. All 30 Phase 1 task files are `review` with
`required_phase_gate: "P0"` and `evidence` entries.

## 2. What is correct and conforms

- **Pipeline and stage ordering** (`crates/yom-driver/src/pipeline.rs:124-208`):
  lex → parse → resolve → types → HIR → MIR → verify, stopping at the first
  failing stage. Matches `docs/COMPILER.md` and `docs/CONTRACTS.md` diagnostic
  precedence.
- **VerifiedMir gate** (`crates/yom-mir/src/verify.rs:16-51`): only
  `verify_module` constructs `VerifiedMir` (private field); the interpreter and
  codegen accept only `&VerifiedMir`. The verifier covers block/local/local
  type/constant/call/target/return checking, dominance/definite initialization
  on all paths, loops and joins.
- **No `unsafe` Rust** anywhere in `crates/` (only a doc comment in
  `yom-runtime/src/lib.rs:10`); all crates use workspace
  `unsafe_code = "forbid"`. The only foreign code is
  `crates/yom-runtime/src/runtime.c`, whose ABI invariants are documented and
  which uses no untrusted format strings.
- **Lexer/parser** (`yom-lexer`, `yom-parser`): INDENT/DEDENT stack,
  blank/comment skipping, newline suppression in `()`/`[]`, escapes,
  E1001–E1008/E1101–E1107. All 16 grammar fixtures are consumed via
  `fixtures/grammar/manifest.json` (6 accept / 10 reject) and pass.
- **Name resolution and types** (`yom-resolve`, `yom-types`): same-scope
  duplicate rejection, nested shadowing, forward/recursive function resolution,
  `result` pseudo-binding scoping and shadowing, contextual literal typing,
  checked integer ranges, no implicit conversions, all-path return checking.
- **MIR, interpreter, codegen, runtime**: all checked trap kinds
  (`integer overflow`, `division by zero`, signed `MIN / -1` and `MIN % -1`,
  unsigned underflow, float divide by zero), exact trap category/line/column
  parity, assertions, recursion, narrow integer ABI, string parameters/returns,
  stdout flushing before abort, exit-code propagation, Linux ELF object emission
  and linking via `cc` with embedded `libyom_runtime.a`
  (`crates/yom-runtime/build.rs`, `crates/yom-driver/src/linker.rs`).
- **Contracts (P1.25–P1.30)** verified against `docs/CONTRACTS.md` Phase 1
  profile:
  - contiguous `requires* ensures*` prefix, E1106/E1107/E1104 placement and
    reservation rules, `result` contextual in non-void `ensures` only (E2014
    outside; E2002 for body locals / unbound body `result`), E2013 for every
    call, E2012 for non-bool root, E2007 for member/index;
  - preconditions run once in source order after argument binding and before
    body; postconditions run once on every explicit/implicit/contract-only
    return; return expression evaluated once into a `$result` local before
    ensures;
  - exact native fatal lines (category, function name, keyword line/column);
    evaluation traps inside predicates/returns keep their own category and
    innermost checked-expression span; postconditions are skipped when return
    evaluation traps;
  - clauses rejected in tests/nested blocks/top level; `old`/`invariant`
    reserved with E1107;
  - all 24 `fixtures/contracts/` fixtures assert the exact ordered
    `expected_codes` from the manifest and pass; 6 valid fixtures run natively
    with the expected output; checks are unconditional in debug and release.
- **CLI**: `check`/`build`/`run`/`test` with `--json`, `-o`, `--filter`, `--`,
  exit codes 0/1/2/3, stdout/stderr separation, isolated subprocess test runner,
  JSON test report schema, and unimplemented `new`/`fmt`/`inspect` remaining
  `E0001`/exit 2.

## 3. Findings

### F1 — Blocking (functional/spec): `E0103` is never produced; a missing `main` is reported as internal `E9002` with exit 3

- **Spec**: `docs/ADR-004.md:84` allocates `E0103` = "Missing `main` entry point
  for build/run"; `crates/yom-diagnostics/src/code.rs:35-36` defines
  `DiagnosticCode::MISSING_ENTRY_POINT`. `MISSING_ENTRY_POINT` is used nowhere
  in production code (only listed in the catalog test at `code.rs:159`); a grep
  for `DiagnosticCode::MISSING_ENTRY_POINT` outside `code.rs` finds no match.
- **Actual code path**: `crates/yom-driver/src/pipeline.rs:241` calls
  `linker::link_entry`; `crates/yom-driver/src/linker.rs:32` calls
  `yom_codegen::emit_object`; `crates/yom-codegen/src/emit.rs:143-151` returns
  `CodegenError::MissingEntryPoint`; `CodegenError::to_diagnostic()`
  (`crates/yom-codegen/src/lib.rs:61-67`) always emits `E9002` with
  `"internal compiler error: code generation failed: ..."`; `build_file`
  (`crates/yom-driver/src/pipeline.rs:248-253`) sets `internal: true` for any
  link error, so `yom_cli`'s `diagnostic_exit`
  (`crates/yom-cli/src/lib.rs:545-551`) returns 3.
- **Evidence**:
  - `rbuild cargo run --locked -p yom-cli -- build fixtures/grammar/valid/expressions_precedence.yom`
    (job `20261225T205743Z-f2b1775c3de5`):
    `error[E9002]: internal compiler error: code generation failed: missing entry point: function \`main\` was not found`,
    exit **3**.
  - `rbuild cargo run --locked -p yom-cli -- build --json fixtures/grammar/valid/expressions_precedence.yom`
    (job `20261225T212258Z-7dce33876c28`): JSON diagnostic code `E9002`, exit
    **3**.
  - `yom run /tmp/no_main_probe.yom` (job
    `20261225T205931Z-146212e3cac0`): same `E9002` internal error, exit **3**.
- **Expected**: `E0103` user error, no "internal compiler error" wording, exit 1,
  no artifact, with tests in `yom-driver` and `yom-cli` (human + JSON).
  `check_file` should continue to accept modules without `main`.
- **Suggested fix**: before calling codegen in `build_file` (or by returning a
  structured `MissingEntryPoint` outcome from `link_entry`), check
  `verified.module().functions.iter().any(|f| f.name == "main")` and return
  `Diagnostic::error(DiagnosticCode::MISSING_ENTRY_POINT, ...)` with
  `internal: false`.

### F2 — High (Phase 1 exit gate): native and interpreter disagree when printing floats

- **Code**: interpreter `crates/yom-mir/src/interpret.rs:169-178`
  (`Value::format_for_print`) uses `f32::to_string()`/`f64::to_string()` (Rust
  shortest round-trip `Display`); native `crates/yom-runtime/src/runtime.c:34-42`
  uses `printf("%g\n", ...)` (6 significant digits, exponent notation).
  `crates/yom-runtime/src/lib.rs:85-93` Rust `format_f32`/`format_f64` helpers
  mirror Rust `Display`, not the C shim, and are only used in tests.
- **Evidence** for:
  ```yom
  fn main():
      print(1000000.0)
      print(1.23456789)
      let f: f32 = 1.23456789
      print(f)
  ```
  - Native `yom run` (job `20261225T205911Z-9e77ebdaab6e`):
    ```text
    1e+06
    1.23457
    1.23457
    ```
  - Interpreter on verified MIR (job `20261225T210850Z-e57edd262d6f`):
    ```text
    1000000
    1.23456789
    1.2345679
    ```
- **Impact**: `docs/PHASES.md` Phase 1 exit gate requires interpreter/native
  equivalence; `docs/TESTING.md` says no phase is complete with failing
  conformance tests. `docs/phase-1/REVIEW.md:127-131` documents this as a known
  limitation, and `crates/yom-driver/tests/differential.rs` only prints values
  where `%g` and Rust `Display` coincide (`1.5`, `3.75`, etc.).
- **Suggested fix**: define one canonical float print format and implement it
  identically in the interpreter and the native runtime (for example, make the
  interpreter match the C formatting exactly, or replace the C `%g` helpers with
  a formatter matching Rust's shortest representation). Add differential tests
  for large/small values, `f32` and `f64`, and values with more than 6
  significant digits. Remove or align the unused Rust helpers in `yom-runtime`.

### F3 — Medium (P1.07 robustness): `yom_parser::parse` hangs forever on a non-empty token slice that does not end in `TokenKind::Eof`

- **Code**: `crates/yom-parser/src/parser.rs:32-49` only synthesizes `Eof` when
  `tokens` is empty; `bump()` (`parser.rs:88-94`) refuses to advance past the
  last token; `sync_to_declaration()` (`parser.rs:899-914`) and
  `sync_to_line_end()` (`parser.rs:889-897`) loop `while !self.at_eof()` calling
  `bump()`. If the last token is not `Eof`, `at_eof()` stays false and `bump()`
  never advances. This contradicts the doc comment "The parser never panics or
  loops forever on malformed input" (`parser.rs:29-31`), although the next
  sentence states the `Eof` expectation.
- **Evidence**: a probe compiled against the workspace rlibs called
  `parse(&[Token { kind: TokenKind::Newline, span: SourceSpan::new(SourceId::from_index(0), Span::empty(0)) }])`
  — job `20261225T210821Z-29a40ba938e6` printed `before parse`, then
  `timeout 5` killed it with exit code **124**.
- **Impact**: library callers can hang; the compiler pipeline is unaffected
  because `yom_lexer::lex` always appends `Eof`.
- **Suggested fix**: in `parse`, if the last token is not `Eof`, append a
  synthetic trailing `Eof` token (using the last token's span end), or make
  `bump()`/`at_eof()` treat the end of the slice as EOF. Add a recovery test for
  non-EOF-terminated slices.

### F4 — Medium (P1.04/P1.07 robustness): deeply nested expressions abort the process with a stack overflow instead of a diagnostic

- **Code**: `crates/yom-parser/src/expr.rs` recurses through `parse_expr` →
  `parse_or` → … → `parse_primary` (`expr.rs:10-29`, grouping at
  `expr.rs:268-273`) with no depth limit; later passes (`lower_expr`/type
  checking and AST drop) are recursive too. The existing "deep nesting" test only
  uses depth 64 (`crates/yom-parser/tests/recovery.rs:111-122`).
- **Evidence** with
  `fn main():\n    let x = ((((…1…))))\n`:
  - First probe (job `20261225T211541Z-70c16c234773`): depth 100 → exit 0;
    depth 1000 → exit **134**, stderr `thread 'main' (...) has overflowed its
    stack` / `fatal runtime error: stack overflow, aborting`.
  - Debug `/workspace/target/debug/yom check` (job
    `20261225T211604Z-2f43a42c5f7b`): depth 500 → exit 0; depth **750** → exit
    **134**, same stack-overflow abort.
  - Release `/workspace/target/release/yom check` (job
    `20261225T211624Z-dc54eabd48a1`): depth 2000 → exit 0; depth **5000** →
    exit **134**, same stack-overflow abort.
  - `docs/phase-1/PLAN.md` P1.07 requires adversarial deep nesting to complete
    normally and report `E11xx` diagnostics.
- **Suggested fix**: add an explicit nesting-depth counter to the parser (and
  propagate the limit through recursive passes), emit a normal `E11xx`
  diagnostic when exceeded, and add tests at the limit and beyond in both debug
  and release.

### F5 — Minor (documentation/dead code)

- `docs/phase-1/PLAN.md:5-8` still says P1.25–P1.30 "remain pending starter
  work orders", contradicting the refined contract section later in the same
  file (`docs/phase-1/PLAN.md:477+`) and the ledger (all 30 tasks are `review`).
- `docs/phase-1/PLAN.md:367` describes `fatal error: <kind> at line:column` and
  `std::process::abort`; the runtime prints
  `fatal error: <category> at line L, column C` from C and calls C `abort()`
  (`crates/yom-runtime/src/runtime.c:59-87`).
- `docs/phase-1/PLAN.md:384` mentions runtime discovery by current-exe dir and
  `YOM_RUNTIME_LIB`; `yom-driver` instead embeds `RUNTIME_ARCHIVE` from
  `yom-runtime` (`docs/ADR-004.md` D5).
- `docs/phase-1/REVIEW.md:36` says "4 token snapshots"; there are 5 snapshot
  files (`tokens_core`, `tokens_indent`, `tokens_eof_dedent`, `tokens_empty`,
  `tokens_literals`) across 4 tests.
- `docs/ARCHITECTURE.md:66` says `yom-driver` performs "version checks";
  `RUNTIME_ABI_VERSION` (`crates/yom-runtime/src/lib.rs:21`) is never consulted
  by the driver (safe today only because the archive is compiled into the same
  build).
- `docs/phase-0/PLAN.md:226` says the schema has no
  `allowed_files`/`inputs`/`outputs`; `planning/task.schema.json:100-129` now
  defines them (plus `fixtures` and `unresolved_semantics`).
- `crates/yom-codegen/src/lib.rs:221-227` has an unused `type_name` function
  with `#[allow(dead_code)]`.
- `crates/yom-runtime/build.rs:14-37` hardcodes `cc`/`ar` and does not pass
  `-Werror`; acceptable for Linux x86-64 Phase 1, but worth documenting or
  honoring `CC`/`AR` later.

## 4. Safety and architecture checks

- No `unsafe` in any Rust source under `crates/`; workspace lint
  `unsafe_code = "forbid"` is applied by every crate
  (`[lints] workspace = true`).
- No compiler crate depends on `yom-cli`; `yom-cli` talks to `yom-driver` only
  for compilation/execution. `yom-codegen` depends on `yom-mir` and accepts only
  `&VerifiedMir`; no raw-MIR API exists.
- `VerifiedMir` has a private field and is constructed only at
  `crates/yom-mir/src/verify.rs:45`.
- Spans are preserved through AST, HIR, MIR, traps and runtime fatal lines.
- Contract checks are emitted unconditionally; no compiler or runtime option
  disables them; debug and release execute the same checks in the same order.
- No Phase 2+ features were implemented: no `yom-ownership`, no drop/RC/borrow
  machinery, `old`/`invariant` are rejected (`E1107`), imports are parsed but
  not loaded, and member/index expressions are rejected semantically.

## 5. Probe evidence (native vs interpreter)

A small probe binary was compiled on the builder against the workspace rlibs
(`yom_lexer`, `yom_parser`, `yom_resolve`, `yom_types`, `yom_hir`, `yom_mir`,
`yom_source`) and used to execute the reference interpreter on arbitrary source
files. Native runs used `/workspace/target/debug/yom run`.

- **Trap parity** (job `20261225T211909Z-f4bd878ea271`): division by zero,
  i8/i16/u16 overflow/underflow, negation of i8 MIN, i32 `MIN / -1`,
  `MIN % -1`, float divide by zero, assertion failure, division-by-zero traps
  inside precondition and postcondition. All matched exactly, for example:
  ```text
  ===== t1 =====
  -- native --
  stderr: fatal error: division by zero at line 3, column 13|
  exit=1
  -- interp --
  TRAP DivideByZero line=3 column=13
  ===== t6 =====
  -- native --
  stderr: fatal error: integer overflow at line 4, column 13|
  exit=1
  -- interp --
  TRAP Overflow line=4 column=13
  ===== t9 =====
  -- native --
  stdout: before|
  stderr: fatal error: assertion failed at line 3, column 5|
  exit=1
  -- interp --
  stdout: before
  TRAP AssertionFailed line=3 column=5
  ===== t10 =====
  -- native --
  stderr: fatal error: division by zero at line 2, column 14|
  exit=1
  -- interp --
  TRAP DivideByZero line=2 column=14
  ```
- **Short-circuit and `result` scoping** (jobs `20261225T211330Z-0c474823956b`,
  `20261225T211349Z-735aa012a376`, `20261225T211650Z-f1e2a1bbfe65`):
  - `requires x == 0 or 10 / x > 0` with `x = 0` and `x = 2` prints `body`
    twice and exits 0 in both modes.
  - `requires x != 0 and 10 / x > 0` with `x = 0` fails as
    `fatal error: precondition failed in function \`f\` at line 2, column 5`
    (native) / `TRAP PreconditionFailed` at the same clause span (interpreter).
  - `result` in non-void `ensures` shadows a parameter named `result`
    (function returns 5, parameter is 100, `ensures result == 5` passes);
    `result` in `requires` and void `ensures` refers to the parameter;
    `requires result > 0` + `ensures result == 5` both behave correctly.
- **Numeric matrix** (job `20261225T211419Z-2dd51189cf33`): i8/i16/i32/i64,
  u8/u16/u32/u64 comparisons and boundaries, compound assignment, f32
  arithmetic/comparison, string equality with `\t`; native and interpreter
  output identical.
- **ABI probe** (jobs `20261225T211144Z-b0df5ddec19c`,
  `20261225T211801Z-c623bf45d587`): `string` parameters and returns, `f32` and
  `f64` parameters/returns, `i8`/`u8`/`i16` parameters/returns, `bool`
  parameters, and recursive `fib` over `u8` all produced identical native and
  interpreter output (`Yom`, `Yom`, `3.75`, `3.75`; `127`, `200`, `345`,
  `true`, `false`, `55`).
- **Unreachable blocks and contract-only bodies** (jobs
  `20261225T212224Z-5120c905b1dd`, `20261225T212328Z-af230e420aa4`): unreachable
  code after `return` in `void`/non-void functions and after exhaustive
  `if`/`else` returns runs correctly; `main -> int` with `ensures result == 7`
  exits 7; files without a trailing newline and comment-only files work in both
  modes.
- **Recursion with contracts** (job `20261225T212400Z-23ffaeddf3c3`):
  recursive `sum` with `ensures result >= n` prints 15; recursive `bad` with
  `ensures result >= 100` fails natively with
  `fatal error: postcondition failed in function \`bad\` at line 3, column 5`
  and the interpreter reports `TRAP PostconditionFailed line=3 column=5`.

## 6. Raw command outputs

### `rbuild --profile check` (job `20261225T212037Z-fe9d2204b149`)

```text
    Finished `test` profile [unoptimized + debuginfo] target(s) in 0.09s
...
test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 29 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.17s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.04s
test result: ok. 13 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.26s
test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.20s
test result: ok. 13 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.32s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.10s
test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 15 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s
test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.09s
test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.06s
test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s
test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.02s
test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.02s
test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
test result: ok. 20 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.02s
test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
...
upload=3.6s queue=0.005s sync=0.146s build=17.235s publish=0s build_exit=0 job=passed
Job passed: 20261225T212037Z-fe9d2204b149
```

(41 non-doc test binaries; 315 tests total, 0 failed, 0 ignored; doc-tests all
0 passed.)

### `rbuild cargo test --workspace --locked --release` (job `20261225T205743Z-0a81c012b397`)

```text
running 3 tests ... test result: ok. 3 passed
running 8 tests ... test result: ok. 8 passed
running 29 tests ... test result: ok. 29 passed
running 10 tests ... test result: ok. 10 passed
running 13 tests ... test result: ok. 13 passed
running 12 tests ... test result: ok. 12 passed
running 2 tests ... test result: ok. 2 passed
running 11 tests ... test result: ok. 11 passed
running 7 tests ... test result: ok. 7 passed
running 13 tests ... test result: ok. 13 passed
running 8 tests ... test result: ok. 8 passed
running 7 tests ... test result: ok. 7 passed
running 15 tests ... test result: ok. 15 passed
running 4 tests ... test result: ok. 4 passed
running 11 tests ... test result: ok. 11 passed
running 11 tests ... test result: ok. 11 passed
running 9 tests ... test result: ok. 9 passed
running 12 tests ... test result: ok. 12 passed
running 10 tests ... test result: ok. 10 passed
running 9 tests ... test result: ok. 9 passed
running 7 tests ... test result: ok. 7 passed
running 8 tests ... test result: ok. 8 passed
running 7 tests ... test result: ok. 7 passed
running 3 tests ... test result: ok. 3 passed
running 11 tests ... test result: ok. 11 passed
running 4 tests ... test result: ok. 4 passed
running 20 tests ... test result: ok. 20 passed
running 5 tests ... test result: ok. 5 passed
running 4 tests ... test result: ok. 4 passed
running 7 tests ... test result: ok. 7 passed
running 2 tests ... test result: ok. 2 passed
running 1 tests ... test result: ok. 1 passed
running 12 tests ... test result: ok. 12 passed
running 9 tests ... test result: ok. 9 passed
running 11 tests ... test result: ok. 11 passed
upload=6.0s queue=1.771s sync=0.091s build=10.429s publish=0s build_exit=0 job=passed
Job passed: 20261225T205743Z-0a81c012b397
```

(Summary lines condensed; the full run was 315 passed, 0 failed, 0 ignored.)

### `rbuild env 'RUSTDOCFLAGS=-D warnings' cargo doc --workspace --no-deps --locked` (job `20261225T212100Z-f7231040a9d7`)

```text
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.16s
   Generated /workspace/target/doc/yom_ast/index.html and 14 other files
upload=2.9s queue=0.002s sync=0.105s build=1.822s publish=0s build_exit=0 job=passed
Job passed: 20261225T212100Z-f7231040a9d7
```

### F1 evidence

```text
$ rbuild cargo run --locked -p yom-cli -- build fixtures/grammar/valid/expressions_precedence.yom
Job: 20261225T205743Z-f2b1775c3de5
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.20s
     Running `target/debug/yom build fixtures/grammar/valid/expressions_precedence.yom`
error[E9002]: internal compiler error: code generation failed: missing entry point: function `main` was not found
upload=5.9s queue=0.002s sync=0.089s build=1.818s publish=0s build_exit=3 job=failed

$ rbuild cargo run --locked -p yom-cli -- build --json fixtures/grammar/valid/expressions_precedence.yom
Job: 20261225T212258Z-7dce33876c28
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.10s
     Running `target/debug/yom build --json fixtures/grammar/valid/expressions_precedence.yom`
{"schema_version":1,"diagnostics":[{"code":"E9002","severity":"error","message":"internal compiler error: code generation failed: missing entry point: function `main` was not found","span":null,"related":[],"fixes":[]}]}
upload=2.8s queue=0.002s sync=0.102s build=2.955s publish=0s build_exit=3 job=failed

$ rbuild cargo run --locked -p yom-cli -- run /tmp/no_main_probe.yom
Job: 20261225T205931Z-146212e3cac0
error[E9002]: internal compiler error: code generation failed: missing entry point: function `main` was not found
exit_code=3
```

### F2 evidence

```text
$ rbuild --no-sync bash -c "... /workspace/target/debug/yom run /tmp/float_probe.yom ..."
Job: 20261225T205911Z-9e77ebdaab6e
fn main():
    print(1000000.0)
    print(1.23456789)
    let f: f32 = 1.23456789
    print(f)
1e+06
1.23457
1.23457
exit_code=0

$ /tmp/float_interp_probe   (job 20261225T210850Z-e57edd262d6f)
interpreter stdout:
1000000
1.23456789
1.2345679
interpreter outcome: Exited { code: 0 }
```

### F3 evidence

```text
$ /tmp/hang_probe   (job 20261225T210821Z-29a40ba938e6)
before parse
exit_code=124
```

(`/tmp/hang_probe` called `yom_parser::parse` with a single
`TokenKind::Newline` token and no trailing `Eof`; `timeout 5` killed it.)

### F4 evidence

```text
$ /workspace/target/debug/yom check /tmp/yom_probe/deep.yom   (job 20261225T211604Z-2f43a42c5f7b)
depth=100 exit=0 err=
depth=150 exit=0 err=
depth=200 exit=0 err=
depth=250 exit=0 err=
depth=300 exit=0 err=
depth=400 exit=0 err=
depth=500 exit=0 err=
/tmp/deep2.sh: line 6: 79066 Aborted ... timeout 15 "$bin" check /tmp/yom_probe/deep.yom ...
depth=750 exit=134 err= thread 'main' (79067) has overflowed its stack fatal runtime error: stack overf

$ /workspace/target/release/yom check /tmp/yom_probe/deep.yom   (job 20261225T211624Z-dc54eabd48a1)
release depth=1500 exit=0 err=
release depth=2000 exit=0 err=
release depth=5000 exit=134 err= thread 'main' (79246) has overflowed its stack fatal runtime error: stack overflow, aborting
release depth=10000 exit=134 err= thread 'main' (79262) has overflowed its stack fatal runtime error: stack overflow, aborting
release depth=50000 exit=134 err= thread 'main' (79280) has overflowed its stack fatal runtime error: stack overflow, aborting
```

### GitHub Actions (via `gh`)

```text
{"conclusion":"success","headBranch":"phase-1","headSha":"1dede4538aa39ab867f6f6d5ec18216103718003","workflowName":"CI"}
{"conclusion":"success","headBranch":"phase-1","headSha":"ddb177898d21994ed691234bc539cb66b5a0ec4e"}

✓ phase-1 CI · 51847355635
JOBS
✓ release build and test (Linux x86-64) in 1m58s (ID 160291886613)
✓ fmt, clippy, build and test (Linux x86-64) in 1m34s (ID 160291886817)

✓ phase-1 CI · 51845119596
JOBS
✓ fmt, clippy, build and test (Linux x86-64) in 1m35s (ID 160284672684)
✓ release build and test (Linux x86-64) in 2m43s (ID 160284673103)
```

## 7. Recommendation

- Keep P1.01–P1.30 in `review`; mark P1.07, P1.21, P1.22 (F1/F3/F4) and
  P1.15/P1.20/P1.24 (F2) as needing changes before `completed`.
- Keep the Phase 1 gate `pending` until F1 and F2 are fixed (and F3/F4 preferably
  too), then re-run:
  - `rbuild --profile check`
  - `rbuild cargo test --workspace --locked --release`
  - `rbuild env 'RUSTDOCFLAGS=-D warnings' cargo doc --workspace --no-deps --locked`
- Correct the F5 documentation inaccuracies in the same change.
- `docs/phase-1/REVIEW.md` is otherwise accurate about test counts, job results
  and contract behavior. Its known-limitations section honestly discloses F2,
  but F2 still conflicts with the stated Phase 1 exit gate unless the Lead
  explicitly accepts and records the limitation.
