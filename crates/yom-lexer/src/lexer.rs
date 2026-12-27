//! Indentation-aware lexer for the Yom foundation grammar.

use yom_diagnostics::{Diagnostic, DiagnosticCode};
use yom_source::{SourceFile, SourceSpan, Span};

use crate::token::{Keyword, Token, TokenKind};

/// The result of lexing one source file.
#[derive(Clone, Debug)]
pub struct LexResult {
    /// Tokens in source order, always ending with [`TokenKind::Eof`].
    pub tokens: Vec<Token>,
    /// Lexical diagnostics in source order (trailing delimiter diagnostics may
    /// be emitted at end of file).
    pub diagnostics: Vec<Diagnostic>,
}

impl LexResult {
    /// Returns whether any lexical error was reported.
    pub fn has_errors(&self) -> bool {
        !self.diagnostics.is_empty()
    }
}

/// Lexes `source` into tokens and lexical diagnostics.
///
/// The lexer never panics on malformed input. It always returns a token stream
/// ending in `Eof`, even when diagnostics were produced, so parser recovery
/// tests can inspect the stream; the compiler pipeline stops before parsing
/// when [`LexResult::has_errors`] is true.
pub fn lex(source: &SourceFile) -> LexResult {
    Lexer::new(source).run()
}

struct Lexer<'a> {
    file: &'a SourceFile,
    text: &'a str,
    bytes: &'a [u8],
    pos: usize,
    tokens: Vec<Token>,
    diagnostics: Vec<Diagnostic>,
    indents: Vec<usize>,
    delimiters: Vec<(char, SourceSpan)>,
    line_open: bool,
}

impl<'a> Lexer<'a> {
    fn new(file: &'a SourceFile) -> Self {
        Self {
            file,
            text: file.text(),
            bytes: file.text().as_bytes(),
            pos: 0,
            tokens: Vec::new(),
            diagnostics: Vec::new(),
            indents: vec![0],
            delimiters: Vec::new(),
            line_open: false,
        }
    }

