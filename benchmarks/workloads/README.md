# P3.35 cross-language workload contract

## GitHub Actions

The [native benchmark workflow](../../.github/workflows/benchmarks.yml) runs on
pull requests touching this suite, the runner or the workflow. Both jobs use
the same PR head revision and require all five languages. Windows uses MSVC.
After the workflow reaches the default branch, use **Actions → Native
benchmark tests → Run workflow**. A Yom build failure fails
the job; it never switches to peer-only mode.

Each job tests the runner, checks both input sizes and the input grammar,
then measures the suite. Open the job summary for medians and spreads or
download its `benchmarks-<host>-<scope>-<attempt>` artifact for manifests,
raw samples and summary JSON. Compare languages within a host, not across
independent hosted VMs. These exploratory runs do not gate releases.

## Programs

Run from the repository root. Each language directory (`yom`, `c`,
`rust`, `go`, `python`) contains `suite` and `startup` sources with
the usual extension. Startup exits successfully with no I/O. The
suite reads the two input lines below, computes one workload and
prints one signed decimal answer and LF. Use signed 64-bit integers
(Python `int` excepted; see the safety notes), fixed-size arrays,
zero-based indices, no fast-math, no memoization and no precomputed
results. The numbered definitions below fix the common algorithm;
the matrix and safety notes record every intentional
per-language implementation difference.

## Uniform input grammar

Within the line-length domain noted below, all five suites accept
exactly the same input bytes and reject everything else:

```text
input      := line terminator line [terminator]
line       := ["+"] digit+
digit      := "0" .. "9"
terminator := LF | CRLF
digit+ value must be in 1 .. 9223372036854775807 (positive int64)
line 1 value must additionally be a workload ID in 1..8
```

Leading zeros are allowed, so `+001` is the token `1`. The first
terminator is required: EOF after the first line, or a missing
separator such as `1 2`, is invalid. The second line may end at EOF
with no terminator, or with LF/CRLF followed immediately by EOF. No
bytes may follow the second line: an extra line, an extra blank
line, a trailing space or any other trailing byte is invalid. No
sign other than a single leading `+` is allowed (so `-1`, `++1`,
`+-1`, a lone `+` and `-0` are all invalid), nor are spaces, tabs,
underscores, radix prefixes or any other non-digit. Zero tokens
(`0`, `+0`, `000`) are invalid because values must be positive, and
tokens above `9223372036854775807` are invalid overflow.

On invalid input every suite exits nonzero and prints nothing to
stdout; Go and Python may write a diagnostic to stderr, the others
are silent. The C, Rust, Go and Python suites implement this
grammar as the same byte-at-a-time parser (optional `+`, digits
with a pre-multiplication overflow check, LF or CRLF terminator, EOF
only for the final line, then end-of-input). Yom composes the
standard library instead: `io.read_line` removes LF and at most one
preceding CR and returns a final unterminated line at EOF,
`convert.parse_int` accepts an optional single `+`/`-` sign and
rejects non-digits and overflow, the workload/count range check in
`main` rejects zero and negative values that `parse_int` would
otherwise return, and a third `read_line` after the two lines must
return `Err(InputError.EndOfInput)` — any third line (including an
empty one) or any other read error is rejected as trailing input.

One deliberate boundary to that uniformity: `std.io.read_line`
rejects a line payload over 65,536 bytes as `LineTooLong`. A token
longer than that could only be grammar-valid with enough leading
zeros, and Yom would reject it while the other suites accept it.
Such over-long lines are therefore outside the uniform comparison
domain. Every pinned manifest input and every `verify_inputs.py`
case keeps each line at or below 65,536 bytes. (A many-digit overflow
token such as 70,000 nines is still rejected by all five suites,
by length in Yom and by numeric overflow elsewhere.)

`verify_inputs.py` checks this grammar end-to-end (see
"Verifying the input grammar" below); no timing conclusion comes
from verification.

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
against an independent oracle (`prepare.py`).

## Per-language matrix by workload

The algorithm definitions above are shared. The cells record how
each suite implements that workload: representation, where its
arithmetic is checked, and the cleanup/outcome/string mechanism it
uses. "Checked" in a cell means overflow is detected (see the
safety notes for what detection does in each language); "plain"
means the operation is unchecked.

