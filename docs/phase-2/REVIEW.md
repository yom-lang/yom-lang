# Phase 2 Owned Memory — Implementation and Validation Report

Date: 2026-12-26
Branch: `phase-2` (based on `main` at `cc98101`, the approved Phase 1 gate)
Status: **Implementation complete; awaiting independent review.** P2.03-P2.18
are implemented with fixtures/tests and moved to `review` alongside P2.01 and
P2.02. The Phase 2 gate remains `pending`; no Phase 2 task is marked
`completed` until independent review passes and the gate is approved.
`planning/progress.json` remains `completed: 42` of 219 with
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
| `rbuild --profile check` (fmt, clippy `-D warnings`, debug build, all workspace tests) | **passed** — job `20261226T020912Z-d690d5e0c1f9`; **388 tests** passed, 0 failed, 0 ignored |
| `rbuild cargo test --workspace --locked --release` | **passed** — job `20261226T021000Z-49ce85fd407e`; **388 tests** passed, 0 failed, 0 ignored |
| `rbuild env 'RUSTDOCFLAGS=-D warnings' cargo doc --workspace --no-deps --locked` | **passed** — job `20261226T021137Z-8bbaa9d9b55c` |

Targeted evidence during implementation (all passed):

- `rbuild cargo test -p yom-driver --test phase2 --locked`: 32 Phase 2
  integration/differential tests covering all features and fixtures (job
  `20261226T015510Z-5751f5ed064e`; final gate includes 32).
- `rbuild cargo test -p yom-mir -p yom-types --locked`: Phase 2 MIR
  verifier/interpreter/leak tests and type-system/layout/copyability tests (job
  `20261226T015241Z-5913c66191cc`).
- `rbuild cargo test -p yom-runtime --locked`: allocator + Phase 2 runtime C
  probes for strings, buffers, bounds/overflow traps and leak checking (job
  `20261226T015334Z-60bffda186f0`).
- `rbuild --profile fmt` / `rbuild --profile clippy` passed repeatedly after
  formatting and warning cleanup (final clippy job
  `20261226T020511Z-18c846bd07c5`; final fmt job
  `20261226T020851Z-7c2325771da8`).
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
  arrays/slices are rejected (`E2003`). Empty arrays are supported.
- Copy-typed structs/arrays are heap-handle values with deep-copy semantics on
  `Copy`; no custom `Clone` trait/methods (`clone` is a builtin deep copy).
- Partial moves remain rejected; partial initialization supports simple direct
  field/element tracking (no alias path-sensitive field-splitting across
  borrowed nested aggregates).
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
`completed: 42` of 219 with `phase_gates.P2: "pending"`. Independent review of
this tree is required before any Phase 2 task moves to `completed` or the gate
is approved.
