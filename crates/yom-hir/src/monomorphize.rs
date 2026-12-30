//! Emit concrete functions only after module symbols have been relocated.

use crate::CallTarget;
use crate::{
    HirBlock, HirExpr, HirExprKind, HirFunction, HirModule, HirParam, HirStmt, HirStmtKind,
};
use yom_diagnostics::{Diagnostic, DiagnosticCode};
use yom_types::{GenericInstance, MAX_GENERIC_INSTANCES};

fn specialize_block(
    block: &crate::TemplateBlock,
    instance: &GenericInstance,
    params: &[HirParam],
    result: yom_types::Type,
) -> Option<HirBlock> {
    use crate::{TemplateStmt, TemplateValue};
    let binding = |index: usize| {
        let &(_, symbol, slot) = instance.locals.get(index)?;
        Some((symbol, slot?.resolve(&instance.arguments)?))
    };
    let operand = |value: &TemplateValue| match value {
        TemplateValue::Call(..) => None,
        TemplateValue::Local(index, span) => {
            let (symbol, ty) = binding(*index)?;
            Some(HirExpr {
                kind: HirExprKind::Local(symbol),
                ty,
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
    };
    let expression = |value: &TemplateValue, ty| match value {
        TemplateValue::Call(site, args) => Some(HirExpr {
            kind: HirExprKind::Call {
                target: CallTarget::Function(*instance.targets.get(site)?),
                args: args.iter().map(operand).collect::<Option<_>>()?,
            },
            ty,
            span: *site,
        }),
        _ => operand(value).filter(|expr| expr.ty == ty),
    };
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
            TemplateStmt::Assign(index, value) => {
                let (symbol, target_ty) = binding(*index)?;
                HirStmtKind::Assign {
                    target: crate::HirLValue::Local(symbol),
                    target_ty,
                    op: crate::AssignOp::Assign,
                    value: expression(value, target_ty)?,
                }
            }
            TemplateStmt::Local(local) => local.kind.clone(),
            TemplateStmt::Return(value) => HirStmtKind::Return {
                value: Some(expression(value, result)?),
            },
            TemplateStmt::Assert(condition) => HirStmtKind::Assert {
                condition: condition.clone(),
            },
            TemplateStmt::If(condition, yes, no) => HirStmtKind::If {
                condition: condition.clone(),
                then_block: specialize_block(yes, instance, params, result)?,
                else_block: match no {
                    Some(no) => Some(specialize_block(no, instance, params, result)?),
                    None => None,
                },
            },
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
    if let Some(excess) = module.instances.get(MAX_GENERIC_INSTANCES) {
        return Err(Box::new(
            Diagnostic::error(
                DiagnosticCode::INVALID_GENERIC,
                "merged generic instance limit exceeded; reduce distinct type arguments",
            )
            .with_span(excess.request.call_span),
        ));
    }
    let count = module.instances.len();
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
            let ty = p.slot.resolve(&instance.arguments).ok_or_else(malformed)?;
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
        let ty = instance
            .result
            .resolve(&instance.arguments)
            .ok_or_else(malformed)?;
        let body = specialize_block(&pending.block, instance, &params, ty).ok_or_else(malformed)?;
        emitted.push(HirFunction {
            symbol: instance.target,
            name: format!("{}${}", instance.name, instance.target.index()),
            is_pub: false,
            receiver: None,
            owner_struct: None,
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
