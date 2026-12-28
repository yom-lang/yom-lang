# Phase 2 Owned Memory — Implementation and Validation Report

Date: 2026-12-26
Branch: `phase-2` (based on `main` at `cc98101`, the approved Phase 1 gate)
Status: **Implementation complete; independent re-review PASS; awaiting
Lead/owner gate approval.** Independent review of `ba5eff3`
(`docs/phase-2/REVIEW-INDEPENDENT.md`) requested changes B1-B9; the fixes in
`896bd0c` were independently re-reviewed as **PASS**
(`docs/phase-2/REVIEW-RECHECK.md`), with its minor B6 guard-provenance residual,
B8 ownership message nit and B9 grammar comment nit also addressed in a
follow-up commit. P2.03-P2.18 are implemented with fixtures/tests and remain in
`review` alongside P2.01 and P2.02. The Phase 2 gate remains `pending` until the
Lead/owner explicitly approves it; no Phase 2 task is marked `completed` before
that approval. `planning/progress.json` remains `completed: 42` of 219 with
`phase_gates.P1: "approved"` and `phase_gates.P2: "pending"`.

This report is the review/validation artifact for P2.16 and records the actual
test evidence. No proof or benchmark claims are made.

## 1. Delivered Phase 2 pipeline

| Area | Implementation | Key tests/fixtures |
|---|---|---|
| Layout/allocation (P2.01-P2.02) | `crates/yom-types/src/layout.rs` target layouts; `yom-runtime` checked zeroing allocator with counters and allocation-failure traps | `crates/yom-types/tests/layout.rs`, `crates/yom-runtime/tests/allocator.rs`, `crates/yom-runtime/tests/phase2.rs` |
| Owned heap values (P2.03/P2.07/P2.08) | Unique heap handles for strings, buffers, structs, arrays; MIR `Move`/`MakeString`/`Drop`/`StructAlloc`/`FieldLoad`/`FieldStore`/`ArrayAlloc`/`IndexLoad`/`IndexStore`/`Clone`; hidden drop flags and conditional drop branches; descriptor-driven recursive clone/drop | `crates/yom-mir/tests/phase2.rs`, `fixtures/phase-2/valid/{owned_heap,drop_elaboration,memory_instrumentation}.yom` |
| Copyability/moves/init (P2.04-P2.06) | Recursive Copy classification in `TypeInfo`; `crates/yom-ownership` path-sensitive CFG analysis for move, definite initialization, aggregate part initialization, borrowed escapes/returns and implicit copies, wired before `verify_module` as user diagnostics | `crates/yom-ownership/src/lib.rs`, `crates/yom-types/tests/phase2.rs`, `crates/yom-driver/tests/phase2.rs`, `fixtures/phase-2/invalid/*` |
| Structs/methods (P2.09-P2.10) | `struct` declarations with fields/defaults/invariants/methods, `self`/`mut self` receivers, named construction, field access/mutation, defaults evaluated per construction, flattened method calls and receiver checks | `crates/yom-parser/tests/phase2.rs`, `crates/yom-types/tests/phase2.rs`, `fixtures/phase-2/valid/{struct_methods,copyability}.yom` |
| Strings/arrays/buffers (P2.11-P2.13) | Owned UTF-8 strings (`+`, equality, `clone`, `string_len`, print, drop); `[T; N]` arrays (literals/repeat/index/assignment, empty arrays); dynamic `buffer` with geometric growth, `buffer_new`/`push`/`get`/`len`/`clone`/drop | `crates/yom-driver/tests/phase2.rs`, `crates/yom-runtime/tests/phase2.rs`, `fixtures/phase-2/valid/{strings,owned_heap,arrays_bounds,buffers}.yom` |
| Bounds/instrumentation (P2.14-P2.16) | Mandatory array/buffer bounds checks with expression spans; `alloc_count`/`free_count`/`live_allocations` with interpreter/native parity; interpreter leak check; native `yom_check_leaks` in entry wrappers; stress parity tests | `crates/yom-driver/tests/phase2.rs`, `crates/yom-mir/tests/phase2.rs`, `fixtures/phase-2/{valid/ownership_stress.yom,invalid/bounds_trap.yom}` |
| Invariants/old capture (P2.17-P2.18) | Structure invariants at construction and method entry/normal exit (entry before preconditions, exit after ensures); loop invariants before first condition, back edges/`continue`, and `break`/normal exit; `E2018` external mutation check; `E2020` invariant validation; `old(...)` scalar projection capture once after preconditions before body per `ensures`, `E2019` invalid captures; `invariant failed` trap category | `crates/yom-driver/tests/phase2.rs`, `crates/yom-types/tests/phase2.rs`, `crates/yom-parser/tests/phase2.rs`, `fixtures/phase-2/{valid/invariants_loops.yom,valid/old_captures.yom,invalid/*}` |

