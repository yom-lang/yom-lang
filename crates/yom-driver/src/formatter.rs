//! Syntax-preserving formatter for a single Yom source file (DX.08).
//!
//! Formatting is token based, not AST printing: the lexer discards
//! comments and blank lines, so reprinting the AST would lose trivia.
//! Instead each content token keeps its exact source spelling (literals
//! included) and only the horizontal spacing between tokens on the same
//! line, trailing horizontal whitespace, and a missing final newline
//! are normalized. Newlines (LF or CRLF), blank lines, comments,
//! indentation, and everything inside string literals are preserved.
//!
//! The input is refused (no output is produced) when it does not lex
//! or parse. Resolution and type errors do not block formatting: this
//! is a syntax-only transformation. Before returning, the formatted
//! text is re-lexed and re-parsed and its full token sequence is
//! compared with the original; any mismatch is an internal error and
//! the caller must leave the source untouched. Error strings render
//! diagnostics against a source named `<input>`, because this API
//! receives text rather than a path.

use yom_diagnostics::{render_human, Diagnostic};
use yom_lexer::{lex, Keyword, Token, TokenKind};
use yom_parser::parse;
use yom_source::SourceMap;

/// Formats one Yom source text.
///
/// Returns the formatted text on success. The transformation is
/// deterministic and idempotent for input that lexes and parses: every
/// content token keeps its original spelling, comments and blank
/// lines are retained, and the original line endings are preserved.
/// Returns a human-readable rendering of the lex/parse diagnostics
/// when the input is not syntactically valid.
pub fn format_source(text: &str) -> Result<String, String> {
    let (sources, tokens) = lex_source(text)?;
    let parsed = parse(&tokens);
    if parsed.has_errors() {
        return Err(render_diagnostics(&parsed.diagnostics, &sources));
    }

    let content: Vec<usize> = tokens
        .iter()
        .enumerate()
        .filter_map(|(index, token)| (!is_trivia(&token.kind)).then_some(index))
        .collect();
    let unary: Vec<bool> = content
        .iter()
        .enumerate()
        .map(|(position, &index)| {
            matches!(tokens[index].kind, TokenKind::Minus | TokenKind::Plus)
                && (position == 0 || !operand_ends(&tokens[content[position - 1]].kind))
        })
        .collect();
    let dominant = dominant_eol(text);

    let mut output = String::with_capacity(text.len() + dominant.len());
    let mut previous: Option<usize> = None;
    for (position, &index) in content.iter().enumerate() {
        let token = &tokens[index];
        let gap_start = previous.map_or(0, |prior| tokens[content[prior]].span.end());
        let gap = slice_text(text, gap_start, token.span.start())?;
        match previous {
            Some(prior) => {
                let prior_token = &tokens[content[prior]];
                output.push_str(&normalize_gap(
                    gap,
                    &prior_token.kind,
                    unary[prior],
                    &token.kind,
                    unary[position],
                    dominant,
                ));
            }
            None => output.push_str(&normalize_leading_gap(gap)),
        }
        output.push_str(slice_text(text, token.span.start(), token.span.end())?);
        previous = Some(position);
    }

    let trailing_start = previous.map_or(0, |prior| tokens[content[prior]].span.end());
    let trailing = slice_text(text, trailing_start, text.len())?;
    output.push_str(&normalize_trailing_gap(
        trailing,
        previous.is_some(),
        dominant,
    ));

    if output.trim().is_empty() {
        return Ok(String::new());
    }
    verify_tokens(&tokens, &output)?;
    Ok(output)
}

/// Lexes `text` under the placeholder name `<input>`, refusing lexical
/// errors with their rendered diagnostics.
fn lex_source(text: &str) -> Result<(SourceMap, Vec<Token>), String> {
    let mut sources = SourceMap::new();
    let id = sources.add_file("<input>", text);
    let Some(file) = sources.file(id) else {
        return Err(
            "internal compiler error: source map lost the freshly added file".to_owned(),
        );
    };
    let lexed = lex(file);
    if lexed.has_errors() {
        return Err(render_diagnostics(&lexed.diagnostics, &sources));
    }
    Ok((sources, lexed.tokens))
}

