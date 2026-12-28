# P3.37 performance analysis and optimization roadmap

Analysis of the accepted [P3.36 per-host baseline](README.md) measured at
`7cfcaea63035ea4486d03796a343e1cac0334f62`. This task changes no compiler,
runner, workload or safety rule. Observations below are descriptive for one
host each; hypotheses and experiments are explicitly separated.

## Reproduction

The raw reports are immutable inputs:

- [Linux x86-64 raw](linux-x86_64/raw.json)
- [Windows x86-64 raw](windows-x86_64/raw.json)

Run from the repository root:

```text
python3 -B benchmarks/runner/run.py --summarize benchmarks/reports/linux-x86_64/raw.json
python3 -B benchmarks/runner/run.py --summarize benchmarks/reports/windows-x86_64/raw.json
python3 -B benchmarks/reports/analyze_baseline.py
```

`analyze_baseline.py` re-verifies every sample count, warmup count, median,
minimum, maximum, spread and ID set against `samples_ns` and prints the derived
ratios below. Validation jobs at this revision: runner summarize
`20261228T205820Z-911ed90db249` (Linux) and `20261228T205842Z-c532f1620446`
(Windows), derived analysis `20261228T205537Z-99cab02d707f`; all passed. The
accepted baseline worker/runner evidence is recorded in the
[P3.36 task record](../../planning/phase-03/P3.36.json).

## Observations (measured, not attributed)

Each host has 45 entries (5 tools × 9 cases): 2 warmups plus 11 measured
samples per entry = 585 executions, of which 495 are measured samples; zero
failures. Ratios below are median of Yom divided by a peer's median for the
same case on the same host. `Yom/best native` uses the smaller median of C,
Rust and Go on that host; it is not a cross-host comparison.

### Noise and confidence differ sharply by host

- **Windows:** 0/45 entries have spread/median over 50%; median spread/median
  is 12.3%. The hosted `windows-2025` runner was much less noisy than the
  Linux container, so within-host ratios on Windows are the stronger signal,
  though still one shared VM and one run.
- **Linux rbuild:** 41/45 entries have spread/median over 50%, 31/45 over
  100%, and median spread/median is 145.7%. Case medians on Linux have wide
  uncertainty; ratios are reported as observations only and cannot support
  fine-grained priority or attribution without repeats.

### Windows x86-64 ratios

| Workload | Yom median (ms) | Yom spread % | Yom/best native | Best native | Yom/C | Yom/Rust | Yom/Go |
|---|---:|---:|---:|---|---:|---:|---:|
| Sort | 41.83 | 19.0% | 4.61× | C | 4.61× | 4.04× | 2.70× |
| Result propagation | 17.39 | 7.6% | 3.03× | C | 3.03× | 2.71× | 2.09× |
| Strings | 38.75 | 39.3% | 2.56× | Rust | 1.62× | 2.56× | 1.99× |
| Fibonacci(32) | 46.74 | 15.6% | 2.45× | Rust | 2.36× | 2.45× | 2.31× |
| Sieve | 15.00 | 5.5% | 2.36× | C | 2.36× | 1.99× | 1.52× |
| Matrix | 14.67 | 5.6% | 2.26× | C | 2.26× | 2.15× | 1.60× |
| Cleanup | 10.97 | 7.0% | 1.90× | C | 1.90× | 1.72× | 1.25× |
| Transfers | 8.20 | 14.8% | 1.44× | C | 1.44× | 1.28× | 0.95× |

Geometric means over the 8 workloads: Yom/C 2.30×, Yom/Rust 2.24×, Yom/Go
1.72×, Yom/best native 2.45×. These summarize observed medians only; they do
not identify a cause.

### Linux x86-64 ratios (high uncertainty)

| Workload | Yom median (ms) | Yom spread % | Yom/best native | Best native | Yom/C | Yom/Rust | Yom/Go |
|---|---:|---:|---:|---|---:|---:|---:|
| Sort | 63.76 | 139.9% | 4.74× | Rust | 2.64× | 4.74× | 3.05× |
| Strings | 35.55 | 128.9% | 4.62× | Rust | 2.35× | 4.62× | 0.91× |
| Sieve | 20.25 | 181.3% | 4.11× | Rust | 3.73× | 4.11× | 1.59× |
| Result propagation | 14.80 | 163.5% | 3.83× | Rust | 2.92× | 3.83× | 1.23× |
| Fibonacci(32) | 100.58 | 32.8% | 3.53× | Go | 3.10× | 3.52× | 3.53× |
| Matrix | 19.33 | 53.9% | 3.43× | Rust | 2.79× | 3.43× | 0.91× |
| Transfers | 10.92 | 124.8% | 2.94× | Rust | 2.33× | 2.94× | 1.06× |
| Cleanup | 7.38 | 460.5% | 1.46× | Rust | 1.46× | 1.46× | 0.66× |

