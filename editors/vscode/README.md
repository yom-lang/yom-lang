# Yom for VS Code (development extension)

Basic editor support for `.yom` files: syntax highlighting,
four-space indentation and brackets, snippets, four explicit CLI
commands, and compiler diagnostics on save. It is dependency-free:
no npm packages, no bundled language server, no formatter, no
debugger, and nothing is published.

> **Status (integrated and passing on the provisioned host).**
> P3.22 was accepted at `25c006c`. The full isolated editor
> profile (`rbuild --profile editor`: static checks, Node unit
> tests, locked CLI build, CLI smoke, TextMate synthetic and
> seven-example tokenization with VS Code's bundled
> vscode-textmate/oniguruma, and the headless in-host editor
> smoke with all seven Core examples opened read-only, real
> contributed-snippet insertions, and the four CLI commands)
> passes with its verified completion marker on Node.js 26.7 /
> VS Code 1.151.1. That validates this Linux remote-builder
> host only; do not claim support for any other host
> (including Windows) until the same profile passes there.
> Rendered colours remain unverified (see Limitations).

## What you get

- `.yom` files recognised as the `yom` language, with a TextMate
  grammar for the supported syntax: functions, bindings, structs,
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
  and `test ...:`. Use four spaces and no tabs, like the compiler.
- Snippets for functions, `main`, `if`, `else if`, `else`,
  `while`, `let`, `var`, `struct`, `test`, `print`, `len(...)`,
  `to_string(...)`, and `requires`.
- Compiler diagnostics in the Problems panel after each save
  (see below).
- Four explicit commands (next section). Nothing runs implicitly
  except the read-only check on save.

## Setup

1. Build the `yom` CLI from this repository and note the absolute
   path of the executable.
2. Load this folder as a development extension: from the repository
   root, run

   ```text
   code --extensionDevelopmentPath editors/vscode
   ```

   Or open the `editors/vscode` folder and start debugging an
   extension development host if you have a local launch
   configuration. No package installation or publishing step is
   involved.
3. Point the extension at your CLI in your **user** settings (see
   Security). Open a `.yom` file, run `Yom: Check File`, and look
   for results in the Problems panel and the `Yom` output channel.

No project file is needed: commands act on the active `.yom` file.

## Configuration

```jsonc
{
  "yom.cliPath": "/absolute/path/to/yom",
  "yom.checkOnSave": true,
  "yom.timeoutSeconds": 120
}
```

- `yom.cliPath` — path to the `yom` executable. Empty (the
  default) means `yom` searched on `PATH`. A value with a path
  separator must be absolute; relative paths are rejected, and `~`
  is not expanded (there is no shell to expand it).
- `yom.checkOnSave` — when true (the default), saving a `.yom`
  file runs `yom check --json` and shows its diagnostics.
- `yom.timeoutSeconds` — cancels a CLI command after this many
  seconds (default 120, clamped to 1–3600).

### Security: user-controlled executable, workspace trust

- `yom.cliPath` is a machine-scoped setting: it can only come from
  user (machine) settings. Values written in workspace or folder
  settings are ignored — the extension logs this once in the
  `Yom` output channel — so a cloned repository cannot choose the
  program your editor runs when you open a file.
- **Restricted Mode is explicitly supported for language
  features only** (`capabilities.untrustedWorkspaces` in
  `package.json`): highlighting, indentation, and snippets work
  while untrusted, but every Yom command and check-on-save —
  including the re-check after trust is granted — is refused
  with an explanation until the workspace is trusted. Trust the
  workspace to enable the CLI.
- The CLI is always started with a separate argv array and no
  shell, so file paths with spaces need no quoting tricks and
  shell metacharacters in a path are inert.
- Saving runs only `check`. It never runs, builds, or tests your
  program. Stdin is explicitly ignored for every CLI invocation,
  so a program under `run`/`test` sees end-of-file immediately
  instead of inheriting or blocking on the editor's stdin.

## Commands

Run these from the Command Palette (`Yom: ...`) with a saved
`.yom` file active. An unsaved file is saved first.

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

## Diagnostics on save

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

## Development and tests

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

- “Could not find the Yom CLI”: set `yom.cliPath` in your user
  settings to the full path, or put `yom` on `PATH`.
- Commands refuse to run: the workspace is untrusted. Trust it,
  or open the file outside a workspace.
- “relative path” error: use an absolute `yom.cliPath`, or a bare
  name such as `yom` for `PATH` lookup.
- A workspace `.vscode/settings.json` entry for `yom.cliPath`
  seems ignored: that is intentional (see Security). Move it to
  user settings.
- Stale-looking squiggles: the `Yom` output channel logs
  discarded stale check results; save again to re-check.
- Untitled or virtual files are refused: save the file to disk
  first; the CLI reads a real path.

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
- No marketplace publishing; load the unpacked folder as above.
- Only `file:` documents are supported.
- The only validated host is the Linux remote builder running
  `rbuild --profile editor` to its completion marker.
  `package.json` declares `engines.vscode: ^1.85.0` as the
  minimum supported VS Code, but only VS Code **1.151.1** on
  Linux has actually been tested; other versions in the
  declared range are unproven. Windows and macOS use is
  untested.