    fn run(mut self) -> LexResult {
        let mut at_line_start = true;
        let len = self.bytes.len();
        while self.pos < len {
            if at_line_start && self.delimiters.is_empty() {
                if self.process_line_start() {
                    continue;
                }
                at_line_start = false;
            }

            let byte = self.bytes[self.pos];
            match byte {
                b' ' => self.pos += 1,
                b'\t' => {
                    let start = self.pos;
                    self.pos += 1;
                    self.diagnostic(
                        DiagnosticCode::TAB_CHARACTER,
                        "tab characters are not allowed; use four spaces per indentation level",
                        start,
                        self.pos,
                    );
                }
                b'\r' => {
                    if self.peek(1) == Some(b'\n') {
                        self.newline();
                        at_line_start = self.delimiters.is_empty();
                    } else {
                        let start = self.pos;
                        self.pos += 1;
                        self.diagnostic(
                            DiagnosticCode::INVALID_CHARACTER,
                            "unexpected carriage return; lines end with `\\n` (or `\\r\\n`)",
                            start,
                            self.pos,
                        );
                    }
                }
                b'\n' => {
                    self.newline();
                    at_line_start = self.delimiters.is_empty();
                }
                b'#' => {
                    let start = self.pos;
                    while self.pos < len
                        && self.bytes[self.pos] != b'\n'
                        && !(self.bytes[self.pos] == b'\r' && self.peek(1) == Some(b'\n'))
                    {
                        self.pos += 1;
                    }
                    self.diagnose_comment_nuls(start, self.pos);
                }
                b'"' => self.lex_string(),
                b'(' | b'[' | b'{' => self.open_delimiter(byte),
                b')' | b']' | b'}' => self.close_delimiter(byte),
                b'0'..=b'9' => self.lex_number(),
                b'A'..=b'Z' | b'a'..=b'z' | b'_' => self.lex_identifier(),
                b'+' => {
                    let start = self.pos;
                    if self.peek(1) == Some(b'=') {
                        self.pos += 2;
                        self.emit(TokenKind::PlusEq, start, self.pos);
                    } else {
                        self.pos += 1;
                        self.emit(TokenKind::Plus, start, self.pos);
                    }
                }
                b'-' => {
                    let start = self.pos;
                    match self.peek(1) {
                        Some(b'>') => {
                            self.pos += 2;
                            self.emit(TokenKind::Arrow, start, self.pos);
                        }
                        Some(b'=') => {
                            self.pos += 2;
                            self.emit(TokenKind::MinusEq, start, self.pos);
                        }
                        _ => {
                            self.pos += 1;
                            self.emit(TokenKind::Minus, start, self.pos);
                        }
                    }
                }
                b'*' => self.single(TokenKind::Star),
                b'/' => self.single(TokenKind::Slash),
                b'%' => self.single(TokenKind::Percent),
                b'=' => {
                    let start = self.pos;
                    if self.peek(1) == Some(b'=') {
                        self.pos += 2;
                        self.emit(TokenKind::EqEq, start, self.pos);
                    } else {
                        self.pos += 1;
                        self.emit(TokenKind::Eq, start, self.pos);
                    }
                }
                b'!' => {
                    let start = self.pos;
                    if self.peek(1) == Some(b'=') {
                        self.pos += 2;
                        self.emit(TokenKind::BangEq, start, self.pos);
                    } else {
                        self.pos += 1;
                        self.diagnostic(
                            DiagnosticCode::INVALID_CHARACTER,
                            "unexpected character `!`; use `not` for boolean negation and `!=` for inequality",
                            start,
                            self.pos,
                        );
                    }
                }
                b'<' => {
                    let start = self.pos;
                    if self.peek(1) == Some(b'=') {
                        self.pos += 2;
                        self.emit(TokenKind::LtEq, start, self.pos);
                    } else {
                        self.pos += 1;
                        self.emit(TokenKind::Lt, start, self.pos);
                    }
                }
                b'>' => {
                    let start = self.pos;
                    if self.peek(1) == Some(b'=') {
                        self.pos += 2;
                        self.emit(TokenKind::GtEq, start, self.pos);
                    } else {
                        self.pos += 1;
                        self.emit(TokenKind::Gt, start, self.pos);
                    }
                }
                b':' => self.single(TokenKind::Colon),
                b',' => self.single(TokenKind::Comma),
                b'.' => self.single(TokenKind::Dot),
                b'?' => self.single(TokenKind::Question),
                b';' => self.single(TokenKind::Semicolon),
                _ => {
                    let start = self.pos;
                    let Some(ch) = self.text[start..].chars().next() else {
                        break;
                    };
                    self.pos += ch.len_utf8();
                    let message = if ch == '\0' {
                        "raw NUL byte is not allowed in source text".to_owned()
                    } else {
                        format!("unexpected character {ch:?}")
                    };
                    self.diagnostic(DiagnosticCode::INVALID_CHARACTER, message, start, self.pos);
                }
            }
        }

        self.finish(at_line_start);
        LexResult {
            tokens: self.tokens,
            diagnostics: self.diagnostics,
        }
    }

    fn finish(&mut self, _at_line_start: bool) {
        let len = self.bytes.len();
        if self.line_open {
            self.push_structural(TokenKind::Newline, len, len);
            self.line_open = false;
        }
        let open = std::mem::take(&mut self.delimiters);
        for (ch, span) in open {
            let message = format!(
                "unclosed delimiter `{ch}` opened at bytes {}..{}",
                span.start(),
                span.end()
            );
            self.diagnostics
                .push(Diagnostic::error(DiagnosticCode::DELIMITER_ERROR, message).with_span(span));
        }
        while self.indents.len() > 1 {
            self.indents.pop();
            self.push_structural(TokenKind::Dedent, len, len);
        }
        self.push_structural(TokenKind::Eof, len, len);
    }

