# `std.convert` — decimal integer parsing (P3.23, ADR-020)

```yom
import std.convert

fn parse_int(text: string) -> Result[int, InputError]
```

Parses signed decimal text into an `int` (signed 64-bit). The text
is borrowed, never consumed: the caller keeps it and may parse it
again. The result `Result[int, InputError]` is `Copy`.

## Accepted syntax

Exactly ASCII `[+-]?[0-9]+`:

- an optional `+` or `-` sign, then one or more ASCII digits;
- leading zeros and signed zero are accepted (`+000` and `-0` are
  `Ok(0)`);
- no trimming, separators, Unicode digits, radix prefixes or
  trailing garbage of any kind.

Validation is a whole first pass over the text, so **invalid syntax
wins over overflow**, even after a very long digit prefix. Values
are then accumulated negatively with a range check before every
multiplication, so the full signed range is accepted without ever
negating the minimum and without trapping:

| Text | Outcome |
|---|---|
| `` (empty), `+`, `-`, whitespace, non-ASCII digits, suffix or any other bad syntax — even after overflowing digits | `Err(InvalidInteger)` |
| `0`, `+000`, `-0` | `Ok(0)` |
| Valid decimal from `-9223372036854775808` through `9223372036854775807` | `Ok(value)` |
| Valid decimal outside that range (`9223372036854775808`, `-9223372036854775809`, …) | `Err(Overflow)` |

There is no artificial digit-count limit: a line of thousands of
leading zeros parses normally, and a thousands-of-digits value is
`Overflow` (or `InvalidInteger` if any byte is not a digit).

## Error type

`Result[int, InputError]` shares the compiler-provided `InputError`
enum with `std.io` (`InvalidInteger` tag 4 and `Overflow` tag 5 are
the parse variants; see [io](io.md) for the full list). Because the
error type is identical, `io.read_line()?` and `convert.parse_int`
compose under `?` with no translation; use `match` to recover or to
translate explicitly. Losing the last outstanding copy of an unhandled
result is `E2025` (ADR-019). Handling one representative is sufficient;
branch on variants, never on message text.

## Example

```yom
import std.io
import std.convert

fn read_score() -> Result[int, InputError]:
    print("Score:")
    let text = io.read_line()?
    return convert.parse_int(text)
```

`42x` yields `Err(InvalidInteger)`, `9223372036854775808` yields
`Err(Overflow)`, and `-9223372036854775808` yields
`Ok(-9223372036854775808)`. See the
[interactive calculator example](../../examples/interactive/calculator.yom).

## Implementation notes

Decimal validation and accumulation are bundled Yom
(`stdlib/std/convert.yom`) over one trusted private operation,
`__byte_at(text, index) -> int`, returning the byte at a byte index
as an integer 0–255 against the string's actual byte length
(negative or past-end traps like `buffer_get`). The operation is
bound by resolved identity only inside the trusted `std.convert`
source — it is not a user-callable function — and the cached loop
length in Yom is never trusted as the bounds check. No temporary
string is built per digit.
