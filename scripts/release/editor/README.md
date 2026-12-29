# DX.05 early Windows audit harness

`windows_audit.py` is the harness behind the `windows-audit` job in
[`.github/workflows/editor.yml`](../../../.github/workflows/editor.yml).
It is **early DX.05 scope only**: the kicked-off native Windows audit
that feeds DX.01 (and later DX.03 discovery). It is not the final
DX.05 installed-product qualification and not the DX.03
`windows-discovery` job; both are deferred to the next stages and are
absent from the workflow.

## What it exercises

- Downloads the pinned published Alpha 1 package
  `yom-v0.1.0-alpha.1-windows-x86_64.zip` from the `v0.1.0-alpha.1`
  GitHub Release and verifies its SHA-256
  (`c88524c4c3cf4bf8efc0bdd0f5de121d72aaaa0ce4830db3bf994d6f775d16b0`,
  as recorded in
  [`planning/releases/v0.1.0-alpha.1.md`](../../../planning/releases/v0.1.0-alpha.1.md)).
  A mismatch fails the job.
- Installs it per-user under `%LOCALAPPDATA%\Programs\Yom` by the DX.06
  manual procedure (archive contents, so the executable is
  `%LOCALAPPDATA%\Programs\Yom\bin\yom.exe`) and adds that `bin` to the
  user PATH. Any pre-existing installation/PATH value is restored
  afterwards.
- Runs the direct installed-CLI sanity checks (`--version`, `check`,
  `run` on the installed `examples/hello.yom`) by absolute `.exe` path.
- Uses system VS Code on `windows-2025` or the Microsoft-signed portable
  build of VS Code 1.151.1 if the hosted image lacks that installation
  and launches it four times with clean profiles outside the checkout,
  on files under a path containing spaces:

  | Launch | Profile | Process PATH | Expected current result |
  |---|---|---|---|
  | `plain-stale-path` | no extension | without the Yom `bin` | `.yom` is not language `yom`; expected gap |
  | `plain-refreshed-path` | no extension | from updated user PATH | same; PATH has no effect without an extension |
  | `development-stale-path` | P3.24 development extension from this checkout | without the Yom `bin` | language/commands present, `yom check` cancelled (no discovery); expected gap |
  | `development-refreshed-path` | development extension | from updated user PATH | clean check on hello, Unicode `E1001` at line 1 UTF-16 [17,18) on bad.yom, explicit run prints `Yom` three times |

  "Stale" models a desktop editor started before the PATH update: the
  user PATH already contains the `bin`, but the editor process
  inherited the older PATH. "Refreshed" keeps those system and tool
  directories and adds the expanded user PATH without duplicates. The
  probe never sets `yom.cliPath`, so discovery is what is measured.

## Classification

`observations.json` records each scenario's facts with one of:

- `pass` — expected current behaviour works (refreshed PATH must pass);
- `expected-gap` — a known current product gap, recorded but not a job
  failure:
  - `DX05-EARLY-PLAIN-PROFILE-NO-YOM-LANGUAGE` (Alpha 1 shipped no
    editor package; the extension is development-only until DX.04);
  - `DX03-STALE-PATH-NO-CLI-DISCOVERY` (typed to DX.03 /
    `windows-discovery`; the extension resolves `yom` from PATH only);
- `unexpected-failure` — a regression against the current contract;
- `harness-failure` — a missing/malformed probe observation, timeout,
  missing VS Code or other missing-prerequisite. Missing observations
  always fail the job.

Evidence limits: the probe observes language mode, extension/command
registration, diagnostics and command exit/output. It does not inspect
TextMate token scopes or rendered colours (no public VS Code API for
either), and `yom run` uses the interpreter path. MSVC `.exe` build,
theme rendering and the packaged VSIX are final-DX.05 work.

No sources are built: no Cargo/Rust, no VSIX. The probe in
`editors/vscode/tests/installed/audit_test_runner.js` is copied to a
neutral directory outside the checkout. The plain control uses a test
extension without language contributions so the test host can run without Yom.

## Running it remotely (Lead)

The job runs only manually or on editor-scoped pull-request paths:

```powershell
gh workflow run editor.yml --ref dx/alpha2-05
gh run watch <run-id> --exit-status
gh run download <run-id> -n editor-windows-audit-1 -D $env:TEMP\yom-windows-audit-artifact
```

On the PR branch it also triggers automatically. The artifact
contains `observations.json` (hashes, host/VS Code versions, per-scenario
facts and classification) and the per-launch VS Code logs. Exit 0 with
expected gaps listed is the audit result DX.01 consumes; exit 1 means
an unexpected failure or a missing observation — read `summary` in
`observations.json` before concluding anything about the product.

Do not run this locally: builds and validation are remote-only
(`AGENTS.md`). There is no local counterpart to the GitHub job.
