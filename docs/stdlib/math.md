# `std.math`

Import the bundled module, then call through its final path segment:

```yom
import std.math

fn main():
    print(math.clamp(-1, 0, 10))
    print(math.clamp(5, 0, 10))
    print(math.clamp(12, 0, 10))
    print(math.clamp(4, 3, 3))
```

This prints:

```text
0
5
10
3
```

The module is bundled Yom source (`stdlib/std/math.yom`, included in
the compiler binary; see ADR-015 and ADR-017), not a compiler
intrinsic. There is no current-directory, environment, network or
package fallback for it. `int` is signed 64-bit throughout:
`-9223372036854775808` is the minimum and `9223372036854775807` the
maximum.

## Bounds

```yom
pub fn min(a: int, b: int) -> int
pub fn max(a: int, b: int) -> int
pub fn clamp(value: int, low: int, high: int) -> int
```

`min` and `max` are implemented in Yom by comparison only.

`clamp` returns `value` limited to the inclusive range `[low, high]`: a value
below `low` becomes `low`, a value above `high` becomes `high`, and a
value already inside the range (including endpoints, and the single
point when `low == high`) is returned unchanged. The implementation
is `min(max(value, low), high)` in Yom — comparisons only, never
subtraction — so every `int` behaves correctly, including
`-9223372036854775808` and `9223372036854775807` as values and as
bounds.

Contracts (ADR-017; checks stay enabled in release builds, per
`docs/CONTRACTS.md`):

- `requires low <= high` — reversed limits are a caller contract
  violation (a precondition failure), not grounds for silently
  swapping the limits and not a recoverable `Result` error.
- `ensures result >= low` and `ensures result <= high` — the result
  always lies within both bounds whenever the precondition holds.

```yom
import std.math

fn main():
    print(math.clamp(1, 3, 2))
```

Running this aborts with a precondition failure in `std.math.clamp`
at the `requires low <= high` clause in the bundled source; nothing
is printed.

Arguments must be `int`: passing a value of another type (for
example `math.clamp("a", 0, 10)`) is rejected at check time with
`E2005` at the offending argument, and no executable is produced.

## Checked arithmetic

```yom
pub fn abs_checked(value: int) -> Option[int]
pub fn neg_checked(value: int) -> Option[int]
pub fn add_checked(a: int, b: int) -> Option[int]
pub fn sub_checked(a: int, b: int) -> Option[int]
pub fn mul_checked(a: int, b: int) -> Option[int]
pub fn div_checked(a: int, b: int) -> Option[int]
pub fn rem_checked(a: int, b: int) -> Option[int]
```

Each checked operation returns `Some(value)` when the exact
mathematical result fits in `int`, and `None` otherwise: overflow
for `abs_checked`, `neg_checked`, `add_checked`, `sub_checked` and
`mul_checked`; a zero divisor for `div_checked` and `rem_checked`.
The checks run before the arithmetic they guard, so invalid inputs
return `None` instead of trapping. Two boundary rules are worth
naming:

- `div_checked(-9223372036854775808, -1)` and `rem_checked` with the
  same arguments are `None`: the quotient `9223372036854775808` does
  not fit in `int`, and the pair stays consistent (plain `%` on those
  arguments traps in the language for the same reason).
- `mul_checked` never traps on its way to `None`; the check divides
  first and multiplies only when the product is known to fit.

```yom
import std.math

fn main():
    match math.add_checked(9223372036854775807, 1):
        case Option.Some(sum):
            print(sum)
        case Option.None:
            print("overflow")
```

This prints `overflow`.

## Saturating arithmetic

```yom
pub fn saturating_add(a: int, b: int) -> int
pub fn saturating_sub(a: int, b: int) -> int
pub fn saturating_mul(a: int, b: int) -> int
pub fn saturating_neg(value: int) -> int
pub fn saturating_abs(value: int) -> int
```

Saturating operations always succeed: an out-of-range result is
clamped to the nearest `int` limit. `saturating_add(9223372036854775807, 5)`
is `9223372036854775807`; `saturating_mul(-3037000500, 3037000500)` is
`-9223372036854775808`; `saturating_neg` and `saturating_abs` of the
minimum are `9223372036854775807`. In-range results are exact. Use
these when a limit is the desired answer; use the checked forms
when overflow must be noticed.