Geometric means are Yom/C 2.58×, Yom/Rust 3.40×, Yom/Go 1.37×, Yom/best
native 3.40×; because linux spreads are large these are not used to order
priorities by themselves. The recurring high-ratio cases on both hosts
(sort, strings, result, Fibonacci, sieve, matrix) are the motivation for the
experiments below, not proof of a shared cause.

### Startup, build and unavailable metrics

- Startup control medians on Windows: Yom 5.64 ms, C 5.61 ms, Rust 6.21 ms,
  Go 7.95 ms, Python 24.92 ms. On Linux: Yom 2.78 ms, C 2.68 ms, Rust 3.79 ms,
  Go 12.46 ms, Python 23.88 ms. Yom startup is near the native peers on
  Windows; suite differences are not explained by startup alone, though the
  Linux control is noisy.
- Single build observations from the baseline run: Yom 55.67/98.32 ms on
  Linux and 93.12/122.65 ms on Windows (startup/suite; verification builds
  already existed, so these are not clean compile benchmarks). Build time is
  not an immediate priority.
- Python is the slowest median in every suite case and is not a native
  optimization target here; its startup and interpreter costs are reported
  per the protocol.
- `peak_memory`, `allocations`, `artifact_size` and `cpu_time` are unavailable
  in both raw reports with explicit reasons. We cannot infer memory or
  allocation costs from these timings.

## Hypotheses (not conclusions)

1. **H1 — Loop/array codegen and checked operations (sort, sieve, matrix).**
   Sort's repeated 16-element passes combine indexing, bounds, checked
   arithmetic and loop control. Windows spread is low (19.0%), so the 4.61×
   median ratio is a strong target for diagnosis; whether the cost is
   Cranelift codegen, bounds/overflow checks, array representation, or
   contract/branch structure is unknown. Sieve and matrix may share the array
   checking/codegen route.
2. **H2 — String construction/ownership cost (strings).** Strings performs
   eight owned concatenations per iteration and differs in allocation/reuse
   strategy among languages (C malloc/free, Rust String growth/reuse, Yom
   owned strings). The 2.56× Windows ratio (with 39.3% spread) is consistent
   with allocation/copy/ABI overhead or codegen, but no allocation count or
   in-process phase timing exists yet.
3. **H3 — Result representation, transfer and `?` lowering (result).** P3.39
   removed avoidable fresh-Result copies, yet the result case is 3.03× best
   native on Windows (spread 7.6%). Remaining hypotheses include tag/payload
   handling, match/propagation branches, drop/move bookkeeping or helper
   calls; E2025 obligations and ownership must not be relaxed.
4. **H4 — Checked arithmetic and contracts versus codegen (Fibonacci, sieve,
   matrix).** Yom checks arithmetic and keeps contracts enabled, while C/Rust
   use explicit checks only in selected places and Go/Python wrap or use
   big integers. The Windows gaps (2.26×–2.45×) could reflect safety work,
   codegen quality, or both; equivalent explicit-check controls are needed
   before estimating any contract cost. The 89.19 ms Yom sort Linux spread
   also shows that noise can swamp attribution on rbuild.
5. **H5 — Resource/cleanup contracts (cleanup, transfers).** Cleanup is 1.90×
   and transfers 1.44× best native on Windows, with low absolute gaps
   (10.97 ms and 8.20 ms). Lifecycle hooks/invariants/contracts are plausible
   contributors, but these are lower priority until larger gaps are
   understood and the same correctness rules remain mandatory.
6. **H6 — Measurement noise and missing metrics.** The Linux rbuild container
   produced much larger spreads (31/45 entries over 100% median spread) than
   the Windows runner. We need repeated runs and separate instrumentation for
   allocations/memory before fine-grained claims. No hypothesis above is yet
   attributed to a compiler feature.

## In-process timing and measurement needs

Whole-process timing intentionally includes startup, input parsing, work and
output; it cannot tell whether sort time is fill, comparisons, swaps or
checks, or whether string time is allocation, copy or printing. Follow-up
diagnostics need **in-process phase timing in separate experimental variants**
with equivalent boundaries in each language:

- Use `std.time` (available after P3.40) only in explicitly separate
  diagnostic harnesses with reviewed boundaries; do not replace the accepted
  whole-process runner or edit raw baseline reports. On Windows the monotonic
  clock uses `GetTickCount64` (millisecond resolution), so short phase splits
  need batched repetitions, coarser phase boundaries or higher-resolution
  platform instrumentation; do not over-interpret sub-millisecond phase
  differences from the Yom API alone.
- Isolate phases such as input/setup, the measured loop, result
  construction/propagation, cleanup, and output formatting. Keep reported
  phase numbers separate from whole-process numbers; never subtract startup to
  present function timings.
- Add allocation_count/peak-memory/byte-size instrumentation through separate
  runs (for example runtime wrappers in the existing allocation-counting
  style), never mixed into timing samples.
