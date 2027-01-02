//! Conversion families have no callable declaration until the operand is checked.

use super::*;
use crate::{ConversionMode, IntegerConversion};

// Preserve the original integer-family diagnostics even before the operand
// has a type. Only the resolved destination determines the diagnostic family.
fn conversion_label(family: u8) -> &'static str {
    if IntegerConversion::families()
        .nth(family.into())
        .is_some_and(|(destination, _)| destination.is_integer())
    {
        "integer conversion"
    } else {
        "numeric conversion"
    }
}

impl TypeInfo {
    /// Concrete conversion selected at a checked call site.
    pub fn conversion(&self, span: SourceSpan) -> Option<IntegerConversion> {
        self.conversions.get(&span).copied()
    }
}

impl TypeChecker<'_, '_> {
    pub(super) fn conversion_family(&self, callee: &Expr) -> Option<u8> {
        let ExprKind::Member { field, .. } = &callee.kind else {
            return None;
        };
        self.resolution
            .conversion_family(self.resolution.symbol_at(field.span)?)
    }

    pub(super) fn conversion_argument<'e>(
        &mut self,
        family: u8,
        args: &'e [Expr],
        span: SourceSpan,
        explicit: bool,
    ) -> Option<&'e Expr> {
        if explicit || args.len() != 1 {
            self.error(
                DiagnosticCode::INVALID_CALL,
                format!(
                    "{} takes one argument and no type arguments",
                    conversion_label(family)
                ),
                span,
            );
            return None;
        }
        if argument_mode(&args[0]) != ParamMode::Read {
            self.check_argument_mode(&args[0], ParamMode::Read, "value", conversion_label(family));
            return None;
        }
        Some(&args[0])
    }

    pub(super) fn nonconcrete_conversion(&mut self, family: u8, span: SourceSpan) {
        self.error(
            DiagnosticCode::INVALID_GENERIC,
            format!(
                "{} needs a concrete source type at definition",
                conversion_label(family)
            ),
            span,
        );
    }

    pub(super) fn select_conversion(
        &mut self,
        family: u8,
        source: Type,
        argument: SourceSpan,
        callee: SourceSpan,
        span: SourceSpan,
    ) -> Type {
        if source.is_error() {
            return Type::Error;
        }
        let Some((destination, mode)) = IntegerConversion::families().nth(family.into()) else {
            self.error(
                DiagnosticCode::INVALID_CALL,
                "unknown conversion family",
                callee,
            );
            return Type::Error;
        };
        let row = match source {
            Type::Primitive(p) => IntegerConversion::new(p, destination),
            _ => None,
        };
        let Some(row) = row else {
            let expected = if destination.is_integer() {
                "an integer"
            } else {
                "a number"
            };
            self.diagnostics.push(
                Diagnostic::error(
                    DiagnosticCode::TYPE_MISMATCH,
                    format!("expected {expected}, found `{}`", self.display_type(source)),
                )
                .with_span(argument)
                .with_related(RelatedDiagnostic::new(
                    conversion_label(family),
                    Some(callee),
                )),
            );
            return Type::Error;
        };
        if row.mode() != mode {
            let source = row.source();
            let member = IntegerConversion::member(destination, row.mode());
            let describe = |p: Primitive| match p.integer_range() {
                Some((lo, hi)) => format!("`{p}` [{lo}, {hi}]"),
                None => format!("`{p}`"),
            };
            self.diagnostics.push(
                Diagnostic::error(
                    DiagnosticCode::INVALID_OPERATION,
                    format!(
                        "converting {} to {} requires `convert.{member}`",
                        describe(source),
                        describe(destination)
                    ),
                )
                .with_span(callee)
                .with_related(RelatedDiagnostic::new("source operand", Some(argument))),
            );
            return Type::Error;
        }
        self.info.conversions.insert(span, row);
        let ty = Type::Primitive(destination);
        match mode {
            ConversionMode::Total => ty,
            ConversionMode::Checked => {
                let error = self.intern_compiler_nominal(row.error_kind(), span);
                self.intern_result(ty, error, span)
            }
        }
    }
}