## 2. Task ledger mapping

| Tasks | Implementation | Evidence |
|---|---|---|
| P2.01 | `crates/yom-types/src/layout.rs`, `crates/yom-types/tests/layout.rs` | layout integration/unit tests; final gates below |
| P2.02 | `crates/yom-runtime/src/runtime.c` allocator/counters/check_leaks, `crates/yom-runtime/tests/allocator.rs`, `crates/yom-runtime/tests/phase2.rs` | C probes for alignment/zeroing/trapping, strings/buffers/leak check; final gates below |
| P2.03 | MIR owned instructions, interpreter heap model, codegen descriptors/clone/drop, runtime helpers | `owned_heap.yom`, `memory_instrumentation.yom`, `crates/yom-mir/tests/phase2.rs`, `crates/yom-driver/tests/phase2.rs` |
| P2.04 | `TypeInfo::is_copy_type`, Copy aggregate deep-copy descriptors, `E2016` repeat rejection | `copyability.yom`, `implicit_copy.yom`, `crates/yom-types/tests/phase2.rs`, driver `copy_structs_and_copy_arrays_deep_copy` |
| P2.05 | `crates/yom-ownership` move/partial-move/borrow dataflow, `E2001`, pipeline wiring | `use_after_move.yom`, `partial_move.yom`, driver `ownership_branch_loop_and_borrow_rejections` |
| P2.06 | ownership initialization and aggregate part state, `E2015` | `uninitialized_local.yom`, `uninitialized_field.yom`, `one_branch_init.yom`, driver tests |
| P2.07 | MIR scope/temp drop elaboration, conditional flags | `drop_elaboration.yom`, driver `early_return_and_nested_scopes_drop_exactly_once`, `branch_move_reassignment_uses_drop_flags`, `loop_move_and_reassignment_drop_previous_values` |
| P2.08 | partial struct/array initialization and drop metadata | `drop_elaboration.yom`, driver `partial_struct_and_array_drop_only_initialized_owned_parts` |
| P2.09 | struct parser/resolver/type/layout/defaults, `E2017` | `struct_methods.yom`, `struct_errors.yom`, parser/type/driver tests |
| P2.10 | methods/receivers/method calls/contracts | `struct_methods.yom`, `old_captures.yom`, driver `struct_validation_method_receiver_and_invariant_ripple` |
| P2.11 | owned string runtime + `string_len`/concat/clone/equality/drop | `strings.yom`, `owned_heap.yom`, runtime string C probe, driver `owned_strings_concat_clone_len_and_utf8`, `empty_and_escaped_strings_work` |
| P2.12 | fixed arrays literals/repeat/index/assignment/empty arrays/owned elements | `arrays_bounds.yom`, `copyability.yom`, parser/type/driver tests |
| P2.13 | buffers growth/clone/bounds/counters/overflow | `buffers.yom`, runtime buffer C probes, driver buffer tests |
| P2.14 | array/buffer bounds checks and exact spans | `bounds_trap.yom`, driver `empty_arrays_and_bounds_traps_receive_exact_spans` |
| P2.15 | instrumentation builtins, interpreter/native parity, leak checks | `memory_instrumentation.yom`, exact allocation/free/live counter assertions in driver tests, `crates/yom-mir/tests/phase2.rs`, runtime `check_leaks` probe |
| P2.16 | stress fixtures and debug/release/interpreter/native parity | `ownership_stress.yom`, `docs/phase-2/REVIEW.md`, debug+release 388 tests |
| P2.17 | structure/loop invariant lowering/checks, `E2018`/`E2020`, traps, order tests | `invariants_loops.yom`, `invariant_fail.yom`, `invariant_mutation.yom`, `invalid_invariant.yom`, driver invariant tests |
| P2.18 | `old(...)` AST/HIR/MIR entry capture, scalar projections, `E2019` | `old_captures.yom`, `invalid_old_owned.yom`, `invalid_old_call.yom`, driver `old_*` tests, contract corpus old fixture updated to out-of-ensures `E2019` |

