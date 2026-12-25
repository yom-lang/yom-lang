use std::fmt;
use std::io::ErrorKind;

use yom_source::{SourceError, SourceSpan};

use crate::DiagnosticCode;

/// Severity of a diagnostic.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Severity {
    /// The program or invocation is invalid.
    Error,
    /// The program is valid but suspicious or non-ideal.
    Warning,
    /// Additional information attached to another diagnostic.
    Note,
}

impl Severity {
    /// Returns the lowercase name used in human and JSON output.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Note => "note",
        }
    }
}

impl fmt::Display for Severity {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// How confidently a [`Fix`] can be applied.
///
/// A speculative repair must never be labelled `MachineApplicable`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Applicability {
    /// The replacement is mechanically determined and preserves intent.
    MachineApplicable,
    /// The replacement is a plausible repair that may need human review.
    MaybeIncorrect,
    /// The replacement requires additional input or judgement.
    Unspecified,
}

impl Applicability {
    /// Returns the snake_case name used in JSON output.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MachineApplicable => "machine_applicable",
            Self::MaybeIncorrect => "maybe_incorrect",
            Self::Unspecified => "unspecified",
        }
    }
}

impl fmt::Display for Applicability {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// A related message shown alongside a primary [`Diagnostic`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelatedDiagnostic {
    /// Human-readable explanation or secondary message.
    pub message: String,
    /// Optional source location of the related item.
    pub span: Option<SourceSpan>,
}

impl RelatedDiagnostic {
    /// Creates a related diagnostic with an optional source span.
    pub fn new(message: impl Into<String>, span: Option<SourceSpan>) -> Self {
        Self {
            message: message.into(),
            span,
        }
    }
}

/// A suggested replacement for a source span.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fix {
    /// Human-readable description of the fix.
    pub message: String,
    /// Span of the source text to replace.
    pub span: SourceSpan,
    /// Replacement text for `span`.
    pub replacement: String,
    /// Confidence that the replacement is correct.
    pub applicability: Applicability,
}

impl Fix {
    /// Creates a fix.
    pub fn new(
        message: impl Into<String>,
        span: SourceSpan,
        replacement: impl Into<String>,
        applicability: Applicability,
    ) -> Self {
        Self {
            message: message.into(),
            span,
            replacement: replacement.into(),
            applicability,
        }
    }
}

/// A structured compiler diagnostic.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    /// Stable diagnostic code.
    pub code: DiagnosticCode,
    /// Severity of the diagnostic.
    pub severity: Severity,
    /// Primary human-readable message.
    pub message: String,
    /// Primary source location, when the diagnostic refers to source text.
    pub span: Option<SourceSpan>,
    /// Related notes with optional source locations.
    pub related: Vec<RelatedDiagnostic>,
    /// Suggested replacements; never applied automatically by the renderer.
    pub fixes: Vec<Fix>,
}

impl Diagnostic {
    /// Creates a diagnostic with no span, related notes or fixes.
    pub fn new(code: DiagnosticCode, severity: Severity, message: impl Into<String>) -> Self {
        Self {
            code,
            severity,
            message: message.into(),
            span: None,
            related: Vec::new(),
            fixes: Vec::new(),
        }
    }

    /// Creates an error diagnostic.
    pub fn error(code: DiagnosticCode, message: impl Into<String>) -> Self {
        Self::new(code, Severity::Error, message)
    }

    /// Creates a warning diagnostic.
    pub fn warning(code: DiagnosticCode, message: impl Into<String>) -> Self {
        Self::new(code, Severity::Warning, message)
    }

    /// Creates a note diagnostic.
    pub fn note(code: DiagnosticCode, message: impl Into<String>) -> Self {
        Self::new(code, Severity::Note, message)
    }

    /// Attaches the primary source span.
    pub fn with_span(mut self, span: SourceSpan) -> Self {
        self.span = Some(span);
        self
    }

    /// Appends a related diagnostic.
    pub fn with_related(mut self, related: RelatedDiagnostic) -> Self {
        self.related.push(related);
        self
    }

    /// Appends a suggested fix.
    pub fn with_fix(mut self, fix: Fix) -> Self {
        self.fixes.push(fix);
        self
    }

