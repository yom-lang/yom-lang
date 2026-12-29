//! Signature patterns never enter the concrete type/layout tables.

use super::*;

/// Maximum number of distinct specializations per merged program.
pub const MAX_GENERIC_INSTANCES: usize = 4096;
const MAX_EXPANSION_DEPTH: usize = 64;

/// A type that can be substituted without constructing a new layout.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GenericSlot {
    /// Ordered type argument.
    Parameter(usize),
    /// A concrete primitive independent of the substitution.
    Fixed(Primitive),
}

impl GenericSlot {
    fn from_pattern(pattern: &Pattern) -> Option<Self> {
        match pattern {
            Pattern::Parameter(i) => Some(Self::Parameter(*i)),
            Pattern::Known(Type::Primitive(p)) if !Type::Primitive(*p).is_void() => {
                Some(Self::Fixed(*p))
            }
            _ => None,
        }
    }

    /// Substitute a checked slot in the instance's ordered argument list.
    pub fn resolve(self, arguments: &[Type]) -> Option<Type> {
        match self {
            Self::Parameter(i) => arguments.get(i).copied(),
            Self::Fixed(p) => Some(Type::Primitive(p)),
        }
    }
}

/// Checked return expression with instance-local parameter indices.
#[derive(Clone, Debug, PartialEq)]
pub enum GenericReturn {
    /// Structured returns and conditions lowered from the checked block.
    Block,
    /// Forward read arguments to a concrete specialization.
    Call {
        /// Reserved direct target.
        target: SymbolId,
        /// Parameter indices and use spans in call order.
        args: Vec<(usize, SourceSpan)>,
    },
}

/// A symbolic formal with a fresh local identity reserved for the instance.
#[derive(Clone, Debug, PartialEq)]
pub struct GenericParameter {
    /// Fresh local identity, relocated with the target.
    pub symbol: SymbolId,
    /// Declared parameter name.
    pub name: String,
    /// Original read, mut or take mode.
    pub mode: ParamMode,
    /// Declared parameter type before substitution.
    pub slot: GenericSlot,
    /// Original parameter span.
    pub span: SourceSpan,
}

/// A checked projection awaiting substitution after module relocation.
#[derive(Clone, Debug, PartialEq)]
pub struct GenericInstance {
    /// Resolved declaration identity.
    pub template: SymbolId,
    /// Reserved direct call destination.
    pub target: SymbolId,
    /// Unmangled declaration name.
    pub name: String,
    /// Concrete types in declaration order.
    pub arguments: Vec<Type>,
    /// Formal parameters in declaration order.
    pub params: Vec<GenericParameter>,
    /// Declared result type before substitution.
    pub result: GenericSlot,
    /// Fresh result binding reserved for postconditions.
    pub result_symbol: Option<SymbolId>,
    /// Checked body with concrete call targets.
    pub returned: GenericReturn,
    /// Original declaration span.
    pub span: SourceSpan,
    /// Original body span.
    pub block_span: SourceSpan,
    /// Original return statement span.
    pub return_span: SourceSpan,
    /// Original reference span.
    pub value_span: SourceSpan,
    /// First demanding call, for expansion diagnostics.
    pub call_span: SourceSpan,
}

#[derive(Clone)]
pub(super) struct Projection {
    returned: GenericReturn,
    // Callee type arguments as indices into the caller's symbolic slots.
    substitution: Vec<GenericSlot>,
    result: GenericSlot,
    inputs: Vec<GenericSlot>,
    return_span: SourceSpan,
    value_span: SourceSpan,
}

