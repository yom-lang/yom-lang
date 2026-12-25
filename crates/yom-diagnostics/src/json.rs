use serde::Serialize;
use serde::ser::{SerializeStruct, Serializer};
use yom_source::{SourceMap, SourceSpan};

use crate::{Diagnostic, Fix, RelatedDiagnostic};

/// Version of the machine-readable diagnostics envelope schema.
pub const DIAGNOSTIC_SCHEMA_VERSION: u32 = 1;

/// Renders diagnostics as a schema-version-1 JSON document.
///
/// The result is compact UTF-8 JSON followed by exactly one `\n`. Field order
/// is stable and follows the example in `docs/DIAGNOSTICS.md`:
/// `schema_version`, `diagnostics`; per diagnostic `code`, `severity`,
/// `message`, `span`, `related`, `fixes`. `span` is `{file,start,end}` or
/// `null` when the diagnostic has no source location. A span whose file is not
/// present in `sources` renders its file as `<unknown>` rather than failing.
pub fn render_json(diagnostics: &[Diagnostic], sources: &SourceMap) -> String {
    let envelope = Envelope {
        schema_version: DIAGNOSTIC_SCHEMA_VERSION,
        diagnostics: diagnostics
            .iter()
            .map(|diagnostic| JsonDiagnostic::new(diagnostic, sources))
            .collect(),
    };
    let mut output = serde_json::to_string(&envelope)
        .expect("serializing the diagnostics envelope to a String cannot fail");
    output.push('\n');
    output
}

struct Envelope<'a> {
    schema_version: u32,
    diagnostics: Vec<JsonDiagnostic<'a>>,
}

struct JsonDiagnostic<'a> {
    code: &'static str,
    severity: &'static str,
    message: &'a str,
    span: Option<JsonSpan<'a>>,
    related: Vec<JsonRelated<'a>>,
    fixes: Vec<JsonFix<'a>>,
}

struct JsonSpan<'a> {
    file: &'a str,
    start: usize,
    end: usize,
}

struct JsonRelated<'a> {
    message: &'a str,
    span: Option<JsonSpan<'a>>,
}

struct JsonFix<'a> {
    message: &'a str,
    span: JsonSpan<'a>,
    replacement: &'a str,
    applicability: &'static str,
}

impl<'a> JsonDiagnostic<'a> {
    fn new(diagnostic: &'a Diagnostic, sources: &'a SourceMap) -> Self {
        Self {
            code: diagnostic.code.as_str(),
            severity: diagnostic.severity.as_str(),
            message: &diagnostic.message,
            span: diagnostic.span.map(|span| JsonSpan::new(span, sources)),
            related: diagnostic
                .related
                .iter()
                .map(|related| JsonRelated::new(related, sources))
                .collect(),
            fixes: diagnostic
                .fixes
                .iter()
                .map(|fix| JsonFix::new(fix, sources))
                .collect(),
        }
    }
}

impl<'a> JsonSpan<'a> {
    fn new(span: SourceSpan, sources: &'a SourceMap) -> Self {
        let file = sources
            .file(span.file())
            .map_or("<unknown>", |source| source.name());
        Self {
            file,
            start: span.start(),
            end: span.end(),
        }
    }
}

impl<'a> JsonRelated<'a> {
    fn new(related: &'a RelatedDiagnostic, sources: &'a SourceMap) -> Self {
        Self {
            message: &related.message,
            span: related.span.map(|span| JsonSpan::new(span, sources)),
        }
    }
}

impl<'a> JsonFix<'a> {
    fn new(fix: &'a Fix, sources: &'a SourceMap) -> Self {
        Self {
            message: &fix.message,
            span: JsonSpan::new(fix.span, sources),
            replacement: &fix.replacement,
            applicability: fix.applicability.as_str(),
        }
    }
}

impl Serialize for Envelope<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut state = serializer.serialize_struct("DiagnosticsEnvelope", 2)?;
        state.serialize_field("schema_version", &self.schema_version)?;
        state.serialize_field("diagnostics", &self.diagnostics)?;
        state.end()
    }
}

impl Serialize for JsonDiagnostic<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut state = serializer.serialize_struct("Diagnostic", 6)?;
        state.serialize_field("code", &self.code)?;
        state.serialize_field("severity", &self.severity)?;
        state.serialize_field("message", &self.message)?;
        state.serialize_field("span", &self.span)?;
        state.serialize_field("related", &self.related)?;
        state.serialize_field("fixes", &self.fixes)?;
        state.end()
    }
}

impl Serialize for JsonSpan<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut state = serializer.serialize_struct("Span", 3)?;
        state.serialize_field("file", &self.file)?;
        state.serialize_field("start", &self.start)?;
        state.serialize_field("end", &self.end)?;
        state.end()
    }
}

impl Serialize for JsonRelated<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut state = serializer.serialize_struct("RelatedDiagnostic", 2)?;
        state.serialize_field("message", &self.message)?;
        state.serialize_field("span", &self.span)?;
        state.end()
    }
}

impl Serialize for JsonFix<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut state = serializer.serialize_struct("Fix", 4)?;
        state.serialize_field("message", &self.message)?;
        state.serialize_field("span", &self.span)?;
        state.serialize_field("replacement", &self.replacement)?;
        state.serialize_field("applicability", &self.applicability)?;
        state.end()
    }
}
