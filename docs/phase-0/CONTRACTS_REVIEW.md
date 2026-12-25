# P0.12 Contract Semantics and Specification — Validation and Review

Date: 2026-12-25
Task: `P0.12` — Contract semantics and specification
Owner instruction: “complete p0.12 then return back to p1”
Scope: Phase 1 Native Design by Contract profile (`docs/CONTRACTS.md`,
`docs/ADR-002.md`, `docs/GRAMMAR.md`), diagnostic allocations, positive and
negative contract fixtures (`fixtures/contracts/`) and their validation test.

## 1. Outcome

The P0.12 specification and fixture deliverables are complete. An initial
independent review returned **FAIL** with five blocking findings; all blocking
and non-blocking findings were resolved (sections 4-5) and the independent
re-review returned **PASS** (section 6). P0.12 is `completed`, the owner-directed
approval is recorded in section 7, and the ledger now reports `completed: 12`
of 219.

Frozen Phase 1 contract profile decisions:

- **Syntax/placement**: `requires`/`ensures` form a contiguous prefix of a
  function body (`requires* ensures*`, then statements); misplaced or
  out-of-order clauses are `E1106`; missing clause expression is `E1104`.
  `invariant` and `old` are reserved keywords rejected in Phase 1 with `E1107`.
  Clauses are rejected in tests, nested blocks and module top level.
- **Scope/result**: contract expressions see only parameters, plus the
  read-only `result` pseudo-binding in `ensures` of non-void functions (it
  shadows a parameter named `result` there). Unbound `result` in `requires`, in
  void `ensures` or in the body is `E2014`; body locals are not in scope in
  clauses (undefined name `E2002`).
- **Purity whitelist**: literals, parameter/`result` reads, unary
  `not`/`-`, binary arithmetic/comparison/logical operators and grouping only.
  Every call (including `print`, `old(...)` and user functions) is rejected
  with `E2013`; member/index expressions use `E2007`. No pure intrinsics in
  Phase 1.
- **Type rule**: each clause expression must have type `bool`; otherwise
  `E2012` (after purity/call errors take precedence).
- **Evaluation**: preconditions run once in source order after argument
  binding and before body effects; first false clause short-circuits later
  clauses/body. Every normal return evaluates its return expression once into
  a temporary, runs all `ensures` once in source order with `result` bound to
  that temporary, then returns it; void explicit/implicit returns run all
  `ensures` once with no value temporary.
- **Failure categories/anchoring**: false clause reports stable category
  `precondition failed` or `postcondition failed` at the clause-span start
  (keyword through expression end, excluding newline), native fatal line
  `fatal error: <category> failed in function \`<name>\` at line L, column C`.
  Evaluation traps inside predicates keep their own category and innermost
  checked-expression span and abort; a trap is never treated as true/predicate
  false. Interpreter reports the same category and span to its caller.
- **Abort/parity**: native failures flush stdout, print to stderr and abort
  (abort-only panic policy; no cleanup guarantee on contract failure). Checks
  are unconditional in debug and release; no option disables them. Passing
  tests are not proof.
- **Identity/representation**: clause owner is the resolved function symbol
  plus zero-based source-order ordinal across the function prefix; preserved in
  AST (kind/expr/span) and HIR (owner, ordinal, span, types). MIR lowers checks
  to explicit branches/trap blocks and a shared return-check path with a single
  return-value temporary.
- **Phase boundaries**: P2.17/P2.18 structure/loop invariants and `old`
  capture; P3.17-P3.19 resource/error/`?` contracts and checked pure calls;
  P4.19-P4.20 trait contracts and generic predicates; P5 has no contract work;
  P6.25-P6.26 async timing/borrows and concurrent invariant snapshots/guards;
  P7.27-P7.30 inspect/verify/test contracts, proof/enforcement status and
  valid-input generation; P8.23-P8.24 fuzzing/proof-backend equivalence,
  bounded solver with runtime fallback; P9.11-P9.12 stabilization and
  independent soundness review (P9.11-P9.12 precede release candidate P9.13).

## 2. Deliverables

| Deliverable | Path |
|---|---|
| Phase 1 normative contract profile and diagnostics | `docs/CONTRACTS.md` (“Phase 1 normative profile (P0.12)”) |
| Contract adoption ADR / direction | `docs/ADR-002.md` |
| Formal P1 grammar extension and reserved words | `docs/GRAMMAR.md` |
| Diagnostic allocation cross-reference | `docs/ADR-004.md` D2 |
| Positive/negative contract fixtures | `fixtures/contracts/manifest.json`, `fixtures/contracts/valid/*.yom` (6), `fixtures/contracts/invalid/*.yom` (18), `fixtures/contracts/README.md` |
| Fixture corpus validation tests | `crates/yom-source/tests/contract_fixtures.rs` (5 tests) |
| Task ledger refinement/evidence | `planning/phase-00/P0.12.json` |

