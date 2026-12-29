//! Pure per-source snapshots and unsaved-buffer overlays for trusted
//! project files (DX.09/10 follow-up, Alpha 4).
//!
//! This module owns no files and performs no I/O. The trusted
//! loader (`crate::modules::load_trusted_graph`, see
//! `planning/phase-05/editor-project.md`) canonicalizes and
//! authorizes paths, reads manifests and disk text, and registers
//! each selected source here exactly once. The editor layer then:
//!
//! - substitutes an unsaved overlay only for an already registered
//!   (selected, authorized) canonical path, never for a new path;
//! - keeps each `SourceId` paired with its own path and effective
//!   text, so a fact from one source can never be read from another;
//! - bumps one project generation on every registration, overlay
//!   change, overlay close and revocation, so a query captured before
//!   a *dependency* changed is stale even when the queried source's
//!   own version did not move;
//! - converts between UTF-8 byte offsets (the pipeline's spans) and
//!   LSP-style UTF-16 positions using the target source's own text.
//!
//! Untitled buffers and clients without explicit project trust keep
//! using the buffer-only [`super::analyze`]; nothing here reads disk.

use std::ops::Range;
use std::path::{Path, PathBuf};

use yom_source::SourceId;

/// Why a snapshot/overlay operation was rejected. Rejections never
/// mutate the snapshot set or its generation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SnapshotError {
    /// This `SourceId` is already registered for another path.
    DuplicateSourceId(SourceId),
    /// This canonical path is already registered under another id.
    DuplicatePath(PathBuf),
    /// The path was never selected by the trusted loader (or was
    /// revoked), so no overlay or query may attach to it. Rejecting
    /// a client-supplied path here is what keeps manifest spellings,
    /// symlinks and denied paths from acquiring editor reads.
    UnselectedPath(PathBuf),
    /// No overlay is open for the path, so there is nothing to close.
    OverlayNotOpen(PathBuf),
    /// The offered document version does not advance the open overlay
    /// (a replayed or out-of-order edit); the current text is kept.
    StaleOverlayVersion {
        /// Canonical document path.
        path: PathBuf,
        /// Last accepted editor version.
        current_version: i64,
        /// Rejected editor version.
        offered_version: i64,
    },
    /// The project generation counters cannot advance further.
    GenerationOverflow,
}

/// One source's effective text at the current generation: its disk
/// text, or its unsaved overlay while one is open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnapshotView<'a> {
    /// The id this source carries in the `SourceMap` built from
    /// [`ProjectSnapshots::materializations`].
    pub source_id: SourceId,
    /// The canonical native path selected by the trusted loader.
    pub path: &'a Path,
    /// Effective text: overlay text while open, disk text otherwise.
    /// Stored verbatim; no newline or encoding normalization occurs.
    pub text: &'a str,
    /// Client document version of the overlay, or `None` on disk text.
    pub overlay_version: Option<i64>,
    /// Project generation this view belongs to.
    pub generation: u64,
}

/// One materialization row, in registration order. Building a fresh
/// `SourceMap` by adding these rows in order reproduces the paired
/// `SourceId`s; `SourceId`s are map-local, so the pairing obligation
/// is within one analysis build, not across rebuilds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnapshotMaterialization<'a> {
    /// Compiler source identity.
    pub source_id: SourceId,
    /// Canonical document path.
    pub path: &'a Path,
    /// Effective source, including unsaved edits.
    pub text: &'a str,
    /// Editor version, absent for disk sources.
    pub overlay_version: Option<i64>,
}

/// Stamp taken before a query runs. [`ProjectSnapshots::is_current`]
/// is the authority on whether the reply may still be published.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueryToken {
    generation: u64,
    source_id: SourceId,
    path: PathBuf,
    overlay_version: Option<i64>,
}

