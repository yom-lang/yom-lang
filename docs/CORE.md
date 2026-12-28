# Yom Core v0.1

Yom is a readable native language for people and coding agents. The goal is
to write a useful program without learning how the compiler manages memory.

**This is the release target, not a claim that every feature is available.**
See [current work](https://github.com/yom-lang/yom-lang/blob/main/planning/CURRENT.md)
for status and the [working plan](WORKING_PLAN.md) for delivery priorities.

## Five principles

| Principle | What it means in practice |
|---|---|
| Simplicity | Prefer one obvious spelling and small, composable rules. |
| Safety | Check ownership, initialization, bounds and arithmetic. Keep checks in release builds. |
| Correctness | State assumptions and guarantees in the program with native contracts. |
| Performance | Compile to native code. Measure real applications before adding optimizations. |
| Agent friendliness | Make intent visible in signatures. Give people and tools the same diagnostic codes and source locations. |

## Python-like readability

**Core v0.1 must pass a readability review before release.** Use the
[seven Core applications](../examples/core/README.md) as the benchmark.
Compare each with a straightforward Python solution to the same problem,
using the same inputs and error cases. Compare what a reader has to
understand, not punctuation or line counts.

For each program, an independent reviewer must be able to:

1. Trace the main calculation and explain a failure case from the source
   and this guide, without consulting compiler internals.
2. Identify what changes and who owns each value from local code and
   function signatures. Keep types, contracts and ownership checks visible.
3. Make a small change, such as adjusting a grade threshold, and predict
   its effect. Check the prediction against the program's output.

Record any extra nesting, repeated bookkeeping or unfamiliar rules that
Python avoids. Explain what safety or correctness benefit each buys, or
simplify it. **Unexplained complexity or missing review evidence blocks
release.** Shorter code does not justify weaker checks.

## Start with one function

```yom
fn withdraw(balance: int, amount: int) -> int:
    requires amount > 0
    requires amount <= balance
    ensures result == balance - amount
    return balance - amount

fn main():
    let remaining = withdraw(100, 30)
    print(remaining)
```

The program prints `70`. A precondition checks the arguments before the body
runs. A postcondition checks the result before it reaches the caller. A failed
contract stops execution; it does not represent a recoverable application error.

## Two ways to loop

Use `while` when a condition decides whether to repeat. Use `for` when
visiting collection items or stepping through a range. These are the only
two loop constructs in Core. `break` and `continue` control a loop; they
are not additional loop forms.

`while` works today. The following `for` examples show the intended
reading style, not syntax the compiler accepts yet:

```yom
for score in scores:
    print(score)

for i in 0..5:
    print(i)
```

## The memory rules to learn

1. **Own.** A uniquely owned value has one owner. Its storage location is the compiler's concern.
2. **Read.** An ordinary parameter permits reading without taking ownership. Copy scalars are passed by value.
3. **Mutate.** Use `var` for reassignment. A `mut self` method can change its receiver within its checked boundary.
4. **Move.** Assignment copies a Copy value. Assigning an owned string or buffer transfers ownership.
5. **Clone.** Ask for a separate copy only when both values are needed.
6. **Clean up.** The compiler drops live owners on normal scope exits. Abort does not guarantee cleanup.

```yom
fn main():
    let first = "Yom"
    let second = first
    print(second)
```

Here `print(first)` after the move would be an error. Use `second` instead.
If both names must remain usable, write `let second = clone(first)`.
No manual frees, reference counting or lifetime annotations are required.

## Recoverable errors

Make failure visible in `Result[T, E]`. Use `?` to return the same error
or an exhaustive `match` to recover or explicitly translate it. Standard
library APIs use typed errors so callers can distinguish cases without
parsing messages. Contract violations remain programming errors.

Core rejects accidentally discarded Results (`E2025`). For example,
in a function with a compatible error type, replace a bare `save_file(path)`
with `save_file(path)?` when the operation returns `Result[void, FileError]`.
That one character makes the possible early return visible. Binding a
result and never handling it, overwriting it, or losing it on a branch,
loop, `?` Err exit or return is likewise an error, with the outcome's
origin and the loss site in the diagnostic; `match` to recover, a
compatible `?`, return/transfer, aggregate storage, or the explicit
`discard_result(...)` opt-out are the accepted explicit dispositions
(see the [mandatory handling rule](ADR-019.md)).

## Release scope

**Linux x86-64 and native Windows x86-64 are both required for Core v0.1.**
The current preview emits native executables on both systems. For Core v0.1
release, the same Yom source and `yom check`, `yom run`, `yom test` and
`yom build` commands must work on both systems. A native Windows build
produces an `.exe` and runs without WSL. Neither platform gets weaker
ownership or contract checks.

| Area | Foundation being stabilized | Further v0.1 targets, subject to gates |
|---|---|---|
| Language | Indentation, functions, `let`/`var`, local inference, branches, loops, `int`, `float`, `bool`, `string` | Keep common code independent of specialized numeric types |
| Data and memory | Structs, methods, arrays, buffers, ownership and cleanup | Checked parameter modes, scoped borrowing, practical collections |
| Correctness | `requires`, `ensures`, `assert`, invariants and restricted scalar `old` | `Option` for absence, `Result` and `?` for recoverable errors, resource scopes |
| Applications | Single-file programs and tests on Linux x86-64 | Files, text, basic I/O, JSON and small command-line applications |
| Standard library | Compiler-provided operations for single-file programs | All [21 required standard modules](STDLIB.md#required-for-core-v01), importable and tested on both release platforms |
| Tools | `yom check`, `build`, `run`, `test` with a source path; human and JSON diagnostics | Project creation, formatting and project-level commands |

Keep shared ownership, weak handles, atomic reference counting, arenas and
advanced optimization outside the core learning path. Revisit them only when
a real application shows why simpler ownership is insufficient.

For exact behavior, use [language](LANGUAGE.md), [grammar](GRAMMAR.md),
[types](TYPE_SYSTEM.md), [ownership](ADR-005.md), [memory](MEMORY_MODEL.md)
and [contracts](CONTRACTS.md). This guide does not override those specifications.
