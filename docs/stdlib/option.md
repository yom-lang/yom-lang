# `std.option` — presence checks and fallbacks (P3.40)

Bundled Yom module ([`stdlib/std/option.yom`](../../stdlib/std/option.yom)),
following [ADR-027](../ADR-027.md). Only the two concrete payloads
`Option[int]` and `Option[string]` exist: Yom has no generics and
no overloading, so the integer and string helpers have distinct
names. There is no implicit unwrapping anywhere — each helper
matches the option explicitly, and the caller still chooses what
absence means. Use a direct `match` when the fallback logic is
more than "use this value instead".

```yom
import std.option

fn main():
    let found = option.some_int(7)
    print(option.is_some_int(found))
    print(option.unwrap_or_int(found, 42))
    print(option.unwrap_or_int(option.none_int(), 42))
```

prints:

```text
true
7
42
```

## Signatures

```yom
pub fn some_int(value: int) -> Option[int]
pub fn none_int() -> Option[int]
pub fn is_some_int(value: Option[int]) -> bool
pub fn is_none_int(value: Option[int]) -> bool
pub fn unwrap_or_int(value: Option[int], fallback: int) -> int
pub fn unwrap_or_zero_int(value: Option[int]) -> int

pub fn some_string(text: string) -> Option[string]
pub fn none_string() -> Option[string]
pub fn is_some_string(take value: Option[string]) -> bool
pub fn is_none_string(take value: Option[string]) -> bool
pub fn unwrap_or_string(take value: Option[string], fallback: string) -> string
pub fn unwrap_or_empty_string(take value: Option[string]) -> string
```

## Ownership

Ownership follows the payload, exactly as for a hand-written
`match`:

- `Option[int]` is Copy. The integer helpers take an ordinary
  read, the caller keeps the value, and the same option can be
  inspected repeatedly: in the example above `found` is still
  usable after `is_some_int` and `unwrap_or_int` calls.
  `some_int` and `none_int` return fresh values; passing either
  temporary straight to a helper is fine.
- `Option[string]` is not Copy, and matching consumes the whole
  value, so the string inspection helpers `take` it: pass the
  option with `move`, as in
  `option.unwrap_or_string(move named, "fallback")`, and do not
  use the binding afterwards. A plain read of the option cannot
  be matched (`E2001`-family ownership rules); there is no
  borrowing inspection helper.
- `some_string` reads its `text` argument and stores a clone, so
  the caller's text stays usable and the returned option owns its
  own copy. `unwrap_or_string` reads `fallback` and clones it
  only on the `None` path, so the fallback also stays usable.
- `unwrap_or_string` on `Some` returns the payload text itself;
  on `None` it returns a fresh copy of the fallback.
  `unwrap_or_empty_string` is the same helper with `""` as the
  fallback, implemented by its own match.

`unwrap_or_zero_int` and `unwrap_or_empty_string` have explicit
defaults (`0` and `""`) in their names; nothing defaults
implicitly.

## Limits

Only `int` and `string` payloads are provided. `Option[bool]`,
nested options and other payload types are not bundled shapes:
`std.option` is the only bundled module that may take `Option`
parameters, and other modules may *return* `Option[int]` or
`Option[string]` only where the signature allowlist in
`validate_bundled_module` admits it (for example a search helper
returning the found index or `None`).

## Conformance fixture

[`fixtures/phase-3/library/outcomes.yom`](../../fixtures/phase-3/library/outcomes.yom)
exercises the integer and string helpers together with
`std.result`; its exact stdout is checked in beside it as
`outcomes.yom.stdout`, including a final zero live-allocation
delta after the helper scope exits.
