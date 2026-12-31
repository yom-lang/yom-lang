//! Generic implementation headers are patterns, never placeholder layouts.
use super::*;

#[derive(Clone)]
pub(in crate::check) struct ImplHeader<'m> {
    index: usize,
    pub(in crate::check) decl: &'m yom_ast::ImplDecl,
    bounds: Vec<Vec<TypeExpr>>,
    trait_id: SymbolId,
    target: Pattern,
    args: Vec<Pattern>,
}

/// A concrete implementation header that resolved to using types.
pub(in crate::check) struct ConcreteImplHeader {
    pub(in crate::check) trait_id: SymbolId,
    pub(in crate::check) target: Type,
    pub(in crate::check) args: Vec<Type>,
}

// Variables on opposite sides have independent identities. Keep substitutions
// as links into the input trees: expanding repeated variables can be exponential.
type Term<'a> = (bool, &'a Pattern);
type Links<'a> = HashMap<(bool, usize), Term<'a>>;

fn follow<'a>(mut term: Term<'a>, links: &Links<'a>) -> Term<'a> {
    while let (side, Pattern::Parameter(i)) = term
        && let Some(next) = links.get(&(side, *i))
    {
        term = *next;
    }
    term
}

fn occurs(var: (bool, usize), term: Term<'_>, links: &Links<'_>) -> bool {
    let mut seen = HashSet::new();
    let mut pending = vec![term];
    while let Some((side, pattern)) = pending.pop() {
        pattern.visit_parameters(&mut |i| {
            if seen.insert((side, i))
                && let Some(next) = links.get(&(side, i))
            {
                pending.push(*next);
            }
        });
        if seen.contains(&var) {
            return true;
        }
    }
    false
}

fn overlaps(a: &ImplHeader<'_>, b: &ImplHeader<'_>) -> bool {
    if a.trait_id != b.trait_id || a.args.len() != b.args.len() {
        return false;
    }
    let mut links = Links::new();
    let mut pending = vec![((false, &a.target), (true, &b.target))];
    pending.extend(
        a.args
            .iter()
            .zip(&b.args)
            .map(|(x, y)| ((false, x), (true, y))),
    );
    let mut seen = HashSet::new();
    while let Some((left, right)) = pending.pop() {
        let (l, x) = follow(left, &links);
        let (r, y) = follow(right, &links);
        if !seen.insert(((l, x), (r, y))) {
            continue;
        }
        match (x, y) {
            (Pattern::Parameter(i), Pattern::Parameter(j)) if l == r && i == j => {}
            (Pattern::Parameter(i), _) => {
                if occurs((l, *i), (r, y), &links) {
                    return false;
                }
                links.insert((l, *i), (r, y));
            }
            (_, Pattern::Parameter(i)) => {
                if occurs((r, *i), (l, x), &links) {
                    return false;
                }
                links.insert((r, *i), (l, x));
            }
            (Pattern::Known(a), Pattern::Known(b)) if a == b => {}
            (Pattern::Nominal(a, xs), Pattern::Nominal(b, ys))
                if a == b && xs.len() == ys.len() =>
            {
                pending.extend(xs.iter().zip(ys).map(|(x, y)| ((l, x), (r, y))));
            }
            (Pattern::Collection(a, xs), Pattern::Collection(b, ys))
                if a == b && xs.len() == ys.len() =>
            {
                pending.extend(xs.iter().zip(ys).map(|(x, y)| ((l, x), (r, y))));
            }
            (Pattern::Option(x), Pattern::Option(y)) => pending.push(((l, x), (r, y))),
            (Pattern::Array(x, n), Pattern::Array(y, m)) if n == m => {
                pending.push(((l, x), (r, y)))
            }
            (Pattern::Result(x, e), Pattern::Result(y, f)) => {
                pending.push(((l, x), (r, y)));
                pending.push(((l, e), (r, f)));
            }
            _ => return false,
        }
    }
    true
}

const EMPTY: BoundContext<'static> = BoundContext {
    type_params: &[],
    type_param_bounds: &[],
};

