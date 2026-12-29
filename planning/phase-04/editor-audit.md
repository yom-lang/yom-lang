# DX.01 — opening a Yom file after installing Alpha 1

**Windows and Linux observations collected.** The first failure is distribution: installing the
compiler does not register `.yom` with VS Code. A second failure remains
possible even with the extension: a running editor can inherit an older PATH.
Neither needs new compiler syntax or a language server.

## Reference installation and evidence

- Windows first: ordinary PowerShell and VS Code, no checkout in the user's
  project. On the reference workstation, `code.cmd` and
  `%LOCALAPPDATA%\Programs\Yom\bin\yom.exe` were present. The saved user PATH
  contained the `bin` directory but `Get-Command yom` in the current process
  found nothing. No Yom-named extension folder was present in the default
  profile. This is inventory, not an editor test or proof of the cause.
- [Published Alpha 1](https://github.com/yom-lang/yom-lang/releases/tag/v0.1.0-alpha.1)
  at `bc665c8c90095f0c3fe1c928721c039fe1f931de`: `gh release view` returned
  `SHA256SUMS.txt`, the Linux archive and the Windows ZIP
  (`c88524c4c3cf4bf8efc0bdd0f5de121d72aaaa0ce4830db3bf994d6f775d16b0`).
  No VSIX. [Packaging](../../scripts/release/package.py) copies docs, examples,
  the CLI, runtime and library, not the extension.
- At kickoff `c787232`, `git diff --stat bc665c8..c787232 -- editors/vscode
  crates stdlib examples docs/GRAMMAR.md docs/LANGUAGE.md` was empty.
  [P3.24](../phase-03/P3.24.json) validated a development host on Linux only.
  It did not validate installed packages, theme rendering or Windows.
- Linux `rbuild --profile editor` at `c787232`, job `20261229T025723Z-ca8ff014d5aa`:
  passed on VS Code 1.151.1 and Node 26.7.0. Both completion markers were
  present. All seven Core examples opened, Check/Run/Build/Test worked,
  three snippets inserted, and negative diagnostics passed. The host
  auto-trusted the temporary folder; trust refusal was unit-tested only.
- Linux installed preview `yom-language.yom@0.1.0`, SHA-256
  `d16ed55a7ba12d8103976c9b96676b1e5ad6c1656103d45dc6780b047a9b2e71`,
  passed `editor_test_runner.js` in a fresh profile with a neutral test
  extension and the remote debug CLI (`20261229T031827Z-9e9d831fb897`).
  This covered commands, snippets, indentation and diagnostic recovery,
  not visible colors or a clean install of the packaged CLI.

### Windows reproduction

[Windows audit run 52439648883, job 162219243921](https://github.com/yom-lang/yom-lang/actions/runs/52439648883/job/162219243921)
at `5dae7e0e1edb45383b884d7cec13804414ec6b9d`, `windows-2025` image
`win25-vs2026` / `20261213.340.1`. The ZIP matched the release digest above.
All four in-host `facts.vscodeVersion` values were `1.151.1`; the separate
`Code.exe --version` probe timed out and left the outer version null.
The installed compiler ran `hello.yom` directly without `cl.exe` on PATH
or `INCLUDE`/`LIB` set. The editor used no explicit CLI override.

| Fresh profile | Inherited Yom bin | Observed |
|---|---|---|
| No Yom extension | Absent | `plaintext`, no Yom commands |
| No Yom extension | Present | `plaintext`, no Yom commands |
| Development extension | Absent | `yom`, Check cancelled despite updated user PATH |
| Development extension | Present | `yom`, clean Check; Unicode `E1001` at zero-based line 1 UTF-16 `[17,18)`; Run printed `Yom` three times |

Restarting the editor helps discovery but cannot add language support.
The two gaps are reproducible independently. Windows VSIX installation and
rendered colors remain DX.05 work; the audit did not establish either.

## Source findings and regression cases

Each row gives an observable expectation for the owner of the correction.
Paths below are relative to [the extension](../../editors/vscode/).

| Priority / owner | Current behavior and source | Reproduction and required outcome |
|---|---|---|
| Blocker · DX.04–06 | `package.json` contributes `yom` and `source.yom`; the old README setup requires a source build and `--extensionDevelopmentPath`. | Put the CLI archive and VSIX outside the repository. In a fresh profile open `examples/hello.yom` before and after VSIX installation. After install the status bar must show Yom, with distinct keyword, string and comment colors in light and dark themes, even without a CLI. Repeat after uninstall/reinstall. |
| Blocker · DX.03 | `src/lib.js:290–326` honors user settings, rejects untrusted workspaces, otherwise defaults to bare `yom`. There is no per-user Windows fallback. | Launch with the Yom `bin` entry absent from inherited PATH but the executable in the per-user location. Check must find it. Repeat with refreshed PATH, valid override, invalid override and missing CLI. An explicit invalid override should report its path and a working settings action, not silently run another executable. |
| Blocker · DX.03 | `src/extension.js:394–409,492–503` saves before resolving trust and ignores the boolean from `document.save()`. A cancelled save can leave an older program on disk. | Change `print(1)` to `print(2)`. Denied trust must cause neither save nor launch. Cancel or fail a trusted save: none of Check/Run/Build/Test may act on the old file. A later successful save must only check. Keep untitled and virtual document refusal. |
| High · DX.02 | `syntaxes/yom.tmLanguage.json:15–43,84–107` and `language-configuration.json:23–26` omit enum, match, case, scoped resources and `?`. | Tokenize `fixtures/phase-3/match/valid.yom`, `fixtures/phase-3/cleanup-edges/nested.yom` and `examples/interactive/calculator.yom`. Check headers, nested case bodies, `io.read_line()?`, indentation and comment tails. Treat `with()` and `let resource = 1` as ordinary identifiers. |
| High · DX.02 | Imports, uppercase types, brackets and contract words have general scopes, not compiler resolution. The snippet list predates the full grammar. `package.json` lacks Yom indentation defaults. | Cover `fixtures/phase-3/library/data.yom`, `Option[int]`, `Result[int, InputError]`, `ensures Result.Ok: result == result` as a **token-only** selector example, and ordinary `Result.Ok(1)`. Do not indent a selector as a suite. Verify strings/comments containing keywords, unsupported `for`, four spaces under non-default editor settings, `else if` dedent, bracket/comment commands and actual completed snippet expansions checked by the CLI. |
| High · DX.03 | `src/lib.js:213–229` converts all backslashes to slashes and folds case only on drive paths. `src/extension.js:569–580` clears diagnostics on any tab close. | Verify drive paths, UNC, POSIX literal backslashes and paths containing spaces. Add ` @` after `print("é😀")` in a function body: `E1001` should select only `@` on LF and CRLF. Closing one of two views must preserve the other view's error; fixing it or closing the last view must clear it. Reject stale checks after dirty edits, trust changes and reordered responses. |
| High · DX.03 | `src/extension.js:454–469` uses one UTF-8 decoder for both output streams. | Split a multibyte stdout scalar across two chunks with stderr in between. Preserve both streams and complete scalars. Exercise invalid check JSON followed by valid output, missing linker `E0106`, and ignored workspace settings with a bounded notification count. |

## Installed walkthrough and remaining P3.24 items

1. DX.05 tests clean Windows and Linux profiles separately. Use a project
   directory containing spaces. Run `yom new demo`, open `src/main.yom`, edit,
   save, check Problems, correct the error, then explicitly Run. Verify
   `examples/hello.yom` prints `Yom` three times and Test passes `addition`.
   Build two same-stem files in separate directories and verify distinct
   output paths and the Windows `.exe` suffix.
2. Open all seven [Core programs](../../examples/core/README.md): calculator,
   bank account, student grades, inventory tracker, shopping cart, sorting
   and searching, loan repayment. Check language selection and indentation,
   then compare command results with the documented outputs. DX.07 measures
   effort and recovery separately from automated smoke results.
3. DX.04 rejects missing entry points, grammar or snippets. DX.05 verifies
   clean profile creation and teardown on success and failure. Document
   `YOM_CODE_BIN` and `YOM_CODE_APP_DIR` for development hosts only; ordinary
   users should need neither. DX.06 shows the user setting, not a workspace
   setting, and explains restarting an editor after a PATH change.
4. `src/extension.js:130–174` ignores stdin and cannot promise Windows
   descendant termination. DX.06 should direct interactive examples to the
   terminal. DX.03 should verify the timeout response and document its
   limits. Defer an interactive terminal and process-tree redesign to a
   separate scoped decision. Do not advertise debugger, formatter, semantic
   completion or unsaved-buffer diagnostics as part of this package.

**Readability:** before, a new user must understand a development host and a
compiler path just to recognize source. After, opening the file should be
enough; the only additional decision is whether to trust the project for
CLI use. No ownership, contract or error-handling rule changes.
