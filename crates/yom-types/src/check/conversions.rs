//! Conversion families have no callable declaration until the operand is checked.

use super::*;
use crate::{ConversionMode, IntegerConversion};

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
        args: &'e [Expr],
        span: SourceSpan,
        explicit: bool,
    ) -> Option<&'e Expr> {
        if explicit || args.len() != 1 {
            self.error(
                DiagnosticCode::INVALID_CALL,
                "numeric conversion takes one argument and no type arguments",
                span,
            );
            return None;
        }
        if argument_mode(&args[0]) != ParamMode::Read {
            self.check_argument_mode(&args[0], ParamMode::Read, "value", "numeric conversion");
            return None;
        }
        Some(&args[0])
    }

    pub(super) fn nonconcrete_conversion(&mut self, span: SourceSpan) {
        self.error(
            DiagnosticCode::INVALID_GENERIC,
            "numeric conversion needs a concrete source type at definition",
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
            self.diagnostics.push(
                Diagnostic::error(
                    DiagnosticCode::TYPE_MISMATCH,
                    format!("expected a number, found `{}`", self.display_type(source)),
                )
                .with_span(argument)
                .with_related(RelatedDiagnostic::new("numeric conversion", Some(callee))),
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
