# Provisional Yom VSIX packaging (DX.04 early scope)

This directory contains a dependency-free Python packager that builds
one portable, sideloadable VS Code extension package (`.vsix`) from the
P3.24 extension tree in `editors/vscode/`, plus its tests.

**Status: provisional personal preview only.** Nothing here publishes
to the Marketplace, creates a GitHub Release, or decides publisher
identity or licensing. Those remain separate owner decisions (see
DX.04 `out_of_scope`); the packager copies `name`, `publisher` and
`version` from the existing `editors/vscode/package.json` and invents
no license, icon, or publisher rights. Final packaging still waits for
DX.02/DX.03 acceptance and the DX.06 copy freeze under
`planning/phase-04/parallel.md`; rebuilding at a newly pinned candidate
SHA is the expected path from provisional to final.

## Why a stdlib Python packager (not vsce/npm)

- No network, npm registry, or extra tool version to pin, install, or
  audit. Python 3.11+ standard library only; the GitHub workflow pins
  Python 3.11.
- Byte-reproducible output: zip entries are stored uncompressed,
  sorted by name, with a fixed 1980-01-01 timestamp and pinned zip
  metadata, so the artifact bytes do not depend on zlib versions,
  filesystem ordering, or host timestamps. The payload is tens of KB,
  so storing costs little.
- Fail-closed behaviour is explicit in one auditable place: manifest
  mismatches, missing inputs, unexpected dependencies, excluded
  tooling, and checksum/contents disagreements all abort packaging or
  verification instead of producing a plausible-looking artifact.

The layout it writes is the standard VSIX OPC layout VS Code accepts
for `code --install-extension <file>.vsix`:

```text
[Content_Types].xml
extension.vsixmanifest
extension/package.json
extension/README.md
extension/language-configuration.json
extension/syntaxes/yom.tmLanguage.json
extension/snippets/yom.json
extension/src/extension.js
extension/src/lib.js
extension/src/lsp.js
```

`extension.vsixmanifest` is generated from `package.json` (identity,
display name, description, categories/tags, the
`Microsoft.VisualStudio.Code.Engine` property from `engines.vscode`,
an `InstallationTarget` of `[<minimum engines version>, )`, and assets
for the manifest, README details, and — only when such files are
actually present in the extension tree — a license file or PNG icon).
No `GalleryFlags`, license element, icon, or signature is fabricated.

## What gets packaged (allowlist)

Payload selection is by allowlist, not by copying the folder:

- `package.json` and `README.md` (both required);
- the `main` entry point (and `browser` entry point if ever declared);
- every file referenced from `contributes` via `path`/`configuration`
  values (language configuration, grammar, snippets, future themes or
  walkthrough files referenced that way);
- `src/**/*.js` runtime sources;
- `LICENSE.md`/`LICENSE.txt`/`LICENSE` or a PNG `icon` only when
  present in the extension tree / declared in `package.json`.

Test tooling and local settings are excluded twice over: they are not
reachable from the allowlist above, and packaging or verifying any
path under `tests/`, `.vscode/`, or `node_modules/`, or any
`.py`/`.sh`/`.map`/`.vsix` file, `package-lock.json`, or
`.vscodeignore` itself, fails closed. `editors/vscode/.vscodeignore`
mirrors these exclusions for vsce-compatible tooling; the packager
does not depend on it.

Runtime JavaScript is scanned for static `require(...)` calls:
relative requires must resolve inside the package, only `vscode` and
Node.js builtins may be required otherwise, and `package.json` must
declare no `dependencies`/`devDependencies`. This keeps the P3.24
dependency-free contract enforceable at packaging time — including
the DX.10 LSP client (`src/lsp.js`), which speaks stdio JSON-RPC to
the installed `yom lsp` server using Node builtins only and ships
inside the VSIX like every other `src/**/*.js` runtime file. Dynamic
(non-literal) requires are not visible to this scan; the extension's
own static smoke checks remain the deeper source-level gate.

## Closed manifest contract

Packaging and verification both require, from `package.json`:
valid lowercase `name`/`publisher` ids, a VSIX-shaped `version`,
non-empty `description`, `engines.vscode` with a derivable minimum
version, language `yom` bound to `.yom`, a `source.yom` grammar, the
four stable commands (`yom.check/run/build/test`), the `yom.cliPath`
setting, `onLanguage:yom` activation, and explicit Restricted Mode
support. The verify step additionally requires the packaged
`extension.vsixmanifest` identity, display name, description,
categories/tags, engine property, installation target, and asset set
to match `package.json` and the actual zip entries exactly, every
entry to carry the reproducible stored-zip metadata, and
`[Content_Types].xml` coverage to match the packaged extensions
exactly. Any disagreement is a hard failure.

## Compatibility recorded in the contents manifest

The VSIX does not bundle the `yom` CLI (the compiler ships separately,
as in Alpha 1). Each build writes `<name>-<version>.contents.json`
next to the VSIX recording, among other fields:

- `source_sha` — the exact commit the package was built from
  (required unless `--allow-unrecorded-source` is passed for a local
  preview; such artifacts are marked `source_sha: null` and must not
  be handed to DX.05 as candidate evidence);
- `extension.engines.vscode` — the declared editor range;
- `cli.workspace_version` — from the root `Cargo.toml` when present;
- `cli.diagnostic_schema_version` — the single `SCHEMA_VERSION` value
  found in packaged sources (schema v1 for P3.24), or `null` with a
  warning when none is found;
- `listing` — display name, description, categories, and tags copied
  from `package.json`: the provisional draft listing. Publisher
  identity confirmation, licensing, icon, screenshots, and pricing
  decisions are deliberately absent, not invented;
