# Owner-requested P3 exploratory codegen comparison

## Follow-up: fresh enum transfers (research only)

`4dab84af4dfdea8a47b9192758cbd30961349f41` uses Alpha's speed setting
throughout. `crates/yom-mir/src/lower.rs` transfers fresh enum literals
and function results at `?` and `match` (dispatch), or at return and
aggregate storage (produce). Named locals and borrowed projections retain
their existing semantics. Local initialization and reassignment are outside
the change. The measured store is the nested error payload, not a general
test of arrays, struct fields, Option, or void payloads.

[Run 52326405914](https://github.com/yom-lang/yom-lang/actions/runs/52326405914):
Linux job 161833981494, Windows 161833982210. In order base, dispatch,
produce, both: Result medians in ms were 18.514/12.393/12.698/5.364
on Linux and 27.508/20.544/21.268/14.095 on Windows. Separate Linux
`benchmarks/workloads/count_allocs.py` diagnostic 20261228T153451Z-a9844b7542fb
reported 680015/440013/460011/220009 total allocations and matching frees.
Combined debug workspace 20261228T153513Z-6763211f646b passed.
Review accepted the investigation only. Dedicated MIR and driver tests
for eligibility, reuse, cleanup, traps and contracts are needed before
promotion. Earlier speed experiment below is historical.

Follow-up rbuild: allocation assertions `20261228T154415Z-a2fbfa7d3ce7`
passed for all four arms, including zero incremental clone allocations in
the combined loop. With both transfers enabled, Linux release workspace
`20261228T154433Z-4c64a9ba970f` and the C runtime aggregate sanitizer smoke
`20261228T154640Z-7bec7e557927` passed. Generated instructions are not
sanitizer-instrumented.

## Original speed and parameter comparison

Isolated from Alpha 1 and the formal P3.36/37 baseline. Use the P3.35
inputs, answers, startup controls and runner per planning/benchmarks.md,
ADR-002 and ADR-026. Scope: this note, yom-codegen src/{lib,emit}.rs,
benchmarks/workloads/codegen.py and .github/workflows/benchmarks.yml.
Compare default vs Cranelift speed and independently omit only redundant
parameter zero stores. Preserve contracts, traps, cleanup and ABI.
Use rbuild fmt, Clippy and locked workspace tests with both changes;
hosted Linux and Windows must verify both sizes for all four variants,
then interleave eleven repetitions after two warmups. Record raw reports
and medians separately. No promotion without review and full conformance.

## Linux checks

The compiler changes in `edf4785` passed rbuild formatting
`20261228T150354Z-07d5d6f046cc`, Clippy `20261228T150430Z-7f901aa21b75`
and `YOM_EXPERIMENT_SPEED=1 YOM_EXPERIMENT_PARAMS=1 cargo test --workspace
--locked --no-fail-fast` (`20261228T150445Z-9928ed7ed248`).
These are debug workspace tests, not performance measurements.

The MIR verifier checks parameter indices and uniqueness. Codegen checks
the argument count and binds each parameter before emitting the MIR body.
Both value and exclusive parameters overwrite the entire eight-byte slot.
The experiment retains zero initialization for all other locals.

## Hosted results

[Run 52321754032](https://github.com/yom-lang/yom-lang/actions/runs/52321754032)
at `edf4785a6bcd089685fd0370520e3bc46f52c911` passed both verification
sizes for every arm. Ubuntu job 161818021598, artifact 18061616156;
Windows job 161818021021, artifact 18061901414. Whole-process median
milliseconds (max minus min), 11 interleaved samples after 2 warmups:

| Host / case | Default | Speed | Skip parameter zeros | Both |
|---|---:|---:|---:|---:|
| Linux Fibonacci | 51.160 (6.155) | 31.082 (0.167) | 48.808 (0.483) | 30.500 (0.641) |
| Linux Result | 14.916 (2.090) | 14.585 (8.550) | 14.814 (2.954) | 14.527 (2.273) |
| Windows Fibonacci | 31.553 (2.442) | 30.404 (3.195) | 31.038 (2.357) | 28.855 (3.455) |
| Windows Result | 29.992 (4.484) | 29.478 (10.379) | 29.764 (2.983) | 29.786 (6.223) |
| Windows sort | 25.477 (2.110) | 20.451 (1.255) | 27.736 (2.286) | 20.544 (2.367) |

Speed alone accounts for most of the Linux Fibonacci improvement and
lowers Windows sorting time. No convincing Result improvement or consistent
additional benefit from skipping parameter stores. Profile allocation
counts separately before attributing the Result gap. Keep both changes
experimental pending replication, compile-time measurement and review.

Follow-up: `benchmarks/workloads/count_allocs.py` on rbuild Linux only.
Use a temporary GNU linker wrapper to report runtime counters at the leak
check and group generated allocation calls by source location. Verify
answers, frees and the leak check for Fibonacci and Result at multiple
sizes, default and combined. Instrumented binaries are never timed.

Release compiler `20261228T151416Z-250d916e90a7`; counters
`20261228T151505Z-06eb495f4417`, clone attribution `20261228T151533Z-fe2490f105fc`.
Both modes returned exact answers and balanced allocations/frees. Fibonacci
10 and 32 each used 15 allocations. Result at 2, 10 and 100000 iterations
used 31, 83 and 680015. At 100000, direct allocations on suite.yom lines
190/191/194/195 were 40000/80000/20000/80000. Runtime counter deltas
across generated clone calls on 190/191/194/195/201 were respectively
60000/80000/120000/80000/120000, including nested payloads. Thus 460000
of 680000 loop allocations are from cloning. Counts do not establish time
shares. Investigate consuming fresh owned temporaries at `?` and `match`
before changing representation; require ownership, cleanup, trap and
contract parity and retain clones where the source can still be observed.