## Signs and parity

```yom
pub fn signum(value: int) -> int
pub fn is_even(value: int) -> bool
pub fn is_odd(value: int) -> bool
```

`signum` returns `-1`, `0` or `1` (with postconditions
`result >= -1` and `result <= 1`). `is_even` and `is_odd` use the
language remainder, so negative values behave mathematically:
`is_even(-4)` is `true`, `is_odd(-4)` is `false`, and the minimum
works (`is_even(-9223372036854775808)` is `true`).

## Greatest common divisor and least common multiple

```yom
pub fn gcd_checked(a: int, b: int) -> Option[int]
pub fn lcm_checked(a: int, b: int) -> Option[int]
```

`gcd_checked` returns the non-negative greatest common divisor;
`gcd_checked(48, 36)` is `12` and `gcd_checked(0, 0)` is `0`. The
gcd of the minimum with `0` or itself is `9223372036854775808`,
which does not fit in `int`, so those cases return `None` (the gcd
of the minimum with, say, `8` is `8` and succeeds). The computation
works with negated magnitudes, so it never negates the minimum.

`lcm_checked` returns `0` when either argument is `0`, and otherwise
the least common multiple, or `None` when it does not fit:
`lcm_checked(4, 6)` is `12`, `lcm_checked(9223372036854775807, 2)` is
`None`.

## Powers and factorials

```yom
pub fn pow_checked(base: int, exponent: int) -> Option[int]
pub fn factorial_checked(value: int) -> Option[int]
```

`pow_checked` returns `Some(base^exponent)` when it fits, and
`None` for a negative exponent or an overflowing result.
`pow_checked(0, 0)` is defined as `Some(1)`. Bases `0`, `1` and
`-1` answer immediately for any non-negative exponent; for
`|base| >= 2` an overflowing exponent is detected within 63 steps,
so no input makes the function loop for long. `pow_checked(2, 63)`
is `None`; `pow_checked(-1, 101)` is `Some(-1)`.

`factorial_checked` returns `Some(value!)` for `value >= 0` when it
fits (`factorial_checked(5)` is `120`), and `None` for a negative
argument or when the result exceeds `int` (first at `21`).

## Floor and ceiling division, Euclidean remainder

```yom
pub fn div_floor(a: int, b: int) -> Option[int]
pub fn div_ceil(a: int, b: int) -> Option[int]
pub fn rem_euclid(a: int, b: int) -> Option[int]
```

Plain `/` truncates toward zero. These variants name the other
roundings explicitly and return `None` for a zero divisor (and for
the minimum divided by `-1` in `div_floor`/`div_ceil`, whose
quotient does not fit):

- `div_floor(-7, 2)` is `-4`; `div_ceil(-7, 2)` is `-3`.
- `rem_euclid` always returns a value in `0 <= r < |b|`:
  `rem_euclid(-7, 2)` and `rem_euclid(7, -2)` are both `1`. For the
  minimum with divisor `-1` it returns `Some(0)`, the mathematical
  remainder, without evaluating the trapping expression.

## Midpoint and integer square root

```yom
pub fn midpoint(a: int, b: int) -> int
pub fn sqrt_floor(value: int) -> Option[int]
```

`midpoint` returns the average of `a` and `b` rounded toward
negative infinity, computed without overflow for every pair:
`midpoint(-9223372036854775808, 9223372036854775807)` is `-1` and
`midpoint(9223372036854775807, 9223372036854775807)` is the maximum.

`sqrt_floor` returns the largest `int` whose square is at most
`value`, or `None` for a negative argument.
`sqrt_floor(17)` is `4` and `sqrt_floor(9223372036854775807)` is
`3037000499`. The search compares `mid <= value / mid`, so it never
forms a square that could overflow.

## Not provided

There are no floating-point operations, trigonometric or
transcendental functions, bitwise or shift operations, or
array statistics in this slice: the language has no bitwise or
shift operators for bundled code to reuse, no transcendental
primitives are exposed to Yom library code, and bundled functions
take only scalar parameters, so nothing here accepts a collection.
Exact integer arithmetic that needs more than one return value is
expressed with the checked `Option` forms above.
