//! Emit concrete functions only after module symbols have been relocated.

use crate::CallTarget;
use crate::{
    HirBlock, HirExpr, HirExprKind, HirFunction, HirModule, HirParam, HirStmt, HirStmtKind,
};
use yom_diagnostics::{Diagnostic, DiagnosticCode};
use yom_types::{GenericReturn, MAX_GENERIC_INSTANCES};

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
        let local = |index: usize, span| {
            let param = params.get(index).ok_or_else(malformed)?;
            Ok::<_, Box<Diagnostic>>(HirExpr {
                kind: HirExprKind::Local(param.symbol),
                ty: param.ty,
                span,
            })
        };
        let ty = instance
            .result
            .resolve(&instance.arguments)
            .ok_or_else(malformed)?;
        let kind = match &instance.returned {
            GenericReturn::Parameter(index) => {
                let expr = local(*index, instance.value_span)?;
                if expr.ty != ty {
                    return Err(malformed());
                }
                expr.kind
            }
            GenericReturn::Call { target, args } => HirExprKind::Call {
                target: CallTarget::Function(*target),
                args: args
                    .iter()
                    .map(|&(i, span)| local(i, span))
                    .collect::<Result<_, _>>()?,
            },
        };
        let value = HirExpr {
            kind,
            ty,
            span: instance.value_span,
        };
        emitted.push(HirFunction {
            symbol: instance.target,
            name: format!("{}${}", instance.name, instance.target.index()),
            is_pub: false,
            receiver: None,
            owner_struct: None,
            destruction_hook_for: None,
            return_type: value.ty,
            params,
            contracts: pending.contracts.clone(),
            result_symbol: instance.result_symbol,
            body: HirBlock {
                span: instance.block_span,
                statements: vec![HirStmt {
                    kind: HirStmtKind::Return { value: Some(value) },
                    span: instance.return_span,
                }],
            },
            span: instance.span,
        });
    }
    module.functions.extend(emitted);
    module.instances.clear();
    Ok(count)
}