// A proof can revisit identical subgoals through both fields of Pair[T,T].
// Cache only inside one proof: caller bounds and available concrete records
// may change before the next declaration is checked.
#[derive(Default)]
pub(in crate::check) struct ImplProof {
    depth: usize,
    proven: HashSet<(Pattern, BoundKey)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::check) enum Proof {
    Proven,
    Missing,
    Limit,
}

enum Apply {
    Matched(Vec<Pattern>),
    Missing,
    Limit,
}

pub(in crate::check) enum MatchImpl<'m> {
    Matched(&'m yom_ast::ImplDecl, Vec<Pattern>),
    Missing,
    Limit,
}

pub(in crate::check) enum MethodInstance {
    Found(SymbolId, Vec<Type>),
    Missing,
    Limit,
}

impl<'m> TypeChecker<'_, 'm> {
    pub(in crate::check) fn collect_impl_patterns(&mut self, module: &'m Module) {
        let mut headers = Vec::<ImplHeader>::new();
        let mut overlap_headers = Vec::<ImplHeader>::new();
        for (index, decl) in module.impls.iter().enumerate() {
            let params = &decl.type_params;
            if params.is_empty() {
                continue;
            }
            if let Some(protocol) = Protocol::from_name(&decl.trait_ref.name.name) {
                if !protocol.allows_manual_impl() {
                    self.rejected_impl_spans.push(decl.span);
                    self.error(
                        DiagnosticCode::INVALID_TRAIT_IMPL,
                        format!(
                            "manual implementation of protocol trait `{}` is not allowed; the compiler derives it automatically",
                            decl.trait_ref.name.name
                        ),
                        decl.trait_ref.span,
                    );
                    continue;
                }
                let _ = self.ensure_protocol_trait(&decl.trait_ref.name.name, decl.trait_ref.span);
            }
            let Some(&trait_id) = self.trait_symbols.get(&decl.trait_ref.name.name) else {
                self.rejected_impl_spans.push(decl.span);
                self.error(
                    DiagnosticCode::INVALID_TRAIT_IMPL,
                    "expected a user-defined trait",
                    decl.trait_ref.span,
                );
                continue;
            };
            let before = self.diagnostics.len();
            let target = self.pattern(&decl.target, params, false);
            if self.diagnostics.len() > before
                || matches!(target, Pattern::Known(ty) if ty.is_error())
            {
                self.rejected_impl_spans.push(decl.span);
                continue;
            }
            let Pattern::Nominal(target_template, _) = &target else {
                self.rejected_impl_spans.push(decl.span);
                self.error(
                    DiagnosticCode::INVALID_TRAIT_IMPL,
                    "generic implementation requires a named generic struct target",
                    decl.target.span,
                );
                continue;
            };
            let Some(target_decl) = self.struct_templates.get(target_template) else {
                self.rejected_impl_spans.push(decl.span);
                self.error(
                    DiagnosticCode::INVALID_TRAIT_IMPL,
                    "generic implementation requires a named generic struct target",
                    decl.target.span,
                );
                continue;
            };
            let locality_ok = self.impl_locality_ok(
                decl.span,
                self.trait_declarations[&trait_id].name.span,
                Some(target_decl.name.span),
            );
            if !locality_ok {
                self.rejected_impl_spans.push(decl.span);
                self.error(
                    DiagnosticCode::INVALID_TRAIT_IMPL,
                    "trait implementation must be in the same package as the trait or implementing type",
                    decl.span,
                );
            }
            let mut used = HashSet::new();
            target.visit_parameters(&mut |i| {
                used.insert(i);
            });
            if let Some((_, p)) = params.iter().enumerate().find(|(i, _)| !used.contains(i)) {
                self.rejected_impl_spans.push(decl.span);
                self.error(
                    DiagnosticCode::INVALID_GENERIC,
                    "implementation parameter must occur in the target",
                    p.span,
                );
                continue;
            }
            let identity = (0..params.len())
                .map(Pattern::Parameter)
                .collect::<Vec<_>>();
            let before = self.diagnostics.len();
            let args = decl
                .trait_ref
                .type_args
                .iter()
                .flatten()
                .map(|arg| self.trait_pattern(arg, params, &identity, &target, false))
                .collect::<Vec<_>>();
            if self.diagnostics.len() > before
                || args
                    .iter()
                    .any(|arg| matches!(arg, Pattern::Known(ty) if ty.is_error()))
            {
                self.rejected_impl_spans.push(decl.span);
                continue;
            }
            if args.len() != self.trait_declarations[&trait_id].type_params.len() {
                self.rejected_impl_spans.push(decl.span);
                self.error(
                    DiagnosticCode::INVALID_GENERIC,
                    "wrong number of trait arguments",
                    decl.trait_ref.span,
                );
                continue;
            }
            let mut bounds = decl.type_param_bounds.clone();
            for bounds in &mut bounds {
                for bound in bounds {
                    bound.expand_self(&decl.target);
                }
            }
            let header = ImplHeader {
                index,
                decl,
                bounds,
                trait_id,
                target,
                args,
            };
            if locality_ok {
                headers.push(header.clone());
            }
            overlap_headers.push(header);
        }
        self.generic_impls = headers;
        self.generic_overlap_headers = overlap_headers;
    }

    fn pattern_from_type(&self, ty: Type) -> Pattern {
        if let Some(info) = self.collection_info_of(ty) {
            return Pattern::Collection(
                info.kind,
                info.arguments
                    .iter()
                    .copied()
                    .map(|argument| self.pattern_from_type(argument))
                    .collect(),
            );
        }
        match ty {
            Type::Enum(_) if self.option_spec_payload(ty).is_some() => {
                let inner = self.option_spec_payload(ty).expect("checked above");
                Pattern::Option(Box::new(self.pattern_from_type(inner)))
            }
            Type::Enum(_) if self.result_spec_pair(ty).is_some() => {
                let (ok, err) = self.result_spec_pair(ty).expect("checked above");
                Pattern::Result(
                    Box::new(self.pattern_from_type(ok)),
                    Box::new(self.pattern_from_type(err)),
                )
            }
            Type::Struct(id) | Type::Enum(id) if self.nominal_arguments.contains_key(&id) => {
                let (template, args) = &self.nominal_arguments[&id];
                Pattern::Nominal(
                    *template,
                    args.iter()
                        .map(|arg| self.pattern_from_type(*arg))
                        .collect(),
                )
            }
            Type::Array { element, length } => {
                Pattern::Array(Box::new(self.pattern_from_type(element.to_type())), length)
            }
            other => Pattern::Known(other),
        }
    }

    pub(in crate::check) fn check_impl_overlaps(
        &mut self,
        module: &'m Module,
        concrete: &[Option<ConcreteImplHeader>],
    ) {
        let mut headers = Vec::with_capacity(module.impls.len());
        for (index, decl) in module.impls.iter().enumerate() {
            if !decl.type_params.is_empty() {
                if let Some(header) = self
                    .generic_overlap_headers
                    .iter()
                    .find(|h| h.index == index)
                {
                    headers.push(header.clone());
                }
            } else if let Some(header) = concrete.get(index).and_then(Option::as_ref) {
                headers.push(ImplHeader {
                    index,
                    decl,
                    bounds: Vec::new(),
                    trait_id: header.trait_id,
                    target: self.pattern_from_type(header.target),
                    args: header
                        .args
                        .iter()
                        .map(|arg| self.pattern_from_type(*arg))
                        .collect(),
                });
            }
        }
        for (index, header) in headers.iter().enumerate() {
            if let Some(prior) = headers[..index].iter().find(|prior| {
                (!prior.decl.type_params.is_empty() || !header.decl.type_params.is_empty())
                    && overlaps(prior, header)
            }) {
                self.diagnostics.push(
                    Diagnostic::error(
                        DiagnosticCode::INVALID_TRAIT_IMPL,
                        format!(
                            "overlapping implementations of trait `{}`",
                            header.decl.trait_ref.name.name
                        ),
                    )
                    .with_span(header.decl.span)
                    .with_related(RelatedDiagnostic::new(
                        "first implementation here",
                        Some(prior.decl.span),
                    )),
                );
            }
        }
    }

    pub(in crate::check) fn validate_impl_patterns(&mut self) {
        for h in self.generic_impls.clone() {
            let d = h.decl;
            let tr = self.trait_declarations[&h.trait_id].clone();
            let context = BoundContext {
                type_params: &d.type_params,
                type_param_bounds: &h.bounds,
            };
            let before = self.diagnostics.len();
            self.validate_type_expr_bounds(
                &d.trait_ref,
                context,
                Some(&h.target),
                d.trait_ref.span,
            );
            self.validate_type_expr_bounds(&d.target, context, None, d.target.span);
            for (i, bounds) in tr.type_param_bounds.iter().enumerate() {
                for bound in bounds.iter().filter(|b| type_expr_contains_self(b)) {
                    self.require_impl_bound(&h, context, &h.args[i], bound);
                }
            }
            for base in &tr.supertraits {
                self.require_impl_bound(&h, context, &h.target, base);
            }
            if self.diagnostics.len() > before {
                self.rejected_impl_spans.push(d.span);
            }
            let mut provided = HashSet::new();
            for method in &d.methods {
                let name = &method.name.name;
                if !provided.insert(name) {
                    self.error(
                        DiagnosticCode::INVALID_TRAIT_IMPL,
                        format!("duplicate method or signature mismatch for `{name}`"),
                        method.name.span,
                    );
                    continue;
                }
                let Some(expected) = tr.methods.iter().find(|m| m.name.name == *name) else {
                    self.error(
                        DiagnosticCode::INVALID_TRAIT_IMPL,
                        format!("trait has no method `{name}`"),
                        method.name.span,
                    );
                    continue;
                };
                let Some(sig) = self
                    .resolution
                    .symbol_at(method.name.span)
                    .and_then(|id| self.generics.get(&id))
                    .cloned()
                else {
                    self.error(
                        DiagnosticCode::INVALID_TRAIT_IMPL,
                        "implementation requires a receiver",
                        method.name.span,
                    );
                    continue;
                };
                let result = expected
                    .return_type
                    .as_ref()
                    .map_or(Pattern::Known(Type::void()), |ty| {
                        self.trait_pattern(ty, &tr.type_params, &h.args, &h.target, true)
                    });
                if expected.receiver.map(|r| r.mode) != method.receiver.map(|r| r.mode)
                    || expected.params.len() != method.params.len()
                    || result != sig.output
                    || expected
                        .params
                        .iter()
                        .zip(&method.params)
                        .zip(sig.inputs.iter().skip(1))
                        .any(|((p, q), actual)| {
                            p.mode != q.mode
                                || self.trait_pattern(
                                    &p.ty,
                                    &tr.type_params,
                                    &h.args,
                                    &h.target,
                                    false,
                                ) != *actual
                        })
                {
                    self.error(
                        DiagnosticCode::INVALID_TRAIT_IMPL,
                        format!("duplicate method or signature mismatch for `{name}`"),
                        method.name.span,
                    );
                }
            }
            for m in &tr.methods {
                if !provided.contains(&m.name.name) {
                    self.error(
                        DiagnosticCode::INVALID_TRAIT_IMPL,
                        format!("missing method `{}`", m.name.name),
                        d.span,
                    );
                }
            }
        }
    }

    fn require_impl_bound(
        &mut self,
        h: &ImplHeader<'_>,
        context: BoundContext<'_>,
        actual: &Pattern,
        bound: &TypeExpr,
    ) {
        let tr = self.trait_declarations[&h.trait_id].clone();
        let args = bound
            .type_args
            .iter()
            .flatten()
            .map(|arg| self.trait_pattern(arg, &tr.type_params, &h.args, &h.target, false))
            .collect();
        if let Some(&id) = self.trait_symbols.get(&bound.name.name) {
            match self.bound_is_proven(
                context,
                actual,
                &BoundKey {
                    kind: BoundKind::Trait(id),
                    args,
                },
                &mut HashMap::new(),
                h.decl.span,
            ) {
                Proof::Proven => return,
                Proof::Limit => return,
                Proof::Missing => {}
            }
        }
        self.error(
            DiagnosticCode::TRAIT_BOUND_NOT_SATISFIED,
            format!("implementation requires `{}`", bound.name.name),
            h.decl.trait_ref.span,
        );
    }

    // Unfold only the layers demanded by the header, not the whole concrete DAG.
    fn bind_target(
        &self,
        pattern: &Pattern,
        value: &Pattern,
        slots: &mut [Option<Pattern>],
    ) -> bool {
        if let Pattern::Parameter(i) = pattern {
            return slots[*i].get_or_insert_with(|| value.clone()) == value;
        }
        if let Pattern::Known(ty) = value {
            let expanded = match ty {
                Type::Struct(id) | Type::Enum(id) if self.nominal_arguments.contains_key(id) => {
                    let (template, args) = &self.nominal_arguments[id];
                    Pattern::Nominal(
                        *template,
                        args.iter().copied().map(Pattern::Known).collect(),
                    )
                }
                Type::Array { element, length } => {
                    Pattern::Array(Box::new(Pattern::Known(element.to_type())), *length)
                }
                _ => {
                    if let Some(info) = self.collection_info_of(*ty) {
                        Pattern::Collection(
                            info.kind,
                            info.arguments.iter().copied().map(Pattern::Known).collect(),
                        )
                    } else if let Some(inner) = self.option_spec_payload(*ty) {
                        Pattern::Option(Box::new(Pattern::Known(inner)))
                    } else if let Some((ok, err)) = self.result_spec_pair(*ty) {
                        Pattern::Result(Box::new(Pattern::Known(ok)), Box::new(Pattern::Known(err)))
                    } else {
                        return pattern == value;
                    }
                }
            };
            return self.bind_target(pattern, &expanded, slots);
        }
        match (pattern, value) {
            (Pattern::Nominal(a, xs), Pattern::Nominal(b, ys)) => {
                a == b
                    && xs.len() == ys.len()
                    && xs
                        .iter()
                        .zip(ys)
                        .all(|(x, y)| self.bind_target(x, y, slots))
            }
            (Pattern::Collection(a, xs), Pattern::Collection(b, ys)) => {
                a == b
                    && xs.len() == ys.len()
                    && xs
                        .iter()
                        .zip(ys)
                        .all(|(x, y)| self.bind_target(x, y, slots))
            }
            (Pattern::Option(x), Pattern::Option(y)) => self.bind_target(x, y, slots),
            (Pattern::Array(x, n), Pattern::Array(y, m)) => n == m && self.bind_target(x, y, slots),
            (Pattern::Result(x, e), Pattern::Result(y, f)) => {
                self.bind_target(x, y, slots) && self.bind_target(e, f, slots)
            }
            _ => false,
        }
    }

    fn applies(
        &mut self,
        h: &ImplHeader<'_>,
        caller: BoundContext<'_>,
        target: &Pattern,
        args: Option<&[Pattern]>,
        span: SourceSpan,
    ) -> Apply {
        let d = h.decl;
        let mut slots = vec![None; d.type_params.len()];
        if !self.bind_target(&h.target, target, &mut slots) {
            return Apply::Missing;
        }
        if let Some(args) = args
            && (h.args.len() != args.len()
                || !h
                    .args
                    .iter()
                    .zip(args)
                    .all(|(x, y)| self.bind_target(x, y, &mut slots)))
        {
            return Apply::Missing;
        }
        let Some(values) = slots.into_iter().collect::<Option<Vec<_>>>() else {
            return Apply::Missing;
        };
        // A probe that fails to match a concrete leaf is not an expansion.
        if self.impl_proof.depth > MAX_EXPANSION_DEPTH {
            self.error(
                DiagnosticCode::INVALID_GENERIC,
                "generic implementation proof exceeds 64 levels",
                span,
            );
            return Apply::Limit;
        }
        let mut known = HashMap::new();
        // Every parameter occurs strictly below the target constructor, so
        // nested bound checks descend to a strictly smaller receiver.
        for (index, bounds) in h.bounds.iter().enumerate() {
            for bound in bounds {
                let Some(mut key) = self.trait_bound_key(bound, &d.type_params, &h.target) else {
                    return Apply::Missing;
                };
                let Some(args) = key
                    .args
                    .iter()
                    .map(|arg| arg.substitute(&values))
                    .collect::<Option<Vec<_>>>()
                else {
                    return Apply::Missing;
                };
                key.args = args;
                let goal = (values[index].clone(), key);
                if self.impl_proof.proven.contains(&goal) {
                    continue;
                }
                match self.bound_is_proven(caller, &goal.0, &goal.1, &mut known, span) {
                    Proof::Proven => {}
                    Proof::Missing => return Apply::Missing,
                    Proof::Limit => return Apply::Limit,
                }
                self.impl_proof.proven.insert(goal);
            }
        }
        Apply::Matched(values)
    }

    fn prove_impl(
        &mut self,
        h: &ImplHeader<'_>,
        caller: BoundContext<'_>,
        target: &Pattern,
        args: Option<&[Pattern]>,
        span: SourceSpan,
    ) -> Apply {
        self.impl_proof.depth += 1;
        let result = self.applies(h, caller, target, args, span);
        self.impl_proof.depth -= 1;
        if self.impl_proof.depth == 0 {
            self.impl_proof.proven.clear();
        }
        result
    }

    pub(super) fn match_impl(
        &mut self,
        caller: BoundContext<'_>,
        target: &Pattern,
        id: SymbolId,
        args: &[Pattern],
        span: SourceSpan,
    ) -> MatchImpl<'m> {
        for i in 0..self.generic_impls.len() {
            let h = &self.generic_impls[i];
            if h.trait_id != id
                || !matches!(
                    target,
                    Pattern::Nominal(..)
                        | Pattern::Collection(..)
                        | Pattern::Known(Type::Struct(_))
                )
            {
                continue;
            }
            let h = h.clone();
            match self.prove_impl(&h, caller, target, Some(args), span) {
                Apply::Matched(values) => return MatchImpl::Matched(h.decl, values),
                Apply::Limit => return MatchImpl::Limit,
                Apply::Missing => {}
            }
        }
        MatchImpl::Missing
    }

    pub(in crate::check) fn generic_implements(
        &mut self,
        target: Type,
        id: SymbolId,
        args: &[Type],
        span: SourceSpan,
    ) -> Proof {
        let args = args.iter().copied().map(Pattern::Known).collect::<Vec<_>>();
        match self.match_impl(EMPTY, &Pattern::Known(target), id, &args, span) {
            MatchImpl::Matched(..) => Proof::Proven,
            MatchImpl::Missing => Proof::Missing,
            MatchImpl::Limit => Proof::Limit,
        }
    }

    pub(super) fn impl_method_instance(
        &mut self,
        key: &TraitMethodKey,
        span: SourceSpan,
    ) -> MethodInstance {
        let args = key
            .trait_args
            .iter()
            .copied()
            .map(Pattern::Known)
            .collect::<Vec<_>>();
        let (d, values) = match self.match_impl(
            EMPTY,
            &Pattern::Known(key.target),
            key.trait_symbol,
            &args,
            span,
        ) {
            MatchImpl::Matched(declaration, values) => (declaration, values),
            MatchImpl::Missing => return MethodInstance::Missing,
            MatchImpl::Limit => return MethodInstance::Limit,
        };
        let Some(method) = d.methods.iter().find(|m| m.name.name == key.method) else {
            return MethodInstance::Missing;
        };
        let Some(symbol) = self.resolution.symbol_at(method.name.span) else {
            return MethodInstance::Missing;
        };
        let Some(types) = concrete(values) else {
            return MethodInstance::Missing;
        };
        MethodInstance::Found(symbol, types)
    }

    pub(in crate::check) fn attach_impl_method(
        &mut self,
        id: SymbolId,
        name: &str,
        span: SourceSpan,
    ) -> bool {
        if !self.nominal_arguments.contains_key(&id) {
            return false;
        }
        let caller = span.file();
        let mut candidates = Vec::new();
        let mut missing_bound = false;
        let mut failed = false;
        for i in 0..self.generic_impls.len() {
            let h = &self.generic_impls[i];
            if !self.trait_visible_to(h.trait_id, caller) {
                continue;
            }
            let Some(method) = h.decl.methods.iter().find(|m| m.name.name == name) else {
                continue;
            };
            let h = h.clone();
            let target = Pattern::Known(Type::Struct(id));
            let values = match self.prove_impl(&h, EMPTY, &target, None, span) {
                Apply::Matched(values) => concrete(values),
                Apply::Limit => {
                    failed = true;
                    continue;
                }
                Apply::Missing => None,
            };
            let Some(values) = values else {
                missing_bound |= self.bind_target(
                    &h.target,
                    &target,
                    &mut vec![None; h.decl.type_params.len()],
                );
                continue;
            };
            candidates.push((h.trait_id, method.clone(), values));
        }
        let mut attached_new = false;
        for (trait_id, method, types) in candidates {
            let Some(template) = self.resolution.symbol_at(method.name.span) else {
                continue;
            };
            let key = (template, types);
            let already_attached = self
                .trait_method_candidates
                .get(&(Type::Struct(id), name.to_owned()))
                .is_some_and(|existing| {
                    existing.iter().any(|(existing_trait, info)| {
                        *existing_trait == trait_id
                            && self.instance_symbols.get(&key) == Some(&info.symbol)
                    })
                });
            if already_attached {
                attached_new = true;
                continue;
            }
            let before = self.diagnostics.len();
            self.request_instance(template, &key.1, span);
            if self.diagnostics.len() > before {
                failed = true;
                continue;
            }
            let Some(&symbol) = self.instance_symbols.get(&key) else {
                continue;
            };
            let Some(instance) = self.info.instances.iter().find(|req| req.target == symbol) else {
                continue;
            };
            let params = instance
                .params
                .iter()
                .skip(1)
                .map(|p| instance.resolve(p.slot))
                .collect::<Option<Vec<_>>>();
            let (Some(params), Some(return_type)) = (params, instance.resolve(instance.result))
            else {
                continue;
            };
            let method_info = MethodInfo {
                symbol,
                receiver: method.receiver.map(|r| r.mode),
                params,
                param_modes: method.params.iter().map(|p| p.mode).collect(),
                param_names: method.params.iter().map(|p| p.name.name.clone()).collect(),
                return_type,
            };
            if let Some(info) = self.info.structs.iter_mut().find(|s| s.symbol == id) {
                info.methods.insert(name.to_owned(), method_info.clone());
            }
            self.trait_method_candidates
                .entry((Type::Struct(id), name.to_owned()))
                .or_default()
                .push((trait_id, method_info));
            attached_new = true;
        }
        let visible_existing = self
            .trait_method_candidates
            .get(&(Type::Struct(id), name.to_owned()))
            .is_some_and(|existing| {
                existing
                    .iter()
                    .any(|(trait_id, _)| self.trait_visible_to(*trait_id, caller))
            });
        if !attached_new && !visible_existing && missing_bound {
            self.error(
                DiagnosticCode::TRAIT_BOUND_NOT_SATISFIED,
                format!("implementation bounds for `{name}` are not satisfied"),
                span,
            );
            return true;
        }
        failed
    }
}

fn concrete(values: Vec<Pattern>) -> Option<Vec<Type>> {
    values
        .into_iter()
        .map(|p| match p {
            Pattern::Known(ty) => Some(ty),
            _ => None,
        })
        .collect()
}