## 3. Implementation notes and semantic decisions

- **Value representation:** non-Copy values (`string`, `buffer`, structs with
  owned fields, arrays) and Copy aggregates use unique heap handles in MIR and
  codegen. `Copy` of Copy-typed aggregates deep-copies via emitted descriptors;
  `Move` transfers handles and invalidates the source; `Clone` deep-copies
  explicitly. Copyable scalars stay scalar by value.
- **Drop elaboration:** MIR lowering allocates a hidden boolean drop flag for
  each non-parameter owned local/temporary, sets it on initialization and clears
  it on move/consume, and emits conditional drops in reverse scope order and at
  temporary cleanup. Zeroed runtime payloads and interpreter `Uninit` slots let
  recursive drop skip uninitialized fields/elements; partially initialized
  structs/arrays drop only initialized owned parts.
- **Ownership validation:** `yom-ownership` runs after MIR lowering and before
  `verify_module`. It tracks local move/uninitialized states, scalar known
  drop-flag branch pruning, aggregate field/element initialization masks,
  borrowed locals from field/index loads and borrowed parameters/receivers.
  It reports user diagnostics `E2001`, `E2015`, `E2016` (pipeline marks these
  non-internal); parameters/receivers are borrowed for the call duration,
  borrowed values cannot be moved/stored/returned without `clone`, and partial
  moves are rejected.
- **Invariants/contracts:** structure invariants are synthetic `self` predicates
  checked after construction, at method entry before preconditions, and at
  normal method exit after ensures. Loop invariants are checked before initial
  condition evaluation, on every back edge (including `continue`), and on
  `break`/normal exit. Invariant failures use the `invariant failed` category
  and invariant clause span. Direct mutation of invariant-bearing fields outside
  the defining struct's methods is `E2018`; invariant purity/bool errors are
  `E2020`.
- **Old capture:** `old(expr)` is parsed as an AST node, accepted only in
  `ensures`, and restricted to copyable scalar parameter/field projection chains.
  Calls, nested `old`, `result`, literals/expressions and owned snapshots are
  `E2019`. MIR lowering evaluates each `old(...)` once in the entry block after
  preconditions and before body instructions into an ordinary scalar local; the
  exit ensures block reads that capture.
- **Runtime instrumentation:** strings/buffers/aggregates allocate through the
  checked zeroing allocator; native entry wrappers call `yom_check_leaks` before
  returning normally. The interpreter models the same allocation/deallocation
  events (including buffer capacity storage growth/frees), reports identical
  `alloc_count`/`free_count`/`live_allocations`, and checks for live allocations
  on normal main/test exit.
- **Bounds/allocation checks:** array/buffer bounds checks and allocation
  failure traps are unconditional in debug and release. Traps carry the source
  span of the indexing/access expression (assignment target span for stores).

## 4. Validation evidence (all commands via `rbuild`)

Final workspace gates on the current tree:

