# Yom working plan

**Use this plan to choose priorities going forward.** Our first release target
is [Yom Core v0.1](CORE.md). Start each session with [current work](../planning/CURRENT.md).

The six milestones describe outcomes, not new phase numbers. The
[phase roadmap](PHASES.md), [task ledger](../planning/roadmap.json) and
[gate record](../planning/progress.json) still control what may start.
If a milestone needs new work, reordered dependencies or a deferred prerequisite,
bring the smallest proposed scope to the owner first. Never skip a gate.

## 1. Stabilize the compiler

Finish both Phase 2 tracks: review P2.01–P2.18 and correct P2.19–P2.25.
Fix source protection, aggregate storage, contract purity, nested mutation,
read-only borrowing, recursion and frontend conformance before adding features.

**Done when:** blocking findings are resolved, applicable debug, release,
interpreter/native, ownership and sanitizer checks pass, independent reviews
are accepted and the owner approves the Phase 2 gate.

## 2. Simplify the compiler

**Owner-approved direction: write small programs before designing the
standard library.** After Phase 2 approval, prepare these three work orders
in sequence. These are planning labels, not new ledger IDs.

1. **Core Applications 01.** Write seven single-file Yom programs using only
   existing features and fixed inputs: calculator, bank account simulator,
   student grading, inventory tracker, shopping cart, sorting and searching,
   and loan repayment calculator. Record expected output, representative
   failure cases and any workarounds. Check interpreter and native behavior.
2. **Core Library 01.** Use those examples to identify the smallest useful
   standard library. For each operation, name the program that needs it and
   show the intended call and failure behavior. Consider console I/O, text,
   conversions, math, collections, files, paths, OS arguments, time and JSON.
   These are candidates, not promised modules or APIs.
3. **Core Simplicity 01.** Audit the language and compiler using the examples.
   Show where a human or coding agent could misunderstand ownership, need
   boilerplate or struggle to correct an error. Prioritize safe simplifications
   that address those cases and duplicated rules that have caused defects.

Scope the library here; implement it in Milestone 4 as prerequisites permit.
Prefer Yom for library logic and a small native interface for low-level
operations. Review whether P5.09–P5.10 (modules and library loading) need
all preceding interoperability tasks. Any change to dependencies requires
separate owner approval.

Give ownership properties, builtin
signatures and access rules, predicate checks and diagnostic codes one authority
each. Reuse fixture and temporary-file helpers. Keep independent execution
and verification checks. Split a module only when doing so clarifies responsibility.

Think in five areas: foundation, frontend, semantic checks, execution and
developer tools. This does not require a crate merger or a rewrite.

**Done when:** the seven programs, minimum library scope and simplicity audit
are documented, and each selected refactor removes a documented source of duplication,
preserves behavior and passes its regression suite. Measure before changing
test compilation; keep test processes isolated.

## 3. Complete core safety

After the required gate, prioritize read-only, mutable and consuming parameters,
exclusive access, borrow escape checks, resource cleanup, `Option`, `Result`
and `?`. Keep predictable ownership without user-written lifetimes.

**Done when:** examples demonstrate normal and early-return cleanup, and
negative tests reject conflicting access, escaping borrows and invalid moves.
Recoverable errors remain distinct from contract failures.

## 4. Make Yom practical

Use small applications to decide which library features to build:

| Application | What it should demonstrate |
|---|---|
| Calculator | Input, arithmetic and recoverable errors |
| Task manager | Collections, text and file persistence |
| File processor | Scoped resources and error cleanup |
| Configuration reader | JSON and useful invalid-input diagnostics |
| Accounting tool | Validated state changes and contracts |

Add only the I/O, filesystem, text, math, collections, JSON, time and OS
operations these examples need. Justify any generic or interoperability
prerequisite separately.

**Done when:** the examples build and run from documented commands, with
expected output and failure cases checked in.

## 5. Make Yom easy to use

Provide a short path from creating a project to checking, running, testing,
formatting and building it. Keep diagnostics stable across human and JSON
output. Show what went wrong, where it happened and a safe next action.

**Done when:** a new developer or coding agent can follow the guide, build
an example and correct a representative mistake without reading compiler code.

## 6. Validate and release

Run conformance, ownership, contracts, negative cases, differential execution
and applicable sanitizer checks. Record toolchains, workloads and limitations.
Compare equivalent examples against Go, Rust and Python where meaningful:
runtime, memory, latency, build time, binary size and ease of implementation.
Track whether agents can complete the same tasks correctly.

**Done when:** reproducible evidence, known limitations, documentation and
independent review support an explicit owner release decision. Tests are
evidence, not proof of memory safety or performance superiority.

## What waits

- **Memory:** shared and weak handles, atomic reference counting, arenas,
  generational handles and advanced ownership optimizations.
- **Language and runtime:** advanced generics and traits, complex concurrency,
  async networking and distributed execution.
- **Ecosystem:** solver-based verification, advanced optimizations, additional
  platforms, a package registry and self-hosting.

Deferral changes priority, not the language specification or the ledger.
Before adding complexity, answer five questions:

1. Which real application needs it?
2. Why can't existing features solve it safely?
3. Can we teach it with one small example?
4. Can an agent use it correctly from the signature and diagnostics?
5. What evidence justifies the implementation and maintenance cost?

If the answers are weak, simplify or defer. For semantic changes, propose an
ADR first. Follow the [engineering and review rules](AGENTS.md) and
[remote validation instructions](../AGENTS.md).
