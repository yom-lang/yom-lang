# Phase 2 Independent Re-Review After Corrections (B1-B9)

Date: 2026-12-26
Scope: commit `896bd0c` ("Address Phase 2 independent review findings B1-B9")
on branch `phase-2`, re-checking `docs/phase-2/REVIEW-INDEPENDENT.md` (review of
`ba5eff3`).
Reviewer verdict: **PASS.** All blocking findings B1-B4 are fixed and
independently reproduced as fixed; B5-B9 are also fixed. One minor residual in
the verifier's `Drop` guard heuristic and a few cosmetic nits remain and are
listed below.

The Phase 2 gate still requires explicit Lead/owner approval, and
`planning/progress.json` still reports `phase_gates.P2: "pending"`.

## 1. Independent gates on `896bd0c`

| Check | Result |
|---|---|
| `rbuild --profile check` | **Passed** — job `20261226T044422Z-92615d798aff`; **395 tests** passed, 0 failed, 0 ignored |
| `rbuild cargo test --workspace --locked --release` | **Passed** — job `20261226T044557Z-fc39376b0d92`; **395 tests** passed, 0 failed, 0 ignored |
| `rbuild env 'RUSTDOCFLAGS=-D warnings' cargo doc --workspace --no-deps --locked` | **Passed** — job `20261226T044557Z-547d0f3ada24` |
| GitHub Actions `CI` run `51898203713` | **Success** on `headSha 896bd0c6cf44fc4b37b305606172b82dc7993747`; both jobs green |

Test count grew from 388 to 395 (+7): driver `phase2.rs` 32 -> 35,
`yom-mir/tests/phase2.rs` 3 -> 5, `yom-types/tests/phase2.rs` 9 -> 11.
All 18 Phase 2 tasks remain in `review` with evidence.

## 2. Finding-by-finding verification

### B1 — Short-circuit heap-temp leak / one-branch drop: RESOLVED

- **Change:** `crates/yom-mir/src/lower.rs` `lower_logical` now records
  `left_mark = pending_temps.len()` before lowering the left operand, calls
  `emit_drop_temps_since(left_mark, span)` before the branch (so left temps are
  dropped on both the taken and short-circuit paths), and uses a separate
  `right_mark` inside `rhs_block` so only right-created temporaries are dropped
  there.
- **Independent reproducers (job `20261226T044645Z-b2d09029733d`):**
  - `let x = ("a" + "b") == "xx" and true; print(x)`:
    previous abort `memory leak: 4 allocation(s) still live`; now native and
    interpreter print `false`, exit **0**, no leak.
  - Instrumented `leak_and`/`leak_or`:
    native now `stdout: false|1|` and `true|1|`, exit 0, stderr empty;
    interpreter prints `false`/`1` and `true`/`1`, `EXIT 0`.
    `ok_and` still prints `f|true|1|`, exit 0.
  - Contract `requires ("a" + "b") == "ab" or true` and loop invariant with the
    same predicate: both now print `done`, exit **0**, no leak.
  - Enclosing-call case `g(s + "b", true and f())`: previously rejected with
    `E2001` on the left temp; now `yom check` exits 0 and native/interpreter
    print `f`, `ab`, `true`, exit 0.
- **Additional checks (job `20261226T045104Z-a66e377ff92c`):** nested
  `and`/`or` with heap temporaries in both operands, short-circuit inside an
  `if` condition, and a `while` condition with heap temps; native and
  interpreter outputs match, leak deltas are exact (`1` for the surviving `s`,
  `0` for temp-only loops).

### B2 — Unsound aggregate join: RESOLVED

- **Change:** `crates/yom-ownership/src/lib.rs` `join_aggregate` no longer
  returns all-`LIVE` when one side is `None`; it preserves tracked bits
  (`status | LIVE`), and the differing-length `Some`/`Some` case yields all
  `UNINIT | MOVED | LIVE` bits.
- **Independent reproducers (job `20261226T044700Z-401e81fc0558`):**
  - Struct/string `if false: h = make(); print(h.text)`:
    `yom check` now exits **1** with
    `error[E2015]: use of uninitialized field in \`h\`` at line 9, column 11.
  - Int-field variant (`print(h.n)`): `E2015: use of uninitialized field in
    \`h\`` at line 13, column 11.
  - Array variant `var xs: [string; 2]; if false: xs = make_arr();
    print(xs[0])`: `E2015: use of uninitialized array element in \`xs\``.
  - Control case with unconditional `h = make()`: still `yom check` exit 0,
    prints `made`, exit 0 in both native and interpreter.
- No valid Phase 2 fixture regressed (395 tests pass).

### B3 — Drop order on early exits: RESOLVED

- **Change:** `crates/yom-mir/src/lower.rs` `emit_drop_scopes_down_to` now
  collects scopes and locals in declaration order; `emit_drop_list` performs
  the single reversal.
