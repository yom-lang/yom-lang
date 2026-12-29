# DX baseline methodology: timing boundaries and aggregation

Companion to [README](README.md) and
[example-blank-record.json](example-blank-record.json). Source protocol:
[planning/releases/v0.1.0-alpha.2.md](../../../planning/releases/v0.1.0-alpha.2.md#measurement-protocol).
This document changes no target and no gate; it only makes the existing
protocol measurable without ambiguity.

## 1. Principles

- One candidate per baseline. Every record in a baseline carries the same
  `candidate.source_sha` and artifact SHA-256 values. A candidate change
  supersedes the affected cells (see §7).
- Hosts, tracks, cold/warm states, observable levels, and save methods
  are never pooled. Results are shown side by side, never ranked across
  hosts (same rule as the P3.36 native baseline).
- A timing is valid only if its expected observable was verified.
  Automation cannot establish learnability; human/agent steps are
  recorded by an observer following the bundled instructions only.
- Unsupported or unobserved steps are `"unavailable"`, never zero,
  never estimated, never inherited from another host or track.

## 2. Clock and timing events

- Elapsed times come from one monotonic clock per record
  (`run.clock` names it, e.g. `perf_counter_ns`, `performance.now`,
  `Stopwatch`). `started_at_utc` orders records; it is never used to
  compute an elapsed time.
- Raw elapsed values are integer milliseconds in `run.elapsed_ms`
  (sub-millisecond sources round once, at record time, and say so in
  `notes`).
- Timing event strings are fixed. The start/end pair for each scenario:

| Scenario | `timing_start_event` | `timing_end_event` |
|---|---|---|
| `first-run-prerequisite-ready`, `first-run-clean-host` | `instructions-started` — observer/harness starts the clock immediately before the participant begins the download-instructions step | `expected-output-observed` — expected output of the explicit run of `src/main.yom` is visible |
| `recovery-error-correction` | `fixture-opened` — `examples/hello.yom` is open in the editor per instructions | `existing-test-passed` — the existing test passes after the explicit test run |
| `latency-diagnostic-onset` | `save-completed` — editor save of the error-introduced fixture completes | `diagnostic-published` or `problems-visible`, per `observable_level` |
| `latency-diagnostic-clearance` | `save-completed` — editor save of the corrected fixture completes | `diagnostic-cleared-published` or `problems-cleared`, per `observable_level` |
| `latency-cli-check` | `process-spawn-requested` — immediately before spawning `yom check <pinned file>` with explicit argv (no shell) | `process-exit-output-collected` — process exited and stdout/stderr fully collected |

## 3. Scenario boundaries

### 3.1 First run (both variants)

- Included in `elapsed_ms`: every step from `instructions-started` to
  `expected-output-observed`, including reading instructions, any
  documentation lookups, editor restart if the instructions require one,
  and waiting for downloads/installs. Nothing is subtracted.
- `phases_ms` breaks the total into disjoint sequential sub-intervals:
  `download`, `prerequisite_setup` (clean-host variant only),
  `cli_install`, `extension_install`, `editor_restart`, `project_new`
  (`yom new demo` to completion), `open_main`, and
  `explicit_run_to_expected_output`. A phase is `null` if it did not
  occur or was not separately observed; phases need not sum to the total
  if an interval was not instrumented, and the total is still the
  headline value. Download time is additionally reported on its own, as
  the protocol requires.
- Variant discipline: `first-run-prerequisite-ready` requires
  `prerequisites_present_at_start.vscode` and `.linker` true (CLI and
  extension installation are part of the journey). `first-run-clean-host`
  starts with them absent and includes their setup in
  `prerequisite_setup`. If a clean-host observation is not possible on
  the available runner, record it `unavailable` with the reason; do not
  substitute the prerequisite-ready variant.
- Manual interventions (any step where the participant needed action
  outside the instructions, e.g. a PATH fix or editor restart not
  described) are listed in `human_agent.manual_interventions`. The clock
  keeps running during interventions; they are reported, not excluded.

### 3.2 Recovery

- Fixture: `examples/hello.yom` as pinned by SHA-256. The introduced
  error is exactly ` @` inserted immediately after the closing
  parenthesis of the `print(name)` call (line 8 in the current fixture;
  the pin, not the line number, is authoritative). Correction removes
  exactly that inserted text.
- Sub-intervals: `locate_diagnostic` (`fixture-opened` →
  participant/observer first identifies the diagnostic location — operationally:
  cursor placed on, or the `@` span explicitly indicated), then
  `correct_and_save` (that point → corrected save completed), then
  `existing_test_run` (corrected save → existing test pass observed).
- Count definitions: a *failed attempt* is each explicit save or test/run
  attempt after the error is introduced that does not complete the
  correction. A *documentation lookup* is each opening of bundled docs,
  tutorial section, or help request. `completed_without_help` is false
  if any help was received; `abandonment_reason` is required when
  `outcome` is `abandoned`.

### 3.3 Diagnostic latency (automated)

- Sequence per sample: open the pinned fixture in a fresh editor
  profile; apply `fixture.edit_applied`; save through the editor
  (`save_method: "editor-save"`; an external file write is a different
  cell and must be labelled `external-write`); wait for the observable.
- Two observables per sample where the harness allows both:
  `elapsed_to_publish_ms` (save → extension host receives
  `publishDiagnostics` with the expected diagnostic) and
  `elapsed_to_visible_ms` (save → the Problems entry appears, or clears
  for clearance). `elapsed_ms` equals the one named by
  `observable_level`. A cell mixing observable levels is invalid.
- The expected observable is an entry for the `@` position: record the
  observed `diagnostic_code/line/column` on every sample. Verification
  is against the DX.05 expectation for the pinned fixture, referenced in
  `expected_observable`; a sample whose diagnostic points elsewhere is
  `incorrect-output`, however fast.
- Polling: visible-state checks poll at `run.poll_interval_ms`; the
  recorded visible time is the first poll at which the state is observed,
  so it is quantized upward by up to one interval. Report the interval
  with the cell; do not subtract it.
- Timeouts use the predeclared `run.timeout_ms`; a timed-out sample is
  censored (§5), not dropped.

### 3.4 CLI check latency (automated)

- Command shape: explicit argv `yom check <pinned small file>` spawned
  directly (no shell), per the stable argv rule in
  [parallel.md](../../../planning/phase-04/parallel.md#interfaces-and-integration).
  The pinned file and its SHA-256 go in `fixture`.
- Interval: spawn request → process exit with output fully collected.
  Includes process creation, checking, and exit. Excludes everything
  before spawn (harness startup, profile creation), which is recorded in
  `notes` if relevant but never inside `elapsed_ms`.
- A sample is latency-valid only with exit code 0 and output matching
  the expected check result for the pinned file.

### 3.5 Later previews

Completion, hover, definition, formatting, ownership/contract recovery,
file I/O, imports, dependency addition, and built executable are not
Alpha 2 scenarios. Until a later methodology amendment defines their
boundaries, any touch of them is `"unavailable"` — the provisional
targets in protocol step 4 are references for those later amendments,
not Alpha 2 results.

## 4. Sample plan

- Automated latency cells (`latency-*`): one `cold-first` sample
  (index 0: first same-operation invocation in a fresh profile/session —
  an operational label, not a claim about OS caches, which hosted
  runners cannot be assumed to flush), then at least **30 warm samples**
  (`cold_warm: "warm"`, indices 1…30). Any warmup executions before
  index 0 or between samples are recorded as `cold_warm: "warmup"` and
  excluded from aggregates, with their count visible in `notes`.
- Human/agent journeys (`first-run-*`, `recovery-error-correction`):
  every independent attempt is a record. There is no minimum-n claim;
  aggregates follow §5's rules for small n, and raw times are always
  listed.
- Samples run isolated from competing workloads; if a runner is shared
  or noisy, that is a property of the cell to report (host identity in
  `host.*`), not a reason to pool or discard.

## 5. Aggregation

Cells are keyed by
`(scenario_id, track, host.label, candidate.source_sha, cold_warm,
observable_level, save_method, fixture.sha256)`.
Only records with `outcome: "completed"`,
`expected_observable_verified: true`, valid timing events for the
scenario, and non-null `elapsed_ms` enter numeric aggregates. All other
records still count in the cell's denominators.

Per cell, report:

- Attempted N; completed, failed, timeout, abandoned,
  `incorrect-output`, and unavailable counts; completion rate =
  completed / attempted.
- For warm automated cells with n ≥ 30 completed samples: **median**,
  **nearest-rank p95**, min, max. Definitions, over the sorted completed
  elapsed values x₁ ≤ … ≤ xₙ:
  - median: x₍ₙ₊₁₎/₂ for odd n; average of x_{n/2} and x_{n/2+1} for
    even n (the only case producing a `.5` value from integer inputs).
  - p95 (nearest-rank): x_k with k = ⌈0.95·n⌉. For n = 30, k = 29 —
    this is a formula illustration, not a measurement.
- For `cold-first`: the single raw value only. Never report a p95 of
  one sample.
- For human/agent journeys: every raw elapsed time, plus a descriptive
  median only when n ≥ 3; no p95 unless n ≥ 30. Provisional-target
  assessment for first run is per observation (met/missed per record),
  with the count stated.
- Timeout samples are censored: excluded from median/p95, counted in
  rates, and their `timeout_ms` stated. `incorrect-output` and
  `failed` samples likewise never enter latency aggregates.
- No rounding of raw values. Display aggregates as computed from the
  integers (median may end in `.5`); ms throughout.

Target assessment (provisional targets from the protocol, not gates):

| Quantity | Reference target | Assessed on |
|---|---|---|
| First run, prerequisites present | under 5 minutes per the protocol's parenthetical | each completed observation; count met/missed |
| Diagnostic onset/clearance, warm | p95 under 300 ms | warm cell p95, n ≥ 30, `problems-visible` level preferred; publish-only cells labelled as such |
| CLI check, warm | under 500 ms | warm cell p95, n ≥ 30 |
| Cold-first, clean-host first run | none stated | reported raw; no pass/fail invented |

A target is **not assessable** when its cell lacks the minimum samples,
verification, or the required observable level — say so explicitly
rather than grading a thinner cell. A missed target is reported with
its cause if known, otherwise with the next measurement needed (per
protocol closing line); misses are investigated, not threshold-adjusted.

## 6. Presentation

- Per-host tables side by side; per-track (human/agent/automated)
  sections separate; cold-first rows visually distinct from warm
  aggregates.
- Every table states: candidate SHA, artifact checksums, editor
  versions, host image, fixture SHA-256, poll interval and observable
  level (latency), timeout, and evidence links (Actions URL/job ID or
  rbuild job IDs).
- Unmeasured protocol items are listed by name with the reason.
  Absence of a row is never evidence of success.

## 7. Candidate changes and corrections

- If package inputs change after recording, prior cells for the affected
  scenarios are superseded and re-recorded at the new candidate SHA, per
  [parallel.md](../../../planning/phase-04/parallel.md#candidate-changes).
  Old records stay committed, marked `superseded`, with
  `supersedes_record_id` linking forward replacements.
- Editing a committed record's samples is forbidden; corrections are new
  records (§README).

## 8. Aggregator checklist (manual, final DX.07 scope)

Before publishing any aggregate, verify for the cell: schema 1
everywhere; one candidate SHA; fixture hashes equal; timing events match
the scenario; `observable_level`/`save_method` uniform; warm n ≥ 30 for
any p95; cold-first reported raw only; denominators include timeouts and
incorrect outputs; no pooling across hosts/tracks; evidence references
present. There is intentionally no summarizer script in this early kit;
if one is added at final scope, it must implement §5 exactly and be
reviewed against these formulas.
