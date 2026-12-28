# P3.35 Linux workload contract

Run from the repository root. Each language directory (`yom`, `c`, `rust`,
`go`, `python`) contains `suite` and `startup` sources with the usual
extension. Startup exits successfully with no I/O. The suite reads two
positive decimal integers on separate LF lines: workload number and N.
Print one decimal answer and LF. On malformed or unsupported input fail
without printing a valid answer. Inputs below are the comparison domain.
Use signed 64-bit integers (Python int), fixed-size arrays, zero-based
indices, no fast-math, no memoization, no precomputed results. Use explicit
checks equivalent to the stated contracts in all languages.

| ID | Workload | Small N | Measured N |
|---|---|---:|---:|
| 1 | Recursive Fibonacci | 10 | 32 |
| 2 | Prime sieve | 2 | 20000 |
| 3 | Matrix multiplication | 2 | 10000 |
| 4 | Bubble sort | 2 | 30000 |
| 5 | String building | 2 | 30000 |
| 6 | Bank transfers | 2 | 100000 |
| 7 | Resource cleanup | 2 | 100000 |
| 8 | Result propagation | 2 | 100000 |

1. Recursive `fib(n)` returns n for n < 2 else fib(n-1) + fib(n-2).
2. For each i in 0..N exclusive, use a fresh zeroed 64-integer array.
   Sieve through `limit = 48 + i % 16` inclusive. For p from 2 while
   p*p <= limit, if unmarked mark p*p, p*p+p, ... through limit as 1.
   Add the count of unmarked integers from 2 through limit to the answer.
3. Each iteration i in 0..N exclusive, fill two flat 4x4 integer arrays
   A[j]=(i+j)%17, B[j]=(i+2*j)%13. Multiply into a fresh C using ordinary
   row, column, k loops. Add C[i%16] to the answer.
4. For i in 0..N exclusive, fill 16 entries a[j]=(i+17*j)%31. Perform
   15 full passes, each comparing adjacent pairs j=0..14 left to right
   and swapping if out of order. Add sorted a[i%16] to the answer.
5. For i in 0..N exclusive begin with the decimal text of i, concatenate
   `-yom` eight times (new logical string each time). Add final byte length
   to the answer. Use native string operations, no pre-sizing or builders.
6. Start two accounts at 1000 each. For i in 0..N exclusive send i%7+1
   from first to second on even i, reverse on odd. Check amount positive
   and covered before mutation and both exact balance deltas afterward.
   Add first account's new balance to the answer after each transfer.
7. For i in 0..N exclusive create a mock ticket with id=i+1, check id>0
   at construction, call a function returning id%97, then close once
   before next iteration. Close clears id to 0. Sum the returned values.
   Use Yom resource/close, Rust Drop, Python context manager, Go deferred
   close in a per-ticket function and C explicit cleanup. Document that
   optimizers may eliminate unobservable cleanup; no real OS resources.
8. For i in 0..N exclusive call a wrapper propagating an inner operation's
   error if i%5==0; otherwise inner returns i%101 and wrapper adds 1.
   Caller adds 3 on error or wrapper value on success. Use explicit tagged
   outcomes, Yom and Rust `?`, Go value/error pair, no exceptions.

Answers are fixed by these sums (initially zero). Verify both sizes
against an independent oracle. No timing conclusions from verification.

## Early Linux run

From the repository root, use `rbuild cargo build --release --locked -p yom-cli`,
then `rbuild python3 -B benchmarks/workloads/prepare.py`. For the remaining
commands use `rbuild --no-sync` so the generated manifests stay on the builder:

```text
python3 -B benchmarks/runner/run.py --verify --manifest benchmarks/workloads/small.json
python3 -B benchmarks/runner/run.py --verify
python3 -B benchmarks/runner/run.py --baseline --revision <full-git-sha> --output benchmarks/workloads/linux-early.json
python3 -B benchmarks/runner/run.py --summarize benchmarks/workloads/linux-early.json
```

Each language has a separate startup control and a single suite executable.
The first suite entry owns its build command. Use 2 warmups, 11 measured
processes per case and shuffle seed 20261228. Report whole-process times
including startup and input/output. No subtraction or claims of isolated
contract overhead. Yom uses the release-built compiler and its default native
code generation, including checked arithmetic and contracts. C and Rust use
optimized builds, Go default compilation, Python the standard interpreter.
