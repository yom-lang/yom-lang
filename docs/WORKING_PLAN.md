# Yom working plan

**Alpha 4 practical applications shipped; Alpha 5 everyday programming is
underway.** Start with
[current work](../planning/CURRENT.md).

[Alpha 1](../planning/releases/v0.1.0-alpha.1.md) shipped the native compiler
for Windows and Linux x86-64. [Alpha 2](../planning/releases/v0.1.0-alpha.2.md)
added the VS Code editor experience, and
[Alpha 3](../planning/releases/v0.1.0-alpha.3.md) adds formatting and live
compiler-backed intelligence.

## Feature decisions

Design for the complete developer workflow first. Prefer one reusable
implementation across platforms, tools and ordinary applications. Give a
concrete reason for each restriction. Where resource use is a caller choice,
provide a sensible default and an explicit way to change it rather than a
fixed ceiling. Preserve ownership, contracts, trust boundaries and platform
correctness. Record genuine platform limits separately from policy defaults.

## Native library reuse

Build [Rust and C integration](ADR-033.md) alongside Alpha 5 in the
[isolated Phase 4 track](../planning/native-integration.md). Start with
one native harness against both providers. Exercise SQLite ownership and
offline consumption independently after the SDK. The unchanged Yom consumer
is the production integration test once the language boundary is approved.

## Windows-first delivery

Start each milestone with the Windows x64 user journey: ordinary PowerShell,
VS Code launched from the desktop, a per-user installation and native MSVC
discovery. Write Windows instructions first and prioritize Windows setup
blockers when scheduling fixes. Use this workstation for setup inventory;
run builds and validation remotely on native Windows Actions, with Linux
in parallel under the [remote workflow](../AGENTS.md). Neither host waits
for the other to start. Both remain required for release.

## Release milestones

Windows are initial estimates from DX kickoff, not deadlines. Re-estimate after
DX.07 using actual delivery time, setup failures and reviewed prerequisites.
Publication is a separate owner decision for each release and channel.

| Target | Planning window | User-visible acceptance scenario |
|---|---|---|
| Alpha 2 · Editor setup | Weeks 1–2 | Install compiler and extension, open a starter, fix an underlined error and run it on both hosts. |
| Alpha 3 · Code intelligence | Weeks 3–6 | Format a file, discover an API, navigate to its definition and explain an ownership or contract diagnostic. |
| Alpha 4 · Practical applications | Weeks 7–12 | Build a multi-file CLI with local imports, arguments, configuration, persistence and recoverable errors. |
| Alpha 5 · Everyday programming | Weeks 13–18 | Implement a task manager with collections, iteration, text processing and reproducible dependencies. |
| Beta 1 · Integration | Readiness review | Complete the application and editor journeys from clean installs; triage regressions and document limitations. |
| [Core v0.1](CORE.md) | Evidence and owner approval | Meet the full Core criteria below. Phase 9 stable release retains its separate gates. |

## Alpha 2: Phase 3.5 developer experience

