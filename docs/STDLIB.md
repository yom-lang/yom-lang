# Stdlib

[std.env](stdlib/env.md) provides command-line arguments and environment lookup. [std.fs](stdlib/fs.md) provides bounded UTF-8 text-file reads and writes. [std.json](stdlib/json.md) provides owned parsed JSON values alongside its scalar serialization helpers.

[ADR-029](ADR-029.md) specifies the OS foundation and [ADR-030](ADR-030.md)
the JSON value representation. `std.path` remains lexical.
[std.process](stdlib/process.md) runs an absolute executable with explicit arguments.

## Required for Core v0.1

The owner requires **all 21 modules** at the earliest feasible point.
The order below describes opportunities for delivery, not optional tiers.
The first capabilities and fixtures are proposals; exact signatures and
error types require a reviewed work order before implementation.

| Module | First useful capability | Application or acceptance example |
|---|---|---|
| `std.math` | Integer min, max, clamp | Grade limits, including boundary values |
| `std.testing` | Assertion helpers over native tests | Check equal and unequal values with useful failure locations |
| `std.string` | UTF-8 text search and trimming | Trim an inventory name without corrupting multibyte text |
| `std.bytes` | Checked byte operations and explicit UTF-8 decoding | Distinguish valid text from invalid input bytes |
| `std.option` | Presence checks and fallback values | Search returning no index versus index zero |
| `std.result` | Inspect success and error outcomes | Preserve an owned error through a normal return |
| `std.io` | Console output and line input | Distinguish empty line, EOF and I/O failure |
| `std.convert` | Decimal integer parsing and conversion | Reject overflow, sign-only input and trailing garbage |
| `std.fmt` | Text padding and numeric formatting | Align positive and negative invoice amounts |
| `std.decimal` | Checked decimal arithmetic and explicit rounding | Loan payment rounding ties and overflow |
| `std.random` | Seeded, bounded sampling | Reproducible simulations and invalid-range handling |
| `std.sort` | Ordering and searching | Duplicate values and empty input |
| `std.collections` | Byte-set helpers; language-level `List`/`Map`/`Set` are compiler-known (ADR-040) | Add, replace and remove inventory records without leaks |
| `std.path` | Join and inspect path components | Native Linux and Windows roots and separators |
| `std.fs` | Read and write files with scoped cleanup | Missing file, invalid text and normal early return |
| `std.env` | Arguments and environment lookup | Distinguish an unset variable from an empty one |
| `std.time` | Durations, monotonic elapsed time and timestamps | Measure elapsed time using a controlled clock |
| `std.process` | Run a child with explicit arguments and capture status | Distinguish launch failure from nonzero exit |
| `std.log` | Leveled diagnostics to a selected output | Preserve application stdout and report write failures |
| `std.csv` | Parse and write records | Round-trip quoted commas, quotes and embedded newlines |
| `std.json` | Parse and serialize configuration | Round-trip nested values and diagnose malformed input |