#[derive(Debug)]
struct Entry {
    source_id: SourceId,
    /// Canonical path as supplied by the trusted loader. This module
    /// never canonicalizes, guesses spellings, or converts paths to
    /// strings, so spaces and non-ASCII names are preserved exactly
    /// and identity is plain `PathBuf` equality of loader output.
    path: PathBuf,
    disk_text: String,
    overlay: Option<Overlay>,
}

#[derive(Debug)]
struct Overlay {
    text: String,
    version: i64,
}

impl Entry {
    fn effective_text(&self) -> &str {
        match &self.overlay {
            Some(overlay) => &overlay.text,
            None => &self.disk_text,
        }
    }

    fn overlay_version(&self) -> Option<i64> {
        self.overlay.as_ref().map(|overlay| overlay.version)
    }

    fn view(&self, generation: u64) -> SnapshotView<'_> {
        SnapshotView {
            source_id: self.source_id,
            path: &self.path,
            text: self.effective_text(),
            overlay_version: self.overlay_version(),
            generation,
        }
    }
}

/// The selected sources of one trusted project, with their disk text
/// and any open unsaved overlays. Registration order is the loader's
/// deterministic selection order and is preserved everywhere.
#[derive(Debug, Default)]
pub struct ProjectSnapshots {
    entries: Vec<Entry>,
    generation: u64,
}

impl ProjectSnapshots {
    /// Create an empty snapshot store.
    pub fn new() -> Self {
        Self::default()
    }

