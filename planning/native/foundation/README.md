# Yom foundations — implementation programme

Lead proposal · 2026-12-31 · baseline `ni/yni@1d95d19` · [audit](../lead-audit-2026-12-31.md)

**Opening slices submitted for review; see [current work](../../CURRENT.md).**
This is the design and handoff plan, not permission
to implement new semantics. No integrations, release or Alpha 5 merge are
authorized. F-numbers are native suborders, not new project phases or completion
credits. The [project gates](../../../docs/PHASES.md) always take precedence.

## The acceptance target

An ordinary package can publish `Result[Image, ImageError]`. A second package
can forward it without redefining the type. An application can read a binary
file, decode once, inspect dimensions and bytes, handle malformed input and
release everything. Replacing the implementation with a qualified C or Rust
adapter changes neither the application nor the meaning of the public types.
The same rules must work for an unrelated type chosen by the reviewer.

The audit's first row (working synchronous calls) is the compatibility baseline.
The remaining concerns are grouped by **which rule must change**: SDK and call
descriptions share F08; structured success and typed failure share F09;
callbacks and async share a lifetime protocol but have separate approval gates.
Streaming and memory have independent exit tests. Read [execution rules](execution.md)
with every order. Each link below is a handoff document.

## Start with the [parallel delivery board](dispatch.md)

Six initial lanes feed eight capability bundles. The table below lists
**integration prerequisites**, not a serial dispatch order. Preparatory slices
and their earlier triggers are defined on the board. Use the board to assign
work and the linked orders to judge it.

| Wave | Work order | Direct prerequisites | Demonstration required |
|---|---|---|---|
| 0 Measure | [F01 Baseline and performance](F01.md) | Reviewed inventory | Reproduce failures, costs and old successes on both hosts |
| 1 Language | [F02 Public types / YNI-07B](F02.md) | F01 | Two libraries share the same nominal value |
| 1 Language | [F03 Verification and ownership](F03.md) | F01; F02 identity specification | Independent MIR rejects invalid state and accepts valid joins |
| 2 Values | [F04 Conversions](F04.md) | F02, F03 | Every primitive pair classified, boundary vectors agree |
| 2 Values | [F05 Contracts](F05.md) | F02, F03 | Imported invariants and pure observations retain their meaning |
| 2 Values | [F06 Standard modules, binary data and files](F06.md) | F04, F05 | Exact file round trip, recoverable bad ranges |
| 2 Values | [F07 Generics and collections](F07.md) | F02, F03, F05; Alpha 5 gates | Move-only records survive collection growth and iteration |
| 3 Transport | [F08 Checked call model and SDK](F08.md) | F03, F04, F05 | One mixed descriptor, equivalent C/Rust behavior |
| 3 Transport | [F09 Records and typed failures](F09.md) | F06, F08 | Complete success or meaningful error, never partial publication |
| 3 Transport | [F10 Editor and CLI](F10.md) | F08, F09 | Same type facts without executing providers |
| 4 Reliability | [F11 Output memory](F11.md) | F09 | Measured bounded allocation and exactly one effect |
| 4 Reliability | [F12 Linking and qualification](F12.md) | F08–F11, F07 for integrated gate | Coexisting packages, clean consumer and integrated Alpha 5 evidence |
| 5 Owners | [F13 Persistent resources](F13.md) | F03, F05, F09, F11, F12, F15-A; P5 gates | Fallible open, busy close, deterministic destruction |
| 6 I/O | [F14 Streaming](F14.md) | F06, F11, F13 | Larger than 16 MiB without whole-output allocation |
| 7 Execution | [F15 Callbacks and async](F15.md) | See separate gates below | No late access, duplicate completion or stranded owner |

**Scheduling.** Use dependencies, not a calendar. Wave numbers are planning
groups; only listed predecessors and applicable project gates unlock a slice.
Freeze F02 identity first; implement F03 against hand-built MIR before enabling
the F02 end-to-end path. F02 and F03 close together, neither needs the other's
completion to start. F04/F05 can use separate fixtures; serialize shared checker
edits. F08 need not wait for collections. F07 may wait for Alpha 5 without
forcing a second generic system. F11/F12 measurements start with F01; repeat on
the actual integrated candidate. If an upstream phase needs the same feature,
land it in its owning order and consume it here, never implement it twice.

**Project dependency exception to visual order:** P4.20 and P4 approval precede
P5.01. P5.07 precedes P5.08. Schedule F15-A (scoped callback qualification)
with P5.07 **before** F13's P5.08 work, not after streaming. F15-B/C are later.
P5.21 integration and P6 runtime requirements are not permissions to start
those phases. Do not make P4 approval depend on a P5 proof. A blocked later
slice stays pending; record the narrower achieved scope.

## Architecture that every order must preserve

1. **Language:** source declarations → resolved identity → checked public
   interface → specialized HIR. The defining module owns visibility, methods,
   invariants and defaults. No dependency on a native schema here.
2. **Transport:** validated descriptor → immutable operation plan → authorized
   operation ID. It describes wire values, modes and cleanup, not Yom layouts.
   SDK generation and compiler interpretation must agree on fixtures.
3. **Verification:** lowered MIR + independently trusted declarations/grants →
   checked flow, layout and cleanup → `VerifiedMir`. Backend consumes that
   result and target ABI facts. A descriptor cannot certify its own safety.
4. **Packages:** adapters translate upstream conventions. Ordinary Yom packages
   own the public API. No compiler branches for image, HTTP, SQLite or zlib.
   No implicit Cargo, provider build, download or alternate implementation.

Keep schemas 1–3, counted UTF-8, existing diagnostics and accepted source
semantics unless an approved migration explicitly changes them. Prefer replacing
a faulty abstraction over wrapping it in more conditions. Require a comparison
against the old implementation on the same corpus before removing a path.

## When to reconsider integrations

After F01–F12, review the value-only workflow, including a second unfamiliar
shape, on integrated sources. After F13, F14 and F15 separately review stateful,
streaming and callback/async capabilities. None automatically resumes integrations.
For each future package require an upstream operation inventory with intended
Yom signature, ownership, errors, dependencies, intentional exclusions, tests
and host results. Missing capabilities stay visible. Only the owner reopens work.
