//! Native foreign-call HIR mapping (ADR-034): a module-member call
//! whose resolved placeholder is present in the driver-supplied
//! `foreign_targets` map lowers to `CallTarget::Foreign(span)`;
//! the same program through plain `lower_module` keeps ordinary
//! `CallTarget::Function` dispatch.

use std::collections::HashMap;

use yom_hir::{
    CallTarget, HirExprKind, HirModule, HirStmtKind, lower_module, lower_module_with_foreign,
};
use yom_lexer::lex;
use yom_parser::parse;
use yom_resolve::{
    ImportedModule, ModuleExport, ModuleExportKind, resolve_module, resolve_module_with_imports,
};
use yom_source::{SourceId, SourceMap, SourceSpan};
use yom_types::{FunctionInfo, check_module, check_module_with_external};

fn lower_case(foreign_span: Option<SourceSpan>) -> (HirModule, yom_resolve::SymbolId) {
    let mut module_sources = SourceMap::new();
    let module_id = module_sources.add_file(
        "bytecount.yom",
        "pub fn count(input: string) -> int:\n    return 0\n",
    );
    let module_file = module_sources.file(module_id).expect("file").clone();
    let module_lexed = lex(&module_file);
    let module_parsed = parse(&module_lexed.tokens);
    let module_resolved = resolve_module(&module_parsed.module);
    let module_checked = check_module(&module_parsed.module, &module_resolved.resolution);
    let binding = ImportedModule {
        path: vec!["bytecount".to_owned()],
        exports: module_parsed
            .module
            .functions
            .iter()
            .filter(|function| function.is_pub)
            .map(|function| ModuleExport {
                name: function.name.name.clone(),
                symbol: module_resolved
                    .resolution
                    .symbol_at(function.name.span)
                    .expect("export symbol"),
                span: function.name.span,
                kind: ModuleExportKind::Function,
            })
            .collect(),
    };

    let mut sources = SourceMap::new();
    let id = sources.add_file(
        "main.yom",
        "import bytecount\n\nfn main():\n    print(bytecount.count(\"abc\"))\n",
    );
    let file = sources.file(id).expect("file").clone();
    let lexed = lex(&file);
    let parsed = parse(&lexed.tokens);
    let resolved = resolve_module_with_imports(&parsed.module, &[binding]);
    assert!(
        resolved.diagnostics.is_empty(),
        "{:?}",
        resolved.diagnostics
    );
    let mut external: HashMap<_, FunctionInfo> = HashMap::new();
    for placeholder in resolved.resolution.external_functions() {
        external.insert(
            placeholder.symbol,
            module_checked
                .info
                .function_info(placeholder.export_symbol)
                .expect("export signature")
                .clone(),
        );
    }
    let checked = check_module_with_external(&parsed.module, &resolved.resolution, &external);
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    let placeholder = resolved
        .resolution
        .external_functions()
        .first()
        .expect("placeholder")
        .symbol;
    let hir = match foreign_span {
        Some(span) => {
            let mut foreign_targets = HashMap::new();
            foreign_targets.insert(placeholder, span);
            lower_module_with_foreign(
                &parsed.module,
                &resolved.resolution,
                &checked.info,
                &foreign_targets,
            )
            .expect("HIR lowers with foreign mapping")
        }
        None => lower_module(&parsed.module, &resolved.resolution, &checked.info)
            .expect("HIR lowers without foreign mapping"),
    };
    (hir, placeholder)
}

