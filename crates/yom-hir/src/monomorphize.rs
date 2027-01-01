//! Emit concrete functions only after module symbols have been relocated.

use crate::CallTarget;
use crate::{
    HirBlock, HirExpr, HirExprKind, HirFunction, HirModule, HirParam, HirStmt, HirStmtKind,
};
use std::collections::HashMap;
use yom_diagnostics::{Diagnostic, DiagnosticCode};
use yom_resolve::SymbolId;
use yom_types::{GenericInstance, MAX_GENERIC_INSTANCES, Type};

fn specialize_value(
    value: &crate::TemplateValue,
    instance: &GenericInstance,
    params: &[HirParam],
    results: &HashMap<SymbolId, Type>,
) -> Option<HirExpr> {
    use crate::TemplateValue;
    match value {
        TemplateValue::Convert(span, row, ty, operand) => Some(HirExpr {
            kind: HirExprKind::Call {
                target: CallTarget::Convert(*row),
                args: vec![specialize_value(operand, instance, params, results)?],
            },
            ty: *ty,
            span: *span,
        }),
        TemplateValue::Struct(span, fields) => {
            let ty = instance.resolve(*instance.literals.get(span)?)?;
            let Type::Struct(struct_symbol) = ty else {
                return None;
            };
            let fields = fields
                .iter()
                .map(|(i, value)| Some((*i, specialize_value(value, instance, params, results)?)))
                .collect::<Option<_>>()?;
            Some(HirExpr {
                kind: HirExprKind::StructLit {
                    struct_symbol,
                    fields,
                },
                ty,
                span: *span,
            })
        }
        TemplateValue::Member(span, field, object) => {
            let &(field_index, slot) = instance.projections.get(span)?;
            let object = Box::new(specialize_value(object, instance, params, results)?);
            let Type::Struct(struct_symbol) = object.ty else {
                return None;
            };
            Some(HirExpr {
                ty: instance.resolve(slot)?,
                span: *span,
                kind: HirExprKind::Member {
                    object,
                    field: field.clone(),
                    struct_symbol,
                    field_index,
                },
            })
        }
        TemplateValue::Argument(span, mode, inner) => {
            let inner = Box::new(specialize_value(inner, instance, params, results)?);
            Some(HirExpr {
                ty: inner.ty,
                span: *span,
                kind: match mode {
                    yom_ast::ParamMode::Take => HirExprKind::MoveArg(inner),
                    yom_ast::ParamMode::Mut => HirExprKind::MutArg(inner),
                    _ => return None,
                },
            })
        }
        TemplateValue::Variant(site, variant_index, args) => {
            let enum_symbol = instance.constructor(*site)?;
            Some(HirExpr {
                kind: HirExprKind::EnumLit {
                    enum_symbol,
                    variant_index: *variant_index,
                    args: args
                        .iter()
                        .map(|arg| specialize_value(arg, instance, params, results))
                        .collect::<Option<_>>()?,
                },
                ty: Type::Enum(enum_symbol),
                span: *site,
            })
        }
        TemplateValue::Call(site, args) => {
            if let Some(call) = instance.collection_call(*site) {
                let modes = call.op.modes_with(call.copy_a, call.copy_b);
                let lowered_args = args
                    .iter()
                    .enumerate()
                    .map(|(index, arg)| {
                        let arg = match (modes.get(index), arg) {
                            (
                                Some(yom_ast::ParamMode::Read),
                                crate::TemplateValue::Argument(_, yom_ast::ParamMode::Take, inner),
                            ) => inner.as_ref(),
                            _ => arg,
                        };
                        specialize_value(arg, instance, params, results)
                    })
                    .collect::<Option<Vec<_>>>()?;
                return Some(HirExpr {
                    kind: HirExprKind::Call {
                        target: CallTarget::Collection {
                            op: call.op,
                            hash: call.hash_method,
                            equals: call.equals_method,
                            copy_a: call.copy_a,
                            copy_b: call.copy_b,
                        },
                        args: lowered_args,
                    },
                    ty: call.result,
                    span: *site,
                });
            }
            let lowered_args = args
                .iter()
                .map(|arg| specialize_value(arg, instance, params, results))
                .collect::<Option<Vec<_>>>()?;
            let target = *instance.targets.get(site)?;
            Some(HirExpr {
                kind: HirExprKind::Call {
                    target: CallTarget::Function(target),
                    args: lowered_args,
                },
                ty: *results.get(&target)?,
                span: *site,
            })
        }
        TemplateValue::Print(site, receiver) => {
            let target = *instance.targets.get(site)?;
            let receiver = specialize_value(receiver, instance, params, results)?;
            let text = HirExpr {
                kind: HirExprKind::Call {
                    target: CallTarget::Function(target),
                    args: vec![receiver],
                },
                ty: *results.get(&target)?,
                span: *site,
            };
            Some(HirExpr {
                kind: HirExprKind::Call {
                    target: CallTarget::Print,
                    args: vec![text],
                },
                ty: Type::void(),
                span: *site,
            })
        }
        TemplateValue::Local(index, span) => {
            let &(_, symbol, slot) = instance.locals.get(*index)?;
            Some(HirExpr {
                kind: HirExprKind::Local(symbol),
                ty: instance.resolve(slot?)?,
                span: *span,
            })
        }
        TemplateValue::Fixed(expr) => Some(expr.clone()),
        TemplateValue::Parameter(index, span) => {
            let p = params.get(*index)?;
            Some(HirExpr {
                kind: HirExprKind::Local(p.symbol),
                ty: p.ty,
                span: *span,
            })
        }
    }
}

