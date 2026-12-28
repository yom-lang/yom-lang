# Core Library 01

**Updated owner direction:** All [21 standard modules](../../docs/STDLIB.md#required-for-core-v01)
are mandatory for Core v0.1. Deliver useful subsets as early as possible.
The original seven-program audit below is historical evidence; its deferrals
do not remove modules from the release scope.

## Early delivery plan

The owner approved early bundled imports before P3.08. General imports
still require P4 approval and P5.08 before P5.09, then P5.10.

1. **[P3.26: bundled standard imports](../phase-03/P3.26.json).** After P3.07 and P3.25,
   resolve `import std.math` against a versioned bundled source list. Reuse
   normal Yom checking, `pub` visibility, contracts and qualified calls.
   Verify a public call, hidden helper rejection, missing module, duplicate
   import, deterministic resolution independent of the current directory,
   and interpreter/native agreement. Keep general project imports, dependency
   graphs and package discovery in P5.09–10. Those tasks must extend the
   same resolver and loader. No per-module parser or compiler special cases.
2. **First independent library work:** use integer `std.math` and scalar
   `std.testing` helpers to exercise this path without waiting for generics
   or OS access. Prepare `std.string` and `std.bytes` fixtures in parallel;
   identify the smallest checked byte/text primitives they require.
   Plan string utilities, conversions and basic math alongside the P3.23
   interactive examples. Pure helpers can be developed as single-file
   examples before imports land. Keep fallible parsing behind `Result`
   and reuse P3.23 rather than creating another parsing implementation.
3. **Keep the safety sequence moving:** P3.08 → P3.09 → P3.10, then P3.23
   with P3.22. Expose `std.option`, `std.result`, `std.io` and `std.convert`
   as their language and runtime prerequisites land. Start `std.fmt`,
   `std.decimal` and `std.random` with concrete types where practical.
4. **As prerequisites land:** use P4.14–16 for `std.collections` and
   generic `std.sort`. Map P5.11–16 to `std.fs`, `std.path`, `std.env`,
   `std.process`, `std.json` and `std.time`. Start `std.log` with output
   support and `std.csv` with text and record storage; neither needs to wait
   for networking. Separate pure parsing from filesystem access.

Use separate reviewed work orders for module implementations. Parallelize
only independent file sets with agreed interfaces. P3.26 includes the
first `std.math` calls as loader conformance examples. Later modules need
their own work orders.

The [Phase 3 baseline](../benchmarks.md) uses an external monotonic clock.
For a future in-program timer example, scope `std.time` around elapsed
durations, checked unit conversions and duration arithmetic in Yom, with
narrow native clock reads. Keep monotonic instants separate from wall-clock
timestamps: a system clock adjustment must not change elapsed time. Test
with a controlled clock, including equal readings, wall-clock rollback and
overflow. Calendar arithmetic, formatting and time zones need separate
use cases and API review.

## Original application audit

Milestone 2 planning deliverable from `docs/WORKING_PLAN.md`. It derives the
smallest useful standard-library scope from the seven programs in
`examples/core/`. This is a scope proposal, not an API freeze or implementation.
`docs/STDLIB.md` still requires conformance fixtures and exact signatures for
each module before it ships.

## Evidence from the seven programs

`examples/core/README.md` records the actual friction encountered:

1. `print` takes one value. Without string interpolation or integer-to-string
   conversion, labels and values must be printed on separate lines.
2. There is no stdin input, OS-argument reading or text-to-number parsing.
3. There is no `Result` or `Option`. Handled errors use guards, `bool` and the
   `-1` index sentinel; contracts abort instead of carrying recoverable errors.
4. Fixed arrays have no length operation. Counts are repeated as literals in
   types and loop bounds.
5. Money and tax calculations use integer cents and basis points. Integer
   division truncates silently.
6. No file, path, time, JSON or date support was needed because every program
   uses fixed inputs.

## Minimum useful additions

| Operation (candidate API) | Programs that need it | Intended call | Failure behavior |
|---|---|---|---|
| `to_string(value: int) -> string` | All seven, most visibly `shopping_cart`, `bank_account`, `loan_repayment` | `print("Total (cents): " + to_string(total))` | Cannot fail for `int`; always returns a decimal string, including for negative values. |
| `read_line() -> Result<string, ...>` | Future interactive versions of `calculator`, `inventory_tracker`, `shopping_cart`; no current fixed-input program reads stdin | `let text = read_line()` | EOF and I/O errors are recoverable errors. A line read should not pretend to be an empty successful line. Exact `Result` type waits for P3.09. |
| `parse_int(text: string) -> Result<int, ...>` | Interactive `calculator`, `student_grades`, `shopping_cart`, `loan_repayment` | `let amount = parse_int(text)` | Empty text, trailing garbage, sign-only text and overflow are errors, not silent `0`. Exact error payload waits for P3.09. |
| Array length for fixed arrays, for example `len(values) -> int` | `sorting_searching`, `student_grades`, `inventory_tracker`, `shopping_cart` | `while index < len(values):` | Cannot fail for a fixed-size array; the size is known from its type. Whether this is a builtin or a language expression is an open design choice requiring owner approval. |

These four operations are enough to remove the most visible fixed-input
workarounds without introducing a large collection or formatting framework.

## Deferred by the original seven-program audit

| Candidate | Reason not in the minimum set now | Revisit when |
|---|---|---|
| Files and paths | No app in this set reads or writes a file | Milestone 4 file processor/configuration examples |
| Command-line arguments | All seven apps use fixed inputs | A CLI example needs user-supplied values |
| Time and date | Loan calculation prints totals only and has no schedule | A dated schedule or timer example requires it |
| JSON | No app exchanges structured text | Configuration reader in Milestone 4 |
| Growable lists and maps | Fixed arrays suffice for the learning examples; generic collections need later type work | A real app needs to add/remove records dynamically |
| Floating-point formatting and rounding helpers | Money examples deliberately use integer cents and basis points | A float-based calculation or formatted money display is requested |
| Network, HTTP and async APIs | Phase 6 and later; not part of the core fixed-input programs | After concurrency is implemented |
| Custom error enums and `Option`/`Result` constructors | Depends on Phase 3 language features | P3.08-P3.10 |

## Design constraints

- Standard-library logic should be written in Yom where practical, with a
  narrow native interface for low-level operations.
- Fallible operations must use the language's recoverable error model when it
  exists. They must not use contract failures for ordinary user input.
- Printing and conversion must preserve diagnosed failure reasons and must not
  replace invalid input with a plausible default silently.
- Keep `print` and existing builtins compatible. Current programs must continue
  to compile and produce the same output.
- No new library API is implemented by this planning deliverable.
