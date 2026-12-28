# Phase 2 refinement plan (P2.01-P2.18)

Status: Phase 2 implementation landed on branch `phase-2` after owner approval of
the Phase 1 gate (2026-12-25). P2.01 (target data layout) and P2.02 (allocator
interface) are implemented and in `review`; P2.03-P2.18 are implemented with
fixtures/tests and evidence recorded in their task files, also awaiting gate
approval. Independent review of `ba5eff3` returned changes requested (B1-B9);
fixes in `896bd0c` passed independent re-review (`docs/phase-2/REVIEW-RECHECK.md`)
and its minor residual notes are addressed in a follow-up commit. Validation
runs through `rbuild` only. The Phase 2 gate remains `pending` pending explicit
Lead/owner approval; no task moves to `completed` without that approval.

Implementation notes (subject to review):

- Owned values (`string`, `buffer`, structs, arrays) are represented at runtime
  as unique heap handles. MIR `Copy` deep-copies Copy-typed aggregates through
  emitted descriptors; non-Copy values use `Move`/`Clone`, and drop flags plus
  conditional branches implement lexical/partial cleanup.
- `crates/yom-ownership` performs path-sensitive move/initialization/aggregate
  part dataflow over the MIR CFG before `verify_module`; diagnostics
  `E2001`/`E2015`/`E2016` are user errors. Parameters and method receivers are
  borrowed for the call duration (P3 syntax/modes remain later work); borrowed
  returns/stores and partial moves are rejected.
- Structure/loop invariants lower to explicit MIR checks and trap as
  `invariant failed`; `old(...)` scalar projections are captured once at entry
  after preconditions into ordinary scalar locals and read by `ensures`.
- Native entry wrappers invoke `yom_check_leaks`; the interpreter models the
  same allocation events (including buffer capacity storage) and checks leaks on
  normal entry return.

## Phase 2 decisions (proposed, subject to review)

- Build on the Phase 1 pipeline and keep `VerifiedMir` the only codegen input.
- Preserve ODARC/ADR-005 invariants: non-Copy values move by default, Copy
  values copy, use-after-move is `E2001`, uninitialized reads are `E2015`,
  implicit copies of non-Copy values are `E2016`; diagnostics are user errors.
- Phase 2 implementation will add nominal value structs (named-field
  construction, defaults evaluated per construction, methods with `self` /
  `mut self` receivers, structure invariants), owned UTF-8 strings and dynamic
  byte buffers, fixed-size arrays with mandatory bounds checks, lexical-scope
  drop elaboration with runtime drop flags, and `old(...)`/loop invariants for
  contracts. Native heap objects use the P2.02 allocator counters so tests can
  assert allocations == deallocations on normal exit.
- Structure invariants are checked at completed construction and method entry
  and normal exit (entry before preconditions; exit after ensures); loop
  invariants are checked before first condition evaluation, at every back edge
  including `continue`, and on `break`/normal exit where the state remains in
  scope. Invariant failures use trap category `invariant failed`.
- `old(expr)` is valid only in `ensures`, evaluated once after preconditions
  before body effects, and captures only copyable scalar projections; owned
  snapshots, nested `old`, calls and unavailable/moved reads are `E2019`.
- Direct mutation of invariant-bearing fields outside the defining struct's
  methods is rejected (`E2018`); field/index bounds and allocation failures
  trap in every build mode.

## Work packages

### P2.01 Target data layout

- Allowed files: `crates/yom-types/src/layout.rs`, `crates/yom-types/src/lib.rs`, `crates/yom-types/tests/layout.rs`.
- Inputs: x86-64 System V field/array layout descriptors.
- Outputs: checked `align_up`, `struct_layout`, `array_layout`, `describe_struct`, field offsets/alignment/size, overflow/alignment errors.
- Tests: primitive/aggregate offsets, array and nested layout, empty struct, invalid alignment, overflow rejection.
- Unresolved: syntax/type-table integration for structs/arrays arrives with P2.09/P2.12.

### P2.02 Allocator interface

- Allowed files: `crates/yom-runtime/src/runtime.c`, `crates/yom-runtime/src/lib.rs`, `crates/yom-runtime/tests/allocator.rs`.
- Inputs: size, alignment, source line/column.
- Outputs: `yom_alloc` (checked size/alignment, zeroed allocation, allocation-failed trap), `yom_free`, allocation/deallocation/live counters.
- Tests: C probe linked against the embedded archive verifies alignment, zeroing, matching frees, counters, and oversized allocation trap location.
- Unresolved: codegen allocation helper calls arrive with P2.03/P2.11-P2.14; C probe tests require system `cc` on the remote builder.

### P2.03 Owned heap values

