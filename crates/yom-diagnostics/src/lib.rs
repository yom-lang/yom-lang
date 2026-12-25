//! Structured compiler diagnostics and their human-readable and JSON output.
//!
//! # Diagnostic model
//!
//! A [`Diagnostic`] carries a stable [`DiagnosticCode`], a [`Severity`], a
//! primary message, an optional [`SourceSpan`](yom_source::SourceSpan),
//! related notes and suggested [`Fix`]es. Rendering is pure: callers pass the
//! diagnostics and a [`SourceMap`](yom_source::SourceMap) used to resolve
//! file names and line/column positions.
//!
//! # JSON output
//!
//! [`render_json`] emits the schema-version-1 envelope documented in
//! `docs/DIAGNOSTICS.md`:
//!
//! ```json
//! {"schema_version":1,"diagnostics":[{"code":"E2001","severity":"error","message":"use after move","span":{"file":"src/main.yom","start":42,"end":46},"related":[],"fixes":[]}]}
//! ```
//!
//! Details not fixed by the specification are Phase 0 proposals recorded in
//! `docs/phase-0/PLAN.md`: `severity` is `error`, `warning` or `note`; `span`
//! is an object or `null`; related entries are `{message,span}`; fixes are
//! `{message,span,replacement,applicability}`; output is compact UTF-8 JSON
//! with stable field order and a single trailing newline.

mod code;
mod diagnostic;
mod human;
mod json;

pub use code::DiagnosticCode;
pub use diagnostic::{Applicability, Diagnostic, Fix, RelatedDiagnostic, Severity};
pub use human::render_human;
pub use json::{DIAGNOSTIC_SCHEMA_VERSION, render_json};
