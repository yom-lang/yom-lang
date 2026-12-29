# Yom for VS Code

Basic editor support for `.yom` files: syntax highlighting,
four-space indentation and brackets, snippets, four explicit CLI
commands, and compiler diagnostics on save. It is dependency-free:
no npm packages, no bundled language server, no formatter, and no
debugger. The extension does not analyse Yom itself and bundles no
compiler: every command runs the separate installed `yom` CLI
(section "Install the Yom CLI first"), saving only ever *checks*, and
running, building, or testing a program happens only when you invoke
`Yom: Run File`, `Yom: Build File`, or `Yom: Test File` explicitly.

> **Status: published CLI, provisional editor package.**
>
> - **Published:** the Yom v0.1.0-alpha.1 CLI archives for Windows
>   x86-64 MSVC and Linux x86-64 GNU. Alpha 1 contains **no VSIX and
>   no Marketplace listing**, so with Alpha 1 alone this extension is
>   not installed for you and `.yom` files are plain text in VS Code
>   until a package is supplied (the terminal workflow in the
>   compiler archive's `GETTING_STARTED.md` works regardless).
> - **Provisional:** an Alpha 2 VSIX is planned but, at this copy
>   freeze, **no VSIX has been published**. The manual VSIX install
>   steps below apply only when a candidate release supplies the
>   file; use only the file name and checksum given in its release
>   notes. Do not treat a Marketplace search result or a future
>   listing as available until that release says so.
> - **Validated so far:** the development extension (P3.24) passed
>   its full isolated editor profile on the provisioned Linux host
>   (Node.js 26.7 / VS Code 1.151.1), including tokenization of the
>   seven Core examples, contributed-snippet insertions, and all
>   four CLI commands. That validates that Linux host only. The
>   installed-package journey on Windows (and a fresh-profile pass
>   on Linux) is Alpha 2 acceptance work still to be done, so the
>   Windows steps below are the candidate procedure to be verified,
>   not a claim that they have passed. Rendered colours remain
>   unverified on any host (see Limitations).

## What you get

- `.yom` files recognised as the `yom` language, with a TextMate
  grammar for the supported syntax: functions, bindings, structs,
  enums, `match` and `case`, resource declarations, `with` blocks, `?`,
  tests, contracts (`requires`, `ensures`, `invariant`, `old`),
  ownership modes (`mut`, `take`, `move`, `self`), primitive and
  capitalised types, builtins such as `print`, `len`, and
  `to_string`, comments, strings, and numbers. `for` is not
  highlighted as a keyword because the compiler does not accept it
  yet. Highlighting is spelling-based: `len`/`to_string` are
  coloured like builtins even if your program defines its own —
  the compiler decides what a name resolves to (ADR-011).
- Line comments with `#`, bracket pairing, and indentation
  that increases after block headers such as `fn ...:`,
  `if ...:`, `else if ...:`, `else:`, `while ...:`, `struct ...:`,
  `match ...:`, `case ...:` and `test ...:`. Yom defaults to four
  spaces per level, even if your general editor settings use tabs.
- Snippets for functions, `main`, `if`, `else if`, `else`,
  `while`, `let`, `var`, `struct`, `test`, `print`, `len(...)`,
  `to_string(...)`, `enum`, `match`, `resource`, `with`, `import` and
  contracts. The `with` example assumes the `Ticket` type from `resource`.
- Compiler diagnostics in the Problems panel after each save
  (see below).
- Four explicit commands (see Commands below). Nothing runs
  implicitly except the read-only check on save.

## Install the Yom CLI first

Highlighting and snippets work without the compiler. For diagnostics
and commands, install a separate published CLI archive first
(full steps, checksum checks, and recovery guidance are in the
archive's `GETTING_STARTED.md`), then install the extension. On
Windows, the reference layout is a manual, per-user install — no
installer and no administrator rights:

1. Download `yom-v0.1.0-alpha.1-windows-x86_64.zip` and
   `SHA256SUMS.txt` from the v0.1.0-alpha.1 release, and verify the
   zip hash in PowerShell:

   ```powershell
   Get-FileHash .\yom-v0.1.0-alpha.1-windows-x86_64.zip -Algorithm SHA256
   Select-String -Path .\SHA256SUMS.txt -Pattern 'windows-x86_64.zip$'
   ```

2. Extract the zip and copy the *contents* of its top-level version
   folder into `%LOCALAPPDATA%\Programs\Yom`, so the executable is
   exactly `%LOCALAPPDATA%\Programs\Yom\bin\yom.exe` (see
   `GETTING_STARTED.md` section 1.2 for a copy-paste PowerShell
   version that flattens the version folder for you). Do not leave
   the version folder nested inside `Programs\Yom`.
3. Add `%LOCALAPPDATA%\Programs\Yom\bin` to your **persistent user
   PATH** (the idempotent PowerShell snippet is in
   `GETTING_STARTED.md` section 1.3), then open a new PowerShell
   window and confirm:

   ```powershell
   Get-Command yom
   yom --version
   ```

   `Get-Command` should show the `...\Programs\Yom\bin\yom.exe`
   path. The Alpha 1 preview reports `yom 0.1.0`.

On Linux x86-64 GNU the equivalent manual install is to verify
`yom-v0.1.0-alpha.1-linux-x86_64.tar.gz` with
`sha256sum -c --ignore-missing SHA256SUMS.txt`, extract it into
`~/.local/opt/yom` (`mkdir -p ~/.local/opt/yom` then
`tar -xzf <archive> -C ~/.local/opt/yom --strip-components=1`),
and put `~/.local/opt/yom/bin` on PATH
(section 8 of `GETTING_STARTED.md` gives the persistent-login-shell
form). Either way, **fully restart VS Code** after changing PATH if
it was already open (next section) — a desktop-launched editor keeps
the environment it started with.

Prerequisite split to remember: `yom check` needs no C toolchain,
but `yom run`, `yom test`, and `yom build` link a native program
and need `cl.exe` via Visual Studio Build Tools (Desktop
development with C++, x64 MSVC + Windows SDK) on Windows or `cc` on
Linux. A missing linker is `E0106` (exit 1) even when checking
passes cleanly; see Troubleshooting.

## Install this extension

### From a supplied VSIX (the Alpha 2 candidate route, when published)

No VSIX was included in Alpha 1 and none is published yet (see the
status note at the top). When a candidate release supplies one:

1. Download the `.vsix` file named in that candidate's release
   notes and verify its SHA-256 against the checksum supplied with
   the candidate.
2. In VS Code, open the Extensions view (`Ctrl+Shift+X`), choose
   **Views and More Actions…** (the `...` menu), select
   **Install from VSIX…**, and pick the file. Or, from a terminal:
   `code --install-extension <path-to-file>.vsix` using the exact
   file name from the release notes.
3. Open a project containing a `.yom` file and confirm VS Code
   selects the Yom language for it. If it still shows plain text,
   fully restart VS Code and confirm the extension is enabled in
   the Extensions view. No workspace setting or project file is
   needed: commands act on the active `.yom` file.

Do not rely on the Marketplace for this package until a release
announces a listing; the manual VSIX route above is
store-independent.

### Fully restart VS Code after PATH or extension changes

Quit VS Code completely — close all windows, not just the current
tab — then relaunch it from the desktop or Start menu and reopen
your folder. Reload Window alone may keep the `PATH` the editor
process started with, so it is not a substitute when the CLI "is
not found" right after a PATH fix. The same applies to environment
variables such as `YOM_CC`: values set in a terminal after the
editor launched are invisible to that running editor.

### Development host (source-checkout route, for contributors)

1. Build the `yom` CLI from this repository and note the absolute
   path of the executable, or install a published archive as above.
2. From the repository root, run

   ```text
   code --extensionDevelopmentPath editors/vscode
   ```

   Or open the `editors/vscode` folder and start debugging an
   extension development host if you have a local launch
   configuration. No package installation or publishing step is
   involved in this route.
3. Point the extension at your CLI in your **user** settings (see
   Configuration and Security). Open a `.yom` file, run
   `Yom: Check File`, and look for results in the Problems panel
   and the `Yom` output channel.

## Configuration

```jsonc
{
  "yom.cliPath": "/absolute/path/to/yom",
  "yom.checkOnSave": true,
  "yom.timeoutSeconds": 120
}
```

- `yom.cliPath` — path to the `yom` executable. Empty (the
  default) enables automatic discovery. A value with a path
  separator must be absolute; relative paths are rejected, and `~`
  is not expanded (there is no shell to expand it).
- `yom.checkOnSave` — when true (the default), saving a `.yom`
  file runs `yom check --json` and shows its diagnostics.
- `yom.timeoutSeconds` — cancels a CLI command after this many
  seconds (default 120, clamped to 1–3600).

### Explicit override with `yom.cliPath`

Leave `yom.cliPath` empty in the normal case: the extension looks
up `yom` on the editor's `PATH`. Starting with preview 0.1.1, if
Windows VS Code cannot find it there, it also checks
`%LOCALAPPDATA%\Programs\Yom\bin\yom.exe`. This helps when VS Code
was already open during installation. An explicit setting takes
priority; clear a broken override to restore automatic discovery.
Set it explicitly only when you keep several installs, cannot rely
on PATH (for example a desktop session that has not picked up a
new login-shell PATH on Linux), or the editor still reports the
CLI missing. Put the value in your **user** settings JSON
(Command Palette → **Preferences: Open User Settings (JSON)**):

```jsonc
{
  // Windows manual install:
  "yom.cliPath": "C:\\Users\\<your-name>\\AppData\\Local\\Programs\\Yom\\bin\\yom.exe"
}
```

```jsonc
{
  // Linux manual install:
  "yom.cliPath": "/home/<your-name>/.local/opt/yom/bin/yom"
}
```

In JSON, Windows backslashes must be doubled as shown; replace
`<your-name>` with your account name. A path-like value must be
absolute, `~` is not expanded, and workspace/folder values are
intentionally ignored (see Security) — set the **user** value.
To verify which executable ran, invoke any `Yom:` command and open
**Output → Yom**: the first logged line is the executable plus
arguments. Clear the setting (remove it or set `""`) to return to
PATH discovery; do this in particular before deleting an install
that the setting points at (see Removal and reinstall).

### Security: user-controlled executable, workspace trust

- `yom.cliPath` is a machine-scoped setting: it can only come from
  user (machine) settings. Values written in workspace or folder
  settings are ignored — the extension logs this once in the
  `Yom` output channel — so a cloned repository cannot choose the
  program your editor runs when you open a file.
- **Restricted Mode is explicitly supported for language
  features only** (`capabilities.untrustedWorkspaces` in
  `package.json`): highlighting, indentation, and snippets work
  while untrusted, but every Yom command and check-on-save is
  refused with an explanation until the workspace is trusted.
  Trust the workspace to enable the CLI; when trust is granted,
  the active saved `.yom` file is re-checked automatically if
  `yom.checkOnSave` is on.
- The CLI is always started with a separate argv array and no
  shell, so file paths with spaces need no quoting tricks and
  shell metacharacters in a path are inert.
- Saving runs only `check`. It never runs, builds, or tests your
  program. Stdin is explicitly ignored for every CLI invocation,
  so a program under `run`/`test` sees end-of-file immediately
  instead of inheriting or blocking on the editor's stdin.

## Commands

Run these from the Command Palette (`Yom: ...`) with a saved
`.yom` file active. In a trusted workspace, the command saves edits
first. If saving fails or is cancelled, the command stops. Save
untitled buffers as `.yom` files before invoking a command.

| Command | Runs | Output |
|---|---|---|
| `Yom: Check File` | `yom check --json <file>` | Diagnostics in Problems; empty result clears old ones |
| `Yom: Run File` | `yom run <file>` | Program stdout/stderr streamed to the `Yom` output channel |
| `Yom: Build File` | `yom build -o <output> <file>` | `target/yom-vscode/<stem>-<hash>` under the workspace folder (or the file's folder); add `.exe` on Windows |
| `Yom: Test File` | `yom test <file>` | Test report streamed to the `Yom` output channel |

Build output is always a separate path from the source, and the
compiler itself refuses an output that aliases the source file.
The `<hash>` is a short digest of the full source path, so two
sources with the same file stem in different directories do not
collide on one output path.

Linker requirement differs by command: **Check File** never links
and needs no C toolchain, while **Run File**, **Build File**, and
**Test File** produce a native executable and therefore need the
host linker (`cl.exe` via Visual Studio Build Tools on Windows,
`cc` on Linux) — a missing one is `E0106`, even when checking
passes. Run and Test output is streamed to the `Yom` output
channel, but stdin is EOF immediately for editor-launched
programs: for a program that reads interactive input, use
`yom run <file>` in a terminal instead, where stdin is inherited.

## Diagnostics on save

### Try it: break a starter file, then fix it

With a project from `yom new demo` open and trusted
(`GETTING_STARTED.md` section 4 walks through creating it):

1. Open `src/main.yom` and save once — the Problems panel should
   be empty for the valid starter.
2. In `fn main():`, append a space and `@` to the end of the
   `print("Hello from Yom! " + ...)` line and save again. Only the
   checker runs on save; the Problems panel now underlines the
   `@`. Clicking the diagnostic takes you to that exact character.
3. Delete the `@` and save: the squiggle clears.
4. Run the program explicitly with **Yom: Run File** (or
   `yom run src\main.yom` in a terminal) and confirm it prints
   `Hello from Yom! 5`; **Yom: Test File** runs the starter's
   "addition" test.

If nothing appears, the usual causes are an untrusted workspace
(commands are refused until trusted), an unsaved/untitled buffer
(check-on-save uses the file on disk; explicit commands save
first), or the extension/CLI not being found — the `Yom` output
channel logs which executable was attempted, and Troubleshooting
below takes it from there.

`yom check --json` returns schema-version-1 JSON on stdout with
UTF-8 byte-offset spans. The extension converts each span to an
editor range (zero-based line, UTF-16 character): for example the
source `fn main():` then `    print("é😀") @` reports `E1001` at
bytes `[31,32)`, which the editor shows at line 2, characters
18–19 (one-based), i.e. exactly on the `@`. CRLF files take the
carriage return into account.

Only the newest check for a file may update the Problems panel:
if you save again while a check is running, the older response is
discarded, and closing a file discards its late response and
clears its diagnostics. Fixing the error and saving again clears
the squiggle. Spanless diagnostics appear at the first character,
and diagnostics the compiler reports for a different file are not
drawn in yours. Compiler-suggested fixes are never applied or
offered automatically by this version.

Failure reporting differs by kind. A **missing or unstartable
CLI** (`ENOENT` and similar) is reported in a notification and
the `Yom` output channel — on explicit commands every time, on
save at most once per executable per session — with no Problems
entry. **Malformed JSON** from the CLI is reported as an
editor-level Problems diagnostic (`yom-vscode-cli` at the first
character) plus the output channel, and additionally as an
error notification for explicit commands; the next successful
check replaces it. Both point you at the `yom.cliPath` user
setting. Automatic checks never run against unsaved text: a
dirty buffer is skipped rather than having disk offsets mapped
onto it.

## Readability: before and after

P3.24 changes no language rules. It makes the accepted ADR-011
spellings easier to write correctly. Before, a grade ladder needed
extra indentation at every branch; the `else if` snippet keeps
each condition at the left edge, where thresholds are adjusted:

```yom
if score >= 90:
    print("A")
else if score >= 70:
    print("middle")
else:
    print("low")
```

Before, loop bounds repeated the fixed array size; the `len`
snippet writes the bound once, and `to_string` labels a number
without splitting the print:

```yom
while index < len(students):
    print("Total score: " + to_string(total))
```

A beginner still has to learn the same ownership and contract
rules as in any Yom file; the extension adds no new rule and asks
for no clone, manual free, or weaker check.

## Removal and reinstall

Removing the extension and removing the CLI are separate steps;
your project folders are untouched by either.

**Extension (installed from a VSIX):** open the Extensions view,
find **Yom**, choose **Uninstall**, and restart VS Code if
prompted. A development-host load has nothing to uninstall — just
stop starting it with `--extensionDevelopmentPath`.

**CLI:** close VS Code and any terminal using the executable,
then, on Windows: remove the `%LOCALAPPDATA%\Programs\Yom\bin`
entry from your user PATH, clear any `yom.cliPath` user setting
that points at the removed `yom.exe` (or set it to `""`), delete
the `%LOCALAPPDATA%\Programs\Yom` folder, and fully restart
VS Code / open a new PowerShell — `Get-Command yom` should no
longer resolve to that copy. On Linux: remove the Yom `PATH` line
from `~/.profile` if you added one, clear a `yom.cliPath` pointing
at the removed binary, delete `~/.local/opt/yom`, and restart the
editor and shell. Step-by-step removal commands are in
`GETTING_STARTED.md` (Windows section 7, Linux section 8).

**Reinstall:** repeat "Install the Yom CLI first" and, for a
supplied VSIX, "From a supplied VSIX" above — verify the new
archive's checksum, confirm `yom --version` from a new terminal,
fully restart VS Code, and re-run **Yom: Check File** on a starter
project before debugging anything else.

## Development and tests

The rest of this README is for contributors working from a source
checkout. End users do not need a Rust toolchain, `rbuild`, or
anything in this section.

All commands below run through `rbuild` on the remote builder
(never locally in this repository's agent workflow):

```text
rbuild --profile editor --print-config
rbuild --profile editor node --test editors/vscode/tests/unit.test.js
rbuild --profile check
rbuild cargo test --locked -p yom-driver --test core_applications
rbuild --profile editor
```

`rbuild --profile editor` is the single fail-fast pipeline in
`tests/run_editor.sh`: tool preflight, static smoke, Node unit
tests, locked CLI build (`cargo build --locked -p yom-cli`),
CLI smoke against that binary, then the bounded editor smoke.
It is bounded overall by `YOM_EDITOR_TIMEOUT_SECONDS` (default
1800; the rbuild profile schema has no timeout key, so the bound
lives in the runner) and by
`YOM_EDITOR_SMOKE_TIMEOUT_SECONDS` (default 600) for the editor
step. On full success it writes
`target/yom-editor-smoke/passed.txt` (first line
`YOM_EDITOR_PROFILE_PASSED`) inside the dedicated editor target
volume; a stale marker is removed at the start of every run, so
a failed or timed-out run leaves no marker. Waiting for a busy
container is separate (`--no-wait` / `--queue-timeout` are
rbuild client flags, not profile settings).

- `tests/static_smoke.py` — Python 3 only. Parses every JSON file,
  checks contributions are wired to real files, the grammar and
  snippets cover the supported syntax, the JavaScript sources are
  dependency-free and shell-free, trust and stale-response
  handling are present, and the Unicode fixture constants are
  recomputed independently. It proves nothing about editor or CLI
  behaviour.
- `tests/unit.test.js` — Node `node --test` (Node 20+ required;
  the editor image provides Node.js 26). Checks the
  byte-offset to UTF-16 mapping (LF, CRLF, multi-byte and combining
  characters, EOF), schema-1 JSON validation, diagnostic mapping
  and file filtering, user-only executable resolution (including
  unsafe workspace values and untrusted workspaces), the four argv
  shapes, stale-response gating, and cross-file consistency. It
  needs no editor host.
- `tests/cli_smoke.py` — needs a built `yom` binary. Copies
  `examples/hello.yom` into a temporary path with spaces and
  verifies check (empty diagnostics), run (prints `Yom` three
  times), build to a separate output (built program runs), test
  (the addition test passes), and the LF/CRLF Unicode fixtures.
- `tests/editor_smoke.sh` — needs the VS Code Electron binary
  (`YOM_CODE_BIN`, default `/usr/share/code/code`), `xvfb-run`,
  `xauth`, and the CLI binary (argument, `YOM_CLI`, or the
  default absolute `<repo>/target/debug/yom`; relative paths
  resolve against the repo root). Launches headless VS Code
  with this extension and runs `tests/editor_test_runner.js`
  inside it: language detection; all seven
  `examples/core/*.yom` opened and shown read-only (clean,
  `yom`, byte-identical on disk afterwards); command
  registration; all four commands; exact diagnostic positions;
  clearing after a fix-and-save; check-on-save after breaking
  the file again; closing a document clears its diagnostics;
  four-space indentation (including exactly eight spaces after
  a four-space indented `else if`); real contributed-snippet
  insertions in scratch documents; and behavioral negative
  paths — untitled rejection, CRLF coordinates, malformed-JSON
  reporting and recovery, missing-CLI cancellation on explicit
  and save-triggered checks, stale/reordered and
  closed-document late responses, and a trust/workspace-settings
  section whose scripting is limited by the host (there is no
  public API to grant/revoke trust or count notifications, so
  those outcomes are recorded in the log and the branches are
  asserted according to the host's actual trust state). Snippets
  are fetched from VS Code's own provider
  (`vscode.executeCompletionItemProvider`, kind `Snippet`, insert
  text asserted) and applied with `insertSnippet` — covering
  `else if`, `len`, and `to_string` — rather than simulating
  suggest-widget keystrokes, for which there is no deterministic
  public API. It uses a temporary VS Code profile (deleted
  afterwards unless `KEEP_EDITOR_SMOKE_DIR` is set) seeded with
  telemetry off and updates disabled, bounds the editor process
  (default 600s, `YOM_EDITOR_SMOKE_TIMEOUT_SECONDS`), and requires
  the in-host completion marker the runner writes only after all
  assertions pass — a bare VS Code exit code 0 is not accepted.
  Missing prerequisites exit 77 and are never reported as a pass.
- `tests/run_editor.sh` — the `editor` profile pipeline above.
  Fail-fast: the first failing step aborts the run and no profile
  completion marker is written. Its TextMate steps run
  `tests/textmate_smoke.js` under
  `ELECTRON_RUN_AS_NODE=1 /usr/share/code/code` (the installed
  VS Code binary, overridable with `YOM_CODE_BIN`).
- `tests/textmate_smoke.js` — test-only real tokenization using
  the installed VS Code application’s bundled
  `vscode-textmate`/`vscode-oniguruma` modules (no new
  dependencies; this script is not part of the extension
  runtime). `--synthetic` asserts actual token scopes for
  `fn`/`struct`/`pub`, `else if`, `len`, `to_string`, strings,
  comments, and integer/float literals on a fixed fixture
  (63/63 checks passed on the provisioned VS Code 1.151.1).
  `--examples` tokenizes all seven Core programs asserting
  `source.yom`-rooted scopes and content-derived scope checks;
  it runs as part of the final profile pipeline (109/109 checks
  passed with P3.22 accepted). Missing or changed
  bundled internals fail loudly (exit 2) instead of skipping.
  Run the synthetic fixture alone with:
  `rbuild --profile editor env ELECTRON_RUN_AS_NODE=1 /usr/share/code/code editors/vscode/tests/textmate_smoke.js --synthetic`.

### Isolated editor provisioning (Lead only)

The default Rust profile, image (`rbuild-rust:1`), and volumes are
unchanged. The `editor` profile in `.rbuild.json` is isolated:
project `YomEditor` (container `rbuild-yomeditor`, remote source
tree `src/YomEditor`), image `rbuild-yom-editor:1`, and dedicated
volumes `rbuild-yomeditor-cargo-home` (`/cargo`) and
`rbuild-yomeditor-target` (`/workspace/target`) — never the shared
default cargo home.

Provisioning the image is a Lead/builder admin step, not part of
normal validation (agents do not build it here):

```text
docker build -f editors/vscode/tests/editor.Dockerfile -t rbuild-yom-editor:1 .
```

`tests/editor.Dockerfile` starts `FROM rbuild-desktop:1` (already
installed on the builder with Node.js 26, Python 3, cargo, and
cc) and adds only:

- VS Code stable from Microsoft's signed APT repository
  (`https://packages.microsoft.com/repos/code`, suite `stable`).
  The repository key is downloaded from
  `https://packages.microsoft.com/keys/microsoft.asc`, pinned to
  fingerprint `BC528686B50D79E339D3721CEB3E94ADBE1229CF`, and
  trusted only for that repository via `Signed-By`. The build
  fails on any fingerprint mismatch; no other third-party APT
  sources are added.
- `xvfb`, `xauth`, `fonts-dejavu-core`, `fonts-liberation`, and
  `util-linux`. (The image performs no runtime version checks;
  all testing happens afterwards via `rbuild --profile editor`.)

Validate the provisioned profile in this order:
`rbuild --profile editor --print-config` (isolation),
`rbuild --profile editor node --test editors/vscode/tests/unit.test.js`
(isolated Node), then `rbuild --profile editor` (full pipeline).
If the image is missing, rbuild fails at container creation —
provision the image first; there is no shared-toolchain fallback.

## Troubleshooting

Recover in this order — executable, PATH/restart, override, trust,
linker — before reinstalling anything. The **Output → Yom**
channel is the first place to look: it logs the exact executable
and arguments attempted, missing-CLI failures, and discarded
stale check results.

- **“Could not find the Yom CLI”**: first verify the executable
  directly (`yom --version` in a new terminal; on Windows
  `& "$env:LOCALAPPDATA\Programs\Yom\bin\yom.exe" --version`).
  If PATH was fixed or the CLI installed after VS Code launched,
  fully quit VS Code (all windows) and relaunch it — Reload Window
  may keep the stale PATH. Otherwise set `yom.cliPath` in your
  **user** settings to the full path, or put `yom` on `PATH`.
- **`.yom` files are plain text / Yom is not offered**: the
  extension is not installed or not enabled. Alpha 1 shipped no
  VSIX; for a supplied Alpha 2 VSIX use Extensions view →
  **… → Install from VSIX…**, then fully restart VS Code. Once
  installed, no workspace setting is needed for recognition.
- **Commands refuse to run**: the workspace is untrusted
  (Restricted Mode). Trust it, or open the file outside a
  workspace. Language features work untrusted; CLI commands and
  check-on-save do not, by design.
- **“relative path” error**: use an absolute `yom.cliPath` (with
  doubled backslashes in JSON on Windows), or a bare name such as
  `yom` for `PATH` lookup. `~` is not expanded.
- **A workspace `.vscode/settings.json` entry for `yom.cliPath`
  seems ignored**: that is intentional (see Security). Move it to
  user settings.
- **`yom check` passes but Run/Build/Test fail with `E0106`**:
  expected split — check does not link. Install the host linker
  toolchain (Visual Studio Build Tools “Desktop development with
  C++” on Windows; `cc` on Linux), or set `YOM_CC` to one
  compatible driver path. Restart the editor after changing
  environment variables.
- **Stale-looking squiggles / nothing updates on save**: the file
  must be saved (auto-check reads disk and skips dirty buffers).
  Save again or run **Yom: Check File**; the `Yom` output channel
  logs discarded stale check results. Fixing the error and saving
  clears its diagnostic.
- **“Did not return readable JSON” (`yom-vscode-cli`
  diagnostic)**: the configured executable is probably not a
  `yom` binary or is an outdated copy. Check the executable
  logged in **Output → Yom**, run its `--version`, and point
  `yom.cliPath` (user settings) at the installed CLI.
- **A command times out**: raise `yom.timeoutSeconds` in user
  settings if the work legitimately needs longer (default 120,
  clamped to 1–3600).
- **Untitled or virtual files are refused**: save the file to disk
  first; the CLI reads a real path. Use four spaces, no tabs.

## Limitations

- TextMate **scopes** are verified by `tests/textmate_smoke.js`
  using VS Code’s bundled textmate/oniguruma modules (synthetic
  fixture and all seven Core examples, in the final profile).
  Rendered **colours are not**
  verified: themes map scopes to colours in the UI layer, and
  no public extension API exposes token scopes or colours to
  the in-host runner (`inspectTmScopes` is an interactive UI
  command; the semantic-tokens provider API is for LSP tokens,
  which this extension does not provide). Colour appearance
  must be confirmed by a human looking at the editor.
- No language server, hover, go-to-definition, semantic
  completion, formatter, code actions, or debugger (later
  phases). Snippet suggestions are VS Code's built-in snippet
  provider over our contributed snippets, not semantic
  completion.
- On POSIX, CLI timeouts and extension deactivation terminate
  the CLI's whole process group, so a program started by
  `yom run` is terminated too. On Windows only the direct CLI
  child is terminated (no Job Objects), so a spawned program
  may survive; a descendant that creates its own session can
  also escape the group on POSIX.
- No published VSIX or Marketplace listing exists yet; the
  install routes are the development-host load above today, or a
  supplied candidate VSIX when one is published (see the status
  note at the top).
- Only `file:` documents are supported.
- The only validated host is the Linux remote builder running
  `rbuild --profile editor` to its completion marker.
  `package.json` declares `engines.vscode: ^1.85.0` as the
  minimum supported VS Code, but only VS Code **1.151.1** on
  Linux has actually been tested; other versions in the
  declared range are unproven. Windows installed-package use is
  the Alpha 2 candidate procedure in this README and still needs
  its native Windows validation pass before it can be claimed as
  tested; there is no published macOS CLI archive.
