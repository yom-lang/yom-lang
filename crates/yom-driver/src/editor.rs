//! Single-buffer compiler queries for editor integration (DX.09, F-A3).
//!
//! [`analyze`] recomputes everything from one in-memory document on
//! every call: there is no cross-request cache and no file access, and
//! user code is never executed to answer a query. Diagnostics are the
//! ordinary pipeline's (`crate::pipeline`), preserved verbatim.
//! Completions, hover, definition and signature help expose only
//! declarations the compiler itself resolved (`yom-resolve` scope
//! facts plus `yom-types` checked types), so unknown or still-typed
//! names yield no fact rather than a guess. All offsets are UTF-8 byte
//! offsets into the buffer; callers at the editor boundary convert to
//! and from UTF-16.

#[cfg(test)]
mod project;

use std::ops::Range;

use yom_diagnostics::Diagnostic;
use yom_lexer::{Keyword, Token, TokenKind, lex};
use yom_parser::{ParseResult, parse};
use yom_resolve::{
    Resolution, Symbol, SymbolKind, method_call_span_at_cursor, method_call_span_for_field,
    resolve_module, visible_symbol_ids,
};
use yom_source::{SourceMap, SourceSpan};
use yom_types::{Type, TypeInfo, check_module};

/// Byte ranges of LSP line contents, including an empty final line after
/// a terminator. CRLF is indivisible; bare CR and LF also terminate lines.
pub fn line_ranges(text: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    let mut next = Some(0);
    std::iter::from_fn(move || {
        let start = next.take()?;
        let Some(delta) = text[start..].find(['\r', '\n']) else {
            return Some(start..text.len());
        };
        let end = start + delta;
        next = Some(end + 1 + usize::from(text[end..].starts_with("\r\n")));
        Some(start..end)
    })
}

/// Convert a compiler byte offset to zero-based LSP line and UTF-16 column.
pub fn utf16_position(text: &str, byte: usize) -> (usize, usize) {
    let byte = text.floor_char_boundary(byte);
    for (line, range) in line_ranges(text).enumerate() {
        if byte <= range.end || (byte == range.end + 1 && text[range.end..].starts_with("\r\n")) {
            return (
                line,
                text[range.start..byte.min(range.end)]
                    .encode_utf16()
                    .count(),
            );
        }
    }
    unreachable!("line ranges include EOF")
}

/// The facts one analysis of a buffer produces (interface freeze F-A3).
#[derive(Clone, Debug)]
pub struct Analysis {
    /// Compiler diagnostics for the whole buffer, in stage/source order.
    pub diagnostics: Vec<Diagnostic>,
    /// Names of the declarations in scope at the cursor, filtered by
    /// the identifier prefix being typed (every visible name when there
    /// is no identifier prefix). Member completions after `.` are not
    /// bare-name declarations, so that context yields no completions.
    pub completions: Vec<String>,
    /// Plain-text hover for the declaration under the cursor, if the
    /// cursor is on a known declaration or a use of one.
    pub hover: Option<String>,
    /// Byte range of the declaration name under the cursor.
    pub definition: Option<Range<usize>>,
    /// Signature of the call enclosing the cursor, when the callee is
    /// a known function declaration.
    pub signature: Option<Signature>,
}

/// A call signature with the parameter the cursor is currently in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signature {
    /// Rendered declaration, for example `add(a: int, b: int) -> int`.
    pub label: String,
    /// Rendered parameters in declaration order, for example
    /// `a: int` then `b: int`.
    pub parameters: Vec<String>,
    /// Zero-based index of the active parameter.
    pub active: usize,
}

/// Analyzes `text` at UTF-8 byte offset `cursor` (clamped to the text
/// and floored to a character boundary) and returns the F-A3 facts.
///
/// Diagnostics cover the whole buffer regardless of `cursor`. Query
/// facts use only what the recovered parse resolved: on an incomplete
/// buffer (a partial name, an unfinished call) the known declarations
/// still answer, while unknown names produce no hover, definition or
/// signature.
pub fn analyze(text: &str, cursor: usize) -> Analysis {
    let cursor = text.floor_char_boundary(cursor);
    let diagnostics = diagnostics(text);

    // Query facts: a second front-end pass over the recovered parse.
    // Resolution is resilient, so declarations survive later syntax
    // errors; type facts are only taken from a clean resolve, exactly
    // where the pipeline itself would type-check.
    let mut sources = SourceMap::new();
    let source_id = sources.add_file("<editor>", text.to_owned());
    let file = sources
        .file(source_id)
        .expect("freshly added editor buffer")
        .clone();
    let lexed = lex(&file);
    let parsed = parse(&lexed.tokens);
    let resolved = resolve_module(&parsed.module);
    let resolution = &resolved.resolution;
    let info = if !parsed.has_errors() && !resolved.has_errors() {
        Some(check_module(&parsed.module, resolution).info)
    } else {
        None
    };

    let completions = completions_at(text, cursor, &parsed, resolution);
    let (hover, definition) =
        hover_and_definition_at(text, &parsed, resolution, info.as_ref(), cursor);
    let signature = signature_at_cursor(
        text,
        &lexed.tokens,
        &parsed,
        resolution,
        info.as_ref(),
        cursor,
    );

    Analysis {
        diagnostics,
        completions,
        hover,
        definition,
        signature,
    }
}

