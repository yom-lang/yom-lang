# Early Linux comparison — 2026-12-28

Source `cf48c387de688ab1522f8b86ba1ac706c1f6cecc`. [Raw samples](linux-early.json)
and [workload definitions and commands](README.md). This is an exploratory
single-host run, not the P3.36 dual-host baseline.

**Read before the table: no like-for-like ranking or attribution is
supported by this data.** The Yom compiler was built in release mode, but
the code it generates is **UNOPTIMIZED**: Cranelift runs with its default
settings builder and `opt_level` unset (the Cranelift default), while C
(`-O2`) and Rust (`-O`) were built optimized. Optimization level, runtime
startup, and the per-language arithmetic/cleanup/result/string
representations all vary together, so differences below cannot be ranked
as language performance or attributed to the shared algorithms or to
contracts. This run also **predates the uniform-input-grammar parser
corrections** (optional `+`, CRLF acceptance in C/Rust, bare-CR rejection
in Go/Python, and Yom's trailing-input EOF check; see
[README.md](README.md)): the pinned inputs here were canonical
LF-terminated tokens, so the samples exercised only the always-valid
path and are no evidence for current grammar enforcement. Verification
and timings must be re-run after those corrections before any current
baseline is cited. The raw report is unchanged historical data.

Median milliseconds from process launch through output collection, including
startup, parsing, computation and printing. Lower is faster. Each cell has
11 timed processes after two warmups. No startup time was subtracted.

| Case | Yom | C | Rust | Go | Python |
|---|---:|---:|---:|---:|---:|
| Startup only | 2.28 | 3.86 | 3.38 | 11.78 | 26.98 |
| Fibonacci(32) | 119.14 | 28.62 | 26.87 | 41.53 | 695.79 |
| Sieve | 26.54 | 7.00 | 11.26 | 16.93 | 141.27 |
| Matrix | 18.68 | 7.22 | 6.35 | 14.10 | 172.34 |
| Sort | 72.14 | 27.43 | 16.50 | 24.10 | 650.12 |
| Strings | 35.91 | 14.03 | 8.84 | 66.20 | 65.77 |
| Transfers | 10.70 | 2.73 | 4.88 | 9.55 | 64.61 |
| Cleanup | 9.39 | 6.13 | 4.49 | 12.18 | 118.69 |
| Result propagation | 48.18 | 4.31 | 5.14 | 9.80 | 63.29 |

The host was noisy. For example, the max-minus-min spread was 296.90 ms
for Yom sieve and 104.53 ms for Go startup. Some suite medians were below
the corresponding separate startup control. Small differences cannot be
attributed to the algorithm. Confirm on a quieter host with longer batches
before optimizing. The raw JSON gives min, max, spread and each sample.

Yom 0.1.0's release-built compiler generates **UNOPTIMIZED** native code:
Cranelift's default settings with `opt_level` unset, runtime contracts
included (for example pre/post checks on each Fibonacci call). That is
not optimized release code generation. By contrast GCC 12.2.0 used
`-O2` and Rust 1.100.1 `-O` (both optimized), Go 1.27.5 used its default
build, and CPython 3.11.2 ran with `-B` under the standard interpreter.
These programs share algorithms and answers, not identical machine
instructions, optimization levels, or dynamic checks, so the table
supports no like-for-like ranking and no attribution of a difference
to a language, an algorithm, or contract overhead. Checked vs plain
arithmetic still varies by suite (C/Rust explicitly check the Fibonacci
addition and the workload totals; Yom's compiler checks arithmetic;
Python uses arbitrary-precision integers and Go fixed-width wrapping
arithmetic), as do transfer checks (Yom contracts vs explicit checks
elsewhere), string allocation/reuse, tagged-result representations
(Yom/Rust `Result`, C tag struct, Go value/error pair, Python tagged
`Outcome` tuple), and mock cleanup, which may be optimized away. No
isolated estimate of contract cost is implied. Finally, these samples
predate the parser corrections described at the top of this note, so
they must not be cited as evidence about the current suites' input
grammar.

Remote Linux x86-64 kernel 6.8.0-151-generic, virtualized AMD EPYC Processor
(with IBPB), CPU quota 4, memory limit 6 GiB. The raw report's CPU `1` is
the numeric model field, not a product name. `/proc/cpuinfo` and cgroup
limits were captured separately in rbuild `20261228T140453Z-128deb4844cf`.
The physical CPU SKU is unknown.

Linux rbuild: compiler `20261228T135428Z-073dbd6b8278`, inputs
`20261228T140205Z-90e0fe66d888`, small `20261228T140213Z-443c584a389a`,
measured-size verification `20261228T140248Z-3780cec1aa07`, timing
`20261228T140321Z-fc465584a854`, summary `20261228T140432Z-3947b0e7e899`.