Diagnostic codes documented for the contract profile: `E1104` (existing
parser expression code), `E1106`, `E1107`, `E2002` (existing resolution code),
`E2007` (existing type/operation code), `E2012`, `E2013`, `E2014`. The
manifest `expected_codes` field is the complete ordered diagnostic-code
multiset expected per fixture; recovery must not add unrelated cascade errors.

## 3. Validation evidence

All commands ran remotely through `rbuild` (never a local toolchain).

| Check | Result / job |
|---|---|
| `rbuild cargo test -p yom-source --test contract_fixtures --locked` | passed, 5 tests — job `20261225T194530Z-cee8e6f51b2f` |
| `rbuild --profile check` (fmt, clippy `-D warnings`, debug build, all workspace tests) | passed — job `20261225T195215Z-50eaca824022` (final rerun after review/doc-link fixes) |
| `rbuild cargo test --workspace --locked --release` | passed — job `20261225T195215Z-33ab9fb942bb` (final rerun after review/doc-link fixes) |
| `rbuild env 'RUSTDOCFLAGS=-D warnings' cargo doc --workspace --no-deps --locked` | passed after fixing two intra-doc links — job `20261225T195047Z-19820549bdcf` |

## 4. Initial independent review (verdict: FAIL)

An independent Reviewer (separate read-only agent session) reviewed the
specification, fixtures, validation test and later-phase task boundaries. It
returned **FAIL** with five blocking and several non-blocking findings. All
were resolved:

| # | Severity | Finding | Resolution |
|---|---|---|---|
| 1 | Blocking | Missing P0.12 validation/review report and approval record; ledger/gate inconsistency (`P0.12` pending, no evidence, ADR-002/DECISIONS stale, P0 gate approved while P0.12 pending) | Added this report; refined `P0.12` work order with allowed files, inputs/outputs, fixtures, unresolved semantics, validation commands and evidence; updated status/progress on re-review PASS (section 7); recorded approval in ADR-002/DECISIONS and clarified that the P0 gate covers the contract gate only once P0.12 completes |
| 2 | Blocking | Diagnostic-code table omitted referenced `E1104`/`E2002`/`E2007`; ADR-004 said contract codes not yet allocated; `E2007` absent from manifest | Added all contract-related codes to the CONTRACTS.md table; documented `E1106`/`E1107`/`E2012`-`E2014` in ADR-004 D2 with allocation notes; added `E2007` metadata and `invalid/member_access_in_contract.yom` (E2007) |
| 3 | Blocking | Diagnostic precedence and `expected_codes` semantics unspecified (e.g., `print` call is both call and non-bool; `old` is call-shaped) | Added normative “Diagnostic precedence and fixtures” section: lexical > parse (`E1107`/`E1106`/`E1104`) > resolution (`E2014`/`E2002`) > purity call `E2013` before bool check `E2012`; `expected_codes` is now the complete ordered code multiset asserted by P1 tests |
| 4 | Blocking | Failure category/span anchoring and runtime message shape imprecise | Defined stable failure categories, clause-span-start anchor, exact native contract fatal-line format with function name, evaluation-trap category/innermost checked-expression span rule, and interpreter equivalence |
| 5 | Blocking | Validation test prefix scan tautological; README overstated validation/runtime metadata | Rewrote prefix scan to detect clauses at indent 4 after statements; test now checks every manifest code against CONTRACTS.md; README now says compile-time corpus only and runtime/order/differential tests are added in P1.28-P1.30 |
| 6 | Non-blocking | `invalid/requires_after_statement.yom` actually had an `ensures` after a statement | Replaced with a real `requires` after `let` statement and updated manifest reason |
| 7 | Non-blocking | `invalid_invariant_p1.yom` is not future-valid invariant placement | Documented as reserved-keyword rejection only; valid P2.17 placement is outside the Phase 1 core grammar |
| 8 | Non-blocking | Phase table under-described P4/P6/P7/P8 and omitted P5 | Expanded P4/P6/P7/P8 rows from task scopes and added P5 “no contract work package” row |
| 9 | Non-blocking | Grammar grammar wording mismatch on minimum body content; void return wording; manifest “named stage” wording; P0.12 specs missing GRAMMAR.md | Clarified function_body clause/statement requirement and void body clause-only implicit return; clarified void ensures runs with no value temporary; removed “named stage”; added `docs/GRAMMAR.md`, `docs/DIAGNOSTICS.md`, `docs/ADR-004.md` to P0.12 specifications |

