# `std.string` — UTF-8 text helpers

Status: bundled module delivered by P3.29 under
[ADR-017](../ADR-017.md) and [ADR-015](../ADR-015.md), extended with
search, trimming, slicing, counting and replacement in P3.40 under
[ADR-027](../ADR-027.md). The implementation is ordinary Yom source
([`stdlib/std/string.yom`](../../stdlib/std/string.yom)) bundled with
the compiler, built on the existing `string_len` builtin, string
concatenation, and two narrow trusted private operations
(`__byte_at`, `__slice`) described under
[Implementation notes](#implementation-notes). There is no new
syntax and no user-callable intrinsic hidden behind these names.

## Usage

Import the module once, then call through its final path segment,
exactly as with `std.math`:

```yom
import std.string

fn main():
    print(string.byte_len("é"))
    print(string.is_empty(""))
    print(string.concat("é", "!"))
    print(string.trim("\t héllo \n"))
    print(string.starts_with("héllo", "hé"))
    print(string.ends_with("héllo", "llo"))
    print(string.replace("héllo hé", "hé", "HE"))
```

This prints:

```text
2
true
é!
héllo
true
true
HEllo HE
```

`find` returns an `Option[int]`, so match on it to show the offset:

```yom
import std.string

fn show_offset(text: string, needle: string):
    match string.find(text, needle):
        case Option.Some(offset):
            print(offset)
        case Option.None:
            print("not found")

fn main():
    show_offset("héllo", "llo")
```

This prints `3`: the offset is a **byte** offset, and `é` occupies
bytes 1–2, so the first `l` is at byte 3.

## Signatures and semantics

```yom
pub fn byte_len(text: string) -> int
pub fn is_empty(text: string) -> bool
pub fn concat(left: string, right: string) -> string
pub fn scalar_len(text: string) -> int
pub fn slice(text: string, start: int, end: int) -> string
pub fn trim(text: string) -> string
pub fn trim_start(text: string) -> string
pub fn trim_end(text: string) -> string
pub fn starts_with(text: string, prefix: string) -> bool
pub fn ends_with(text: string, suffix: string) -> bool
pub fn contains(text: string, needle: string) -> bool
pub fn find(text: string, needle: string) -> Option[int]
pub fn split_at(text: string, separator: string, index: int) -> Option[string]
pub fn count(text: string, needle: string) -> int
pub fn replace(text: string, needle: string, replacement: string) -> string
```

All lengths and offsets count **UTF-8 bytes**, not characters,
unless a function says otherwise:

- `byte_len` returns the number of UTF-8 bytes: `"é"` (one
  character) is `2`, `"😀"` is `4`, and `""` is `0`.
- `scalar_len` counts Unicode scalar values (code points), not
  grapheme clusters: `"héllo😀"` is `6`, even though it is `10`
  bytes. Do not treat either count as a grapheme count.
- `is_empty` is `true` exactly when the byte length is `0`.
- `concat` returns freshly owned text made of `left` followed by
  `right`: `string.concat("é", "!")` is `"é!"`, and
  `string.concat("", "")` is `""`.
- `slice(text, start, end)` returns a fresh copy of the byte range
  `text[start..end]`. Both offsets must satisfy
  `0 <= start <= end <= byte_len(text)` and lie on scalar
  boundaries (the end of the text, or a byte that does not continue
  a multi-byte character). Any other range — out of bounds, reversed,
  or splitting a character — traps like an out-of-bounds index;
  the trap location names the `__slice` call inside `std.string`.
  `string.slice("héllo", 1, 3)` is `"é"`; `string.slice("héllo", 3, 3)`
  and `string.slice("héllo", 6, 6)` are `""`.
- `split_at(text: string, separator: string, index: int) -> Option[string]`
  selects a zero-based field without constructing a list. It preserves
  empty fields, including the last one in `"a,"`. An empty separator
  or an absent or negative index gives `None`.
- `trim`, `trim_start` and `trim_end` remove **ASCII whitespace
  only**: byte 32 (space) and bytes 9–13 (tab, line feed, vertical
  tab, form feed, carriage return). They never remove Unicode
  whitespace and never apply a locale. `string.trim(" \t\n")` and
  `string.trim("")` are both `""`.
- `starts_with` and `ends_with` compare whole bytes, so multi-byte
  prefixes and suffixes match exactly:
  `string.ends_with("héllo😀", "😀")` is `true`. The empty prefix
  and empty suffix always match, including in empty text; a
  prefix or suffix longer than the text never matches.
- `find(text, needle)` returns `Some(offset)` with the byte offset
  of the first match, or `None` when the needle does not occur.
  Offsets count bytes from 0, so a match after multi-byte
  characters reports the byte position, not the character position.
- `contains` is `find(...)` returning `Some`. The empty needle
  behaves consistently across the search functions except where
  noted: it matches at offset 0 (so `find("", "")` is `Some(0)`
  and `contains("", "")` is `true`), `count` of the empty needle
  is `0`, and `replace` with an empty needle returns a fresh copy
  of the text unchanged.
- `count` counts non-overlapping occurrences scanned left to
  right: after a match the scan resumes just past the matched
  needle, so `string.count("aaa", "aa")` is `1`.
- `replace` replaces every non-overlapping occurrence left to
  right, copying the text before, between and after matches
  unchanged: `string.replace("aaa", "aa", "b")` is `"ba"`. The
  replacement is inserted verbatim, even when it contains the
  needle, and is never rescanned.

All parameters are ordinary reads. The caller keeps every input,
may reuse them afterwards, and may pass the same value twice —
`string.concat(text, text)` doubles `text` and leaves `text`
usable, and `string.replace(text, text, "!")` replaces the whole
of `text` with `"!"` while leaving `text` usable. Only the results
are newly owned; dropping a result (for example when a helper
returns) releases its storage, so a helper that only reads and
concatenates leaves no net live allocations.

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

## Implementation notes

Search, trimming and slicing are ordinary bundled Yom over two
trusted private operations, bound by resolved identity only inside
their catalog modules: `__byte_at` is granted to `std.string`,
`std.convert`, `std.path`, `std.csv` and `std.json`, while `__slice`
is granted to `std.string`, `std.path`, `std.csv` and `std.json`.
`__byte_at(text, index) -> int` returns the checked byte at a byte
index, and `__slice(text, start, end) -> string` returns the checked
byte-range slice. Both take plain read arguments evaluated
once, reject wrong arity or modes like every builtin call, and
check against the string's actual byte length at runtime — the
lengths cached in Yom loops only bound the scanning and are never
trusted as the bounds check. `__slice` additionally requires both
offsets to be scalar boundaries, so its result is always valid
UTF-8; invalid ranges and non-boundary offsets trap with the
ordinary bounds-check failure in both the interpreter and native
code (`yom_string_slice` in the native runtime). Internal callers
only ever slice at offsets they have established are boundaries:
trim positions fall on ASCII bytes, and search matches begin and
end on scalar boundaries because a valid needle cannot start with
a UTF-8 continuation byte.

## Limits

Offsets are bytes, not character indices; there is no grapheme
segmentation, no Unicode-whitespace trimming, no case folding and
no locale-aware comparison. Searching is a plain left-to-right
scan, so `find`, `count` and `replace` take time proportional to
the text and needle sizes multiplied together in the worst case.
`slice` is the one partial operation in this module: invalid
ranges trap instead of returning an error value, because slice
offsets are programmer-supplied indices like array indices, not
untrusted input.

## Conformance fixtures

The P3.29 fixtures live in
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

The P3.40 fixture
[`fixtures/phase-3/library/text.yom`](../../fixtures/phase-3/library/text.yom)
prints deterministic labelled results for every function above —
byte and scalar lengths on multibyte and emoji text, slicing at and
between scalar boundaries, trimming, prefix/suffix/substring
search, empty-needle behavior, counting and replacement including
overlapping matches — ending with input reuse and a zero live
allocation delta. Its expected output is the checked-in
[`text.yom.stdout`](../../fixtures/phase-3/library/text.yom.stdout)
beside it.
