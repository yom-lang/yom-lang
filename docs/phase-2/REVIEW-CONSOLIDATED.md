# Phase 2 review after stabilization

**Final status: ACCEPT after P2.26 corrections.** The initial consolidated
review at `219fe14` returned **CHANGES_REQUESTED** for P2.01–P2.18. The
findings R1–R3 were corrected by [P2.26](../../planning/phase-02/P2.26.json),
and a fresh independent re-review returned **ACCEPT** with no blocking
findings. The Lead then accepted P2.03–P2.18 in dependency order.

The owner explicitly approved the Phase 2 gate after this review. Phase 3
implementation waits for the application-first Milestone 2 sequence.

The first review dispatch failed (`Agent not found: "reviewer"`) without
returning a verdict. A fresh independent review completed against the
same compiler revision. The later `3505c96` changes only the working plan.

## Disposition

| Initial independent result | Tasks | Final Lead disposition |
|---|---|---|
| Pass | P2.01, P2.02 | Accepted in dependency order after P1.30 |
| Changes requested | P2.03, P2.05, P2.07, P2.10–P2.14, P2.16 | Corrected by P2.26; fresh re-review ACCEPT; accepted in dependency order |
| Pass | P2.04, P2.06, P2.08, P2.09, P2.15, P2.17, P2.18 | Unblocked after P2.26; accepted in dependency order; P2.15 covers normal-path instrumentation only |

The reviewer found the original B1–B9 cases addressed and checked interactions
with P2.19–P2.25. The following were static findings reported in the initial
review, not executed crash reproductions. All three are now resolved. R2 and
R3 extended the B6 verifier concern and involved malformed MIR, not
demonstrated ordinary source programs.

**Correction work order:** [P2.26](../../planning/phase-02/P2.26.json), owner
approved in this session. Its implementation, corrections and fresh review
are complete. P2.26 is recorded as completed in the ledger.

### R1 (resolved by P2.26) — Critical: overlapping mutation can invalidate a live borrowed handle

`yom-mir/src/lower.rs:1127–1287,1466–1590,1722–1735` evaluates targets,
operands and arguments left to right. `yom-ownership/src/lib.rs:605–773`
does not associate borrowed projections with a root that a later call can
replace. Native code may access freed storage; the interpreter may report an
invalid handle.

```yom
struct Inner:
    n: int
struct Outer:
    inner: Inner
    fn replace(mut self) -> int:
        self.inner = Inner { n: 99 }
        return 7
fn main():
    var o = Outer { inner: Inner { n: 1 } }
    o.inner.n = o.replace()
```

Apply ADR-005 INV-BORROW-2 at whole-root granularity, not a new lifetime
syntax. Reject overlapping mutation while a live view is still needed.
Cover the assignment above, `read(o.inner, o.replace())`, method receivers,
`b.xs[b.replace()]`, buffer arguments and string comparisons/concatenation.
Keep disjoint roots, completed scalar reads and independent clones valid.
Check diagnostics before execution and compare safe controls on both backends
in debug and release. Seek memory checking that covers generated instructions.

### R2 (resolved by P2.26) — High: verifier permits use and drop after move

`yom-mir/src/verify.rs:646–687,1389–1444` marks destinations initialized
without consuming the move source. `MakeString a; Move b <- a; Drop a; Drop b`
can therefore send two frees of one pointer to native code, while the
interpreter takes the source slot. Reject moved-from reads and drops, including
at control-flow joins. Preserve valid flag-guarded cleanup and reinitialization.

### R3 (resolved by P2.26) — High: raw string constants are not owned handles

`yom-mir/src/verify.rs:544–614,764–771,864–871,1287–1317` can admit raw
string constants. `yom-codegen/src/emit.rs:679–721` uses static bytes while
`yom-mir/src/interpret.rs:206–220` produces an uninitialized value.
`Const a = String("hi"); Drop a` risks freeing static storage. Reject raw
string constants consistently in executable MIR, including direct operands,
print, returns, calls and aggregate stores. Test valid `MakeString` parity.

### Other observations

- Investigate deep named-struct chains and cumulative descriptor size separately;
  parser/default limits do not establish a bound on these paths.
- Lead check: the suspected array diagnostic suppression leak is not supported
  by the cited path. The limit is reached inside recursion; the outermost
  frame restores suppression (`yom-parser/src/parser.rs:706–739`). See
  `array_type_limit_suppression_does_not_hide_later_field_errors` in recovery tests.
- Retain for later assessment: conservative dynamic-index initialization,
  interpreter buffer cap, duplicated float formatting and differing field
  visit order during clone. No new observable successful-clone difference reported.

## Lead validation at `219fe14`

| Remote command | Result | Job |
|---|---|---|
| `rbuild cargo test -p yom-types --locked` | 75 passed | `20261226T110311Z-af7e09577008` |
| `rbuild cargo test -p yom-runtime --locked` | 10 passed | `20261226T110338Z-44d975ac1236` |
| `rbuild --profile check` | Formatting, lint, build and 457 tests passed | `20261226T110346Z-b2a30c0c72ec` |
| `rbuild cargo test --workspace --release --locked` | 457 passed | `20261226T110418Z-a187985360a5` |
| `rbuild env 'RUSTDOCFLAGS=-D warnings' cargo doc --workspace --no-deps --locked` | Passed | `20261226T110437Z-ee1721acac23` |
| `rbuild bash crates/yom-driver/tests/aggregate_sanitizers.sh` | Aggregate smoke passed | `20261226T110451Z-f9a70c8fa73e` |

The sanitizer run instruments the C runtime, not Cranelift-generated
instructions. The results cover the tested cases and do not prove memory
safety or contract correctness.

## Final validation after P2.26 corrections

| Remote command | Result | Job |
|---|---|---|
| `rbuild cargo test --locked -p yom-types -p yom-ownership -p yom-mir -p yom-codegen -p yom-driver` | 248 passed | `20261226T142241Z-2f5eaadd8316` |
| `rbuild --profile check` | Formatting, lint, build and 469 tests passed | `20261226T142318Z-18b5b2f0a2de` |
| `rbuild cargo test --workspace --release --locked` | 469 passed | `20261226T142401Z-a9674203c229` |
| `rbuild env 'RUSTDOCFLAGS=-D warnings' cargo doc --workspace --no-deps --locked` | Passed | `20261226T142446Z-dbc21c2d3d7f` |
| `rbuild bash crates/yom-driver/tests/aggregate_sanitizers.sh` | Aggregate smoke passed | `20261226T142503Z-9cc7fb9b2edb` |

A fresh independent reviewer reassessed P2.26 and the complete Phase 2 change
set. It returned **ACCEPT** with no blocking findings and independently ran:

- `rbuild cargo test --locked -p yom-types -p yom-ownership -p yom-mir -p yom-codegen -p yom-driver` — 248 passed, `20261226T143802Z-02d347419ab5`
- `rbuild --profile check` — 469 passed, `20261226T144041Z-cb2791aba62e`
- `rbuild cargo test --workspace --release --locked` — 469 passed, `20261226T144425Z-ceea18c2fc09`

Non-blocking follow-ups recorded in P2.26: harden verifier handling of
non-`Copy` returned parameter/borrowed locals and uninitialized aggregate
field/index loads; pin additional dedupe, guarded-drop provenance and
store-transfer regression tests; update ADR-004 prose and share the
`needs_drop` type helper. The C-runtime-only sanitizer limitation remains.
These are not open Phase 2 correctness findings.

**Phase 2 gate: approved by the owner.**