- **Independent MIR dump (jobs `20261226T044717Z-c9e3afba0fad`,
  `20261226T045026Z-fafa39bd88d5`):**
  - `early` return: `Drop b`, `Drop a` (was `Drop a`, `Drop b`); both return
    paths now drop in reverse order.
  - `normal` block exit: `Drop b`, `Drop a` (unchanged).
  - `continue` inside a loop with `c` in the inner scope: `Drop c`, `Drop b`,
    `Drop a`; `break` with `d` in the loop body: `Drop d`, `Drop b`, `Drop a`.
- The new MIR test `early_exit_drop_order_is_reverse_across_nested_scopes`
  asserts the same order and passed in debug and release gates.

### B4 — Oversized array lengths / unchecked layout arithmetic: RESOLVED

- **Change:** `crates/yom-types/src/lib.rs` adds `MAX_ARRAY_LENGTH = 1 << 20`
  and `MAX_AGGREGATE_BYTES = 64 MiB`; `crates/yom-types/src/check.rs` now
  validates array layouts in `resolve_type`/literal lowering and uses
  `layout.rs` checked alignment/array layout plus checked field-offset
  arithmetic, with distinct cycle vs layout errors.
  `yom-mir/src/lower.rs`, `yom-ownership/src/lib.rs` and
  `yom-mir/src/interpret.rs` bound array lengths before allocating metadata.
- **Independent verification (job `20261226T044732Z-fce12fcddab1`, debug and
  release binaries):**
  - `var xs: [int; 18446744073709551615]` ->
    `error[E2008]: array length 18446744073709551615 exceeds the Phase 2 limit of 1048576 elements`,
    exit 1 (was panic `capacity overflow`, exit 101).
  - `let xs = [1; 18446744073709551615]` ->
    `error[E2008]: array repeat count 18446744073709551615 exceeds the Phase 2 limit of 1048576 elements`,
    exit 1 (was accepted by type checking; MIR lowering would loop for `count`).
  - `struct Big: a: [u8; 18446744073709551615]; b: u8` ->
    `error[E2008]: array length ... exceeds the Phase 2 limit ...`, exit 1 in
    both debug and release (was debug panic at `check.rs:2099` and release exit
    0 with a wrapped layout).
  - `struct Big: a: [int; 18446744073709551615]` -> the same `E2008` user
    error (no misleading recursive-cycle diagnostic).
  - A struct with nine `[int; 1048576]` fields (72 MiB) reports
    `error[E2017]: struct \`Big\` has an invalid layout: struct size 75497472 exceeds the Phase 2 limit of 67108864 bytes`
    (job `20261226T044904Z-9d9e8dbd18a7`), exit 1.
- The new type tests (`oversized_array_and_aggregate_layouts_are_user_errors`)
  and verifier oversized-local test pass.

### B5 — `clone(void_expr)` internal error: RESOLVED

- **Change:** `crates/yom-types/src/check.rs` `infer_builtin_call` `"clone"`
  now emits `E2005` `"cannot clone a value of type \`void\`"` when the argument
  is void.
- **Independent verification (job `20261226T044904Z-9d9e8dbd18a7`):**
  - `let x = clone(print(1))` -> `error[E2005]: cannot clone a value of type
    \`void\`` at the `print(1)` span, exit 1.
  - `let x = clone(v())` (void function) -> the same `E2005`, exit 1.
  - No `E9001`/internal error remains.

### B6 — Verifier malformed-MIR acceptance: RESOLVED (one minor residual below)

- **Change:** `crates/yom-mir/src/verify.rs` now:
  - validates duplicate struct symbols and `MirStruct` metadata (alignment,
    size limit, duplicate fields, field type/layout, field offset alignment and
    bounds) via `validate_struct_metadata`;
  - validates function/local/return type layouts via `type_layout_checked`;
  - checks `Clone` and `CallTarget::Clone` operands with `check_operand`
    (type, constant kind, initialization);
  - rejects `Drop` of an uninitialized local unless the block is reached from
    a `Branch` on the compiler-generated `$flag_<local>` local whose target
    begins with that local's `Drop`.
- **Independent verification (jobs `20261226T044919Z-24045a3a06ff`,
  `20261226T044937Z-76a080ccb0d3`):**
  - `clone uninit: Err(["internal compiler error: invalid MIR: use of
    uninitialized local %0 in clone"])`
  - `drop uninit: Err(["internal compiler error: invalid MIR: use of
    uninitialized local %0 in drop"])`
  - `call clone uninit: Err(["internal compiler error: invalid MIR: use of
    uninitialized local %0 in clone argument"])`
  - `bad struct layout` (field offset 100 in 8-byte layout):
    `Err(["... field \`x\` offset 100 is not aligned to 8",
    "... field \`x\` at offset 100 with size 8 exceeds layout size 8"])`
  - The new MIR test `verifier_rejects_uninitialized_clone_drop_call_and_bad_metadata`
    also verifies a legitimate `$flag_0`-guarded conditional drop is accepted.
