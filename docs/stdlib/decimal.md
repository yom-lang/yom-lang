# `std.decimal` — checked fixed-scale decimal arithmetic (P3.40)

```yom
import std.decimal

fn main():
    print(decimal.format(12345, 2))
    print(decimal.format(-5, 2))
```

This prints:

```text
123.45
-0.05
```

The module is bundled Yom source (`stdlib/std/decimal.yom`). A
decimal value is a pair of `int`s — minor units and a scale —
representing `minor / 10^scale`: `12345` at scale 2 is `123.45`,
`-5` at scale 2 is `-0.05`, `100` at scale 0 is `100`. Bundled
modules in this slice declare no types, so the pair is a calling
convention: functions take minor units and scale(s) as separate
`int` arguments and return minor units at the result scale stated
below. Keep the pair together in your data.

## Scales and failures

Valid scales are `0` through `9` (`max_scale()`, tested with
`is_valid_scale(scale) -> bool`). The cap is deliberate: the
product of two scale-9 values has scale 18, and every power of ten
up to `10^18` fits in `int`, so exact rescaling divisors are
always representable. A wider scale is rejected, never
approximated.

Every fallible function returns `Option[int]`: `None` for an
invalid scale, for an exact intermediate result outside the `int`
range, or (in the `div_*` functions) for a zero divisor. The one
exception is `format`, whose invalid scale is a caller programming
error (`requires 0 <= scale <= 9`).

## The result scale of each function

- `from_int(whole, scale) -> Option[int]`: minor units for the
  whole number `whole` at `scale`. `from_int(123, 2)` is
  `Some(12300)`; `from_int(123, 10)` is `None`.
- `whole_part(minor, scale) -> Option[int]`: the whole units,
  truncated toward zero. `whole_part(12345, 2)` is `Some(123)`.
- `rescale_trunc` / `rescale_half_up` / `rescale_half_even(minor,
  from_scale, to_scale) -> Option[int]`: the same value at
  `to_scale`. Increasing the scale is exact (and checked);
  decreasing it rounds by the named rule.
- `add_same_scale(a, b)` / `sub_same_scale(a, b) -> Option[int]`:
  checked addition/subtraction of minor units that already share
  a scale (the result keeps that scale).
- `add(a, scale_a, b, scale_b)` / `sub(...) -> Option[int]`:
  operands are first rescaled **up** to `max(scale_a, scale_b)` —
  exact, but checked — so the result minor units are at scale
  `max(scale_a, scale_b)`. `add(15, 1, 275, 2)` is `Some(425)` at
  scale 2 (1.50 + 2.75 = 4.25).
- `mul_trunc` / `mul_half_up` / `mul_half_even(a, scale_a, b,
  scale_b, result_scale) -> Option[int]`: the product at the
  caller's chosen `result_scale`. The exact product `a * b` must
  fit in `int`; if it overflows the result is `None` even when the
  rounded, rescaled value would have fit. That is the documented
  contract, not a silent truncation.
- `div_trunc` / `div_half_up` / `div_half_even(a, scale_a, b,
  scale_b, result_scale) -> Option[int]`: the quotient at
  `result_scale`, computed as
  `round(a * 10^(scale_b + result_scale - scale_a) / b)`. The
  scaled numerator or denominator (whichever the exponent
  requires) must fit in `int`, checked the same way.
- `compare(a, scale_a, b, scale_b) -> Option[int]`: `Some(-1)`,
  `Some(0)` or `Some(1)` as `a` is less than, equal to, or greater
  than `b`. Both operands are rescaled up to the larger scale;
  if that exact rescaling overflows, the result is `None`.
- `format(minor, scale) -> string`: the decimal spelling with a
  leading `-` for negative values, a zero whole part for
  `|value| < 1`, and exactly `scale` fractional digits (zero-padded
  on the left). `format(100, 0)` is `"100"`;
  `format(-9223372036854775808, 2)` is
  `"-92233720368547758.08"`.

## Rounding rules

Reducing the scale happens only in `rescale_*`, `mul_*` and
`div_*`, and the name states the rule:

- `_trunc`: toward zero; the discarded fraction is dropped.
  `rescale_trunc(123456, 4, 2)` is `1234`.
- `_half_up`: to nearest, ties away from zero.
  `rescale_half_up(123450, 4, 2)` is `1235` (12.3450 to scale 2);
  `rescale_half_up(-123450, 4, 2)` is `-1235`.
- `_half_even`: to nearest, ties to the even last kept digit
  (banker's rounding). `rescale_half_even(123450, 4, 2)` is
  `1234` (the kept digit 4 is even), while
  `rescale_half_even(123550, 4, 2)` is `1236`.

The distinction is observable in products too:
`mul_half_up(115, 2, 150, 2, 2)` is `173` and
`mul_half_even(115, 2, 150, 2, 2)` is `172` for the exact tie
1.725. Nothing rounds implicitly anywhere else in the module.

```yom
import std.decimal

fn main():
    match decimal.div_half_up(200, 2, 30, 2, 2):
        case Option.Some(quotient):
            print(decimal.format(quotient, 2))
        case Option.None:
            print("invalid or overflow")
```

This prints `6.67`.

## Not provided

There is no string parsing in this slice: `std.decimal` is not
granted byte-level string access, so recovering minor units from
text such as `"123.45"` is the caller's own job (for example using
`std.string` and `convert.parse_int` on the whole and fraction
parts) before calling `from_int` or the arithmetic helpers. For
integer-only text, `convert.parse_int` followed by `from_int` is
enough; render values with `format`. There is also no percentage,
tax, or compound-interest helper: those are one `mul_*`/`div_*`
call at a scale you choose, and naming a scale is part of the
caller's decision.
