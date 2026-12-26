# Phase 2 review after stabilization

Independent verdict: **CHANGES_REQUESTED** for P2.01–P2.18. The review compares `219fe14`
with the Phase 1 baseline `cc98101`, including the earlier review fixes and
P2.19–P2.25. No Phase 2 gate approval is recorded here.

The first review dispatch failed (`Agent not found: "reviewer"`) without
returning a verdict. A fresh independent review completed against the
same compiler revision. The later `3505c96` changes only the working plan.

## Disposition

| Independent result | Tasks | Lead disposition |
|---|---|---|
| Pass | P2.01, P2.02 | Accepted in dependency order after P1.30 |
| Changes requested | P2.03, P2.05, P2.07, P2.10–P2.14, P2.16 | Correct together; see below |
| Pass | P2.04, P2.06, P2.08, P2.09, P2.15, P2.17, P2.18 | Blocked by the chain starting at P2.03; P2.15 covers normal-path instrumentation only |

The reviewer found the original B1–B9 cases addressed and checked interactions
with P2.19–P2.25. The following are new static findings, not executed crash
reproductions. R2 and R3 extend the B6 verifier concern. They involve malformed
MIR, not demonstrated source programs.

### R1 — Critical: overlapping mutation can invalidate a live borrowed handle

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

### R2 — High: verifier permits use and drop after move

`yom-mir/src/verify.rs:646–687,1389–1444` marks destinations initialized
without consuming the move source. `MakeString a; Move b <- a; Drop a; Drop b`
can therefore send two frees of one pointer to native code, while the
interpreter takes the source slot. Reject moved-from reads and drops, including
at control-flow joins. Preserve valid flag-guarded cleanup and reinitialization.

### R3 — High: raw string constants are not owned handles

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