- **Minor residual (non-blocking):** the `$flag_<N>` guard is recognized by
  local name and block shape, not by proving the flag belongs to that local.
  A deliberately crafted `MirModule` with a bool local named `$flag_0` set to
  `true` and branching to a block that starts with `Drop` of an uninitialized
  local `0` still verifies (`spoofed guarded drop: Ok("OK")`). Source programs
  cannot name `$flag_*` locals, and codegen leaves local stack slots
  uninitialized, so hardening (for example zero-initializing stack slots in
  `yom-codegen/src/emit.rs`, or tracking guard provenance in the verifier)
  would close this residual.

### B7 — Duplicate `E2005` diagnostics: RESOLVED

- **Change:** removed the redundant inner expected-type/length reports in
  `infer_struct_literal`, `infer_array_literal` and `infer_array_repeat`; the
  outer `infer_expr` now reports one mismatch.
- **Independent verification (job `20261226T044953Z-decd661096a8`):**
  - `let p: Q = P { x: 1 }` -> one diagnostic:
    `error[E2005]: expected \`Q\`, found \`P\``.
  - `let xs: [int; 3] = [1, 2]` -> one diagnostic:
    `error[E2005]: expected \`[int; 3]\`, found \`[int; 2]\``.
  - `let x: [int; 2] = [1; 3]` -> one diagnostic:
    `error[E2005]: expected \`[int; 2]\`, found \`[int; 3]\``.

### B8 — Internal struct IDs in diagnostics: RESOLVED (in `yom-types`)

- **Change:** `TypeChecker::display_type` resolves struct symbols to declared
  names (and formats array types), and is used throughout user-facing
  `yom-types` diagnostics.
- **Independent verification:** the B7 outputs now show `Q`/`P` and
  `[int; 3]`/`[int; 2]`; the new type test also checks `print(p)` reports
  `` `P` `` and no `struct#` text.
- **Minor residual:** `crates/yom-ownership/src/lib.rs:470` still formats
  `dest_ty` directly in the defensive `E2016` message
  (`"implicit copy of non-Copy value of type \`{dest_ty}\`; use \`clone(...)\`"`),
  which would render `struct#sym#N`. This path is not reachable from source in
  Phase 2 because the type checker rejects non-Copy repeats and MIR lowering
  uses `Move`/`Clone` for non-Copy values, but the message formatting is
  inconsistent with B8.

### B9 — Stale wording and documentation: RESOLVED

- **Parser messages** now say
  ```text
  error[E1107]: `invariant` is only allowed in struct declarations or at the start of a `while` body
  ```
  for function-body/top-level/expression uses of `invariant`, and
  `` `old(...)` is only allowed in `ensures` clauses `` for top-level `old`.
  Verified via `yom check` job `20261226T044953Z-decd661096a8`.
- **Docs:** `docs/GRAMMAR.md` now documents Phase 2 syntax additions;
  `docs/ADR-004.md` adds D3b superseding the Phase 1-only statements;
  `docs/phase-2/REVIEW.md:133` now says nested arrays are rejected with
  `E2006`; `README.md` clarifies the Phase 1 historical `old`/`invariant`
  wording.
- **Minor doc nit:** `docs/GRAMMAR.md` comments `invariant` as
  `(* only before struct methods/loop statements *)`; the parser allows a struct
  `invariant` anywhere in the struct body (the loop prefix restriction is the
  one enforced in `parse_loop_block`). Nested array literals produce `E2006`
  for the annotation plus `E2005` for the literal (verified job
  `20261226T044953Z-decd661096a8`), which is consistent with the updated test
  expecting `UNKNOWN_TYPE`.
- `planning/phase-01/P1.07.json` and `P1.22.json` already carry the corrected
  counts (10 recovery tests, 31 CLI tests).

## 3. Non-blocking observations carried forward

- Dynamic-index array stores remain conservative (`*slot |= LIVE`), so
  `var xs: [string; 2]` filled via a `while` loop with a variable index is
  rejected with `E2015`; this is documented in `docs/phase-2/REVIEW.md`
  section 5.
- The interpreter's 1,000,000,000-byte buffer cap differs from the native
  runtime's actual-allocation-failure behavior; documented.
- `format_float_g` remains duplicated in `yom-mir` and `yom-runtime`, kept in
  sync by tests.
- `yom-ownership` `E2016` display residual noted in B8.

## 4. Conclusion and recommendation

- **B1, B2, B3, B4, B5, B7, B8, B9: resolved and independently verified.**
- **B6: resolved for the reported cases; one minor name-based guard residual
  remains.**
- No blocking findings remain. Recommend recording the independent re-review as
  **PASS**, keeping P2.01-P2.18 in `review` until the Lead/owner explicitly
  approves the Phase 2 gate, and fixing the B6 guard residual / B8 message nit
  opportunistically.