fn specialize_block(
    block: &crate::TemplateBlock,
    instance: &GenericInstance,
    params: &[HirParam],
    result: Type,
    results: &HashMap<SymbolId, Type>,
) -> Option<HirBlock> {
    use crate::TemplateStmt;
    let binding = |index: usize| {
        let &(_, symbol, slot) = instance.locals.get(index)?;
        Some((symbol, instance.resolve(slot?)?))
    };
    let expression =
        |value, ty| specialize_value(value, instance, params, results).filter(|expr| expr.ty == ty);
    let mut statements = Vec::with_capacity(block.statements.len());
    for (span, stmt) in &block.statements {
        let kind = match stmt {
            TemplateStmt::Bind(index, name, mutable, value) => {
                let (symbol, ty) = binding(*index)?;
                HirStmtKind::Let {
                    symbol,
                    name: name.clone(),
                    mutable: *mutable,
                    ty,
                    value: Some(expression(value, ty)?),
                }
            }
            TemplateStmt::Assign(target, value) => {
                let target = specialize_value(target, instance, params, results)?;
                let HirExprKind::Local(symbol) = target.kind else {
                    return None;
                };
                let target_ty = target.ty;
                HirStmtKind::Assign {
                    target: crate::HirLValue::Local(symbol),
                    target_ty,
                    op: crate::AssignOp::Assign,
                    value: expression(value, target_ty)?,
                }
            }
            TemplateStmt::Fixed(stmt) => stmt.kind.clone(),
            TemplateStmt::Expr(value) => {
                HirStmtKind::Expr(specialize_value(value, instance, params, results)?)
            }
            TemplateStmt::While(condition, invariants, body) => HirStmtKind::While {
                condition: expression(condition, Type::bool())?,
                invariants: invariants.clone(),
                body: specialize_block(body, instance, params, result, results)?,
            },
            TemplateStmt::For {
                local,
                name,
                mutable,
                access,
                source,
                invariants,
                body,
            } => {
                let &(_, symbol, slot) = instance.locals.get(*local)?;
                let binding_type = instance.resolve(slot?)?;
                let info = instance.for_source(*span)?;
                let source = match source {
                    crate::TemplateForSource::Range { start, end } => {
                        if info.kind != yom_types::ForSourceKind::Range {
                            return None;
                        }
                        crate::HirForSource::Range {
                            ty: info.item,
                            start: Box::new(specialize_value(start, instance, params, results)?),
                            end: Box::new(specialize_value(end, instance, params, results)?),
                        }
                    }
                    crate::TemplateForSource::Value(value) => {
                        let value = specialize_value(value, instance, params, results)?;
                        match info.kind {
                            yom_types::ForSourceKind::Array => {
                                let Type::Array { length, .. } = value.ty else {
                                    return None;
                                };
                                crate::HirForSource::Array {
                                    length,
                                    value: Box::new(value),
                                }
                            }
                            yom_types::ForSourceKind::List => crate::HirForSource::List {
                                value: Box::new(value),
                            },
                            yom_types::ForSourceKind::MapKeys => crate::HirForSource::MapKeys {
                                value: Box::new(value),
                            },
                            yom_types::ForSourceKind::Set => crate::HirForSource::Set {
                                value: Box::new(value),
                            },
                            yom_types::ForSourceKind::Iterator => crate::HirForSource::Iterator {
                                item: info.item,
                                next_method: info.next_method?,
                                option_type: info.option_type?,
                                value: Box::new(value),
                            },
                            yom_types::ForSourceKind::Range => return None,
                        }
                    }
                };
                HirStmtKind::For {
                    symbol,
                    name: name.clone(),
                    binding_type,
                    binding_mutable: *mutable,
                    access: *access,
                    source,
                    invariants: invariants.clone(),
                    body: specialize_block(body, instance, params, result, results)?,
                }
            }
            TemplateStmt::Return(value) => HirStmtKind::Return {
                value: Some(expression(value, result)?),
            },
            TemplateStmt::Assert(condition) => HirStmtKind::Assert {
                condition: expression(condition, Type::bool())?,
            },
            TemplateStmt::If(condition, yes, no) => HirStmtKind::If {
                condition: expression(condition, Type::bool())?,
                then_block: specialize_block(yes, instance, params, result, results)?,
                else_block: match no {
                    Some(no) => Some(specialize_block(no, instance, params, result, results)?),
                    None => None,
                },
            },
            TemplateStmt::Match(scrutinee, arms) => {
                let scrutinee = specialize_value(scrutinee, instance, params, results)?;
                let Type::Enum(enum_symbol) = scrutinee.ty else {
                    return None;
                };
                let arms = arms
                    .iter()
                    .map(|arm| {
                        Some(crate::HirMatchArm {
                            enum_symbol,
                            variant_index: arm.variant_index,
                            variant_name: arm.variant_name.clone(),
                            bindings: arm.bindings.clone(),
                            body: specialize_block(&arm.body, instance, params, result, results)?,
                            pattern_span: arm.pattern_span,
                            span: arm.span,
                        })
                    })
                    .collect::<Option<_>>()?;
                HirStmtKind::Match { scrutinee, arms }
            }
        };
        statements.push(HirStmt { kind, span: *span });
    }
    Some(HirBlock {
        statements,
        span: block.span,
    })
}

