use crate::{LineColumn, SourceId, SourceSpan, Span};

/// An immutable, validated UTF-8 source file with precomputed line starts.
///
/// Line starts are computed once at construction so mapping a byte offset to a
/// line/column pair is a binary search plus a bounded scan of the current line.
#[derive(Debug, Clone)]
pub struct SourceFile {
    id: SourceId,
    name: String,
    text: String,
    line_starts: Vec<usize>,
}

impl SourceFile {
    /// Creates a source file from UTF-8 text.
    ///
    /// `name` is the display path used in diagnostics (for example
    /// `src/main.yom`); it is not interpreted as a filesystem path here.
    pub fn new(id: SourceId, name: impl Into<String>, text: impl Into<String>) -> Self {
        let text = text.into();
        let mut line_starts = vec![0];
        for (index, byte) in text.bytes().enumerate() {
            if byte == b'\n' {
                line_starts.push(index + 1);
            }
        }
        Self {
            id,
            name: name.into(),
            text,
            line_starts,
        }
    }

    /// Returns the identifier assigned to this file.
    pub fn id(&self) -> SourceId {
        self.id
    }

    /// Returns the display name of this file.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the full UTF-8 source text.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Returns the length of the source text in bytes.
    pub fn len(&self) -> usize {
        self.text.len()
    }

    /// Returns whether the source text is empty.
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Returns the number of lines.
    ///
    /// A trailing `\n` starts a new, empty final line, so `"a\n"` has two
    /// lines and an empty file has one line.
    pub fn line_count(&self) -> usize {
        self.line_starts.len()
    }

    /// Returns the byte offset at which `line` (1-based) starts, if it exists.
    pub fn line_start(&self, line: usize) -> Option<usize> {
        let index = line.checked_sub(1)?;
        self.line_starts.get(index).copied()
    }

    /// Maps a byte offset to a 1-based line and column.
    ///
    /// Offsets are clamped to the end of the file. An offset inside a
    /// multi-byte scalar floors to the start of that scalar. Columns count
    /// Unicode scalar values from the start of the line.
    pub fn line_column(&self, byte_offset: usize) -> LineColumn {
        let offset = byte_offset.min(self.text.len());
        let line_index = self
            .line_starts
            .partition_point(|&line_start| line_start <= offset)
            - 1;
        let line_start = self.line_starts[line_index];
        let mut scalar_end = offset;
        while scalar_end > line_start && !self.text.is_char_boundary(scalar_end) {
            scalar_end -= 1;
        }
        let column = self.text[line_start..scalar_end].chars().count() + 1;
        LineColumn::new(line_index + 1, column)
    }

    /// Returns the text of `line` (1-based) without its trailing `\n` or `\r\n`.
    ///
    /// Returns `None` when the line number is zero or greater than
    /// [`line_count`](Self::line_count).
    pub fn line_text(&self, line: usize) -> Option<&str> {
        let index = line.checked_sub(1)?;
        let start = *self.line_starts.get(index)?;
        let mut end = self
            .line_starts
            .get(index + 1)
            .copied()
            .unwrap_or(self.text.len());
        if self.text[start..end].ends_with('\n') {
            end -= 1;
            if self.text[start..end].ends_with('\r') {
                end -= 1;
            }
        }
        Some(&self.text[start..end])
    }

    /// Creates a span in this file, validating `start <= end <= len`.
    ///
    /// Returns `None` when the bounds are out of order or past the end of the
    /// file.
    pub fn span(&self, start: usize, end: usize) -> Option<SourceSpan> {
        if start > end || end > self.text.len() {
            return None;
        }
        Span::new(start, end).map(|span| SourceSpan::new(self.id, span))
    }

    /// Returns whether `span` refers to this file and lies within its bounds.
    ///
    /// The span's [`SourceId`] is only meaningful with the map that produced
    /// it; a span from another map is not validated against this file's map.
    pub fn contains(&self, span: SourceSpan) -> bool {
        span.file() == self.id && span.end() <= self.text.len()
    }
}

#[cfg(test)]
mod tests {
    use super::SourceFile;
    use crate::{LineColumn, SourceId};

    fn file(text: &str) -> SourceFile {
        SourceFile::new(SourceId::from_index(0), "test.yom", text)
    }

    #[test]
    fn exposes_identity_name_and_text() {
        let source = SourceFile::new(SourceId::from_index(3), "src/main.yom", "fn main():\n");
        assert_eq!(source.id(), SourceId::from_index(3));
        assert_eq!(source.name(), "src/main.yom");
        assert_eq!(source.text(), "fn main():\n");
        assert_eq!(source.len(), 11);
        assert!(!source.is_empty());
    }

    #[test]
    fn handles_empty_files() {
        let source = file("");
        assert!(source.is_empty());
        assert_eq!(source.len(), 0);
        assert_eq!(source.line_count(), 1);
        assert_eq!(source.line_start(1), Some(0));
        assert_eq!(source.line_start(0), None);
        assert_eq!(source.line_start(2), None);
        assert_eq!(source.line_column(0), LineColumn::new(1, 1));
        assert_eq!(source.line_text(1), Some(""));
        assert_eq!(source.line_text(2), None);
    }