    /// Current generation: bumped by every successful mutation.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Number of tracked sources.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the store tracks no sources.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn next_generation(&self) -> Result<u64, SnapshotError> {
        self.generation
            .checked_add(1)
            .ok_or(SnapshotError::GenerationOverflow)
    }

    /// Selects one already authorized source. `canonical_path` must
    /// be the loader's canonical native path; `source_id` must be the
    /// id the upcoming `SourceMap` build will pair with it.
    pub fn register(
        &mut self,
        source_id: SourceId,
        canonical_path: impl Into<PathBuf>,
        disk_text: impl Into<String>,
    ) -> Result<(), SnapshotError> {
        let path = canonical_path.into();
        if self
            .entries
            .iter()
            .any(|entry| entry.source_id == source_id)
        {
            return Err(SnapshotError::DuplicateSourceId(source_id));
        }
        if self.entries.iter().any(|entry| entry.path == path) {
            return Err(SnapshotError::DuplicatePath(path));
        }
        let generation = self.next_generation()?;
        self.entries.push(Entry {
            source_id,
            path,
            disk_text: disk_text.into(),
            overlay: None,
        });
        self.generation = generation;
        Ok(())
    }

    /// Opens or replaces the unsaved overlay for a registered path.
    /// Versions must strictly advance an already open overlay; a
    /// first overlay accepts any client version. Unregistered paths
    /// are refused outright — substitution is never a way to select
    /// a new source.
    pub fn set_overlay(
        &mut self,
        path: &Path,
        text: impl Into<String>,
        version: i64,
    ) -> Result<(), SnapshotError> {
        // Computed before borrowing the entry; only assigned on success.
        let generation = self.next_generation()?;
        let entry = self
            .entries
            .iter_mut()
            .find(|entry| entry.path == path)
            .ok_or_else(|| SnapshotError::UnselectedPath(path.to_path_buf()))?;
        if let Some(current) = entry.overlay_version()
            && version <= current
        {
            return Err(SnapshotError::StaleOverlayVersion {
                path: path.to_path_buf(),
                current_version: current,
                offered_version: version,
            });
        }
        entry.overlay = Some(Overlay {
            text: text.into(),
            version,
        });
        self.generation = generation;
        Ok(())
    }

    /// Closes an overlay, falling back to the registered disk text.
    pub fn close_overlay(&mut self, path: &Path) -> Result<(), SnapshotError> {
        let generation = self.next_generation()?;
        let entry = self
            .entries
            .iter_mut()
            .find(|entry| entry.path == path)
            .ok_or_else(|| SnapshotError::UnselectedPath(path.to_path_buf()))?;
        if entry.overlay.is_none() {
            return Err(SnapshotError::OverlayNotOpen(path.to_path_buf()));
        }
        entry.overlay = None;
        self.generation = generation;
        Ok(())
    }

    /// Revokes one source's authorization: its registration and any
    /// overlay are dropped, outstanding query tokens go stale, and
    /// later overlays for the path are `UnselectedPath` again.
    pub fn revoke(&mut self, path: &Path) -> Result<(), SnapshotError> {
        let position = self
            .entries
            .iter()
            .position(|entry| entry.path == path)
            .ok_or_else(|| SnapshotError::UnselectedPath(path.to_path_buf()))?;
        let generation = self.next_generation()?;
        self.entries.remove(position);
        self.generation = generation;
        Ok(())
    }

    /// Revokes every registration (trust withdrawn for the project).
    pub fn revoke_all(&mut self) -> Result<(), SnapshotError> {
        let generation = self.next_generation()?;
        self.entries.clear();
        self.generation = generation;
        Ok(())
    }

    /// The effective view of one registered path, if selected.
    pub fn snapshot(&self, path: &Path) -> Option<SnapshotView<'_>> {
        self.entries
            .iter()
            .find(|entry| entry.path == path)
            .map(|entry| entry.view(self.generation))
    }

    /// The effective view paired with one registered `SourceId`.
    pub fn snapshot_for_source(&self, source_id: SourceId) -> Option<SnapshotView<'_>> {
        self.entries
            .iter()
            .find(|entry| entry.source_id == source_id)
            .map(|entry| entry.view(self.generation))
    }

    /// Rows for building one analysis `SourceMap`, in registration
    /// order, each already paired with its own effective text.
    pub fn materializations(&self) -> Vec<SnapshotMaterialization<'_>> {
        self.entries
            .iter()
            .map(|entry| SnapshotMaterialization {
                source_id: entry.source_id,
                path: &entry.path,
                text: entry.effective_text(),
                overlay_version: entry.overlay_version(),
            })
            .collect()
    }

    /// Stamps a query against one registered source.
    pub fn begin_query(&self, path: &Path) -> Result<QueryToken, SnapshotError> {
        let entry = self
            .entries
            .iter()
            .find(|entry| entry.path == path)
            .ok_or_else(|| SnapshotError::UnselectedPath(path.to_path_buf()))?;
        Ok(QueryToken {
            generation: self.generation,
            source_id: entry.source_id,
            path: entry.path.clone(),
            overlay_version: entry.overlay_version(),
        })
    }

    /// Whether a stamped query is still publishable. Any mutation —
    /// including an overlay change to a *dependency* the query did
    /// not touch — advances the generation and invalidates the token,
    /// even though the queried document's own version is unchanged.
    pub fn is_current(&self, token: &QueryToken) -> bool {
        token.generation == self.generation
            && self.entries.iter().any(|entry| {
                entry.path == token.path
                    && entry.source_id == token.source_id
                    && entry.overlay_version() == token.overlay_version
            })
    }
}

/// LSP-style position: zero-based line and UTF-16 code units in the
/// line's content (line terminators are not counted).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EditorPosition {
    /// Zero-based line.
    pub line: u32,
    /// UTF-16 code units from the start of the line.
    pub character: u32,
}

/// LSP-style range over one source's own text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EditorRange {
    /// Inclusive start.
    pub start: EditorPosition,
    /// Exclusive end.
    pub end: EditorPosition,
}

