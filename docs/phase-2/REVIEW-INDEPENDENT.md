# Phase 2 Independent Review — Owned Memory (P2.01–P2.18)

Date: 2026-12-26
Scope: Phase 2 implementation on branch `phase-2` at commit `ba5eff3`
(`d6eae1e` Phase 2 start/layout/allocator + `ba5eff3` full Phase 2
implementation), covering P2.01–P2.18.
Reviewer verdict: **Changes requested.** The full workspace gate passes (388
tests in debug and release) and most Phase 2 features work, but three concrete
defects block gate approval: heap temporaries leak / are dropped on only one
branch of `and`/`or`; the ownership analysis is unsound when joining a call
result aggregate with an uninitialized aggregate (valid source segfaults
natively); and early-return/break/continue drops run in forward instead of
reverse declaration order. Several additional correctness and robustness
defects are listed below.

## 1. Independently verified gates (HEAD `ba5eff3`)

All build/test commands ran through `rbuild` on the remote builder; no local
toolchain was used.

| Check | Result |
|---|---|
| `rbuild --profile check` (fmt, clippy `-D warnings`, debug build, all workspace tests) | **Passed** — job `20261226T040253Z-cb9ab3ea5250`; **388 tests** passed, 0 failed, 0 ignored |
| `rbuild cargo test --workspace --locked --release` | **Passed** — job `20261226T035117Z-3ea47573517e`; **388 tests** passed, 0 failed, 0 ignored |
| `rbuild env 'RUSTDOCFLAGS=-D warnings' cargo doc --workspace --no-deps --locked` | **Passed** — job `20261226T035117Z-363d9c65183d` |
| GitHub Actions `CI` (`gh run view 51882587333`) | **Success** on `headSha ba5eff35389ba2f75a7dd7805ee8b44f923ec2d0`; both jobs ("fmt, clippy, build and test" and "release build and test") green |

Test inventory: 388 tests = 323 Phase 1 tests + 65 new Phase 2 tests
(`yom-driver/tests/phase2.rs` 32, `yom-mir/tests/phase2.rs` 3,
`yom-parser/tests/phase2.rs` 5, `yom-runtime` allocator 2 + phase2 4,
`yom-types` layout integration 5 + phase2 9 + layout unit 5).

Ledger: all 18 files in `planning/phase-02/` are `review` with `evidence` and
refined fields; `planning/progress.json` reports `completed: 42`, `total: 219`,
`phase_gates.P0: "approved"`, `phase_gates.P1: "approved"`,
`phase_gates.P2: "pending"`. No Phase 2 task is self-approved.

`docs/phase-2/REVIEW.md` claims (388 tests, 32 Phase 2 driver tests, 11 valid
fixtures, 18 tasks in review) match the repository state.

## 2. What works and conforms

- Workspace lints still forbid `unsafe_code` in every Rust crate; no `unsafe`
  appears under `crates/` (only the doc comment in
  `crates/yom-runtime/src/lib.rs:14`). The only foreign code is
  `crates/yom-runtime/src/runtime.c`, whose ABI invariants are documented.
- `VerifiedMir` is still the only codegen/interpreter input
  (`crates/yom-mir/src/verify.rs:16-51`).
- `crates/yom-ownership` is wired into the driver after MIR lowering and before
  `verify_module` (`crates/yom-driver/src/pipeline.rs:195-206`), reporting
  user diagnostics `E2001`/`E2015`/`E2016`.