- Allowed files: `crates/yom-types/src/**`, `crates/yom-resolve/src/**`, `crates/yom-ast/src/**`, `crates/yom-hir/src/**`, `crates/yom-mir/src/**`, `crates/yom-codegen/src/**`, `crates/yom-runtime/src/**`, `crates/yom-driver/src/**`, fixtures/tests.
- Inputs: MIR types/locals with owned handle categories; P2.01 layouts; P2.02 allocator.
- Outputs: heap-backed string/struct/array/buffer values represented by owned handles, explicit move/copy/clone/drop instructions, allocation/deallocation instrumentation.
- Tests: ownership handle moves do not duplicate allocation; native/interpreter parity; memory counters return to zero after scope exit.
- Unresolved: borrow/reference handles and shared ownership belong to P3/P4.

### P2.04 Copyability analysis

- Allowed files: `crates/yom-types/src/**`, `crates/yom-hir/src/**`, `crates/yom-mir/src/**`, tests.
- Inputs: struct/array/primitive type definitions.
- Outputs: recursive Copy classification (scalars and aggregates of Copy fields Copy; string/buffer/owned aggregates non-Copy), explicit clone required for non-Copy duplication.
- Tests: positive/negative copyability fixtures; non-Copy assignment/move vs Copy aggregate deep copy; `E2016` for invalid implicit copy positions.
- Unresolved: Clone trait and custom clone methods are later-phase work.

### P2.05 Move semantics

- Allowed files: `crates/yom-ownership/**`, `crates/yom-mir/src/**`, `crates/yom-driver/src/**`, `crates/yom-types/src/**`, tests/fixtures.
- Inputs: MIR CFG with move/borrow/drop instructions and local types.
- Outputs: path-sensitive move state over CFG joins and loops; `E2001` use-after-move and partial-move rejection; explicit move invalidation.
- Tests: move in branches, move in loops, double use, move from field/array rejected, moves into construction/calls/returns.
- Unresolved: borrow-based parameter passing and `take` parameters are P3.01/P3.02.

### P2.06 Initialization analysis

- Allowed files: `crates/yom-ownership/**`, `crates/yom-mir/src/**`, `crates/yom-types/src/**`, tests/fixtures.
- Inputs: uninitialized `var x: T` declarations, assignments, CFG.
- Outputs: definite-initialization dataflow over joins/loops; `E2015` reads of uninitialized locals/fields/elements.
- Tests: read before assignment, one-branch-only init, loop-carried init, re-init after move.
- Unresolved: resource/fallible initialization rules arrive in P3.

### P2.07 Drop elaboration

- Allowed files: `crates/yom-ownership/**`, `crates/yom-mir/src/**`, `crates/yom-codegen/src/**`, `crates/yom-runtime/src/**`, tests/fixtures.
- Inputs: ownership states, lexical scopes, returns/break/continue/loop edges.
- Outputs: exactly one drop per live owner at scope exit in reverse declaration order, conditional drop flags for path-dependent liveness, temporary cleanup at full-expression end.
- Tests: instrumented allocation/drop counts, early returns, nested scopes, loops, no double drop/leak.
- Unresolved: panic/unwind cleanup is not promised (abort-only); resource `close` hooks are P3.

### P2.08 Partial initialization

- Allowed files: `crates/yom-ownership/**`, `crates/yom-mir/src/**`, `crates/yom-codegen/src/**`, `crates/yom-runtime/src/**`, tests/fixtures.
- Inputs: struct field initialization state and aggregate drop metadata.
- Outputs: drop flags/metadata that skip uninitialized fields/elements; only initialized owned fields are dropped.
- Tests: partially initialized struct with owned fields drops initialized fields once; uninitialized field read rejected; overwritten owned field drops old once.
- Unresolved: partial moves remain rejected (P2.05); aggregate partial-init syntax defined in P2.09.

### P2.09 Struct declarations

- Allowed files: lexer/ast/parser/resolve/types/hir/mir/codegen/driver, fixtures/tests.
- Inputs: `struct Name:` declarations with fields, optional defaults, named-field construction, field access, Copy/owned fields.
- Outputs: struct parsing/resolution/type checking/layout, field construction/access, defaults per construction, missing/duplicate/unknown field diagnostics (`E2017`).
- Tests: positive/negative parser/type fixtures, layout offsets, default evaluation order, owned-field drop.
- Unresolved: field visibility and trait implementations are later phases; external mutation rules in P2.17.

### P2.10 Struct methods

- Allowed files: parser/resolve/types/hir/mir/codegen/driver, fixtures/tests.
- Inputs: methods inside struct bodies with `self` / `mut self` receivers and contracts.
- Outputs: method resolution/lowering as mangled functions with borrowed receiver parameter, `mut self` mutation checks, method call syntax.
- Tests: value/mut receivers, method calls/recursion, immutable receiver mutation rejection, method contracts/old.
- Unresolved: `take self`, trait dispatch and generics are later phases.

### P2.11 String implementation