/// Why an offset/position conversion failed. Offsets past the text
/// are errors here; clamping is the boundary adapter's decision
/// (the single-buffer API clamps its cursor), never silent guesswork
/// for spans the compiler produced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PositionError {
    /// Invalid source byte position.
    OffsetOutOfRange {
        /// Requested byte offset.
        offset: usize,
        /// Source length in bytes.
        len: usize,
    },
    /// Requested line does not exist.
    LineOutOfRange {
        /// Zero-based requested line.
        line: u32,
        /// Total source lines.
        line_count: u32,
    },
    /// Position lies beyond the end of a line.
    ColumnOutOfRange {
        /// Zero-based line.
        line: u32,
        /// Requested UTF-16 offset.
        character: u32,
        /// Line length in UTF-16 units.
        max_character: u32,
    },
    /// The UTF-16 column lands between the halves of a surrogate
    /// pair; no byte offset corresponds to it.
    SurrogateSplit {
        /// Zero-based line.
        line: u32,
        /// UTF-16 offset inside a surrogate pair.
        character: u32,
    },
    /// End precedes start.
    ReversedRange {
        /// Requested start byte.
        start: usize,
        /// Requested end byte.
        end: usize,
    },
}

fn as_u32(count: usize) -> u32 {
    u32::try_from(count).unwrap_or(u32::MAX)
}

/// Converts a UTF-8 byte offset in `text` to a UTF-16 position.
///
/// Following the existing single-file editor boundary, an offset
/// inside a scalar floors to the scalar's first byte. A `\r`
/// immediately before a `\n` is part of the line terminator: offsets
/// on it, or between it and the `\n`, map to the content end of the
/// line. A lone `\r` is a line terminator.
pub fn offset_to_position(text: &str, offset: usize) -> Result<EditorPosition, PositionError> {
    if offset > text.len() {
        return Err(PositionError::OffsetOutOfRange {
            offset,
            len: text.len(),
        });
    }
    let (line, character) = super::utf16_position(text, offset);
    Ok(EditorPosition {
        line: as_u32(line),
        character: as_u32(character),
    })
}

/// Converts a UTF-16 position in `text` back to a UTF-8 byte offset.
/// The content end of a CRLF line maps to the `\r` byte; a position
/// after the final newline of the text is the empty last line.
pub fn position_to_offset(text: &str, position: EditorPosition) -> Result<usize, PositionError> {
    let Some(range) = super::line_ranges(text).nth(position.line as usize) else {
        return Err(PositionError::LineOutOfRange {
            line: position.line,
            line_count: as_u32(super::line_ranges(text).count()),
        });
    };
    let (line_start, line_end) = (range.start, range.end);

    let content = &text[line_start..line_end];
    let mut remaining = position.character;
    for (byte, ch) in content.char_indices() {
        if remaining == 0 {
            return Ok(line_start + byte);
        }
        let width = as_u32(ch.len_utf16());
        if remaining < width {
            return Err(PositionError::SurrogateSplit {
                line: position.line,
                character: position.character,
            });
        }
        remaining -= width;
    }
    if remaining == 0 {
        Ok(line_end)
    } else {
        Err(PositionError::ColumnOutOfRange {
            line: position.line,
            character: position.character,
            max_character: as_u32(content.encode_utf16().count()),
        })
    }
}

/// Converts a compiler UTF-8 byte range to a UTF-16 range over the
/// same text, preserving order.
pub fn offset_range_to_editor_range(
    text: &str,
    range: Range<usize>,
) -> Result<EditorRange, PositionError> {
    if range.start > range.end {
        return Err(PositionError::ReversedRange {
            start: range.start,
            end: range.end,
        });
    }
    Ok(EditorRange {
        start: offset_to_position(text, range.start)?,
        end: offset_to_position(text, range.end)?,
    })
}

