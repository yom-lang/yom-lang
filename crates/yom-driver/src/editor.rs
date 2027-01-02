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

mod identity;
pub mod project;

use std::collections::{HashMap, VecDeque};
use std::ops::Range;
use std::path::PathBuf;

use yom_diagnostics::Diagnostic;
use yom_lexer::{Keyword, Token, TokenKind, lex};
use yom_parser::{ParseResult, parse};
use yom_resolve::{
    Resolution, Symbol, SymbolId, SymbolKind, TrustedPrivateOp, method_call_span_at_cursor,
    method_call_span_for_field, resolve_module, visible_symbol_ids,
};
use yom_source::{SourceFile, SourceId, SourceMap, SourceSpan};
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
        &|_| None,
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

/// The result of one project-aware workspace query.
///
/// `analysis` is the ordinary single-buffer fact set for the target
/// document, except its diagnostics cover the target only (see
/// [`analyze_workspace`]) and its `definition` stays a target-local
/// range. `definition` here is the authoritative navigation
/// target -- canonical path of the defining file, that file's
/// effective text, and the byte range inside it -- including
/// target-local definitions. `related` carries, per diagnostic
/// index, the relocated labels the client needs (closed
/// dependencies' original spans and secondary labels), each with
/// its own file's path and text for UTF-16 conversion.
#[derive(Clone, Debug)]
pub struct WorkspaceAnalysis {
    /// Facts and diagnostics belonging to the queried buffer.
    pub analysis: Analysis,
    /// Definition path, effective source and UTF-8 name range.
    pub definition: Option<(PathBuf, String, Range<usize>)>,
    /// Diagnostic index, original path, source, UTF-8 range and label message.
    pub related: Vec<RelatedLabel>,
}