| ID | Yom | C | Rust | Go | Python |
|---|---|---|---|---|---|
| 1 Fibonacci | Recursion; compiler-checked `+`; `requires n >= 0` / `ensures result >= 0` on every call | Recursion through `bool`/out-parameters; explicit `add_checked` | Recursion returning `Option`; `checked_add` | Recursion; plain wrapping `int64` `+` | Recursion; plain unbounded `int` `+` |
| 2 Sieve | Fresh `[int; 64]` per iteration; compiler-checked accumulation | Fresh `int64_t[64]`; `add_checked` total | Fresh `[i64; 64]`; `checked_add` total, plain bounded local ops | Fresh `[64]int64`; plain `answer++` | Fresh `[0] * 64` list; plain unbounded `+= 1` |
| 3 Matrix | Direct `(i+j)%17`, `(i+2*j)%13` fills; checked accumulation | Modulo-first fills (`i%17`, `i%13`); checked sum/total, plain bounded product | Modulo-first fills; checked sum/total, plain bounded product/index ops | Direct fills; plain accumulation | Direct fills; plain unbounded accumulation |
| 4 Sort | Direct `(i+17*j)%31` fill; manual temp swap; checked accumulation | Modulo-first fill (`i%31`); temp swap; checked total | Modulo-first fill; `slice::swap`; checked total | Direct fill; tuple swap; plain total | Direct fill; tuple swap; plain unbounded total |
| 5 Strings | Owned `string` values, `text = text + "-yom"`; `string_len` | `malloc` fresh NUL-terminated buffer per append, `free` old; `strlen` | `String`, `text = text + "-yom"` (consuming append); byte `len`, checked conversion/total | Immutable `string`, `s = s + "-yom"`; byte `len`, plain total | Immutable `str`, `s = s + "-yom"`; explicit UTF-8 byte length, plain total |
| 6 Transfers | `Account` structs, `mut` parameters; `requires`/`ensures` contracts, in-place checked mutation | `int64_t` pointers, `bool` result; explicit pre-checks incl. receiver-overflow guard, in-place mutation, post-delta check against saved balances | `&mut i64`, `bool` result; checked expected balances computed before assignment | By-value parameters returning new balances; fail-fast checks, plain arithmetic, delta checks recompute the same expressions | By-value tuple return; fail-fast checks, plain unbounded arithmetic, delta checks recompute the same expressions |
| 7 Cleanup | Scoped `with` on a `resource` with `id > 0` invariant; compiler invokes `close` at block exit, clearing `id` | Stack struct; explicit `ticket_close` called once after reading the value | Inner scope; `Drop` calls `close` at scope end; `Option` construction check | Per-ticket function with `defer t.close()`, heap `*ticket` with extra `closed` flag; fail-fast construction/double-close | Context manager (`__exit__` closes), `closed` flag; fail-fast construction/double-close |
| 8 Result | `Result[int, InnerError]`; `?` propagates, caller `match`es; checked `+1` | `struct Result { tag, value }`; manual tag propagation; checked wrapper `+1` and total | `Result[i64, PropagationError]`; `?` propagates, caller `match`es; plain bounded `+1`, checked total | `(int64, error)` pair with sentinel error/`nil`; explicit `err != nil` propagation; plain `+1`/total | `Outcome = tuple[bool, int]` tagged tuple; explicit tag propagation; plain unbounded `+1`/total |

Workload-specific notes behind the matrix:

- **1 Fibonacci.** No memoization anywhere. The only divergences
  are the arithmetic and failure rows in the safety notes: for
  N=32 every intermediate fits comfortably in `int64`.
- **2 Sieve.** Marking and counting loops are identical in
  structure; only the 64-element array representation and the
  accumulation check differ (matrix row 2).
- **3 Matrix.** C and Rust reduce `i` modulo 17/13 before filling;
  for positive `i` that is exactly `(i+j)%17` / `(i+2*j)%13` and
  avoids overflow in `i+j` / `i+2*j` near `int64` limits. Yom, Go
  and Python compute the direct expressions. Loop order, depth and
  the added element `C[i%16]` are the same everywhere.
- **4 Sort.** C/Rust likewise reduce `i` modulo 31 first; sorting
  is always 15 full passes with no early exit.
