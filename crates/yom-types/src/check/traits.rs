//! Trait declaration validation (ADR-032, P4.04).

use std::collections::{HashMap, HashSet};

use super::*;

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
}
