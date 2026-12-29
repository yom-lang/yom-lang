# Project editor support: trusted snapshots and overlays (DX.09/10)

Status: independent code review accepted through `f8273b8197b975c8a4b2f32c26f100c88bf63b27`.
`editor::analyze_workspace` captures
the selected graph, registers source snapshots and applies open buffers.
Multiple URIs competing for the same selected file force buffer-only
analysis because their document versions are incomparable. The synchronous
server rebuilds from immutable inputs for each query. The VS Code client
checks the global `yomGeneration` before accepting diagnostics or replies
and revokes the old connection before awaiting shutdown on folder changes.
The read-only canonicalize-then-open race described below remains.

## What exists now

| Piece | Rule |
|---|---|
| `ProjectSnapshots::register(source_id, canonical_path, disk_text)` | Selects one already-authorized source. Duplicate id or duplicate path is rejected without mutation. Identity is `PathBuf` equality of loader-supplied canonical paths: no string conversion (spaces, `雪`, emoji survive), no guessing spellings. |
| `set_overlay(path, text, version)` | Substitutes unsaved text **only** for a registered path. Unselected paths are `UnselectedPath`, never a way to select a source. Versions must strictly advance an open overlay (`StaleOverlayVersion`), so replayed/out-of-order edits keep current text. Text stored verbatim — no newline normalization. |
| `close_overlay(path)` | Falls back to registered disk text; closing when nothing is open is `OverlayNotOpen`. |
| `revoke(path)` / `revoke_all()` | Drops registration and overlay. Outstanding tokens go stale; later overlays are `UnselectedPath`. |
| `snapshot` / `snapshot_for_source` / `materializations` | Each `SourceId` stays paired with its own path and effective text. `materializations` preserves registration order for building one fresh `SourceMap` per analysis (`SourceId`s are map-local; pairing is per-build). |
| `begin_query` / `is_current` | Every successful mutation bumps one project generation. A token stamped before a **dependency** overlay changed is stale even when the queried document's own version never moved. Publishers must check `is_current` before sending a reply. |
| UTF-16 mapping | LF, CR and CRLF terminate lines. CRLF is indivisible. Use each target's own text, floor scalar-interior offsets and reject surrogate splits and out-of-range positions. |

Fixtures in the module tests cover: sibling paths with spaces and emoji,
overlay-only-selected-path, close-to-disk fallback, duplicate id/path,
stale/equal/lower versions, dependency-change invalidation, revocation,
materialization order/pairing, generation overflow, CRLF + emoji + trailing
newline mapping, scalar flooring, surrogate splits, reversed ranges, lone
`\r`, empty text, verbatim CRLF overlay text.

## Trusted integration

Scope: `crates/yom-driver/src/{editor.rs,editor/**,modules.rs,project.rs,pipeline.rs}`,
`crates/yom-driver/tests/editor*.rs`, `crates/yom-cli/src/lsp{.rs,/**}`,
`crates/yom-cli/tests/lsp*.rs`, `editors/vscode/**` and editor docs.
Inputs, required facts, fixtures and checks follow below. Also run
`rbuild cargo test --locked -p yom-driver -p yom-cli editor`.

Order matters: authorize and canonicalize first, read second, register last.
No step may substitute a client-supplied path into the snapshot set.

Reviewed interfaces:

- `yom lsp` starts buffer-only. Trusted VS Code supplies absolute local
  workspace folder URIs via `initialize.initializationOptions.yom.trustedRoots`.
  Other clients must explicitly provide the same grants. An omitted or
  malformed list grants nothing. Only the client grants sibling roots;
  manifest paths and `rootUri` never grant access. Restart with fresh grants
  on folder/trust changes, dropping all prior queries and snapshots.
  Reject network paths before filesystem access and reject canonical escapes.
