# Getting started with Yom

Windows is the reference journey in this guide: ordinary PowerShell, desktop
VS Code, and a per-user installation — no source checkout, no administrator
rights, and no installer. Linux x86-64 GNU steps are in
[section 8](#8-linux-x86-64-gnu).

> **Yom v0.1.0-alpha.3 preview**
>
> Download the compiler archive for your host, the VS Code extension package
> `yom-0.2.0.vsix`, and `SHA256SUMS.txt` from the same release. The compiler
> and extension are separate downloads: the VSIX contains no compiler or
> linker and is not listed in the Marketplace. Verify every checksum before
> installing. Alpha 1 archives remain published separately and include no
> editor extension.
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
9. [What this preview includes](#9-what-this-preview-includes)
10. [Verification and known limits](#10-verification-and-known-limits)

<a id="1-windows-download-verify-and-install-the-cli"></a>

<a id="gs-win-install-cli"></a>
## 1. Windows: download, verify, and install the CLI

<a id="gs-win-download-verify"></a>
### 1.1 Download the Alpha 3 archive and verify it

| File | Purpose |
|---|---|
| `yom-v0.1.0-alpha.3-windows-x86_64.zip` | Windows x86-64 compiler CLI |
| `yom-v0.1.0-alpha.3-linux-x86_64.tar.gz` | Linux x86-64 GNU compiler CLI |
| `yom-0.2.0.vsix` | VS Code extension (installed separately, section 3) |
| `SHA256SUMS.txt` | Checksums for the three downloads |

Download the Windows zip, the VSIX and `SHA256SUMS.txt` from the release page.
Verify each file before using it. In the folder containing the downloads,
run:

```powershell
Get-FileHash .\yom-v0.1.0-alpha.3-windows-x86_64.zip -Algorithm SHA256
Get-FileHash .\yom-0.2.0.vsix -Algorithm SHA256
Select-String -Path .\SHA256SUMS.txt -Pattern 'windows-x86_64.zip$'
Select-String -Path .\SHA256SUMS.txt -Pattern '\.vsix$'
```

Each `Get-FileHash` value must match its line in `SHA256SUMS.txt` exactly
(letter case does not matter). Do not continue if a hash differs.

<a id="gs-win-install-layout"></a>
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
$archive = '.\yom-v0.1.0-alpha.3-windows-x86_64.zip'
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

`Test-Path` should print `True`, and `yom --version` reports `yom 0.1.0` for
this preview. The equivalent manual method in Explorer: extract the zip,
open the extracted version folder, and copy its *contents* (`bin`, `docs`,
`examples`, and so on) into a new `Programs\Yom` folder under your local
AppData directory — not the version folder itself.

<a id="gs-win-path"></a>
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
<a id="gs-win-linker-prereq"></a>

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
<a id="gs-win-vscode"></a>

## 3. Windows: VS Code

<a id="gs-win-vscode-vsix-install"></a>
### 3.1 Install the VS Code extension from the VSIX

The release supplies the extension separately as `yom-0.2.0.vsix`
(extension version `0.2.0`; the compiler archive version is
`0.1.0-alpha.3`). No Marketplace listing is required or assumed. It
supports VS Code 1.85 or newer; this preview is qualified with VS Code
1.151.1. Install it manually:

1. Verify `yom-0.2.0.vsix` against `SHA256SUMS.txt` (section 1.1 before
   extracting the CLI).
2. In desktop VS Code, open the Extensions view (`Ctrl+Shift+X`), choose
   **Views and More Actions…** (the `...` menu at the top of the Extensions
   view), select **Install from VSIX…**, and pick the downloaded file.
   Alternatively, from PowerShell:
   `code --install-extension .\yom-0.2.0.vsix`.
3. Fully restart VS Code (section 3.3) so the new extension and any PATH
   change are loaded cleanly.
4. Open a folder containing a `.yom` file. The language indicator should
   show **Yom**; highlighting, snippets and four-space indentation work
   without any workspace setting or CLI. Diagnostics, live code intelligence
   (completion, hover, go to definition, signature help, formatting) and the
   explicit commands need the installed CLI (sections 1 and 2) and a trusted
   workspace (section 3.2). If a file still shows as plain text, check that
   **Yom** is enabled in the Extensions view and restart VS Code fully.

Contributors working from a source checkout can instead load the extension
folder as a development extension; that route is documented in
`editors/vscode/README.md` in the repository and is not needed to use the
released archive or VSIX.

<a id="gs-win-trust"></a>
### 3.2 Trust the workspace before using Yom commands

The extension supports Restricted Mode for language features only:
highlighting, indentation, and snippets work while a workspace is
untrusted, but every Yom command and check-on-save is refused until the
workspace is trusted. When VS Code offers trust for your project folder,
trust it before running `Yom: Check File`. This is by design: an untrusted
cloned repository must not be able to make your editor run programs.

<a id="gs-win-restart"></a>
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

<a id="gs-win-cli-path-override"></a>
### 3.4 Explicit override: `yom.cliPath` (optional)

By default the extension looks for `yom` on the editor's `PATH`. If that
lookup fails on Windows and no override is set, the 0.2.0 extension also
checks `%LOCALAPPDATA%\Programs\Yom\bin\yom.exe` (helpful when VS Code
was already open during installation). An explicit `yom.cliPath` takes
priority, so clear an invalid override to restore automatic discovery.
If you keep several installs, PATH is inconvenient, or the editor still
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
- If an explicit absolute override is missing or invalid, the command
  reports that value and does not silently fall back to the standard
  Windows install. Fix it, or remove it / set it to `""` to return to
  automatic discovery.

To confirm which executable the editor used, run any `Yom:` command with
a `.yom` file open and look at the **Output → Yom** channel: the log
shows the executable and arguments that were run.

<a id="4-first-project-and-first-edit"></a>
<a id="gs-first-project"></a>

## 4. First project and first edit

Create a starter project and work through the basic commands. From any
folder in PowerShell:

```powershell
yom new demo
cd demo
yom check src\main.yom
yom test src\main.yom
yom run src\main.yom
yom fmt src\main.yom
yom fmt --check src\main.yom
```

Expected results: `yom new` creates `demo/` containing `src/main.yom`, a
project `README.md`, and an `AGENTS.md` guide for coding agents; it
refuses to overwrite an existing path (`E0105`). `yom check` succeeds
silently for the starter. `yom test` runs the starter's declared
"addition" test and passes. `yom run` prints
`Hello from Yom! 5` (the starter adds 2 + 3 and prints the result).
`yom fmt` formats the file in place (for example, `add(2,3)` becomes
`add(2, 3)`), and `yom fmt --check` reports whether formatting is needed
without writing.

### Split a program across local files

Single-file projects need no manifest. To import another Yom project, create
`yom.toml` at the project root:

```toml
schema_version = 1

[package]
name = "calculator"
version = "0.1.0"
entry = "src/main.yom"

[dependencies]
arithmetic = { path = "../arithmetic" }
```

The `../arithmetic` folder is a Yom project with its own `yom.toml`,
`name = "arithmetic"`, and an `entry` such as `src/lib.yom`. Its `pub fn add`
functions are then available as `arithmetic.add(...)` from `import arithmetic`.
Paths resolve from the manifest that declares them (relative or absolute), and
missing/private modules, cycles and undeclared dependencies are reported as
`E2024` rather than falling back to the current directory. `import std.NAME`
continues to load bundled standard-library modules.

You can also run the packaged examples from your install folder:

```powershell
yom run "$env:LOCALAPPDATA\Programs\Yom\examples\hello.yom"
yom test "$env:LOCALAPPDATA\Programs\Yom\examples\hello.yom"
```

`hello.yom` prints `Yom` three times when run, and its `test "addition"`
passes under `yom test`.

<a id="gs-first-edit-recovery"></a>
### Open it in VS Code and fix a deliberate error

1. Open the `demo` folder in VS Code (`code .` from the project folder if
   the `code` command is available, otherwise **File → Open Folder…**)
   and open `src\main.yom`.
2. Save the file once. With the extension installed and the workspace
   trusted, the language server updates the Problems panel from the buffer
   as you type, and check-on-save (on by default) remains a fallback. Saving
   never runs, builds, or tests your program, and the Problems panel stays
   empty for the valid starter.
3. In `fn main():`, append a space and `@` to the end of the
   `print("Hello from Yom! " + ...)` line. You do not need to save: the
   Problems panel should underline the `@` with a compiler diagnostic. That
   squiggle is the checker pointing at the exact mistake.
4. Delete the `@`, and the diagnostic clears without saving. Try typing
   `ad` where `add` is used to see completion, hover over `add` for its
   signature, place the cursor inside `add(2, ` for parameter help, and run
   **Format Document** (or `yom fmt src\main.yom` in a terminal) to format
   the file. Now run the program explicitly — Command Palette → **Yom: Run
   File**, or `yom run src\main.yom` in a terminal — and confirm it prints
   `Hello from Yom! 5`.

Notes for this exercise: explicit editor commands save the file first and
need a real file on disk (untitled buffers are refused for commands, though
live diagnostics and language queries work on them). With `yom lsp`
available, diagnostics follow unsaved buffer text and stale replies are
discarded; if the language server is unavailable, automatic check-on-save
still skips dirty buffers rather than mapping disk diagnostics onto unsaved
text. The server never saves the file or executes your program to answer a
query.

<a id="5-commands-at-a-glance"></a>
<a id="gs-commands"></a>

## 5. Commands at a glance

Editor commands (Command Palette, with a saved `.yom` file active) and
their CLI equivalents:

| Editor command | CLI equivalent | Needs a linker? | Result |
|---|---|---|---|
| `Yom: Check File` | `yom check <file>` | No | Diagnostics in the Problems panel; a clean check clears old ones |
| `Yom: Run File` | `yom run <file>` | Yes | Program output streamed to the `Yom` output channel |
| `Yom: Build File` | `yom build -o <output> <file>` | Yes | Executable under `target/yom-vscode/<stem>-<hash>` in the workspace (or file) folder (`.exe` on Windows) |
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
- `yom fmt <file>` formats one file in place and `yom fmt --check <file>`
  reports differences without writing. `yom lsp` runs the language server
  over stdio for the VS Code extension. `yom inspect` is recognized but not
  implemented in this preview (`E0001`, exit 2).
- Exit codes: `0` success, `1` user compilation/test or toolchain-setup
  error, `2` CLI usage error, `3` internal failure (plus the program's own
  exit status for `yom run`). `yom <command> --help` prints options.

<a id="6-troubleshooting-and-recovery"></a>
<a id="gs-troubleshooting"></a>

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
| Editor says "Could not find the Yom CLI" | Open **Output → Yom**; the log names the executable attempted. Run that path's `--version` in PowerShell | If PATH was fixed after VS Code launched, quit VS Code completely and relaunch (section 3.3). Without an override, the 0.2.0 extension on Windows also tries `%LOCALAPPDATA%\Programs\Yom\bin\yom.exe`. Or set `yom.cliPath` in **user** settings to the full `yom.exe` path |
| `.yom` files show as plain text, no highlighting | Is the Yom extension installed and enabled (Extensions view)? | Install the supplied `yom-0.2.0.vsix` manually (section 3.1) and fully restart VS Code. No workspace setting is needed once the extension is present |
| Yom commands refuse to run / say the workspace is untrusted | Is VS Code in Restricted Mode for this folder? | Trust the workspace. Language features work untrusted; CLI commands and check-on-save deliberately do not |
| A `yom.cliPath` override is rejected, or the editor does not fall back | Look at the exact value in **user** settings JSON | Use an absolute path with doubled backslashes, or a bare `yom`; `~` is not expanded. Workspace/folder values are ignored by design. An invalid explicit override is reported and never silently replaced by the standard Windows install — fix it or remove it to restore automatic discovery |
| Saving fails, is cancelled or the file is read-only | Is there a save dialog/error or a lock on disk? | Explicit commands save first and stop without running the CLI if saving fails. Make the file writable, resolve the save prompt and save again. Untitled buffers must be saved as `.yom` files first |
| `yom check` works but `yom run` / `test` / `build` fail with `E0106` | This split is expected: check does not link, the others do | Install Visual Studio Build Tools with **Desktop development with C++** (x64 MSVC + Windows SDK), or set `YOM_CC` to a compatible `cc`/`cl.exe` path (never raw `link.exe`). Restart the terminal/editor after changing environment variables |
| A diagnostic squiggle looks stale or will not clear | Is the buffer trusted and is `yom lsp` available? | With live diagnostics, edit the buffer or close and reopen the document; stale replies are discarded. Check **Output → Yom**. If the language server is unavailable, save and run **Yom: Check File** explicitly to refresh disk diagnostics |
| Editor shows a `yom-vscode-cli` "did not return readable JSON" diagnostic | Which executable is logged in **Output → Yom**? Run its `--version` | The setting probably points at the wrong file (not a `yom` executable, or an outdated copy). Point `yom.cliPath` at the installed `yom.exe` |
| Commands refuse untitled/virtual files | Is the buffer a real `.yom` file on disk? | Save the file to disk first; the CLI reads a real path. Four-space indentation and no tabs, like the compiler |
| A command times out | **Output → Yom** logs the cancellation; a timed-out check keeps the previous diagnostics | Raise `yom.timeoutSeconds` in user settings if you legitimately need longer (default 120, allowed 1–3600). On Windows only the direct CLI process is terminated on timeout, so a program it spawned may survive; on Linux the process group is terminated |

Recover, do not reinstall blindly: verify the executable by full path,
fix PATH and restart the affected program, check the `yom.cliPath`
override, and only then treat the linker (`E0106`) as the blocker. Your
project folders are separate from the install folder and are untouched by
reinstalling the CLI.

<a id="7-remove-or-reinstall-windows"></a>
<a id="gs-remove-reinstall"></a>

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

To remove the editor extension installed from a VSIX: open the Extensions
view, find **Yom**, choose **Uninstall**, and restart VS Code if prompted.
A development-host load simply stops when you no longer start it that way.

To reinstall or upgrade, repeat sections 1.1–1.3 and install the VSIX
again (section 3.1): verify the new files' checksums, copy the archive
contents over `%LOCALAPPDATA%\Programs\Yom` with `yom.exe` not running,
confirm the user PATH entry, fully restart VS Code, and re-check with
`yom --version`, `yom check` on a starter project and **Yom: Check File**
in the editor.

<a id="8-linux-x86-64-gnu"></a>
<a id="gs-linux-install"></a>

## 8. Linux x86-64 GNU

The Linux archive is `yom-v0.1.0-alpha.3-linux-x86_64.tar.gz` (along with
`yom-0.2.0.vsix` and `SHA256SUMS.txt`). The preview binary is built on
Ubuntu 24.04; use a glibc-compatible x86-64 GNU Linux host.

Verify, then extract into a per-user install folder. `--strip-components=1`
removes the archive's top-level version folder so the executable lands at
`~/.local/opt/yom/bin/yom`. From the folder containing the downloads:

```bash
sha256sum -c --ignore-missing SHA256SUMS.txt
mkdir -p "$HOME/.local/opt/yom"
tar -xzf yom-v0.1.0-alpha.3-linux-x86_64.tar.gz -C "$HOME/.local/opt/yom" --strip-components=1
"$HOME/.local/opt/yom/bin/yom" --version
```

`--version` reports `yom 0.1.0` for this preview. Verify the VSIX's
checksum from the same `SHA256SUMS.txt` before installing it.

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
- The supplied `yom-0.2.0.vsix` installs the same way as on Windows:
  Extensions view → **… → Install from VSIX…**, or
  `code --install-extension yom-0.2.0.vsix`, after verifying its checksum.
  Fully restart VS Code after installing it or changing PATH. The explicit
  override example for this install location is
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

- Removal: uninstall the extension in the Extensions view (or
  `code --uninstall-extension yom-language.yom`), delete the
  `export PATH=...yom...` line from `~/.profile` if you added it, clear any
  `yom.cliPath` pointing at the removed binary, then remove the install
  folder with `rm -rf "$HOME/.local/opt/yom"` (confirm that is the folder
  you mean — your projects elsewhere are not affected), and restart VS
  Code and your shell. Reinstall by repeating the extract, PATH and VSIX
  steps above.

<a id="9-what-this-preview-includes"></a>
<a id="gs-whats-included"></a>

## 9. What this preview includes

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
- `yom new` project scaffolding with an agent guide, `yom fmt` single-file
  formatting (with `--check`), and `yom lsp` over stdio. `inspect` is
  recognized but not implemented in this preview (`E0001`, exit 2).
- A VS Code extension supplied separately as `yom-0.2.0.vsix` (not
  included in the compiler archive): syntax highlighting for the supported
  language, four-space indentation, bracket and comment editing, snippets,
  live diagnostics on unsaved buffers, completion, hover, go to definition,
  signature help, document formatting, and explicit **Check**, **Run**,
  **Build** and **Test** commands. The extension speaks LSP to the separate
  installed `yom` CLI; there is no bundled compiler or server, debugger, or
  Marketplace listing in this preview.

The archive also carries the installed documentation directory (`docs/`
with `AI_AGENTS.md`, `STDLIB.md`, `LANGUAGE.md`, `CONTRACTS.md`,
`DIAGNOSTICS.md`, `TOOLCHAIN.md`, `RUNTIME.md`, the `stdlib/` module
references and ADRs). Its root carries `README.md`, `AGENTS.md` (a copy of
`docs/AI_AGENTS.md`), `GETTING_STARTED.md` and `RELEASE_NOTES.md`. New
projects reference the absolute path of that installed `docs/` directory.
For coding agents, read the installed `AGENTS.md` / `AI_AGENTS.md` and the
generated project `AGENTS.md`.

Important preview limitations:

- Single-file programs need no manifest; project-local imports use `yom.toml`
  `[dependencies]` path entries as described in section 4. There is no
  general package manager, registry or Git dependency resolver yet, and
  editor/LSP queries remain single-file (local imports are resolved by the
  CLI commands). General generics/traits, dynamic lists/maps,
  async/concurrency, networking and FFI are also not included.
- Code intelligence is single-file and recomputed per request.
  Qualified bundled-import member completion, field hover, incremental
  analysis, automated fixes, references/rename and `yom inspect` are not
  included.
- Alpha 4 development builds add [command-line arguments and environment lookup](stdlib/env.md),
  bounded UTF-8 text files through [std.fs](stdlib/fs.md), and owned JSON
  values through [std.json](stdlib/json.md). Try
  `yom run examples/restock/main.yom -- 12 "Green tea" 5` from the repository
  root, then `--set-target 12` to persist JSON configuration. Alpha 3 lacks
  these modules. See [std.process](stdlib/process.md) for running an
  executable with explicit arguments in Alpha 4 development builds.
- Contract failures and runtime safety traps abort the process with a
  diagnostic; recoverable I/O/parsing failures use `Result[...]` and must
  be handled (`?`, `match`, `discard_result`).
- Editor-run programs see end-of-file on stdin; use `yom run` in a
  terminal for interactive input. Editor commands run only on saved `.yom`
  files inside a trusted workspace; live diagnostics and language queries
  work on unsaved buffers in a trusted workspace and never save or run code.
- On Windows, a timed-out command terminates only the direct CLI process;
  a program it spawned may survive. On Linux the CLI process group is
  terminated.

<a id="10-verification-and-known-limits"></a>
<a id="gs-verification"></a>

## 10. Verification and known limits

Alpha 1 clean-install evidence covered its CLI archives: each archive was
extracted outside the source checkout, put on `PATH`, and checked with
`yom new`, `check`, `test`, `run` and `build`, scripted stdin cases and
direct execution of built executables on native Linux and Windows. The
Windows job started without `cl.exe`, `INCLUDE` or `LIB` to exercise
automatic MSVC discovery. That evidence did not cover an editor package.

Before publication, the Alpha 3 candidate must pass installed-product
qualification on native Windows x86-64 and Linux x86-64. That matrix
installs the checked CLI archives and the same VSIX into fresh profiles
outside the source checkout and exercises recognition, highlighting in
light and dark themes, snippets, indentation, diagnostics and correction,
all four commands, MSVC/cc build and direct executable launch, discovery and
override precedence, Restricted Mode, failed saves, missing CLI/linker
tools, uninstall and reinstall. Candidate identities, checksums, run links
and results are recorded in the release record; this guide does not itself
establish that a particular download has passed those checks.
