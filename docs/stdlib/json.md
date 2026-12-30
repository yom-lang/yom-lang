# `std.json` — scalar serialization and owned JSON values

```yom
import std.json

pub fn quote_string(text: string) -> string
pub fn serialize_int(value: int) -> string
pub fn serialize_bool(value: bool) -> string
pub fn serialize_null() -> string
pub fn parse(text: string) -> Result[JsonValue, JsonError]
pub fn serialize(value: JsonValue) -> string
pub fn field(value: JsonValue, key: string) -> Result[Option[JsonValue], JsonError]
pub fn at(value: JsonValue, index: int) -> Result[Option[JsonValue], JsonError]
pub fn as_string(value: JsonValue) -> Result[string, JsonError]
pub fn as_int(value: JsonValue) -> Result[int, JsonError]
pub fn as_bool(value: JsonValue) -> Result[bool, JsonError]
pub fn is_null(value: JsonValue) -> bool
```

Import the module once, then call through its final path segment,
exactly as with `std.math`. All parameters are ordinary reads: the
caller keeps its arguments, and every returned string or `JsonValue`
is freshly owned by the caller.

The implementation is ordinary bundled Yom
([`stdlib/std/json.yom`](../../stdlib/std/json.yom)) over the trusted
private operations `__byte_at`, `__slice` and the JSON operations
bound only inside the bundled module — never as user-callable
functions. `quote_string` slices only at ASCII bytes that need an
escape (or at the ends of the text), so multibyte UTF-8 passes through
byte for byte and is never cut inside a scalar.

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

## JSON values and errors

`JsonValue` is a sealed, non-Copy owner holding compact canonical UTF-8
and an internal node index. It cannot be constructed from an integer or
buffer. Passing it as a read parameter borrows it; move and explicit
`clone(value)` follow ordinary ownership, and each clone or extracted
subtree is independent.

```yom
import std.json

fn main():
    match json.parse("{\"limit\":12}"):
        case Result.Ok(config):
            match json.field(config, "limit"):
                case Result.Ok(setting):
                    match setting:
                        case Option.Some(value):
                            match json.as_int(value):
                                case Result.Ok(limit):
                                    print(limit)
                                case Result.Err(error):
                                    print("not an integer")
                        case Option.None:
                            print("missing")
                case Result.Err(error):
                    print("wrong kind")
        case Result.Err(error):
            print("invalid JSON")
```

`parse` validates the whole input and returns `Ok(JsonValue)` or a typed
`JsonError`. `serialize` emits compact canonical JSON with no whitespace
outside strings, preserves member order and exact number tokens, and
uses the same escapes as `quote_string`. `field`/`at` return `Ok(None)`
for a missing key or negative/past-end index on the right container;
JSON `null` is present as a value (`is_null(value)`). Wrong containers
and wrong scalar reads return `WrongKind`; `as_int` rejects decimal or
exponent tokens (`NotInteger`) and signed 64-bit overflow
(`OutOfRange`).

`JsonError` is a compiler-provided Copy enum:

| Tag | Variant | Meaning |
|---|---|---|
| 0 | `InvalidSyntax(offset)` | unexpected byte, bad escape, BOM or EOF |
| 1 | `TrailingData(offset)` | first non-whitespace byte after root |
| 2 | `DuplicateKey(offset)` | opening quote of the second decoded key |
| 3 | `InvalidUnicode(offset)` | unpaired surrogate escape at its backslash |
| 4 | `LimitExceeded(offset)` | first excess input byte, container or value |
| 5 | `InvalidText(offset)` | retained for compatibility |
| 6 | `WrongKind` | wrong container or scalar kind |
| 7 | `NotInteger` | decimal or exponent number passed to `as_int` |
| 8 | `OutOfRange` | integer token outside signed 64-bit range |

Offsets are zero-based UTF-8 byte offsets in the original input; EOF is
the input length. Input is limited to 8,388,608 bytes, 64 simultaneously
open containers and 262,144 values. A leading BOM is rejected. Decoded
`\u0000` is valid in keys and values. Raw NUL inside a JSON string is
`InvalidSyntax`. `std.json` performs no I/O and has no effects
during checking or editor analysis.

Floats remain unsupported for direct scalar conversion: `as_int` treats
every fractional or exponent token as `NotInteger`, while serialization
preserves the original number token. There is no pretty printer,
arbitrary object builder or enumeration API.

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
