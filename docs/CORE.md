# Yom Core v0.1

Yom is a readable native language for people and coding agents. The goal is
to write a useful program without learning how the compiler manages memory.

**This is the release target, not a claim that every feature is available.**
See [current work](../planning/CURRENT.md) for status and the
[working plan](WORKING_PLAN.md) for delivery priorities.

## Five principles

| Principle | What it means in practice |
|---|---|
| Simplicity | Prefer one obvious spelling and small, composable rules. |
| Safety | Check ownership, initialization, bounds and arithmetic. Keep checks in release builds. |
| Correctness | State assumptions and guarantees in the program with native contracts. |
| Performance | Compile to native code. Measure real applications before adding optimizations. |
| Agent friendliness | Make intent visible in signatures. Give people and tools the same diagnostic codes and source locations. |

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

## Release scope

**Linux x86-64 and native Windows x86-64 are both required for Core v0.1.**
Today the compiler emits Linux executables only. For release, the same Yom
source and `yom check`, `yom run`, `yom test` and `yom build` commands must
work on both systems. A native Windows build produces an `.exe` and runs
without WSL. Neither platform gets weaker ownership or contract checks.

| Area | Foundation being stabilized | Further v0.1 targets, subject to gates |
|---|---|---|
| Language | Indentation, functions, `let`/`var`, local inference, branches, loops, `int`, `float`, `bool`, `string` | Keep common code independent of specialized numeric types |
| Data and memory | Structs, methods, arrays, buffers, ownership and cleanup | Checked parameter modes, scoped borrowing, practical collections |
| Correctness | `requires`, `ensures`, `assert`, invariants and restricted scalar `old` | `Option` for absence, `Result` and `?` for recoverable errors, resource scopes |
| Applications | Single-file programs and tests on Linux x86-64 | Files, text, basic I/O, JSON and small command-line applications |
| Tools | `yom check`, `build`, `run`, `test` with a source path; human and JSON diagnostics | Project creation, formatting and project-level commands |

Keep shared ownership, weak handles, atomic reference counting, arenas and
advanced optimization outside the core learning path. Revisit them only when
a real application shows why simpler ownership is insufficient.

For exact behavior, use [language](LANGUAGE.md), [grammar](GRAMMAR.md),
[types](TYPE_SYSTEM.md), [ownership](ADR-005.md), [memory](MEMORY_MODEL.md)
and [contracts](CONTRACTS.md). This guide does not override those specifications.