- `vsix.sha256`/`size` and a per-entry `files` inventory with SHA-256
  and size for every zip entry.

`SHA256SUMS.txt` holds the single line
`<sha256>  <name>-<version>.vsix` (the repository's existing checksum
convention), verified with `sha256sum -c` or the packager's `verify`
subcommand.

## Usage

Run `verify --contents` from the matching checkout root, or pass
`--repo <checkout>` to select it. Verification reconstructs the full sidecar
from the archive and the checkout's `Cargo.toml`. Pass `--source-sha` to
compare the recorded revision with an independently known commit.

Build (the exact source SHA is recorded; `--expected-version`, when
given, must match `package.json` or the build fails):

```bash
python3 -B scripts/release/vsix/package_vsix.py build \
  --repo . \
  --output-dir dist/vsix \
  --source-sha "$(git rev-parse HEAD)"
```

PowerShell equivalent for the SHA argument:
`--source-sha "$(git rev-parse HEAD)"` works unchanged.

Verify a produced artifact fail-closed (checksum, contents manifest,
exact SHA, version and publisher all cross-checked):

```bash
python3 -B scripts/release/vsix/package_vsix.py verify \
  --vsix dist/vsix/yom-0.2.0.vsix \
  --contents dist/vsix/yom-0.2.0.contents.json \
  --checksum dist/vsix/SHA256SUMS.txt \
  --source-sha "$(git rev-parse HEAD)" \
  --expected-version 0.2.0 \
  --expected-publisher yom-language
```

Personal-preview install (after verifying the checksum; the CLI must
be installed separately and found via `PATH` or the user setting
`yom.cliPath`, exactly as in `editors/vscode/README.md`):

```text
code --install-extension dist/vsix/yom-0.2.0.vsix
```

Structural verification here is necessary but not sufficient evidence
of installability: DX.05 owns the isolated fresh-profile VS Code
installations on Linux and Windows for the accepted candidate.

## GitHub Actions

`.github/workflows/package-vsix.yml` is a lightweight,
contents-read-only job (Python only; no Rust build, no publish step):

- triggers on pull requests scoped to packaging inputs
  (`editors/vscode/package.json`, `.vscodeignore`, `README.md`,
  language configuration, `src/**`, `syntaxes/**`, `snippets/**`,
  `scripts/release/vsix/**`, and the workflow itself) and on manual
  `workflow_dispatch` (optional expected-version input; empty derives
  the version from `package.json`, a mismatching input fails closed);
- verifies the checkout is clean and at the exact expected SHA;
- runs the packager unit tests;
- builds the VSIX twice and requires byte-identical outputs;
- verifies the artifact with its checksum, contents manifest, exact
  SHA, version, and publisher, and uploads
  `yom-vsix-provisional-<attempt>` (VSIX, `SHA256SUMS.txt`, contents
  manifest; 30-day retention) for personal preview / DX.05 handoff.

## Tests

```bash
python3 -B scripts/release/vsix/test_package_vsix.py
python3 -B -m unittest discover -s scripts/release/vsix -v
```

Fixtures cover: clean reproducible build with the exact P3.24 runtime
asset set and test-tooling exclusion; missing grammar; missing entry
point; missing README; mismatched expected version; missing/invalid
source SHA (and the explicit unrecorded-preview opt-out); declared
dependencies; an unpackaged relative `require`; a tampered VSIX
(rewritten packaged `package.json` version) rejected both structurally
and against checksum/contents; a tampered checksum; and a full
build+verify of the real `editors/vscode/` tree. These tests prove
packaging/verification behaviour only — not VS Code installation,
rendered colours, or CLI behaviour.

## Lead verification commands

GitHub Actions is the authoritative packaging check (exact-SHA clean
checkout, twice-built reproducibility, artifact). For a builder-side
Linux check without Actions, the editor profile provides Python 3:

```bash
rbuild --profile editor python3 scripts/release/vsix/test_package_vsix.py
rbuild --profile editor python3 scripts/release/vsix/package_vsix.py build \
  --repo . --output-dir dist/vsix --source-sha <exact-commit-sha>
rbuild --profile editor python3 scripts/release/vsix/package_vsix.py verify \
  --vsix dist/vsix/yom-0.2.0.vsix \
  --contents dist/vsix/yom-0.2.0.contents.json \
  --checksum dist/vsix/SHA256SUMS.txt \
  --source-sha <exact-commit-sha> --expected-version 0.2.0 \
  --expected-publisher yom-language
```

Existing editor gates are unaffected except that `.vscodeignore`
gained packaging-hygiene exclusions; re-running
`rbuild --profile editor python3 editors/vscode/tests/static_smoke.py`
confirms the edited ignore file still satisfies the P3.24 static
checks. Retrieve builder-side outputs with `rbuild --download <path>`
if the produced files themselves are needed locally.

## Open decisions (not made here)

- Final Alpha 2 version number, publisher identity, license, icon,
  Marketplace listing copy, and any publication step: owner/Lead
  decisions, gated on DX.06 copy freeze. `package.json` is
  intentionally unchanged in this provisional scope because the P3.24
  manifest already declares id/publisher/version/engines; a version
  bump would be a deliberate candidate change, after which
  `--expected-version` values and this document's examples update
  together.
- New runtime assets added by DX.02/DX.03 must be reachable from
  `package.json` contributions, the entry-point `require` graph, or
  `src/**/*.js`; otherwise the DX.04 owner extends the allowlist in
  `collect_payload` with the integration review.
- If packaged assets ever grow large enough that stored (uncompressed)
  entries matter, compression can be revisited only with a fresh
  reproducibility proof across the pinned Python/zlib toolchain.