/// Materialize each unique request. Returns the number of emitted functions.
/// No symbolic body or partial expansion may reach MIR.
pub fn monomorphize(module: &mut HirModule) -> Result<usize, Box<Diagnostic>> {
    if let Some(span) = module
        .structs
        .iter()
        .filter(|s| s.is_specialization)
        .map(|s| s.span)
        .chain(
            module
                .enums
                .iter()
                .filter(|e| e.is_specialization)
                .map(|e| e.span),
        )
        .chain(module.instances.iter().map(|i| i.request.call_span))
        .nth(MAX_GENERIC_INSTANCES)
    {
        return Err(Box::new(
            Diagnostic::error(
                DiagnosticCode::INVALID_GENERIC,
                "merged generic instance limit exceeded; reduce distinct type arguments",
            )
            .with_span(span),
        ));
    }
    let count = module.instances.len();
    // Recursive, forward and trait-dispatched calls can reference targets
    // already emitted or reserved for later emission.
    let mut results: HashMap<_, _> = module
        .functions
        .iter()
        .map(|function| (function.symbol, function.return_type))
        .collect();
    results.extend(
        module
            .instances
            .iter()
            .map(|pending| &pending.request)
            .filter_map(|r| Some((r.target, r.resolve(r.result)?))),
    );
    let mut emitted = Vec::with_capacity(count);
    for pending in &module.instances {
        let instance = &pending.request;
        let malformed = || {
            Box::new(
                Diagnostic::error(
                    DiagnosticCode::INTERNAL_ERROR,
                    "invalid generic parameter mapping in checked HIR",
                )
                .with_span(instance.span),
            )
        };
        let mut params = Vec::with_capacity(instance.params.len());
        for p in &instance.params {
            let ty = instance.resolve(p.slot).ok_or_else(malformed)?;
            if ty.is_error() || ty.is_void() {
                return Err(malformed());
            }
            params.push(HirParam {
                symbol: p.symbol,
                name: p.name.clone(),
                mode: p.mode,
                ty,
                span: p.span,
            });
        }
        let ty = *results.get(&instance.target).ok_or_else(malformed)?;
        let body = specialize_block(&pending.block, instance, &params, ty, &results)
            .ok_or_else(malformed)?;
        emitted.push(HirFunction {
            symbol: instance.target,
            name: format!("{}${}", instance.name, instance.target.index()),
            is_pub: false,
            receiver: instance.receiver,
            owner_struct: match instance.receiver {
                Some(_) => match params.first().map(|p| p.ty) {
                    Some(Type::Struct(symbol)) => Some(symbol),
                    _ => return Err(malformed()),
                },
                None => None,
            },
            destruction_hook_for: None,
            return_type: ty,
            params,
            contracts: pending.contracts.clone(),
            result_symbol: instance.result_symbol,
            body,
            span: instance.span,
        });
    }
    module.functions.extend(emitted);
    module.instances.clear();
    Ok(count)
}