- Allowed files: lexer/types/hir/mir/codegen/runtime/driver, tests/fixtures.
- Inputs: UTF-8 string literals/values, equality, print, concatenation, clone, length, drop.
- Outputs: uniquely owned UTF-8 heap strings allocated via P2.02, explicit destruction, deep clone, exact native/interpreter parity.
- Tests: UTF-8 validation/printing/equality, concat, clone, move/drop counts, empty/escaped strings.
- Unresolved: owned string slicing/indexing and std.string library are later phases; indexing by byte explicitly deferred with API.

### P2.12 Fixed-size arrays

- Allowed files: lexer/ast/parser/resolve/types/hir/mir/codegen/runtime/driver, tests/fixtures.
- Inputs: `[T; N]` types, array literals/repeat, element load/store.
- Outputs: checked array layout, construction, indexing, element assignment; Copy/owned element handling consistent with P2.04/P2.07.
- Tests: layout/size tests, literal/repeat construction, nested access, owned element drops, invalid element type diagnostics.
- Unresolved: multidimensional arrays, slices and dynamic indexing APIs are later work.

### P2.13 Dynamic buffers

- Allowed files: types/resolve/hir/mir/codegen/runtime/driver, tests/fixtures.
- Inputs: `buffer` builtin type and buffer operations (`buffer_new`, `buffer_push`, `buffer_get`, `buffer_len`).
- Outputs: growable owned byte buffer with geometric growth, checked capacity arithmetic, allocation-failure trap, matching deallocation and clone/copy semantics.
- Tests: repeated growth, overflow/failure trap, bounds check, drop/leak counts, native/interpreter parity.
- Unresolved: generic collections/List and std.collections belong to later phases.

### P2.14 Bounds checking

- Allowed files: mir/codegen/runtime/driver/tests/fixtures.
- Inputs: array/buffer indexing instructions with index and length.
- Outputs: mandatory bounds checks in debug/release; `index out of bounds` trap at exact expression span; interpreter/native parity.
- Tests: negative, equal-to-length, large indexes, empty arrays, loops; no disabling option.
- Unresolved: proof-based check elimination is P7/P8 with independent soundness review.

### P2.15 Memory instrumentation

- Allowed files: runtime/driver/mir/interpreter/tests/fixtures.
- Inputs: allocation/free helpers and test fixtures.
- Outputs: allocation/deallocation/live counts observable in interpreter and native, leak check on normal entry return, deterministic fixture assertions.
- Tests: allocation==deallocation>0 for owned scenarios, leak detection failure, no double free, release parity.
- Unresolved: allocation profiling/benchmarks and tracing are later work; abort does not guarantee cleanup.

### P2.16 Ownership conformance

- Allowed files: `crates/yom-driver/tests/**`, fixtures, docs/phase-2/REVIEW.md.
- Inputs: moves/init/drop/struct/string/array/buffer features.
- Outputs: stress fixtures for branches, loops, early returns, nested scopes, method receivers, partial initialization and destruction order across debug/release and interpreter/native.
- Tests: exact stdout/drop order/counter/trap parity; no double drops/leaks in instrumented tests.
- Unresolved: borrow aliasing and resource cleanup belong to P3.

### P2.17 Structure and loop invariants

- Allowed files: ast/parser/resolve/types/hir/mir/codegen/interpreter/runtime/driver/tests/fixtures.
- Inputs: struct `invariant expr` clauses, loop-body `invariant expr` prefixes, `self`/locals scope, purity/bool rules.
- Outputs: invariant checking at construction and method entry/normal exit; loop invariants before first condition, at back edges/continue, and on break/normal exit; `invariant failed` category/span; external invariant-field mutation rejection (`E2018`).
- Tests: construction/method boundary failures, mutation via `mut self`, loop continue/break/exit checks, invariant order/short-circuit, moved/uninitialized rejection, debug/release parity.
- Unresolved: no loop termination proof from invariants; concurrent guard invariants are P6.

### P2.18 Old-value capture and ownership semantics

- Allowed files: ast/parser/resolve/types/hir/mir/interpreter/codegen/driver/tests/fixtures.
- Inputs: `old(expr)` in ensures clauses, scalar field/parameter projections.
- Outputs: capture evaluated once after preconditions before body effects; only copyable scalar projections allowed; owned snapshots/nested old/calls/result/moved/unavailable references rejected (`E2019`); captures participate in ownership/drop analysis.
- Tests: old field/parameter capture, mutation after capture, multiple clauses, contract failure/order, rejection fixtures for owned struct/string snapshots, moved reads, `old` outside ensures.
- Unresolved: invariant old-state and trait/async contracts belong to P3+.

## Validation and evidence

Targeted tests run with `rbuild cargo test -p <crate> --locked`; the Phase 2
gate requires the same debug/release/rustdoc gates as Phase 1 plus the
instrumented ownership and contract conformance suites. No task is marked
`completed` without independent review; the Phase 2 gate remains `pending`.