#[derive(Clone)]
pub(super) struct Signature<'m> {
    symbol: SymbolId,
    pub(super) checked_body: Option<Projection>,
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
        let inputs: Vec<_> = declaration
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
                symbol,
                checked_body: None,
                declaration,
                inputs,
                output,
            },
        );
    }

    pub(super) fn check_generic_body(&mut self, f: &Function) {
        let Some(symbol) = self.resolution.symbol_at(f.name.span) else {
            return;
        };
        let Some(sig) = self.generics.get(&symbol).cloned() else {
            return;
        };
        let body = self.check_projection(f, &sig.inputs, &sig.output);
        if let Some(body) = &body {
            self.check_generic_contracts(f, body);
        }
        self.generics.get_mut(&symbol).unwrap().checked_body = body;
    }

    fn begin_template(&mut self, f: &Function, inputs: &[GenericSlot], result: GenericSlot) {
        let result = result.resolve(&[]);
        self.begin_context(result.unwrap_or(Type::Error), None);
        for (param, slot) in f.params.iter().zip(inputs) {
            if let Some(id) = self.resolution.symbol_at(param.name.span) {
                self.current_param_modes.insert(id, param.mode);
                if let Some(ty) = slot.resolve(&[]) {
                    self.info.record_symbol(id, ty);
                }
            }
        }
    }

    fn check_generic_contracts(&mut self, f: &Function, body: &Projection) {
        let fixed_result = body.result.resolve(&[]).is_some();
        for clause in &f.contracts {
            if clause.selector.is_some() || !self.fixed_expression(&clause.expr, Some(fixed_result))
            {
                self.error(
                    DiagnosticCode::INVALID_GENERIC,
                    "use a concrete scalar parameter or result in this generic contract",
                    clause.span,
                );
                continue;
            }
            self.check_contract_clause(clause);
        }
    }

    // Only operations independent of the substitution are available before
    // bounds. The ordinary checker still enforces purity, old and bool rules.
    fn fixed_expression(&self, expr: &Expr, contract: Option<bool>) -> bool {
        let fixed = |expr| self.fixed_expression(expr, contract);
        match &expr.kind {
            ExprKind::BoolLit(_)
            | ExprKind::IntLit(_)
            | ExprKind::FloatLit(_)
            | ExprKind::StringLit(_) => true,
            ExprKind::Name(name) => {
                self.resolution.symbol_at(name.span).is_some_and(|id| {
                    match self.resolution.symbols().get(id).map(|s| s.kind) {
                        Some(SymbolKind::Parameter) => self.info.symbol_type(id).is_some(),
                        Some(SymbolKind::Result) => contract == Some(true),
                        _ => false,
                    }
                })
            }
            ExprKind::Unary { operand, .. } => fixed(operand),
            ExprKind::Old(operand) => contract.is_some() && fixed(operand),
            ExprKind::Binary { left, right, .. } => fixed(left) && fixed(right),
            ExprKind::Call {
                callee,
                args,
                type_args: None,
            } => self.is_checked_predicate_helper_call(callee) && args.iter().all(fixed),
            _ => false,
        }
    }

    fn formal_index(&self, f: &Function, expr: &Expr) -> Option<usize> {
        let ExprKind::Name(name) = &expr.kind else {
            return None;
        };
        let id = self.resolution.symbol_at(name.span)?;
        f.params
            .iter()
            .position(|p| self.resolution.symbol_at(p.name.span) == Some(id))
    }

    fn check_template_block(
        &mut self,
        block: &Block,
        f: &Function,
        inputs: &[GenericSlot],
        result: GenericSlot,
    ) -> Option<()> {
        for statement in &block.statements {
            match &statement.kind {
                StmtKind::Return { value: Some(expr) } => {
                    if let Some(ty) = result.resolve(&[])
                        && self.fixed_expression(expr, None)
                    {
                        self.infer_expr(expr, Some(ty));
                        continue;
                    }
                    let i = self.formal_index(f, expr)?;
                    if inputs[i] != result {
                        self.error(
                            DiagnosticCode::TYPE_MISMATCH,
                            "return a parameter matching the declared result type",
                            expr.span,
                        );
                    }
                }
                StmtKind::Assert { condition } | StmtKind::If { condition, .. } => {
                    if !self.fixed_expression(condition, None) {
                        return None;
                    }
                    self.infer_expr(condition, Some(Type::bool()));
                    if let StmtKind::If {
                        then_block,
                        else_block,
                        ..
                    } = &statement.kind
                    {
                        self.check_template_block(then_block, f, inputs, result)?;
                        if let Some(other) = else_block {
                            self.check_template_block(other, f, inputs, result)?;
                        }
                    }
                }
                _ => return None,
            }
        }
        Some(())
    }

    // Compare symbolic slots before any calls are considered: a bad template
    // cannot become valid just because a caller uses equal concrete types.
    fn check_projection(
        &mut self,
        f: &Function,
        inputs: &[Pattern],
        output: &Pattern,
    ) -> Option<Projection> {
        if f.is_pub || f.name.name == "main" {
            return None;
        }
        let indices = inputs
            .iter()
            .map(GenericSlot::from_pattern)
            .collect::<Option<Vec<_>>>()?;
        let result = GenericSlot::from_pattern(output)?;
        self.begin_template(f, &indices, result);
        if let [statement] = f.body.statements.as_slice()
            && let StmtKind::Return { value: Some(value) } = &statement.kind
            && let ExprKind::Call { callee, .. } = &value.kind
            && !self.is_checked_predicate_helper_call(callee)
        {
            return self.check_forwarding(f, indices, result, statement.span, value);
        }
        self.check_template_block(&f.body, f, &indices, result)?;
        if !block_always_returns(&f.body) {
            self.error(
                DiagnosticCode::MISSING_RETURN,
                "not all paths return a value",
                f.name.span,
            );
        }
        Some(Projection {
            returned: GenericReturn::Block,
            substitution: Vec::new(),
            result,
            inputs: indices,
            return_span: f.body.span,
            value_span: f.body.span,
        })
    }

    fn check_forwarding(
        &mut self,
        f: &Function,
        indices: Vec<GenericSlot>,
        result: GenericSlot,
        return_span: SourceSpan,
        value: &Expr,
    ) -> Option<Projection> {
        let describe = |slot| match slot {
            GenericSlot::Parameter(i) => f.type_params[i].name.clone(),
            GenericSlot::Fixed(p) => self.display_type(Type::Primitive(p)),
        };
        let (returned, actual, substitution) = match &value.kind {
            ExprKind::Call {
                callee,
                args,
                type_args,
            } => {
                let ExprKind::Name(name) = &callee.kind else {
                    return None;
                };
                let target = self.resolution.symbol_at(name.span)?;
                let sig = self.generics.get(&target)?;
                let out = GenericSlot::from_pattern(&sig.output)?;
                if sig.inputs.len() != args.len()
                    || sig
                        .declaration
                        .params
                        .iter()
                        .any(|p| p.mode != ParamMode::Read)
                {
                    return None;
                }
                let mut slots = vec![None; sig.declaration.type_params.len()];
                if let Some(explicit) = type_args {
                    if explicit.len() != slots.len() {
                        return None;
                    }
                    for (slot, ty) in slots.iter_mut().zip(explicit.iter()) {
                        if ty.array.is_some() || ty.type_args.is_some() {
                            return None;
                        }
                        let i = f.type_params.iter().position(|p| p.name == ty.name.name)?;
                        *slot = Some(GenericSlot::Parameter(i));
                    }
                }
                let mut operands = Vec::new();
                for (pattern, arg) in sig.inputs.iter().zip(args) {
                    let index = self.formal_index(f, arg)?;
                    operands.push((index, arg.span));
                    let expected = match GenericSlot::from_pattern(pattern)? {
                        GenericSlot::Parameter(i) => slots[i].replace(indices[index]),
                        fixed => Some(fixed),
                    };
                    if let Some(previous) = expected
                        && previous != indices[index]
                    {
                        self.error(
                            DiagnosticCode::TYPE_MISMATCH,
                            format!("expected `{}`", describe(previous)),
                            arg.span,
                        );
                        return None;
                    }
                }
                let actual = match out {
                    GenericSlot::Parameter(i) => *slots[i].get_or_insert(result),
                    fixed => fixed,
                };
                (
                    GenericReturn::Call {
                        target,
                        args: operands,
                    },
                    actual,
                    slots.into_iter().collect::<Option<_>>()?,
                )
            }
            _ => return None,
        };
        if actual != result {
            self.error(
                DiagnosticCode::TYPE_MISMATCH,
                format!(
                    "expected `{}`, found `{}`",
                    describe(result),
                    describe(actual)
                ),
                value.span,
            );
            return None;
        }
        Some(Projection {
            returned,
            substitution,
            result,
            inputs: indices,
            return_span,
            value_span: value.span,
        })
    }

    fn request_instance(&mut self, symbol: SymbolId, types: &[Type], span: SourceSpan) {
        let mut key = (symbol, types.to_vec());
        let mut call_span = span;
        let mut parent: Option<usize> = None;
        for depth in 0..=MAX_EXPANSION_DEPTH {
            if let Some(&target) = self.instance_symbols.get(&key) {
                self.link_instance(parent, span, target);
                return;
            }
            if depth == MAX_EXPANSION_DEPTH || self.info.instances.len() >= MAX_GENERIC_INSTANCES {
                let message = if depth == MAX_EXPANSION_DEPTH {
                    "generic expansion depth exceeds 64; shorten the generic call chain"
                } else {
                    "generic instance limit exceeded; reduce distinct type arguments"
                };
                self.error(DiagnosticCode::INVALID_GENERIC, message, call_span);
                return;
            }
            let sig = self.generics[&key.0].clone();
            let Some(body) = sig.checked_body.as_ref() else {
                // The unchecked declaration itself receives E2032.
                return;
            };
            let target = self.reserve_instance(&sig, body, &key.1, call_span);
            self.link_instance(parent, span, target);
            self.instance_symbols.insert(key.clone(), target);
            parent = Some(self.info.instances.len() - 1);
            let GenericReturn::Call { target, .. } = body.returned else {
                return;
            };
            key = (
                target,
                body.substitution
                    .iter()
                    .map(|slot| slot.resolve(&key.1).expect("checked substitution"))
                    .collect(),
            );
            call_span = body.value_span;
        }
    }

    fn link_instance(&mut self, parent: Option<usize>, span: SourceSpan, target: SymbolId) {
        if let Some(index) = parent {
            let GenericReturn::Call { target: edge, .. } = &mut self.info.instances[index].returned
            else {
                unreachable!("only a call can demand another instance");
            };
            *edge = target;
        } else {
            self.info.generic_targets.insert(span, target);
        }
    }

    fn reserve_instance(
        &mut self,
        sig: &Signature<'_>,
        body: &Projection,
        types: &[Type],
        span: SourceSpan,
    ) -> SymbolId {
        let target = SymbolId::from_index(self.next_synthetic);
        self.next_synthetic += 1;
        let f = sig.declaration;
        let params = f
            .params
            .iter()
            .zip(&body.inputs)
            .map(|(p, &slot)| {
                let symbol = SymbolId::from_index(self.next_synthetic);
                self.next_synthetic += 1;
                GenericParameter {
                    symbol,
                    name: p.name.name.clone(),
                    mode: p.mode,
                    slot,
                    span: p.span,
                }
            })
            .collect();
        let result_symbol = f
            .contracts
            .iter()
            .any(|c| c.kind == ContractKind::Ensures)
            .then(|| {
                let symbol = SymbolId::from_index(self.next_synthetic);
                self.next_synthetic += 1;
                symbol
            });
        self.info.instances.push(GenericInstance {
            template: sig.symbol,
            target,
            name: f.name.name.clone(),
            arguments: types.to_vec(),
            params,
            result: body.result,
            result_symbol,
            returned: body.returned.clone(),
            span: f.span,
            block_span: f.body.span,
            return_span: body.return_span,
            value_span: body.value_span,
            call_span: span,
        });
        target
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
            if sig.checked_body.is_some() {
                self.request_instance(sig.symbol, &types, span);
            }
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
        while let ExprKind::Call { callee, args, .. } = &arg.kind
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
            ExprKind::Call {
                callee,
                type_args,
                args,
            } => {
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
                if type_args.is_some() || matches!(sig.output, Pattern::Known(_)) {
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
