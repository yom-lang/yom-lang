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
package fallback for it. In addition to `clamp`, the module exports
integer `min(a: int, b: int) -> int` and `max(a: int, b: int) -> int`,
implemented in Yom by comparison only.

## `clamp`

```yom
pub fn clamp(value: int, low: int, high: int) -> int
```

Returns `value` limited to the inclusive range `[low, high]`: a value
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
