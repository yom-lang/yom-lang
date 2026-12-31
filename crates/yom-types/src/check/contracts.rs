//! Trait contract validation and effective contract construction (P4.19-P4.20).

use super::*;

/// One clause in an implementation's effective contract.
#[derive(Clone, Debug, PartialEq)]
pub struct EffectiveContractClause {
    /// Original trait or implementation clause, retaining its source span.
    pub clause: ContractClause,
    /// Resolved-symbol substitutions applied while lowering this clause.
    pub symbol_overrides: Vec<(SymbolId, SymbolId)>,
}

/// Effective contract inherited and refined by one implementation method.
#[derive(Clone, Debug, PartialEq)]
pub struct EffectiveContracts {
    /// Trait clauses first, followed by additive implementation ensures.
    pub clauses: Vec<EffectiveContractClause>,
    /// Canonical result pseudo-binding used by all result references.
    pub result_symbol: Option<SymbolId>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum NormName {
    Receiver,
    Parameter(usize),
    Result,
    Symbol(SymbolId),
    Fallback(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum NormExpr {
    Bool(bool),
    Int(u128),
    Float(u64),
    String(String),
    Name(NormName),
    Unary {
        op: UnaryOp,
        operand: Box<NormExpr>,
    },
    Binary {
        op: BinaryOp,
        left: Box<NormExpr>,
        right: Box<NormExpr>,
    },
    Call {
        type_args: Option<Vec<String>>,
        callee: Box<NormExpr>,
        args: Vec<NormExpr>,
    },
    Member {
        object: Box<NormExpr>,
        field: String,
    },
    Index {
        object: Box<NormExpr>,
        index: Box<NormExpr>,
    },
    StructLit {
        type_name: String,
        fields: Vec<(String, NormExpr)>,
    },
    ArrayLit(Vec<NormExpr>),
    ArrayRepeat {
        value: Box<NormExpr>,
        count: usize,
    },
    Old(Box<NormExpr>),
    MutArg(Box<NormExpr>),
    MoveArg(Box<NormExpr>),
    Propagate(Box<NormExpr>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct NormClause {
    kind: ContractKind,
    selector: Option<String>,
    expr: NormExpr,
}

struct ImplSymbols {
    receiver: Option<SymbolId>,
    params: Vec<Option<SymbolId>>,
}

impl TypeChecker<'_, '_> {
    /// Type-check trait method contracts in their universal declaration
    /// context. Expressions depending on generic/Self values are rejected
    /// because they cannot be proved valid for every implementation.
    fn trait_contract_type(&self, ty: Type) -> Type {
        match ty {
            Type::Error => Type::Error,
            Type::Enum(symbol) if symbol.index() == u32::MAX as usize => Type::Error,
            Type::Struct(symbol) if self.struct_templates.contains_key(&symbol) => Type::Error,
            Type::Enum(symbol) if self.enum_templates.contains_key(&symbol) => Type::Error,
            other => other,
        }
    }

    pub(super) fn check_trait_contracts(&mut self, declaration: &yom_ast::TraitDecl) {
        for method in &declaration.methods {
            if method.contracts.is_empty() || self.invalid_trait_methods.contains(&method.name.span)
            {
                continue;
            }
            let Some((param_types, raw_return_type)) =
                self.trait_method_types.get(&method.name.span).cloned()
            else {
                continue;
            };
            let return_type = self.trait_contract_type(raw_return_type);
            self.begin_context(return_type, None);
            for (param, raw_ty) in method.params.iter().zip(param_types) {
                let ty = self.trait_contract_type(raw_ty);
                if ty.is_error() {
                    continue;
                }
                if let Some(symbol) = self.resolution.symbol_at(param.name.span) {
                    self.local_types.insert(symbol, ty);
                    self.info.record_symbol(symbol, ty);
                }
            }
            let fixed_result = !return_type.is_error();
            let compiler_result_return = method.return_type.as_ref().is_some_and(|ty| {
                ty.array.is_none()
                    && ty.qualifier.is_none()
                    && ty.name.name == "Result"
                    && !self.struct_symbols.contains_key("Result")
                    && !self.enum_symbols.contains_key("Result")
                    && ty.type_args.as_deref().is_some_and(|args| args.len() == 2)
            });
            for clause in &method.contracts {
                if let Some(selector) = &clause.selector {
                    if clause.kind != ContractKind::Ensures {
                        self.error(
                            DiagnosticCode::SYNTAX_ERROR,
                            "`Result.<tag>:` outcome selectors are only allowed in `ensures` clauses",
                            selector.span,
                        );
                        continue;
                    }
                    if selector.tag.name != "Ok" && selector.tag.name != "Err" {
                        self.error(
                            DiagnosticCode::INVALID_RESULT_SELECTOR,
                            format!(
                                "unknown `Result` outcome selector `Result.{}`; the allowed tags are `Result.Ok` and `Result.Err`",
                                selector.tag.name
                            ),
                            selector.span,
                        );
                        continue;
                    }
                    if !compiler_result_return {
                        self.error(
                            DiagnosticCode::INVALID_RESULT_SELECTOR,
                            format!(
                                "`Result.{}:` selectors require the method to return a compiler-known `Result[T, E]`",
                                selector.tag.name
                            ),
                            selector.span,
                        );
                        continue;
                    }
                }
                let before = self.diagnostics.len();
                let previous = self.in_ensures;
                self.in_ensures = clause.kind == ContractKind::Ensures;
                self.check_predicate(&clause.expr, "contract");
                self.in_ensures = previous;
                if self.diagnostics.len() == before
                    && !self.fixed_expression(
                        &clause.expr,
                        Some(clause.kind == ContractKind::Ensures && fixed_result),
                    )
                {
                    self.error(
                        DiagnosticCode::INVALID_GENERIC,
                        "use a concrete scalar parameter, result or fixed field in this trait contract; it must type-check for every implementation",
                        clause.span,
                    );
                }
            }
        }
    }

    /// Validate implementation clauses against inherited trait clauses and
    /// record the effective contracts used by HIR lowering.
    pub(super) fn prepare_trait_contracts(&mut self, module: &Module) {
        for implementation in &module.impls {
            let Some(&trait_symbol) = self.trait_symbols.get(&implementation.trait_ref.name.name)
            else {
                continue;
            };
            let Some(declaration) = self.trait_declarations.get(&trait_symbol).copied().cloned()
            else {
                continue;
            };
            if !implementation.type_params.is_empty()
                && !self
                    .generic_impls
                    .iter()
                    .any(|header| header.decl.span == implementation.span)
            {
                continue;
            }
            for method in &implementation.methods {
                let Some(method_symbol) = self.resolution.symbol_at(method.name.span) else {
                    continue;
                };
                if implementation.type_params.is_empty()
                    && !self
                        .trait_method_symbols
                        .values()
                        .any(|symbol| *symbol == method_symbol)
                {
                    continue;
                }
                let Some(trait_method) = declaration
                    .methods
                    .iter()
                    .find(|candidate| candidate.name.name == method.name.name)
                else {
                    continue;
                };
                let Some(plan) = self.effective_contract_plan(trait_method, method) else {
                    continue;
                };
                if !plan.clauses.is_empty() || plan.result_symbol.is_some() {
                    self.info.effective_contracts.insert(method_symbol, plan);
                }
            }
        }
    }

    fn effective_contract_plan(
        &mut self,
        trait_method: &yom_ast::TraitMethod,
        implementation: &Function,
    ) -> Option<EffectiveContracts> {
        let trait_symbols = ImplSymbols {
            receiver: trait_method
                .receiver
                .and_then(|receiver| self.resolution.symbol_at(receiver.span)),
            params: trait_method
                .params
                .iter()
                .map(|param| self.resolution.symbol_at(param.name.span))
                .collect(),
        };
        let impl_symbols = ImplSymbols {
            receiver: implementation
                .receiver
                .and_then(|receiver| self.resolution.symbol_at(receiver.span)),
            params: implementation
                .params
                .iter()
                .map(|param| self.resolution.symbol_at(param.name.span))
                .collect(),
        };
        let inherited_norms: Vec<NormClause> = trait_method
            .contracts
            .iter()
            .map(|clause| normalize_clause(clause, &trait_symbols, self.resolution))
            .collect();
        let mut inherited_overrides: Vec<(SymbolId, SymbolId)> = Vec::new();
        if let (Some(trait_receiver), Some(impl_receiver)) =
            (trait_symbols.receiver, impl_symbols.receiver)
            && trait_receiver != impl_receiver
        {
            inherited_overrides.push((trait_receiver, impl_receiver));
        }
        for (trait_param, impl_param) in trait_symbols.params.iter().zip(&impl_symbols.params) {
            if let (Some(trait_param), Some(impl_param)) = (*trait_param, *impl_param)
                && trait_param != impl_param
            {
                inherited_overrides.push((trait_param, impl_param));
            }
        }
        let trait_result_symbol = trait_method
            .contracts
            .iter()
            .find_map(|clause| expression_result_symbol(&clause.expr, self.resolution));
        let impl_result_symbol = implementation
            .contracts
            .iter()
            .find_map(|clause| expression_result_symbol(&clause.expr, self.resolution));

        let mut additive_indices = Vec::new();
        for (index, clause) in implementation.contracts.iter().enumerate() {
            let normalized = normalize_clause(clause, &impl_symbols, self.resolution);
            match clause.kind {
                ContractKind::Requires => {
                    let matched = inherited_norms.iter().any(|inherited| {
                        inherited.kind == ContractKind::Requires && *inherited == normalized
                    });
                    if !matched {
                        self.error(
                            DiagnosticCode::INVALID_TRAIT_IMPL,
                            format!(
                                "implementation of method `{}` adds or changes a `requires` clause; implementations cannot strengthen inherited preconditions",
                                implementation.name.name
                            ),
                            clause.span,
                        );
                    }
                }
                ContractKind::Ensures => {
                    let matched = inherited_norms.iter().any(|inherited| {
                        inherited.kind == ContractKind::Ensures && *inherited == normalized
                    });
                    if !matched {
                        additive_indices.push(index);
                    }
                }
            }
        }
        let additive_result_symbol = additive_indices.iter().find_map(|&index| {
            expression_result_symbol(&implementation.contracts[index].expr, self.resolution)
        });
        let result_symbol = trait_result_symbol.or(additive_result_symbol);
        let mut clauses = Vec::new();
        for clause in &trait_method.contracts {
            clauses.push(EffectiveContractClause {
                clause: clause.clone(),
                symbol_overrides: inherited_overrides.clone(),
            });
        }
        for index in additive_indices {
            let clause = implementation.contracts[index].clone();
            let mut overrides = Vec::new();
            if let (Some(canonical), Some(impl_result)) = (result_symbol, impl_result_symbol)
                && canonical != impl_result
            {
                overrides.push((impl_result, canonical));
            }
            clauses.push(EffectiveContractClause {
                clause,
                symbol_overrides: overrides,
            });
        }
        Some(EffectiveContracts {
            clauses,
            result_symbol,
        })
    }
}

fn normalize_clause(
    clause: &ContractClause,
    symbols: &ImplSymbols,
    resolution: &Resolution,
) -> NormClause {
    NormClause {
        kind: clause.kind,
        selector: clause
            .selector
            .as_ref()
            .map(|selector| selector.tag.name.clone()),
        expr: normalize_expr(&clause.expr, symbols, resolution),
    }
}

fn normalize_name(ident: &Ident, symbols: &ImplSymbols, resolution: &Resolution) -> NormName {
    let Some(symbol) = resolution.symbol_at(ident.span) else {
        return NormName::Fallback(ident.name.clone());
    };
    if symbols.receiver == Some(symbol) {
        return NormName::Receiver;
    }
    if let Some(index) = symbols
        .params
        .iter()
        .position(|candidate| *candidate == Some(symbol))
    {
        return NormName::Parameter(index);
    }
    if resolution
        .symbols()
        .get(symbol)
        .is_some_and(|entry| entry.kind == SymbolKind::Result)
    {
        return NormName::Result;
    }
    NormName::Symbol(symbol)
}

fn normalize_type_expr(ty: &TypeExpr) -> String {
    if let Some(array) = &ty.array {
        return format!(
            "[{}; {}]",
            normalize_type_expr(&array.element),
            array.length
        );
    }
    let name = match &ty.qualifier {
        Some(qualifier) => format!("{}.{}", qualifier.name, ty.name.name),
        None => ty.name.name.clone(),
    };
    match &ty.type_args {
        Some(args) => format!(
            "{name}[{}]",
            args.iter()
                .map(normalize_type_expr)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        None => name,
    }
}

fn normalize_expr(expr: &Expr, symbols: &ImplSymbols, resolution: &Resolution) -> NormExpr {
    match &expr.kind {
        ExprKind::BoolLit(value) => NormExpr::Bool(*value),
        ExprKind::IntLit(value) => NormExpr::Int(*value),
        ExprKind::FloatLit(value) => NormExpr::Float(value.to_bits()),
        ExprKind::StringLit(value) => NormExpr::String(value.clone()),
        ExprKind::Name(ident) => NormExpr::Name(normalize_name(ident, symbols, resolution)),
        ExprKind::Unary { op, operand } => NormExpr::Unary {
            op: *op,
            operand: Box::new(normalize_expr(operand, symbols, resolution)),
        },
        ExprKind::Binary { op, left, right } => NormExpr::Binary {
            op: *op,
            left: Box::new(normalize_expr(left, symbols, resolution)),
            right: Box::new(normalize_expr(right, symbols, resolution)),
        },
        ExprKind::Call {
            type_args,
            callee,
            args,
        } => NormExpr::Call {
            type_args: type_args
                .as_ref()
                .map(|args| args.iter().map(normalize_type_expr).collect::<Vec<_>>()),
            callee: Box::new(normalize_expr(callee, symbols, resolution)),
            args: args
                .iter()
                .map(|arg| normalize_expr(arg, symbols, resolution))
                .collect(),
        },
        ExprKind::Member { object, field } => NormExpr::Member {
            object: Box::new(normalize_expr(object, symbols, resolution)),
            field: field.name.clone(),
        },
        ExprKind::Index { object, index } => NormExpr::Index {
            object: Box::new(normalize_expr(object, symbols, resolution)),
            index: Box::new(normalize_expr(index, symbols, resolution)),
        },
        ExprKind::StructLit {
            qualifier,
            type_name,
            fields,
        } => NormExpr::StructLit {
            type_name: match qualifier {
                Some(qualifier) => format!("{}.{}", qualifier.name, type_name.name),
                None => type_name.name.clone(),
            },
            fields: fields
                .iter()
                .map(|field| {
                    (
                        field.name.name.clone(),
                        normalize_expr(&field.value, symbols, resolution),
                    )
                })
                .collect(),
        },
        ExprKind::ArrayLit(elements) => NormExpr::ArrayLit(
            elements
                .iter()
                .map(|element| normalize_expr(element, symbols, resolution))
                .collect(),
        ),
        ExprKind::ArrayRepeat { value, count } => NormExpr::ArrayRepeat {
            value: Box::new(normalize_expr(value, symbols, resolution)),
            count: *count,
        },
        ExprKind::Old(inner) => NormExpr::Old(Box::new(normalize_expr(inner, symbols, resolution))),
        ExprKind::MutArg(inner) => {
            NormExpr::MutArg(Box::new(normalize_expr(inner, symbols, resolution)))
        }
        ExprKind::MoveArg(inner) => {
            NormExpr::MoveArg(Box::new(normalize_expr(inner, symbols, resolution)))
        }
        ExprKind::Propagate(inner) => {
            NormExpr::Propagate(Box::new(normalize_expr(inner, symbols, resolution)))
        }
    }
}

fn expression_result_symbol(expr: &Expr, resolution: &Resolution) -> Option<SymbolId> {
    match &expr.kind {
        ExprKind::BoolLit(_)
        | ExprKind::IntLit(_)
        | ExprKind::FloatLit(_)
        | ExprKind::StringLit(_) => None,
        ExprKind::Name(ident) => resolution.symbol_at(ident.span).filter(|symbol| {
            resolution
                .symbols()
                .get(*symbol)
                .is_some_and(|entry| entry.kind == SymbolKind::Result)
        }),
        ExprKind::Unary { operand, .. }
        | ExprKind::Old(operand)
        | ExprKind::MutArg(operand)
        | ExprKind::MoveArg(operand)
        | ExprKind::Propagate(operand)
        | ExprKind::ArrayRepeat { value: operand, .. } => {
            expression_result_symbol(operand, resolution)
        }
        ExprKind::Binary { left, right, .. } => expression_result_symbol(left, resolution)
            .or_else(|| expression_result_symbol(right, resolution)),
        ExprKind::Call {
            type_args,
            callee,
            args,
        } => {
            let _ = type_args;
            expression_result_symbol(callee, resolution).or_else(|| {
                args.iter()
                    .find_map(|arg| expression_result_symbol(arg, resolution))
            })
        }
        ExprKind::Member { object, .. } => expression_result_symbol(object, resolution),
        ExprKind::Index { object, index } => expression_result_symbol(object, resolution)
            .or_else(|| expression_result_symbol(index, resolution)),
        ExprKind::StructLit { fields, .. } => fields
            .iter()
            .find_map(|field| expression_result_symbol(&field.value, resolution)),
        ExprKind::ArrayLit(elements) => elements
            .iter()
            .find_map(|element| expression_result_symbol(element, resolution)),
    }
}
