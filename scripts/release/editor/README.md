# DX.05 early Windows harness (`windows-audit` + `windows-discovery`)

`windows_audit.py` is the harness behind the early Windows jobs in
[`.github/workflows/editor.yml`](../../../.github/workflows/editor.yml).
Exactly one job runs per dispatch (no redundant second editor job):

- **`windows-audit`** — manual dispatch (`mode=audit`) only. The
  original DX.01 audit: plain profile versus development extension,
  stale and refreshed PATH, known product gaps classified as expected
  gaps. It is kept manually available for re-observation; it no longer
  runs on pull requests.
- **`windows-discovery`** — editor-scoped pull requests, or manual
  dispatch (`mode=discovery`, the default). Strict DX.03
  qualification: every expectation below must hold or the job fails.
  It qualifies only an integrated DX.03 revision (on the pre-DX.03
  extension the stale-PATH and override scenarios fail by design).

Neither job is the final DX.05 installed-product qualification.
No sources are built in either mode — no Cargo/Rust, no VSIX: the
compiler under test is always the extracted Alpha 1 `bin\yom.exe`,
and the extension is the development extension from the checkout.

## Shared setup

- Downloads the pinned published Alpha 1 package
  `yom-v0.1.0-alpha.1-windows-x86_64.zip` from the `v0.1.0-alpha.1`
  GitHub Release and verifies its SHA-256
  (`c88524c4c3cf4bf8efc0bdd0f5de121d72aaaa0ce4830db3bf994d6f775d16b0`,
  as recorded in
  [`planning/releases/v0.1.0-alpha.1.md`](../../../planning/releases/v0.1.0-alpha.1.md)).
  A mismatch fails the job.
- Installs it per-user under `%LOCALAPPDATA%\Programs\Yom` by the DX.06
  manual procedure (archive contents) and adds that `bin` to the user
  PATH. The direct installed-CLI sanity checks (`--version`, `check`,
  `run` on the installed `examples/hello.yom`) run by absolute path.
- Uses system VS Code on `windows-2025` or the Microsoft-signed portable
  build of VS Code 1.151.1 if the image lacks that installation, with
  clean profiles outside the checkout, on files under a path with
  spaces. The recorded VS Code version is the in-host probe's
  `vscode.version` (there is no `Code.exe --version` launch).
- "Stale" PATH: the editor process inherits a PATH without the Yom
  `bin` although the user PATH already contains it (desktop editor
  started before the PATH update). "Refreshed": process PATH rebuilt
  from the updated user PATH.

## Audit scenarios (`windows-audit`)

| Launch | Profile | Process PATH | Expected current result |
|---|---|---|---|
| `plain-stale-path` | no extension | without the Yom `bin` | `.yom` is not language `yom`; expected gap |
| `plain-refreshed-path` | no extension | from updated user PATH | same; PATH has no effect without an extension |
| `development-stale-path` | development extension | without the Yom `bin` | language/commands present, `yom check` cancelled (no discovery); expected gap |
| `development-refreshed-path` | development extension | from updated user PATH | clean check on hello, Unicode `E1001` at [1,17)-[1,18) on bad.yom, explicit run prints `Yom` three times |

## Discovery scenarios (`windows-discovery`, strict)

All six use the development extension; there are no expected gaps.
`yom.cliPath` is written to the clean profile's user settings by the
harness where a scenario needs it.

| Launch | Setup | Required observation |
|---|---|---|
| `development-stale-path` | stale PATH, no override | check attempted and clean (installed CLI found despite stale PATH) |
| `development-refreshed-path` | refreshed PATH, no override | full exercise as in the audit (clean check, `E1001` span, run output) |
| `development-valid-override` | stale PATH with a decoy `yom.exe` (copied `where.exe`, which cannot check Yom) first; installed `yom.exe` temporarily hidden; valid override points at a full install copy under a path with spaces | check attempted and clean, and the probe's `cliPath` inspection shows the override value — the override, not the decoy PATH entry or the (hidden) standard install, produced the result |
| `development-invalid-override` | refreshed PATH (working CLI reachable); override is an absolute path that does not exist | check attempted, cancelled, no diagnostics, `cliPath` inspection shows the invalid value — no silent fallback to the reachable CLI |
| `development-missing-cli` | stale PATH, no override, installed `yom.exe` temporarily hidden | check attempted, cancelled, no diagnostics |
| `development-untrusted` | refreshed PATH; fixture folder opened as the workspace with `security.workspace.trust.startupPrompt: never`, so the fresh profile has no trusted folders and no prompt can block the headless host | `isTrusted` is false and both `yom check` and `yom run` cancel with no diagnostics/output (CLI never invoked) |

## Classification and evidence limits

`observations.json` records each scenario's facts with one of:

- `pass` — the mode's expectation holds (in discovery mode, all six);
- `expected-gap` — audit mode only: `DX05-EARLY-PLAIN-PROFILE-NO-YOM-LANGUAGE`
  or `DX03-STALE-PATH-NO-CLI-DISCOVERY`;
- `unexpected-failure` — a regression against the mode's contract;
- `harness-failure` — a missing/malformed probe observation, timeout,
  missing VS Code or other missing prerequisite. Always fails the job.

Guidance surfaces: invalid-override, missing-CLI and trust refusals
report through the extension's notifications/output channel, whose
message text has no public API. The probe therefore judges guidance
scenarios on the observable command contract — attempted, cancelled,
no diagnostics, and (for the invalid override) no fallback execution —
plus the recorded `cliPath` inspection. It does not inspect TextMate
token scopes, rendered colours, or message text, and does not claim
either. `yom run` uses the interpreter path; MSVC `.exe` build, theme
rendering and the packaged VSIX remain final-DX.05 work.

Exit 0 in audit mode with the expected gaps listed is the DX.01 result;
exit 0 in discovery mode is the DX.03 host evidence (record the run
URL, job ID and source SHA with it). Exit 1 means an unmet expectation
or a missing observation — read `summary` in `observations.json`
before concluding anything about the product.

## Running it remotely (Lead)

```powershell
# Discovery (default) on a branch, or on editor-scoped PRs automatically:
gh workflow run editor.yml --ref <branch>
# The original audit, manually only:
gh workflow run editor.yml --ref <branch> -f mode=audit
gh run watch <run-id> --exit-status
gh run download <run-id> -n editor-windows-discovery-1 -D $env:TEMP\yom-windows-discovery-artifact
```

The artifact contains `observations.json` (hashes, host/VS Code
versions, per-scenario facts and classification) and the per-launch
VS Code logs. Do not run this locally: builds and validation are
remote-only (`AGENTS.md`). There is no local counterpart to these jobs.