- **5 Strings.** Every suite creates a new logical string on each
  of the eight concatenations and neither pre-sizes nor uses a
  builder in source. Physical representation still differs: C
  allocates an exact new buffer and frees the old one; Rust's
  consuming `String` append may reuse/grow the existing allocation;
  Go and Python strings are immutable values (CPython may reuse
  storage internally when the old value has no other references,
  which is unobservable in value or length). All texts are ASCII,
  so byte length (what the contract sums) equals character count.
- **6 Transfers.** Direction, amounts and the sampled sum are
  identical. The checks are not: Yom contracts trap before/after
  mutation; C checks coverage and receiver-overflow before
  mutating, then verifies both balances against the saved originals
  after mutating and fails the workload (`return 1`, no answer) on
  any mismatch; Rust computes both expected balances with
  `checked_sub`/`checked_add` before assigning them, so an overflow
  fails before any mutation; Go and Python compute the new
  balances from their (copied) parameters and then compare each
  against the same recomputed expression, which detects an
  inconsistent payload only in the sense that their own arithmetic
  is deterministic — it is not an independent overflow check.
  Balances stay near 1000 in the pinned runs either way.
- **7 Cleanup.** The ticket is a mock holding no OS resource; its
  only state is `id` (plus Go/Python's extra `closed` flag, which
  has no counterpart elsewhere). Close happens once before the
  next iteration in all five, but at slightly different points
  relative to the accumulation — after `answer += value` inside
  the block (Yom, Python), before the addition (C explicit call,
  Rust `Drop` at the end of the value scope, Go `defer` in the
  per-ticket function returning the value to its caller). Nothing
  observable distinguishes these: the value is a copied `int64`
  and no other state is shared. Optimizers may eliminate this
  unobservable cleanup (C/Rust dead stores, Go deferred call on a
  mock, and similar); the summed answers do not depend on it.
  Construction checks also fail differently (safety notes).
- **8 Result.** The error payload is a unit value everywhere: an
  `InnerError`/`PropagationError` variant (Yom/Rust), a sentinel
  `error` (Go), the `False` tag with placeholder `0` value
  (Python), or the `RESULT_ERROR` tag with `value = 0` (C). The
  wrapper's `+1` cannot overflow given the inner contract
  (`i%101` plus 1), so its checked/plain/unbounded difference
  (matrix row 8) is unreachable, not semantic, in-domain.

## Safety equivalence notes

Input-token overflow is handled uniformly (grammar above). The
notes below concern computation after a valid token pair, and
where a suite's checks live.