## 5. Fixture corpus summary

- Accept (6): `valid/withdraw.yom`, `valid/void_contracts.yom`,
  `valid/short_circuit_order.yom`, `valid/early_return.yom`,
  `valid/primitive_ops.yom`, `valid/contracts_only.yom`.
- Reject (18): placement (`requires_after_ensures`,
  `requires_after_statement`, `ensures_after_statement`, `ensures_in_test`,
  `clause_in_nested_block`, `requires_at_top_level` → E1106), scope
  (`result_in_requires`, `result_in_void_ensures` → E2014;
  `result_in_body_unbound`, `local_in_requires` → E2002), type
  (`non_bool_requires`, `non_bool_ensures` → E2012), purity
  (`effectful_call_requires`, `print_in_ensures` → E2013;
  `member_access_in_contract` → E2007), reserved (`old_capture_p1`,
  `invariant_p1` → E1107), syntax
  (`malformed_clause_missing_expr` → E1104).
- Text-level validation (`contract_fixtures.rs`) checks UTF-8 loading through
  `SourceMap`, manifest completeness/uniqueness (24 fixtures, 6 accept/18
  reject), expected-code format/metadata/specification presence (all codes in
  manifest and CONTRACTS.md), valid-fixture four-space indentation and
  clause-prefix shape, and fixture-specific defect markers for all 18 rejects.

## 6. Independent re-review

The same independent Reviewer session performed a follow-up read-only review of
the fixed P0.12 deliverables and returned:

- **Re-review verdict: PASS** (2026-12-25).
- Confirmed all five blocking findings and non-blocking items were genuinely
  resolved with no new semantic contradictions: report/ledger workflow,
  diagnostic codes (all eight in `CONTRACTS.md`, ADR-004 cross-reference,
  manifest E2007 + fixture), diagnostic precedence and exact `expected_codes`
  semantics, failure category/span anchoring and fatal-line format, and the
  fixed validation test/README scope.
- Re-reviewer independently ran
  `rbuild cargo test -p yom-source --test contract_fixtures --locked` (job
  `20261225T195218Z-a6df8868c494`, 5/5 passed).
- Remaining after PASS (all completed in section 7): fill this verdict and
  approval record; set P0.12 `completed`; update progress to 12; record
  approval in ADR-002/DECISIONS; correct the stale ADR-004 D5 runtime line.

## 7. Approval and ledger record

- **Owner instruction:** “complete p0.12 then return back to p1” (2026-12-25),
  directing completion of P0.12 and return to Phase 1.
- **Independent review:** initial review FAIL findings resolved; re-review
  **PASS** recorded in section 6.
- **P0.12 status:** `completed` with evidence in
  `planning/phase-00/P0.12.json`; `planning/progress.json` reports
  `completed: 12` of 219.
- **Approval recorded:** `docs/ADR-002.md` status now records P0.12 approval of
  the Phase 1 contract profile (syntax, purity whitelist, abort policy,
  `result` scope, `old`/`invariant` reservation and phase boundaries);
  `docs/DECISIONS.md` records the approved P0.12 profile and later-phase gates;
  `docs/ADR-004.md` D5 runtime description was corrected to match the
  implemented C-shim archive, numeric trap line shape and contract trap line.
- **P0 phase gate:** the contract gate is part of the P0 exit gate
  (`docs/PHASES.md`). With P0.12 completed and independently reviewed, that
  clause is satisfied; `phase_gates.P0` remains `approved` with P0.12 included
  in the completed count.
- **Final validation runs after review fixes:**
  - `rbuild cargo test -p yom-source --test contract_fixtures --locked` —
    passed, 5 tests (job `20261225T195406Z-add7133f56f4`).
  - `rbuild --profile check` — passed (job `20261225T195215Z-50eaca824022`).
  - `rbuild cargo test --workspace --locked --release` — passed (job
    `20261225T195215Z-33ab9fb942bb`).
  - `rbuild env 'RUSTDOCFLAGS=-D warnings' cargo doc --workspace --no-deps --locked`
    — passed (job `20261225T195047Z-19820549bdcf`).