/// Analyzes an open document inside a trusted project graph.
///
/// `roots` are the client-granted trusted roots (absolute local
/// workspace folders; an empty or malformed grant authorizes
/// nothing). `documents` are the open documents as
/// `(path, text, version)`; `target` indexes into it and `cursor`
/// is a UTF-8 byte offset in that document. Returns `None` when
/// the query is not project-authorized -- no/unknown grant, a
/// network or escaping path, a malformed manifest, or a target
/// that is not a selected package entry -- meaning the caller
/// falls back to buffer-only [`analyze`]. Client generation
/// staleness is the caller's concern; this call builds one fresh
/// graph synchronously and answers from it.
///
/// Diagnostics cover the target only. A diagnostic whose primary
/// span sits in a *closed* dependency (not among `documents`) is
/// anchored on the import statement in the target that reaches it,
/// with the original dependency span in `related`; a diagnostic in
/// an open dependency is left to that document's own query. Every
/// secondary label is relocated into `related` with its own
/// file's text. Imported-call facts (hover, signature, definition)
/// resolve through the resolver's external placeholders to the
/// exporter's own declaration; placeholders are filtered out of
/// bare completions.
pub fn analyze_workspace(
    roots: &[PathBuf],
    documents: &[(PathBuf, String, i64)],
    target: usize,
    cursor: usize,
) -> Option<WorkspaceAnalysis> {
    let graph = crate::modules::load_trusted_graph(roots, documents, target).ok()?;
    let target_id = graph.entry_source_id;
    let nodes = graph.nodes;
    let edges = graph.edges;
    let query_order = graph.query_order;
    let (target_path, target_text) = {
        let node = nodes.iter().find(|node| node.source_id == target_id)?;
        (node.canonical_path.clone()?, node.text.clone())
    };
    let cursor = target_text.floor_char_boundary(cursor);

    let mut checked = None;
    let raw_diagnostics = if !graph.load_diagnostics.is_empty() {
        graph.load_diagnostics
    } else {
        let crate::modules::LoadedGraph {
            sources,
            entry_parsed,
            modules,
            protected_paths,
            ..
        } = graph;
        crate::pipeline::analyze_graph_for_query(
            sources,
            &entry_parsed,
            modules,
            protected_paths,
            Some(&mut checked),
        )
        .diagnostics
    };
    let (diagnostics, related) =
        anchor_workspace_diagnostics(raw_diagnostics, target_id, &nodes, &edges);

    let inputs = workspace_query_inputs(&nodes, &query_order);
    if inputs.is_empty() {
        return None;
    }
    let query = crate::pipeline::prepare_query_modules(inputs);
    let target_query = query.iter().find(|module| module.source_id == target_id)?;
    let resolution = &target_query.resolution;
    let info = checked.as_ref().map(|(_, info)| info);
    let graph_resolution = checked.as_ref().map_or(resolution, |(graph, _)| graph);

    let target_file = SourceFile::new(
        target_id,
        target_path.display().to_string(),
        target_text.clone(),
    );
    let target_lexed = lex(&target_file);
    let completions =
        identity::member_completions(&query, target_query, info, &target_lexed.tokens, cursor)
            .unwrap_or_else(|| {
                completions_at(&target_text, cursor, &target_query.parsed, resolution)
            });

    let cursor_symbol = symbol_id_at_cursor(&target_query.parsed, resolution, info, cursor);
    let projection = identity::projection(
        &query,
        target_query,
        graph_resolution,
        info,
        &target_lexed.tokens,
        cursor,
    );
    let (hover, definition, workspace_definition) =
        if let Some((label, path, text, range)) = projection {
            (
                Some(label),
                (path == target_path).then(|| range.clone()),
                Some((path, text, range)),
            )
        } else {
            match cursor_symbol {
                Some(symbol_id) if resolution.external_function(symbol_id).is_some() => (
                    exporter_signature(&query, resolution, symbol_id, true)
                        .map(|signature| signature.label),
                    None,
                    exporter_definition(&query, resolution, symbol_id),
                ),
                _ => {
                    let (hover, definition) = hover_and_definition_at(
                        &target_text,
                        &target_query.parsed,
                        resolution,
                        info,
                        cursor,
                    );
                    let workspace_definition = definition
                        .clone()
                        .map(|range| (target_path.clone(), target_text.clone(), range));
                    (hover, definition, workspace_definition)
                }
            }
        };

    let external_signature = |placeholder: SymbolId| {
        exporter_signature(&query, resolution, placeholder, false)
            .or_else(|| identity::method_signature(&query, graph_resolution, placeholder, false))
    };
    let signature = signature_at_cursor(
        &target_text,
        &target_lexed.tokens,
        &target_query.parsed,
        resolution,
        info,
        cursor,
        &external_signature,
    );

    Some(WorkspaceAnalysis {
        analysis: Analysis {
            diagnostics,
            completions,
            hover,
            definition,
            signature,
        },
        definition: workspace_definition,
        related,
    })
}

/// Finds the import statement in the target that reaches `source`
/// through the graph's import edges, breadth-first in declaration
/// order. Returns that first hop's span (which lives in the
/// target), or `None` when the target cannot reach the source.
fn import_anchor(
    edges: &[crate::modules::GraphEdge],
    target_id: SourceId,
    source_id: SourceId,
) -> Option<SourceSpan> {
    if target_id == source_id {
        return None;
    }
    let mut root_anchor: HashMap<SourceId, SourceSpan> = HashMap::new();
    let mut seen: Vec<SourceId> = vec![target_id];
    let mut queue: VecDeque<SourceId> = VecDeque::from([target_id]);
    while let Some(current) = queue.pop_front() {
        for edge in edges.iter().filter(|edge| edge.importer == current) {
            if seen.contains(&edge.imported) {
                continue;
            }
            seen.push(edge.imported);
            let anchor = if current == target_id {
                edge.span
            } else {
                root_anchor[&current]
            };
            root_anchor.insert(edge.imported, anchor);
            if edge.imported == source_id {
                return Some(anchor);
            }
            queue.push_back(edge.imported);
        }
    }
    None
}

/// A source-specific label associated with a workspace diagnostic.
pub type RelatedLabel = (usize, PathBuf, String, Range<usize>, String);