/// Check a full replacement without computing unused cursor facts.
pub fn diagnostics(text: &str) -> Vec<Diagnostic> {
    let mut sources = SourceMap::new();
    let id = sources.add_file("<editor>", text.to_owned());
    crate::pipeline::analyze_loaded(sources, id).diagnostics
}

/// Returns the source slice for `span`, or an empty string when the
/// span does not lie inside `text` (defensive; editor spans come from
/// this very buffer).
fn slice_span(text: &str, span: SourceSpan) -> &str {
    text.get(span.start()..span.end()).unwrap_or("")
}

/// Returns the identifier characters immediately before `cursor`.
fn identifier_prefix(text: &str, cursor: usize) -> &str {
    let bytes = text.as_bytes();
    let mut start = cursor;
    while start > 0 && (bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'_') {
        start -= 1;
    }
    &text[start..cursor]
}

/// Computes the completion names in scope at `cursor`.
fn completions_at(
    text: &str,
    cursor: usize,
    parsed: &ParseResult,
    resolution: &Resolution,
) -> Vec<String> {
    let module = &parsed.module;
    let prefix = identifier_prefix(text, cursor);
    let prefix_start = cursor - prefix.len();
    // After a `.` the cursor wants a member, not a bare declaration;
    // offering bare names there would leak unrelated declarations.
    if prefix_start > 0 && text.as_bytes()[prefix_start - 1] == b'.' {
        return Vec::new();
    }
    let mut names: Vec<String> = Vec::new();
    for id in visible_symbol_ids(module, resolution, cursor) {
        let Some(symbol) = resolution.symbols().get(id) else {
            continue;
        };
        if !prefix.is_empty() && !symbol.name.starts_with(prefix) {
            continue;
        }
        if !names.contains(&symbol.name) {
            names.push(symbol.name.clone());
        }
    }
    names
}

/// Finds the declaration under `cursor`, if any, and renders its hover
/// text and definition range.
fn hover_and_definition_at(
    text: &str,
    parsed: &ParseResult,
    resolution: &Resolution,
    info: Option<&TypeInfo>,
    cursor: usize,
) -> (Option<String>, Option<Range<usize>>) {
    let Some(symbol) = symbol_at_cursor(parsed, resolution, info, cursor) else {
        return (None, None);
    };
    let definition = symbol
        .span
        .and_then(|span| (span.end() <= text.len()).then(|| span.start()..span.end()));
    (
        hover_for_symbol(symbol, text, parsed, resolution, info),
        definition,
    )
}

/// Returns the symbol recorded for the identifier containing `cursor`
/// (the end offset still counts as on the identifier), if the resolver
/// recorded one at all. Method names in calls have no resolver record,
/// so they resolve through the checked call target instead.
fn symbol_at_cursor<'a>(
    parsed: &ParseResult,
    resolution: &'a Resolution,
    info: Option<&TypeInfo>,
    cursor: usize,
) -> Option<&'a Symbol> {
    if let Some(symbol) = resolution
        .names()
        .iter()
        .rev()
        .find(|name| name.span.start() <= cursor && cursor <= name.span.end())
        .and_then(|name| resolution.symbols().get(name.symbol))
    {
        return Some(symbol);
    }
    let call_span = method_call_span_at_cursor(&parsed.module, cursor)?;
    let symbol_id = info?.method_target(call_span)?;
    resolution.symbols().get(symbol_id)
}

