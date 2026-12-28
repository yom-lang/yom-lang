# `std.random` — deterministic seeded bounded sampling (P3.40)

```yom
import std.random

fn show_draw(packed: Option[int]):
    match packed:
        case Option.Some(draw):
            print(random.value_of(draw))
        case Option.None:
            print("invalid bound")

fn draw_state(packed: Option[int]) -> int:
    match packed:
        case Option.Some(draw):
            return random.state_of(draw)
        case Option.None:
            return 0

fn main():
    var draw = random.next_bounded(random.new_state(1), 100)
    show_draw(draw)
    draw = random.next_bounded(draw_state(draw), 100)
    show_draw(draw)
    draw = random.next_bounded(draw_state(draw), 100)
    show_draw(draw)
```

This prints:

```text
70
93
85
```

The module is bundled Yom source (`stdlib/std/random.yom`). It is
a Park-Miller multiplicative generator: multiplier 48271, modulus
2147483647 (`2^31 - 1`, prime), state in `1..2147483646`
(`modulus()`, `period()`, `valid_state(state)`). The largest
product the recurrence forms is `48271 * 2147483646`, about
`1.04e14`, far inside `int`, so the sequence is identical on the
interpreter and native backends and can never overflow. For any
valid state the period is 2147483646; state 0 would be a fixed
point and is never valid.

## Threading the state

Bundled modules in this slice hold no mutable global state, so
the caller threads the state explicitly. `next_state(state)`
advances one step (a precondition: the state must be valid, or
the call aborts like any other contract failure). `raw_value`
returns `state - 1` in `0..2147483645`; `next_raw(state)` advances
and returns the new raw value.

Bounded draws go through `next_bounded(state, bound)`, which
advances the state and returns `Option[int]` packing the new
state and the drawn value as `new_state * 2147483647 + value`.
Unpack with `state_of(packed)` and `value_of(packed)` (both take
the packed `int` and require `packed >= 0`). Thread the unpacked
state into the next draw, as in the example above.

`new_state(seed)` maps any `int` seed to a valid state: a seed
already in `1..2147483646` is used unchanged (so `new_state(1)`
is `1` and the example above is reproducible by hand); any other
seed is reduced modulo 2147483646 into the same range, with residue
zero mapped to `2147483646` (so `new_state(0)` and
`new_state(2147483646)` both give `2147483646`, `new_state(2147483647)`
gives `1`, and `new_state(-1)` gives `2147483645`). Seeds that
differ by a multiple of 2147483646 therefore produce the same
sequence — that is expected for a 31-bit state.

## Bounded sampling

```yom
pub fn next_bounded(state: int, bound: int) -> Option[int]
```

Returns `Some(packed)` with `value_of(packed)` in `0..bound-1`,
or `None` when `bound` is outside `1..2147483646`.

Sampling is unbiased: raw values `0..2147483645` (2147483646
values) are drawn by advancing the generator, and any raw value
at or above the largest multiple of `bound` not exceeding
2147483646 is rejected — the generator advances again internally
— before the bounded value is taken by remainder. There is no
modulo bias, and the number of internal advances is not observable
from outside; the packed state is the state that produced the
accepted draw.

## Limits

This generator is for reproducible simulations, games, fuzzing
inputs and tests. It is **not cryptographic**: the sequence is
fully determined by the seed, each state is one multiplication
away from the next, and anyone who learns one state knows every
past and future draw. Never use it for secrets, keys, tokens, or
anything an adversary may predict or influence.

Not provided in this slice: shuffling or sampling from a
collection (bundled functions take only scalar parameters, so
there is no array to shuffle), floating-point draws in `[0, 1)`
(no relied-upon `int`-to-`float` conversion in bundled code), and
a global unseeded generator (there is no module state; seeding
explicitly is the honest interface here, and it keeps every
program that uses it reproducible).