/// Filters raw graph diagnostics to the target, anchoring closed
/// dependencies and relocating every label with its own text.
fn anchor_workspace_diagnostics(
    raw: Vec<Diagnostic>,
    target_id: SourceId,
    nodes: &[crate::modules::GraphNode],
    edges: &[crate::modules::GraphEdge],
) -> (Vec<Diagnostic>, Vec<RelatedLabel>) {
    let mut diagnostics: Vec<Diagnostic> = Vec::new();
    let mut related = Vec::new();
    for mut diagnostic in raw {
        let mut anchored: Option<SourceSpan> = None;
        if let Some(span) = diagnostic.span.filter(|span| span.file() != target_id) {
            let Some(node) = nodes.iter().find(|node| node.source_id == span.file()) else {
                continue;
            };
            if node.open {
                // Published by that document's own query.
                continue;
            }
            let Some(anchor) = import_anchor(edges, target_id, span.file()) else {
                continue;
            };
            anchored = Some(span);
            diagnostic.span = Some(anchor);
        }
        let index = diagnostics.len();
        if let Some(span) = anchored
            && let Some(node) = nodes.iter().find(|node| node.source_id == span.file())
            && let Some(path) = &node.canonical_path
        {
            related.push((
                index,
                path.clone(),
                node.text.clone(),
                span.start()..span.end(),
                diagnostic.message.clone(),
            ));
        }
        for label in &diagnostic.related {
            if let Some(span) = label.span
                && let Some(node) = nodes.iter().find(|node| node.source_id == span.file())
                && let Some(path) = &node.canonical_path
            {
                related.push((
                    index,
                    path.clone(),
                    node.text.clone(),
                    span.start()..span.end(),
                    label.message.clone(),
                ));
            }
        }
        diagnostics.push(diagnostic);
    }
    (diagnostics, related)
}

/// Re-parses the captured graph nodes in dependency-first order
/// for resilient query preparation.
fn workspace_query_inputs(
    nodes: &[crate::modules::GraphNode],
    query_order: &[SourceId],
) -> Vec<crate::pipeline::QueryModuleInput> {
    let mut inputs = Vec::with_capacity(query_order.len());
    for source_id in query_order {
        let Some(node) = nodes.iter().find(|node| node.source_id == *source_id) else {
            continue;
        };
        let display = node
            .canonical_path
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| node.path.join("."));
        let file = SourceFile::new(*source_id, display, node.text.clone());
        let lexed = lex(&file);
        let parsed = parse(&lexed.tokens);
        let trusted_ops: &'static [TrustedPrivateOp] = if node.bundled {
            crate::modules::BUNDLED_MODULES
                .iter()
                .find(|module| module.path == node.path.as_slice())
                .map(|module| module.trusted_ops)
                .unwrap_or(&[])
        } else {
            &[]
        };
        inputs.push(crate::pipeline::QueryModuleInput {
            source_id: *source_id,
            identity: node.identity.clone(),
            path: node.path.clone(),
            bundled: node.bundled,
            trusted_ops,
            canonical_path: node.canonical_path.clone(),
            text: node.text.clone(),
            parsed,
        });
    }
    inputs
}

fn exporter_query<'a>(
    query: &'a [crate::pipeline::QueryModule],
    module_path: &[String],
) -> Option<&'a crate::pipeline::QueryModule> {
    query
        .iter()
        .find(|module| module.path.as_slice() == module_path)
}

/// Renders the exporter-side signature for one external placeholder
/// in the target resolution, from the exporter's own declaration.
fn exporter_signature(
    query: &[crate::pipeline::QueryModule],
    target_resolution: &Resolution,
    placeholder: SymbolId,
    hover: bool,
) -> Option<Signature> {
    let external = target_resolution.external_function(placeholder)?;
    let exporter = exporter_query(query, &external.module_path)?;
    let symbol = exporter.resolution.symbols().get(external.export_symbol)?;
    declared_signature(&exporter.parsed, &exporter.text, symbol, hover)
}

