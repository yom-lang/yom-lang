# Manifesto

Python-like readability, Rust-inspired safety, Go-like build and deployment. Prefer one obvious spelling, explicit ownership transfer, inferred local types, immutable defaults, deterministic cleanup and native binaries. Human and agent tooling share the compiler semantic database. No mandatory tracing GC, inheritance, macros, self-hosting or GUI framework in the initial roadmap. Safety is a requirement, not a claim until validated.

Behavioral correctness is a foundational pillar: native Design by Contract.

Reuse mature Rust and C libraries by default. Give applications ordinary Yom
imports, ownership, errors and contracts. Keep library-specific behavior in
packages rather than adding compiler features for each library. See the
[native integration architecture](ADR-033.md).

## Memory: teach the rules, not the runtime

Keep ownership as the foundation. A developer or coding agent should be
able to predict what happens from the assignment or function signature:

- Assignment copies a Copy value. For a uniquely owned value such as a
  string, assignment moves it. Use `clone` only when both values are needed.
- Ordinary parameters let a function read a value without taking ownership.
  Make mutation and ownership transfer explicit at call boundaries.
- The compiler handles cleanup on normal scope exits. No manual frees or
  lifetime annotations. Abort does not guarantee cleanup.

For example, after `let b = a` moves a string, use `b` instead of `a`.
If both must remain usable, write `let b = clone(a)` instead.

These are design rules, not a claim that every check is implemented.
See `ADR-005.md` for the precise rules and `PHASES.md` for availability.
Keep shared and weak handles, atomic reference counting, arenas and advanced
memory optimizations out of the core learning path. Defer implementation
until a real application demonstrates a need that simpler ownership cannot
reasonably meet. This priority does not remove roadmap items or alter gates.
