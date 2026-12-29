# Acceleration proposals: Alpha 3–5 dependency review (DX.07 early scope)

**Alpha 3 first delivery approved 2026-12-29 and independently accepted at `d7f756a`; later proposals pending.** Prepared under
DX.07's `parallel_scope` ("future dependency proposals immediately") and
the accelerated-work section of
[WORKING_PLAN.md](../../docs/WORKING_PLAN.md#accelerated-work-after-alpha-2).
The Lead presents these to the owner at DX.07; only approved changes are
then recorded in the task JSON files and roadmap by the Lead (builders do
not edit shared ledger files).

## Mechanics applying to every proposal

Modelled on the P3.24/DX precedent in [parallel.md](parallel.md):

- `dependencies` + `required_phase_gate` still control **start**.
  `parallel_scope` may allow early design, interface fixtures, and
  recorded-request prototypes. `acceptance_dependencies` control
  **completion credit**: a track started early is accepted only when its
  acceptance dependencies hold against the real integrated component.
- **No double credit.** An early prototype is an input to the later task,
  not its completion evidence, unless the Lead explicitly redefines the
  work order and removes the duplicated scope. Each early deliverable
  below names the later task that owns final integration.
- One **integration owner** per milestone (Lead-designated role, named at
  dispatch) owns shared fixtures/runners and the join; no two tracks edit
  the same runner or manifest. The Lead integrates shared test runners
  once, as for DX.02/DX.03.
- Windows-first and both-host rules carry over: every acceptance fixture
  below runs on native Windows x86-64 and Linux x86-64; Windows results
  are reported first/separately.
- Planning windows from WORKING_PLAN (Alpha 3 weeks 3–6, Alpha 4 weeks
  7–12, Alpha 5 weeks 13–18) are kickoff estimates, not deadlines.
  Reforecast from DX.07 actuals and at every integration join, from the
  longest chain named per milestone.

Retained gates (unchanged by any proposal here): P7 tasks keep their
P6 gate, P5 tasks their P4 gate, Phase 4 exit gate stays as in
[PHASES.md](../../docs/PHASES.md). Acceleration changes *start order and
acceptance edges inside an approved gate*, never the gate itself.

---

## Alpha 3 · Code intelligence (P7.01–03, 05–08, 12–15, 27)

Acceptance scenario: format a file, discover an API, navigate to its
definition, explain an ownership/contract diagnostic.

### Approved first delivery after DX.07 (Phase 4)

DX.08–10 supersede the proposals below for this delivery only. Decisions
D-A3-1–4: independent formatter; full recomputation; explain diagnostics
without automated fixes; show available compiler contract facts without
claiming proof or waiting for performance work. Public inspect, incremental
analysis and all P7 acceptance remain behind their original gates.

F-A3: Lead owns `yom lsp` stdio JSON-RPC 2.0 (Content-Length, LSP 3.17
full sync, UTF-16, versioned publishDiagnostics, completion array, plaintext
hover, single Location, signatureHelp, formatting). VS Code uses Node builtins.
Replace immutable URI/version/text snapshots on newer full changes; close
invalidates all facts. Driver `editor::analyze(text: &str, cursor: usize) -> Analysis`
uses UTF-8 bytes, cursor at EOF for diagnostics. Public fields diagnostics:
Vec<Diagnostic>, completions: Vec<String> (names), hover: Option<String>,
definition: Option<std::ops::Range<usize>>, signature: Option<Signature>
(label: String, parameters: Vec<String>, active: usize). No cross-request
cache or external snapshot serialization; process fixes compiler/schema.
Driver `formatter::format_source(text: &str) -> Result<String, String>`.
Lead integrates the CLI transport, shared runners and both-host validation.

Use the generated `yom new` starter as the shared fixture. Start the
following bounded work orders together after independent design review
and owner approval. These are proposals, not Phase 7 completion credit.

| Work order | Files and interface | Acceptance on Windows and Linux |
|---|---|---|
| Format a file | `yom-lexer`, `yom-parser`, `yom-cli`, formatter fixtures. `yom fmt <file>` formats valid source; `--check` only reports differences. | Change `add(2,3)` to `add(2, 3)`; retain comments, blank lines, CRLF/LF, literals, contracts and block structure. Reparse and compare non-trivia tokens before writing. A second pass is byte-identical; syntax errors leave the original intact. |
| Complete and explain a call | `yom-driver`, `yom-resolve`, `yom-types`, query fixtures. Accept a single in-memory document and revision. Return compiler facts using UTF-8 byte spans, including partial results only for known declarations. | Replace `add(2, 3)` with `ad` inside `main`: offer `add(a: int, b: int) -> int`. After `add(2, ` identify parameter `b`; hover and definition point to the declaration. Shadowing and out-of-scope names must not leak. |
| VS Code integration | `editors/vscode`, LSP transport and fixtures. Convert byte spans to UTF-16 at the editor boundary. Prototype requests against recorded replies; acceptance depends on the real query provider. | Open, edit, correct and close an unsaved CRLF buffer with an emoji. Discard late diagnostics and completions, clear stale errors, prevent execution in Restricted Mode, and never save or run user code to answer a query. |

First integration joins the query and editor tracks. Formatting can ship
independently. Use full-buffer analysis first; defer incremental caching
and automated fixes until measured needs justify them.

**Interface freeze F-A3 (needed before A3-T2/T3 acceptance tracks):** a
single-file, versioned compiler snapshot for incomplete buffers,
separate from full incremental analysis. Proposed fields for design
review — not a decision: document URI, text, document revision + text
hash, compiler/schema versions, spans under one agreed encoding,
schema-v1 diagnostics, and fact sets for symbols, types, ownership, and
contracts (stable IDs + spans), shared by LSP and agent JSON with
compiler facts authoritative in both. Stale-revision snapshots are
rejected, never silently answered.

| Track | Tasks | May start early (proposed) | Acceptance requires |
|---|---|---|---|
| A3-T1 Formatter | P7.01 trivia, P7.02 `yom fmt` | On kickoff, against existing parser trivia work; independent of snapshot | Idempotence, comment/blank-line preservation, and negative fixtures (unparseable input leaves file unchanged) on both hosts |
| A3-T2 Snapshot + queries | P7.03 semantic DB, P7.05 query schema, P7.06 symbols, P7.07 types, P7.08 ownership | Design + full-buffer snapshot fixtures once F-A3 is frozen; P7.06–08 fact fixtures in parallel with each other | Real compiler facts on incomplete buffers; P7.04 incremental analysis explicitly **not** an Alpha 3 acceptance dependency (see D-A3-2) |
| A3-T3 LSP + editor | P7.12 lifecycle, P7.13 navigation, P7.14 completion, P7.15 VS Code integration | Lifecycle + recorded-request fixtures immediately (no compiler facts needed); P7.13/14 client fixtures in parallel | Real F-A3 facts drive hover, definitions, completion, signature help; recorded-fixture-only results never accepted as integration |
| A3-T4 Contracts | P7.27 public contract inspection | Fact-shape design with F-A3; implementation after P7.05 schema | Clause ID/kind/span/expression/status/enforcement per CONTRACTS P7 (`yom inspect --contracts --json` shape); runtime_checked never presented as proof |

**Decisions needed:**

- **D-A3-1:** Decouple P7.03 start from P7.02 completion. Ledger now
  chains 03 → 02 → 01. Proposal: P7.03 `parallel_scope` starts at F-A3
  freeze; formatter remains a parallel track, not a snapshot prerequisite.
- **D-A3-2:** Split P7.05 acceptance from P7.04. Proposal: Alpha 3
  accepts a full-buffer-recompute snapshot behind the versioned schema;
  P7.04 incremental analysis stays a later task reusing the same schema.
- **D-A3-3:** Decide whether P7.11 structured fix suggestions joins
  Alpha 3. It is not in the bring-forward list. Either bound it to
  schema-v1 diagnostic explanations (starting from accepted DX.03
  output, accepting only with P7.08/P7.27 facts) or leave the Alpha 3
  "explain a diagnostic" scenario to fact presentation via P7.15.
- **D-A3-4:** Decouple P7.27 acceptance from P7.26 (performance
  regression suite). Proposal: 27 accepts on P7.03/P7.05 facts; 26 stays
  in its optimization chain.

**Longest chain (reforecast at F-A3 freeze):** F-A3 → P7.03 → P7.05 →
P7.06/07/08 + P7.27 in parallel → P7.12 → P7.13/P7.14 in parallel →
P7.15. Formatter chain runs concurrently and is off the critical path
if D-A3-1 is approved. Join evidence also unlocks the DX latency
scenarios for completion/hover (protocol step 4): recorded **unavailable**
until this join, then measured per the DX methodology.

---

## Alpha 4 · Practical applications (P5.09–15, 17–18)

Acceptance scenario: multi-file CLI with local imports, arguments,
configuration, persistence, recoverable errors.

**Interface freezes (both needed before acceptance tracks):**

- **F-A4-OS:** smallest safe two-host OS contract — typed errors that
  distinguish the cases STDLIB already names (`std.fs`: missing file vs
  invalid text; `std.env`: unset vs empty; `std.process`: launch
  failure vs nonzero exit), scoped-handle cleanup on every exit,
  native path conversion owned by `std.fs`/`std.paths` (spaces, Unicode,
  both hosts), owned argument lists for `std.env`/`std.process`.
- **F-A4-MOD:** module/manifest contract. ADR-010 is still a *proposal*;
  its import spelling, manifest format decision, resolution relative to
  the declaring manifest, and cycle/private/`std`-shadow rejections
  need approval before normative text changes. Single-file programs
  keep working with no manifest.

| Track | Tasks | May start early (proposed) | Acceptance requires |
|---|---|---|---|
| A4-T1 Modules | P5.09 module system, P5.10 std loading | Design + pure-Yom local-module fixtures (calculator from two directories printing `5`, per ADR-010 evidence list) against F-A4-MOD draft | F-A4-MOD approved; **and** either P5.08 foreign wrappers (current ledger edge, D-A4-1) or an approved re-scope of P5.09 |
| A4-T2 OS services | P5.11 filesystem, P5.12 paths, P5.13 env/args, P5.14 process | Per-module adapter fixtures on both hosts immediately after F-A4-OS, **in parallel** instead of the current serial chain | Real multi-file CLI fixture exercising arguments, config read/write, persistence, early-return cleanup, and typed-error recovery on both hosts |
| A4-T3 JSON | P5.15 | Parse/serialize fixtures (nested round-trip, malformed-input diagnostics) after F-A4-OS string/buffer facts | D-A4-3 representation decision implemented; configuration fixture runs inside the A4-T2 application |
| A4-T4 Manifest/local deps | P5.17 manifest, P5.18 local dependencies | Schema design in parallel with A4-T2 (see D-A4-2) | Two apps sharing one local library without network; library edit visible in next normal build; moved folder is an error, never a fallback |

**Decisions needed:**

- **D-A4-1:** P5.09's dependency on P5.08. Recommended least-change
  option: keep P5.08 as P5.09's *acceptance* dependency, add
  `parallel_scope` for design/fixtures now. Alternative (re-scope P5.09
  to pure-Yom modules only) is an owner decision with ADR impact. If
  P5.08's duration is unknown at kickoff, this edge is the Alpha 4
  longest-chain risk and must be reforecast first.
- **D-A4-2:** Decouple P5.17 from P5.16 (time utilities). No functional
  link is evident; proposal: 17 starts on F-A4-MOD, 16 stays in its own
  chain and is not an Alpha 4 acceptance dependency.
- **D-A4-3:** JSON value representation. Decide whether `std.json` owns
  an internal tree representation (no generic collections needed) or
  waits for Alpha 5 collections. This decides whether P5.15 blocks on
  P4.14+ or proceeds inside Alpha 4.
- **D-A4-4:** P5.10 (std loading) acceptance runs parallel with
  P5.11–14 after P5.09's module-graph rules are frozen, instead of
  strictly before them.

**Longest chain:** F-A4-MOD → P5.09 → P5.10, in parallel with
F-A4-OS → P5.11/P5.12/P5.13/P5.14 → P5.15 (if D-A4-3 allows), and
P5.17 → P5.18. Join: the multi-file CLI application fixture. P5.21
SQLite and P5.22 dogfood app stay outside Alpha 4.

---

## Alpha 5 · Everyday programming (P4.01–06, 14–16, 19–20; P5.19–20)

Acceptance scenario: task manager with collections, iteration, text
processing, reproducible dependencies.

**Interface freezes / ADRs (before dependent implementation):**

- **F-A5-GEN:** generics/traits semantics — inference, monomorphization,
  constraints, and contract rules (generic predicates check for all
  permitted type arguments; trait implementations cannot strengthen
  preconditions or weaken postconditions, per CONTRACTS).
- **F-A5-COLL:** collection ownership — element ownership, borrow and
  mutation rules, cleanup, invariants, and invalidation for list; then
  map/set equality/hash requirements.
- **F-A5-ITER:** iteration — fixed-array and range `for` bounds,
  borrowing during iteration, mutation during iteration, cleanup, and
  invariants (the WORKING_PLAN list), specified in an ADR since the
  `for` examples in CORE are intended reading style, not accepted syntax.
- **F-A5-LOCK:** lockfile format per ADR-010 — repository, pinned
  commit, content hash; moved tags and tampered caches are errors.

| Track | Tasks | May start early (proposed) | Acceptance requires |
|---|---|---|---|
| A5-T1 Generics/traits | P4.01–06 | Design + negative fixtures only, under a DX.07-reviewed proposal; implementation start keeps current deps (P4.01 needs DX.07 acceptance) | Serial core 01→06 with both-host conformance; specialization (03) and ownership rules precede any collection implementation |
| A5-T2 Collections | P4.14 list, P4.15 map/set | Ownership fixtures against F-A5-COLL draft, parallel with A5-T1 design | **D-A5-1 decision implemented**; cleanup/stress fixtures per collection |
| A5-T3 Iteration | P4.16 | F-A5-ITER ADR + fixed-array/range fixtures in parallel with A5-T2 | Split acceptance per D-A5-2: array/range iteration vs collection iteration |
| A5-T4 Generic contracts | P4.19, P4.20 | Design in parallel with A5-T1/T2 | Real generic/trait/collection facts; P4.18 memory stress is **not** an acceptance dependency (D-A5-3) but remains a retained Phase 4 track |
| A5-T5 Reproducible deps | P5.19 Git deps, P5.20 lockfile | Lock-format fixtures (pinned fetch, warm no-fetch, moved tag, tampered cache) in parallel with A5-T2 | Alpha 4's P5.18 local-dependency contract; both-host clean rebuild from lockfile; no live network in the test suite |

**Decisions needed:**

- **D-A5-1 (the Alpha 5 gate):** P4.14 currently depends on P4.13
  (closure), which depends on the whole shared/weak/atomic-RC chain
  P4.07–12. Recommended proposal for owner review: re-scope Alpha 5's
  P4.14 acceptance to a **uniquely-owned generic list** (no shared/weak
  handles, no closures), leaving P4.07–13 as later Phase 4 work that is
  neither cancelled nor silently dropped. Keeping the current edge
  makes RC/closure the Alpha 5 critical path — cost that in the
  forecast if the owner declines the re-scope.
- **D-A5-2:** Split P4.16 acceptance: (a) fixed-array/range `for` after
  F-A5-ITER, in parallel with collections; (b) collection iteration
  after P4.14/P4.15's protocol. Ledger records the split explicitly; no
  double credit between (a) and (b).
- **D-A5-3:** Decouple P4.19/P4.20 acceptance from P4.18 (stress).
  Proposal: 19/20 accept on generic/collection contract fixtures;
  P4.18 runs as a parallel retained track feeding the Phase 4 gate.
- **D-A5-4:** Name the "strings" work. WORKING_PLAN brings strings into
  Alpha 5 but no single task ID covers the needed scope (text
  indexing/iteration for the task-manager fixture). Lead to refine a
  work order with exact fixtures before dispatch; until then it is a
  named gap, not assumed coverage.
- **D-A5-5:** Alpha 5 application vs P5.22. The task-manager fixture is
  its own acceptance fixture; P5.22 (depends on P5.21 SQLite) is not
  credited by it unless the owner re-scopes P5.22.

**Longest chain:** DX.07 acceptance → P4.01→02→03→04→05→06 (design
parallelism inside does not shorten this serial core) → P4.20; and, if
D-A5-1 is approved, F-A5-COLL → P4.14 → P4.15 → P4.16(b), with
P5.18 → P5.19 → P5.20 in parallel. Join: task-manager fixture
(collections + iteration + text + Alpha 4 persistence, verified outputs
identical before any effort/latency comparison, per WORKING_PLAN
application-evidence rule).

---

## Decision summary for the DX.07 owner presentation

| ID | Decision | Blocks |
|---|---|---|
| D-A3-1 | P7.03 start decouple from P7.02 | A3-T2 start |
| D-A3-2 | P7.05 acceptance without P7.04 | A3-T2/T3 acceptance path |
| D-A3-3 | Include bounded P7.11 or not | Alpha 3 scenario wording |
| D-A3-4 | P7.27 decouple from P7.26 | A3-T4 acceptance |
| D-A4-1 | P5.09/P5.08 edge: acceptance-only vs re-scope | A4-T1 acceptance; Alpha 4 longest chain |
| D-A4-2 | P5.17 decouple from P5.16 | A4-T4 start |
| D-A4-3 | JSON representation vs waiting for collections | P5.15 schedule |
| D-A4-4 | P5.10 parallel with OS services | A4-T2/T3 join |
| D-A5-1 | Re-scope P4.14 off closure/RC chain | Alpha 5 critical path |
| D-A5-2 | Split P4.16 acceptance | A5-T3 |
| D-A5-3 | P4.19/20 decouple from P4.18 | A5-T4 acceptance |
| D-A5-4 | Strings work order definition | A5-T2/T3 fixtures, task manager |
| D-A5-5 | Task-manager fixture vs P5.22 credit | Alpha 5 acceptance wording |

Each approved decision is recorded by the Lead in the affected task
files (`dependencies`, `acceptance_dependencies`, `parallel_scope`)
before that track starts, with the design review reference. Until then,
the ledger's current serial defaults remain authoritative.