- Verified behavior with native/interpreter parity (all 388 tests plus
  independent probes):
  - struct declarations, fields, defaults evaluated per construction in
    declaration order, methods with `self`/`mut self`, receiver mutability
    checks, method contracts;
  - owned UTF-8 strings (`+`, equality, `clone`, `string_len`, print, drop),
    buffers (`buffer_new`/`buffer_push`/`buffer_get`/`buffer_len`/clone/drop,
    geometric growth and allocation counters), fixed arrays (literals, repeat,
    indexing, assignment, empty arrays, bounds checks with exact spans);
  - Copy aggregate deep copy, moves, clone, partial struct/array
    initialization and conditional drop flags, allocation/free/live counters,
    leak checks in native wrappers and interpreter;
  - structure invariants (construction, method entry before preconditions,
    method exit after ensures), loop invariants (entry, back edge/continue,
    break/normal exit), `E2018` external mutation rejection, `E2020` invalid
    invariants, `old(...)` scalar projection capture at entry after
    preconditions; native/interpreter exact trap category, function name and
    line/column parity for invariant and `old` failures (for example job
    `20261226T034757Z-3f59072ea317`: `fatal error: invariant failed in function
    \`main\` at line 3, column 5` vs interpreter `TRAP InvariantFailed line=3
    column=5`, and `fatal error: postcondition failed in function \`Account.bad\`
    at line 4, column 9` vs `TRAP PostconditionFailed line=4 column=9`);
  - bounds traps: native `fatal error: index out of bounds at line 4, column 11`
    and interpreter `TRAP BoundsCheck line=4 column=11` on
    `fixtures/phase-2/invalid/bounds_trap.yom` (job
    `20261226T035456Z-67332b3ea7ce`);
  - allocation counters and leak-free execution for all 11 valid fixtures,
    nested Copy aggregates, strings/buffers as struct fields, loops with owned
    locals, and early returns (checked by the 32 driver tests and independent
    probes).

## 3. Findings

### B1 — Blocking: heap temporaries leak on the short-circuit path of `and`/`or`, and are dropped on only one branch

- **Location**: `crates/yom-mir/src/lower.rs:1794-1843` (`lower_logical`),
  specifically line 1827 `self.emit_drop_temps(span);` inside `rhs_block`, and
  `crates/yom-mir/src/lower.rs:516-522` (`emit_drop_temps`, which drains *all*
  pending temporaries).
- **Cause**: `emit_drop_temps` inside `rhs_block` emits conditional drops only
  on the right-hand branch but takes every pending temporary, including those
  created while lowering the left operand. The `short_block` never drops
  left-operand temporaries. At statement end the pending list is empty, so the
  short-circuit path leaks them. (When the logical expression appears in an
  enclosing call whose earlier argument is a heap temporary, the one-branch
  drop also makes the ownership pass reject a valid program with `E2001`.)
- **Evidence**:
  - Minimal valid program:
    ```yom
    fn main():
        let x = ("a" + "b") == "xx" and true
        print(x)
    ```
    `yom run` (job `20261226T040701Z-346408a64f6f`): stdout `false\n`, stderr
    `fatal error: memory leak: 4 allocation(s) still live\n`, exit 1.
    Interpreter: stdout `false`, outcome
    `InternalError("memory leak: 4 allocation(s) still live after `main`
    returned")`.
  - Instrumented variant (job `20261226T040002Z-b0094c3a6fde`):
    ```text
    ===== leak_and native =====
    native_exit=1
    stdout: false|4|
    stderr: fatal error: memory leak: 3 allocation(s) still live|
    ===== leak_and interp =====
    stdout: false
    stdout: 4
    OTHER InternalError("memory leak: 3 allocation(s) still live after `main` returned")
    ===== ok_and native =====   # (right-hand side evaluated)
    native_exit=0
    stdout: f|true|1|
    stderr:
    ```
  - Contracts and invariants are affected through the same lowering (job
    `20261226T040113Z-246e3e321bc4`):
    ```yom
    fn f():
        requires ("a" + "b") == "ab" or true
        return
    fn main():
        f()
        print("done")
    ```
    Native stdout `done|`, stderr `fatal error: memory leak: 4 allocation(s)
    still live|`, exit 1; interpreter prints `done` then `InternalError("memory
    leak: 4 allocation(s) still live after `main` returned")`.
    A loop invariant with the same predicate leaks 12 allocations (entry, back
    edge and exit checks × 4 temporaries).
  - False rejection of a valid call (job `20261226T040610Z-93a854c59a37`):
    ```yom
    fn f() -> bool:
        print("f")
        return true
    fn g(a: string, b: bool):
        print(a)
        print(b)
    fn main():
        let s = "a"
        g(s + "b", true and f())
    ```
    `yom check` reports `error[E2001]: use of moved value \`binary\` in call
    argument` at line 11 because the left-concatenation temporary is dropped in
    the right-hand branch only, so the join marks it moved.
