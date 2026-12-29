//! The `yom fmt` command (DX.08): format one source file in place.
//!
//! The file is read through a [`SourceMap`] so loading failures reuse
//! the ordinary source diagnostics (`E0100`-`E0102`). Formatting and
//! token verification happen in `yom_driver::formatter` before
//! anything is written: a file that does not lex or parse is reported
//! with the compiler's own diagnostics (recovered through
//! `check_file`, which stops at the same lex/parse stages) and its
//! bytes are left untouched. `--check` never writes; it reports a
//! mismatch with exit code 1 (a plain stderr line in human mode, the
//! usual empty diagnostics envelope in JSON mode). An already
//! formatted file is not rewritten, so its contents and timestamp are
//! preserved.

use std::path::Path;

use yom_diagnostics::{Diagnostic, DiagnosticCode};
use yom_driver::check_file;
use yom_source::SourceMap;

use super::{ExitCode, Outcome, diagnostic_exit, has_error_severity};

pub(super) fn run_fmt(source: &Path, check: bool, json: bool) -> Outcome {
    let mut sources = SourceMap::new();
    let text = match sources.load_file(source) {
        Ok(id) => match sources.file(id) {
            Some(file) => file.text().to_owned(),
            None => {
                return Outcome::Diagnostics {
                    diagnostics: vec![Diagnostic::error(
                        DiagnosticCode::CODEGEN_ERROR,
                        "internal compiler error: source map lost the freshly loaded file",
                    )],
                    sources: SourceMap::new(),
                    json,
                    exit: ExitCode::Internal.code(),
                };
            }
        },
        Err(error) => {
            return Outcome::Diagnostics {
                diagnostics: vec![Diagnostic::from_source_error(&error)],
                sources: SourceMap::new(),
                json,
                exit: ExitCode::UserError.code(),
            };
        }
    };

    let formatted = match yom_driver::formatter::format_source(&text) {
        Ok(formatted) => formatted,
        Err(message) => return format_error_outcome(source, &message, json),
    };

    if check {
        if formatted == text {
            return success_outcome(json);
        }
        return needs_formatting_outcome(source, json);
    }
    if formatted == text {
        return success_outcome(json);
    }
    if let Err(error) = std::fs::write(source, &formatted) {
        return Outcome::Diagnostics {
            diagnostics: vec![Diagnostic::error(
                DiagnosticCode::SOURCE_READ_FAILED,
                format!(
                    "cannot write formatted file `{}`: {error}",
                    source.display()
                ),
            )],
            sources: SourceMap::new(),
            json,
            exit: ExitCode::UserError.code(),
        };
    }
    success_outcome(json)
}

fn format_error_outcome(source: &Path, message: &str, json: bool) -> Outcome {
    if message.starts_with("internal compiler error") {
        return Outcome::Diagnostics {
            diagnostics: vec![Diagnostic::error(
                DiagnosticCode::CODEGEN_ERROR,
                message.to_owned(),
            )],
            sources: SourceMap::new(),
            json,
            exit: ExitCode::Internal.code(),
        };
    }
    // The formatter refuses only at the lex/parse stages, where the
    // ordinary pipeline produces the same diagnostics with this file's
    // own path and source map.
    let outcome = check_file(source);
    if has_error_severity(&outcome.diagnostics) {
        return Outcome::Diagnostics {
            diagnostics: outcome.diagnostics,
            sources: outcome.sources,
            json,
            exit: diagnostic_exit(outcome.internal),
        };
    }
    Outcome::Diagnostics {
        diagnostics: vec![Diagnostic::error(
            DiagnosticCode::SYNTAX_ERROR,
            message.to_owned(),
        )],
        sources: SourceMap::new(),
        json,
        exit: ExitCode::UserError.code(),
    }
}

fn success_outcome(json: bool) -> Outcome {
    if json {
        Outcome::Diagnostics {
            diagnostics: Vec::new(),
            sources: SourceMap::new(),
            json: true,
            exit: ExitCode::Success.code(),
        }
    } else {
        Outcome::Stdout {
            text: String::new(),
            exit: ExitCode::Success.code(),
        }
    }
}

fn needs_formatting_outcome(source: &Path, json: bool) -> Outcome {
    if json {
        Outcome::Diagnostics {
            diagnostics: Vec::new(),
            sources: SourceMap::new(),
            json: true,
            exit: ExitCode::UserError.code(),
        }
    } else {
        Outcome::Stderr {
            text: format!(
                "needs formatting: `{}`; run `yom fmt {}` to format it\n",
                source.display(),
                source.display()
            ),
            exit: ExitCode::UserError.code(),
        }
    }
}
