# Stdlib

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
| `std.collections` | Owned lists, maps and sets | Add, replace and remove inventory records without leaks |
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
or a second test runner. See the [early delivery proposal](../planning/milestone-2/LIBRARY-01.md#early-delivery-proposal).

## Common rules

Fallible IO returns Result with typed errors. Collections own elements, checked indexing, explicit clone; iterators borrow only within scope. Map iteration order unspecified. File read returns owned bytes or validated string via explicit decode. Standard library implemented in Yom where feasible with narrow Rust runtime primitives. API signatures and error enums require separate conformance fixtures before each module ships.

Later: `std.net`, `std.sync`, `std.task`, `std.http`. Network APIs async after concurrency phase; TLS via audited external library, never custom crypto.

Interim compiler-provided operations (P3.22, ADR-011): until modules can supply library functions, `len(array) -> int` (fixed-array outer element count) and `to_string(int) -> string` (owned decimal spelling) are available by ordinary call syntax. They are fallback builtins, not keywords and not module members: any visible user declaration of the same name wins, dispatch is by resolved identity, and the older reserved builtins (`print`, `clone`, `string_len`, `buffer_len`, buffer and counter operations) are unchanged. When library loading arrives these spellings should be reconsidered as ordinary library functions; programs that declared their own `len`/`to_string` must keep working either way.