/// The exporter-side definition target for one external placeholder:
/// canonical path, exporter text, and declaration byte range.
fn exporter_definition(
    query: &[crate::pipeline::QueryModule],
    target_resolution: &Resolution,
    placeholder: SymbolId,
) -> Option<(PathBuf, String, Range<usize>)> {
    let external = target_resolution.external_function(placeholder)?;
    let exporter = exporter_query(query, &external.module_path)?;
    let symbol = exporter.resolution.symbols().get(external.export_symbol)?;
    let span = symbol.span?;
    let path = exporter.canonical_path.clone()?;
    (span.end() <= exporter.text.len())
        .then(|| (path, exporter.text.clone(), span.start()..span.end()))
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
        // Import placeholders are qualified-call targets, never
        // bare-name declarations in this module.
        if resolution.external_function(id).is_some() || resolution.conversion_family(id).is_some()
        {
            continue;
        }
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
    if resolution.conversion_family(symbol.id).is_some() {
        return (None, None);
    }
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
    symbol_id_at_cursor(parsed, resolution, info, cursor)
        .and_then(|symbol_id| resolution.symbols().get(symbol_id))
}

/// Returns the symbol recorded for the identifier containing
/// `cursor` (the end offset still counts as on the identifier), if
/// the resolver recorded one at all. Method names in calls have no
/// resolver record, so they resolve through the checked call
/// target instead.
fn symbol_id_at_cursor(
    parsed: &ParseResult,
    resolution: &Resolution,
    info: Option<&TypeInfo>,
    cursor: usize,
) -> Option<SymbolId> {
    if let Some(name) = resolution
        .names()
        .iter()
        .rev()
        .find(|name| name.span.start() <= cursor && cursor <= name.span.end())
    {
        return Some(name.symbol);
    }
    let call_span = method_call_span_at_cursor(&parsed.module, cursor)?;
    info?.method_target(call_span)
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
        SymbolKind::TraitMethod => None,
        SymbolKind::Builtin => Some(match symbol.name.as_str() {
            "print" => "print(value) -> void".to_owned(),
            other => other.to_owned(),
        }),
        SymbolKind::Struct => Some(format!("struct {}", symbol.name)),
        SymbolKind::Enum => Some(format!("enum {}", symbol.name)),
        SymbolKind::Trait => Some(format!("trait {}", symbol.name)),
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
        | Type::Child
        | Type::JsonValue
        | Type::Error => ty.name(),
        Type::Struct(symbol) | Type::Enum(symbol) => {
            let name = match ty {
                Type::Struct(_) => info.struct_by_symbol(symbol).map(|s| &s.name),
                _ => info.enum_by_symbol(symbol).map(|e| &e.name),
            };
            name.or_else(|| resolution.symbols().get(symbol).map(|s| &s.name))
                .cloned()
                .unwrap_or_else(|| ty.name())
        }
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
    for function in parsed
        .module
        .functions
        .iter()
        .chain(
            parsed
                .module
                .structs
                .iter()
                .flat_map(|structure| structure.methods.iter()),
        )
        .chain(
            parsed
                .module
                .impls
                .iter()
                .flat_map(|implementation| implementation.methods.iter()),
        )
    {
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
    external_signature: &dyn Fn(SymbolId) -> Option<Signature>,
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
        let method_symbol = method_call_span_for_field(&parsed.module, tokens[callee_index].span)
            .and_then(|call_span| info.and_then(|info| info.method_target(call_span)));
        match method_symbol {
            Some(symbol_id) => symbol_id,
            // A qualified module call (`qualifier.export(...)`) is
            // not a method call: its member span records the
            // resolver's external placeholder instead.
            None => resolution.symbol_at(tokens[callee_index].span)?,
        }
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
    let mut signature = match external_signature(symbol_id) {
        Some(signature) => signature,
        None => signature_for_symbol(resolution.symbols().get(symbol_id)?, text, parsed)?,
    };
    signature.active = if signature.parameters.is_empty() {
        0
    } else {
        active.min(signature.parameters.len() - 1)
    };
    Some(signature)
}

#[cfg(test)]
mod workspace_tests {
    use std::fs;

    #[test]
    fn failed_nested_import_still_prepares_dependencies_first() {
        let root = std::env::temp_dir().join(format!("yom-nested-{}", std::process::id()));
        let main = "import middle\nfn main():\n    print(1)\n";
        for (name, dependency, text) in [
            ("app", "middle", main),
            ("middle", "leaf", "import leaf\n"),
            ("leaf", "", "pub fn broken(:\n"),
        ] {
            let dir = root.join(name);
            fs::create_dir_all(&dir).unwrap();
            let mut manifest = format!(
                "schema_version = 1\n[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nentry = \"main.yom\"\n"
            );
            if !dependency.is_empty() {
                manifest.push_str(&format!(
                    "[dependencies]\n{dependency} = {{ path = \"../{dependency}\" }}\n"
                ));
            }
            fs::write(dir.join("yom.toml"), manifest).unwrap();
            fs::write(dir.join("main.yom"), text).unwrap();
        }
        let documents = [(root.join("app/main.yom"), main.to_owned(), 1)];
        let graph = crate::modules::load_trusted_graph(std::slice::from_ref(&root), &documents, 0)
            .expect("capture broken graph");
        fs::remove_dir_all(root).unwrap();
        assert!(!graph.load_diagnostics.is_empty());
        assert_eq!(graph.query_order.len(), 3);
        for (id, node) in graph.query_order.iter().zip(graph.nodes.iter().rev()) {
            assert_eq!(*id, node.source_id);
        }
    }

    /// The captured graph answers from its snapshot texts alone:
    /// after capture the disk fixtures are deleted, and the shared
    /// graph pipeline still checks the importer against the
    /// exporter's overlay text (distinct CRLF/emoji prefixes).
    #[test]
    fn captured_graph_survives_disk_deletion_and_uses_exporter_overlay() {
        let base = std::env::temp_dir().join(format!("yom-editor-capture-{}", std::process::id()));
        let app = base.join("app");
        let lib = base.join("lib");
        fs::create_dir_all(app.join("src")).expect("app dirs");
        fs::create_dir_all(lib.join("src")).expect("lib dirs");
        fs::write(
            app.join("yom.toml"),
            "schema_version = 1\n[package]\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"src/main.yom\"\n[dependencies]\narithmetic = { path = \"../lib\" }\n",
        )
        .expect("app manifest");
        fs::write(
            lib.join("yom.toml"),
            "schema_version = 1\n[package]\nname = \"arithmetic\"\nversion = \"0.1.0\"\nentry = \"src/lib.yom\"\n",
        )
        .expect("lib manifest");
        let app_text =
            "# app \u{1f600}\nimport arithmetic\n\nfn main():\n    print(arithmetic.answer(41))\n";
        let lib_disk = "pub fn answer() -> int:\n    return 1\n";
        let lib_overlay =
            "# lib \u{96ea}\r\npub fn answer(value: int) -> int:\r\n    return value\r\n";
        fs::write(app.join("src/main.yom"), app_text).expect("app source");
        fs::write(lib.join("src/lib.yom"), lib_disk).expect("lib source");

        let documents = vec![
            (app.join("src/main.yom"), app_text.to_owned(), 1),
            (lib.join("src/lib.yom"), lib_overlay.to_owned(), 7),
        ];
        let roots = vec![app.clone(), lib.clone()];
        let graph =
            crate::modules::load_trusted_graph(&roots, &documents, 0).expect("trusted graph loads");

        let lib_canonical = fs::canonicalize(lib.join("src/lib.yom")).expect("canonical lib");
        let captured = graph
            .nodes
            .iter()
            .find(|node| node.canonical_path.as_ref() == Some(&lib_canonical))
            .expect("lib node captured");
        assert_eq!(captured.text, lib_overlay, "overlay text is captured");
        assert!(captured.open);

        // Capture is complete; the disk fixtures may now vanish.
        fs::remove_dir_all(&base).expect("delete disk fixtures");

        let crate::modules::LoadedGraph {
            sources,
            entry_parsed,
            modules,
            protected_paths,
            ..
        } = graph;
        let outcome =
            crate::pipeline::analyze_graph(sources, &entry_parsed, modules, protected_paths);
        assert!(
            outcome.diagnostics.is_empty(),
            "importer checks against the captured overlay: {:?}",
            outcome.diagnostics
        );
        let _ = fs::remove_dir_all(&base);
    }
}
