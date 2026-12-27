# `std.string` — basic UTF-8 helpers

Status: bundled module delivered by P3.29 under
[ADR-017](../ADR-017.md) and [ADR-015](../ADR-015.md). The
implementation is ordinary Yom source
([`stdlib/std/string.yom`](../../stdlib/std/string.yom)) bundled with
the compiler, built on the existing `string_len` builtin and string
concatenation. There is no new syntax and no intrinsic hidden behind
these names.

## Usage

Import the module once, then call through its final path segment,
exactly as with `std.math`:

```yom
import std.string

fn main():
    print(string.byte_len("é"))
    print(string.is_empty(""))
    print(string.concat("é", "!"))
```

This prints:

```text
2
true
é!
```

## Signatures and semantics

```yom
pub fn byte_len(text: string) -> int
pub fn is_empty(text: string) -> bool
pub fn concat(left: string, right: string) -> string
```

- `byte_len` returns the number of **UTF-8 bytes**, not characters:
  `"é"` (one character) is `2`, `"😀"` is `4`, and `""` is `0`.
- `is_empty` is `true` exactly when the byte length is `0`.
- `concat` returns freshly owned text made of `left` followed by
  `right`: `string.concat("é", "!")` is `"é!"`, and
  `string.concat("", "")` is `""`.

All parameters are ordinary reads. The caller keeps both inputs,
may reuse them afterwards, and may pass the same value twice —
`string.concat(text, text)` doubles `text` and leaves `text`
usable. Only the `concat` result is newly owned; dropping it (for
example when a helper returns) releases its storage, so a helper
that only reads and concatenates leaves no net live allocations.

## The `string` qualifier and the `string` type

`std.string`'s qualifier is a value namespace, not a redeclaration
of the primitive type. In a program that imports `std.string`, the
spelling `string` still works in type annotations while
`string.byte_len(...)` calls the module function:

```yom
import std.string

fn shout(text: string) -> string:
    return string.concat(text, "!")

fn main():
    let greeting: string = "héllo"
    print(shout(greeting))
```

Exports are not introduced unqualified, so `byte_len("a")` without
the qualifier is an undefined name (`E2002`), a missing export such
as `string.nope` is `E2024`, and passing a non-string argument is
`E2005` at the argument. A user function may still be named
`byte_len`; qualified and unqualified calls then resolve by identity
to the module function and the user function respectively.

## Simultaneous imports

Modules compose. Importing `std.math` and `std.string` together
loads each bundled source once, in first-appearance order, and both
qualifiers can be used in one expression:

```yom
import std.math

import std.string

fn main():
    print(math.min(string.byte_len("héllo😀"), 4))
```

prints `4` (the byte length is `10`).

## Limits

Search, trimming and character-aware indexing are intentionally not
in this slice; they wait for checked UTF-8 access (ADR-017). In
particular, do not treat `byte_len` as a character count.

## Conformance fixtures

Checked-in fixtures live in
[`fixtures/phase-3/std_string/`](../../fixtures/phase-3/std_string/):
`valid.yom` (the example above plus a zero leak delta after the
helper exits), `valid_reuse.yom` (input reuse, the same input twice,
empty and nonempty text, an emoji), `valid_math_and_string.yom`
(simultaneous imports), `valid_annotations.yom` (primitive `string`
annotations beside the module qualifier), `user_byte_len.yom`
(user/module name coexistence), `test_runner.yom`, and negative
fixtures for wrong argument types (`E2005`), wrong argument count
(`E2010`), missing exports (`E2024`), unqualified calls (`E2002`)
and bare-qualifier use (`E2010`). The driver conformance tests in
`crates/yom-driver/src/modules/std_string.rs` run these fixtures
natively and through the reference interpreter.
