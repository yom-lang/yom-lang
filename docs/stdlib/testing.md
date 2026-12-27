# `std.testing` — integer assertion helpers

Bundled module `std.testing` (ADR-017, P3.28), implemented in Yom in
`stdlib/std/testing.yom` and loaded by the same explicit catalog as
`std.math` (ADR-015). Import the module, then call through its final
path segment:

```yom
import std.testing

test "integer assertions pass":
    testing.assert_eq_int(3, 3)
    testing.assert_ne_int(3, 4)
```

`yom test` reports one passing test for the example above.

## API

| Function | Meaning |
|---|---|
| `pub fn assert_eq_int(actual: int, expected: int)` | Succeeds (returns void) when `actual == expected`; otherwise the test fails. |
| `pub fn assert_ne_int(actual: int, expected: int)` | Succeeds (returns void) when `actual != expected`; otherwise the test fails. |

Both helpers are ordinary void functions over `int`. There are no
custom failure messages, no return value to inspect, and no second
test runner: each helper is a single native `assert` in the bundled
Yom source, so a failure is the usual `assertion failed` trap and the
built-in runner reports it as an ordinary test failure (`FAILED`,
nonzero exit), in debug and release builds alike. The helpers may
also be called from ordinary code; a failure there traps like any
failed `assert`.

Failure location is the `assert` line inside the bundled
`std/testing.yom` — for example the equal helper traps at
`assert actual == expected`. The interpreter keeps that span's bundled
file identity (`std/testing.yom`); the native trap line carries only
`line`/`column` (an existing runtime limitation: it does not name the
file), so read native failure lines against `stdlib/std/testing.yom`,
not against your test file. The keys to tell the two helpers apart in
a report are the test name plus that line.

## Combining modules

Modules compose by identity, not by spelling. A file may import
`std.math` and `std.testing` together and pass one module's result to
the other:

```yom
import std.math
import std.testing

fn main():
    testing.assert_eq_int(math.min(3, 4), 3)
    testing.assert_ne_int(math.max(3, 4), 3)
    print(math.max(3, 4))

test "math and testing compose":
    testing.assert_eq_int(math.min(3, 4), 3)
    testing.assert_ne_int(math.min(3, 4), 4)
```

Both backends (interpreter and native) run this identically; `main`
prints `4` and the test passes.

## Errors

The helpers take exactly two `int` arguments. Calling with the wrong
number of arguments is a compile-time `E2010` at the call in your
file, and no executable is produced:

```yom
import std.testing

test "wrong arity":
    testing.assert_eq_int(3)
```

Passing a non-`int` argument is the ordinary type error (`E2005`).

## Scope

Integer equality only. Float, string and boolean assertion helpers,
assertion messages, soft (collect-and-continue) assertions and
test-runner interception are deliberately out of scope for this first
slice; each needs its own reviewed work order. Conformance fixtures
live in `fixtures/phase-3/std_testing/`.
