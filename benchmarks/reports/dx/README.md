# DX usability baseline kit (DX.07 early scope)

This kit pins **how** the Alpha 2 usability baseline will be recorded. It
contains no measurements. No record in this directory should be read as a
result until a filled record at the final candidate SHA is committed under
`records/` and aggregated by the rules in [methodology](methodology.md).

Status and limits, per [DX.07](../../../planning/phase-04/DX.07.json):

- Early scope (this commit): protocol, blank record format, timing
  boundaries, aggregation methodology, and the Alpha 3–5 dependency
  proposals in [acceleration.md](../../../planning/phase-04/acceleration.md).
- Final scope (later, not this commit): measure the accepted integrated
  packages and tutorial. DX.07 has acceptance dependency DX.06, so final
  measurement waits for the accepted DX.06 tutorial and the candidate
  pinned by the Lead.
- The targets quoted from the
  [Alpha 2 measurement protocol](../../../planning/releases/v0.1.0-alpha.2.md#measurement-protocol)
  (first run under five minutes with prerequisites present; diagnostic
  p95 under 300 ms; CLI check under 500 ms) are provisional. They are
  reproduced here only as assessment references. Nothing in this kit
  changes a gate, a threshold, or a release decision.

## Files

| File | Purpose |
|---|---|
| [methodology.md](methodology.md) | Exact timing boundaries per scenario, sample plan, and aggregation formulas. DX.05 timing hooks and DX.06 observer notes must follow it. |
| [example-blank-record.json](example-blank-record.json) | The one raw record format. Every filled baseline observation is one JSON object in this shape. |
| [acceleration.md](../../../planning/phase-04/acceleration.md) | Concrete concurrent dependency proposals for Alpha 3–5, for Lead/owner review. Proposals only; no dispatch. |

## Scenarios

Scenario IDs are fixed strings. Do not invent new ones in a record; a new
scenario needs a methodology amendment first.

| `scenario_id` | Track(s) | What is measured | Source in protocol |
|---|---|---|---|
| `first-run-prerequisite-ready` | human, agent | Download instructions → expected output from `yom new demo` plus an explicit run of `src/main.yom`, prerequisites present, extension installation included | Protocol step 1, first variant |
| `first-run-clean-host` | human, agent | Same journey starting on a host without the prerequisites, including their setup | Protocol step 1, second variant |
| `recovery-error-correction` | human, agent | Open `examples/hello.yom`, introduce `@` after the print call, save, locate the diagnostic, remove it, save, run the existing test | Protocol step 2 |
| `latency-diagnostic-onset` | automated | Editor save with the error introduced → diagnostic published/visible | Protocol step 3 |
| `latency-diagnostic-clearance` | automated | Editor save after removing the error → diagnostic cleared | Protocol step 3 |
| `latency-cli-check` | automated | CLI process spawn → completed check of the pinned small file, output collected | Protocol step 3 |

Later-preview quantities in protocol step 4 (completion, hover,
definition, formatting, file I/O, imports, dependency addition, built
executable) are **unavailable in Alpha 2**. If an Alpha 2 record touches
one, record `"unavailable"`, never zero and never an estimate.

## Who records what

| Owner | Records | Must supply |
|---|---|---|
| DX.05 (host harness) | `latency-*` automated records; host, editor, profile, checksum facts for every cell | Actions URL/job ID or rbuild job ID, candidate SHA, CLI/VSIX SHA-256, fresh-profile evidence, observable level actually achieved |
| DX.06 (onboarding) | Tutorial step references (`instruction_revision`, `instruction_step_ref`) the human/agent records bind to; walkthrough observations | Frozen copy revision, per-step IDs stable enough to cite in a record |
| Independent human/agent readers | `first-run-*` and `recovery-error-correction` records, following only the bundled instructions | Observer-completed fields (help, failed attempts, lookups, interventions); automation cannot stand in for these |
| DX.07 (final scope) | Aggregation only, from complete records at the final candidate SHA | Per-cell tables per methodology; missed targets and unmeasured items reported as such |

## Using the blank record

Copy `example-blank-record.json` to
`benchmarks/reports/dx/records/dx07-<scenario_id>-<host>-<track>-<seq>.json`
(`host`: `windows-x86_64` or `linux-x86_64`; `seq`: zero-padded sequence
within the cell, e.g. `001`) and fill it in. Rules:

- `record_schema: 1` and the field set never change silently. A format
  change is a new schema number plus a methodology amendment.
- `null` means *not applicable to this scenario*. `"unavailable"` means
  *applicable, but not observed* — always with the reason in `notes`.
  The blank template uses `null` everywhere because nothing has run.
- A record with `status: "blank"` is never aggregated. Only
  `status: "complete"` records at the final candidate SHA enter a cell.
- Raw records are immutable once committed. A correction is a new record
  with `supersedes_record_id` set; never edit samples in place.
- If the candidate changes after recording, the Lead marks the affected
  records superseded and the cells are re-recorded, per the candidate
  change protocol in
  [parallel.md](../../../planning/phase-04/parallel.md#candidate-changes).

## Field dictionary

| Field | Meaning |
|---|---|
| `record_id` | Unique ID matching the filename without `.json`. |
| `status` | `blank` until complete; then `complete` or `superseded`. |
| `supersedes_record_id` | Set only on a correction record. |
| `scenario_id`, `track` | Enum values from the tables above / `human`, `agent`, `automated`. |
| `host.label` | `windows-x86_64` or `linux-x86_64`. Hosts are never pooled. |
| `host.os`, `host.os_version_or_image`, `host.arch`, `host.cpu`, `host.memory` | Host identity. Use `"unavailable"` where the runner does not expose a value (e.g. exact CPU SKU on a hosted runner); do not guess. |
| `host.shell` | Shell the journey ran in (`powershell`, `bash`, …) or `automated-spawn` for direct argv spawn. |
| `host.editor_version`, `host.editor_profile` | Editor build and profile kind (e.g. `fresh`, with how it was created in `notes`). |
| `host.linker`, `host.path_with_spaces` | Linker identity/version; whether the exercised path contains spaces. |
| `host.prerequisites_present_at_start` | Booleans for VS Code, linker, CLI, extension before T0. Decisive for the two first-run variants. |
| `candidate.source_sha`, `candidate.cli_version`, `candidate.extension_version` | The measured candidate. All records in one baseline share one SHA. |
| `candidate.cli_artifact_sha256`, `candidate.vsix_sha256` | Checksums of the exact artifacts installed. |
| `fixture.name`, `fixture.path`, `fixture.sha256` | Pinned input and its hash, so the fixture cannot drift silently. |
| `fixture.instruction_revision`, `fixture.instruction_step_ref` | DX.06 copy revision and step ID where the scenario follows instructions. |
| `fixture.edit_applied` | Exact edit for latency/recovery records (inserted or removed text). |
| `run.started_at_utc` | Wall-clock UTC start, for ordering only. Never subtract wall timestamps across records. |
| `run.elapsed_ms` | Primary elapsed time on a monotonic clock, integer milliseconds. The value the scenario's end event defines. |
| `run.elapsed_to_publish_ms`, `run.elapsed_to_visible_ms` | Latency scenarios only: save → `publishDiagnostics` received, and save → Problems entry visible/cleared. Set `elapsed_ms` to the one matching `observable_level`. |
| `run.timing_start_event`, `run.timing_end_event` | Enum strings from methodology §2. A record whose events do not match its scenario is invalid. |
| `run.observable_level` | `problems-visible` (user journey) or `publish-diagnostics` (extension host only). Different levels are different cells. |
| `run.cold_warm`, `run.sample_index` | `cold-first`, `warm`, or `warmup` (recorded but excluded from aggregates). Index within the cell, cold first sample is `0`. |
| `run.timeout_ms` | Predeclared per-scenario timeout. A timeout sample is censored at this value, never dropped silently. |
| `run.poll_interval_ms` | UI polling interval for `problems-visible` observations. Visible times are quantized by this interval; it is part of the result. |
| `run.save_method` | `editor-save` or `external-write`. Different methods are different cells. |
| `run.outcome` | `completed`, `failed`, `timeout`, `abandoned`, `incorrect-output`, or `unavailable`. |
| `run.expected_observable`, `run.expected_observable_verified` | What had to be true to end timing (text description), and whether it was verified. Unverified ⇒ not in latency aggregates. |
| `run.exit_code` | CLI scenarios. `null` elsewhere. |
| `run.diagnostic_code`, `run.diagnostic_line`, `run.diagnostic_column` | Observed diagnostic for latency/recovery records, as published. |
| `phases_ms.*` | Disjoint sub-intervals defined in methodology §3. `null` when not applicable or not observed. |
| `human_agent.*` | Observer fields for human/agent tracks. `manual_interventions` and `confusing_messages` are short factual entries, not summaries. |
| `evidence.*` | Actions URL, job ID, rbuild job IDs, log and screenshot references. A record without evidence location is incomplete for automated tracks. |
| `notes` | Reasons for `"unavailable"`, profile creation method, anomalies. Factual only. |

## Completeness check before aggregation

DX.07 final scope aggregates a cell only when every record in it has:
schema 1, `status: "complete"`, the final candidate SHA and artifact
checksums, fixture SHA-256, timing events matching the scenario,
`expected_observable_verified` satisfied for completed latency/CLI
samples, and an evidence reference. Anything else is reported as
unmeasured with the missing item named — never filled in by assumption.
