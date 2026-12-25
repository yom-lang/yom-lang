use std::fmt;

use crate::SourceId;

/// A half-open byte range `[start, end)` inside a single source file.
///
/// The invariant `start <= end` is enforced by the constructors; fields are
/// private so the invariant cannot be violated afterwards.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Span {
    start: usize,
    end: usize,
}

impl Span {
    /// Creates a span covering bytes `start..end`.
    ///
    /// Returns `None` when `start > end`.
    pub const fn new(start: usize, end: usize) -> Option<Self> {
        if start <= end {
            Some(Self { start, end })
        } else {
            None
        }
    }

    /// Creates an empty span at `offset`.
    pub const fn empty(offset: usize) -> Self {
        Self {
            start: offset,
            end: offset,
        }
    }

    /// Returns the first byte offset (inclusive).
    pub const fn start(self) -> usize {
        self.start
    }

    /// Returns the byte offset one past the last byte (exclusive).
    pub const fn end(self) -> usize {
        self.end
    }

    /// Returns the length in bytes.
    pub const fn len(self) -> usize {
        self.end - self.start
    }

    /// Returns whether the span covers zero bytes.
    pub const fn is_empty(self) -> bool {
        self.start == self.end
    }

    /// Returns whether `offset` lies in `[start, end)`.
    pub const fn contains(self, offset: usize) -> bool {
        self.start <= offset && offset < self.end
    }
}

impl fmt::Display for Span {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}..{}", self.start, self.end)
    }
}

/// A [`Span`] qualified by the source file it belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SourceSpan {
    file: SourceId,
    span: Span,
}

impl SourceSpan {
    /// Creates a source span from a file identifier and a byte span.
    pub const fn new(file: SourceId, span: Span) -> Self {
        Self { file, span }
    }

    /// Creates a source span from raw bounds.
    ///
    /// Returns `None` when `start > end`.
    pub const fn from_bounds(file: SourceId, start: usize, end: usize) -> Option<Self> {
        match Span::new(start, end) {
            Some(span) => Some(Self { file, span }),
            None => None,
        }
    }

    /// Returns the file this span belongs to.
    pub const fn file(self) -> SourceId {
        self.file
    }

    /// Returns the byte span within the file.
    pub const fn span(self) -> Span {
        self.span
    }

    /// Returns the first byte offset (inclusive).
    pub const fn start(self) -> usize {
        self.span.start()
    }

    /// Returns the byte offset one past the last byte (exclusive).
    pub const fn end(self) -> usize {
        self.span.end()
    }
}

impl fmt::Display for SourceSpan {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{}:{}..{}",
            self.file,
            self.span.start(),
            self.span.end()
        )
    }
}

/// A 1-based line and column position.
///
/// Columns count Unicode scalar values from the start of the line. Both fields
/// are always at least `1` for positions produced by [`SourceFile`](crate::SourceFile).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LineColumn {
    /// 1-based line number.
    pub line: usize,
    /// 1-based column in Unicode scalar values.
    pub column: usize,
}

impl LineColumn {
    /// Creates a position from 1-based line and column numbers.
    pub const fn new(line: usize, column: usize) -> Self {
        Self { line, column }
    }
}

impl fmt::Display for LineColumn {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}:{}", self.line, self.column)
    }
}

#[cfg(test)]
mod tests {
    use super::{LineColumn, SourceSpan, Span};
    use crate::SourceId;

    #[test]
    fn span_requires_ordered_bounds() {
        assert_eq!(Span::new(3, 7).map(Span::start), Some(3));
        assert_eq!(Span::new(3, 7).map(Span::end), Some(7));
        assert_eq!(Span::new(7, 3), None);
    }

    #[test]
    fn span_is_half_open() {
        let span = Span::new(2, 5).expect("valid span");
        assert_eq!(span.len(), 3);
        assert!(!span.is_empty());
        assert!(!span.contains(1));
        assert!(span.contains(2));
        assert!(span.contains(4));
        assert!(!span.contains(5));
        assert_eq!(span.to_string(), "2..5");
    }

    #[test]
    fn empty_span_contains_nothing() {
        let span = Span::empty(4);
        assert!(span.is_empty());
        assert_eq!(span.len(), 0);
        assert_eq!(span.start(), 4);
        assert_eq!(span.end(), 4);
        assert!(!span.contains(4));
    }

    #[test]
    fn source_span_keeps_file_and_bounds() {
        let file = SourceId::from_index(2);
        let span = SourceSpan::from_bounds(file, 1, 4).expect("valid bounds");
        assert_eq!(span.file(), file);
        assert_eq!(span.span(), Span::new(1, 4).expect("valid span"));
        assert_eq!(span.start(), 1);
        assert_eq!(span.end(), 4);
        assert_eq!(span.to_string(), "2:1..4");
        assert_eq!(SourceSpan::from_bounds(file, 4, 1), None);
    }

    #[test]
    fn line_column_is_displayed_as_line_and_column() {
        let position = LineColumn::new(3, 9);
        assert_eq!(position.line, 3);
        assert_eq!(position.column, 9);
        assert_eq!(position.to_string(), "3:9");
    }
}