    fn process_line_start(&mut self) -> bool {
        let len = self.bytes.len();
        let line_start = self.pos;
        let mut cursor = self.pos;
        let mut spaces = 0usize;
        let mut tabs: Vec<usize> = Vec::new();
        while cursor < len {
            match self.bytes[cursor] {
                b' ' => {
                    spaces += 1;
                    cursor += 1;
                }
                b'\t' => {
                    tabs.push(cursor);
                    cursor += 1;
                }
                _ => break,
            }
        }

        let blank_or_comment = cursor >= len
            || self.bytes[cursor] == b'\n'
            || (self.bytes[cursor] == b'\r' && self.peek_at(cursor, 1) == Some(b'\n'))
            || self.bytes[cursor] == b'#';

        if blank_or_comment {
            for tab in tabs {
                self.diagnostic(
                    DiagnosticCode::TAB_CHARACTER,
                    "tab characters are not allowed; use four spaces per indentation level",
                    tab,
                    tab + 1,
                );
            }
            let comment_start = cursor;
            while cursor < len && self.bytes[cursor] != b'\n' {
                cursor += 1;
            }
            if self.bytes.get(comment_start) == Some(&b'#') {
                self.diagnose_comment_nuls(comment_start, cursor);
            }
            if cursor < len {
                cursor += 1;
            }
            self.pos = cursor;
            return true;
        }

        for tab in tabs {
            self.diagnostic(
                DiagnosticCode::TAB_CHARACTER,
                "tab characters are not allowed; use four spaces per indentation level",
                tab,
                tab + 1,
            );
        }

        let indent = spaces;
        let top = self.indents.last().copied().unwrap_or(0);
        if indent > top {
            if indent != top + 4 {
                let message = if !indent.is_multiple_of(4) {
                    format!("indentation must be a multiple of four spaces; found {indent} spaces")
                } else {
                    format!(
                        "indentation must increase by exactly four spaces from {top}; found {indent} spaces"
                    )
                };
                self.diagnostic(
                    DiagnosticCode::INVALID_INDENTATION,
                    message,
                    line_start,
                    cursor,
                );
            }
            self.indents.push(indent);
            self.push_structural(TokenKind::Indent, line_start, cursor);
        } else if indent < top {
            if !self.indents.contains(&indent) {
                let message = format!(
                    "inconsistent dedent: {indent} spaces does not match any open indentation level"
                );
                let (start, end) = if cursor > line_start {
                    (line_start, cursor)
                } else {
                    (cursor, cursor)
                };
                self.diagnostic(DiagnosticCode::INCONSISTENT_DEDENT, message, start, end);
                while self.indents.len() > 1 && self.indents.last().copied().unwrap_or(0) > indent {
                    self.indents.pop();
                    self.push_structural(TokenKind::Dedent, cursor, cursor);
                }
                if self.indents.last().copied().unwrap_or(0) != indent {
                    self.indents.push(indent);
                }
            } else {
                while self.indents.len() > 1 && self.indents.last().copied().unwrap_or(0) > indent {
                    self.indents.pop();
                    self.push_structural(TokenKind::Dedent, cursor, cursor);
                }
            }
        }

        self.pos = cursor;
        false
    }

    fn lex_identifier(&mut self) {
        let start = self.pos;
        let len = self.bytes.len();
        while self.pos < len
            && (self.bytes[self.pos].is_ascii_alphanumeric() || self.bytes[self.pos] == b'_')
        {
            self.pos += 1;
        }
        let text = &self.text[start..self.pos];
        let kind = match Keyword::lookup(text) {
            Some(keyword) => TokenKind::Keyword(keyword),
            None => TokenKind::Identifier(text.to_owned()),
        };
        self.emit(kind, start, self.pos);
    }

    fn lex_number(&mut self) {
        let start = self.pos;
        let len = self.bytes.len();
        while self.pos < len && self.bytes[self.pos].is_ascii_digit() {
            self.pos += 1;
        }
        if self.pos < len
            && (self.bytes[self.pos].is_ascii_alphabetic() || self.bytes[self.pos] == b'_')
        {
            while self.pos < len
                && (self.bytes[self.pos].is_ascii_alphanumeric() || self.bytes[self.pos] == b'_')
            {
                self.pos += 1;
            }
            let text = self.text[start..self.pos].to_owned();
            self.diagnostic(
                DiagnosticCode::INVALID_NUMBER,
                format!("invalid numeric literal `{text}`: identifiers cannot start with a digit"),
                start,
                self.pos,
            );
            self.emit(TokenKind::Int(0), start, self.pos);
            return;
        }

        if self.pos + 1 < len
            && self.bytes[self.pos] == b'.'
            && self.bytes[self.pos + 1].is_ascii_digit()
        {
            self.pos += 1;
            while self.pos < len && self.bytes[self.pos].is_ascii_digit() {
                self.pos += 1;
            }
            if self.pos < len
                && (self.bytes[self.pos].is_ascii_alphabetic() || self.bytes[self.pos] == b'_')
            {
                while self.pos < len
                    && (self.bytes[self.pos].is_ascii_alphanumeric()
                        || self.bytes[self.pos] == b'_')
                {
                    self.pos += 1;
                }
                let text = self.text[start..self.pos].to_owned();
                self.diagnostic(
                    DiagnosticCode::INVALID_NUMBER,
                    format!("invalid numeric literal `{text}`"),
                    start,
                    self.pos,
                );
                self.emit(TokenKind::Float(0.0), start, self.pos);
                return;
            }
            let text = &self.text[start..self.pos];
            match text.parse::<f64>() {
                Ok(value) if value.is_finite() => {
                    self.emit(TokenKind::Float(value), start, self.pos);
                }
                _ => {
                    self.diagnostic(
                        DiagnosticCode::INVALID_NUMBER,
                        format!("invalid floating-point literal `{text}`"),
                        start,
                        self.pos,
                    );
                    self.emit(TokenKind::Float(0.0), start, self.pos);
                }
            }
            return;
        }

        let digits = &self.text[start..self.pos];
        match digits.parse::<u128>() {
            Ok(value) => self.emit(TokenKind::Int(value), start, self.pos),
            Err(_) => {
                self.diagnostic(
                    DiagnosticCode::INVALID_NUMBER,
                    "integer literal is too large",
                    start,
                    self.pos,
                );
                self.emit(TokenKind::Int(0), start, self.pos);
            }
        }
    }

