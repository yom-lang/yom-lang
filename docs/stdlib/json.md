# `std.json` — JSON serialization of strings and scalars (P3.40)

```yom
import std.json

pub fn quote_string(text: string) -> string
pub fn serialize_int(value: int) -> string
pub fn serialize_bool(value: bool) -> string
pub fn serialize_null() -> string
```

Import the module once, then call through its final path segment,
exactly as with `std.math`. All parameters are ordinary reads: the
caller keeps its text, and every returned string is freshly owned
by the caller. The functions are pure text building — no I/O, no
whitespace or pretty-printing choices.

The implementation is ordinary bundled Yom
([`stdlib/std/json.yom`](../../stdlib/std/json.yom)) over two
trusted private operations, `__byte_at(text, index) -> int` and
`__slice(text, start, end) -> string` (`end` exclusive), bound by
resolved identity only inside bundled modules — never as
user-callable functions. `quote_string` slices only at ASCII
bytes that need an escape (or at the ends of the text), so
multibyte UTF-8 passes through byte for byte and is never cut
inside a scalar.

## Example

```yom
import std.json

fn main():
    print(json.quote_string("a\"b"))
    print(json.quote_string("a\nb\tc"))
    print(json.serialize_int(-42))
    print(json.serialize_bool(true))
    print(json.serialize_null())
```

This prints:

```text
"a\"b"
"a\nb\tc"
-42
true
null
```

## `quote_string`

Returns the JSON string literal for `text`: the text wrapped in
double quotes, with the following replacements and no others:

| Byte(s) in `text` | Output |
|---|---|
| `"` (double quote) | `\"` |
| `\` (backslash) | `\\` |
| LF (0x0A) | `\n` |
| CR (0x0D) | `\r` |
| TAB (0x09) | `\t` |
| BS (0x08) | `\b` |
| FF (0x0C) | `\f` |
| any other byte below 0x20 | `\u00xx` (lowercase hex) |

Every other byte passes through unchanged, including DEL (0x7F)
and the bytes of multibyte UTF-8 characters, so
`quote_string("héllo😀")` is `"héllo😀"` with the characters
intact. The result is always a syntactically valid JSON string
for any input text.

## Scalar serialization

- `serialize_int(value)` returns the plain decimal spelling of
  the full signed 64-bit range — no grouping, no plus sign — by
  delegating to the existing `to_string` builtin, so even
  `-9223372036854775808` serializes exactly.
- `serialize_bool(value)` returns `true` or `false`.
- `serialize_null()` returns `null`.

Composing objects and arrays is the caller's own string building
with these pieces, for example
`quote_string("score") + ":" + serialize_int(score)`.

## Limits

Serialization only: there is deliberately no JSON parser in this
slice, because turning JSON text back into values needs a dynamic
value type the bundled modules do not have yet. Floats are also
absent — the language has no exact decimal spelling for them —
and there are no object/array helpers or pretty-printing. For
configuration-shaped data, emit the scalars above in your own
fixed layout and parse with a stricter tool until a value type
lands.

## Conformance fixture

[`fixtures/phase-3/library/data.yom`](../../fixtures/phase-3/library/data.yom)
prints deterministic `label=value` lines covering plain, empty,
quote/backslash, newline/tab, non-ASCII and scalar cases, with
expected output checked in as
[`data.yom.stdout`](../../fixtures/phase-3/library/data.yom.stdout).
Yom string literals can spell only `\"`, `\\`, `\n` and `\t`, so
the fixture exercises those input bytes directly; CR, BS, FF and
the remaining control bytes take the same byte-class branches
(short escapes for CR/BS/FF, `\u00xx` for the rest) and cannot be
spelled as literal input in the fixture.
