//! Signature patterns never enter the concrete type/layout tables.

use super::*;

#[derive(Clone)]
pub(super) struct Signature<'m> {
    declaration: &'m Function,
    inputs: Vec<Pattern>,
    output: Pattern,
}

#[derive(Clone)]
enum Pattern {
    Known(Type),
    Parameter(usize),
    Option(Box<Pattern>),
    Result(Box<Pattern>, Box<Pattern>),
    Array(Box<Pattern>, usize),
}

struct Bindings<'a> {
    names: &'a [Ident],
    values: Vec<Option<(Type, SourceSpan)>>,
}

impl<'m> TypeChecker<'_, 'm> {
    pub(super) fn declare_generic(&mut self, declaration: &'m Function) {
        let Some(symbol) = self.resolution.symbol_at(declaration.name.span) else {
            return;
        };
        let names = &declaration.type_params;
        let inputs = declaration
            .params
            .iter()
            .map(|p| self.pattern(&p.ty, names, false))
            .collect();
        let output = declaration
            .return_type
            .as_ref()
            .map_or(Pattern::Known(Type::void()), |ty| {
                self.pattern(ty, names, true)
            });
        self.generics.insert(
            symbol,
            Signature {
                declaration,
                inputs,
                output,
            },
        );
    }

    fn pattern(&mut self, ty: &TypeExpr, names: &[Ident], allow_void: bool) -> Pattern {
        if let Some(array) = &ty.array {
            return Pattern::Array(
                Box::new(self.pattern(&array.element, names, false)),
                array.length,
            );
        }
        let name = &ty.name.name;
        if let Some(index) = names.iter().position(|p| p.name == *name) {
            if ty.type_args.is_some() {
                self.error(
                    DiagnosticCode::INVALID_GENERIC,
                    "a type parameter takes no arguments",
                    ty.span,
                );
                return Pattern::Known(Type::Error);
            }
            return Pattern::Parameter(index);
        }
        if !self.struct_symbols.contains_key(name) && !self.enum_symbols.contains_key(name) {
            match (name.as_str(), ty.type_args.as_deref()) {
                ("Option", Some([inner])) => {
                    return Pattern::Option(Box::new(self.pattern(inner, names, false)));
                }
                ("Result", Some([ok, err])) => {
                    return Pattern::Result(
                        Box::new(self.pattern(ok, names, false)),
                        Box::new(self.pattern(err, names, false)),
                    );
                }
                _ => {}
            }
        }
        Pattern::Known(self.resolve_type(ty, allow_void))
    }

    fn constrain(
        &mut self,
        pattern: &Pattern,
        actual: Type,
        span: SourceSpan,
        bindings: &mut Bindings<'_>,
    ) -> bool {
        if actual.is_error() {
            return false;
        }
        match pattern {
            Pattern::Parameter(i) if !actual.is_void() => {
                if let Some((prior, origin)) = bindings.values[*i] {
                    if prior == actual {
                        return true;
                    }
                    self.diagnostics.push(
                        Diagnostic::error(
                            DiagnosticCode::INVALID_GENERIC,
                            format!(
                                "conflicting types for `{}`: expected `{}`, found `{}`",
                                bindings.names[*i].name,
                                self.display_type(prior),
                                self.display_type(actual)
                            ),
                        )
                        .with_span(span)
                        .with_related(RelatedDiagnostic::new("type fixed here", Some(origin))),
                    );
                    return false;
                }
                bindings.values[*i] = Some((actual, span));
                return true;
            }
            Pattern::Known(ty) if *ty == actual => return true,
            Pattern::Option(inner) => {
                if let Some(payload) = self.option_spec_payload(actual) {
                    return self.constrain(inner, payload, span, bindings);
                }
            }
            Pattern::Result(ok, err) => {
                if let Some((a, b)) = self.result_spec_pair(actual) {
                    return self.constrain(ok, a, span, bindings)
                        && self.constrain(err, b, span, bindings);
                }
            }
            Pattern::Array(inner, n) => {
                if let Type::Array { element, length } = actual
                    && length == *n
                {
                    return self.constrain(inner, element.to_type(), span, bindings);
                }
            }
            _ => {}
        }
        self.error(
            DiagnosticCode::TYPE_MISMATCH,
            format!(
                "`{}` does not match the generic signature",
                self.display_type(actual)
            ),
            span,
        );
        false
    }

    fn substitute(
        &mut self,
        pattern: &Pattern,
        bindings: &Bindings<'_>,
        span: SourceSpan,
    ) -> Option<Type> {
        Some(match pattern {
            Pattern::Known(ty) => *ty,
            Pattern::Parameter(i) => bindings.values[*i]?.0,
            Pattern::Option(inner) => {
                let payload = self.substitute(inner, bindings, span)?;
                self.intern_option(payload, span)
            }
            Pattern::Result(ok, err) => {
                let a = self.substitute(ok, bindings, span)?;
                let b = self.substitute(err, bindings, span)?;
                self.intern_result(a, b, span)
            }
            Pattern::Array(inner, length) => {
                let ty = self.substitute(inner, bindings, span)?;
                self.array_type(ty, *length, span, span)
            }
        })
    }

    pub(super) fn infer_generic(
        &mut self,
        sig: &Signature<'_>,
        explicit: Option<&[TypeExpr]>,
        args: &[Expr],
        span: SourceSpan,
        expected: Option<Type>,
    ) -> Type {
        let function = sig.declaration;
        let name = &function.name.name;
        let names = &function.type_params;
        let mut bindings = Bindings {
            names,
            values: vec![None; names.len()],
        };
        if args.len() != sig.inputs.len() {
            self.error(
                DiagnosticCode::INVALID_CALL,
                format!(
                    "`{name}` expects {} argument(s), found {}",
                    sig.inputs.len(),
                    args.len()
                ),
                span,
            );
            return Type::Error;
        }
        if let Some(types) = explicit {
            if types.len() != names.len() {
                self.error(
                    DiagnosticCode::INVALID_GENERIC,
                    format!(
                        "`{name}` expects {} type argument(s), found {}",
                        names.len(),
                        types.len()
                    ),
                    span,
                );
                return Type::Error;
            }
            for (slot, ty) in bindings.values.iter_mut().zip(types) {
                let resolved = self.resolve_type(ty, false);
                if resolved.is_error() {
                    return Type::Error;
                }
                *slot = Some((resolved, ty.span));
            }
        }
        if let Some(ty) = expected
            && !self.constrain(&sig.output, ty, span, &mut bindings)
        {
            return Type::Error;
        }
        for (arg, param) in args.iter().zip(&function.params) {
            self.check_argument_mode(arg, param.mode, &param.name.name, name);
        }
        // Type evidence only: no argument is evaluated or checked twice.
        // Typed operands precede contextual constructions and numeric defaults.
        for priority in 0..=2 {
            for (arg, pattern) in args.iter().zip(&sig.inputs) {
                if self.evidence_priority(unwrap_argument(arg)) != priority {
                    continue;
                }
                let context = if priority == 0 {
                    None
                } else {
                    self.substitute(pattern, &bindings, arg.span)
                };
                let actual = self.infer_expr(arg, context);
                if !self.constrain(pattern, actual, arg.span, &mut bindings) {
                    return Type::Error;
                }
            }
        }
        let mut types = Vec::with_capacity(names.len());
        for (param, value) in names.iter().zip(&bindings.values) {
            let Some((ty, _)) = value else {
                self.error(
                    DiagnosticCode::INVALID_GENERIC,
                    format!(
                        "cannot infer `{}`; supply type arguments to `{name}`",
                        param.name
                    ),
                    span,
                );
                return Type::Error;
            };
            types.push(*ty);
        }
        let output = self
            .substitute(&sig.output, &bindings, span)
            .unwrap_or(Type::Error);
        if !output.is_error() {
            self.info.generic_calls.insert(span, types);
        }
        output
    }

    fn evidence_priority(&self, expr: &Expr) -> u8 {
        match &expr.kind {
            ExprKind::IntLit(_) | ExprKind::FloatLit(_) => 2,
            ExprKind::Unary { operand, .. } => self.evidence_priority(operand),
            ExprKind::Call { callee, .. } if callee.type_args.is_some() => 0,
            ExprKind::Call { callee, .. }
                if matches!(&callee.kind, ExprKind::Name(id)
            if self.resolution.symbol_at(id.span).is_some_and(|s| self.signatures.contains_key(&s))) =>
            {
                0
            }
            ExprKind::Call { .. }
            | ExprKind::ArrayLit(_)
            | ExprKind::ArrayRepeat { .. }
            | ExprKind::Binary { .. } => 1,
            ExprKind::Member { object, .. } if self.option_fallback_ident(object).is_some() => 2,
            _ => 0,
        }
    }
}
