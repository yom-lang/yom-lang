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

impl Pattern {
    fn visit_parameters(&self, visit: &mut impl FnMut(usize)) {
        match self {
            Self::Known(_) => {}
            Self::Parameter(i) => visit(*i),
            Self::Option(inner) | Self::Array(inner, _) => inner.visit_parameters(visit),
            Self::Result(ok, err) => {
                ok.visit_parameters(visit);
                err.visit_parameters(visit);
            }
        }
    }
}

struct Constructor<'a> {
    pattern: &'a Pattern,
    span: SourceSpan,
    callee: SourceSpan,
    object: SourceSpan,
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
                        Box::new(self.pattern(ok, names, true)),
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
        let before = self.diagnostics.len();
        for (arg, param) in args.iter().zip(&function.params) {
            self.check_argument_mode(arg, param.mode, &param.name.name, name);
        }
        // Type evidence only: no argument is evaluated or checked twice.
        // Typed operands precede contextual constructions and numeric defaults.
        let mut constructors = Vec::new();
        let mut operands: Vec<_> = args
            .iter()
            .zip(&sig.inputs)
            .map(|(arg, pattern)| self.payload_constraint(arg, pattern, |c| constructors.push(c)))
            .collect();
        operands.sort_by_cached_key(|(arg, _)| self.evidence_priority(unwrap_argument(arg)));
        for (arg, pattern) in operands {
            let context = self.substitute(pattern, &bindings, arg.span);
            let actual = self.infer_expr_inner(arg, context);
            self.info.record_expr(arg.span, actual);
            if !self.constrain(pattern, actual, arg.span, &mut bindings) {
                return Type::Error;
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
        // Rebuild inside out only when both slots are known. Interning
        // applies the same payload/storage checks as annotated constructors.
        for constructor in constructors.into_iter().rev() {
            let ty = self
                .substitute(constructor.pattern, &bindings, constructor.span)
                .unwrap_or(Type::Error);
            self.info.record_expr(constructor.callee, Type::Error);
            self.info.record_expr(constructor.object, ty);
            self.info.record_expr(constructor.span, ty);
            if ty.is_error() {
                return Type::Error;
            }
        }
        let output = self
            .substitute(&sig.output, &bindings, span)
            .unwrap_or(Type::Error);
        if !output.is_error()
            && !self.diagnostics[before..]
                .iter()
                .any(|d| d.severity == Severity::Error)
        {
            self.info.generic_calls.insert(span, types);
        }
        output
    }

    // A constructor contributes evidence for its active payload only.
    // Preserve the other slot as a pattern until sibling arguments bind it.
    // Invalid arity, modes and shadowed names use ordinary call diagnostics.
    fn payload_constraint<'b>(
        &self,
        mut arg: &'b Expr,
        mut pattern: &'b Pattern,
        mut record: impl FnMut(Constructor<'b>),
    ) -> (&'b Expr, &'b Pattern) {
        while let ExprKind::Call { callee, args } = &arg.kind
            && let ExprKind::Member { object, field } = &callee.kind
            && let [payload] = args.as_slice()
            && argument_mode(payload) == ParamMode::Read
        {
            let inner = match (pattern, field.name.as_str()) {
                (Pattern::Option(inner), "Some")
                    if self.option_fallback_ident(object).is_some() =>
                {
                    inner
                }
                (Pattern::Result(ok, _), "Ok")
                    if self.result_fallback_ident(object).is_some()
                        && !matches!(**ok, Pattern::Known(ty) if ty.is_void()) =>
                {
                    ok
                }
                (Pattern::Result(_, err), "Err")
                    if self.result_fallback_ident(object).is_some() =>
                {
                    err
                }
                _ => break,
            };
            record(Constructor {
                pattern,
                span: arg.span,
                callee: callee.span,
                object: object.span,
            });
            pattern = inner;
            arg = payload;
        }
        (arg, pattern)
    }

    fn evidence_priority(&self, expr: &Expr) -> u8 {
        match &expr.kind {
            ExprKind::IntLit(_) | ExprKind::FloatLit(_) => 2,
            ExprKind::Unary { operand, .. } => self.evidence_priority(operand),
            ExprKind::Call { callee, args } => {
                if let ExprKind::Member { object, .. } = &callee.kind
                    && (self.option_fallback_ident(object).is_some()
                        || self.result_fallback_ident(object).is_some())
                {
                    return args.first().map_or(3, |arg| self.evidence_priority(arg));
                }
                let ExprKind::Name(id) = &callee.kind else {
                    return 1;
                };
                let Some(sig) = self
                    .resolution
                    .symbol_at(id.span)
                    .and_then(|symbol| self.generics.get(&symbol))
                else {
                    return 0;
                };
                if callee.type_args.is_some() || matches!(sig.output, Pattern::Known(_)) {
                    return 0;
                }
                let mut priorities = vec![3; sig.declaration.type_params.len()];
                for (input, arg) in sig.inputs.iter().zip(args) {
                    let (value, active) = self.payload_constraint(arg, input, |_| {});
                    let priority = self.evidence_priority(unwrap_argument(value));
                    active.visit_parameters(&mut |i| priorities[i] = priorities[i].min(priority));
                }
                let mut result = 0;
                sig.output
                    .visit_parameters(&mut |i| result = result.max(priorities[i]));
                result
            }
            ExprKind::ArrayLit(elements) => elements
                .iter()
                .map(|e| self.evidence_priority(e))
                .min()
                .unwrap_or(3),
            ExprKind::ArrayRepeat { value, .. } => self.evidence_priority(value),
            ExprKind::Binary { .. } => 1,
            ExprKind::Member { object, .. } if self.option_fallback_ident(object).is_some() => 3,
            _ => 0,
        }
    }
}
