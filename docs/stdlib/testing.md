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

Both helpers are ordinary void functions over `int` with no return
value to inspect and no second test runner. Under ADR-027 (P3.40) a
direct qualified call is dispatched by its resolved catalog identity
to a caller-location assertion: each argument is evaluated once, in
source order, as an ordinary read (the checking is unchanged), and a
failure is the usual `assertion failed` trap, reported by the
built-in runner as an ordinary test failure (`FAILED`, nonzero
exit), in debug and release builds alike and on both backends. The
helpers may also be called from ordinary code; a failure there
traps like any failed `assert`.

Failure location is your call site, not the bundled helper. The
interpreter trap span is the qualified call in your file, and the
native trap line carries that call's `line`/`column` (the runtime
limitation that native trap lines do not name the file still
applies, so read them against your file). A failure also prints the
actual and expected values to stdout before trapping, for example:

```text
testing assertion failed: actual 3, expected 4
```

`assert_ne_int` words its detail `actual 3, expected different from
3`. The built-in test runner surfaces the detail in its one-line
failure message next to the location:

```text
fatal error: assertion failed at line 4, column 5: actual 3, expected 4
```

Ordinary `assert` statements are unchanged: they still trap at
their own line with no values. The bundled helper bodies in
`stdlib/std/testing.yom` remain the reference check each helper
stands for; direct qualified calls never enter them.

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
custom message parameters, soft (collect-and-continue) assertions
and test-runner interception are deliberately out of scope for this
slice; each needs its own reviewed work order. Conformance fixtures
live in `fixtures/phase-3/std_testing/`.