/// Renders the hover text for one known declaration.
fn hover_for_symbol(
    symbol: &Symbol,
    text: &str,
    parsed: &ParseResult,
    resolution: &Resolution,
    info: Option<&TypeInfo>,
) -> Option<String> {
    match symbol.kind {
        SymbolKind::Function | SymbolKind::Method => {
            declared_signature(parsed, text, symbol, true).map(|signature| signature.label)
        }
        SymbolKind::Builtin => Some(match symbol.name.as_str() {
            "print" => "print(value) -> void".to_owned(),
            other => other.to_owned(),
        }),
        SymbolKind::Struct => Some(format!("struct {}", symbol.name)),
        SymbolKind::Enum => Some(format!("enum {}", symbol.name)),
        SymbolKind::Module => Some(format!(
            "module {}",
            resolution
                .import_path(symbol.id)
                .unwrap_or_else(|| symbol.name.clone())
        )),
        SymbolKind::Parameter | SymbolKind::Local | SymbolKind::Result => {
            if let Some(info) = info
                && let Some(ty) = info.symbol_type(symbol.id)
            {
                let rendered = render_type(ty, resolution, info);
                if rendered != "<error>" {
                    return Some(format!("{}: {}", symbol.name, rendered));
                }
            }
            if symbol.kind == SymbolKind::Parameter
                && let Some(decl_span) = symbol.span
                && let Some(rendered) = parameter_declaration(parsed, text, decl_span)
            {
                return Some(rendered);
            }
            Some(symbol.name.clone())
        }
    }
}

/// Renders one parameter declaration (`name: type`, with its ownership
/// modifier) by declaration span, without checked types.
fn parameter_declaration(
    parsed: &ParseResult,
    text: &str,
    decl_span: SourceSpan,
) -> Option<String> {
    for function in parsed.module.functions.iter().chain(
        parsed
            .module
            .structs
            .iter()
            .flat_map(|structure| structure.methods.iter()),
    ) {
        for param in &function.params {
            if param.name.span == decl_span {
                return Some(format!(
                    "{}{}: {}",
                    param.mode.modifier(),
                    param.name.name,
                    slice_span(text, param.ty.span)
                ));
            }
        }
    }
    None
}

/// Renders a checked type readably: canonical names for primitives and
/// compiler-known `Option`/`Result`, declaration names for nominal
/// types, and the element type recursively for arrays.
fn render_type(ty: Type, resolution: &Resolution, info: &TypeInfo) -> String {
    if let Some(canonical) = info.canonical_type_of(ty) {
        return canonical.display_name();
    }
    match ty {
        Type::Primitive(_)
        | Type::Arguments
        | Type::ProcessOutput
        | Type::JsonValue
        | Type::Error => ty.name(),
        Type::Struct(symbol) | Type::Enum(symbol) => resolution
            .symbols()
            .get(symbol)
            .map(|symbol| symbol.name.clone())
            .unwrap_or_else(|| ty.name()),
        Type::Array { element, length } => {
            format!(
                "[{}; {length}]",
                render_type(element.to_type(), resolution, info)
            )
        }
    }
}

/// Renders the signature of the function or method declaration whose
/// name span is the symbol's declaration span, from the declaration's
/// own spelling, so it answers even when type checking could not run.
fn declared_signature(
    parsed: &ParseResult,
    text: &str,
    symbol: &Symbol,
    hover: bool,
) -> Option<Signature> {
    let decl_span = symbol.span?;
    for function in parsed.module.functions.iter().chain(
        parsed
            .module
            .structs
            .iter()
            .flat_map(|structure| structure.methods.iter()),
    ) {
        if function.name.span != decl_span {
            continue;
        }
        let mut parameters: Vec<String> = Vec::with_capacity(function.params.len());
        for param in &function.params {
            parameters.push(format!(
                "{}{}: {}",
                param.mode.modifier(),
                param.name.name,
                slice_span(text, param.ty.span)
            ));
        }
        // The label names the receiver for a method; the parameter
        // list (and therefore the active index) counts only the
        // explicit call arguments.
        let mut label_parameters: Vec<String> = Vec::new();
        if let Some(receiver) = &function.receiver {
            label_parameters.push(slice_span(text, receiver.span).to_owned());
        }
        label_parameters.extend(parameters.iter().cloned());
        let return_type = function
            .return_type
            .as_ref()
            .map(|return_type| slice_span(text, return_type.span).to_owned())
            .unwrap_or_else(|| "void".to_owned());
        let mut label = format!(
            "{}({}) -> {}",
            function.name.name,
            label_parameters.join(", "),
            return_type
        );
        if hover {
            for clause in &function.contracts {
                label.push('\n');
                label.push_str(slice_span(text, clause.span));
            }
        }
        return Some(Signature {
            label,
            parameters,
            active: 0,
        });
    }
    None
}

