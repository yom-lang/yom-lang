//! Source files, identifiers, byte spans and line/column mapping for Yom.
//!
//! # Conventions
//!
//! - Source files are valid UTF-8 text. Loading validates UTF-8 and reports a
//!   [`SourceError`] otherwise; once a file is in a [`SourceMap`] its text is
//!   guaranteed to be valid UTF-8.
//! - [`Span`] offsets are byte offsets into the file, zero-based and half-open
//!   (`start` inclusive, `end` exclusive).
//! - [`LineColumn`] values are 1-based. Lines are separated by `\n` (a `\r`
//!   before `\n` remains part of the preceding line). Columns count Unicode
//!   scalar values (`char`), not bytes and not grapheme clusters.
//! - Mapping an offset that falls inside a multi-byte scalar floors to that
//!   scalar's first byte; mapping an offset past end-of-file clamps to
//!   end-of-file. Mapping never rewrites a [`Span`] or its byte offsets.
//!
//! This crate contains no compiler logic beyond the source model; it is
//! independent of the CLI and of diagnostics rendering.

mod error;
mod file;
mod map;
mod source_id;
mod span;

pub use error::SourceError;
pub use file::SourceFile;
pub use map::SourceMap;
pub use source_id::SourceId;
pub use span::{LineColumn, SourceSpan, Span};