    /// Converts a source loading error into a spanless diagnostic.
    ///
    /// File contents that failed to load are not available as source text, so
    /// the diagnostic carries the path and offset in its message and has no
    /// source span.
    pub fn from_source_error(error: &SourceError) -> Self {
        match error {
            SourceError::Io {
                path,
                kind,
                message,
            } => {
                let display = path.display();
                if *kind == ErrorKind::NotFound {
                    Self::error(
                        DiagnosticCode::SOURCE_NOT_FOUND,
                        format!("source file not found: `{display}`"),
                    )
                } else {
                    Self::error(
                        DiagnosticCode::SOURCE_READ_FAILED,
                        format!("cannot read source file `{display}`: {message}"),
                    )
                }
            }
            SourceError::InvalidUtf8 {
                path,
                valid_up_to,
                error_len,
            } => {
                let detail = match error_len {
                    Some(1) => format!("invalid byte at offset {valid_up_to}"),
                    Some(length) => {
                        format!("invalid {length}-byte sequence at offset {valid_up_to}")
                    }
                    None => format!("incomplete sequence at end of input, offset {valid_up_to}"),
                };
                Self::error(
                    DiagnosticCode::SOURCE_INVALID_UTF8,
                    format!(
                        "source file `{}` is not valid UTF-8 ({detail})",
                        path.display()
                    ),
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::ErrorKind;
    use std::path::PathBuf;

    use yom_source::{SourceError, SourceId, SourceSpan};

    use super::{Applicability, Diagnostic, Fix, RelatedDiagnostic, Severity};
    use crate::DiagnosticCode;

    fn span(start: usize, end: usize) -> SourceSpan {
        SourceSpan::from_bounds(SourceId::from_index(0), start, end).expect("valid bounds")
    }

    #[test]
    fn severity_names_are_lowercase() {
        assert_eq!(Severity::Error.as_str(), "error");
        assert_eq!(Severity::Warning.as_str(), "warning");
        assert_eq!(Severity::Note.as_str(), "note");
        assert_eq!(Severity::Error.to_string(), "error");
    }

    #[test]
    fn applicability_names_are_snake_case() {
        assert_eq!(
            Applicability::MachineApplicable.as_str(),
            "machine_applicable"
        );
        assert_eq!(Applicability::MaybeIncorrect.as_str(), "maybe_incorrect");
        assert_eq!(Applicability::Unspecified.as_str(), "unspecified");
        assert_eq!(Applicability::Unspecified.to_string(), "unspecified");
    }

    #[test]
    fn constructors_and_builders_populate_diagnostic() {
        let diagnostic = Diagnostic::error(DiagnosticCode::new("E2001"), "use after move")
            .with_span(span(42, 46))
            .with_related(RelatedDiagnostic::new(
                "value moved here",
                Some(span(10, 14)),
            ))
            .with_fix(Fix::new(
                "clone the value",
                span(42, 46),
                "value.clone()",
                Applicability::MaybeIncorrect,
            ));

        assert_eq!(diagnostic.code, DiagnosticCode::new("E2001"));
        assert_eq!(diagnostic.severity, Severity::Error);
        assert_eq!(diagnostic.message, "use after move");
        assert_eq!(diagnostic.span, Some(span(42, 46)));
        assert_eq!(diagnostic.related.len(), 1);
        assert_eq!(diagnostic.fixes.len(), 1);
        assert_eq!(diagnostic.fixes[0].replacement, "value.clone()");
        assert_eq!(
            diagnostic.fixes[0].applicability,
            Applicability::MaybeIncorrect
        );
    }

    #[test]
    fn warning_and_note_constructors_set_severity() {
        let warning = Diagnostic::warning(DiagnosticCode::new("W0001"), "unused value");
        let note = Diagnostic::note(DiagnosticCode::new("N0001"), "declared here");
        assert_eq!(warning.severity, Severity::Warning);
        assert_eq!(note.severity, Severity::Note);
        assert!(warning.span.is_none());
        assert!(warning.related.is_empty());
        assert!(warning.fixes.is_empty());
    }

    #[test]
    fn converts_missing_source_error() {
        let error = SourceError::Io {
            path: PathBuf::from("missing.yom"),
            kind: ErrorKind::NotFound,
            message: "file not found".to_owned(),
        };
        let diagnostic = Diagnostic::from_source_error(&error);
        assert_eq!(diagnostic.code, DiagnosticCode::SOURCE_NOT_FOUND);
        assert_eq!(diagnostic.severity, Severity::Error);
        assert_eq!(diagnostic.message, "source file not found: `missing.yom`");
        assert!(diagnostic.span.is_none());
    }

    #[test]
    fn converts_other_io_errors() {
        let error = SourceError::Io {
            path: PathBuf::from("secret.yom"),
            kind: ErrorKind::PermissionDenied,
            message: "permission denied".to_owned(),
        };
        let diagnostic = Diagnostic::from_source_error(&error);
        assert_eq!(diagnostic.code, DiagnosticCode::SOURCE_READ_FAILED);
        assert_eq!(
            diagnostic.message,
            "cannot read source file `secret.yom`: permission denied"
        );
    }

    #[test]
    fn converts_invalid_utf8_errors() {
        let error = SourceError::InvalidUtf8 {
            path: PathBuf::from("bad.yom"),
            valid_up_to: 17,
            error_len: Some(1),
        };
        let diagnostic = Diagnostic::from_source_error(&error);
        assert_eq!(diagnostic.code, DiagnosticCode::SOURCE_INVALID_UTF8);
        assert_eq!(
            diagnostic.message,
            "source file `bad.yom` is not valid UTF-8 (invalid byte at offset 17)"
        );
        assert!(diagnostic.span.is_none());
    }

    #[test]
    fn describes_multi_byte_invalid_utf8_sequences() {
        let error = SourceError::InvalidUtf8 {
            path: PathBuf::from("bad.yom"),
            valid_up_to: 4,
            error_len: Some(3),
        };
        let diagnostic = Diagnostic::from_source_error(&error);
        assert_eq!(diagnostic.code, DiagnosticCode::SOURCE_INVALID_UTF8);
        assert_eq!(
            diagnostic.message,
            "source file `bad.yom` is not valid UTF-8 (invalid 3-byte sequence at offset 4)"
        );
    }

    #[test]
    fn describes_incomplete_utf8_sequences() {
        let error = SourceError::InvalidUtf8 {
            path: PathBuf::from("bad.yom"),
            valid_up_to: 1,
            error_len: None,
        };
        let diagnostic = Diagnostic::from_source_error(&error);
        assert_eq!(diagnostic.code, DiagnosticCode::SOURCE_INVALID_UTF8);
        assert_eq!(
            diagnostic.message,
            "source file `bad.yom` is not valid UTF-8 (incomplete sequence at end of input, offset 1)"
        );
    }
}