| Command | Result |
|---|---|
| `rbuild --profile check` (fmt, clippy `-D warnings`, debug build, all workspace tests) | **passed** — job `20261226T045701Z-33ff70be7f7b`; **396 tests** passed, 0 failed, 0 ignored |
| `rbuild cargo test --workspace --locked --release` | **passed** — job `20261226T045701Z-227b8b1ef2f5`; **396 tests** passed, 0 failed, 0 ignored |
| `rbuild env 'RUSTDOCFLAGS=-D warnings' cargo doc --workspace --no-deps --locked` | **passed** — job `20261226T045701Z-60f8c15d9719` |

The post-review gates on `896bd0c` (independently reproduced in
`docs/phase-2/REVIEW-RECHECK.md`) were `20261226T044422Z-92615d798aff` (debug,
395 tests), `20261226T044557Z-fc39376b0d92` (release, 395 tests) and
`20261226T044557Z-547d0f3ada24` (docs); the original implementation gates on
`ba5eff3` were `20261226T020912Z-d690d5e0c1f9` (debug, 388 tests),
`20261226T021000Z-49ce85fd407e` (release, 388 tests) and
`20261226T021137Z-8bbaa9d9b55c` (docs). All are superseded by the 396-test
gates above.

Targeted evidence during implementation (all passed):

- `rbuild cargo test -p yom-driver --test phase2 --locked`: 35 Phase 2
  integration/differential tests covering all features, fixtures and
  review-fix regressions (job `20261226T043455Z-4f6ddb8f3372` included the 35
  driver and 5 parser tests; final gate includes all 35).
- `rbuild cargo test -p yom-types -p yom-mir --locked`: Phase 2 MIR
  verifier/interpreter/leak/drop-order tests and type-system/layout/copyability/
  diagnostic tests (job `20261226T043327Z-13d6b391cfc5`, rerun green in the
  final gate).
- `rbuild cargo test -p yom-runtime --locked`: allocator + Phase 2 runtime C
  probes for strings, buffers, bounds/overflow traps and leak checking (job
  `20261226T015334Z-60bffda186f0`).
- `rbuild --profile fmt` / `rbuild --profile clippy` passed after formatting and
  warning cleanup (clippy job `20261226T043719Z-ebf35a0e9e3d`; final fmt job
  `20261226T043813Z-d6be00c0e26d`).
- Phase 2 fixtures under `fixtures/phase-2/valid/` (11 programs) are all checked,
  interpreted and built/executed natively with exact expected stdout, exit 0 and
  leak-free counters; `fixtures/phase-2/invalid/` covers exact user codes and
  runtime bounds/invariant traps.

## 5. Known limitations and remaining risks

- Borrow syntax/modes (`mut x: T`, `take x: T`, borrow aliasing/escape analysis)
  belong to P3.01-P3.02; Phase 2 treats parameters and method receivers as
  borrowed for the call duration and rejects moving/storing/returning them
  without `clone`.
- `string` indexing/slicing and byte APIs are deferred; `string_len` reports
  bytes. Arrays are one-dimensional with primitive or struct elements; nested
  arrays/slices are rejected (`E2006`). Empty arrays are supported.
- Copy-typed structs/arrays are heap-handle values with deep-copy semantics on
  `Copy`; no custom `Clone` trait/methods (`clone` is a builtin deep copy).
- Partial moves remain rejected; partial initialization supports simple direct
  field/element tracking (no alias path-sensitive field-splitting across
  borrowed nested aggregates). Dynamic-index stores conservatively mark array
  elements as maybe-initialized, so loops that fill a partially initialized
  array through a dynamic index may be rejected with `E2015`; this is
  conservative rather than unsound.
- The interpreter models buffer growth with a 1,000,000,000-byte cap, whereas
  the native runtime traps only on checked capacity overflow or actual
  allocation failure; this is not reachable in ordinary fixture tests but is a
  known behavioral difference.
