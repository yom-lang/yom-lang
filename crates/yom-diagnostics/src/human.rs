use std::fmt::Write as _;

use yom_source::{SourceFile, SourceMap, SourceSpan};

use crate::Diagnostic;

/// Renders diagnostics in a human-readable format.
///
/// Each diagnostic starts with `severity[CODE]: message`. A diagnostic with a
/// span adds a `--> file:line:column` location; when the file is present in
/// `sources` the offending line and a `^` underline are shown. Related notes
/// render as `  = message` (with ` (file:line:column)` when located) and fixes
/// as `  = help: message`. Multiple diagnostics are separated by one blank
/// line. Returns an empty string when there are no diagnostics.
///
/// The human format is intended for people and may evolve; the diagnostic
/// codes it contains are stable.
pub fn render_human(diagnostics: &[Diagnostic], sources: &SourceMap) -> String {
    let mut output = String::new();
    for (index, diagnostic) in diagnostics.iter().enumerate() {
        if index > 0 {
            output.push('\n');
        }
        render_diagnostic(&mut output, diagnostic, sources);
    }
    output
}

fn render_diagnostic(output: &mut String, diagnostic: &Diagnostic, sources: &SourceMap) {
    let _ = writeln!(
        output,
        "{}[{}]: {}",
        diagnostic.severity, diagnostic.code, diagnostic.message
    );

    if let Some(span) = diagnostic.span {
        render_span(output, span, sources);
    }

    for related in &diagnostic.related {
        let _ = write!(output, "  = {}", related.message);
        if let Some(span) = related.span {
            let location = location(sources, span)
                .unwrap_or_else(|| format!("<unknown>:bytes {}..{}", span.start(), span.end()));
            let _ = write!(output, " ({location})");
        }
        output.push('\n');
    }

    for fix in &diagnostic.fixes {
        let _ = writeln!(output, "  = help: {}", fix.message);
    }
}

fn render_span(output: &mut String, span: SourceSpan, sources: &SourceMap) {
    let Some(file) = sources.file(span.file()) else {
        let _ = writeln!(
            output,
            "  --> <unknown>:bytes {}..{}",
            span.start(),
            span.end()
        );
        return;
    };

    let start = file.line_column(span.start());
    let end = file.line_column(span.end());
    let gutter_width = start.line.to_string().len();
    let gutter_pad = " ".repeat(gutter_width + 1);
    let _ = writeln!(
        output,
        "{gutter_pad}--> {}:{}:{}",
        file.name(),
        start.line,
        start.column
    );

    let Some(line_text) = file.line_text(start.line) else {
        return;
    };
    let _ = writeln!(output, "{gutter_pad}|");
    let _ = writeln!(
        output,
        "{:>width$} | {line_text}",
        start.line,
        width = gutter_width
    );

    let line_scalars = line_text.chars().count();
    // Clamp to the visible line so terminators (including CRLF's `\r\n`) do
    // not push the caret past the end of the rendered source line.
    let start_index = start.column.saturating_sub(1).min(line_scalars);
    let max_carets = line_scalars.saturating_sub(start_index).max(1);
    let caret_count = if end.line == start.line {
        end.column.saturating_sub(start.column).clamp(1, max_carets)
    } else {
        max_carets
    };
    let _ = writeln!(
        output,
        "{gutter_pad}| {}{}",
        " ".repeat(start_index),
        "^".repeat(caret_count)
    );
}

fn location(sources: &SourceMap, span: SourceSpan) -> Option<String> {
    let file: &SourceFile = sources.file(span.file())?;
    let position = file.line_column(span.start());
    Some(format!(
        "{}:{}:{}",
        file.name(),
        position.line,
        position.column
    ))
}
