# Contract fixtures (P0.12 freeze)

This corpus freezes the positive and negative fixtures for the Phase 1 native
Design by Contract profile in [`docs/CONTRACTS.md`](../../docs/CONTRACTS.md) and
[`docs/GRAMMAR.md`](../../docs/GRAMMAR.md).

- `manifest.json` lists every fixture with `id`, `path`, `expect` (`accept` or
  `reject`), `category`, `phase`, `rule` and `reason`; rejected fixtures also
  list `expected_codes` (stable diagnostic codes from the Phase 1 contract
  profile). `expected_codes` is the complete diagnostic-code multiset expected
  for that fixture, in reported order (each fixture currently has one code), so
  Phase 1 tests assert equality and recovery must not add cascade diagnostics.
  `diagnostic_codes` is the authoritative code legend for the corpus.
- `valid/` contains functions whose contract prefix must be accepted:
  arithmetic `requires`/`ensures` with `result`, void implicit/explicit
  returns, short-circuit predicate order, early returns, primitive operations,
  and a clauses-only void body.
- `invalid/` contains misplaced/out-of-order clauses, clauses in tests/nested
  blocks/top level, out-of-scope `result`, non-bool predicates, calls
  (including `print`) in predicates, a member access in a predicate, reserved
  `old`/`invariant` usage, body locals referenced from the prefix, and a
  malformed clause missing its expression. `invalid_invariant_p1.yom` checks
  reserved-keyword rejection only; valid P2.17 invariant placement is outside
  the Phase 1 core grammar.
- `invariant` remains reserved outside structure/loop invariant positions
  (`E1107`); `old(...)` is valid only in `ensures` and invalid captures report
  `E2019` (P2.18). Resource/error/trait/async contracts and proof status belong
  to later phases and are intentionally not in this corpus.
- The corpus covers compile-time acceptance/rejection only; it does not carry
  runtime inputs/outputs. P1.28-P1.30 add runtime/order/differential/release
  parity tests and their own fixtures or inline cases.

Phase 0 validates this corpus structurally and semantically at the text level
in `crates/yom-source/tests/contract_fixtures.rs`: UTF-8 loading through
`SourceMap`, manifest completeness/determinism, declared defect markers,
four-space indentation and clause-prefix shape for valid fixtures, and
presence of every manifest diagnostic code in `docs/CONTRACTS.md`. Phase 1
(P1.25-P1.27) consumes the same manifest to assert parser/resolver/type-check
accept/reject behavior and exact `expected_codes`; P1.28-P1.30 add runtime
contract fixtures/tests separately.