    fn lex_string(&mut self) {
        let len = self.bytes.len();
        let start = self.pos;
        self.pos += 1;
        let mut decoded = String::new();

        loop {
            if self.pos >= len {
                self.diagnostic(
                    DiagnosticCode::UNTERMINATED_STRING,
                    "unterminated string literal",
                    start,
                    self.pos,
                );
                self.emit(TokenKind::String(decoded), start, self.pos);
                return;
            }
            match self.bytes[self.pos] {
                b'"' => {
                    self.pos += 1;
                    self.emit(TokenKind::String(decoded), start, self.pos);
                    return;
                }
                b'\n' => {
                    self.diagnostic(
                        DiagnosticCode::UNTERMINATED_STRING,
                        "unterminated string literal before end of line",
                        start,
                        self.pos,
                    );
                    self.emit(TokenKind::String(decoded), start, self.pos);
                    return;
                }
                b'\r' if self.peek(1) == Some(b'\n') => {
                    self.diagnostic(
                        DiagnosticCode::UNTERMINATED_STRING,
                        "unterminated string literal before end of line",
                        start,
                        self.pos,
                    );
                    self.emit(TokenKind::String(decoded), start, self.pos);
                    return;
                }
                b'\t' => {
                    let tab = self.pos;
                    self.pos += 1;
                    self.diagnostic(
                        DiagnosticCode::TAB_CHARACTER,
                        "raw tab characters are not allowed in string literals; use `\\t`",
                        tab,
                        self.pos,
                    );
                    decoded.push('\t');
                }
                b'\\' => {
                    let escape_start = self.pos;
                    self.pos += 1;
                    if self.pos >= len
                        || self.bytes[self.pos] == b'\n'
                        || (self.bytes[self.pos] == b'\r' && self.peek(1) == Some(b'\n'))
                    {
                        self.diagnostic(
                            DiagnosticCode::UNTERMINATED_STRING,
                            "unterminated string literal",
                            start,
                            self.pos,
                        );
                        self.emit(TokenKind::String(decoded), start, self.pos);
                        return;
                    }
                    let ch = self.text[self.pos..]
                        .chars()
                        .next()
                        .unwrap_or(char::REPLACEMENT_CHARACTER);
                    let end = self.pos + ch.len_utf8();
                    match ch {
                        '"' => decoded.push('"'),
                        '\\' => decoded.push('\\'),
                        'n' => decoded.push('\n'),
                        't' => decoded.push('\t'),
                        other => {
                            self.diagnostic(
                                DiagnosticCode::INVALID_ESCAPE,
                                format!(
                                    "invalid escape sequence `\\{}`; supported escapes are \\\", \\\\, \\n and \\t",
                                    other.escape_default()
                                ),
                                escape_start,
                                end,
                            );
                        }
                    }
                    self.pos = end;
                }
                _ => {
                    let ch = self.text[self.pos..]
                        .chars()
                        .next()
                        .unwrap_or(char::REPLACEMENT_CHARACTER);
                    let char_start = self.pos;
                    self.pos += ch.len_utf8();
                    if ch == '\0' {
                        self.diagnostic(
                            DiagnosticCode::INVALID_CHARACTER,
                            "raw NUL byte is not allowed in source text",
                            char_start,
                            self.pos,
                        );
                    } else if ch == '\r' {
                        self.diagnostic(
                            DiagnosticCode::INVALID_CHARACTER,
                            "unexpected carriage return in string literal",
                            char_start,
                            self.pos,
                        );
                    } else {
                        decoded.push(ch);
                    }
                }
            }
        }
    }

