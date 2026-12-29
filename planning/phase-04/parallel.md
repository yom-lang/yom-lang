# Parallel delivery: Alpha 2 and beyond

Default to concurrent starts for independent work. Reserve sequencing for
real data dependencies, integration, safety decisions and acceptance.
`dependencies` and `required_phase_gate` control start. `parallel_scope`
defines what may proceed early. All `acceptance_dependencies` must also be
completed before final integrated testing, review or completion. Use the
[P3.24 precedent](../phase-03/P3.24.json). The Lead records status and
evidence in the task files, CURRENT and progress; builders do not edit shared
ledger files. Ready means eligible, not running.

## Dispatch at kickoff

**Windows is the lead environment.** Start the native `windows-2025` harness
on day one, alongside Linux. Do not wait for a Linux editor pass to prepare
the Windows job. If capacity is limited, prioritize Windows. Report its
first results separately so corrections can begin before host comparison.
Use ordinary PowerShell without a developer shell or WSL, a fresh VS Code
profile and a path containing spaces. Model a desktop editor that inherited
an older PATH. Never require a particular developer's username.

Before dispatch, independently review the shared interfaces below, pin a
common base SHA and refine each task's commands, fixtures and file boundaries.
Use one isolated worktree per writer. Start these five tracks together:

| Owner | First delivery without waiting | Handoff |
|---|---|---|
| DX.01 audit | Compare release inventory and syntax with P3.24. Run the remote Linux editor baseline. | Prioritized repro cases to DX.02 and DX.03; installation findings to DX.04–06. |
| DX.04 packaging | Build a provisional VSIX from the existing extension. Own `package.json`, packaging and artifact metadata. | Give DX.05 a test artifact early. Integrate contributed defaults and settings before DX.02/03 acceptance. |
| DX.05 host validation | Prepare isolated profiles, negative fixtures and two native jobs using the artifact contract. | Provide a callable installed-product check, host logs and timing hooks to DX.06/07. |
| DX.06 onboarding | Draft the two shell walkthroughs, extension README and missing-tool recovery with Alpha 1 commands. | Supply package copy before candidate assembly. Pass the same instructions to independent readers. |
| DX.07 measurement | Pin scenarios, timings, raw record format and acceptance checklist. Review later milestone dependencies. | Supply DX.05 with timing boundaries before host automation is finalized. |

**On DX.01 acceptance**, dispatch DX.02 (grammar, snippets and language
fixtures) and DX.03 (CLI integration and diagnostics) together. Neither waits
for packaging or either host. The Lead integrates shared test runners
(`editor_test_runner.js`, `static_smoke.py`, `run_editor.sh`, `cli_smoke.py`)
once, registering both sets of fixtures. Resolve requested shared edits with
the designated owner. No two branches edit the same runner or manifest.

## Early Windows evidence

DX.05 owns two standalone `editor.yml` jobs on `windows-2025`. Neither
requires a candidate package, completed DX.05, or the other host. Use the
checksummed Alpha 1 Windows archive and ordinary PowerShell. DX.06 owns the
manual installation procedure: extract the archive contents so the executable
is `%LOCALAPPDATA%\Programs\Yom\bin\yom.exe`, add its `bin` to user PATH,
restart the editor with the updated environment, then exercise removal and
reinstall in the isolated profile. No new installer is assumed.

- `windows-audit`: run at kickoff. Observe language selection with only the
  CLI installed, then compare P3.24 in a development host. Record behavior
  before and after PATH refresh. Missing features are audit findings; missing
  observations block DX.01.
- `windows-discovery`: run on the integrated DX.03 revision with real VS Code
  and native paths. Require discovery with stale and refreshed PATH, valid
  override precedence, invalid override and missing CLI guidance, and no
  invocation when untrusted. Unit fixtures alone cannot qualify DX.03.

Each consumer records the Actions URL, job ID, source SHA, archive checksum,
host and editor versions and expected versus observed results. These jobs
do not qualify the final installed product.

## Interfaces and integration

- Keep language ID `yom`, `.yom`, `yom.cliPath`, existing command IDs,
  explicit argv and schema-v1 diagnostics stable. Forward changes to every
  consumer and re-review before integration. No new compiler semantics.
- DX.04 gives DX.05 one VSIX plus version, SHA-256 and exact commit. The
  release workflow provides native CLI packages and checksums. Match the
  candidate SHA across jobs. Prototypes are marked provisional and cannot
  qualify the release. Missing inputs or mismatches fail the comparison.
- Each host reports package hashes, OS/editor versions, scenario, outcome,
  elapsed milliseconds, cold/warm state and evidence locations. Distinguish
  CLI output, token scopes, visible rendering and user observations.
- Run Linux and Windows jobs concurrently. Use separate remote project,
  workspace and cache identities for concurrent rbuild writers. If only one
  editor profile is available, queue conflicting syncs; keep other work and
  Actions jobs moving. Never build or test locally.

**Acceptance order, not implementation order:**

```text
DX.01 ─┬─ DX.02 ─┐
       └─ DX.03 ─┴─ DX.04 ─┬─ Linux   ─┐
                           └─ Windows ─┴─ DX.05 → DX.06 → DX.07
```

**Copy freeze before packaging:** DX.06 supplies the extension README,
bundled guides and release notes before DX.04 final assembly. The Lead records
the frozen input revision and pins the integrated candidate. This checkpoint
does not require DX.06 completion. DX.06 later verifies those exact bytes.

**Candidate changes:** if copy or other package inputs change, the Lead marks
prior candidate evidence superseded, pins a fresh SHA and reruns `release.yml`
for both CLI archives. DX.04 rebuilds the VSIX, DX.05 repeats both installed
jobs and comparison, DX.06 repeats the walkthrough and DX.07 repeats the
baseline and all release gates. Re-review affected results before acceptance.
The Lead records the same final SHA and checksums throughout DX.04–07 and the
release checklist; later ledger-only commits do not move the candidate tag.
Review both editor branches against the combined tree,
keep individual verdicts, then verify the actual installed candidate. A failed
branch blocks only its dependents. Track readiness for publication separately.

## Repeat for subsequent milestones

During DX.07 prepare the following concurrent scopes for review, not dispatch
under future gates. Each row needs approved work orders and a named integration
owner before implementation. Identify the longest blocking chain at kickoff
and reforecast from measured durations at every integration point.

| Milestone | Independent work to start together | Required join |
|---|---|---|
| Alpha 3 | Trivia/formatter; compiler snapshot and queries; LSP lifecycle with recorded requests; editor client and fixtures | Freeze versioned spans and document revisions first. Real compiler facts drive completion, hover, contracts and navigation before acceptance. |
| Alpha 4 | Module graph and local manifests; OS error and resource interfaces; CLI application fixtures and guides | Agree path and error contracts first. Test platform adapters concurrently, then exercise real imports, persistence and failures together. |
| Alpha 5 | Generic and contract design; collection ownership fixtures; iteration design; Git pinning and lockfile fixtures | Specialization and ownership rules precede dependent collection implementation. Resolve mutation and cleanup before iteration. Verify clean reproducible builds. |
| Ongoing | Benchmark methodology, tutorials and application comparisons alongside implementation | Isolate timing runs from competing workloads. Require equivalent verified outputs before reporting performance. |
