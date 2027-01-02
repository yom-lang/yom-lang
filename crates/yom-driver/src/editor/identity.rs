//! Project navigation uses checked graph targets and captured source text.
use super::*;
use crate::pipeline::QueryModule;

pub(super) fn method_signature(
    query: &[QueryModule],
    graph: &Resolution,
    target: SymbolId,
    hover: bool,
) -> Option<Signature> {
    let symbol = graph.symbols().get(target)?;
    let file = symbol.span?.file();
    let owner = query.iter().find(|module| module.source_id == file)?;
    declared_signature(&owner.parsed, &owner.text, symbol, hover)
}

pub(super) fn projection(
    query: &[QueryModule],
    entry: &QueryModule,
    graph: &Resolution,
    info: Option<&TypeInfo>,
    tokens: &[Token],
    cursor: usize,
) -> Option<(String, PathBuf, String, Range<usize>)> {
    let info = info?;
    let token = tokens.iter().find(|t| {
        matches!(t.kind, TokenKind::Identifier(_))
            && t.span.start() <= cursor
            && cursor <= t.span.end()
    })?;
    let (label, span) = if let Some((_, field)) = info.field_use(token.span) {
        let owner = query.iter().find(|m| m.source_id == field.span.file())?;
        let declaration = owner
            .parsed
            .module
            .structs
            .iter()
            .flat_map(|s| &s.fields)
            .find(|f| f.span == field.span)?;
        (
            format!("{}: {}", field.name, render_type(field.ty, graph, info)),
            declaration.name.span,
        )
    } else {
        let call = method_call_span_for_field(&entry.parsed.module, token.span)?;
        let target = info.method_target(call)?;
        let span = graph.symbols().get(target)?.span?;
        (method_signature(query, graph, target, true)?.label, span)
    };
    let owner = query.iter().find(|m| m.source_id == span.file())?;
    Some((
        label,
        owner.canonical_path.clone()?,
        owner.text.clone(),
        span.start()..span.end(),
    ))
}

pub(super) fn member_completions(
    query: &[QueryModule],
    entry: &QueryModule,
    info: Option<&TypeInfo>,
    tokens: &[Token],
    cursor: usize,
) -> Option<Vec<String>> {
    let prefix = identifier_prefix(&entry.text, cursor);
    let start = cursor - prefix.len();
    let dot = tokens
        .iter()
        .position(|t| t.kind == TokenKind::Dot && t.span.end() == start)?;
    let receiver = &tokens[previous_significant(tokens, dot)?];
    let symbol = entry.resolution.symbol_at(receiver.span);
    let mut names = Vec::new();
    if let Some(import) = symbol.and_then(|id| entry.resolution.import_for_symbol(id)) {
        let mut matches = query.iter().filter(|module| module.path == import.path);
        if let Some(owner) = matches.next()
            && matches.next().is_none()
        {
            names.extend(owner.exports.iter().map(|export| export.name.clone()));
        }
    } else if let Some(info) = info
        && let Some(ty) = info
            .expr_type(receiver.span)
            .or_else(|| info.symbol_type(symbol?))
    {
        if let Type::Struct(id) = ty
            && let Some(owner) = info.struct_by_symbol(id)
        {
            names.extend(owner.fields.iter().map(|field| field.name.clone()));
        }
        names.extend_from_slice(info.entry_methods(ty));
    }
    names.retain(|name| name.starts_with(prefix));
    names.sort();
    names.dedup();
    Some(names)
}