    fn open_delimiter(&mut self, byte: u8) {
        let start = self.pos;
        self.pos += 1;
        let (ch, kind) = match byte {
            b'(' => ('(', TokenKind::LParen),
            b'[' => ('[', TokenKind::LBracket),
            _ => ('{', TokenKind::LBrace),
        };
        let span = self.span(start, self.pos);
        self.delimiters.push((ch, span));
        self.emit(kind, start, self.pos);
    }

    fn close_delimiter(&mut self, byte: u8) {
        let start = self.pos;
        self.pos += 1;
        let (ch, kind) = match byte {
            b')' => (')', TokenKind::RParen),
            b']' => (']', TokenKind::RBracket),
            _ => ('}', TokenKind::RBrace),
        };
        match self.delimiters.pop() {
            Some((open, open_span)) => {
                let matches = (open == '(' && ch == ')')
                    || (open == '[' && ch == ']')
                    || (open == '{' && ch == '}');
                if !matches {
                    let expected = match open {
                        '(' => ')',
                        '[' => ']',
                        _ => '}',
                    };
                    self.diagnostic(
                        DiagnosticCode::DELIMITER_ERROR,
                        format!(
                            "mismatched closing delimiter `{ch}`; expected `{expected}` for delimiter opened at bytes {}..{}",
                            open_span.start(),
                            open_span.end()
                        ),
                        start,
                        self.pos,
                    );
                }
            }
            None => {
                self.diagnostic(
                    DiagnosticCode::DELIMITER_ERROR,
                    format!("unmatched closing delimiter `{ch}`"),
                    start,
                    self.pos,
                );
            }
        }
        self.emit(kind, start, self.pos);
    }

    fn newline(&mut self) {
        let start = self.pos;
        if self.bytes[self.pos] == b'\r' {
            self.pos += 2;
        } else {
            self.pos += 1;
        }
        if self.delimiters.is_empty() {
            self.push_structural(TokenKind::Newline, start, self.pos);
            self.line_open = false;
        }
    }

    fn single(&mut self, kind: TokenKind) {
        let start = self.pos;
        self.pos += 1;
        self.emit(kind, start, self.pos);
    }

    fn emit(&mut self, kind: TokenKind, start: usize, end: usize) {
        self.tokens.push(Token {
            kind,
            span: self.span(start, end),
        });
        self.line_open = true;
    }

    fn push_structural(&mut self, kind: TokenKind, start: usize, end: usize) {
        self.tokens.push(Token {
            kind,
            span: self.span(start, end),
        });
    }

    fn span(&self, start: usize, end: usize) -> SourceSpan {
        let span = match Span::new(start, end) {
            Some(span) => span,
            None => Span::empty(start),
        };
        SourceSpan::new(self.file.id(), span)
    }

    /// Reports each raw NUL byte inside a comment (`start..end`, excluding the
    /// terminating newline) as `E1001` at that byte, matching the NUL checks
    /// for code and string literals. Ordinary comment bytes are unaffected.
    fn diagnose_comment_nuls(&mut self, start: usize, end: usize) {
        for pos in start..end {
            if self.bytes[pos] == 0 {
                self.diagnostic(
                    DiagnosticCode::INVALID_CHARACTER,
                    "raw NUL byte is not allowed in source text",
                    pos,
                    pos + 1,
                );
            }
        }
    }

    fn diagnostic(
        &mut self,
        code: DiagnosticCode,
        message: impl Into<String>,
        start: usize,
        end: usize,
    ) {
        let span = self.span(start, end);
        self.diagnostics
            .push(Diagnostic::error(code, message).with_span(span));
    }

    fn peek(&self, offset: usize) -> Option<u8> {
        self.peek_at(self.pos, offset)
    }

    fn peek_at(&self, position: usize, offset: usize) -> Option<u8> {
        self.bytes.get(position + offset).copied()
    }
}