/// Returns the signature for a callee symbol: a declared function or
/// method, or the `print` builtin. Anything else (a local binding
/// shadowing a function name, an unknown name) has no signature.
fn signature_for_symbol(symbol: &Symbol, text: &str, parsed: &ParseResult) -> Option<Signature> {
    match symbol.kind {
        SymbolKind::Function | SymbolKind::Method => {
            declared_signature(parsed, text, symbol, false)
        }
        SymbolKind::Builtin if symbol.name == "print" => Some(Signature {
            label: "print(value) -> void".to_owned(),
            parameters: vec!["value".to_owned()],
            active: 0,
        }),
        _ => None,
    }
}

/// Removes the innermost open frame for a closing delimiter from the
/// token-index stack, discarding any frames opened inside it.
fn close_frame(stack: &mut Vec<usize>, tokens: &[Token], paren: bool) {
    let opening = if paren {
        TokenKind::LParen
    } else {
        TokenKind::LBracket
    };
    if let Some(position) = stack
        .iter()
        .rposition(|&index| tokens[index].kind == opening)
    {
        stack.truncate(position);
    }
}

/// Returns the index of the last significant token before `bound`.
fn previous_significant(tokens: &[Token], bound: usize) -> Option<usize> {
    let mut index = bound;
    while index > 0 {
        index -= 1;
        match tokens[index].kind {
            TokenKind::Newline | TokenKind::Indent | TokenKind::Dedent => {}
            _ => return Some(index),
        }
    }
    None
}

/// Finds the known call enclosing `cursor` from the token stream, so
/// an unfinished call (`add(2, ` at end of buffer) still resolves.
/// The active parameter is the number of commas at the call's own
/// nesting depth before the cursor, clamped to the declared arity.
fn signature_at_cursor(
    text: &str,
    tokens: &[Token],
    parsed: &ParseResult,
    resolution: &Resolution,
    info: Option<&TypeInfo>,
    cursor: usize,
) -> Option<Signature> {
    // Pass 1: the innermost unmatched `(` before the cursor.
    let mut stack: Vec<usize> = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        if token.span.start() >= cursor {
            break;
        }
        match token.kind {
            TokenKind::LParen | TokenKind::LBracket => stack.push(index),
            TokenKind::RParen => close_frame(&mut stack, tokens, true),
            TokenKind::RBracket => close_frame(&mut stack, tokens, false),
            _ => {}
        }
    }
    // The innermost unmatched `(` that follows a callee name; grouping
    // parentheses inside an argument are skipped over.
    let target = stack.iter().rev().copied().find(|&index| {
        tokens[index].kind == TokenKind::LParen
            && previous_significant(tokens, index)
                .is_some_and(|prev| matches!(tokens[prev].kind, TokenKind::Identifier(_)))
    })?;

    // Pass 2: commas at the target paren's own depth before the cursor.
    let mut active = 0usize;
    let mut depth = 0usize;
    for token in &tokens[target + 1..] {
        if token.span.start() >= cursor {
            break;
        }
        match token.kind {
            TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth += 1,
            TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                if depth == 0 {
                    break;
                }
                depth -= 1;
            }
            TokenKind::Comma if depth == 0 => active += 1,
            TokenKind::Eof => break,
            _ => {}
        }
    }

    let callee_index = previous_significant(tokens, target)?;
    let callee_name = match &tokens[callee_index].kind {
        TokenKind::Identifier(name) => name.clone(),
        _ => return None,
    };
    let preceding = previous_significant(tokens, callee_index);
    let is_member = preceding.is_some_and(|index| tokens[index].kind == TokenKind::Dot);
    // A declaration's own parameter list (`fn name(`) is not a call.
    if preceding.is_some_and(|index| tokens[index].kind.is_keyword(Keyword::Fn)) {
        return None;
    }

    let symbol_id = if is_member {
        let call_span = method_call_span_for_field(&parsed.module, tokens[callee_index].span)?;
        info?.method_target(call_span)?
    } else {
        let mut symbol_id = resolution.symbol_at(tokens[callee_index].span);
        if symbol_id.is_none() {
            // The callee may be unrecorded when recovery dropped the use;
            // accept only an exact in-scope function declaration.
            symbol_id = visible_symbol_ids(&parsed.module, resolution, cursor)
                .into_iter()
                .find(|&id| {
                    resolution.symbols().get(id).is_some_and(|symbol| {
                        symbol.name == callee_name && symbol.kind == SymbolKind::Function
                    })
                });
        }
        symbol_id?
    };
    let symbol = resolution.symbols().get(symbol_id)?;
    let mut signature = signature_for_symbol(symbol, text, parsed)?;
    signature.active = if signature.parameters.is_empty() {
        0
    } else {
        active.min(signature.parameters.len() - 1)
    };
    Some(signature)
}
