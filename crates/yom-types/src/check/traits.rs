//! Trait declaration validation (ADR-032, P4.04).

use std::collections::{HashMap, HashSet};

use super::generics::{BoundContext, ConcreteImplHeader, Pattern, Proof};
use super::*;

/// Parameter types, modes, names and return type of an implementation method.
type ImplMethodSignature = (Vec<Type>, Vec<ParamMode>, Vec<String>, Type);

/// Deterministic bound for inherited-signature conflict traversal.
const MAX_TRAIT_ANCESTOR_STATES: usize = 4096;

enum RequiredSupertrait {
    User(SymbolId, Vec<Type>),
    Protocol(String, Vec<Type>),
}

/// Returns whether `name` cannot be declared as a trait or type.
fn is_reserved_trait_name(name: &str) -> bool {
    name == "Self"
        || name == "InputError"
        || name == "JsonError"
        || os_enum_from_name(name).is_some()
        || is_reserved_sealed_type(name)
        || is_protocol_trait_name(name)
        || crate::collection::CollectionKind::from_name(name).is_some()
        || Primitive::from_name(name).is_some()
}

fn find_self_type(ty: &TypeExpr) -> Option<SourceSpan> {
    if ty.name.name == "Self" {
        return Some(ty.span);
    }
    if let Some(array) = &ty.array
        && let Some(span) = find_self_type(&array.element)
    {
        return Some(span);
    }
    ty.type_args
        .as_deref()
        .unwrap_or_default()
        .iter()
        .find_map(find_self_type)
}