- `format_float_g` is implemented independently in the interpreter and runtime
  reference helpers and kept aligned by shared vectors and differential tests.
- Invariant predicates remain conservative (calls disallowed; no termination
  proof from loop invariants). `old` supports only copyable scalar
  parameter/field projection chains; invariant old-state, traits, async and
  proof/inspection belong to later phases (P3+ / P7+).
- Trap/abort cleanup is abort-only (no destructor guarantee on abort); resource
  close hooks and fallible initialization are P3.
- Native target remains Linux x86-64 ELF requiring system `cc`/`ar` on the
  builder; no proof/benchmark claims are made from tests.

## 6. Review status

P2.01-P2.18 implementation and evidence are complete; all 18 Phase 2 tasks are
in `review` in `planning/phase-02/`, and `planning/progress.json` still reports
`completed: 42` of 219 with `phase_gates.P2: "pending"`. Independent review of `ba5eff3` (`docs/phase-2/REVIEW-INDEPENDENT.md`) returned
**Changes requested** with blocking findings B1-B3 and additional findings
B4-B9. All findings were addressed with regression tests in `896bd0c`;
independent re-review (`docs/phase-2/REVIEW-RECHECK.md`) returned **PASS**, and
its minor residual observations were then addressed in a follow-up commit
(section 8). The tasks remain in `review` until the Lead/owner explicitly
approves the Phase 2 gate.

## 7. Independent review findings and resolutions

| Finding | Resolution | Verification |
|---|---|---|
| **B1 (Blocking)** short-circuit `and`/`or` leaks/drops left heap temporaries on only the right-hand path | `lower_logical` now records left/right temporary marks, drops left temporaries before the branch on both paths, and drops only right-created temporaries in the right-hand block (`crates/yom-mir/src/lower.rs`) | Driver `short_circuit_heap_temporaries_drop_on_both_paths` covers taken/short-circuited `and`/`or`, enclosing-call argument case, contracts, struct invariants and loop invariants with exact stdout/live-count parity; final gates 395 tests |
| **B2 (Blocking)** aggregate join discards `UNINIT` when joining tracked aggregate with `None` (call result), allowing uninitialized native field reads | `join_aggregate` preserves tracked status bits ORed with the all-`LIVE` path (`status \| LIVE`), so `UNINIT`/`MOVED` are never erased; `Call` result `None` remains an all-live path and joins conservatively (`crates/yom-ownership/src/lib.rs`) | Driver `aggregate_joins_reject_partially_initialized_fields` covers the struct, int-field and array reproducers (all `E2015`) plus unconditional control (`made`); final gates |
| **B3 (High)** early-return/break/continue drops ran in forward order due to double reversal | `emit_drop_scopes_down_to` now collects locals in forward declaration order across scopes and relies on `emit_drop_list`'s single reversal, yielding inner-reverse before outer-reverse (`crates/yom-mir/src/lower.rs`) | MIR test `early_exit_drop_order_is_reverse_across_nested_scopes` asserts `d,c,b,a` on early return, `c,b,a` on continue, `d,b,a` on break and `b,a` on normal exit |
| **B4 (High)** oversized array/layout inputs and unchecked layout arithmetic could panic or silently wrap in debug/release | Type checker validates array lengths (`MAX_ARRAY_LENGTH`), aggregate byte limits (`MAX_AGGREGATE_BYTES`), checked array/struct layout arithmetic and distinct cycle vs layout errors (`crates/yom-types/src/check.rs`, `lib.rs`); ownership/interpreter/MIR lowering bound element counts and verifier rejects oversized local types | Type test `oversized_array_and_aggregate_layouts_are_user_errors` covers `usize::MAX` array/repeat/fields and >64 MiB struct layout (no panic, no misleading cycle message); MIR verifier test rejects oversized array local; debug + release gates 395 tests |
| **B5 (Medium)** `clone` of a `void` expression produced internal `E9001` | `clone` builtin now emits user `E2005` "cannot clone a value of type `void`" (`crates/yom-types/src/check.rs`) | Driver `clone_of_void_is_a_user_error` and type test assert `E2005`, non-internal, both `print` and void function call |
| **B6 (Medium)** verifier accepted uninitialized `Clone`/`Drop`/`CallTarget::Clone` and malformed `MirStruct` metadata | Verifier now checks `Clone` and `CallTarget::Clone` operands via `check_operand`, allows `Drop` only when guarded by its compiler-generated `$flag_N` branch block (valid conditional drops still verify), validates unique struct symbols, alignments, field types, offsets/alignment/size bounds and local/return type layouts (`crates/yom-mir/src/verify.rs`) | MIR test `verifier_rejects_uninitialized_clone_drop_call_and_bad_metadata` covers uninitialized clone/drop/call, valid flag-guarded drop, bad field offset, duplicate struct symbol and oversized array local |
| **B7 (Minor)** duplicate `E2005` diagnostics for struct literal and array literal/repeat mismatches | Removed inner expected-type/length reporting and let `infer_expr` report one mismatch per expression (`crates/yom-types/src/check.rs`) | Type test asserts exact single `E2005` for struct mismatch, array literal length mismatch and repeat length mismatch |
| **B8 (Minor)** diagnostics printed internal `struct#sym#N` IDs | Added `TypeChecker::display_type` resolving struct/array names and used it in user-facing type diagnostics (`crates/yom-types/src/check.rs`) | Type test asserts messages contain declared names `P`/`Q` and no `struct#` for mismatches and `print` rejection |
| **B9 (Minor)** stale Phase 1 parser messages and incomplete Phase 2 docs/stale counts | Parser messages now state Phase 2 placement rules for `invariant`/`old`; `docs/GRAMMAR.md` documents Phase 2 syntax; `docs/ADR-004.md` adds D3b Phase 2 additions superseding Phase 1 statements; `README.md` historical wording clarified; `E2003` typo corrected in this report; `planning/phase-01/P1.07.json` already recorded 10 recovery tests | Parser tests assert updated placement messages; final fmt/clippy/docs gates passed; docs reviewed against implementation |

