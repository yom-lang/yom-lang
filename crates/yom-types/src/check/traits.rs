//! Trait declaration validation (ADR-032, P4.04).

use std::collections::{HashMap, HashSet};

use super::*;

/// Parameter types, modes, names and return type of an implementation method.
type ImplMethodSignature = (Vec<Type>, Vec<ParamMode>, Vec<String>, Type);

/// Returns whether `name` cannot be declared as a trait or type.
fn is_reserved_trait_name(name: &str) -> bool {
    name == "Self"
        || name == "InputError"
        || name == "JsonError"
        || os_enum_from_name(name).is_some()
        || is_reserved_sealed_type(name)
        || is_protocol_trait_name(name)
        || Primitive::from_name(name).is_some()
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
                "{}{}: {}",
                param.mode.modifier(),
                param.name.name,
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
                for param in &method.params {
                    self.validate_trait_type(&param.ty, &declaration.type_params, false);
                }
                if let Some(return_type) = &method.return_type {
                    self.validate_trait_type(return_type, &declaration.type_params, true);
                }
            }
            for supertrait in &declaration.supertraits {
                self.validate_supertrait_reference(declaration, supertrait);
            }
        }
        self.report_supertrait_cycles(module);
        for declaration in &module.traits {
            self.report_conflicting_inherited_methods(declaration);
        }
    }

    fn validate_trait_type(&mut self, ty: &TypeExpr, type_params: &[Ident], allow_void: bool) {
        if let Some(array) = &ty.array {
            self.validate_trait_type(&array.element, type_params, false);
            return;
        }
        let name = ty.name.name.as_str();
        if type_params.iter().any(|param| param.name == name) {
            if ty.type_args.is_some() {
                self.error(
                    DiagnosticCode::INVALID_GENERIC,
                    "a type parameter takes no arguments",
                    ty.span,
                );
            }
            return;
        }
        if name == "Self" {
            if let Some(args) = &ty.type_args {
                for arg in args {
                    self.validate_trait_type(arg, type_params, false);
                }
                self.error(
                    DiagnosticCode::UNKNOWN_TYPE,
                    "`Self` does not take type arguments",
                    ty.span,
                );
            }
            return;
        }
        if let Some(args) = &ty.type_args {
            if name == "Option" {
                for arg in args {
                    self.validate_trait_type(arg, type_params, false);
                }
                if args.len() != 1 {
                    self.error(
                        DiagnosticCode::UNKNOWN_TYPE,
                        format!("`Option` expects 1 type argument, found {}", args.len()),
                        ty.span,
                    );
                }
                return;
            }
            if name == "Result" {
                for (index, arg) in args.iter().enumerate() {
                    self.validate_trait_type(arg, type_params, index == 0);
                }
                if args.len() != 2 {
                    self.error(
                        DiagnosticCode::UNKNOWN_TYPE,
                        format!("`Result` expects 2 type arguments, found {}", args.len()),
                        ty.span,
                    );
                }
                return;
            }
            for arg in args {
                self.validate_trait_type(arg, type_params, false);
            }
            if let Some(template) = self.struct_symbols.get(name).copied() {
                if let Some(decl) = self.struct_templates.get(&template) {
                    if args.len() != decl.type_params.len() {
                        self.error(
                            DiagnosticCode::INVALID_GENERIC,
                            format!(
                                "`{name}` expects {} type arguments, found {}",
                                decl.type_params.len(),
                                args.len()
                            ),
                            ty.span,
                        );
                    }
                } else {
                    self.error(
                        DiagnosticCode::UNKNOWN_TYPE,
                        format!("type `{name}` does not take type arguments"),
                        ty.span,
                    );
                }
                return;
            }
            if let Some(template) = self.enum_symbols.get(name).copied() {
                if let Some((decl, _)) = self.enum_templates.get(&template) {
                    if args.len() != decl.type_params.len() {
                        self.error(
                            DiagnosticCode::INVALID_GENERIC,
                            format!(
                                "`{name}` expects {} type arguments, found {}",
                                decl.type_params.len(),
                                args.len()
                            ),
                            ty.span,
                        );
                    }
                } else {
                    self.error(
                        DiagnosticCode::UNKNOWN_TYPE,
                        format!("type `{name}` does not take type arguments"),
                        ty.span,
                    );
                }
                return;
            }
            self.error(
                DiagnosticCode::UNKNOWN_TYPE,
                format!("unknown type `{name}`"),
                ty.span,
            );
            return;
        }
        match Primitive::from_name(name) {
            Some(Primitive::Void) if !allow_void => {
                self.error(
                    DiagnosticCode::UNKNOWN_TYPE,
                    "`void` is only valid as a function return type",
                    ty.span,
                );
                return;
            }
            Some(_) => return,
            None => {}
        }
        if name == "InputError"
            || name == "JsonError"
            || os_enum_from_name(name).is_some()
            || sealed_type_from_name(name).is_some()
        {
            return;
        }
        if let Some(symbol) = self.struct_symbols.get(name).copied() {
            if let Some(decl) = self.struct_templates.get(&symbol) {
                self.error(
                    DiagnosticCode::INVALID_GENERIC,
                    format!(
                        "`{name}` expects {} type arguments, found 0",
                        decl.type_params.len()
                    ),
                    ty.span,
                );
            }
            return;
        }
        if let Some(symbol) = self.enum_symbols.get(name).copied() {
            if let Some((decl, _)) = self.enum_templates.get(&symbol) {
                self.error(
                    DiagnosticCode::INVALID_GENERIC,
                    format!(
                        "`{name}` expects {} type arguments, found 0",
                        decl.type_params.len()
                    ),
                    ty.span,
                );
            }
            return;
        }
        if name == "Option" || name == "Result" {
            self.error(
                DiagnosticCode::UNKNOWN_TYPE,
                format!("`{name}` requires type arguments"),
                ty.span,
            );
            return;
        }
        self.error(
            DiagnosticCode::UNKNOWN_TYPE,
            format!("unknown type `{name}`"),
            ty.span,
        );
    }

    fn validate_supertrait_reference(
        &mut self,
        declaration: &yom_ast::TraitDecl,
        supertrait: &TypeExpr,
    ) {
        if is_protocol_trait_name(&supertrait.name.name) {
            let expected = usize::from(supertrait.name.name == "Iterator");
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
                self.validate_trait_type(arg, &declaration.type_params, false);
            }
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
            self.validate_trait_type(arg, &declaration.type_params, false);
        }
    }

    fn report_supertrait_cycles(&mut self, module: &Module) {
        let mut graph: HashMap<SymbolId, Vec<SymbolId>> = HashMap::new();
        for declaration in &module.traits {
            let Some(symbol) = self.resolution.symbol_at(declaration.name.span) else {
                continue;
            };
            let edges = declaration
                .supertraits
                .iter()
                .filter_map(|supertrait| self.trait_symbols.get(&supertrait.name.name).copied())
                .collect();
            graph.insert(symbol, edges);
        }
        let mut reported: HashSet<SymbolId> = HashSet::new();
        for &start in graph.keys() {
            let mut stack: Vec<(SymbolId, usize)> = vec![(start, 0)];
            let mut path: Vec<SymbolId> = vec![start];
            while let Some((node, index)) = stack.last_mut() {
                let edges = graph.get(node).cloned().unwrap_or_default();
                if *index >= edges.len() {
                    stack.pop();
                    path.pop();
                    continue;
                }
                let next = edges[*index];
                *index += 1;
                if let Some(position) = path.iter().position(|symbol| *symbol == next) {
                    let cycle = path[position..].to_vec();
                    let fresh = cycle.iter().any(|symbol| !reported.contains(symbol));
                    if fresh {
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
                    continue;
                }
                if !path.contains(&next) {
                    stack.push((next, 0));
                    path.push(next);
                }
            }
        }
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
            if steps > 1024 || path.contains(&symbol) {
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

    fn resolve_impl_type(&mut self, ty: &TypeExpr, target: Type, allow_void: bool) -> Type {
        if let Some(array) = &ty.array {
            let element = self.resolve_impl_type(&array.element, target, false);
            return self.array_type(element, array.length, array.element.span, ty.span);
        }
        if ty.name.name == "Self" {
            if ty.type_args.is_some() {
                self.error(
                    DiagnosticCode::UNKNOWN_TYPE,
                    "`Self` does not take type arguments",
                    ty.span,
                );
                return Type::Error;
            }
            return target;
        }
        if ty.name.name == "Option"
            && let Some(args) = &ty.type_args
        {
            if args.len() != 1 {
                self.error(
                    DiagnosticCode::UNKNOWN_TYPE,
                    format!("`Option` expects 1 type argument, found {}", args.len()),
                    ty.span,
                );
                return Type::Error;
            }
            let inner = self.resolve_impl_type(&args[0], target, false);
            return self.intern_option(inner, ty.span);
        }
        if ty.name.name == "Result"
            && let Some(args) = &ty.type_args
        {
            if args.len() != 2 {
                self.error(
                    DiagnosticCode::UNKNOWN_TYPE,
                    format!("`Result` expects 2 type arguments, found {}", args.len()),
                    ty.span,
                );
                return Type::Error;
            }
            let ok = self.resolve_impl_type(&args[0], target, true);
            let err = self.resolve_impl_type(&args[1], target, false);
            return self.intern_result(ok, err, ty.span);
        }
        self.resolve_type(ty, allow_void)
    }

    fn resolve_trait_type_expr(
        &mut self,
        ty: &TypeExpr,
        declaration: &yom_ast::TraitDecl,
        trait_args: &[Type],
        target: Type,
        allow_void: bool,
    ) -> Type {
        if let Some(array) = &ty.array {
            let element = self.resolve_trait_type_expr(
                &array.element,
                declaration,
                trait_args,
                target,
                false,
            );
            return self.array_type(element, array.length, array.element.span, ty.span);
        }
        if ty.name.name == "Self" {
            if ty.type_args.is_some() {
                self.error(
                    DiagnosticCode::UNKNOWN_TYPE,
                    "`Self` does not take type arguments",
                    ty.span,
                );
                return Type::Error;
            }
            return target;
        }
        if let Some(index) = declaration
            .type_params
            .iter()
            .position(|param| param.name == ty.name.name)
        {
            if ty.type_args.is_some() {
                self.error(
                    DiagnosticCode::INVALID_GENERIC,
                    "a type parameter takes no arguments",
                    ty.span,
                );
                return Type::Error;
            }
            return trait_args.get(index).copied().unwrap_or(Type::Error);
        }
        if ty.name.name == "Option"
            && let Some(args) = &ty.type_args
        {
            if args.len() != 1 {
                self.error(
                    DiagnosticCode::UNKNOWN_TYPE,
                    format!("`Option` expects 1 type argument, found {}", args.len()),
                    ty.span,
                );
                return Type::Error;
            }
            let inner =
                self.resolve_trait_type_expr(&args[0], declaration, trait_args, target, false);
            return self.intern_option(inner, ty.span);
        }
        if ty.name.name == "Result"
            && let Some(args) = &ty.type_args
        {
            if args.len() != 2 {
                self.error(
                    DiagnosticCode::UNKNOWN_TYPE,
                    format!("`Result` expects 2 type arguments, found {}", args.len()),
                    ty.span,
                );
                return Type::Error;
            }
            let ok = self.resolve_trait_type_expr(&args[0], declaration, trait_args, target, true);
            let err =
                self.resolve_trait_type_expr(&args[1], declaration, trait_args, target, false);
            return self.intern_result(ok, err, ty.span);
        }
        self.resolve_type(ty, allow_void)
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
        for param in &method.params {
            let ty = self.resolve_impl_type(&param.ty, target, false);
            params.push(ty);
            modes.push(param.mode);
            names.push(param.name.name.clone());
            if let Some(symbol) = self.resolution.symbol_at(param.name.span) {
                self.info.record_symbol(symbol, ty);
            }
        }
        let return_type = match &method.return_type {
            Some(ty) => self.resolve_impl_type(ty, target, true),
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

    pub(super) fn validate_trait_implementations(&mut self, module: &Module) {
        let mut seen_impls: HashMap<(SymbolId, Vec<Type>, SymbolId), SourceSpan> = HashMap::new();
        let mut attached: HashSet<(SymbolId, String)> = HashSet::new();
        for implementation in &module.impls {
            if let Some(first) = implementation.type_params.first() {
                self.error(
                    DiagnosticCode::INVALID_GENERIC,
                    "generic trait implementations are not supported yet",
                    first.span,
                );
                continue;
            }
            let trait_name = &implementation.trait_ref.name.name;
            let Some(&trait_symbol) = self.trait_symbols.get(trait_name) else {
                let message = if is_protocol_trait_name(trait_name) {
                    format!("implementing protocol trait `{trait_name}` is not supported yet")
                } else {
                    format!("unknown trait `{trait_name}`")
                };
                self.error(
                    DiagnosticCode::INVALID_TRAIT_IMPL,
                    message,
                    implementation.trait_ref.span,
                );
                continue;
            };
            let Some(declaration) = self.trait_declarations.get(&trait_symbol).copied().cloned()
            else {
                continue;
            };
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
                continue;
            }
            let trait_args = args
                .iter()
                .map(|arg| self.resolve_type(arg, false))
                .collect::<Vec<_>>();
            let Some(&target_symbol) = self.struct_symbols.get(&implementation.target.name.name)
            else {
                self.error(
                    DiagnosticCode::INVALID_TRAIT_IMPL,
                    format!(
                        "trait implementation target `{}` must be a concrete struct type in this slice",
                        implementation.target.name.name
                    ),
                    implementation.target.span,
                );
                continue;
            };
            if self.struct_templates.contains_key(&target_symbol)
                || implementation.target.type_args.is_some()
            {
                self.error(
                    DiagnosticCode::INVALID_TRAIT_IMPL,
                    "generic or specialized trait implementation targets are not supported yet",
                    implementation.target.span,
                );
                continue;
            }
            let target_type = Type::Struct(target_symbol);
            let key = (trait_symbol, trait_args.clone(), target_symbol);
            if let Some(previous) = seen_impls.get(&key).copied() {
                self.diagnostics.push(
                    Diagnostic::error(
                        DiagnosticCode::INVALID_TRAIT_IMPL,
                        format!(
                            "duplicate implementation of trait `{trait_name}` for `{}`",
                            self.display_type(target_type)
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
                let Some(trait_method) = declaration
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
                    self.resolve_impl_method_signature(method, target_type)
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
                    expected_params.push(self.resolve_trait_type_expr(
                        &param.ty,
                        &declaration,
                        &trait_args,
                        target_type,
                        false,
                    ));
                    expected_modes.push(param.mode);
                }
                let expected_return = match &trait_method.return_type {
                    Some(ty) => self.resolve_trait_type_expr(
                        ty,
                        &declaration,
                        &trait_args,
                        target_type,
                        true,
                    ),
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
                            self.display_type(target_type)
                        ),
                        method.name.span,
                    );
                    continue;
                }
                let existing = self
                    .info
                    .struct_by_symbol(target_symbol)
                    .and_then(|info| info.methods.get(&name))
                    .cloned();
                if existing.is_some() {
                    if attached.contains(&(target_symbol, name.clone())) {
                        self.ambiguous_methods.insert((target_symbol, name.clone()));
                    } else {
                        self.error(
                            DiagnosticCode::INVALID_TRAIT_IMPL,
                            format!(
                                "implementation of trait `{trait_name}` for `{}` collides with inherent method `{name}`",
                                self.display_type(target_type)
                            ),
                            method.name.span,
                        );
                        continue;
                    }
                } else {
                    if let Some(method_symbol) = self.resolution.symbol_at(method.name.span)
                        && let Some(info) = self
                            .info
                            .structs
                            .iter_mut()
                            .find(|info| info.symbol == target_symbol)
                    {
                        info.methods.insert(
                            name.clone(),
                            MethodInfo {
                                symbol: method_symbol,
                                receiver: method.receiver.map(|receiver| receiver.mode),
                                params: params.clone(),
                                param_modes: modes.clone(),
                                param_names: names.clone(),
                                return_type,
                            },
                        );
                    }
                    attached.insert((target_symbol, name.clone()));
                }
            }
            for trait_method in &declaration.methods {
                if !provided.contains_key(&trait_method.name.name) {
                    self.error(
                        DiagnosticCode::INVALID_TRAIT_IMPL,
                        format!(
                            "missing method `{}` required by trait `{trait_name}` for `{}`",
                            trait_method.name.name,
                            self.display_type(target_type)
                        ),
                        implementation.span,
                    );
                }
            }
        }
    }
}
