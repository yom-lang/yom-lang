# DX.05 editor harnesses (`windows-audit` + `windows-discovery` + installed)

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

Neither early job is the final DX.05 installed-product qualification.
No sources are built in either early mode — no Cargo/Rust, no VSIX: the
compiler under test is always the extracted Alpha 1 `bin\yom.exe`,
and the extension is the development extension from the checkout.

The **final installed qualification** (`installed-linux` /
`installed-windows` / `installed-compare`, manual dispatch
`mode=installed` only) is implemented by `installed_hosts.py`. It
builds nothing in the host jobs: it consumes the candidate CLI archive
and VSIX from completed `release.yml` / `package-vsix.yml` runs named
by the `cli_run_id` / `vsix_run_id` dispatch inputs (missing run ids
fail closed), verifies both runs' `headSha` equals the dispatched
SHA, discovers attempt-suffixed artifact names, and verifies the
downloaded bytes against the runs' published `SHA256SUMS.txt`
manifests. The compare job then gates on both hosts' observations and
the shared candidate identity (source SHA, VSIX SHA-256, CLI/VSIX
versions). See "Installed-product qualification" below.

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

## Installed-product qualification (`mode=installed`, strict)

`installed_hosts.py` has three subcommands (stdlib only, argv lists,
never a shell):

- `fetch` — `gh run view`/`gh api .../artifacts`/`gh run download`
  (`GH_TOKEN` with `actions: read`). Artifact names are selected by
  highest attempt suffix, never assumed to be attempt 1.
- `run` — one native host (`--host linux|windows`). Manually installs
  the candidate archive: Windows `%LOCALAPPDATA%\Programs\Yom\bin\yom.exe`
  plus the bin directory on the real user PATH (registry value backed
  up and restored, as in the early harness); Linux
  `$HOME/.local/opt/yom/bin/yom` with the bin directory on the launched
  processes' PATH (the ephemeral runner has no persistent user PATH to
  rewrite). Verifies `--version`/`VERSION`/archive and VSIX name
  versions agree. Installs the exact VSIX — and a tiny probe VSIX
  packaged from `editors/vscode/tests/installed/qualification/` — into
  fresh profiles outside the checkout via `code --install-extension`,
  then launches ordinary VS Code (`--user-data-dir`/`--extensions-dir`,
  `--disable-gpu`, `--disable-telemetry`, `--disable-crash-reporter`;
  no `--extensionDevelopmentPath`/`--extensionTestsPath` anywhere).
  The probe activates `onStartupFinished`, records installed extension
  identity/version/`extensionPath`, commands, language ids,
  diagnostics, command results and host facts to its env-named JSON,
  and the harness terminates the process tree. Fresh profiles disable
  the workspace-trust prompt feature so trusted scenarios are
  deterministic headlessly; the untrusted scenario re-enables it with
  `startupPrompt: never` and a fixture workspace folder.
- `compare` — loads both hosts' observations and fails on missing/
  failed evidence, differing source SHA / VSIX SHA-256 / CLI version /
  VSIX version, any unmet required scenario, or absent/tampered theme
  screenshots. Run/job URLs, hashes and tool/editor versions are
  recorded in both observation files and the compare step summary.

| Scenario (both hosts unless noted) | Strict expectation |
|---|---|
| `installed-full-exercise` (refreshed PATH) | `yom new` under a path with spaces; `src/main.yom` opens as `yom`; installed `examples/hello.yom` clean; CRLF+Unicode `@` gives exactly `E1001` at [1,17)-[1,18); correction+save clears; explicit Run prints `Yom` ×3; explicit Test passes `addition`; explicit Build succeeds with no developer shell (`INCLUDE`/`LIB`/`cl` absent on Windows, `cc` present on Linux; build returns an output path and the harness launches that executable directly, argv-only, printing `Yom` ×3); all seven installed `examples/core/*.yom` open as `yom` and check clean; snippet insertion from the Yom provider, four-space indentation despite tab-preferring user settings, and save-triggered check proven check-only from the Yom output channel (no run/build/test invocations on save) |
| `installed-stale-path` (Windows) | VS Code process PATH lacks the Yom bin; Check still finds `%LOCALAPPDATA%\Programs\Yom\bin\yom.exe` |
| `installed-valid-override` | Standard install hidden; `yom.cliPath` points at a copied CLI under a path with spaces; observed setting plus clean Check prove the override |
| `installed-missing-cli` | Stale PATH, standard install hidden, no override: Check cancels, no diagnostics, no crash |
| `installed-missing-linker` | `YOM_CC` names an absent path in the editor host env: Check succeeds; Run succeeds via interpreter **or** reports `E0106` (see note); Build — and Test when it links — exit 1 with `E0106` in stderr/output, no build artifact, no Problems entries, subsequent Check recovers |
| `installed-untrusted` | Restricted Mode: `isTrusted=false`, `yom` recognised, Check/Run cancel with no diagnostics/output |
| `installed-save-failure` | Read-only source edited dirty in memory: Check/Run/Build/Test cancel, disk unchanged, still dirty, no diagnostics |
| `installed-uninstall-reinstall` | Install → Check works → `code --uninstall-extension yom-language.yom` → extension gone, `.yom` no longer `yom`, commands absent → reinstall same VSIX (same SHA) → recognised, Check works. The CLI stays installed |
| `installed-theme-light` / `installed-theme-dark` | Fresh installed launches of a syntax-rich `.yom` under Default Light/Dark Modern; the probe signals screenshot-ready and holds; the harness captures the real window (Linux: Xvfb + ImageMagick `import`; Windows: PowerShell/System.Drawing `CopyFromScreen`) and uploads the PNG. Unavailable capture is recorded as a gap and fails the scenario — probe/API facts never substitute for visible rendering |

Every scenario records duration (cold = first launch on the host,
warm = later launches) plus editor/tool versions, checksums and
candidate identities. Observations are written even on failure.

**Missing-linker Run note (semantics to confirm at review):** the
assignment expected Run to succeed via the interpreter with `YOM_CC`
absent. In this tree `yom run` first builds natively
(`crates/yom-cli` `run_run` → `build_file`), and the accepted DX.03
editor smoke (`editors/vscode/tests/editor_test_runner.js`) asserts
Run/Build/Test all exit 1 with `E0106` under a missing linker. The
classifier therefore accepts either recorded Run outcome — exit 0
printing `Yom` ×3 (interpreter) or exit 1 with `E0106` (native-link
run) — and records which occurred, while Build (and a linking Test)
must report `E0106`. No outcome is fabricated.

Dispatch (Lead, from the candidate SHA; first run `release.yml` and
`package-vsix.yml` at that SHA and note their run ids):

```powershell
gh workflow run editor.yml --ref <candidate-branch> -f mode=installed `
  -f cli_run_id=<release-run-id> -f vsix_run_id=<package-vsix-run-id>
gh run watch <run-id> --exit-status
gh run download <run-id> -n editor-installed-compare-<attempt> -D $env:TEMP\yom-installed-compare
```

Validate the YAML/harness remotely before a full dispatch (never
locally):

```powershell
rbuild go run github.com/rhysd/actionlint/cmd/actionlint@v1.7.10 -shellcheck= -pyflakes= .github/workflows/editor.yml
rbuild python -B -m unittest discover -s scripts/release/editor
```