/// Converts a UTF-16 range back to UTF-8 byte offsets over the same
/// text, preserving order.
pub fn editor_range_to_offset_range(
    text: &str,
    range: &EditorRange,
) -> Result<Range<usize>, PositionError> {
    let start = position_to_offset(text, range.start)?;
    let end = position_to_offset(text, range.end)?;
    if start > end {
        return Err(PositionError::ReversedRange { start, end });
    }
    Ok(start..end)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(index: usize) -> SourceId {
        SourceId::from_index(index)
    }

    fn pos(line: u32, character: u32) -> EditorPosition {
        EditorPosition { line, character }
    }

    /// `雪` is 3 UTF-8 bytes / 1 UTF-16 unit; `😀` is 4 bytes / 2
    /// units. Bytes: 雪 0..3, 😀 3..7, b 7, \r 8, \n 9, c 10, d 11,
    /// \n 12; length 13.
    const DOC: &str = "雪😀b\r\ncd\n";

    fn two_sources() -> ProjectSnapshots {
        let mut snapshots = ProjectSnapshots::new();
        snapshots
            .register(id(0), "/my proj/src/main.yom", "fn main():\n    print(1)\n")
            .expect("register main");
        snapshots
            .register(
                id(1),
                "/my proj/lib/雪 b.yom",
                "pub fn one() -> int:\n    return 1\n",
            )
            .expect("register lib");
        snapshots
    }

    #[test]
    fn registration_pairs_id_path_and_disk_text() {
        let snapshots = two_sources();
        let main = snapshots
            .snapshot(Path::new("/my proj/src/main.yom"))
            .expect("main selected");
        assert_eq!(main.source_id, id(0));
        assert_eq!(main.path, Path::new("/my proj/src/main.yom"));
        assert!(main.text.starts_with("fn main"));
        assert_eq!(main.overlay_version, None);

        // The same pairing is reachable by id, and ids never alias
        // the other source's text.
        let lib = snapshots.snapshot_for_source(id(1)).expect("lib by id");
        assert_eq!(lib.path, Path::new("/my proj/lib/雪 b.yom"));
        assert!(lib.text.starts_with("pub fn one"));
        assert_eq!(lib.generation, snapshots.generation());
        assert_eq!(snapshots.snapshot_for_source(id(2)), None);
        assert_eq!(snapshots.len(), 2);
    }

    #[test]
    fn overlay_substitutes_only_its_path_and_close_falls_back() {
        let mut snapshots = two_sources();
        let unsaved = "fn main():\n    print(2)\n";
        snapshots
            .set_overlay(Path::new("/my proj/src/main.yom"), unsaved, 7)
            .expect("overlay");

        let main = snapshots
            .snapshot(Path::new("/my proj/src/main.yom"))
            .expect("main");
        assert_eq!(main.text, unsaved);
        assert_eq!(main.overlay_version, Some(7));
        // The sibling dependency is untouched.
        let lib = snapshots
            .snapshot(Path::new("/my proj/lib/雪 b.yom"))
            .expect("lib");
        assert!(lib.text.starts_with("pub fn one"));
        assert_eq!(lib.overlay_version, None);

        snapshots
            .close_overlay(Path::new("/my proj/src/main.yom"))
            .expect("close");
        let main = snapshots
            .snapshot(Path::new("/my proj/src/main.yom"))
            .expect("main after close");
        assert!(main.text.starts_with("fn main"), "disk text returns");
        assert_eq!(main.overlay_version, None);
        assert_eq!(
            snapshots.close_overlay(Path::new("/my proj/src/main.yom")),
            Err(SnapshotError::OverlayNotOpen(PathBuf::from(
                "/my proj/src/main.yom"
            )))
        );
    }

    #[test]
    fn overlay_on_unselected_path_is_rejected_without_mutation() {
        let mut snapshots = two_sources();
        let generation = snapshots.generation();
        let denied = Path::new("/my proj/src/denied.yom");
        assert_eq!(
            snapshots.set_overlay(denied, "fn hidden():\n", 1),
            Err(SnapshotError::UnselectedPath(denied.to_path_buf()))
        );
        assert_eq!(snapshots.generation(), generation);
        assert_eq!(snapshots.snapshot(denied), None);
        assert_eq!(snapshots.len(), 2);
        assert_eq!(
            snapshots.begin_query(denied),
            Err(SnapshotError::UnselectedPath(denied.to_path_buf()))
        );
    }

    #[test]
    fn duplicate_registration_is_rejected_by_id_and_by_path() {
        let mut snapshots = two_sources();
        let generation = snapshots.generation();
        assert_eq!(
            snapshots.register(id(1), "/elsewhere/other.yom", ""),
            Err(SnapshotError::DuplicateSourceId(id(1)))
        );
        assert_eq!(
            snapshots.register(id(9), "/my proj/src/main.yom", ""),
            Err(SnapshotError::DuplicatePath(PathBuf::from(
                "/my proj/src/main.yom"
            )))
        );
        assert_eq!(snapshots.generation(), generation);
        assert_eq!(snapshots.len(), 2);
    }

    #[test]
    fn stale_overlay_versions_are_rejected_and_keep_current_text() {
        let mut snapshots = two_sources();
        snapshots
            .set_overlay(Path::new("/my proj/src/main.yom"), "v3", 3)
            .expect("first overlay");
        let generation = snapshots.generation();
        for offered in [3, 2, -1] {
            assert_eq!(
                snapshots.set_overlay(Path::new("/my proj/src/main.yom"), "stale", offered),
                Err(SnapshotError::StaleOverlayVersion {
                    path: PathBuf::from("/my proj/src/main.yom"),
                    current_version: 3,
                    offered_version: offered,
                })
            );
        }
        assert_eq!(snapshots.generation(), generation);
        let main = snapshots
            .snapshot(Path::new("/my proj/src/main.yom"))
            .expect("main");
        assert_eq!(main.text, "v3");
        // A strictly advancing version replaces the overlay.
        snapshots
            .set_overlay(Path::new("/my proj/src/main.yom"), "v4", 4)
            .expect("advancing overlay");
        assert_eq!(
            snapshots
                .snapshot(Path::new("/my proj/src/main.yom"))
                .expect("main")
                .text,
            "v4"
        );
    }

    #[test]
    fn dependency_overlay_change_invalidates_other_source_token() {
        let mut snapshots = two_sources();
        let main_token = snapshots
            .begin_query(Path::new("/my proj/src/main.yom"))
            .expect("token");
        assert!(snapshots.is_current(&main_token));

        // Only the dependency changes; main's own version never moves,
        // yet its in-flight query must not be published.
        snapshots
            .set_overlay(
                Path::new("/my proj/lib/雪 b.yom"),
                "pub fn one() -> int:\n    return 2\n",
                1,
            )
            .expect("dependency overlay");
        assert!(!snapshots.is_current(&main_token));

        let fresh = snapshots
            .begin_query(Path::new("/my proj/src/main.yom"))
            .expect("fresh token");
        assert!(snapshots.is_current(&fresh));

        // Closing that overlay is another change and stales `fresh`.
        snapshots
            .close_overlay(Path::new("/my proj/lib/雪 b.yom"))
            .expect("close dependency");
        assert!(!snapshots.is_current(&fresh));
    }

    #[test]
    fn revoking_workspace_trust_invalidates_all_queries() {
        let mut snapshots = two_sources();
        let main = Path::new("/my proj/src/main.yom");
        let token = snapshots.begin_query(main).unwrap();
        snapshots.revoke_all().unwrap();
        assert!(!snapshots.is_current(&token));
        assert!(snapshots.snapshot(main).is_none());
        assert!(
            snapshots
                .snapshot(Path::new("/my proj/lib/雪 b.yom"))
                .is_none()
        );
    }

    #[test]
    fn revoke_drops_registration_overlay_and_tokens() {
        let mut snapshots = two_sources();
        snapshots
            .set_overlay(Path::new("/my proj/lib/雪 b.yom"), "changed", 1)
            .expect("overlay");
        let token = snapshots
            .begin_query(Path::new("/my proj/lib/雪 b.yom"))
            .expect("token");

        snapshots
            .revoke(Path::new("/my proj/lib/雪 b.yom"))
            .expect("revoke");
        assert!(!snapshots.is_current(&token));
        assert_eq!(snapshots.snapshot(Path::new("/my proj/lib/雪 b.yom")), None);
        assert_eq!(
            snapshots.set_overlay(Path::new("/my proj/lib/雪 b.yom"), "changed", 2),
            Err(SnapshotError::UnselectedPath(PathBuf::from(
                "/my proj/lib/雪 b.yom"
            )))
        );
        // The surviving source is intact.
        assert!(
            snapshots
                .snapshot(Path::new("/my proj/src/main.yom"))
                .is_some()
        );
        assert_eq!(
            snapshots.revoke(Path::new("/my proj/lib/雪 b.yom")),
            Err(SnapshotError::UnselectedPath(PathBuf::from(
                "/my proj/lib/雪 b.yom"
            )))
        );
    }

    #[test]
    fn materializations_keep_registration_order_and_pairing() {
        let mut snapshots = two_sources();
        snapshots
            .set_overlay(
                Path::new("/my proj/lib/雪 b.yom"),
                "pub fn one() -> int:\n    return 9\n",
                5,
            )
            .expect("overlay");
        let rows = snapshots.materializations();
        let got: Vec<(SourceId, &Path, &str, Option<i64>)> = rows
            .iter()
            .map(|row| (row.source_id, row.path, row.text, row.overlay_version))
            .collect();
        assert_eq!(
            got,
            vec![
                (
                    id(0),
                    Path::new("/my proj/src/main.yom"),
                    "fn main():\n    print(1)\n",
                    None
                ),
                (
                    id(1),
                    Path::new("/my proj/lib/雪 b.yom"),
                    "pub fn one() -> int:\n    return 9\n",
                    Some(5)
                ),
            ]
        );
    }

    #[test]
    fn generation_overflow_fails_without_mutation() {
        let mut snapshots = ProjectSnapshots {
            entries: Vec::new(),
            generation: u64::MAX,
        };
        assert_eq!(
            snapshots.register(id(0), "/a.yom", ""),
            Err(SnapshotError::GenerationOverflow)
        );
        assert!(snapshots.is_empty());
        assert_eq!(snapshots.generation(), u64::MAX);
    }

    #[test]
    fn utf16_positions_cover_crlf_emoji_and_trailing_newline() {
        let expected = [
            (0, pos(0, 0)),
            (3, pos(0, 1)),  // after 雪
            (7, pos(0, 3)),  // after 😀, at b
            (8, pos(0, 4)),  // at \r
            (9, pos(0, 4)),  // between \r and \n: content end
            (10, pos(1, 0)), // after \n
            (12, pos(1, 2)), // at final \n
            (13, pos(2, 0)), // EOF after trailing newline
        ];
        for (offset, position) in expected {
            assert_eq!(
                offset_to_position(DOC, offset),
                Ok(position),
                "offset {offset}"
            );
        }
    }

    #[test]
    fn utf16_offset_floors_inside_a_scalar() {
        // Inside 雪 (bytes 1..3) floors to its start; inside 😀
        // (bytes 4..7) floors to the emoji's start.
        assert_eq!(offset_to_position(DOC, 1), Ok(pos(0, 0)));
        assert_eq!(offset_to_position(DOC, 5), Ok(pos(0, 1)));
        assert_eq!(offset_to_position(DOC, 6), Ok(pos(0, 1)));
    }

    #[test]
    fn utf16_position_to_offset_covers_content_ends() {
        let expected = [
            (pos(0, 0), 0),
            (pos(0, 1), 3),
            (pos(0, 3), 7),
            (pos(0, 4), 8), // content end = the \r byte
            (pos(1, 0), 10),
            (pos(1, 2), 12),
            (pos(2, 0), 13),
        ];
        for (position, offset) in expected {
            assert_eq!(
                position_to_offset(DOC, position),
                Ok(offset),
                "position {position:?}"
            );
        }
    }

    #[test]
    fn utf16_conversions_reject_splits_and_out_of_range() {
        // Character 2 is the middle of 😀 (units 1..3).
        assert_eq!(
            position_to_offset(DOC, pos(0, 2)),
            Err(PositionError::SurrogateSplit {
                line: 0,
                character: 2
            })
        );
        assert_eq!(
            position_to_offset(DOC, pos(0, 5)),
            Err(PositionError::ColumnOutOfRange {
                line: 0,
                character: 5,
                max_character: 4,
            })
        );
        assert_eq!(
            position_to_offset(DOC, pos(3, 0)),
            Err(PositionError::LineOutOfRange {
                line: 3,
                line_count: 3,
            })
        );
        assert_eq!(
            offset_to_position(DOC, DOC.len() + 1),
            Err(PositionError::OffsetOutOfRange {
                offset: DOC.len() + 1,
                len: DOC.len(),
            })
        );
    }

    #[test]
    fn utf16_round_trips_every_representable_position() {
        for line in 0..3u32 {
            for character in 0..6u32 {
                let position = pos(line, character);
                match position_to_offset(DOC, position) {
                    Ok(offset) => assert_eq!(
                        offset_to_position(DOC, offset),
                        Ok(position),
                        "{position:?} via {offset}"
                    ),
                    Err(PositionError::SurrogateSplit { .. })
                    | Err(PositionError::ColumnOutOfRange { .. }) => {}
                    Err(error) => panic!("unexpected {error:?} for {position:?}"),
                }
            }
        }
        // The 😀 span by bytes maps to units 1..3 and back exactly.
        let range = offset_range_to_editor_range(DOC, 3..7).expect("emoji range");
        assert_eq!(
            range,
            EditorRange {
                start: pos(0, 1),
                end: pos(0, 3)
            }
        );
        assert_eq!(editor_range_to_offset_range(DOC, &range), Ok(3..7));
        // Reversed ranges are refused in both directions.
        assert_eq!(
            offset_range_to_editor_range(DOC, std::ops::Range { start: 7, end: 3 }),
            Err(PositionError::ReversedRange { start: 7, end: 3 })
        );
        let reversed = EditorRange {
            start: pos(0, 3),
            end: pos(0, 1),
        };
        assert_eq!(
            editor_range_to_offset_range(DOC, &reversed),
            Err(PositionError::ReversedRange { start: 7, end: 3 })
        );
    }

    #[test]
    fn bare_cr_and_consecutive_terminators_and_empty_text() {
        let text = "a\rb\r\r\nx";
        for (byte, line) in [(2, 1), (4, 2), (6, 3)] {
            assert_eq!(offset_to_position(text, byte), Ok(pos(line, 0)));
            assert_eq!(position_to_offset(text, pos(line, 0)), Ok(byte));
        }
        assert_eq!(offset_to_position(text, 5), Ok(pos(2, 0)));

        assert_eq!(offset_to_position("", 0), Ok(pos(0, 0)));
        assert_eq!(position_to_offset("", pos(0, 0)), Ok(0));
        assert_eq!(
            position_to_offset("", pos(0, 1)),
            Err(PositionError::ColumnOutOfRange {
                line: 0,
                character: 1,
                max_character: 0,
            })
        );
        assert_eq!(
            position_to_offset("", pos(1, 0)),
            Err(PositionError::LineOutOfRange {
                line: 1,
                line_count: 1,
            })
        );
    }

    #[test]
    fn overlay_text_is_preserved_verbatim_including_crlf() {
        let mut snapshots = two_sources();
        let text = "pub fn one() -> int:\r\n    return 1\r\n";
        snapshots
            .set_overlay(Path::new("/my proj/lib/雪 b.yom"), text, 1)
            .expect("overlay");
        let lib = snapshots.snapshot_for_source(id(1)).expect("lib");
        assert_eq!(lib.text, text);
        // And UTF-16 mapping over that overlay text sees CRLF lines.
        assert_eq!(offset_to_position(lib.text, lib.text.len()), Ok(pos(2, 0)));
    }
}
