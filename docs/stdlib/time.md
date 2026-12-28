# `std.time` — durations, monotonic elapsed time and timestamps (P3.40)

Import the bundled module, then call through its final path segment:

```yom
import std.time

fn main():
    let start = time.monotonic_ns()
    let elapsed = time.elapsed_ns(start, time.monotonic_ns())
    print(time.total_milliseconds(elapsed))
```

The module is bundled Yom source (`stdlib/std/time.yom`), not a
compiler intrinsic except for two narrow trusted private clock
reads described below. There is no current-directory, environment,
network or package fallback for it.

## Representation

There are no nominal time types in this slice: every value is a
plain signed 64-bit `int` count of nanoseconds, and the unit plus
clock are part of each function's documented meaning.

- A **duration** is a non-negative nanosecond count (`>= 0`). The
  constructors (`nanoseconds`, `microseconds`, `milliseconds`,
  `seconds`, `minutes`, `hours`) build durations; `valid_duration`
  tests a raw `int`. Passing a negative raw value where a duration
  is required is a precondition failure (see Failure behaviour).
- An **instant** is a nanosecond count on one specific clock. The
  monotonic clock (for elapsed measurement) and the wall clock
  (for Unix timestamps) have unrelated origins: never subtract
  readings from different clocks, and never compare monotonic
  readings across processes, backends or machines. Only
  differences of readings from the same clock in the same process
  are meaningful.

## Clock reads

| Function | Meaning |
|---|---|
| `monotonic_ns() -> int` | Nanoseconds from a portable monotonic origin. The origin is arbitrary and differs by platform, backend and process; readings never decrease within a process and are unaffected by wall-clock adjustments. `ensures result >= 0`. |
| `unix_ns() -> int` | Nanoseconds since the Unix epoch (1970-01-01T00:00:00Z) from the wall clock; negative before the epoch. A wall-clock adjustment moves this reading. |
| `unix_seconds() -> int` | `unix_ns() / 1000000000`, truncating toward zero (so a pre-epoch time half a second before the epoch reads `0`, not `-1`). |
| `unix_milliseconds() -> int` | `unix_ns() / 1000000`, truncating toward zero. |

Each call reads its clock once. Sub-second granularity is
platform-defined: Linux reports nanoseconds, Windows reports
`GetTickCount64` milliseconds for the monotonic clock and
100-nanosecond `FILETIME` ticks for the wall clock, and the
interpreter uses the host monotonic and system clocks. The units
are nanoseconds everywhere; only the finest representable step
differs.

Elapsed measurement is the monotonic clock's purpose — a system
clock adjustment must not change it:

```yom
import std.time

fn work():
    print("working")

fn main():
    let start = time.monotonic_ns()
    work()
    let elapsed = time.elapsed_ns(start, time.monotonic_ns())
    print(time.total_seconds(elapsed))
```

## Duration constructors and totals

| Constructor | Scale (ns) | Largest accepted argument |
|---|---|---|
| `nanoseconds(value)` | 1 | any non-negative `int` |
| `microseconds(value)` | 1,000 | 9223372036854775 |
| `milliseconds(value)` | 1,000,000 | 9223372036854 |
| `seconds(value)` | 1,000,000,000 | 9223372036 |
| `minutes(value)` | 60,000,000,000 | 153722867 |
| `hours(value)` | 3,600,000,000,000 | 2562047 |

Each constructor requires `value >= 0` and `value` at most the
largest argument in the table, and ensures the result equals
`value` times its scale, so the scaling multiplication can never
overflow. `total_nanoseconds`, `total_microseconds`,
`total_milliseconds` and `total_seconds` convert a duration back,
truncating toward zero (durations are non-negative, so this is
discarding the sub-unit remainder).

## Arithmetic on instants and durations

| Function | Meaning |
|---|---|
| `add(left, right) -> int` | Sum of two durations; requires both non-negative. |
| `elapsed_ns(start, end) -> int` | `end - start` for two readings on the same clock; requires `end >= start` (equal readings give `0`). |
| `difference_ns(later, earlier) -> int` | Signed `later - earlier` with no ordering requirement: a negative result reports that the second reading is earlier, which is how wall-clock rollback is detected. |
| `add_ns(instant, duration) -> int` | Instant moved forward by a duration; requires `duration >= 0`. |
| `subtract_ns(instant, duration) -> int` | Instant moved back by a duration; requires `duration >= 0`. |

For example, a wall-clock rollback is visible rather than hidden:

```yom
let before = time.unix_ns()
let after = time.unix_ns()
print(time.difference_ns(after, before))
```

prints a negative number only if the wall clock moved backwards
between the two reads. Use `elapsed_ns` only with monotonic
readings (or wall readings you have already ordered), because its
precondition rejects a backwards pair instead of reporting a
negative elapsed time.

## Failure behaviour

Nothing fails silently and no reading is ever fabricated:

- **Negative or too-large constructor arguments** fail the
  constructor's precondition (`requires value >= 0` and the bound
  in the table above) before any multiplication runs: a contract
  trap at the bundled-source clause, nothing printed.
- **Negative durations** passed to `total_*`, `add`, `add_ns` or
  `subtract_ns` fail their `requires duration >= 0` precondition.
- **`elapsed_ns` with `end < start`** fails its
  `requires end >= start` precondition. Equal readings are valid
  and give `0`.
- **Overflow in `add`, `add_ns`, `subtract_ns` or
  `difference_ns`** is a checked-arithmetic trap (integer
  overflow), exactly like overflowing `+` elsewhere in the
  language; results never wrap.
- **Clock range overflow**: a monotonic or Unix reading outside
  the signed 64-bit nanosecond range traps as integer overflow
  in the backend instead of wrapping. An operating-system clock
  failure is likewise a fatal trap, never a fabricated `0`.
- **Wrong types or arities** (for example `time.seconds("a")`)
  are rejected at check time (`E2005`/`E2010`) and no executable
  is produced.

These are contract and arithmetic traps, not `Result` errors:
invalid durations and backwards elapsed pairs are caller bugs in
the same sense as reversed `math.clamp` bounds, and the clock
reads themselves have no recoverable failure mode on the
supported platforms.

## Purity in contracts

No `std.time` call may appear in a `requires`/`ensures` clause or
a struct invariant, including the pure helpers: contract
expressions must be pure, and the clock reads obviously change
between evaluations. The trusted private operations behind the
clock reads (`__monotonic_ns`, `__unix_ns`) are bound by resolved
identity only inside `std.time` itself; using either spelling in
entry code is an ordinary undefined name.

## Deterministic fixture

The checked-in fixture
[`fixtures/phase-3/library/clock.yom`](../../fixtures/phase-3/library/clock.yom)
prints only values derived from fixed literal readings plus
boolean flags for live readings (a monotonic interval is
non-negative; a Unix timestamp is after the epoch), so its
output matches `clock.yom.stdout` byte for byte on the
interpreter and on native Linux and Windows. Equal readings,
a simulated wall-clock rollback (`difference_ns(100, 250)` is
`-150`) and truncation (`total_milliseconds(microseconds(1234567))`
is `1234`) are covered with controlled readings rather than the
live clock.
