# Linux and Windows native baseline (P3.36)

Measured revision: `7cfcaea63035ea4486d03796a343e1cac0334f62`.

This is the formal P3.36 per-host baseline using the accepted P3.35 workloads
and P3.34 runner. Raw reports are committed under:

- [Linux x86-64 raw report](linux-x86_64/raw.json) — SHA-256
  `bf124bfb28579cdbf84fff66f268c5154bd8acbc0b81e83508d5339d001cbe09`
- [Windows x86-64 raw report](windows-x86_64/raw.json) — SHA-256
  `a1cf1e8e423afe2817a83a658d5c9df67700e2170af6a142541165560e29d3fc`

The raw reports contain all 495 measured samples per host (45 controls/workloads
× 11), build observations, environment metadata, flags, workload definitions and
the four unavailable metrics. Each report has `report_schema: 1`, `status: ok`,
`revision: 7cfcaea...`, `revision_source: explicit`, and zero failures.

The measured commit is the workflow/task commit. The report files were added in
a follow-up commit; compiler, workload and runner sources are unchanged between
the two commits. Compare tools only within one host; do not rank Linux against
Windows or treat these whole-process numbers as language rankings.

## Method

- Five languages: Yom 0.1.0 (release-built compiler, Cranelift
  `opt_level=speed`, fresh Result transfers, contracts/checks enabled), C
  optimized, Rust optimized, Go default build, CPython with `-B`.
- Per host: 45 manifest entries = 5 tools × (minimal startup control + 8
  measured workloads). Each workload has 2 validated warmups and 11 measured
  processes in fixed-seed interleaved order (`20261228`), with 120 s timeout
  and cache policy `warm after verification; no compiler cache flush`.
- Timing is the external runner's whole-process `time.perf_counter_ns()`
  interval: launch through completion and output collection. Startup, I/O,
  parsing, computation and shutdown are included; nothing is subtracted. Output
  is validated after the interval. This is not function-level timing.
- Median and (max − min) spread are shown in milliseconds from the raw report.
  Raw JSON has every sample, min, max and count.
- Both hosts verified 45 small cases, 45 measured cases and the input grammar
  (5 tools × (20 positive + 70 negative) cases). Linux also ran the 38 runner
  unit tests and all 12 self-test checks.

## Toolchains and environments

### Linux x86-64 via rbuild

- Yom 0.1.0; C `cc (Debian 12.2.0-14+deb12u1) 12.2.0`; Rust
  `rustc 1.100.1 (20ddd0171 2026-11-25)`; Go `go1.27.5 linux/amd64`; Python
  3.11.2.
- Raw environment: `Linux 6.8.0-151-generic`, machine `x86_64`, CPU
  `AMD EPYC Processor (with IBPB)`, host id `f814b275f287`.
- rbuild container: `nproc` reports 6; cgroup v2 limits observed are
  `cpu.max=400000 100000` (4 CPU quota) and `memory.max=6442450944` (6 GiB).
- Evidence: release CLI build `20261228T202623Z-2043b4c55699`; runner unit
  tests `20261228T202639Z-e88530a8ee12`; self-test
  `20261228T202654Z-6770d59a192c`; tool inventory
  `20261228T202434Z-63806d306e08`; prepare/verify/grammar
  `20261228T202709Z-37fd1f02542e`; baseline/summarize
  `20261228T202732Z-96286ee58527`; download `20261228T202828Z-5e2c102d24d4`;
  cgroup probe `20261228T203130Z-02cecfa1276b`.
- Commands: `rbuild cargo build --release --locked -p yom-cli`;
  `rbuild python3 -B -m unittest discover -s benchmarks/runner`;
  `rbuild python3 -B benchmarks/runner/run.py --self-test`;
  `rbuild python3 -B benchmarks/workloads/prepare.py`;
  `rbuild --no-sync python3 -B benchmarks/runner/run.py --verify --manifest
  benchmarks/workloads/small.json`;
  `rbuild --no-sync python3 -B benchmarks/runner/run.py --verify`;
  `rbuild --no-sync python3 -B benchmarks/workloads/verify_inputs.py`;
  `rbuild --no-sync python3 -B benchmarks/runner/run.py --baseline --revision
  7cfcaea63035ea4486d03796a343e1cac0334f62 --output
  results/linux-x86_64-raw.json`;
  `rbuild --no-sync python3 -B benchmarks/runner/run.py --summarize
  results/linux-x86_64-raw.json`.

### Windows x86-64 via GitHub Actions

- Yom 0.1.0; C `MSVC 14.52.37025`; Rust `rustc 1.101.0 (4fe83d837 2026-12-22)`;
  Go `go1.27.5 windows/amd64`; Python 3.11.9.
- Raw environment: `Windows` release `10`, machine `AMD64`, CPU identifier
  `AMD64 Family 25 Model 1 Stepping 1, AuthenticAMD`, host id `runnervm8z2it`.
- Runner: `windows-2025-vs2026`, image version `20261213.340.1` (shared hosted
  VM; exact CPU SKU is not exposed by the runner and remains `unavailable`).
- Evidence: run
  https://github.com/yom-lang/yom-lang/actions/runs/52378405306 at
  `7cfcaea63035ea4486d03796a343e1cac0334f62`; Windows job `162012311694`
  passed with clean checkout verified; artifact
  `benchmarks-windows-2025-five-languages-1` ID `18084858193` (SHA-256
  `a72f07faf103a47652cde859a0ed836da7348857e56520800603b67a8ae3b8bb`);
  workflow's Ubuntu job `162012312448` also passed as workflow validation.
- Commands: same `prepare.py`, `--verify` small and measured, `verify_inputs.py`,
  `--baseline --revision ... --output results/raw.json`, and `--summarize`
  sequence from the workflow `Build, verify both input sizes and measure native
  workloads` step. Yom's release compiler and the workload files were the same
  source revision.