/// Re-lexes and re-parses formatted output and compares its full token
/// sequence (comments and other trivia excluded by the lexer) against
/// the original. Any difference means the spacing rules corrupted the
/// program, which is an internal error rather than a user error.
fn verify_tokens(original: &[Token], formatted: &str) -> Result<(), String> {
    let (sources, tokens) = lex_source(formatted)
        .map_err(|error| format!("internal compiler error: re-lex failed: {error}"))?;
    let parsed = parse(&tokens);
    if parsed.has_errors() {
        return Err(format!(
            "internal compiler error: formatted output failed to parse: {}",
            render_diagnostics(&parsed.diagnostics, &sources)
        ));
    }
    let unchanged = original.len() == tokens.len()
        && original
            .iter()
            .zip(&tokens)
            .all(|(before, after)| before.kind == after.kind);
    if !unchanged {
        return Err(
            "internal compiler error: formatted output changed the token sequence".to_owned(),
        );
    }
    Ok(())
}

fn slice_text<'a>(text: &'a str, start: usize, end: usize) -> Result<&'a str, String> {
    text.get(start..end).ok_or_else(|| {
        "internal compiler error: token span fell outside the source text".to_owned()
    })
}

fn render_diagnostics(diagnostics: &[Diagnostic], sources: &SourceMap) -> String {
    render_human(diagnostics, sources).trim_end().to_owned()
}

/// Returns whether the token carries no source spelling of its own:
/// structural newline/indent markers and the end-of-file marker live
/// entirely in the gaps between content tokens.
fn is_trivia(kind: &TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::Newline | TokenKind::Indent | TokenKind::Dedent | TokenKind::Eof
    )
}

/// Returns whether a token can end an operand, so a following `+`/`-`
/// is a binary operator rather than a unary sign.
fn operand_ends(kind: &TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::Identifier(_)
            | TokenKind::Int(_)
            | TokenKind::Float(_)
            | TokenKind::String(_)
            | TokenKind::RParen
            | TokenKind::RBracket
            | TokenKind::RBrace
            | TokenKind::Question
            | TokenKind::Keyword(Keyword::True | Keyword::False | Keyword::SelfParam)
    )
}

fn is_binary_operator(kind: &TokenKind, unary: bool) -> bool {
    match kind {
        TokenKind::Plus | TokenKind::Minus => !unary,
        TokenKind::Star
        | TokenKind::Slash
        | TokenKind::Percent
        | TokenKind::EqEq
        | TokenKind::BangEq
        | TokenKind::Lt
        | TokenKind::LtEq
        | TokenKind::Gt
        | TokenKind::GtEq
        | TokenKind::Eq
        | TokenKind::PlusEq
        | TokenKind::MinusEq
        | TokenKind::Arrow => true,
        _ => false,
    }
}

/// Decides the single space (or nothing) between two content tokens
/// that share a physical line. The default is one space, which keeps
/// word-like tokens separated; the branches above it remove the space
/// the language does not write (before closers, commas, member dots
/// and postfix `?`, after openers, in calls and indexing, and after a
/// unary sign).
fn needs_space(
    previous: &TokenKind,
    previous_unary: bool,
    current: &TokenKind,
    current_unary: bool,
) -> bool {
    use TokenKind as K;

    if matches!(
        current,
        K::Comma | K::RParen | K::RBracket | K::Dot | K::Question | K::Semicolon | K::Colon
    ) {
        return false;
    }
    if matches!(current, K::RBrace) {
        return !matches!(previous, K::LBrace);
    }
    if matches!(previous, K::LParen | K::LBracket | K::Dot) {
        return false;
    }
    if matches!(previous, K::LBrace) {
        return true;
    }
    if previous_unary {
        return false;
    }
    if matches!(current, K::LParen)
        && (operand_ends(previous)
            || matches!(previous, K::Keyword(Keyword::Old)))
    {
        return false;
    }
    if matches!(current, K::LBracket) && operand_ends(previous) {
        return false;
    }
    if is_binary_operator(current, current_unary) {
        return true;
    }
    if is_binary_operator(previous, previous_unary) {
        return true;
    }
    true
}