- **Fix**: scope temporary drops to each subexpression. Record
  `let left_mark = self.pending_temps.len();` before lowering the left operand,
  call `self.emit_drop_temps_since(left_mark, span)` before the branch (so left
  temporaries drop on both paths), then record `right_mark` before lowering the
  right operand and drop only the right temporaries in `rhs_block`. Add tests
  for `and`/`or` with heap temporaries on the left (both taken and
  short-circuited paths), for contracts/invariants, and for the enclosing-call
  case.

### B2 — Blocking: ownership aggregate join is unsound; uninitialized struct fields can be read, causing a native segfault

- **Location**: `crates/yom-ownership/src/lib.rs:91-103` (`join_aggregate`),
  line 100:
  `(Some(values), None) | (None, Some(values)) => Some(vec![LIVE; values.len()])`.
  Related: `InstructionKind::Call` sets destination state with
  `set_live(function, state, *dest, None)` (`crates/yom-ownership/src/lib.rs:836-838`),
  while `StructAlloc`/`ArrayAlloc` create `Some(vec![UNINIT; ...])` (lines 582
  and 654).
- **Cause**: when one CFG predecessor has aggregate metadata (for example
  `Some([UNINIT])` from `var h: H`) and another has `None` (for example a struct
  returned by a function call, which is recorded as `set_live(..., None)`), the
  join produces `Some([LIVE; n])`, discarding the `UNINIT` state instead of
  keeping it. The subsequent field read is accepted by `check_aggregate_read`.
- **Evidence** (job `20261226T040135Z-50faa2ffe17d`):
  ```yom
  struct H:
      text: string
  fn make() -> H:
      return H { text: "made" }
  fn main():
      var h: H
      if false:
          h = make()
      print(h.text)
  ```
  - `yom check` exits **0** (no diagnostic; expected `E2015` at `h.text`).
  - `yom build -o /tmp/min1bin` exits 0; running `/tmp/min1bin` segfaults (exit
    **139**; direct run job `20261226T034502Z-45b1e03517ff` shows
    `Segmentation fault`, `yom run` maps the signal to exit 1 with empty
    stdout/stderr).
  - Interpreter: `OTHER InternalError("read of uninitialized field 0")` — a
    native/interpreter divergence and a memory-safety failure in native code.
  - Control case: the same program with unconditional `h = make()` prints
    `made` and exits 0 in both modes.
  - Int-field variant (job `20261226T034430Z-16c4a28a894e`):
    ```yom
    struct Holder:
        text: string
        n: int
    fn make() -> Holder:
        return Holder { text: "made", n: 1 }
    fn main():
        var flag = false
        var h: Holder
        if flag:
            h = make()
        print(h.n)
    ```
    Native prints `0` and exits 0; interpreter reports
    `OTHER InternalError("read of uninitialized field 1")`.
- **Fix**: make aggregate joins conservative and monotone. For
  `(Some(values), None) | (None, Some(values))`, keep the known bits (for
  example `Some(values.iter().map(|status| *status | LIVE).collect())`) so a
  `UNINIT` part is never cleared; additionally, when a `Call`/`Clone`/`Copy`
  destination has a struct/array type, initialize its aggregate metadata to
  all-`LIVE` only when the value is known fully initialized, or otherwise mark
  it unknown without erasing `UNINIT` in joins. Add regression tests for the
  reproducer above (expect `E2015`) and for array/struct variants.

### B3 — High: drop order on `return`, `break` and `continue` is forward order instead of reverse declaration order

- **Location**: `crates/yom-mir/src/lower.rs:532-541`
  (`emit_drop_scopes_down_to`) pre-reverses scopes and each scope's locals and
  then calls `emit_drop_list` (`crates/yom-mir/src/lower.rs:507-514`), which
  reverses the list *again*. Call sites: `return` at lines 1293, 1315, 1324,
  1329; `break`/`continue` at lines 939 and 952.
- **Cause**: double reversal. `lower_block` passes
  `emit_drop_list(&scope, ...)` in declaration order and gets reverse order
  (correct), but `emit_drop_scopes_down_to` builds already-reversed lists, so
  the final emitted order is forward within each scope and outer-before-inner.
