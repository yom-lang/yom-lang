# Project editor support: pure snapshot/overlay checkpoint (DX.09/10)

Status: first checkpoint implemented, **not yet wired**. The pure module is
`crates/yom-driver/src/editor/project.rs`; the Lead adds
`pub mod project;` to `crates/yom-driver/src/editor.rs` and validates with
the commands in [alpha4-adapters](alpha4-adapters.md). No disk reads, no
`SourceMap` building, no resolver/CLI/VS Code changes in this checkpoint.

## What exists now

| Piece | Rule |
|---|---|
| `ProjectSnapshots::register(source_id, canonical_path, disk_text)` | Selects one already-authorized source. Duplicate id or duplicate path is rejected without mutation. Identity is `PathBuf` equality of loader-supplied canonical paths: no string conversion (spaces, `雪`, emoji survive), no guessing spellings. |
| `set_overlay(path, text, version)` | Substitutes unsaved text **only** for a registered path. Unselected paths are `UnselectedPath`, never a way to select a source. Versions must strictly advance an open overlay (`StaleOverlayVersion`), so replayed/out-of-order edits keep current text. Text stored verbatim — no newline normalization. |
| `close_overlay(path)` | Falls back to registered disk text; closing when nothing is open is `OverlayNotOpen`. |
| `revoke(path)` / `revoke_all()` | Drops registration and overlay. Outstanding tokens go stale; later overlays are `UnselectedPath`. |
| `snapshot` / `snapshot_for_source` / `materializations` | Each `SourceId` stays paired with its own path and effective text. `materializations` preserves registration order for building one fresh `SourceMap` per analysis (`SourceId`s are map-local; pairing is per-build). |
| `begin_query` / `is_current` | Every successful mutation bumps one project generation. A token stamped before a **dependency** overlay changed is stale even when the queried document's own version never moved. Publishers must check `is_current` before sending a reply. |
| UTF-16 mapping | `offset_to_position`, `position_to_offset`, `offset_range_to_editor_range`, `editor_range_to_offset_range` over the target source's own text. `\r\n` is one terminator (its `\r` is not a column; offsets inside it clamp to content end); lone `\r` is content; offsets inside a scalar floor (existing editor convention); a column inside a surrogate pair is `SurrogateSplit`; out-of-range offsets/lines/columns are typed errors, never clamped silently. |

Fixtures in the module tests cover: sibling paths with spaces and emoji,
overlay-only-selected-path, close-to-disk fallback, duplicate id/path,
stale/equal/lower versions, dependency-change invalidation, revocation,
materialization order/pairing, generation overflow, CRLF + emoji + trailing
newline mapping, scalar flooring, surrogate splits, reversed ranges, lone
`\r`, empty text, verbatim CRLF overlay text.

## Trusted integration design (later checkpoint, not implemented)

Order matters: authorize and canonicalize first, read second, register last.
No step may substitute a client-supplied path into the snapshot set.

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
   any granted package directory is denied. UNC/network targets are denied
   unless they canonicalize inside a granted local root. Read each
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
   to the exporter's declaration (later resolver work); importer
   placeholders stay out of bare completion. Until that lands, project
   mode must not offer cross-file facts it cannot attribute — per-file
   diagnostics only.
5. **Publishing.** Stamp `begin_query` before analyzing; publish only if
   `is_current` still holds and the target document is open at the
   stamped version. Diagnostics for closed dependencies anchor on the
   import statement in the importer, with a related location at the
   dependency span (converted with that dependency's own text). Overlay
   open/change/close and trust revocation (`revoke`/`revoke_all`, then
   rebuild or fall back to buffer-only) are the refresh triggers; disk
   changes to non-open dependencies need a client file watcher (later
   VS Code work) and bump generation through re-registration.

## Remaining matrix (later checkpoint fixtures)

Unsaved signature changes in a dependency reflected in importer hover/
signature help; private-export and shadowing rejection through the real
resolver; denied symlink/remote/manifest-escape paths at the loader;
trust revocation and Restricted Mode fallback in the client; stale-reply
suppression under a slow analysis; sibling projects with spaces, CRLF and
emoji end-to-end (the pure fixtures above are the mapping core);
Windows/Linux host checks via `rbuild --profile check`,
`rbuild --profile editor`, and dual-host Actions.