The [seven DX orders](PHASES.md#phase-35--developer-experience) open ledger
Phase 4 under the approved P3 gate. [DX.01](../planning/phase-04/DX.01.json)
starts alongside DX.04–07 under the [parallel plan](../planning/phase-04/parallel.md).
DX.02 and DX.03 start together after the audit. Integrate all seven before
P4.01. The numbers below identify work packages, not a serial schedule.
Use the existing extension,
compiler and schema-v1 diagnostics. No formatter or language server dependency.

1. Compare the published compiler, grammar, extension and getting-started path.
2. Bring highlighting, indentation, comments, brackets and snippets up to date.
3. Discover the installed CLI, support an explicit user override, and make
   save, trust, stale diagnostics and failed commands predictable.
4. Produce one versioned VSIX with a checksum. Prepare a Marketplace listing
   and resolve publisher identity and licensing before requesting publication.
5. Validate the packaged extension and CLI in fresh VS Code profiles outside
   the checkout on native Windows and Linux. Verify visible output as well as
   token scopes. Installation from VSIX must work independently of a store.
6. Ship a short human and agent guide covering prerequisites, `yom new`,
   opening `src/main.yom`, running, checking, testing, building and recovery.
7. Measure the journey and submit a release-readiness report. Include the
   [Alpha 2 checklist](../planning/releases/v0.1.0-alpha.2.md).

**Before:** opening `main.yom` after installing only Alpha 1 can show plain
text. **After:** VS Code identifies Yom without a workspace setting. Changing
`print(42)` to `print(42) @` and saving in a trusted folder points to `@`;
removing it clears the error. Only an explicit Run executes the program.
The beginner learns no new Yom syntax to enable the editor.

## Accelerated work after Alpha 2

The [ledger](../planning/roadmap.json), [gates](../planning/progress.json) and
[engineering rules](PHASES.md#governance) control implementation. Release
priority does not by itself unlock a later phase. During Alpha 2, the Lead
prepares the following dependency changes for independent design review.
At DX.07, present concrete work orders, interfaces, fixtures, retained gates and
any schedule impact to the owner **before dispatching further implementation**.
Use reviewed early Phase 4 work orders for bounded capabilities; reconcile
later integration tasks explicitly so work is neither duplicated nor credited
twice. Record approved dependencies in the ledger before starting them.

| Delivery | Bring forward | Dependency decision to resolve |
|---|---|---|
| Alpha 3 | Trivia preservation and idempotent `yom fmt` (P7.01–02); shared semantic facts, symbols, types, ownership and contracts (P7.03, 05–08, 27); LSP lifecycle, hover, references, definitions, signature help, completion and VS Code integration (P7.12–15) | Define a single-file, versioned compiler snapshot for incomplete buffers. Separate this from full incremental analysis, dependency/call graphs and advanced fixes. Keep compiler facts authoritative for both LSP and agent JSON. |
| Alpha 4 | User modules, deterministic loading, OS services, JSON configuration, manifests and local dependencies (P5.09–15, 17–18) | Review P5.09's dependency on foreign wrappers. Specify the smallest safe two-host interface for `std.env`, `std.fs` and `std.process`, including typed errors, cleanup, path encoding and process status. Identify any required collection work before promising JSON support. |
| Alpha 5 | Necessary generics and trait foundations, lists, maps, sets, iteration and contracts (P4.01–06, 14–16, 19–20); strings and pinned Git dependencies with locks (P5.19–20) | Review the P4.13 → P4.14 dependency against real programs. Specify fixed-array and range `for` bounds, borrowing, mutation, cleanup and invariants in an ADR before implementation. Follow [ADR-010](ADR-010.md) for local-first dependencies. |

Prioritize the smallest useful application over advanced traits, shared/weak
handles, atomic RC, callbacks, concurrency and advanced optimization. Retain
all required safety and stress tests. Later phases still own full integration,
networking, hardening, additional platforms, compatibility and stable release.
See the [Alpha 1 plan](WORKING_PLAN_ALPHA1.md) for prior decisions.

## Benchmarks and allocation

Initial effort guide: editor/tooling 35%, practical applications and library
25%, language productivity 15%, measurement 10%, onboarding 10%, release
engineering 5%. Review and safety checks apply throughout. Prioritize the
next deliverable when work competes for the same people or builder.

- **Usability first:** collect the [DX baseline](../planning/releases/v0.1.0-alpha.2.md#measurement-protocol)
  on both hosts. Repeat for each preview. Extend to formatting, navigation,
  file access, imports and dependencies as they ship. Track humans and agents
  separately; record unsupported tasks rather than assigning them zero time.
- **Application evidence:** progress from calculator and grading to persistent
  tasks, CSV processing, JSON configuration, accounting, a multi-file CLI and
  later an HTTP service. Record identical inputs, outputs and failure cases
  before comparing implementation effort, latency, memory or throughput.
- **Native performance:** keep [P3.36 raw evidence](../benchmarks/reports/README.md)
  immutable. Run the [P3.37 measurement prerequisite P0](../benchmarks/reports/performance-analysis.md#ranked-follow-up-experiments)
  alongside delivery when authorized and resourced: at least three independent
  runs per host, Linux noise analysis, separate memory/allocation, CPU and
  artifact measurements. Then investigate E1 sorting, E2 strings, E3 Result,
  E4 arithmetic/contracts and E5 cleanup; monitor E6 startup/build throughout.
  These investigations do not block Alpha 2. Never remove unproven checks.

## Definition of done

For each user-facing change, record positive, negative and boundary evidence,
an example before and after, a safe recovery path, editor and CLI behavior,
human and agent documentation, supported-host results and independent review.
Explain any non-applicable item. Verify accessibility through the intended
package before calling a feature delivered. Track implementation acceptance,
distribution readiness and actual publication separately.

## Core v0.1 release

Require all [21 standard modules](STDLIB.md#required-for-core-v01), working
imports, complete Core editor and agent workflows (P7.01–15 and contract
information), and the independent [seven-program readability review](CORE.md#python-like-readability)
against Python. Record predicted and actual edits, explain complexity, and
resolve missing evidence. Run the seven programs and negative cases on both
native x86-64 hosts in debug and release; compare interpreter/native output,
exit behavior, codes and spans. Require ownership, contracts, differential,
conformance, applicable sanitizer and clean-install evidence, limitations,
independent review and explicit owner approval. Tests are not proofs.

## Phase 6 direction: stackless structured concurrency

Retain the [approved scheduling direction](WORKING_PLAN_ALPHA1.md#phase-6-direction-stackless-structured-concurrency),
[ADR-022](ADR-022.md) and [supervised tasks proposal](../planning/phase-06/supervised-tasks.md).
Keep structured joining, cancellation cleanup, safety and cross-host scaling
measurements in Phase 6.