- **Evidence** (MIR dumps from jobs `20261226T033028Z-b242d3afaf9a` and
  `20261226T033057Z-f7cd61942ca1`), source:
  ```yom
  fn early(flag: bool) -> int:
      let a = "a"
      let b = "b"
      if flag:
          return 1
      return 0
  fn normal():
      let a = "a"
      let b = "b"
      print(a)
  ```
  - Normal block exit (`normal`): `Drop b` then `Drop a` (correct reverse
    declaration order).
  - Early return (`early`, both return paths): `Drop a` then `Drop b` (wrong;
    expected `Drop b` then `Drop a`). With a nested block, the dump shows
    `Drop first`, `Drop second`, `Drop inner` on the early return path, i.e.
    outer forward first and inner last.
- **Impact**: violates `docs/ADR-005.md` `INV-DROP-2` ("Drops at scope exit run
  in reverse declaration order") and P2.07 acceptance. No destructor has an
  observable side effect yet, but this becomes user-visible with resource close
  hooks in P3 and is already wrong MIR.
- **Fix**: have `emit_drop_scopes_down_to` collect locals in declaration order
  (scopes in order, locals in order) and let `emit_drop_list` perform the single
  reversal, or remove the reversal from one of the two functions. Add a MIR test
  asserting drop order across nested scopes on `return`, `break` and `continue`.

### B4 — High: oversized array lengths and unchecked layout arithmetic panic the compiler or silently wrap layouts

- **Locations**:
  - `crates/yom-types/src/check.rs:546-569` (`resolve_type` accepts any array
    length without layout validation);
  - `crates/yom-types/src/check.rs:2057-2063` unchecked `align_up`,
    `:2098-2099` and `:321-332` unchecked struct offset addition;
  - `crates/yom-types/src/check.rs:288-301` maps every `type_layout_and_copy`
    error to "recursive by-value field cycle involving `...`", including
    `"array size overflow"`;
  - `crates/yom-types/src/layout.rs:33-97` contains the checked layout API but
    production code in `check.rs` does not call it (grep shows `layout.rs`
    functions used only by tests);
  - `crates/yom-ownership/src/lib.rs:650-655` allocates
    `vec![UNINIT; *length]`; `crates/yom-mir/src/interpret.rs:777-784`
    allocates `vec![Value::Uninit; *length]`;
  - `crates/yom-mir/src/lower.rs:1631` and `:1656` loop
    `for index in 0..*count` when lowering array repeat literals.
- **Evidence**:
  - Job `20261226T041005Z-4d6b4e1a80f0` (a probe running lex/parse/resolve/type
    check only):
    ```text
    --- huge repeat ---        # let xs = [1; 18446744073709551615]
    lex diagnostics: 0
    parse diagnostics: 0
    resolve diagnostics: 0
    type diagnostics: 0
    --- huge uninit array ---  # var xs: [int; 18446744073709551615]
    lex diagnostics: 0
    parse diagnostics: 0
    resolve diagnostics: 0
    type diagnostics: 0
    --- huge struct field array ---
    thread 'main' panicked at crates/yom-types/src/check.rs:2099:17:
    attempt to add with overflow
    ```
  - `yom check` on `var xs: [int; 18446744073709551615]` panics
    `capacity overflow` (exit 101) in both debug and release (jobs
    `20261226T035752Z-83ff005a2c82`, `20261226T040113Z-246e3e321bc4`).
  - `yom check` on:
    ```yom
    struct Big:
        a: [u8; 18446744073709551615]
        b: u8
    fn main():
        return
    ```
    panics `attempt to add with overflow` at `crates/yom-types/src/check.rs:2099`
    in debug (exit 101), but exits **0** in release (job
    `20261226T035821Z-b83637143713`), silently wrapping the struct layout to
    size 0 (offset overflow).
  - `struct Big: a: [int; 18446744073709551615]` reports
    `error[E2017]: struct \`Big\` has a recursive by-value field cycle involving
    \`array size overflow\`` (job `20261226T035752Z-83ff005a2c82`), a
    misleading diagnostic.
  - For `let xs = [1; 18446744073709551615]`, type checking accepts with zero
    diagnostics; MIR lowering then enters `for index in 0..*count` and would
    emit that many `IndexStore` instructions (not executed to avoid an OOM).
- **Fix**: validate array lengths and aggregate sizes during type checking
  using `yom-types::layout::{array_layout, align_up, struct_layout}` (or the
  checked arithmetic) and emit a user error (for example `E2017`/`E2006`)
  before MIR lowering; use checked addition in the struct field offset loops and
  report overflow distinctly from cycles; bound element counts before
  allocating `Vec<length>` in ownership/interpreter and before lowering
  `[value; count]`. Add negative tests for `[u8; usize::MAX]` locals/fields and
  repeat literals in both debug and release.

### B5 — Medium: `clone(void_expression)` produces an internal `E9001` instead of a user diagnostic

- **Location**: `crates/yom-types/src/check.rs:1912-1923`
  (`infer_builtin_call` `"clone"` branch): when `arg_ty.is_void()` it returns
  `Type::Error` without emitting a diagnostic.
- **Evidence** (job `20261226T034240Z-8033494e2412`):
  ```yom
  fn main():
      let x = clone(print(1))
  ```
  `yom check`:
  `error[E9001]: internal compiler error: cannot lower an expression with the
  error recovery type`, exit **3**. The same happens for `clone(v())` where `v`
  returns void (`b2.yom`).
- **Impact**: user input reaches HIR lowering with an error-typed expression and
  is reported as an internal compiler error (exit 3) instead of a normal type
  error.
- **Fix**: in the `clone` builtin branch, emit `E2005` (or `E2010`) such as
  "cannot clone a value of type `void`" when `arg_ty.is_void()`, and add a
  negative test asserting a user diagnostic and exit 1.

### B6 — Medium: `verify_module` accepts malformed MIR that reads uninitialized locals and malformed struct layout metadata

- **Locations**:
  - `crates/yom-mir/src/verify.rs:425-427` (`InstructionKind::Drop`): only checks
    that the local exists; no initialization check.
  - `crates/yom-mir/src/verify.rs:607-626` (`InstructionKind::Clone`): checks
    destination/source types but never checks that the source operand is
    initialized (nor that a constant source matches the destination type).
  - `crates/yom-mir/src/verify.rs:823-840` (`CallTarget::Clone`): checks arity
    and destination existence only; no argument initialization/type check.
  - `crates/yom-mir/src/verify.rs:88-90`: `MirStruct` metadata is inserted into
    a HashMap without validation of duplicate symbols, field offsets against
    `layout.size`, type validity, or alignment.
- **Evidence** (probe jobs `20261226T033709Z-7db5d9edf704` and
  `20261226T035420Z-9902bf98c4f2`):
  ```text
  clone uninit: Ok("OK")
  drop uninit: Ok("OK")
  move uninit: Err(["internal compiler error: invalid MIR: use of uninitialized local %0 in move"])
  unary self uninit: Err(["internal compiler error: invalid MIR: use of uninitialized local %0 in unary `-`"])
  bad struct layout: Ok("OK")
  call clone uninit: Ok("OK")
  ```
  The probes constructed `MirModule` values with a `Clone`/`Drop` of an uninitialized `string`
  local, and a `MirStruct` with `layout {size: 8, align: 8}` and a field at offset
  100; `verify_module` returned `Ok(VerifiedMir)`.
- **Impact**: `VerifiedMir` is documented as the safety gate for codegen, and
  its doc says it checks "definite initialization on every path". Codegen
  (`crates/yom-codegen/src/emit.rs`) loads these locals raw (`load_local_raw`,
  stack slots are not zeroed at function entry) and, for `Clone`, passes the
  uninitialized value into `yom_clone_value`; for `Drop`, into
  `yom_drop_value`. Malformed verified MIR can therefore cause native memory
  corruption. (Source-level `clone(s)` of an uninitialized string is currently
  caught by `yom-ownership` as `E2015` — verified job
  `20261226T034148Z-25787f17d276` — but the verifier must not rely on a
  separate pass for its documented invariant.)
- **Fix**: in the verifier, check `Clone` source operands with `check_operand`
  (including initialization and constant type) and validate `CallTarget::Clone`
  arguments; validate each `MirStruct` metadata (unique symbols, alignment,
  every field offset/size within `layout.size`, valid field types). For `Drop`,
  either model the compiler's `$flag_*` branch guard in the verifier's
  initialization analysis or zero-initialize local stack slots in codegen and
  document the weaker `Drop` guarantee; in the first case a naive check would
  reject valid flag-guarded conditional drops (for example a `var s: string`
  assigned in one branch). Add negative verifier tests for all these cases.

### B7 — Minor: duplicate `E2005` diagnostics for struct literal type mismatch and array literal/repeat length mismatch

- **Locations**: `crates/yom-types/src/check.rs:1205-1214` (`infer_struct_literal`
  emits `E2005` for expected-type mismatch and returns `struct_ty` at line
  1260, so `infer_expr` at lines 965-980 reports the same mismatch again);
  `crates/yom-types/src/check.rs:1326-1341` (`infer_array_literal`) and
  `:1344-1392` (`infer_array_repeat`) do the same for expected length.
- **Evidence** (job `20261226T034240Z-8033494e2412`):
  - `let p: Q = P { x: 1 }` emits two identical
    `error[E2005]: expected \`struct#sym#11\`, found \`struct#sym#10\`` lines.
  - `let xs: [int; 3] = [1, 2]` emits both
    `expected array of length 3, found length 2` and
    `expected \`[int; 3]\`, found \`[int; 2]\``.
  - `let x: [int; 2] = [1; 3]` emits both
    `expected array of length 2, found length 3` and
    `expected \`[int; 2]\`, found \`[int; 3]\``.
- **Fix**: return `Type::Error` after emitting the inner mismatch (or remove the
  inner check and let the `infer_expr` wrapper emit once). Add negative tests
  asserting exactly one diagnostic.

### B8 — Minor: user diagnostics print internal struct symbol IDs instead of struct names

- **Location**: `crates/yom-types/src/primitive.rs:297-304` (`Type::name` returns
  `format!("struct#{symbol}")`, and `SymbolId` Display is `sym#N` in
  `crates/yom-resolve/src/symbol.rs:26-30`).
- **Evidence** (job `20261226T034240Z-8033494e2412`):
  `error[E2005]: expected \`struct#sym#11\`, found \`struct#sym#10\`` uses
  internal IDs rather than source names such as `P` and `Q`. The same
  `Type::name` formatting is used by every diagnostic that interpolates a
  `Type` (for example the `print cannot print a value of type ...` path in
  `crates/yom-types/src/check.rs:1903-1906`).
- **Fix**: resolve struct symbols to declared names when formatting diagnostics
  (for example a `TypeChecker::display_type` helper using
  `TypeInfo::struct_by_symbol`), leaving `Type::name` as a fallback for
  contexts without names.

### B9 — Minor: stale Phase 1 wording and incomplete Phase 2 specification updates

- **Stale parser diagnostics** (verified job `20261226T040501Z-ad0502ffa316`):
  - `crates/yom-parser/src/parser.rs:359` (module top level),
    `:922` (function body prefix), `:1038` (statement position) and
    `crates/yom-parser/src/expr.rs:371` still say
    "`invariant` is reserved for Phase 2 contracts and is not supported in Phase 1"
    (or the equivalent `{word}` message for `old`). In Phase 2, `invariant` is
    supported in struct declarations and loop bodies and `old(...)` is supported
    in `ensures`; e.g. `fn main():\n    invariant 1 > 0\n    return\n` prints
    `error[E1107]: \`invariant\` is reserved for Phase 2 contracts and is not
    supported in Phase 1`.
- **Outdated/garbled specification documentation**:
  - `docs/phase-2/REVIEW.md:133` says nested arrays/slices are rejected with
    `E2003`; the actual diagnostic is `E2006` (plus `E2005` for the literal in
    `[[int; 2]; 2] = [[1, 2], [3, 4]]`, verified job
    `20261226T040501Z-ad0502ffa316`; the test at
    `crates/yom-types/tests/phase2.rs:308-312` expects `UNKNOWN_TYPE`).
  - `docs/GRAMMAR.md` has not been updated for Phase 2 syntax (structs, methods,
    `self`/`mut self`, `[T; N]`, struct/array literals, array repeat, loop
    invariants, `old`, uninitialized `var`, the `struct`/`mut`/`self` keywords).
  - `docs/ADR-004.md` D3/D4 still describes Phase 1-only rules: keywords list
    omits `struct`, `mut`, `self` (`:110-116`), primitive list omits `buffer`
    (`:126-128`), says "`print(expr)` is the only builtin" (`:129`), says
    strings are immutable literal values and owned strings belong to Phase 2
    (`:146-150`), says member access/indexing are rejected with `E2007`
    (`:151-155`), and D4 still says ownership instructions arrive in Phases 2-3
    (`:168-172`).
  - `planning/phase-01/P1.07.json:74` still says `recovery.rs (8 tests: ...)`
    although `crates/yom-parser/tests/recovery.rs` now has 10 tests (two Phase 1
    recheck tests added).
  - `README.md:29-30` still describes `old`/`invariant` as "reserved and
    rejected in Phase 1 (`E1107`)" in the Phase 1 pipeline paragraph while the
    status paragraph above says Phase 2 implements them; clarify that this is
    historical Phase 1 behavior.

- **Fix**: update the messages to Phase 2 semantics (e.g. "`invariant` is only
  allowed in struct declarations and at the start of a `while` body" and "`old`
  is only allowed in `ensures`"), update `GRAMMAR.md`/`ADR-004.md` (or add a
  Phase 2 section explicitly superseding the Phase 1 statements), correct the
  `E2003` typo in `docs/phase-2/REVIEW.md`, and refresh the stale test counts.

## 4. Other observations / limitations (non-blocking)

- **Ownership false positives for partial aggregates:** dynamic-index stores mark
  every element maybe-initialized (`crates/yom-ownership/src/lib.rs:731-747`,
  `*slot |= LIVE` over `UNINIT`), so:
  ```yom
  fn main():
      var xs: [string; 2]
      var i = 0
      while i < 2:
          xs[i] = "x"
          i += 1
      print(xs[0])
  ```
  is rejected with `error[E2015]: use of uninitialized array element \`xs\`` (job
  `20261226T035456Z-67332b3ea7ce`), although every element is initialized at
  runtime. Similarly, correlated branches (assigning in `if flag` and `if not
  flag` then reading) are rejected (job `20261226T034353Z-21a8de46fff5`).
  These are conservative and arguably covered by the "simple direct
  field/element tracking" limitation in `docs/phase-2/REVIEW.md:136-138`, but
  the dynamic-index loop pattern is common enough to document explicitly or
  improve with a constant-range loop analysis.
- **Interpreter buffer cap:** `crates/yom-mir/src/interpret.rs:1034-1035` and
  `:1042` cap buffer growth at 1,000,000,000 bytes with `AllocationFailed`,
  while the native runtime only fails on actual allocation failure/overflow
  (`crates/yom-runtime/src/runtime.c:240-262`). Not reachable in normal tests,
  but it is a behavioral difference.
- **Duplicated formatter:** `format_float_g` is duplicated verbatim in
  `crates/yom-mir/src/interpret.rs` and `crates/yom-runtime/src/lib.rs` (both
  2409 characters, verified identical); keep in sync or share test vectors.
- **Drop of uninitialized guard / metadata:** see B6; source-level MIR uses
  conditional drop flags and never exposes this currently.
- **Copy aggregate literal allocation overhead:** Copy aggregate literals are
  first materialized into a temporary payload and then deep-copied into their
  destination (`crates/yom-mir/src/lower.rs:964-1001`), so allocation counts
  can be higher than the number of live objects; net `live_allocations` and
  leak checks are correct.

## 5. Recommendation

- Do not approve the Phase 2 gate yet. Fix B1 (short-circuit temporary cleanup),
  B2 (`join_aggregate` partial aggregate join), B3 (drop order on early exits),
  and B4 (array/layout bounds and panic) at minimum; B5-B9 should be fixed in
  the same change or explicitly deferred with rationale.
- After fixes, re-run:
  - `rbuild --profile check`
  - `rbuild cargo test --workspace --locked --release`
  - `rbuild env 'RUSTDOCFLAGS=-D warnings' cargo doc --workspace --no-deps --locked`
  and add regression tests for each finding.
- Keep P2.01-P2.18 in `review` and `phase_gates.P2` `pending` until independent
  re-review and explicit Lead/owner approval.