- Disk compilation and `editor::analyze_workspace` share the graph analysis
  pipeline. The editor captures import edges and a populated source map
  before analysis; the pipeline does not reopen selected files.
  Analyze dependencies before importers once per graph. Preserve each
  diagnostic label's own source ID, including secondary labels. Reject unknown
  IDs or mismatched registrations. Test by deleting disk fixtures after
  capture, then changing an exporter overlay and checking importer diagnostics
  and exporter definition spans with distinct CRLF and emoji prefixes.

1. **Trust gate (VS Code/CLI).** Project mode requires workspace trust
   (not Restricted Mode) plus an explicit trusted root from the client.
   Untitled files and untrusted workspaces keep today's buffer-only
   `editor::analyze`. Reject non-`file://` URIs and non-empty/remote
   authorities at the transport; that is necessary, not sufficient — the
   native-path checks below are authoritative because manifest paths are
   not constrained by URI checks.
2. **Loader (driver).** Reuse the existing manifest loader and
   `ProjectIdentity` (canonical manifest + entry) from P5.18. Canonicalize
   the root, every dependency manifest and entry with `fs::canonicalize`.
   The authorized read set is exactly the canonical paths the loader
   selected (entry + `[dependencies]` graph). A manifest path that
   resolves outside the trusted root is authorized only if it is a
   declared dependency whose canonical package directory is itself
   granted (sibling projects); a symlink inside the root pointing outside
   any granted package directory is denied. UNC/network targets are denied.
   Read each
   selected file once with the same UTF-8 validation as `SourceMap`;
   read `yom.toml` from disk always (manifests are never overlaid).
   Note the residual canonicalize-then-open race: acceptable for a
   read-only editor surface with no writes or execution, record it rather
   than claim otherwise.
3. **Registration.** Assign `SourceId`s in loader order, call `register`
   once per selected source with its canonical path and disk text, then
   apply open-document overlays with `set_overlay` using the client's
   document URI mapped through the canonical path. A document whose URI
   does not canonicalize to a registered path gets buffer-only analysis;
   it never enters the set.
4. **Analysis.** Build a fresh `SourceMap` from `materializations()` in
   order, verify row `source_id == SourceId::from_index(position)`, and
   run the pipeline analysis per source. Imported-call facts must resolve
   to the exporter's declaration; importer placeholders stay out of bare
   completion.
5. **Publishing.** The client checks the connection, project generation
   and open document version. Diagnostics for closed dependencies anchor on the
   import statement in the importer, with a related location at the
   dependency span (converted with that dependency's own text). Overlay
   open/change/close and watched disk changes advance the generation.
   Folder changes revoke the connection before shutdown. Only the newest
   restart may replay documents, after rechecking its grants.

## Validation matrix

`rbuild --profile editor` passed `20261229T155214Z-74595b5138ba`,
including overlapping folder changes during delayed shutdown. At
`c6447281860900232a4cccc326e010595f14f2f8`, [Actions](https://github.com/yom-lang/yom-lang/actions/runs/52556611596)
passed Linux `162612624849`; Windows `162612624224` passed all host
assertions but failed with `ENOTEMPTY` deleting watched fixtures.
The launcher now removes those fixtures after VS Code exits.
At `6e03ede3b616c2923fc02738ccffd0aab70359ff`, [both hosts passed](https://github.com/yom-lang/yom-lang/actions/runs/52557790418)
(Windows `162616736457`, Linux `162616735992`), including the real editor
and the private pipe suite.

Unsaved signature changes in a dependency reflected in importer hover/
signature help; private-export and shadowing rejection through the real
resolver; denied symlink/remote/manifest-escape paths at the loader;
trust revocation and Restricted Mode fallback in the client; stale-reply
suppression under a slow analysis; sibling projects with spaces, CRLF and
emoji end-to-end (the pure fixtures above are the mapping core);
Windows/Linux host checks via `rbuild --profile check`,
`rbuild --profile editor`, and dual-host Actions.