## Results

Milliseconds, median (max − min spread), 11 measured processes after 2 warmups.
Raw samples are authoritative; values are rounded to 2 decimals for display.

### Linux x86-64

| Case | Yom | C | Rust | Go | Python |
|---|---:|---:|---:|---:|---:|
| Startup only | 2.78 (4.05) | 2.68 (8.03) | 3.79 (6.24) | 12.46 (35.27) | 23.88 (40.81) |
| Fibonacci(32) | 100.58 (32.99) | 32.45 (30.93) | 28.60 (33.84) | 28.46 (23.22) | 567.59 (146.25) |
| Sieve | 20.25 (36.72) | 5.43 (12.33) | 4.92 (10.53) | 12.70 (93.58) | 136.52 (47.05) |
| Matrix | 19.33 (10.42) | 6.94 (8.87) | 5.64 (5.81) | 21.15 (35.96) | 170.79 (120.55) |
| Sort | 63.76 (89.19) | 24.12 (14.51) | 13.44 (9.82) | 20.89 (48.50) | 645.42 (192.20) |
| Strings | 35.55 (45.82) | 15.15 (12.12) | 7.69 (10.59) | 39.25 (82.09) | 61.32 (34.32) |
| Transfers | 10.92 (13.63) | 4.68 (7.17) | 3.71 (68.07) | 10.28 (60.96) | 65.14 (38.23) |
| Cleanup | 7.38 (33.98) | 5.07 (25.70) | 5.05 (9.61) | 11.11 (28.84) | 108.30 (60.51) |
| Result propagation | 14.80 (24.20) | 5.07 (40.91) | 3.86 (27.43) | 11.99 (25.60) | 64.83 (83.78) |

The Linux rbuild host was noisy: spreads are tens of milliseconds even for
short cases (for example Yom sort 89.19 ms, Rust transfer 68.07 ms, Python
startup 40.81 ms). Medians are recorded as observed; the spread shows why
small differences should not be attributed to a compiler or algorithm.

### Windows x86-64

| Case | Yom | C | Rust | Go | Python |
|---|---:|---:|---:|---:|---:|
| Startup only | 5.64 (0.83) | 5.61 (0.79) | 6.21 (1.53) | 7.95 (0.67) | 24.92 (2.10) |
| Fibonacci(32) | 46.74 (7.30) | 19.81 (1.00) | 19.07 (7.90) | 20.24 (2.04) | 399.09 (9.24) |
| Sieve | 15.00 (0.82) | 6.35 (0.74) | 7.54 (2.34) | 9.85 (3.04) | 105.93 (3.08) |
| Matrix | 14.67 (0.82) | 6.48 (1.17) | 6.82 (1.55) | 9.16 (0.96) | 130.40 (14.29) |
| Sort | 41.83 (7.93) | 9.08 (3.55) | 10.36 (1.27) | 15.50 (1.74) | 458.09 (10.36) |
| Strings | 38.75 (15.22) | 23.87 (1.62) | 15.16 (2.16) | 19.46 (1.66) | 45.22 (1.65) |
| Transfers | 8.20 (1.21) | 5.71 (1.07) | 6.43 (0.71) | 8.67 (1.37) | 55.50 (5.73) |
| Cleanup | 10.97 (0.77) | 5.77 (1.72) | 6.37 (1.09) | 8.74 (2.12) | 74.60 (10.51) |
| Result propagation | 17.39 (1.32) | 5.73 (0.82) | 6.42 (0.62) | 8.31 (1.46) | 46.94 (1.80) |

The Windows hosted runner had much tighter spreads than the Linux rbuild
container, but it is still a shared virtual machine; these numbers are a
single-host baseline, not a cross-host ranking.

### Build observations

Single observations from the baseline run's `build_argv` (milliseconds). The
verification step had already built the same artifacts, so these are not clean
from-scratch compilation benchmarks; Python has no build step.

| Host | Tool | Startup build (ms) | Suite build (ms) |
|---|---|---:|---:|
| Linux | Yom | 55.67 | 98.32 |
| Linux | C | 78.63 | 354.97 |
| Linux | Rust | 284.45 | 723.65 |
| Linux | Go | 222.83 | 463.58 |
| Windows | Yom | 93.12 | 122.65 |
| Windows | C | 102.63 | 236.59 |
| Windows | Rust | 168.31 | 452.08 |
| Windows | Go | 150.28 | 158.14 |

### Unavailable metrics

Both raw reports preserve the runner's explicit unavailable list:

- `peak_memory` — portable stdlib runner does not measure child peak memory.
- `allocations` — portable stdlib runner does not count child allocations.
- `artifact_size` — manifest does not name a build artifact path to size.
- `cpu_time` — runner reports whole-process monotonic elapsed time only.

These are not estimated or inferred.

## Interpretation limits

- **No like-for-like ranking or compiler-cost attribution.** Yom's native
  checks and contracts stay enabled; C/Rust are optimized, Go uses its default
  build, Python uses CPython, and the suites differ in arithmetic, string,
  cleanup and Result representations as documented in
  [workloads/README.md](../workloads/README.md). Startup, I/O, checking,
  representation and codegen all vary together.
- **Whole-process timing only.** No function-level timings or subtracted
  startup; do not treat a difference between two cells as a function or contract
  timing.
- **Runner noise.** Linux rbuild had large spreads and a 4-CPU/6-GiB cgroup
  limit; Windows used a shared hosted runner. Repeat before attributing any
  change to a compiler revision, and never pool or rank results across hosts.
- **Revision specificity.** Measurements are for the source revision and
  toolchains above. The raw reports are the preserved evidence; rerun the
  commands to reproduce rather than editing samples.