Non-blocking review observations (dynamic-index conservative initialization,
interpreter buffer cap and duplicated float formatter) are documented in
section 5; no unsound behavior or proof claims were introduced.

## 8. Independent re-review PASS and residual follow-up

`docs/phase-2/REVIEW-RECHECK.md` records the independent re-review of
`896bd0c`: verdict **PASS**, with B1-B4 independently reproduced as fixed and
B5-B9 also verified fixed. The re-review noted two minor residuals and a doc
nit; all are addressed in a follow-up commit on `phase-2`:

- **B6 guard-provenance residual:** codegen now zero-initializes every local
  stack slot before parameter binding (`crates/yom-codegen/src/emit.rs`), so
  even crafted verified MIR that references an uninitialized local through a
  spoofed `$flag_*` guard cannot feed uninitialized garbage to runtime helpers.
- **B8 ownership message residual:** `yom-ownership` now formats struct/array
  types using `MirStruct` names instead of internal symbol IDs in its defensive
  `E2016` diagnostic (`crates/yom-ownership/src/lib.rs`), covered by a direct
  crate unit test (`implicit_copy_diagnostic_uses_struct_name`).
- **B9 grammar nit:** `docs/GRAMMAR.md` now states that struct invariants may
  appear in struct bodies and only loop invariants have the before-statements
  restriction.

Post-follow-up gates: `rbuild --profile check` job
`20261226T045701Z-33ff70be7f7b` (396 tests), release job
`20261226T045701Z-227b8b1ef2f5` (396 tests), docs job
`20261226T045701Z-60f8c15d9719`. All 18 Phase 2 tasks remain in `review` with
evidence; `planning/progress.json` still reports `completed: 42` of 219 and
`phase_gates.P2: "pending"` pending explicit Lead/owner approval.