| Aspect | Yom | C | Rust | Go | Python |
|---|---|---|---|---|---|
| Computation overflow | Compiler-checked signed arithmetic traps; no answer is printed because printing happens only after the workload returns | Explicit `add_checked` (and manual transfer guards) on Fibonacci's add, every workload total, matrix inner sums and cleanup `i+1` (failure exits 1 with no stdout), and the result wrapper's `+1` (overflow there is mapped to the error tag rather than failing the workload; unreachable in-domain because the inner value is at most 100). Remaining plain ops act on loop-bounded values (indices, `p*p` under its loop guard, products of filled matrix entries ≤ 16·12) where overflow is unreachable | `checked_add`/`checked_sub` on Fibonacci, every workload total, matrix inner sums, transfer expected balances, cleanup `i+1`, and the string-length conversion; failure returns `None`/`false` → exit failure with no stdout. Other plain ops are bounded the same way (the wrapper's `+1` is ≤ 101); overflow checks are off in this `-O` build, so a plain op would wrap rather than trap if its bound reasoning failed | All `int64` arithmetic is plain and wraps modulo 2^64 (e.g. Fibonacci sums, totals, `i+1`, direct fills); semantic checks (positive amount, coverage, ticket id, error tag) are not overflow checks and the transfer delta checks cannot detect overflow | All arithmetic is arbitrary-precision `int`: it never wraps or traps on overflow, and results above `int64` range are exact but different from every fixed-width suite |
| Precondition / construction failure | Contracts (`requires`/`ensures`, ticket invariant) trap/abort | Function returns `false` → workload fails → exit 1, no stdout | Returns `None`/`false` → `ExitCode::FAILURE`, no stdout | `fail()` writes stderr and exits 1 immediately | `fail()` writes stderr and `SystemExit(1)` immediately |
| Array indexing | Bounds-checked fixed arrays | Unchecked C arrays; indices are loop-bounded by construction | Indexing panics on out-of-bounds (unreachable in-domain) | Indexing panics on out-of-bounds (unreachable in-domain) | `IndexError` exception (unreachable in-domain) |

Equivalence of answers is claimed only for the pinned small and
measured inputs (and the small `verify_inputs.py` positives), where
every intermediate and result fits in signed 64 bits. Computation
overflow outside those inputs is **unsupported** — the suites are
not required to agree there, and in fact diverge: Fibonacci at
N ≥ 93 exceeds `int64` (Yom traps, C/Rust report failure with no
answer, Go wraps to a wrong signed value, Python returns the exact
big integer); sufficiently large N overflows the accumulated sums
the same way; Go's direct `(i+j)%17`-style fills wrap for `i` near
`int64` limits while C/Rust's modulo-first fills stay exact and
Yom's checked fills trap. Do not cite any suite's behaviour in that
region as equivalent, and do not use overflow inputs as performance
cases.

## Verifying the input grammar

`verify_inputs.py` is a portable Python 3.11 subprocess matrix.
It does not build anything: the compiled suites must already exist
at `target/benchmarks/{tool}-suite[.exe]` (the location the runner
builds to). It runs each suite with the repository root as working
directory, the Python suite via `sys.executable -B
benchmarks/workloads/python/suite.py`. Positive cases cover every
workload ID and the LF, CRLF, no-final-terminator, `+`-sign and
leading-zero forms, and must exit 0 with exactly the expected
answer. Negative cases cover empty and missing lines, missing
separators, extra lines and trailing bytes (including extra blank
lines), CR misuse (bare CR at EOF, CR not before LF, doubled CR),
forbidden signs, zero tokens, unsupported workload IDs, non-digits
and spaces, and overflow tokens; every one must exit nonzero with
empty stdout.

```text
python -B benchmarks/workloads/verify_inputs.py
python -B benchmarks/workloads/verify_inputs.py --without-yom
```

`--without-yom` is an explicit opt-out for temporary peer-only
coverage on hosts with no native Yom suite yet (native Windows
before P3.21): it skips only Yom and still checks C, Rust, Go and
Python. The default checks all five suites and fails if any built
suite is missing.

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
contract overhead.

**Toolchain comparability warning.** Alpha 1 explicitly sets Cranelift
`opt_level=speed` with contracts and checked arithmetic enabled. Reports
marked `fresh enum transfers` also include P3.39. Cargo
`--release` optimizes the compiler itself. Earlier exploratory reports
used unoptimized Cranelift output; check each report's flags before
comparing revisions. C is built optimized (`-O2` or MSVC `/O2`), Rust
optimized (`-O`), Go with its default build, and Python runs under
the standard CPython interpreter. The optimization levels are
therefore not like-for-like, and no timing difference in this
protocol may be ranked as a language ranking or attributed to the
algorithms, to contracts, or to any single language feature:
code-generation optimization, runtime/startup cost, and the
representation differences documented above (checked vs plain
arithmetic, string allocation, cleanup and result representations)
all vary together. Whole-process numbers only.

**Linux Result allocation regression.** From the repository root run
`rbuild cargo build --release --locked -p yom-cli` then
`rbuild python3 -B benchmarks/workloads/count_allocs.py`. This separate
diagnostic wraps runtime calls at link time. It compares case 8 with a
scalar Fibonacci control to exclude shared input handling. Each iteration
constructs two Results, plus one nested error on multiples of five starting
at zero. The check expects no additional allocations inside clone calls.
These counts are specific to this workload and representation, not timings.

**The recorded early run predates the parser corrections.**
`linux-early.md` / `linux-early.json` were recorded at
`cf48c38...` with the pre-correction parsers: C/Rust rejected
`+`-signs and CRLF that the grammar above accepts, Go/Python
accepted a bare CR at EOF, and Yom ignored trailing bytes after
the second line. The pinned manifest inputs were canonical
LF-terminated tokens, so the recorded answers exercised only the
always-valid path; the early data is no evidence for the corrected
grammar enforcement. Re-run verification (including
`verify_inputs.py`) and the timing run after the corrections
before treating any number here as a current baseline; the raw
early report itself is left unchanged as a historical record.