fn main_calls(hir: &HirModule) -> Vec<(CallTarget, usize)> {
    let mut calls = Vec::new();
    fn walk_expr(expr: &yom_hir::HirExpr, calls: &mut Vec<(CallTarget, usize)>) {
        match &expr.kind {
            HirExprKind::Call { target, args } => {
                calls.push((*target, args.len()));
                for arg in args {
                    walk_expr(arg, calls);
                }
            }
            HirExprKind::Unary { operand, .. } => walk_expr(operand, calls),
            HirExprKind::Binary { left, right, .. } => {
                walk_expr(left, calls);
                walk_expr(right, calls);
            }
            HirExprKind::Member { object, .. } => walk_expr(object, calls),
            HirExprKind::Index { object, index } => {
                walk_expr(object, calls);
                walk_expr(index, calls);
            }
            HirExprKind::ArrayLit(elements) => {
                for element in elements {
                    walk_expr(element, calls);
                }
            }
            HirExprKind::ArrayRepeat { value, .. } => walk_expr(value, calls),
            HirExprKind::StructLit { fields, .. } => {
                for (_, value) in fields {
                    walk_expr(value, calls);
                }
            }
            HirExprKind::EnumLit { args, .. } => {
                for arg in args {
                    walk_expr(arg, calls);
                }
            }
            HirExprKind::Old(inner) | HirExprKind::MutArg(inner) | HirExprKind::MoveArg(inner) => {
                walk_expr(inner, calls);
            }
            HirExprKind::Propagate { operand, .. } => walk_expr(operand, calls),
            HirExprKind::Literal(_) | HirExprKind::Local(_) | HirExprKind::FunctionRef(_) => {}
        }
    }
    fn walk_block(block: &yom_hir::HirBlock, calls: &mut Vec<(CallTarget, usize)>) {
        for statement in &block.statements {
            match &statement.kind {
                HirStmtKind::Let { value, .. } => {
                    if let Some(value) = value {
                        walk_expr(value, calls);
                    }
                }
                HirStmtKind::Assign { value, .. } => walk_expr(value, calls),
                HirStmtKind::Expr(expr) => walk_expr(expr, calls),
                HirStmtKind::Return { value } => {
                    if let Some(value) = value {
                        walk_expr(value, calls);
                    }
                }
                HirStmtKind::Assert { condition } => walk_expr(condition, calls),
                HirStmtKind::If {
                    condition,
                    then_block,
                    else_block,
                } => {
                    walk_expr(condition, calls);
                    walk_block(then_block, calls);
                    if let Some(else_block) = else_block {
                        walk_block(else_block, calls);
                    }
                }
                HirStmtKind::While {
                    condition, body, ..
                } => {
                    walk_expr(condition, calls);
                    walk_block(body, calls);
                }
                HirStmtKind::For {
                    source,
                    invariants,
                    body,
                    ..
                } => {
                    match source {
                        yom_hir::HirForSource::Range { start, end, .. } => {
                            walk_expr(start, calls);
                            walk_expr(end, calls);
                        }
                        yom_hir::HirForSource::Array { value, .. }
                        | yom_hir::HirForSource::List { value }
                        | yom_hir::HirForSource::MapKeys { value }
                        | yom_hir::HirForSource::Set { value }
                        | yom_hir::HirForSource::Iterator { value, .. } => {
                            walk_expr(value, calls);
                        }
                    }
                    for invariant in invariants {
                        walk_expr(&invariant.expr, calls);
                    }
                    walk_block(body, calls);
                }
                HirStmtKind::With { value, body, .. } => {
                    walk_expr(value, calls);
                    walk_block(body, calls);
                }
                HirStmtKind::Match { scrutinee, arms } => {
                    walk_expr(scrutinee, calls);
                    for arm in arms {
                        walk_block(&arm.body, calls);
                    }
                }
                HirStmtKind::Break | HirStmtKind::Continue => {}
            }
        }
    }
    for function in &hir.functions {
        if function.name == "main" {
            walk_block(&function.body, &mut calls);
        }
    }
    calls
}

#[test]
fn foreign_mapping_replaces_function_dispatch() {
    let span = SourceSpan::from_bounds(SourceId::from_index(999), 0, 22).expect("valid span");
    let (hir, _placeholder) = lower_case(Some(span));
    let calls = main_calls(&hir);
    assert!(
        calls.contains(&(CallTarget::Foreign(span), 1)),
        "mapped placeholder must lower to Foreign(span): {calls:?}"
    );
    assert!(
        !calls
            .iter()
            .any(|(target, _)| matches!(target, CallTarget::Function(_))),
        "no mapped call may keep function dispatch: {calls:?}"
    );
}

#[test]
fn unmapped_placeholder_keeps_function_dispatch() {
    let (hir, placeholder) = lower_case(None);
    let calls = main_calls(&hir);
    assert!(
        calls.contains(&(CallTarget::Function(placeholder), 1)),
        "unmapped placeholder must stay a function call: {calls:?}"
    );
    assert!(
        !calls
            .iter()
            .any(|(target, _)| matches!(target, CallTarget::Foreign(_))),
        "{calls:?}"
    );
}