- Repeat complete baselines at least 3 times per host before accepting an
  optimization claim; compare run-to-run medians and spreads, require the
  change to exceed observed noise, and keep the 45-case small/measured verify,
  grammar, ownership, contract and output checks as mandatory gates.
- Never disable required Yom checks in release builds to estimate contract
  cost. Compare against equivalent explicit-check C/Rust controls and inspect
  MIR/generated code; safety checks stay enabled in every candidate build.

## Ranked follow-up experiments

Ranking is a Lead judgment combining observed relative and absolute gaps,
measurement confidence (spread), likely breadth across related cases and
expected implementation effort. The table exposes all underlying ratios and
spreads so the ordering can be revisited after P0 or the reviewer's/owner's
priority input.

**Prerequisite P0 (measurement upgrade, before attributing any optimization):**
Run repeated P3.36 baselines (≥3 independent runs per host, same manifests)
and quantify Linux rbuild noise and cgroup/host effects; define noise-aware
acceptance thresholds. Add separate instrumentation reports for allocations,
peak memory, artifact size and CPU time. Correctness: all existing
verification/grammar cases pass; raw baseline artifacts remain immutable;
timing and instrumentation runs remain separate.

| Rank | Experiment | Evidence and uncertainty | Measurement plan | Correctness and safety criteria |
|---:|---|---|---|---|
| 1 | **E1: Sort/array/checked-loop diagnosis** | Windows sort 4.61× best native, 41.83 ms, 19.0% spread; sieve 2.36× and matrix 2.26×; Linux sort 4.74× but 139.9% spread | In-process phase split of fill / 15 passes / sum in diagnostic variants; inspect MIR/Cranelift generated code and equivalent explicit-check C/Rust controls; repeat on Windows and Linux | Same exact answer/output; bounds and overflow traps remain; no loop invariant/contract removal; no unsafe Rust; all verification suites pass |
| 2 | **E2: String construction and allocation cost** | Windows strings 2.56× best native (38.75 ms, 39.3% spread); Linux 4.62× but high noise; allocations unavailable | Isolate concat/copy/print phases in diagnostic string variants; add allocation counts in separate instrumentation run; compare safe in-place/growth or representation ideas with design review | Exact byte-length/equality semantics, ownership/drop once, no leaks, no unsafe code without ADR; all verification cases pass |
| 3 | **E3: Result lowering and propagation overhead** | Windows result 3.03× best native (17.39 ms, 7.6% spread); P3.39 already removed fresh transfers; Linux 3.83× noisy | In-process phase timing for construction/match/`?`/drop; inspect MIR/Cranelift lowering and allocation counts; compare equivalent explicit tagged outcomes in peers | E2025 mandatory handling and payload ownership unchanged; error propagation/exit codes/contracts/guards intact; drop exactly once; all tests pass |
| 4 | **E4: Checked arithmetic and contract cost separation** | Windows Fibonacci 2.45×, sieve 2.36×, matrix 2.26× (spreads 15.6%, 5.5%, 5.6%); equivalent explicit-check controls not yet measured | Build equivalent explicit-check C/Rust experiment variants; phase timing and codegen inspection to separate codegen/safety checks from contracts; repeat on both hosts | All overflow/contract traps stay active; no check-disabling or release-mode changes; compare like-for-like semantics and report uncertainty |
| 5 | **E5: Resource/transfer lifecycle overhead** | Windows cleanup 1.90× (10.97 ms, 7.0%) and transfers 1.44× (8.20 ms, 14.8%); smaller absolute gaps | In-process lifecycle phase timing around hook/invariant/contract checks; compare explicit cleanup controls; rerun with repeats | Cleanup order, single close, invariants, `ensures` on all exits and abort semantics preserved; no weakened contract checks |
| 6 | **E6: Startup/build regression watch (low priority)** | Windows Yom startup 5.64 ms vs C 5.61/Rust 6.21/Go 7.95; Yom build times competitive; build n=1 | Keep startup/build controls in every repeated baseline; investigate only if a checked change regresses them beyond noise | Verification/exited output unchanged; no build/safety regressions |

## Open questions

- What share of Windows sort/sieve/matrix time is codegen versus checked
  bounds/arithmetic and contracts? Requires E1/E4 codegen and phase evidence.
- Are string and Result gaps dominated by allocation/drop traffic? Requires
  E2/E3 instrumentation; current reports cannot report allocations.
- How many repeats and which Linux host isolation reduce rbuild variance to
  a useful decision threshold? P0 must answer before Linux optimizer claims.
- Can diagnostic in-process timing be kept independent of the accepted
  whole-process metric and equivalent across languages? Needs an approved
  experimental harness design before compiler work.
- Are startup/build differences real or single-run noise? Low priority;
  currently no evidence of a compiler startup/build bottleneck.

No compiler optimization is claimed by this analysis; each ranked experiment
needs its own bounded task, validation evidence and independent review before
changing compiler behavior.
