# Yom working plan through Alpha 1 (historical)

**Superseded by the [developer experience plan](WORKING_PLAN.md).** Our first release target
is [Yom Core v0.1](CORE.md). Start each session with
[current work](https://github.com/yom-lang/yom-lang/blob/main/planning/CURRENT.md).

The six milestones describe outcomes, not new phase numbers. The
[phase roadmap](PHASES.md), [task ledger](../planning/roadmap.json) and
[gate record](../planning/progress.json) still control what may start.
If a milestone needs new work, reordered dependencies or a deferred prerequisite,
bring the smallest proposed scope to the owner first. Never skip a gate.

## 1. Stabilize the compiler

Finish both Phase 2 tracks: review P2.01–P2.18 and correct P2.19–P2.26.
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

All [21 standard modules](STDLIB.md#required-for-core-v01) are required
for Core v0.1. Start each as soon as its dependencies and gates permit.
Prepare examples and failure cases now. The two approved early packages
are scheduled below. The owner approved [early bundled imports](ADR-015.md)
as P3.26 after P3.07 and P3.25, before P3.08.
After the application-first sequence, use [P3.20](../planning/phase-03/P3.20.json)
to isolate target layout, ABI, linking and executable naming. Keep language
rules, safety checks and the CLI shared.

Prefer Yom for library logic and a small native interface for low-level
operations. P5.09–P5.10 extend P3.26 to general module graphs and keep
their existing prerequisites.

Start with [local folder dependencies](ADR-010.md#local-development-p518)
(P5.18). Build directly from working files so edits are visible on the
next build without publishing or refreshing. For distribution, use pinned
GitHub dependencies (P5.19) and reproducible locks (P5.20). Normal builds
reuse verified Git sources and fetch only missing ones automatically.
Refresh Git sources explicitly without upgrading.
No separate offline flag or Yom registry is required. See the
[proposed workflow](ADR-010.md#library-distribution-via-github).

Give ownership properties, builtin
signatures and access rules, predicate checks and diagnostic codes one authority
each. Reuse fixture and temporary-file helpers. Keep independent execution
and verification checks. Split a module only when doing so clarifies responsibility.

Think in five areas: foundation, frontend, semantic checks, execution and
developer tools. This does not require a crate merger or a rewrite.

The owner agreed to [protect built-in type names and warn when declarations
hide built-in functions](ADR-014.md). [P3.25](../planning/phase-03/P3.25.json)
runs alongside pattern matching in an isolated worktree.

**Done when:** the seven programs, minimum library scope and simplicity audit
are documented, and each selected refactor removes a documented source of duplication,
preserves behavior and passes its regression suite. Measure before changing
test compilation; keep test processes isolated.

## 3. Complete core safety

After the required gate, prioritize read-only, mutable and consuming parameters,
exclusive access, borrow escape checks, resource cleanup, `Option`, `Result`
and `?`. Keep predictable ownership without user-written lifetimes.

In parallel with P3.13–19, the [transfer follow-up](ADR-025.md) tracks multiline
contracts, Result-aware postconditions and clearer failure diagnostics.
Coordinate with native Windows work; these are not Alpha 1 prerequisites.

Owner-approved application improvements, in scheduling order:

1. Immediately after P3.01, [P3.22](../planning/phase-03/P3.22.json):
   fixed-array `len`, integer `to_string` and `else if`.
2. In parallel with P3.22 after P3.01, [P3.24](../planning/phase-03/P3.24.json):
   basic VS Code support confined to `editors/vscode/`, using the existing
   CLI and schema v1. Final integration and review wait for P3.22 acceptance
   and editor checks against the seven updated examples.
3. After P3.10, P3.22 and P3.30, [P3.23](../planning/phase-03/P3.23.json):
   `read_line` and `parse_int` with recoverable errors.

For each package, revisit all seven examples, simplify where useful and
compare readability, length and backend behavior. Preserve unattended
tests. Scheduling does not freeze signatures or approve semantic changes.

**Loop direction:** Keep only [`while` and `for`](CORE.md#two-ways-to-loop).
Prefer collection iteration when the index is only used to fetch an item,
and ranges when the number itself matters. A Phase 3 work order for fixed
arrays and integer ranges is proposed, not scheduled. Resolve range bounds,
borrowing, mutation, cleanup and loop invariants in an ADR before implementation.
[P4.16](../planning/phase-04/P4.16.json) covers general iteration protocols,
not another loop construct.

**Done when:** examples demonstrate normal and early-return cleanup, and
negative tests reject conflicting access, escaping borrows and invalid moves.
Recoverable errors remain distinct from contract failures.

## 4. Make Yom practical

Start with [P3.21](../planning/phase-03/P3.21.json) after core safety and
target abstraction. Build and run native Windows x86-64 executables before
Phase 4 shared memory work. Linux ARM64 and macOS remain in Phase 8.

Use small applications to decide which library features to build:

| Application | What it should demonstrate |
|---|---|
| Calculator | Input, arithmetic and recoverable errors |
| Task manager | Collections, text and file persistence |
| File processor | Scoped resources and error cleanup |
| Configuration reader | JSON and useful invalid-input diagnostics |
| Accounting tool | Validated state changes and contracts |

Package 3 covers file persistence, arguments, text formatting, financial
rounding, collections as needed, and JSON configuration. Keep existing
task dependencies and gates.

Use these applications to prioritize operations within the required modules.
Justify any generic or interoperability prerequisite separately.

**Done when:** the examples build and run from documented commands, with
expected output and failure cases checked in.

## 5. Make Yom easy to use

**Editor and agent support** uses one compiler analysis engine, not one
implementation per client. Deliver in three stages:

1. **Early (P3.24):** VS Code file recognition, highlighting, indentation,
   snippets, explicit CLI commands and compiler diagnostics on save.
2. **Before Core v0.1 release (P7.01–P7.15):** formatting, a shared language
   server, completion, hover, definitions, references, ownership and contract
   information, and structured queries for agents. Extend the same extension.
   Document setup for other LSP clients as compatibility is verified.
3. **Later:** debugging, profiling, refactoring and advanced code actions.

Specific query spellings and editor distribution channels are not frozen.

Provide a short path from creating a project to checking, running, testing,
formatting and building it. Keep diagnostics stable across human and JSON
output. Show what went wrong, where it happened and a safe next action.

**Done when:** a new developer or coding agent can follow the guide, build
an example and correct a representative mistake without reading compiler code.

## 6. Validate and release

The first developer preview, [Yom v0.1.0-alpha.1](../planning/releases/v0.1.0-alpha.1.md),
requires both Linux x86-64 and native Windows x86-64 packages from the same
commit. Wait for P3.30, P3.23 and P3.21, clean installation checks on both
hosts, independent review and explicit release approval.

### Core v0.1 release

Require conformance evidence for all 21 modules in [STDLIB.md](STDLIB.md),
including working imports and examples on both release platforms.

**Python-like readability is required for Core v0.1.** Apply the
[Core readability criteria](CORE.md#python-like-readability) to all seven
programs. Record the comparison, predicted and observed change, remaining
friction and independent verdict for each. Passing execution tests alone
does not satisfy this requirement.

**Release requires both Linux x86-64 and native Windows x86-64.** Run the
same seven programs and negative fixtures on each OS in debug and release.
Compare interpreter and native output, exit behavior, diagnostic codes and
source spans. Verify that each host builds and runs its own executables.
Record remote validation evidence for each OS; WSL and cross-compilation
alone do not establish Windows support.

Run conformance, ownership, contracts, negative cases, differential execution
and applicable sanitizer checks. Record toolchains, workloads and limitations.
Compare equivalent examples against Go, Rust and Python where meaningful:
runtime, memory, latency, build time, binary size and ease of implementation.
Track whether agents can complete the same tasks correctly.

**Done when:** reproducible evidence, known limitations, documentation and
independent review support an explicit owner release decision. Tests are
evidence, not proof of memory safety or performance superiority.

## Phase 6 direction: stackless structured concurrency

Teach `parallel` first for independent work and `async`/`await` for explicit
suspension. Use one built-in scheduler for both, with compiler-generated
state machines rather than a growing stack per task. Preserve the
[concurrency rules](CONCURRENCY.md) for ownership, scoped joining,
cooperative cancellation and cleanup.

The owner approved [supervised background tasks](ADR-022.md) as the
direction for work that outlives its creator. Use an explicit owner, task
IDs, owned handles, bounded queues and mandatory failure handling. Review
the [Phase 6 proposal](../planning/phase-06/supervised-tasks.md) before
assigning implementation work.

Treat CPU-bound and I/O-bound work as equal design priorities under the
same `parallel` construct. Start with an event loop for asynchronous I/O.
Use a bounded worker pool for multicore computation and a separate pool
for blocking foreign calls. A single event loop does not provide CPU
parallelism. Keep thread management out of ordinary application code.

Measure CPU speedup against sequential execution as core counts increase.
Under mixed loads, check that long computations do not starve I/O or delay
cancellation excessively. Use those results to decide whether scheduling
optimizations such as work stealing are needed.

Compare equivalent workloads with Go goroutines and Rust async on Linux
and Windows. Measure suspended-task memory, peak process memory, task
creation, cancellation and throughput. Do not assume a fixed task size or
a memory advantage. This direction does not advance the Phase 6 gate.

## What waits

- **Memory:** shared and weak handles, atomic reference counting, arenas,
  generational handles and advanced ownership optimizations.
- **Language and runtime:** advanced generics and traits, complex concurrency,
  async networking and distributed execution.
- **Ecosystem:** solver-based verification, advanced optimizations, platforms
  beyond Linux and Windows x86-64, a package registry and self-hosting.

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