/// Normalizes the gap before the first content token. A first line
/// carries no indentation in valid source, so horizontal-only leading
/// trivia is dropped; multi-line trivia (comments, blank lines) keeps
/// the shared multi-line treatment.
fn normalize_leading_gap(gap: &str) -> String {
    if gap.contains('\n') {
        normalize_multiline_gap(gap, false)
    } else {
        String::new()
    }
}

/// Normalizes a gap between two content tokens. Gaps spanning lines
/// keep their line structure; same-line gaps become canonical spacing.
fn normalize_gap(
    gap: &str,
    previous: &TokenKind,
    previous_unary: bool,
    current: &TokenKind,
    current_unary: bool,
    dominant_eol: &str,
) -> String {
    if gap.contains('\n') {
        return normalize_multiline_gap(gap, true);
    }
    if let Some(hash) = gap.find('#') {
        // A comment runs to end of line, so a same-line comment cannot
        // precede another token in valid source. Preserve it verbatim
        // and let token verification refuse if it ever happens.
        let comment = gap[hash..].trim_end_matches(' ');
        return format!(" {comment}{dominant_eol}");
    }
    if needs_space(previous, previous_unary, current, current_unary) {
        " ".to_owned()
    } else {
        String::new()
    }
}

/// Normalizes gaps that contain at least one newline: trailing
/// horizontal whitespace is removed from each completed line, the
/// original line endings, blank lines, comments, and the indentation
/// of the following token are preserved, and a comment trailing the
/// previous token's line gets exactly one leading space.
fn normalize_multiline_gap(gap: &str, inline_comment: bool) -> String {
    let mut output = String::with_capacity(gap.len());
    for (index, chunk) in gap.split_inclusive('\n').enumerate() {
        let (body, eol) = split_eol(chunk);
        if eol.is_empty() {
            // Indentation of the following token (or EOF trivia).
            output.push_str(body);
            continue;
        }
        if index == 0 && inline_comment {
            if let Some(hash) = body.find('#') {
                output.push(' ');
                output.push_str(body[hash..].trim_end_matches(' '));
                output.push_str(eol);
                continue;
            }
        }
        output.push_str(body.trim_end_matches(' '));
        output.push_str(eol);
    }
    output
}

/// Normalizes trivia after the last content token (or the whole text
/// when there are no content tokens): completed lines follow the
/// shared multi-line rules, trailing spaces at EOF are dropped, and a
/// missing final newline is supplied in the file's dominant style.
fn normalize_trailing_gap(gap: &str, has_previous: bool, dominant_eol: &str) -> String {
    if gap.is_empty() {
        return dominant_eol.to_owned();
    }
    if gap.contains('\n') {
        let mut output = normalize_multiline_gap(gap, has_previous);
        let trimmed_end = output.trim_end_matches(' ').len();
        output.truncate(trimmed_end);
        if !output.ends_with('\n') {
            output.push_str(dominant_eol);
        }
        return output;
    }
    if let Some(hash) = gap.find('#') {
        let comment = gap[hash..].trim_end_matches(' ');
        return if has_previous {
            format!(" {comment}{dominant_eol}")
        } else {
            format!("{comment}{dominant_eol}")
        };
    }
    dominant_eol.to_owned()
}

fn split_eol(chunk: &str) -> (&str, &str) {
    if let Some(body) = chunk.strip_suffix("\r\n") {
        (body, "\r\n")
    } else if let Some(body) = chunk.strip_suffix('\n') {
        (body, "\n")
    } else {
        (chunk, "")
    }
}

fn dominant_eol(text: &str) -> &'static str {
    match text.find('\n') {
        Some(index) if index > 0 && text.as_bytes()[index - 1] == b'\r' => "\r\n",
        _ => "\n",
    }
}