Each module needs a real importable implementation, a documented example,
positive and negative conformance fixtures, applicable interpreter/native
checks, and independent acceptance. A compiler builtin or empty module
does not by itself satisfy the release requirement. Reuse language-level
`Option`, `Result`, `test` and `assert`; avoid duplicate type identities
or a second test runner. See the [early delivery plan](../planning/milestone-2/LIBRARY-01.md#early-delivery-plan).

## Pre-release catalog (P3.40, accepted at `ea2b833`)

Use `import std.NAME` and call `NAME.function(...)`. All 21 modules
below are embedded in the compiler. The links document the current
subsets, not completion of the entire Core target.

| Area | Modules |
|---|---|
| Text and data | [string](stdlib/string.md), [bytes](stdlib/bytes.md), [convert](stdlib/convert.md), [fmt](stdlib/fmt.md), [csv](stdlib/csv.md), [json](stdlib/json.md) |
| Computation | [math](stdlib/math.md), [decimal](stdlib/decimal.md), [random](stdlib/random.md), [time](stdlib/time.md) |
| Outcomes and tests | [option](stdlib/option.md), [result](stdlib/result.md), [testing](stdlib/testing.md) |
| Byte collections | [collections](stdlib/collections.md), [sort](stdlib/sort.md) |
| Streams, paths and arguments | [io](stdlib/io.md), [log](stdlib/log.md), [path](stdlib/path.md), [env](stdlib/env.md), [fs](stdlib/fs.md), [process](stdlib/process.md) |

Before, a space-padded score failed strict integer parsing:
`let n = convert.parse_int(text)?`. Now choose trimming explicitly:

```yom
import std.io
import std.string
import std.convert
import std.math

fn read_score() -> Result[int, InputError]:
    let line = io.read_line()?
    let n = convert.parse_int(string.trim(line))?
    return Result.Ok(math.clamp(n, 0, 100))
```

This reuses the ordinary qualified call and propagation rules. `trim`
is ASCII-only. Search offsets are UTF-8 bytes. See the [runnable
fixture](../fixtures/phase-3/library/score.yom).

`std.env`, `std.fs` and `std.json` now expose the reviewed operations and
typed failures, including owned JSON values. `std.process` borrows an
argument list and separates launch failure from child exit status.
General lists/maps, list-based split and join, arbitrary record sorting and
generic outcome helpers need richer exported types or collection storage.

## Early bundled slice (P3.26, ADR-015)

The first importable module is `std.math`, delivered ahead of its
Phase 5 schedule by owner decision. It is bundled Yom source
(`stdlib/std/math.yom`, included in the compiler binary), not a
compiler intrinsic: `pub fn min(a: int, b: int) -> int` and
`pub fn max(a: int, b: int) -> int` are implemented in Yom by
comparison only (never subtraction), so equal arguments and both
`int` extremes behave correctly, and a private `less` helper is
exercised inside the module without becoming an export. Usage is one
rule — import the module, then call through its final path segment:

```yom
import std.math

fn main():
    print(math.min(7, 3))
    print(math.max(-4, -2))
```

Selection is an explicit, versioned catalog inside the compiler:
there is no current-directory, environment, network or package
fallback, and a `std/math.yom` in the working directory is ignored.
Only direct `import std.NAME` declarations resolve in this slice, and
bundled sources may contain only top-level functions (no transitive
imports, declared nominal types or tests); signatures use primitives
and reviewed concrete `Option` and `Result` shapes (ADR-027).
Unsupported shapes, unknown modules and missing or
private exports are errors (`E2024`), never silent successes.

## Bundled helpers (P3.27–29, ADR-017)

| Import | Reference | Notes |
|---|---|---|
| `import std.math` | [min, max, clamp](stdlib/math.md) | Integer bounds are inclusive. Reversed clamp bounds fail the precondition. |
| `import std.testing` | [assert_eq_int, assert_ne_int](stdlib/testing.md) | Failures trap at the caller's site with actual/expected values (ADR-027). |
| `import std.string` | [byte_len, is_empty, concat](stdlib/string.md) | Counts UTF-8 bytes. Concatenation returns owned text and preserves both inputs. |

```yom
import std.testing
import std.string
import std.math

test "limit a byte count":
    let text = string.concat("é", "!")
    testing.assert_eq_int(string.byte_len(text), 3)
    testing.assert_eq_int(math.clamp(string.byte_len(text), 0, 2), 2)
```

The [combined fixture](../fixtures/phase-3/std_math/combined.yom) also
checks that the owned text is released after the function returns.

## Interactive input (P3.23, ADR-020)

| Import | Reference | Notes |
|---|---|---|
| `import std.io` | [read_line](stdlib/io.md) | One stdin line as a typed result; EOF, I/O failure, malformed text and over-long lines are distinct `InputError` values. |
| `import std.convert` | [parse_int](stdlib/convert.md) | Signed decimal text to `int` with invalid-syntax-vs-overflow precedence and no silent defaults. |

Both operations share the compiler-provided `InputError` unit enum
(`EndOfInput`, `Io`, `InvalidText`, `LineTooLong`, `InvalidInteger`,
`Overflow`, tags 0–5, `Copy`; see [io](stdlib/io.md) for the full
reading/parsing rules). These were the first bundled signatures beyond
primitives; the pre-release catalog above later adds checked writes
returning `Result[int, InputError]`, concrete `Option` helpers and
reviewed option-style returns under ADR-027. All are imported by
semantic (canonical) identity and interned once in the merged program.
Decimal validation/accumulation and the public wrappers are ordinary
bundled Yom over narrow trusted private operations bound by resolved
identity only inside their own catalog modules, never as user-callable
functions. See [interactive examples](../examples/interactive/README.md)
for transcripts and the before/after readability comparison.

## Common rules

Fallible IO returns Result with typed errors. Collections own elements, checked indexing, explicit clone; iterators borrow only within scope. Map iteration order unspecified. File read returns owned bytes or validated string via explicit decode. Standard library implemented in Yom where feasible with narrow Rust runtime primitives. API signatures and error enums require separate conformance fixtures before each module ships.

Later: `std.net`, `std.sync`, `std.task`, `std.http`. Network APIs async after concurrency phase; TLS via audited external library, never custom crypto.

The proposed `std.task` surface includes `Supervisor`, shareable `TaskClient`
values for bounded spawning and monitoring, `TaskId`, owned
`TaskHandle` values, status and metadata queries, cancellation and joining.
See [ADR-022](ADR-022.md) for lifetime and error-handling rules.

Interim compiler-provided operations (P3.22, ADR-011): until modules can supply library functions, `len(array) -> int` (fixed-array outer element count) and `to_string(Display) -> string` (owned canonical spelling for primitive or user `Display` values) are available by ordinary call syntax. They are fallback builtins, not keywords and not module members: any visible user declaration of the same name wins, dispatch is by resolved identity, and the older reserved builtins (`print`, `clone`, `string_len`, `buffer_len`, buffer and counter operations) are unchanged. When library loading arrives these spellings should be reconsidered as ordinary library functions; programs that declared their own `len`/`to_string` must keep working either way.
