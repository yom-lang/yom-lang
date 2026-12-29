# Getting started with Yom

Windows is the reference journey in this guide: ordinary PowerShell, desktop
VS Code, and a per-user installation — no source checkout, no administrator
rights, and no installer. Linux x86-64 GNU steps are in
[section 8](#8-linux-x86-64-gnu).

> **What is published now, and what is still provisional**
>
> - **Published:** the Yom v0.1.0-alpha.1 developer preview — native CLI
>   archives for Windows x86-64 MSVC and Linux x86-64 GNU — from the
>   [v0.1.0-alpha.1 release](https://github.com/yom-lang/yom-lang/releases/tag/v0.1.0-alpha.1).
>   Alpha 1 contains **no VS Code extension package**.
> - **Provisional:** Alpha 2 is planned to add a manually installable VSIX
>   for VS Code. At this copy freeze no Alpha 2 VSIX and no Marketplace
>   listing has been published. Steps below that say "when supplied" apply
>   only to a future Alpha 2 candidate file named by its release notes;
>   use only the file name and checksum supplied with that candidate. The
>   installed-editor journey on Windows still requires the host validation
>   planned for Alpha 2 before it can be claimed as tested.
>
> Supported hosts are native Windows x86-64 (MSVC) and Linux x86-64 GNU
> (glibc). Other platforms and architectures are not supported by these
> archives. The compiler is a developer preview, not a stable release.

## Contents

1. [Windows: download, verify, and install the CLI](#1-windows-download-verify-and-install-the-cli)
2. [Windows: host linker prerequisite](#2-windows-host-linker-prerequisite-for-run-test-and-build)
3. [Windows: VS Code](#3-windows-vs-code)
4. [First project and first edit](#4-first-project-and-first-edit)
5. [Commands at a glance](#5-commands-at-a-glance)
6. [Troubleshooting and recovery](#6-troubleshooting-and-recovery)
7. [Remove or reinstall (Windows)](#7-remove-or-reinstall-windows)
8. [Linux x86-64 GNU](#8-linux-x86-64-gnu)
9. [What the Alpha 1 preview includes](#9-what-the-alpha-1-preview-includes)
10. [Alpha 1 clean-install evidence](#10-alpha-1-clean-install-evidence)

<a id="1-windows-download-verify-and-install-the-cli"></a>

## 1. Windows: download, verify, and install the CLI

### 1.1 Download the published Alpha 1 archive and verify it

| Host | Archive |
|---|---|
| Windows x86-64 | `yom-v0.1.0-alpha.1-windows-x86_64.zip` |
| Linux x86-64 GNU | `yom-v0.1.0-alpha.1-linux-x86_64.tar.gz` |
| Checksums | `SHA256SUMS.txt` |

Download the Windows zip and `SHA256SUMS.txt` from the release page linked
above. Verify the zip before extracting it. In the folder containing both
files, run:

```powershell
Get-FileHash .\yom-v0.1.0-alpha.1-windows-x86_64.zip -Algorithm SHA256
Select-String -Path .\SHA256SUMS.txt -Pattern 'windows-x86_64.zip$'
```

The hash from `Get-FileHash` must match the `windows-x86_64.zip` line in
`SHA256SUMS.txt` exactly (letter case does not matter). If the release you
downloaded is a later candidate, use the exact file names and checksum line
from its release notes instead of the Alpha 1 names above.

### 1.2 Place the archive contents under `%LOCALAPPDATA%\Programs\Yom`

The zip contains one top-level folder named for the version, with `bin`,
`docs`, `examples`, and other entries inside it. The goal of this step is
that the executable ends up at exactly:

```text
%LOCALAPPDATA%\Programs\Yom\bin\yom.exe
```

(that is, `C:\Users\<you>\AppData\Local\Programs\Yom\bin\yom.exe`). Do not
leave the version folder in between. No administrator rights are needed.

If you are reinstalling over an existing copy, close VS Code and any
PowerShell window that is running `yom.exe` first; Windows cannot replace
a running executable.

From the folder containing the verified zip, flatten the archive
contents into the install folder in PowerShell:

```powershell
# Change this line to the exact zip you downloaded and verified.
$archive = '.\yom-v0.1.0-alpha.1-windows-x86_64.zip'
$installRoot = Join-Path $env:LOCALAPPDATA 'Programs\Yom'
$staging = Join-Path $env:TEMP 'yom-install'
if (Test-Path -LiteralPath $staging) { Remove-Item -LiteralPath $staging -Recurse -Force }
New-Item -ItemType Directory -Force $staging | Out-Null
Expand-Archive -LiteralPath $archive -DestinationPath $staging -Force
$extracted = Get-ChildItem -LiteralPath $staging -Directory | Select-Object -First 1
if (-not $extracted) { throw "No folder found inside $archive" }
New-Item -ItemType Directory -Force $installRoot | Out-Null
Copy-Item -Path (Join-Path $extracted.FullName '*') -Destination $installRoot -Recurse -Force
$yomExe = Join-Path $installRoot 'bin\yom.exe'
Test-Path $yomExe
& $yomExe --version
```

`Test-Path` should print `True`, and the Alpha 1 preview reports
`yom 0.1.0`. The equivalent manual method in Explorer: extract the zip,
open the extracted version folder, and copy its *contents* (`bin`, `docs`,
`examples`, and so on) into a new `Programs\Yom` folder under your local
AppData directory — not the version folder itself.

### 1.3 Put `bin` on your persistent user PATH

Add the install `bin` folder — not `Programs\Yom` itself, and not the
download folder — to your **user** PATH. This snippet is safe to run more
than once; it adds the entry only if it is not already there:

```powershell
$bin = Join-Path $env:LOCALAPPDATA 'Programs\Yom\bin'
$userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
if (-not $userPath) { $userPath = '' }
$entries = @($userPath -split ';' | Where-Object { $_ })
if ($entries -notcontains $bin) {
    $newUserPath = ($entries + $bin) -join ';'
    [Environment]::SetEnvironmentVariable('Path', $newUserPath, 'User')
}
# Also update this PowerShell session so the check below works right away:
$env:Path = "$bin;$env:Path"
Get-Command yom
yom --version
```

`Get-Command yom` should show the `...\Programs\Yom\bin\yom.exe` path. If
it shows a different `yom.exe`, an earlier PATH entry is winning; check
its `Source` before assuming this install is broken (see
[section 6](#6-troubleshooting-and-recovery)). The user PATH change applies
to **newly started** programs: open a new PowerShell window to see it
without the session line above, and fully restart VS Code if it was
already open (section 3.3).

The downloaded `yom.exe` is self-contained: it embeds the matching Yom
runtime archive and the bundled standard library, so no separate Yom
runtime installation is required. `runtime/yom_runtime.c` inside the
install folder is included for transparency and audit. No Rust toolchain
is needed to use the downloaded archive.

<a id="2-windows-host-linker-prerequisite-for-run-test-and-build"></a>

## 2. Windows: host linker prerequisite for run, test, and build

`yom check` only checks your program; it never links a native executable
and needs no C toolchain. `yom run`, `yom test`, and `yom build` produce
and link a native program, so they need a host C linker driver:

- **Windows x86-64:** Visual Studio Build Tools with the **Desktop
  development with C++** workload, x64 MSVC tools, and the Windows SDK.
  When `YOM_CC` is unset, `yom` automatically locates a standard Visual
  Studio or Build Tools installation (through `vswhere.exe` /
  `vcvars64.bat`) and initializes its x64 MSVC environment, so `yom test`,
  `yom run`, and `yom build` work from a normal PowerShell, Command
  Prompt, or desktop VS Code window — no Developer Command Prompt required.
- If no suitable installation is found or started, `yom` exits with code 1
  and error `E0106` with installation guidance, and produces no
  executable. This is a setup problem, not a problem in your Yom source:
  `yom check` on the same file still succeeds.
- `YOM_CC` may point to one compatible link driver path (`cc` or
  `cl.exe`) to override auto-discovery. Setting it uses that exact path,
  so set it only when you mean to choose the toolchain yourself. Do not
  set it to raw `link.exe`.

<a id="3-windows-vs-code"></a>

## 3. Windows: VS Code

### 3.1 The extension package: Alpha 1 has none; install a VSIX only when supplied

Alpha 1 shipped the CLI only. With Alpha 1 alone, `.yom` files get no Yom
syntax recognition in VS Code, but the full terminal workflow in
[section 4](#4-first-project-and-first-edit) works with the installed CLI.

When an Alpha 2 candidate supplies a `.vsix` file (provisional — see the
status note at the top), install it manually; no Marketplace listing is
required or claimed:

1. Download the `.vsix` file named in the candidate release notes and
   verify it against the SHA-256 checksum supplied with that candidate.
2. In desktop VS Code, open the Extensions view (`Ctrl+Shift+X`), choose
   **Views and More Actions…** (the `...` menu at the top of the Extensions
   view), select **Install from VSIX…**, and pick the downloaded file.
   Alternatively, from PowerShell:
   `code --install-extension .\yom-<candidate>.vsix` using the exact file
   name from the release notes.
3. Open a `.yom` file. With the extension installed, VS Code should
   recognize it as a Yom file without any workspace setting. If it still
   shows as plain text, fully restart VS Code (section 3.3) and check the
   extension is enabled in the Extensions view.

Contributors working from a source checkout can instead load the
extension folder as a development extension; that route is documented in
the extension's own README (`editors/vscode/README.md` in the repository)
and is not needed to use a released CLI archive.

### 3.2 Trust the workspace before using Yom commands

The extension supports Restricted Mode for language features only:
highlighting, indentation, and snippets work while a workspace is
untrusted, but every Yom command and check-on-save is refused until the
workspace is trusted. When VS Code offers trust for your project folder,
trust it before running `Yom: Check File`. This is by design: an untrusted
cloned repository must not be able to make your editor run programs.

### 3.3 Restart VS Code fully after PATH or extension changes

A VS Code window launched from the desktop inherits the environment it
started with. Changing the user PATH (section 1.3) or installing the
extension does **not** update windows that are already open, and Reload
Window alone may keep the old PATH. After changing PATH or installing a
VSIX:

1. Quit VS Code completely (close all windows, not just the current tab).
2. Relaunch VS Code from the desktop or Start menu.
3. Reopen your project folder.

The same applies to environment variables such as `YOM_CC`: a value set in
a terminal after VS Code started is invisible to that running editor.

### 3.4 Explicit override: `yom.cliPath` (optional)

By default the extension looks for `yom` on the editor's `PATH`.
Starting with preview 0.1.1, Windows also checks
`%LOCALAPPDATA%\Programs\Yom\bin\yom.exe` if that lookup fails.
Clear an invalid override to use automatic discovery again. If
you keep several installs, PATH is inconvenient, or the editor still
cannot find the CLI, set the executable explicitly in your **user**
settings. Open the Command Palette and run **Preferences: Open User
Settings (JSON)**, then add or change:

```jsonc
{
  "yom.cliPath": "C:\\Users\\<your-name>\\AppData\\Local\\Programs\\Yom\\bin\\yom.exe"
}
```

Replace `<your-name>` with your account name (the folder under `C:\Users`
that matches your `%LOCALAPPDATA%`; if your profile is redirected, run
`Join-Path $env:LOCALAPPDATA 'Programs\Yom\bin\yom.exe'` in PowerShell
and copy the exact result). In JSON, backslashes must be doubled,
as shown. Rules that surprise people:

- Only **user (machine) settings** are honoured. A `yom.cliPath` written
  in a workspace or folder `.vscode/settings.json` is ignored on purpose,
  so a cloned repository cannot choose the program your editor runs.
  Move such a value to user settings.
- A value containing a path separator must be an **absolute** path.
  Relative paths such as `tools\yom.exe` are rejected, and `~` is not
  expanded (there is no shell to expand it). A bare name such as `yom`
  is allowed and means a PATH lookup.
- To go back to PATH discovery, remove the entry or set it to `""`.

To confirm which executable the editor used, run any `Yom:` command with
a `.yom` file open and look at the **Output → Yom** channel: the first
logged line shows the executable and arguments that were run.

<a id="4-first-project-and-first-edit"></a>

## 4. First project and first edit

Create a starter project and work through the basic commands. From any
folder in PowerShell:

```powershell
yom new demo
cd demo
yom check src\main.yom
yom test src\main.yom
yom run src\main.yom
```

Expected results: `yom new` creates `demo/` containing `src/main.yom`, a
project `README.md`, and an `AGENTS.md` guide for coding agents; it
refuses to overwrite an existing path (`E0105`). `yom check` succeeds
silently for the starter. `yom test` runs the starter's declared
"addition" test and passes. `yom run` prints
`Hello from Yom! 5` (the starter adds 2 + 3 and prints the result).

You can also run the packaged examples from your install folder:

```powershell
yom run "$env:LOCALAPPDATA\Programs\Yom\examples\hello.yom"
yom test "$env:LOCALAPPDATA\Programs\Yom\examples\hello.yom"
```

`hello.yom` prints `Yom` three times when run, and its `test "addition"`
passes under `yom test`.

### Open it in VS Code and fix a deliberate error

1. Open the `demo` folder in VS Code (`code .` from the project folder if
   the `code` command is available, otherwise **File → Open Folder…**)
   and open `src\main.yom`.
2. Save the file once. With the extension installed and the workspace
   trusted, check-on-save (on by default) runs `yom check` only — saving
   never runs, builds, or tests your program — and the Problems panel
   stays empty for the valid starter.
3. In `fn main():`, append a space and `@` to the end of the
   `print("Hello from Yom! " + ...)` line, then save. The Problems panel
   should underline the `@` with a compiler diagnostic. That squiggle is
   the checker pointing at the exact mistake.
4. Delete the `@`, save again, and the diagnostic clears. Now run the
   program explicitly — Command Palette → **Yom: Run File**, or
   `yom run src\main.yom` in a terminal — and confirm it prints
   `Hello from Yom! 5`.

Notes for this exercise: explicit editor commands save the file first and
need a real file on disk (untitled buffers are refused — save the file as
a `.yom` file first). Automatic check-on-save skips a dirty (unsaved)
buffer rather than mapping disk diagnostics onto unsaved text, so save
before expecting the Problems panel to update.

<a id="5-commands-at-a-glance"></a>

## 5. Commands at a glance

Editor commands (Command Palette, with a saved `.yom` file active) and
their CLI equivalents:

| Editor command | CLI equivalent | Needs a linker? | Result |
|---|---|---|---|
| `Yom: Check File` | `yom check <file>` | No | Diagnostics in the Problems panel; a clean check clears old ones |
| `Yom: Run File` | `yom run <file>` | Yes | Program output streamed to the `Yom` output channel |
| `Yom: Build File` | `yom build -o <output> <file>` | Yes | Executable under `target\yom-vscode\<stem>-<hash>.exe` in the workspace (or file) folder |
| `Yom: Test File` | `yom test <file>` | Yes | Test report in the `Yom` output channel |

CLI details worth knowing:

- `yom check` succeeds silently for valid programs. Compiler diagnostics
  go to stderr as human text by default, or as schema-version-1 JSON on
  stdout with `--json` (that is what the editor uses on save).
- `yom run` builds a temporary executable and runs it, preserving the
  program's exit status `0`–`255` (a fatal trap or signal maps to 1). In a
  terminal the program inherits stdin/stdout/stderr. **Through the
  editor**, stdin is EOF immediately, so a program that reads interactive
  input should be run from a terminal instead.
- `yom build -o <path>` writes the executable at exactly that path and
  never overwrites the source file. On Windows, end the output in `.exe`
  for an executable you can launch directly.
- `yom test` runs each declared test in an isolated subprocess and exits
  1 if any test fails.
- `yom new <directory>` creates the starter project described above.
- `yom fmt` and `yom inspect` are recognized but not implemented in this
  preview (`E0001`, exit 2).
- Exit codes: `0` success, `1` user compilation/test or toolchain-setup
  error, `2` CLI usage error, `3` internal failure (plus the program's own
  exit status for `yom run`). `yom <command> --help` prints options.

<a id="6-troubleshooting-and-recovery"></a>

## 6. Troubleshooting and recovery

Work through the symptom list in order; most setup problems are a stale
PATH or a not-yet-restarted editor, not a broken install. The safe first
check is always the executable itself, by its full path:

```powershell
& "$env:LOCALAPPDATA\Programs\Yom\bin\yom.exe" --version
```

| Symptom | First check | Fix |
|---|---|---|
| PowerShell says `yom` is not recognized | Does the full-path check above print a version? Does `Get-Command yom` show anything, and from where? | Re-run section 1.3, then open a **new** PowerShell window. The PATH entry must be the `bin` folder: `%LOCALAPPDATA%\Programs\Yom\bin`. |
| `Get-Command yom` finds a different `yom.exe` first | Look at its `Source` path | An earlier PATH entry wins. Remove the stale entry, or keep PATH discovery and expect that copy to be used; for the editor, set `yom.cliPath` explicitly (section 3.4) |
| Editor says "Could not find the Yom CLI" | Open **Output → Yom**; the first logged line names the executable attempted. Then run that path's `--version` in PowerShell | If PATH was fixed after VS Code launched, quit VS Code completely and relaunch (section 3.3). Or set `yom.cliPath` in **user** settings to the full `yom.exe` path |
| `.yom` files show as plain text, no highlighting | Is the Yom extension installed and enabled (Extensions view)? | Alpha 1 included no extension. For a supplied Alpha 2 VSIX, install it manually (section 3.1) and fully restart VS Code. No workspace setting is needed once the extension is present |
| Yom commands refuse to run / say the workspace is untrusted | Is VS Code in Restricted Mode for this folder? | Trust the workspace. Language features work untrusted; CLI commands and check-on-save deliberately do not |
| "relative path" error about `yom.cliPath` | Look at the setting value in **user** settings JSON | Use an absolute path with doubled backslashes, or a bare `yom`. `~` is not expanded. A workspace-level value is ignored by design — move it to user settings |
| `yom check` works but `yom run` / `test` / `build` fail with `E0106` | This split is expected: check does not link, the others do | Install Visual Studio Build Tools with **Desktop development with C++** (x64 MSVC + Windows SDK), or set `YOM_CC` to a compatible `cc`/`cl.exe` path (never raw `link.exe`). Restart the terminal/editor after changing environment variables |
| A diagnostic squiggle looks stale or will not clear | Is the file saved? | Diagnostics come from the file on disk. Save, or run **Yom: Check File** explicitly, and read the Problems panel and **Output → Yom**. Fixing the error and saving again clears it |
| Editor shows a `yom-vscode-cli` "did not return readable JSON" diagnostic | Which executable is logged in **Output → Yom**? Run its `--version` | The setting probably points at the wrong file (not a `yom` executable, or an outdated copy). Point `yom.cliPath` at the installed `yom.exe` |
| Commands refuse untitled/virtual files | Is the buffer a real `.yom` file on disk? | Save the file to disk first; the CLI reads a real path. Four-space indentation and no tabs, like the compiler |
| A command times out | **Output → Yom** logs the cancellation | Raise `yom.timeoutSeconds` in user settings if you legitimately need longer (default 120, allowed 1–3600) |

Recover, do not reinstall blindly: verify the executable by full path,
fix PATH and restart the affected program, check the `yom.cliPath`
override, and only then treat the linker (`E0106`) as the blocker. Your
project folders are separate from the install folder and are untouched by
reinstalling the CLI.

<a id="7-remove-or-reinstall-windows"></a>

## 7. Remove or reinstall (Windows)

Removing the CLI does not delete your projects. To remove the manual
install:

1. Close VS Code and any PowerShell window using this `yom.exe`.
2. Remove the `bin` entry from your persistent user PATH:

   ```powershell
   $bin = Join-Path $env:LOCALAPPDATA 'Programs\Yom\bin'
   $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
   if (-not $userPath) { $userPath = '' }
   $entries = @($userPath -split ';' | Where-Object { $_ -and $_.TrimEnd('\') -ne $bin.TrimEnd('\') })
   [Environment]::SetEnvironmentVariable('Path', ($entries -join ';'), 'User')
   ```

3. If `yom.cliPath` in your user settings points at the removed
   `yom.exe`, delete that entry (or set it to `""`) so the editor does not
   keep trying the missing path.
4. Delete the install folder — in Explorer,
   `%LOCALAPPDATA%\Programs\Yom`, or in PowerShell:
   `Remove-Item -LiteralPath "$env:LOCALAPPDATA\Programs\Yom" -Recurse -Force`.
   Confirm the path is exactly that folder before running this.
5. Restart VS Code and open a new PowerShell. `Get-Command yom` should no
   longer find this copy (it may still find a different install elsewhere
   on PATH — check `Source`).

To remove the editor extension (when installed from a VSIX): open the
Extensions view, find **Yom**, and choose **Uninstall**, then restart VS
Code if prompted. A development-host load simply stops when you no longer
start it that way.

To reinstall or upgrade, repeat sections 1.1–1.3 (and 3.1 for a supplied
VSIX): verify the new archive's checksum, copy its contents over
`%LOCALAPPDATA%\Programs\Yom` with `yom.exe` not running, confirm the
user PATH entry, fully restart VS Code, and re-check with
`yom --version` and `yom check` on a starter project.

<a id="8-linux-x86-64-gnu"></a>

## 8. Linux x86-64 GNU

The Linux archive is `yom-v0.1.0-alpha.1-linux-x86_64.tar.gz` (plus
`SHA256SUMS.txt`) from the same release page. The preview binary is built
on Ubuntu 24.04; use a glibc-compatible x86-64 GNU Linux host.

Verify, then extract into a per-user install folder. `--strip-components=1`
removes the archive's top-level version folder so the executable lands at
`~/.local/opt/yom/bin/yom`:

```bash
sha256sum -c --ignore-missing SHA256SUMS.txt
mkdir -p "$HOME/.local/opt/yom"
tar -xzf yom-v0.1.0-alpha.1-linux-x86_64.tar.gz -C "$HOME/.local/opt/yom" --strip-components=1
"$HOME/.local/opt/yom/bin/yom" --version
```

Put `bin` on PATH for this shell, and persist it for login shells:

```bash
export PATH="$HOME/.local/opt/yom/bin:$PATH"
grep -qxF 'export PATH="$HOME/.local/opt/yom/bin:$PATH"' "$HOME/.profile" \
  || echo 'export PATH="$HOME/.local/opt/yom/bin:$PATH"' >> "$HOME/.profile"
command -v yom
yom --version
```

Notes:

- The `export` line affects only the current shell. The `.profile` entry
  applies to new login shells; a desktop session may need a re-login, or
  use the explicit override below, before a desktop-launched VS Code sees
  the new PATH. Fully restart VS Code after PATH changes, as on Windows.
- Building programs needs a C11 compiler/linker available as `cc` (for
  example GCC or Clang with the system binutils/libc). `yom check` does
  not need it; `yom run`, `yom test`, and `yom build` fail with `E0106`
  (exit 1, no artifact) when it is missing. `YOM_CC` may point to one
  compatible link driver path to override the default `cc` lookup.
- A VSIX, when an Alpha 2 candidate supplies one, installs the same way
  as on Windows: Extensions view → **… → Install from VSIX…**, or
  `code --install-extension <file>.vsix`, verifying the supplied checksum
  first. The explicit override example for this install location is
  `"yom.cliPath": "/home/<you>/.local/opt/yom/bin/yom"` in user settings
  (absolute path, same rules as section 3.4). Restricted Mode and
  check-on-save behaviour are identical.
- First commands mirror Windows, with forward-slash paths:

  ```bash
  cd demo   # after: yom new demo
  yom check src/main.yom
  yom test src/main.yom
  yom run src/main.yom
  yom run "$HOME/.local/opt/yom/examples/hello.yom"
  ```

- Removal: delete the `export PATH=...yom...` line from `~/.profile` if
  you added it, clear any `yom.cliPath` pointing at the removed binary,
  uninstall the extension if present, then remove the install folder with
  `rm -rf "$HOME/.local/opt/yom"` (confirm that is the folder you mean —
  your projects elsewhere are not affected), and restart VS Code and your
  shell. Reinstall by repeating the extract and PATH steps above.

<a id="9-what-the-alpha-1-preview-includes"></a>

## 9. What the Alpha 1 preview includes

- Native compiler for Linux x86-64 GNU and Windows x86-64 MSVC; Cranelift
  `speed` optimization is the default, and safety/contract checks remain
  enabled.
- Static typing, bounded integers, UTF-8 strings, fixed arrays, structs,
  enums, methods, `Option[T]`, `Result[T, E]`, `?`, `match`, `test`,
  ownership/move rules, resources and scoped `with` cleanup.
- Native Design by Contract: `requires`, `ensures`, `old(...)`, structure
  and loop invariants, and Result outcome guards.
- 18 bundled standard-library modules: `std.math`, `std.testing`,
  `std.string`, `std.bytes`, `std.option`, `std.result`, `std.io`,
  `std.convert`, `std.fmt`, `std.decimal`, `std.random`, `std.sort`,
  `std.collections`, `std.path`, `std.time`, `std.log`, `std.csv` and
  `std.json`. See `STDLIB.md` and `stdlib/*.md` in the installed `docs/`
  for exact functions and limits.
- `yom new` project scaffolding with an agent guide. `fmt` and `inspect`
  are recognized but not implemented in this preview (`E0001`, exit 2).
- No editor package was included in Alpha 1 (see the status note at the
  top of this guide).

The archive also carries the installed documentation directory (`docs/`
with `AI_AGENTS.md`, `STDLIB.md`, `LANGUAGE.md`, `CONTRACTS.md`,
`DIAGNOSTICS.md`, `TOOLCHAIN.md`, `RUNTIME.md`, the `stdlib/` module
references and ADRs) and duplicates `AI_AGENTS.md` (as `AGENTS.md` at the
archive root), `GETTING_STARTED.md`, and the release notes at the archive
root. New projects reference the absolute path of that installed `docs/`
directory. For coding agents, read the installed `AGENTS.md` /
`AI_AGENTS.md` and the generated project `AGENTS.md`.

Important preview limitations:

- Programs are single-file and imports resolve only to the bundled
  catalog. There is no project manifest loader, package manager, user
  module graph, general generics/traits, dynamic lists/maps,
  async/concurrency, networking or FFI yet.
- `std.env`, `std.fs` and `std.process` are not available.
- Contract failures and runtime safety traps abort the process with a
  diagnostic; recoverable I/O/parsing failures use `Result[...]` and must
  be handled (`?`, `match`, `discard_result`).

<a id="10-alpha-1-clean-install-evidence"></a>

## 10. Alpha 1 clean-install evidence

For the record: the Alpha 1 release workflow extracted each archive
outside the source checkout, put only the extracted `bin` directory on
`PATH`, and ran `yom new`, `yom check`, `yom test`, `yom run` and
`yom build` on the packaged examples and a generated project. It also
checked scripted stdin (CRLF, EOF, invalid integers, recoverable errors
and overflow) and direct execution of built executables on both native
Linux and Windows runners. The Windows job intentionally started without
`cl.exe`, `INCLUDE` or `LIB` so automatic MSVC discovery was exercised
from a normal PowerShell session. See the release notes
(`RELEASE_NOTES.md` in the archive) and the Alpha 1 release record
(`planning/releases/v0.1.0-alpha.1.md` in the source repository). That
evidence covers the published Alpha 1 CLI archives; it does not by itself
qualify a future editor package, which needs its own installed-product
validation on both hosts.
