# `std.fmt` — text padding and integer formatting (P3.40)

```yom
import std.fmt

fn main():
    print("[" + fmt.pad_left("hi", 5) + "]")
    print(fmt.group_thousands(1234567))
    print(fmt.zero_pad_int(-42, 5))
    print(fmt.hex_lower(255))
```

This prints:

```text
[   hi]
1,234,567
-00042
ff
```

The module is bundled Yom source (`stdlib/std/fmt.yom`) built on
the existing `string_len`, `to_string` and string concatenation
operations. There is no string indexing or slicing available to
bundled code, so each formatter builds its result digit by digit;
nothing here inspects the inside of its input text.

## Widths count bytes

Padding widths are measured in UTF-8 **bytes** (the `string_len`
result), not characters or terminal columns. `"é"` has byte length
2, so `pad_left("é", 5)` adds three spaces even though the text
displays as one character. This matches `std.string.byte_len`; do
not use these functions to align text by eye when it contains
multibyte characters.

A width at or below the byte length changes nothing: the text is
returned (as a fresh owned copy) unpadded and never truncated. A
negative width behaves like width 0 for the padding functions.
Widths and counts above 1,000,000 are precondition failures
(`requires width <= 1000000`), so a mistaken width aborts instead
of attempting an enormous allocation.

## Padding and repetition

```yom
pub fn spaces(count: int) -> string
pub fn pad_left(text: string, width: int) -> string
pub fn pad_right(text: string, width: int) -> string
pub fn pad_center(text: string, width: int) -> string
pub fn repeat(text: string, count: int) -> string
```

- `spaces(count)` returns `count` space characters;
  `requires 0 <= count <= 1000000`.
- `pad_left` / `pad_right` add spaces on the named side until the
  byte length reaches `width`. `pad_left("hi", 5)` is `"   hi"`.
- `pad_center` splits the padding on both sides; when the amount
  is odd the extra space goes on the **right**:
  `pad_center("hi", 6)` is `"  hi  "`, `pad_center("hi", 5)` is
  `" hi  "`.
- `repeat(text, count)` returns `text` repeated `count` times
  (`repeat("ab", 3)` is `"ababab"`; `repeat(text, 0)` is `""`).
  `requires 0 <= count <= 1000000`. The resulting length is
  `count` times the byte length of `text`; keeping that product
  reasonable is the caller's responsibility, as it is for any
  allocation they request.

All parameters are ordinary reads: inputs are kept by the caller
and may be reused. Only the returned string is newly owned.

## Integer formatting

```yom
pub fn group_thousands(value: int) -> string
pub fn zero_pad_int(value: int, width: int) -> string
pub fn hex_lower(value: int) -> string
```

- `group_thousands` writes the decimal digits with a comma every
  three digits: `1234567` becomes `"1,234,567"`, `-1234567` becomes
  `"-1,234,567"`, and the minimum becomes
  `"-9,223,372,036,854,775,808"` (digits are extracted from the
  negated magnitude, so the minimum is never negated).
- `zero_pad_int(value, width)` pads the **digits** (excluding any
  sign) with leading zeros to at least `width` digits, never
  truncating: `zero_pad_int(42, 5)` is `"00042"`,
  `zero_pad_int(-42, 5)` is `"-00042"`, `zero_pad_int(12345, 3)` is
  `"12345"`. `requires width <= 1000000`; a width below the digit
  count (including a negative width) pads nothing.
- `hex_lower(value)` writes lowercase hexadecimal with no prefix:
  `255` becomes `"ff"`, `16` becomes `"10"`, `0` becomes `"0"`.
  Negative values are a precondition failure
  (`requires value >= 0`); there is no two's-complement spelling in
  this slice.

## Not provided

No floating-point formatting (`to_string` covers `int` only here;
printed `float` values use the compiler's canonical form, and this
module offers no float-to-string operation), no printf-style
format strings, no truncation or string slicing, and no
tab stops or column-aware alignment. Those need checked string
access that bundled modules cannot yet use.
