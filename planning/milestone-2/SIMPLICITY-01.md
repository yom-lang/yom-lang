# Core Simplicity 01

Milestone 2 audit of Yom's developer experience and compiler rules using the
seven programs in `examples/core/`. This document reports findings and
candidate simplifications; it does not change compiler or language semantics.

## Developer experience

| Finding | Evidence from the seven programs | Safe simplification |
|---|---|---|
| Output needs two lines per label/value | `print` takes one value; there is no integer-to-string conversion or interpolation. Every program prints a label and then a number separately. | Add the minimal conversion in `LIBRARY-01`: `to_string(int) -> string`, then `print("Total: " + to_string(total))`. Do not add interpolation speculatively. |
| Recoverable errors need manual guards | `bank_account` returns bare `bool`, `sorting_searching` uses `-1`, and `inventory_tracker`/`shopping_cart` repeat guard branches. Contract failures abort and are not user errors. | Keep the guards in the fixed-input examples. Implement `Option`, `Result` and `?` in Phase 3 before designing fallible library APIs. |
| Array sizes must be repeated | `student_grades`, `inventory_tracker`, `shopping_cart` and `sorting_searching` repeat `5`, `4` or `3` in types, loops and parameter types. | Add an array length operation (candidate `len(array)`) once its language form is approved. Do not add a general collection framework yet. |
| Integer conversion rules need teaching | Calculator shows `20 / 6 == 3`; shopping-cart tax truncates `83.84` to `83`. This is correct but easy to miss. | Keep truncation explicit in examples and library documentation. Add a rounding helper only when a real app needs one. |
| Contracts and methods work well | All seven programs compile and run identically in the interpreter and native code; `mut self` on array elements, struct invariants and `old(...)` worked. | Preserve these rules and error diagnostics. Do not weaken checks to reduce code size. |

## Compiler duplication and rule authorities

| Finding | Location | Risk | Candidate action |
|---|---|---|---|
| Three copies of the handle/drop classification | `crates/yom-ownership/src/lib.rs:124`, `crates/yom-mir/src/lower.rs:230`, `crates/yom-mir/src/verify.rs:1626` each define `needs_drop_type` | The ownership pass, lowering and verifier can drift and disagree about whether a type needs cleanup. This is exactly the kind of duplicated rule that caused verifier defects. | Select one shared function (for example in `yom-types`, which is already the lower-level type authority) and make all three use it. Preserve behavior and add a small type-matrix regression test. |
| Several independent AST expression walks in the checker | `crates/yom-types/src/check.rs`: `collect_contract_calls` (~875), `selected_default_events` (~1172), `expanded_cost` (~1340), and `expression_roots`/`collect_block_roots` (~1501) | Each walk must agree on which subexpressions are evaluated, including defaults and `old(...)`. A missed case creates a safety or diagnostics hole. | Do not start with a broad visitor framework. First inventory their exact traversal rules and add parity tests where they must agree. Consolidate one shared child walk only if it removes duplicated semantics and keeps behavior identical. |
| Separate `old` capture walk | `crates/yom-mir/src/lower.rs:239` (`collect_old_captures`) | It must match the checker's `old(...)` evaluation rules. A future expression form can be added to one walk and missed in the other. | Include it in the expression-walk parity tests; reuse the same child-traversal helper if one is selected. |
| Large modules accumulate related rules | `crates/yom-types/src/check.rs` ~3818 lines; `crates/yom-mir/src/verify.rs` ~1949 lines | Large files make review harder, but splitting by size alone adds indirection. | Prefer moving only a cohesive rule (for example the shared drop classification) into its authority module. Avoid a speculative crate or module reorganization. |
| Verifier optional hardening remains | Reviewer follow-ups recorded in `planning/phase-02/P2.26.json`: non-`Copy` returned parameter/borrowed locals and uninitialized aggregate loads in malformed MIR | Source programs are already protected by `yom-ownership`, but `VerifiedMir` is intended to be the final gate. | Add focused verifier tests and harden those paths in a later bounded task; do not mix it with library implementation. |

## Ownership and memory direction check

The seven applications did not need shared ownership, weak handles, atomic
reference counting, arenas or advanced optimizations. Ordinary unique
ownership, copying of small scalars, and automatic cleanup were sufficient.
Keep the current simple ownership model and defer advanced memory machinery
until a real application demonstrates a need.

## Recommended order

1. Share the drop/handle classification and add its type-matrix regression.
2. Implement the four small library capabilities in `LIBRARY-01` only after
   the Phase 3 error model exists where needed.
3. Add expression-walk parity tests, then selectively consolidate duplicated
   traversal rules.
4. Revisit large-module splitting only if a concrete change becomes harder to
   review because of it.

## Verification status

This audit is based on the completed seven-program run and the existing Phase
2 validation. No compiler refactor has been implemented by this audit yet.
