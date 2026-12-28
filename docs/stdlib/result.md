# `std.result` — inspect success and error outcomes (P3.40)

Bundled Yom module ([`stdlib/std/result.yom`](../../stdlib/std/result.yom)),
following [ADR-027](../ADR-027.md). It inspects the one concrete
outcome pair `Result[int, InputError]` produced by `std.convert`
and `std.io` (Yom has no generics, so no other success/error
pairing is provided).

```yom
import std.convert
import std.result

fn main():
    let parsed = convert.parse_int("42x")
    print(result.is_ok(parsed))
    print(result.unwrap_or_int(parsed, -1))
    print(result.error_code_int(parsed))
```

prints:

```text
false
-1
4
```

## Signatures

```yom
pub fn is_ok(value: Result[int, InputError]) -> bool
pub fn is_err(value: Result[int, InputError]) -> bool
pub fn unwrap_or_int(value: Result[int, InputError], fallback: int) -> int
pub fn unwrap_or_zero_int(value: Result[int, InputError]) -> int
pub fn to_option_int(value: Result[int, InputError]) -> Option[int]
pub fn error_code_int(value: Result[int, InputError]) -> int
```

## Handling is explicit, never implicit

Every helper takes the result by an ordinary read and matches it
explicitly inside the helper. `Result[int, InputError]` is Copy,
so:

- the caller keeps its value and may reuse it after a helper
  call (the example above inspects `parsed` three times);
- a completed helper call is the caller's explicit disposition
  of that outcome under the mandatory-handling rule
  ([ADR-019](../ADR-019.md)): ownership analysis starts a fresh
  obligation for the callee's read parameter, the helper's
  `match` discharges it, and an unhandled parameter would be
  `E2025` in the helper just as in user code;
- losing a result *before* passing it anywhere — binding it and
  letting it go out of scope, overwriting it, discarding a
  temporary — is still `E2025` at the loss site. Importing
  `std.result` adds no implicit handling, no auto-`?` and no
  default success: see the negative fixture
  `outcomes_lost_result.yom`, where one result is handled by
  `unwrap_or_zero_int` and a second, lost one is rejected.

`unwrap_or_int` returns the payload on `Ok` and the caller's
`fallback` on `Err`; `unwrap_or_zero_int` defaults to `0` only
because its name says so. When the error must change what the
program does — recover, retry, translate, or propagate with `?`
— match the result directly instead of using these helpers.

## Error codes

`error_code_int` returns `-1` on `Ok`, and on `Err` the tag of the
`InputError` variant (branch on variants, never on message text):

| Code | Variant |
|---|---|
| 0 | `InputError.EndOfInput` |
| 1 | `InputError.Io` |
| 2 | `InputError.InvalidText` |
| 3 | `InputError.LineTooLong` |
| 4 | `InputError.InvalidInteger` |
| 5 | `InputError.Overflow` |

## Converting to an option drops the error — on purpose

`to_option_int` returns `Option.Some(n)` on `Ok` and
`Option.None` on `Err`. The conversion is itself the explicit
handling: the typed error is deliberately discarded, so use this
only when a plain present/absent answer is enough (feeding
`std.option` helpers, for instance). To keep the reason, match
the result or use `error_code_int`.

## Limits

Only `Result[int, InputError]` parameters are a bundled shape,
and only in this module. Other pairings (for example
`Result[string, InputError]`) stay rejected in bundled sources,
as do `Option` parameters outside `std.option`.

## Conformance fixture

[`fixtures/phase-3/library/outcomes.yom`](../../fixtures/phase-3/library/outcomes.yom)
runs these helpers over `std.convert` results (success, invalid
syntax, overflow) and an explicit `match`, with exact stdout in
`outcomes.yom.stdout`; `outcomes_lost_result.yom` beside it is
the `E2025` negative case.
