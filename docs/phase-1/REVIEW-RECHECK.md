# Phase 1 Independent Re-Review After Corrections

Date: 2026-12-25
Scope: corrections in commit `9918572` ("Address Phase 1 independent review
findings") on branch `phase-1`, re-checking findings F1-F5 of
`docs/phase-1/REVIEW-INDEPENDENT.md`.
Verdict: **PASS.** All five findings are resolved by code, tests and
documentation, and I independently reproduced the fixed behavior. Two minor
non-blocking follow-ups are noted at the end.

The Phase 1 gate still requires explicit Lead/owner approval; P1.01-P1.30
remain in `review` in the planning ledger and `planning/progress.json` still
reports `phase_gates.P1: "pending"`.

## 1. Independent gates on the corrected HEAD (`9918572`)

| Check | Result |
|---|---|
| `rbuild --profile check` (fmt, clippy `-D warnings`, debug build, all tests) | **Passed** — job `20261225T220355Z-83be16e94862`; **323 tests** passed, 0 failed, 0 ignored |
| `rbuild cargo test --workspace --locked --release` | **Passed** — job `20261225T220928Z-466a30f05064`; **323 tests** passed, 0 failed, 0 ignored |
| `rbuild env 'RUSTDOCFLAGS=-D warnings' cargo doc --workspace --no-deps --locked` | **Passed** — job `20261225T220503Z-ede6c37bc04d` |
| GitHub Actions `CI` (via `gh`) | Run `51854211787` on `headSha`
`991857273c8692eda43e5730a810fb442d3d8854`, both jobs ("fmt, clippy, build
and test (Linux x86-64)" and "release build and test (Linux x86-64)") **success** |

The test count grew from 315 to 323 through 8 new tests: 2 CLI integration
(`crates/yom-cli/tests/cli.rs`), 2 driver integration
(`crates/yom-driver/tests/driver.rs`), 1 differential
(`crates/yom-driver/tests/differential.rs`), 2 parser recovery
(`crates/yom-parser/tests/recovery.rs`), 1 MIR interpreter
(`crates/yom-mir/tests/interpreter.rs`).

## 2. Finding-by-finding verification

### F1 — Missing `main` must be `E0103` user error (exit 1), not `E9002` internal (exit 3)

- **Change reviewed**: `crates/yom-driver/src/pipeline.rs` `build_file` now
  checks the verified module for a function named `main` before calling
  `linker::link_entry` and returns a spanless
  `DiagnosticCode::MISSING_ENTRY_POINT` (`E0103`) diagnostic with
  `internal: false` and `artifact: None`. `check_file` is untouched and still
  accepts modules without `main`. `run` goes through `build_file`, so it
  inherits the same behavior.
- **New tests reviewed**: `build_without_main_reports_missing_entry_point_as_user_error`
  (driver), `build_and_run_report_missing_main_as_e0103_user_error` (CLI; human
  and JSON for `build` and `run`, checks no artifact, no `E9002`, no "internal
  compiler error").
- **Independent reproduction** (job `20261225T220533Z-db039fb62cd0`) using
  `fixtures/grammar/valid/expressions_precedence.yom` (no `main`):
  - `yom check <file>` -> exit 0, no output.
  - `yom build -o /tmp/no_main_bin <file>` ->
    `error[E0103]: missing entry point: function `main` was not found`, exit 1,
    artifact does not exist.
  - `yom build --json -o /tmp/no_main_bin <file>` ->
    `{"schema_version":1,"diagnostics":[{"code":"E0103","severity":"error","message":"missing entry point: function `main` was not found","span":null,"related":[],"fixes":[]}]}`,
    exit 1.
  - `yom run <file>` and `yom run --json <file>` -> the same `E0103` diagnostic
    (human stderr / JSON stdout), exit 1, no artifact.
- **Result**: **Resolved.**

### F2 — Interpreter/native float printing must agree

- **Change reviewed**: `crates/yom-mir/src/interpret.rs` adds `format_float_g`
  and uses it for `Value::F32`/`Value::F64`; `crates/yom-runtime/src/lib.rs`
  adds an identical `format_float_g` for `format_f32`/`format_f64`; the
  function bodies are byte-identical (verified by extraction and comparison).
  `crates/yom-runtime/src/runtime.c` documents the canonical format. The
  format is defined in `docs/ADR-004.md` D3: C `printf("%g")`, precision 6,
  six significant digits, trailing fractional zeros removed, fixed notation
  for decimal exponents -4 through 5, signed at least two-digit exponent
  otherwise, and `f32` exactly promoted to `f64` before formatting.
- **New tests reviewed**: `float_printing_uses_canonical_g_format` (MIR
  interpreter), `interpreter_and_native_agree_on_canonical_float_printing`
  (differential, 14 values including `f32`, large/small, rounding boundaries),
  and runtime helper assertions in `yom-runtime/src/lib.rs`.
- **Independent verification**:
  - Recompiled an interpreter probe against the corrected workspace rlibs and
    compared it with the native binary on a 259-value program (job
    `20261225T220759Z-34fff338f9af`): all outputs were byte-identical. Values
    included `0.0`, `-0.0`, `0.1`-`0.3`, `0.5`, `1.5`, `3.75`, `9.999994`,
    `9.999999`, `99.99999`, `100000.0`, `123456.0`, `123456.7`, `999999.0`,
    `999999.5`, `999999.9`, `1000000.0`, `1234567.0`, `0.0001`, `0.00012`,
    `0.000099999`, `0.00009999999`, `0.00001`, `0.000012345678`, negatives,
    `1e20`, `1e-20`, `f32` values, computed `1/3`, `2/3`, `1/7`, `10/3`,
    `1.5*2.0`, `-0.0*1.0`, `inf`, `-inf`, `nan`, `-nan`, and 200
    pseudo-random decimals spanning magnitudes and signs.
    Example native output for the original reproducer:
    `1e+06`, `1.23457`, `1.23457`, matching the interpreter.
  - Extreme magnitudes (job `20261225T220905Z-264629f63aed`): `1e+20`, `1e+40`,
    `1e+60`, `1e+100`, `-1e+100`, `1e-20`, `1e-40`, `1e-60`, `1e-100`,
    `-1e-100` — identical in native and interpreter.
  - Rounding tie cases (job `20261225T221103Z-9c1c184d2f29`): values such as
    `1.000005`, `1.000015`, `9.999999`, `1234.565`, `1234.575`, `999999.5`,
    `0.000999995` produced byte-identical native/interpreter output.
  - Extreme `f32` values (job `20261225T221145Z-5afc1a56458b`): `f32` max
    (`3.40282e+38`), subnormal (`1.4013e-45`), `1.4013e-39`, `1.17549`,
    `1.17549e-38` — identical in native and interpreter.
  - NaN/inf signs: `inf` -> `inf`, `-inf` -> `-inf`, `inf - inf` -> `-nan`,
    `-(inf - inf)` -> `nan`, `0.0 * inf` -> `-nan`, `inf / inf` -> `-nan` in
    both modes.
- **Result**: **Resolved.**

### F3 — `yom_parser::parse` must not hang on a non-empty token slice without `Eof`

- **Change reviewed**: `crates/yom-parser/src/parser.rs` `parse()` now appends
  a synthetic `TokenKind::Eof` at the end of a token slice whose last token is
  not `Eof` (using the last token's file and `Span::empty(last.span.end())`);
  an empty slice still gets an `Eof` at offset 0. The doc comment now states
  this behavior. The old infinite loops in `sync_to_declaration` /
  `sync_to_line_end` are therefore unreachable for public callers.
- **New tests reviewed**: `non_eof_terminated_token_slices_terminate`
  (`Newline`, `Fn` keyword and `Identifier` single-token slices).
- **Independent reproduction** (job `20261225T220552Z-53dc59193476`):
  - Single `TokenKind::Newline` token without `Eof`: prints `before parse`,
    `after parse: 0 diagnostics`, exit code 0 (previously killed by `timeout 5`
    with exit 124 in job `20261225T210821Z-29a40ba938e6`).
  - Single `Identifier("stray")` token without `Eof`: prints `before parse`,
    `after parse: 1 diagnostics`, exit code 0.
- **Result**: **Resolved.**

### F4 — Deep nesting must report a diagnostic instead of overflowing the stack

- **Change reviewed**: new stable code
  `DiagnosticCode::NESTING_TOO_DEEP = "E1108"`
  (`crates/yom-diagnostics/src/code.rs`, in catalog tests), and parser bounds
  `MAX_NESTING_DEPTH = 128` and `MAX_EXPRESSION_NODES = 128`
  (`crates/yom-parser/src/parser.rs`). `parse_expr` bounds expression nesting
  and resets the per-expression node counter at the outermost call; unary
  recursion is bounded separately in `expr.rs`; `make_expr` bounds total
  expression nodes; `parse_block` bounds block nesting and jumps to the final
  token on overflow. All existing fixtures still parse.
- **New tests reviewed**: `deeply_nested_expressions_terminate` (depths
  64/100/127), `nesting_beyond_the_limit_reports_e1108_without_hanging`
  (depths 128/300/1000/5000 plus unary/binary/block nesting),
  `deeply_nested_source_reports_nesting_limit_without_crashing` (driver) and
  `check_reports_nesting_limit_as_e1108_without_crashing` (CLI).
- **Independent reproduction** (job `20261225T220611Z-4bbd754a64c7`), debug and
  release binaries:
  - Parenthesized depth 100 and 127: exit 0, no diagnostics.
  - Depth 128: exit 1, first diagnostic
    `error[E1108]: expression nesting exceeds the Phase 1 limit of 128 levels`.
  - Depth 200, 750, 2000, 5000: exit 1, `E1108`, no stack overflow.
  - Unary `not` chain of 300, `1 +` chain of 300 and 300 nested `if` blocks:
    exit 1 with `E1108` (`block nesting exceeds...` for blocks), no crash.
  - Block depth 128 accepted, 129 rejected (`E1108`); `not` depth 127 accepted,
    128 rejected (`E1108`).
- **Result**: **Resolved.** See residual note R1 below for diagnostic cascade
  behavior at extreme depths.

### F5 — Documentation inaccuracies and dead code

- Verified fixed:
  - `crates/yom-codegen/src/lib.rs`: unused `type_name` and
    `#[allow(dead_code)]` removed.
  - `docs/phase-1/PLAN.md`: P1.25-P1.30 status line updated to "all 30 ...
    implemented and in `review`"; runtime section now documents embedded archive,
    `fatal error: <category> at line L, column C`, C `abort()`, canonical `%g`
    format and `cc`/`ar` behavior; P1.21 now documents embedded
    `RUNTIME_ARCHIVE`, no `YOM_RUNTIME_LIB`, and E0103 missing-main
    diagnostics.
  - `docs/phase-1/REVIEW.md`: token snapshots corrected to 5 files across 4
    tests; float limitation replaced with the canonical format statement;
    review-fix evidence added.
  - `docs/ARCHITECTURE.md`: `yom-driver` row no longer claims "version checks";
    it describes the embedded archive from the same workspace build and
    `RUNTIME_ABI_VERSION` as documentation only.
  - `docs/phase-0/PLAN.md`: schema-field paragraph now matches
    `planning/task.schema.json`.
  - `docs/ADR-004.md` D3/D5: canonical float format, E0103 missing-main,
    runtime archive/build-script behavior documented.
- **Result**: **Resolved.**

## 3. Residual non-blocking observations

1. **R1 — Deep-nesting diagnostics cascade.** At the nesting limit the parser
   records one `E1108` but does not consume the offending token, so each
   unwound grouping level can add an `E1101` (for depth 128: 130 diagnostics;
   depth 2000: 2002 diagnostics). For a 20000-level input, rendering roughly
   17500 diagnostics that each print a 20000-character source line took longer
   than 15 seconds in the debug CLI (job `20261225T220611Z-4bbd754a64c7`,
   exit 124 under `timeout`), while the in-process parser remains fast and
   reports `E1108` first. This is not a crash or unbounded recursion anymore;
   a follow-up could consume the offending token or stop after the first
   `E1108` to keep diagnostics linear.
2. **R2 — Expression-node limit semantics.** `MAX_EXPRESSION_NODES = 128`
   bounds total expression nodes per top-level expression, not just nesting
   depth. For example, 126 nested `f(...)` calls (each call creates a callee
   name, an argument and a call node) already reports `E1108`, and a flat
   arithmetic expression with about 65 terms would exceed the limit. This is
   documented in `docs/phase-1/PLAN.md` and `docs/phase-1/REVIEW.md`, but the
   `docs/ADR-004.md` E1108 row only says "nesting", and the diagnostic message
   says "expression nesting" even when the node limit was hit. Recommend
   aligning the ADR wording/message, or exposing the node limit separately, if
   a larger limit is desired later.
3. **R3 — Duplicated formatter.** `format_float_g` is duplicated verbatim in
   `crates/yom-mir/src/interpret.rs` and `crates/yom-runtime/src/lib.rs`
   (2409 characters each, verified identical). This is a maintenance risk if
   the format ever changes; a shared test-vector table in both crates (or a
   future shared crate below both) would prevent drift.
4. **R4 — Minor ledger/README wording.** `planning/phase-01/P1.07.json` still
   says `recovery.rs (8 tests: ...)` and `planning/phase-01/P1.22.json` still
   says `cli.rs (29 tests)`; the files now have 10 and 31 tests respectively
   (the appended evidence lines record the new tests). `README.md` still says
   Phase 1 is "awaiting independent review / gate approval"; the independent
   re-review is now complete, leaving only gate approval.

## 4. Conclusion

- F1, F2, F3, F4 and F5 are all **resolved** and independently verified.
- No blocking findings remain. The corrected Phase 1 implementation passes the
  full debug and release workspace gates (323 tests each), rustdoc with
  `-D warnings`, and GitHub CI on `9918572`.
- Recommendation: record this re-review as **PASS**, keep P1.01-P1.30 in
  `review`, and let the Lead/owner decide on the Phase 1 gate; do not start
  Phase 2 until `planning/progress.json` `phase_gates.P1` is explicitly
  approved.