/// Structural spelling of a type expression, substituting trait parameters.
fn type_expr_key(ty: &TypeExpr, substitutions: &HashMap<String, String>) -> String {
    if let Some(array) = &ty.array {
        return format!(
            "[{}; {}]",
            type_expr_key(&array.element, substitutions),
            array.length
        );
    }
    if ty.type_args.is_none()
        && let Some(value) = substitutions.get(&ty.name.name)
    {
        return value.clone();
    }
    match &ty.type_args {
        Some(args) => format!(
            "{}[{}]",
            ty.name.name,
            args.iter()
                .map(|arg| type_expr_key(arg, substitutions))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        None => ty.name.name.clone(),
    }
}

/// Structural signature key used to compare inherited trait methods.
fn trait_method_signature(
    method: &yom_ast::TraitMethod,
    substitutions: &HashMap<String, String>,
) -> String {
    let receiver = match method.receiver {
        Some(receiver) => match receiver.mode {
            yom_ast::ReceiverMode::Value => "self",
            yom_ast::ReceiverMode::Mut => "mut self",
        },
        None => "<missing>",
    };
    let params = method
        .params
        .iter()
        .map(|param| {
            format!(
                "{}:{}",
                param.mode.modifier(),
                type_expr_key(&param.ty, substitutions)
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    let result = method
        .return_type
        .as_ref()
        .map(|ty| type_expr_key(ty, substitutions))
        .unwrap_or_else(|| "void".to_owned());
    format!("fn({receiver}; {params}) -> {result}")
}

impl<'m> TypeChecker<'_, 'm> {
    pub(super) fn validate_nominal_instance_bounds(&mut self) {
        let mut checked: HashSet<(SymbolId, Vec<Type>)> = HashSet::new();
        loop {
            let pending = self
                .nominal_instances
                .keys()
                .filter(|key| !checked.contains(*key))
                .cloned()
                .collect::<Vec<_>>();
            if pending.is_empty() {
                break;
            }
            for key in pending {
                if !checked.insert(key.clone()) {
                    continue;
                }
                let (name, params, bounds, declaration_span) =
                    if let Some(decl) = self.struct_templates.get(&key.0).copied() {
                        (
                            decl.name.name.clone(),
                            decl.type_params.clone(),
                            decl.type_param_bounds.clone(),
                            decl.name.span,
                        )
                    } else if let Some((decl, _)) = self.enum_templates.get(&key.0) {
                        (
                            decl.name.name.clone(),
                            decl.type_params.clone(),
                            decl.type_param_bounds.clone(),
                            decl.name.span,
                        )
                    } else {
                        continue;
                    };
                if bounds.is_empty() {
                    continue;
                }
                let span = self
                    .nominal_instance_spans
                    .get(&key)
                    .copied()
                    .unwrap_or(declaration_span);
                let _ = self.check_bounds_for(&name, &params, &bounds, &key.1, None, span);
            }
        }
    }

    pub(super) fn validate_trait_declarations(&mut self, module: &Module) {
        for declaration in &module.traits {
            if is_reserved_trait_name(&declaration.name.name) {
                self.error(
                    DiagnosticCode::INVALID_TRAIT,
                    format!(
                        "`{}` is a reserved type or protocol trait name and cannot be declared as a trait",
                        declaration.name.name
                    ),
                    declaration.name.span,
                );
            }
            let mut seen_methods: HashMap<String, SourceSpan> = HashMap::new();
            for method in &declaration.methods {
                let diagnostics_before = self.diagnostics.len();
                if let Some(previous) =
                    seen_methods.insert(method.name.name.clone(), method.name.span)
                {
                    self.diagnostics.push(
                        Diagnostic::error(
                            DiagnosticCode::INVALID_TRAIT,
                            format!(
                                "duplicate method `{}` in trait `{}`",
                                method.name.name, declaration.name.name
                            ),
                        )
                        .with_span(method.name.span)
                        .with_related(RelatedDiagnostic::new(
                            format!("previous declaration of `{}` here", method.name.name),
                            Some(previous),
                        )),
                    );
                }
                if method.receiver.is_none() {
                    self.error(
                        DiagnosticCode::INVALID_TRAIT,
                        format!(
                            "trait method `{}.{}` must declare a `self` or `mut self` receiver",
                            declaration.name.name, method.name.name
                        ),
                        method.name.span,
                    );
                }
                let bindings = TypeBindings {
                    self_type: Some(Type::Error),
                    params: &declaration.type_params,
                    args: &[],
                    validate_only: true,
                };
                let mut param_types = Vec::with_capacity(method.params.len());
                for param in &method.params {
                    let ty = self.resolve_type_with(&param.ty, false, &bindings);
                    param_types.push(ty);
                    self.validate_trait_method_type_bounds(&param.ty, declaration);
                }
                let return_type = if let Some(return_type) = &method.return_type {
                    let ty = self.resolve_type_with(return_type, true, &bindings);
                    self.validate_trait_method_type_bounds(return_type, declaration);
                    ty
                } else {
                    Type::void()
                };
                let (param_types, return_type) = if !method.contracts.is_empty()
                    && self.diagnostics.len() == diagnostics_before
                {
                    let contract_params = method
                        .params
                        .iter()
                        .map(|param| self.trait_contract_type(&param.ty, declaration))
                        .collect();
                    let contract_return = method
                        .return_type
                        .as_ref()
                        .map_or_else(Type::void, |ty| self.trait_contract_type(ty, declaration));
                    (contract_params, contract_return)
                } else {
                    (param_types, return_type)
                };
                self.trait_method_types
                    .insert(method.name.span, (param_types, return_type));
                if self.diagnostics.len() > diagnostics_before {
                    self.invalid_trait_methods.insert(method.name.span);
                }
            }
            for supertrait in &declaration.supertraits {
                self.validate_supertrait_reference(declaration, supertrait);
            }
        }
        for declaration in &module.traits {
            self.report_conflicting_inherited_methods(declaration);
        }
    }

    fn validate_supertrait_reference(
        &mut self,
        declaration: &yom_ast::TraitDecl,
        supertrait: &TypeExpr,
    ) {
        let bindings = TypeBindings {
            self_type: Some(Type::Error),
            params: &declaration.type_params,
            args: &[],
            validate_only: true,
        };
        self.validate_trait_method_type_bounds(supertrait, declaration);
        if is_protocol_trait_name(&supertrait.name.name) {
            let Some(protocol) = Protocol::from_name(&supertrait.name.name) else {
                self.error(
                    DiagnosticCode::INVALID_TRAIT,
                    format!(
                        "protocol trait `{}` is reserved but not available in Alpha 5",
                        supertrait.name.name
                    ),
                    supertrait.span,
                );
                return;
            };
            let expected = protocol.type_arity();
            let args = supertrait.type_args.as_deref().unwrap_or_default();
            if args.len() != expected {
                self.error(
                    DiagnosticCode::INVALID_GENERIC,
                    format!(
                        "protocol trait `{}` expects {expected} type arguments, found {}",
                        supertrait.name.name,
                        args.len()
                    ),
                    supertrait.span,
                );
            }
            for arg in args {
                let _ = self.resolve_type_with(arg, false, &bindings);
            }
            let _ = self.ensure_protocol_trait(&supertrait.name.name, supertrait.span);
            return;
        }
        let Some(&target) = self.trait_symbols.get(&supertrait.name.name) else {
            self.error(
                DiagnosticCode::INVALID_TRAIT,
                format!("unknown supertrait `{}`", supertrait.name.name),
                supertrait.span,
            );
            return;
        };
        let Some(target_decl) = self.trait_declarations.get(&target) else {
            return;
        };
        let args = supertrait.type_args.as_deref().unwrap_or_default();
        if args.len() != target_decl.type_params.len() {
            self.error(
                DiagnosticCode::INVALID_GENERIC,
                format!(
                    "`{}` expects {} type arguments, found {}",
                    target_decl.name.name,
                    target_decl.type_params.len(),
                    args.len()
                ),
                supertrait.span,
            );
        }
        for arg in args {
            let _ = self.resolve_type_with(arg, false, &bindings);
        }
    }

    pub(super) fn report_supertrait_cycles(&mut self, module: &Module) -> bool {
        let mut ordered: Vec<SymbolId> = Vec::with_capacity(module.traits.len());
        let mut graph: HashMap<SymbolId, Vec<SymbolId>> = HashMap::new();
        for declaration in &module.traits {
            let Some(symbol) = self.resolution.symbol_at(declaration.name.span) else {
                continue;
            };
            ordered.push(symbol);
            let edges = declaration
                .supertraits
                .iter()
                .filter_map(|supertrait| self.trait_symbols.get(&supertrait.name.name).copied())
                .collect();
            graph.insert(symbol, edges);
        }
        let mut state: HashMap<SymbolId, u8> = HashMap::new();
        let mut reported: HashSet<SymbolId> = HashSet::new();
        for start in ordered {
            if state.get(&start).copied().unwrap_or(0) != 0 {
                continue;
            }
            state.insert(start, 1);
            let mut stack: Vec<(SymbolId, usize)> = vec![(start, 0)];
            let mut path: Vec<SymbolId> = vec![start];
            while let Some(&(node, edge_index)) = stack.last() {
                let edges = &graph[&node];
                if edge_index >= edges.len() {
                    state.insert(node, 2);
                    stack.pop();
                    path.pop();
                    continue;
                }
                stack.last_mut().expect("stack entry").1 += 1;
                let next = edges[edge_index];
                match state.get(&next).copied().unwrap_or(0) {
                    0 => {
                        state.insert(next, 1);
                        stack.push((next, 0));
                        path.push(next);
                    }
                    1 => {
                        let Some(position) = path.iter().position(|symbol| *symbol == next) else {
                            continue;
                        };
                        let cycle = path[position..].to_vec();
                        if cycle.iter().any(|symbol| !reported.contains(symbol)) {
                            for symbol in &cycle {
                                reported.insert(*symbol);
                            }
                            let mut chain = cycle
                                .iter()
                                .map(|symbol| {
                                    self.trait_declarations
                                        .get(symbol)
                                        .map(|decl| decl.name.name.clone())
                                        .unwrap_or_else(|| "<unknown>".to_owned())
                                })
                                .collect::<Vec<_>>();
                            chain.push(
                                self.trait_declarations
                                    .get(&next)
                                    .map(|decl| decl.name.name.clone())
                                    .unwrap_or_else(|| "<unknown>".to_owned()),
                            );
                            let span = self
                                .trait_declarations
                                .get(&next)
                                .map(|decl| decl.name.span)
                                .unwrap_or(module.span);
                            self.error(
                                DiagnosticCode::INVALID_TRAIT,
                                format!("supertrait cycle: {}", chain.join(" -> ")),
                                span,
                            );
                        }
                    }
                    _ => {}
                }
            }
        }
        !reported.is_empty()
    }

    fn report_conflicting_inherited_methods(&mut self, declaration: &yom_ast::TraitDecl) {
        let child = self.resolution.symbol_at(declaration.name.span);
        let mut pending: Vec<(SymbolId, HashMap<String, String>, HashSet<SymbolId>)> = Vec::new();
        let initial: HashMap<String, String> = HashMap::new();
        for supertrait in &declaration.supertraits {
            let Some(&symbol) = self.trait_symbols.get(&supertrait.name.name) else {
                continue;
            };
            let mut substitutions = HashMap::new();
            if let Some(target) = self.trait_declarations.get(&symbol) {
                for (param, arg) in target
                    .type_params
                    .iter()
                    .zip(supertrait.type_args.as_deref().unwrap_or_default().iter())
                {
                    substitutions.insert(param.name.clone(), type_expr_key(arg, &initial));
                }
            }
            let path = child.into_iter().collect();
            pending.push((symbol, substitutions, path));
        }
        let mut visited: HashSet<(SymbolId, Vec<(String, String)>)> = HashSet::new();
        let mut inherited: HashMap<String, (String, String)> = HashMap::new();
        let mut steps = 0usize;
        while let Some((symbol, substitutions, mut path)) = pending.pop() {
            steps += 1;
            if steps > MAX_TRAIT_ANCESTOR_STATES {
                self.error(
                    DiagnosticCode::INVALID_TRAIT,
                    format!(
                        "supertrait traversal for trait `{}` exceeds the compiler limit of {} states",
                        declaration.name.name, MAX_TRAIT_ANCESTOR_STATES
                    ),
                    declaration.name.span,
                );
                break;
            }
            if path.contains(&symbol) {
                continue;
            }
            let mut key = substitutions
                .iter()
                .map(|(name, value)| (name.clone(), value.clone()))
                .collect::<Vec<_>>();
            key.sort();
            if !visited.insert((symbol, key)) {
                continue;
            }
            path.insert(symbol);
            let Some(ancestor) = self.trait_declarations.get(&symbol).cloned() else {
                continue;
            };
            let ancestor_name = ancestor.name.name.clone();
            for method in &ancestor.methods {
                let signature = trait_method_signature(method, &substitutions);
                if let Some((previous, source)) = inherited.get(&method.name.name) {
                    if previous != &signature {
                        self.error(
                            DiagnosticCode::INVALID_TRAIT,
                            format!(
                                "trait `{}` inherits conflicting signatures for method `{}` from `{}` and `{}`",
                                declaration.name.name,
                                method.name.name,
                                source,
                                ancestor_name
                            ),
                            declaration.name.span,
                        );
                    }
                } else {
                    inherited.insert(method.name.name.clone(), (signature, ancestor_name.clone()));
                }
            }
            for supertrait in &ancestor.supertraits {
                let Some(&next) = self.trait_symbols.get(&supertrait.name.name) else {
                    continue;
                };
                let mut next_substitutions = HashMap::new();
                if let Some(target) = self.trait_declarations.get(&next) {
                    for (param, arg) in target
                        .type_params
                        .iter()
                        .zip(supertrait.type_args.as_deref().unwrap_or_default().iter())
                    {
                        next_substitutions
                            .insert(param.name.clone(), type_expr_key(arg, &substitutions));
                    }
                }
                pending.push((next, next_substitutions, path.clone()));
            }
        }
        let empty = HashMap::new();
        for method in &declaration.methods {
            if let Some((inherited_signature, source)) = inherited.get(&method.name.name) {
                let own = trait_method_signature(method, &empty);
                if own != *inherited_signature {
                    self.error(
                        DiagnosticCode::INVALID_TRAIT,
                        format!(
                            "method `{}` in trait `{}` conflicts with the inherited signature from `{}`",
                            method.name.name, declaration.name.name, source
                        ),
                        method.name.span,
                    );
                }
            }
        }
    }

    pub(super) fn validate_type_parameter_bounds(&mut self, module: &Module) {
        for function in &module.functions {
            self.validate_bound_list(
                &function.name.name,
                &function.type_params,
                &function.type_param_bounds,
                false,
                &[],
            );
        }
        for structure in &module.structs {
            self.validate_bound_list(
                &structure.name.name,
                &structure.type_params,
                &structure.type_param_bounds,
                false,
                &[],
            );
        }
        for enumeration in &module.enums {
            self.validate_bound_list(
                &enumeration.name.name,
                &enumeration.type_params,
                &enumeration.type_param_bounds,
                false,
                &[],
            );
        }
        for declaration in &module.traits {
            self.validate_bound_list(
                &declaration.name.name,
                &declaration.type_params,
                &declaration.type_param_bounds,
                true,
                &declaration.supertraits,
            );
        }
        for implementation in &module.impls {
            self.validate_bound_list(
                &implementation.trait_ref.name.name,
                &implementation.type_params,
                &implementation.type_param_bounds,
                true,
                &[],
            );
        }
    }

    fn validate_bound_list(
        &mut self,
        owner: &str,
        type_params: &[Ident],
        bounds: &[Vec<TypeExpr>],
        allow_self: bool,
        self_bounds: &[TypeExpr],
    ) {
        let bindings = TypeBindings {
            self_type: allow_self.then_some(Type::Error),
            params: type_params,
            args: &[],
            validate_only: true,
        };
        for (index, param) in type_params.iter().enumerate() {
            for bound in bounds.get(index).into_iter().flatten() {
                if !allow_self && let Some(span) = find_self_type(bound) {
                    self.error(
                        DiagnosticCode::UNKNOWN_TYPE,
                        "`Self` is only valid inside a trait or implementation signature",
                        span,
                    );
                    continue;
                }
                let mut context_params = type_params.to_vec();
                let mut context_bounds = bounds.to_vec();
                let self_pattern = if allow_self {
                    let index = context_params.len();
                    context_params.push(Ident::new("Self", bound.span));
                    context_bounds.push(self_bounds.to_vec());
                    Some(Pattern::Parameter(index))
                } else {
                    None
                };
                let context = BoundContext {
                    type_params: &context_params,
                    type_param_bounds: &context_bounds,
                };
                self.validate_type_expr_bounds(bound, context, self_pattern.as_ref(), bound.span);
                let name = bound.name.name.as_str();
                if is_protocol_trait_name(name) {
                    let Some(protocol) = Protocol::from_name(name) else {
                        self.error(
                            DiagnosticCode::INVALID_GENERIC,
                            format!(
                                "protocol trait `{name}` is reserved but not available in Alpha 5"
                            ),
                            bound.span,
                        );
                        continue;
                    };
                    let expected = protocol.type_arity();
                    let args = bound.type_args.as_deref().unwrap_or_default();
                    if args.len() != expected {
                        self.error(
                            DiagnosticCode::INVALID_GENERIC,
                            format!(
                                "protocol trait `{name}` expects {expected} type arguments, found {}",
                                args.len()
                            ),
                            bound.span,
                        );
                    }
                    for arg in args {
                        let _ = self.resolve_type_with(arg, false, &bindings);
                    }
                    let _ = self.ensure_protocol_trait(name, bound.span);
                    continue;
                }
                let Some(&trait_symbol) = self.trait_symbols.get(name) else {
                    self.error(
                        DiagnosticCode::INVALID_GENERIC,
                        format!(
                            "unknown trait `{name}` in bound for type parameter `{}` of `{owner}`",
                            param.name
                        ),
                        bound.span,
                    );
                    continue;
                };
                let Some(declaration) = self.trait_declarations.get(&trait_symbol).cloned() else {
                    continue;
                };
                let args = bound.type_args.as_deref().unwrap_or_default();
                if args.len() != declaration.type_params.len() {
                    self.error(
                        DiagnosticCode::INVALID_GENERIC,
                        format!(
                            "`{name}` expects {} type arguments, found {}",
                            declaration.type_params.len(),
                            args.len()
                        ),
                        bound.span,
                    );
                    continue;
                }
                for arg in args {
                    let _ = self.resolve_type_with(arg, false, &bindings);
                }
            }
        }
    }

    pub(super) fn check_type_parameter_bounds(
        &mut self,
        function: &Function,
        types: &[Type],
        span: SourceSpan,
    ) -> bool {
        self.check_bounds_for(
            &function.name.name,
            &function.type_params,
            &function.type_param_bounds,
            types,
            None,
            span,
        )
    }

    pub(super) fn check_bounds_for(
        &mut self,
        owner: &str,
        type_params: &[Ident],
        bounds: &[Vec<TypeExpr>],
        types: &[Type],
        self_type: Option<Type>,
        span: SourceSpan,
    ) -> bool {
        if types.iter().any(|ty| ty.is_error()) {
            return true;
        }
        let mut satisfied = true;
        for (index, param) in type_params.iter().enumerate() {
            let Some(&target) = types.get(index) else {
                continue;
            };
            let bounds = bounds.get(index).map(Vec::as_slice).unwrap_or_default();
            let mut seen_protocols: HashSet<(String, Vec<Type>)> = HashSet::new();
            let mut seen_traits: HashSet<(SymbolId, Vec<Type>)> = HashSet::new();
            for bound in bounds {
                let name = bound.name.name.as_str();
                if is_protocol_trait_name(name) {
                    let Some(protocol) = Protocol::from_name(name) else {
                        self.error(
                            DiagnosticCode::TRAIT_BOUND_NOT_SATISFIED,
                            format!(
                                "`{}` does not satisfy protocol bound `{name}` on type parameter `{}` of `{}`; the protocol is reserved but not available in Alpha 5",
                                self.display_type(target),
                                param.name,
                                owner
                            ),
                            span,
                        );
                        satisfied = false;
                        continue;
                    };
                    let bindings = TypeBindings {
                        self_type,
                        params: type_params,
                        args: types,
                        validate_only: false,
                    };
                    let bound_args = bound
                        .type_args
                        .as_deref()
                        .unwrap_or_default()
                        .iter()
                        .map(|arg| self.resolve_type_with(arg, false, &bindings))
                        .collect::<Vec<_>>();
                    if !seen_protocols.insert((name.to_owned(), bound_args.clone())) {
                        continue;
                    }
                    let implemented =
                        match self.protocol_bound_proof(protocol, target, &bound_args, span) {
                            Proof::Proven => true,
                            Proof::Limit => return false,
                            Proof::Missing => false,
                        };
                    if !implemented {
                        self.error(
                            DiagnosticCode::TRAIT_BOUND_NOT_SATISFIED,
                            format!(
                                "`{}` does not satisfy protocol bound `{name}` on type parameter `{}` of `{}`",
                                self.display_type(target), param.name, owner
                            ),
                            span,
                        );
                        satisfied = false;
                    }
                    continue;
                }
                let Some(&trait_symbol) = self.trait_symbols.get(name) else {
                    continue;
                };
                let bindings = TypeBindings {
                    self_type,
                    params: type_params,
                    args: types,
                    validate_only: false,
                };
                let bound_args = bound
                    .type_args
                    .as_deref()
                    .unwrap_or_default()
                    .iter()
                    .map(|arg| self.resolve_type_with(arg, false, &bindings))
                    .collect::<Vec<_>>();
                if !seen_traits.insert((trait_symbol, bound_args.clone())) {
                    continue;
                }
                let mut implemented = self.trait_implementations.iter().any(|record| {
                    record.trait_symbol == trait_symbol
                        && record.trait_args == bound_args
                        && record.target == target
                });
                if !implemented {
                    match self.generic_implements(target, trait_symbol, &bound_args, span) {
                        Proof::Proven => implemented = true,
                        Proof::Limit => return false,
                        Proof::Missing => {}
                    }
                }
                if !implemented {
                    let required = if bound_args.is_empty() {
                        name.to_owned()
                    } else {
                        format!(
                            "{name}[{}]",
                            bound_args
                                .iter()
                                .map(|ty| self.display_type(*ty))
                                .collect::<Vec<_>>()
                                .join(", ")
                        )
                    };
                    self.error(
                        DiagnosticCode::TRAIT_BOUND_NOT_SATISFIED,
                        format!(
                            "`{}` does not implement trait `{required}` required by type parameter `{}` of `{}`",
                            self.display_type(target), param.name, owner
                        ),
                        span,
                    );
                    satisfied = false;
                }
            }
        }
        satisfied
    }

    pub(super) fn trait_visible_to(&self, trait_symbol: SymbolId, caller: SourceId) -> bool {
        if self.protocol_traits.contains_key(&trait_symbol) {
            return true;
        }
        let Some(declaration) = self.trait_declarations.get(&trait_symbol) else {
            return false;
        };
        if declaration.name.span.file() == caller {
            return true;
        }
        if !declaration.is_pub {
            return false;
        }
        let Some((module_path, _)) = declaration.name.name.rsplit_once('.') else {
            return false;
        };
        self.file_imports
            .get(&caller)
            .is_some_and(|imports| imports.contains(module_path))
    }

    pub(super) fn impl_locality_ok(
        &self,
        implementation: SourceSpan,
        trait_declaration: SourceSpan,
        target_declaration: Option<SourceSpan>,
    ) -> bool {
        implementation.file() == trait_declaration.file()
            || target_declaration.is_some_and(|span| span.file() == implementation.file())
    }

    fn type_declaration_span(&self, ty: Type) -> Option<SourceSpan> {
        let symbol = match ty {
            Type::Struct(id) | Type::Enum(id) => {
                if let Some((template, _)) = self.nominal_arguments.get(&id) {
                    *template
                } else {
                    id
                }
            }
            _ => return None,
        };
        self.resolution
            .symbols()
            .get(symbol)
            .and_then(|entry| entry.span)
    }

    fn resolve_impl_method_signature(
        &mut self,
        method: &Function,
        target: Type,
    ) -> Option<ImplMethodSignature> {
        let receiver = method.receiver?;
        let receiver_mode = match receiver.mode {
            yom_ast::ReceiverMode::Mut => ParamMode::MutReceiver,
            yom_ast::ReceiverMode::Value => ParamMode::Read,
        };
        if let Some(symbol) = self.resolution.symbol_at(receiver.span) {
            self.info.record_symbol(symbol, target);
        }
        let mut params = Vec::with_capacity(method.params.len());
        let mut modes = Vec::with_capacity(method.params.len());
        let mut names = Vec::with_capacity(method.params.len());
        let bindings = TypeBindings {
            self_type: Some(target),
            params: &[],
            args: &[],
            validate_only: false,
        };
        for param in &method.params {
            let ty = self.resolve_type_with(&param.ty, false, &bindings);
            params.push(ty);
            modes.push(param.mode);
            names.push(param.name.name.clone());
            if let Some(symbol) = self.resolution.symbol_at(param.name.span) {
                self.info.record_symbol(symbol, ty);
            }
        }
        let return_type = match &method.return_type {
            Some(ty) => self.resolve_type_with(ty, true, &bindings),
            None => Type::void(),
        };
        if let Some(method_symbol) = self.resolution.symbol_at(method.name.span) {
            self.info.record_function_return(method_symbol, return_type);
            let mut all_params = vec![target];
            all_params.extend(params.iter().copied());
            let mut all_modes = vec![receiver_mode];
            all_modes.extend(modes.iter().copied());
            let mut all_names = vec!["self".to_owned()];
            all_names.extend(names.iter().cloned());
            self.info.method_infos.push((
                method_symbol,
                FunctionInfo {
                    params: all_params.clone(),
                    param_modes: all_modes.clone(),
                    param_names: all_names.clone(),
                    return_type,
                },
            ));
            self.signatures.insert(
                method_symbol,
                FunctionSig {
                    params: all_params,
                    param_modes: all_modes,
                    param_names: all_names,
                    return_type,
                },
            );
        }
        Some((params, modes, names, return_type))
    }

    fn collect_required_supertraits(
        &mut self,
        declaration: &yom_ast::TraitDecl,
        declaration_args: &[Type],
        target_type: Type,
    ) -> Vec<RequiredSupertrait> {
        let mut pending: Vec<(Option<SymbolId>, String, Vec<Type>)> = Vec::new();
        for supertrait in &declaration.supertraits {
            let bindings = TypeBindings {
                self_type: Some(target_type),
                params: &declaration.type_params,
                args: declaration_args,
                validate_only: false,
            };
            let args = supertrait
                .type_args
                .as_deref()
                .unwrap_or_default()
                .iter()
                .map(|arg| self.resolve_type_with(arg, false, &bindings))
                .collect::<Vec<_>>();
            let symbol = self
                .trait_symbols
                .get(&supertrait.name.name)
                .copied()
                .or_else(|| {
                    if is_protocol_trait_name(&supertrait.name.name) {
                        self.ensure_protocol_trait(&supertrait.name.name, supertrait.span)
                    } else {
                        None
                    }
                });
            pending.push((symbol, supertrait.name.name.clone(), args));
        }
        let mut required = Vec::new();
        let mut visited: HashSet<(SymbolId, Vec<Type>)> = HashSet::new();
        let mut visited_protocols: HashSet<(String, Vec<Type>)> = HashSet::new();
        let mut states = 0usize;
        while let Some((symbol, name, args)) = pending.pop() {
            let Some(symbol) = symbol else {
                if is_protocol_trait_name(&name)
                    && visited_protocols.insert((name.clone(), args.clone()))
                {
                    required.push(RequiredSupertrait::Protocol(name, args));
                }
                continue;
            };
            if !visited.insert((symbol, args.clone())) {
                continue;
            }
            states += 1;
            if states > MAX_TRAIT_ANCESTOR_STATES {
                self.error(
                    DiagnosticCode::INVALID_TRAIT_IMPL,
                    format!(
                        "supertrait requirements for trait `{}` exceed the compiler limit of {} states",
                        declaration.name.name, MAX_TRAIT_ANCESTOR_STATES
                    ),
                    declaration.name.span,
                );
                break;
            }
            required.push(RequiredSupertrait::User(symbol, args.clone()));
            let Some(child) = self.trait_declarations.get(&symbol).cloned() else {
                continue;
            };
            let child_params = child.type_params.clone();
            for supertrait in &child.supertraits {
                let bindings = TypeBindings {
                    self_type: Some(target_type),
                    params: &child_params,
                    args: &args,
                    validate_only: false,
                };
                let next_args = supertrait
                    .type_args
                    .as_deref()
                    .unwrap_or_default()
                    .iter()
                    .map(|arg| self.resolve_type_with(arg, false, &bindings))
                    .collect::<Vec<_>>();
                let next_symbol = self
                    .trait_symbols
                    .get(&supertrait.name.name)
                    .copied()
                    .or_else(|| {
                        if is_protocol_trait_name(&supertrait.name.name) {
                            self.ensure_protocol_trait(&supertrait.name.name, supertrait.span)
                        } else {
                            None
                        }
                    });
                pending.push((next_symbol, supertrait.name.name.clone(), next_args));
            }
        }
        required
    }

    pub(super) fn validate_trait_implementations(
        &mut self,
        module: &'m Module,
    ) -> (Vec<bool>, Vec<Option<ConcreteImplHeader>>) {
        struct ImplementationHeader {
            trait_symbol: SymbolId,
            trait_ref_span: SourceSpan,
            declaration: yom_ast::TraitDecl,
            trait_args: Vec<Type>,
            target_type: Type,
        }
        let mut headers: Vec<Option<ImplementationHeader>> = Vec::with_capacity(module.impls.len());
        let mut concrete: Vec<Option<ConcreteImplHeader>> =
            (0..module.impls.len()).map(|_| None).collect();
        let mut locality = vec![true; module.impls.len()];
        let mut declared_impls = HashSet::new();
        for (index, implementation) in module.impls.iter().enumerate() {
            if !implementation.type_params.is_empty() {
                headers.push(None);
                continue;
            }
            let trait_name = &implementation.trait_ref.name.name;
            if let Some(protocol) = Protocol::from_name(trait_name) {
                if !protocol.allows_manual_impl() {
                    self.error(
                        DiagnosticCode::INVALID_TRAIT_IMPL,
                        format!(
                            "manual implementation of protocol trait `{trait_name}` is not allowed; the compiler derives it automatically"
                        ),
                        implementation.trait_ref.span,
                    );
                    headers.push(None);
                    continue;
                }
                let _ = self.ensure_protocol_trait(trait_name, implementation.trait_ref.span);
            }
            let Some(&trait_symbol) = self.trait_symbols.get(trait_name) else {
                let message = if is_protocol_trait_name(trait_name) {
                    format!(
                        "protocol trait `{trait_name}` is reserved but not available in Alpha 5"
                    )
                } else {
                    format!("unknown trait `{trait_name}`")
                };
                self.error(
                    DiagnosticCode::INVALID_TRAIT_IMPL,
                    message,
                    implementation.trait_ref.span,
                );
                headers.push(None);
                continue;
            };
            let Some(declaration) = self.trait_declarations.get(&trait_symbol).cloned() else {
                headers.push(None);
                continue;
            };
            let diagnostics_before = self.diagnostics.len();
            let target_type = self.resolve_type(&implementation.target, false);
            if self.diagnostics.len() > diagnostics_before || target_type.is_error() {
                headers.push(None);
                continue;
            }
            let supported_target = match target_type {
                Type::Struct(_) => true,
                Type::Primitive(Primitive::Void) => false,
                Type::Primitive(_) => true,
                Type::Enum(id) => {
                    self.enum_symbols.get(&implementation.target.name.name) == Some(&id)
                }
                _ => false,
            };
            if !supported_target {
                self.error(
                    DiagnosticCode::INVALID_TRAIT_IMPL,
                    format!(
                        "trait implementation target `{}` must be a struct, concrete user enum or non-void primitive",
                        implementation.target.name.name
                    ),
                    implementation.target.span,
                );
                headers.push(None);
                continue;
            }
            if self.is_resource_ty(target_type) {
                self.error(
                    DiagnosticCode::INVALID_TRAIT_IMPL,
                    "resource trait implementation targets are not supported yet",
                    implementation.target.span,
                );
                headers.push(None);
                continue;
            }
            if !self.impl_locality_ok(
                implementation.span,
                declaration.name.span,
                self.type_declaration_span(target_type),
            ) {
                locality[index] = false;
                self.error(
                    DiagnosticCode::INVALID_TRAIT_IMPL,
                    "trait implementation must be in the same package as the trait or implementing type",
                    implementation.span,
                );
            }
            let args = implementation
                .trait_ref
                .type_args
                .as_deref()
                .unwrap_or_default();
            if args.len() != declaration.type_params.len() {
                self.error(
                    DiagnosticCode::INVALID_GENERIC,
                    format!(
                        "`{trait_name}` expects {} type arguments, found {}",
                        declaration.type_params.len(),
                        args.len()
                    ),
                    implementation.trait_ref.span,
                );
                headers.push(None);
                continue;
            }
            let trait_bindings = TypeBindings {
                self_type: Some(target_type),
                params: &[],
                args: &[],
                validate_only: false,
            };
            let before = self.diagnostics.len();
            let trait_args = args
                .iter()
                .map(|arg| self.resolve_type_with(arg, false, &trait_bindings))
                .collect::<Vec<_>>();
            if self.diagnostics.len() > before || trait_args.iter().any(|ty| ty.is_error()) {
                headers.push(None);
                continue;
            }
            declared_impls.insert((trait_symbol, trait_args.clone(), target_type));
            concrete[index] = Some(ConcreteImplHeader {
                trait_id: trait_symbol,
                target: target_type,
                args: trait_args.clone(),
            });
            headers.push(Some(ImplementationHeader {
                trait_symbol,
                trait_ref_span: implementation.trait_ref.span,
                declaration,
                trait_args,
                target_type,
            }));
        }
        let record_base = self.trait_implementations.len();
        let mut valid_headers: Vec<bool> = headers.iter().map(Option::is_some).collect();
        loop {
            self.trait_implementations.truncate(record_base);
            for (index, header) in headers.iter().enumerate() {
                if !valid_headers[index] {
                    continue;
                }
                if let Some(header) = header {
                    self.trait_implementations.push(TraitImplementationRecord {
                        trait_symbol: header.trait_symbol,
                        trait_args: header.trait_args.clone(),
                        target: header.target_type,
                    });
                }
            }
            let mut changed = false;
            for (index, header) in headers.iter().enumerate() {
                if !valid_headers[index] {
                    continue;
                }
                let Some(header) = header else {
                    valid_headers[index] = false;
                    changed = true;
                    continue;
                };
                if !self.check_bounds_for(
                    &header.declaration.name.name,
                    &header.declaration.type_params,
                    &header.declaration.type_param_bounds,
                    &header.trait_args,
                    Some(header.target_type),
                    header.trait_ref_span,
                ) {
                    valid_headers[index] = false;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        let mut seen_impls = HashMap::new();
        let mut attached = HashSet::new();
        for (index, implementation) in module.impls.iter().enumerate() {
            let Some(header) = &headers[index] else {
                continue;
            };
            if !valid_headers[index] {
                continue;
            }
            let trait_name = &header.declaration.name.name;
            let key = (
                header.trait_symbol,
                header.trait_args.clone(),
                header.target_type,
            );
            if let Some(previous) = seen_impls.get(&key).copied() {
                self.diagnostics.push(
                    Diagnostic::error(
                        DiagnosticCode::INVALID_TRAIT_IMPL,
                        format!(
                            "duplicate implementation of trait `{trait_name}` for `{}`",
                            self.display_type(header.target_type)
                        ),
                    )
                    .with_span(implementation.span)
                    .with_related(RelatedDiagnostic::new(
                        "first implementation here",
                        Some(previous),
                    )),
                );
            } else {
                seen_impls.insert(key, implementation.span);
            }
            let required = self.collect_required_supertraits(
                &header.declaration,
                &header.trait_args,
                header.target_type,
            );
            for requirement in required {
                let (super_name, super_args, user_symbol) = match requirement {
                    RequiredSupertrait::User(symbol, args) => {
                        let name = self
                            .trait_declarations
                            .get(&symbol)
                            .map(|decl| decl.name.name.clone())
                            .unwrap_or_else(|| "<unknown>".to_owned());
                        (name, args, Some(symbol))
                    }
                    RequiredSupertrait::Protocol(name, args) => (name, args, None),
                };
                if let Some(super_symbol) = user_symbol {
                    if let Some(protocol) = self.protocol_trait(super_symbol) {
                        match self.protocol_bound_proof(
                            protocol,
                            header.target_type,
                            &super_args,
                            implementation.span,
                        ) {
                            Proof::Proven => continue,
                            Proof::Limit => {
                                valid_headers[index] = false;
                                continue;
                            }
                            Proof::Missing => {}
                        }
                    }
                    if declared_impls.contains(&(
                        super_symbol,
                        super_args.clone(),
                        header.target_type,
                    )) {
                        continue;
                    }
                    match self.generic_implements(
                        header.target_type,
                        super_symbol,
                        &super_args,
                        implementation.span,
                    ) {
                        Proof::Proven => continue,
                        Proof::Limit => {
                            valid_headers[index] = false;
                            continue;
                        }
                        Proof::Missing => {}
                    }
                }
                let args_display = if super_args.is_empty() {
                    String::new()
                } else {
                    format!(
                        "[{}]",
                        super_args
                            .iter()
                            .map(|ty| self.display_type(*ty))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                };
                let message = if user_symbol.is_some() {
                    format!(
                        "missing implementation of supertrait `{super_name}{args_display}` for `{}` required by trait `{trait_name}`",
                        self.display_type(header.target_type)
                    )
                } else {
                    format!(
                        "trait `{trait_name}` requires protocol supertrait `{super_name}{args_display}` for `{}`; protocol trait `{super_name}` is not available",
                        self.display_type(header.target_type)
                    )
                };
                valid_headers[index] = false;
                self.error(
                    DiagnosticCode::INVALID_TRAIT_IMPL,
                    message,
                    implementation.trait_ref.span,
                );
            }
            let expected_bindings = TypeBindings {
                self_type: Some(header.target_type),
                params: &header.declaration.type_params,
                args: &header.trait_args,
                validate_only: false,
            };
            let mut provided: HashMap<String, SourceSpan> = HashMap::new();
            for method in &implementation.methods {
                let name = method.name.name.clone();
                if let Some(previous) = provided.insert(name.clone(), method.name.span) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            DiagnosticCode::INVALID_TRAIT_IMPL,
                            format!(
                                "duplicate method `{name}` in implementation of trait `{trait_name}`"
                            ),
                        )
                        .with_span(method.name.span)
                        .with_related(RelatedDiagnostic::new(
                            format!("previous declaration of `{name}` here"),
                            Some(previous),
                        )),
                    );
                    continue;
                }
                let Some(trait_method) = header
                    .declaration
                    .methods
                    .iter()
                    .find(|candidate| candidate.name.name == name)
                else {
                    self.error(
                        DiagnosticCode::INVALID_TRAIT_IMPL,
                        format!("trait `{trait_name}` has no method `{name}`"),
                        method.name.span,
                    );
                    continue;
                };
                let Some((params, modes, names, return_type)) =
                    self.resolve_impl_method_signature(method, header.target_type)
                else {
                    self.error(
                        DiagnosticCode::INVALID_TRAIT_IMPL,
                        format!(
                            "method `{name}` in implementation of trait `{trait_name}` must declare a `self` or `mut self` receiver"
                        ),
                        method.name.span,
                    );
                    continue;
                };
                let expected_receiver = trait_method.receiver.map(|receiver| match receiver.mode {
                    yom_ast::ReceiverMode::Mut => ParamMode::MutReceiver,
                    yom_ast::ReceiverMode::Value => ParamMode::Read,
                });
                let actual_receiver = method.receiver.map(|receiver| match receiver.mode {
                    yom_ast::ReceiverMode::Mut => ParamMode::MutReceiver,
                    yom_ast::ReceiverMode::Value => ParamMode::Read,
                });
                let mut expected_params = Vec::with_capacity(trait_method.params.len());
                let mut expected_modes = Vec::with_capacity(trait_method.params.len());
                for param in &trait_method.params {
                    expected_params.push(self.resolve_type_with(
                        &param.ty,
                        false,
                        &expected_bindings,
                    ));
                    expected_modes.push(param.mode);
                }
                let expected_return = match &trait_method.return_type {
                    Some(ty) => self.resolve_type_with(ty, true, &expected_bindings),
                    None => Type::void(),
                };
                if expected_receiver != actual_receiver
                    || expected_modes != modes
                    || expected_params != params
                    || expected_return != return_type
                {
                    self.error(
                        DiagnosticCode::INVALID_TRAIT_IMPL,
                        format!(
                            "method `{name}` in implementation of trait `{trait_name}` for `{}` does not match the trait signature",
                            self.display_type(header.target_type)
                        ),
                        method.name.span,
                    );
                    continue;
                }
                let Some(method_symbol) = self.resolution.symbol_at(method.name.span) else {
                    continue;
                };
                self.trait_method_symbols.insert(
                    TraitMethodKey {
                        trait_symbol: header.trait_symbol,
                        trait_args: header.trait_args.clone(),
                        target: header.target_type,
                        method: name.clone(),
                    },
                    method_symbol,
                );
                let info = MethodInfo {
                    symbol: method_symbol,
                    receiver: method.receiver.map(|receiver| receiver.mode),
                    params,
                    param_modes: modes,
                    param_names: names,
                    return_type,
                };
                let has_method = self.receiver_method(header.target_type, &name).is_some();
                if has_method && !attached.contains(&(header.target_type, name.clone())) {
                    self.error(
                        DiagnosticCode::INVALID_TRAIT_IMPL,
                        format!(
                            "implementation of trait `{trait_name}` for `{}` collides with inherent method `{name}`",
                            self.display_type(header.target_type)
                        ),
                        method.name.span,
                    );
                    continue;
                }
                if has_method {
                    self.ambiguous_methods
                        .insert((header.target_type, name.clone()));
                } else {
                    if let Type::Struct(id) = header.target_type {
                        let Some(struct_info) =
                            self.info.structs.iter_mut().find(|info| info.symbol == id)
                        else {
                            continue;
                        };
                        struct_info.methods.insert(name.clone(), info.clone());
                    } else {
                        self.non_struct_methods
                            .entry(header.target_type)
                            .or_default()
                            .insert(name.clone(), info.clone());
                    }
                    attached.insert((header.target_type, name.clone()));
                }
                self.trait_method_candidates
                    .entry((header.target_type, name))
                    .or_default()
                    .push((header.trait_symbol, info));
            }
            for trait_method in &header.declaration.methods {
                if !provided.contains_key(&trait_method.name.name) {
                    self.error(
                        DiagnosticCode::INVALID_TRAIT_IMPL,
                        format!(
                            "missing method `{}` required by trait `{trait_name}` for `{}`",
                            trait_method.name.name,
                            self.display_type(header.target_type)
                        ),
                        implementation.span,
                    );
                }
            }
        }
        let valid_body = headers
            .iter()
            .enumerate()
            .map(|(index, header)| header.is_some() && valid_headers[index] && locality[index])
            .collect();
        (valid_body, concrete)
    }
}