    #[test]
    fn maps_ascii_offsets_across_lines() {
        let source = file("let x = 1\nlet y = 2\n");
        assert_eq!(source.line_count(), 3);
        assert_eq!(source.line_start(1), Some(0));
        assert_eq!(source.line_start(2), Some(10));
        assert_eq!(source.line_start(3), Some(20));
        assert_eq!(source.line_column(0), LineColumn::new(1, 1));
        assert_eq!(source.line_column(4), LineColumn::new(1, 5));
        assert_eq!(source.line_column(9), LineColumn::new(1, 10));
        assert_eq!(source.line_column(10), LineColumn::new(2, 1));
        assert_eq!(source.line_column(19), LineColumn::new(2, 10));
        assert_eq!(source.line_column(20), LineColumn::new(3, 1));
        assert_eq!(source.line_text(1), Some("let x = 1"));
        assert_eq!(source.line_text(2), Some("let y = 2"));
        assert_eq!(source.line_text(3), Some(""));
        assert_eq!(source.line_text(0), None);
        assert_eq!(source.line_text(4), None);
    }

    #[test]
    fn columns_count_unicode_scalars_not_bytes() {
        // Line 1: `let s = "é😀日"` followed by `\n`.
        // Line 2: `# e` + U+0301 COMBINING ACUTE ACCENT, followed by `\n`.
        let text = "let s = \"\u{e9}\u{1f600}\u{65e5}\"\n# e\u{301}\n";
        let source = file(text);
        assert_eq!(source.len(), 26);
        assert_eq!(source.line_count(), 3);
        assert_eq!(source.line_start(2), Some(20));

        // é starts at byte 9 (2 bytes), 😀 at 11 (4 bytes), 日 at 15 (3 bytes).
        assert_eq!(source.line_column(9), LineColumn::new(1, 10));
        assert_eq!(source.line_column(10), LineColumn::new(1, 10)); // inside é
        assert_eq!(source.line_column(11), LineColumn::new(1, 11));
        assert_eq!(source.line_column(12), LineColumn::new(1, 11)); // inside 😀
        assert_eq!(source.line_column(13), LineColumn::new(1, 11));
        assert_eq!(source.line_column(14), LineColumn::new(1, 11));
        assert_eq!(source.line_column(15), LineColumn::new(1, 12));
        assert_eq!(source.line_column(16), LineColumn::new(1, 12)); // inside 日
        assert_eq!(source.line_column(17), LineColumn::new(1, 12));
        assert_eq!(source.line_column(18), LineColumn::new(1, 13)); // closing quote
        assert_eq!(source.line_column(19), LineColumn::new(1, 14)); // newline

        // Combining marks are separate Unicode scalars: e + U+0301 is two columns.
        assert_eq!(source.line_column(20), LineColumn::new(2, 1));
        assert_eq!(source.line_column(22), LineColumn::new(2, 3)); // 'e'
        assert_eq!(source.line_column(23), LineColumn::new(2, 4)); // combining acute
        assert_eq!(source.line_column(24), LineColumn::new(2, 4)); // inside U+0301
        assert_eq!(source.line_column(25), LineColumn::new(2, 5)); // newline
        assert_eq!(source.line_column(26), LineColumn::new(3, 1)); // EOF
    }

    #[test]
    fn clamps_offsets_past_eof() {
        let source = file("abc");
        assert_eq!(source.line_column(3), LineColumn::new(1, 4));
        assert_eq!(source.line_column(4), LineColumn::new(1, 4));
        assert_eq!(source.line_column(usize::MAX), LineColumn::new(1, 4));
    }

    #[test]
    fn handles_crlf_line_endings() {
        let source = file("a\r\nb\r\n");
        assert_eq!(source.len(), 6);
        assert_eq!(source.line_count(), 3);
        assert_eq!(source.line_start(2), Some(3));
        assert_eq!(source.line_start(3), Some(6));
        assert_eq!(source.line_column(1), LineColumn::new(1, 2)); // \r
        assert_eq!(source.line_column(2), LineColumn::new(1, 3)); // \n
        assert_eq!(source.line_column(3), LineColumn::new(2, 1));
        assert_eq!(source.line_column(6), LineColumn::new(3, 1));
        assert_eq!(source.line_text(1), Some("a"));
        assert_eq!(source.line_text(2), Some("b"));
        assert_eq!(source.line_text(3), Some(""));
    }

    #[test]
    fn does_not_treat_lone_carriage_return_as_line_break() {
        let source = file("a\rb");
        assert_eq!(source.line_count(), 1);
        assert_eq!(source.line_column(2), LineColumn::new(1, 3));
        assert_eq!(source.line_text(1), Some("a\rb"));
    }

    #[test]
    fn validates_spans_against_file_bounds() {
        let source = file("abc\ndef");
        let span = source.span(2, 5).expect("in-bounds span");
        assert_eq!(span.file(), source.id());
        assert_eq!(span.start(), 2);
        assert_eq!(span.end(), 5);
        assert!(source.contains(span));
        assert_eq!(source.span(5, 2), None);
        assert_eq!(source.span(0, 8), None);
        assert_eq!(source.span(7, 7).map(|span| span.start()), Some(7));
        assert_eq!(source.span(8, 8), None);
    }
}
