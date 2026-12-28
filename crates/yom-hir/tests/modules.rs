//! Qualified module calls in HIR (ADR-015, P3.26): an exported function
//! call lowers to an ordinary direct `CallTarget::Function` with no
//! receiver argument, while a shadowed local receiver keeps the
//! ordinary method-call shape.

use std::collections::HashMap;

use yom_hir::{CallTarget, HirExprKind, HirModule, HirStmtKind, lower_module};
use yom_lexer::lex;
use yom_parser::parse;
use yom_resolve::{ImportedModule, ModuleExport, resolve_module, resolve_module_with_imports};
use yom_source::SourceMap;
use yom_types::{FunctionInfo, check_module, check_module_with_external};

fn lower_entry(entry_source: &str) -> (HirModule, yom_resolve::SymbolId) {
    let mut calc_sources = SourceMap::new();
    let calc_id = calc_sources.add_file(
        "std/calc.yom",
        "pub fn pick(a: int, b: int) -> int:\n    return a\n",
    );
    let calc_file = calc_sources.file(calc_id).expect("file").clone();
    let calc_lexed = lex(&calc_file);
    let calc_parsed = parse(&calc_lexed.tokens);
    let calc_resolved = resolve_module(&calc_parsed.module);
    let calc_checked = check_module(&calc_parsed.module, &calc_resolved.resolution);
    let binding = ImportedModule {
        path: vec!["std".to_owned(), "calc".to_owned()],
        exports: calc_parsed
            .module
            .functions
            .iter()
            .filter(|function| function.is_pub)
            .map(|function| ModuleExport {
                name: function.name.name.clone(),
                symbol: calc_resolved
                    .resolution
                    .symbol_at(function.name.span)
                    .expect("export symbol"),
                span: function.name.span,
            })
            .collect(),
    };

    let mut sources = SourceMap::new();
    let id = sources.add_file("main.yom", entry_source);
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
            calc_checked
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
    let hir =
        lower_module(&parsed.module, &resolved.resolution, &checked.info).expect("HIR lowers");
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
fn qualified_call_lowers_to_direct_call_without_receiver() {
    let source = "import std.calc\n\nfn main():\n    print(calc.pick(7, 3))\n";
    let (hir, placeholder) = lower_entry(source);
    let calls = main_calls(&hir);
    assert!(
        calls.contains(&(CallTarget::Function(placeholder), 2)),
        "qualified call must be a direct 2-argument call: {calls:?}"
    );
}

#[test]
fn shadowed_receiver_still_lowers_as_method_call() {
    let source = "import std.calc\n\n\
        struct Box:\n    v: int\n\n    fn get(self) -> int:\n        return self.v\n\n\
        fn main():\n    let calc = Box { v: 42 }\n    print(calc.get())\n";
    let (hir, _placeholder) = {
        // No qualified use exists in this program, so build the
        // pipeline without expecting a placeholder.
        let mut calc_sources = SourceMap::new();
        let calc_id = calc_sources.add_file(
            "std/calc.yom",
            "pub fn pick(a: int, b: int) -> int:\n    return a\n",
        );
        let calc_file = calc_sources.file(calc_id).expect("file").clone();
        let calc_lexed = lex(&calc_file);
        let calc_parsed = parse(&calc_lexed.tokens);
        let calc_resolved = resolve_module(&calc_parsed.module);
        let calc_checked = check_module(&calc_parsed.module, &calc_resolved.resolution);
        let binding = ImportedModule {
            path: vec!["std".to_owned(), "calc".to_owned()],
            exports: calc_parsed
                .module
                .functions
                .iter()
                .filter(|function| function.is_pub)
                .map(|function| ModuleExport {
                    name: function.name.name.clone(),
                    symbol: calc_resolved
                        .resolution
                        .symbol_at(function.name.span)
                        .expect("export symbol"),
                    span: function.name.span,
                })
                .collect(),
        };
        let mut sources = SourceMap::new();
        let id = sources.add_file("main.yom", source);
        let file = sources.file(id).expect("file").clone();
        let lexed = lex(&file);
        let parsed = parse(&lexed.tokens);
        let resolved = resolve_module_with_imports(&parsed.module, &[binding]);
        assert!(
            resolved.diagnostics.is_empty(),
            "{:?}",
            resolved.diagnostics
        );
        assert!(resolved.resolution.external_functions().is_empty());
        let mut external: HashMap<_, FunctionInfo> = HashMap::new();
        for placeholder in resolved.resolution.external_functions() {
            external.insert(
                placeholder.symbol,
                calc_checked
                    .info
                    .function_info(placeholder.export_symbol)
                    .expect("export signature")
                    .clone(),
            );
        }
        let checked = check_module_with_external(&parsed.module, &resolved.resolution, &external);
        assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
        let hir =
            lower_module(&parsed.module, &resolved.resolution, &checked.info).expect("HIR lowers");
        let method = hir
            .functions
            .iter()
            .find(|function| function.name == "Box.get")
            .expect("method")
            .symbol;
        (hir, method)
    };
    let calls = main_calls(&hir);
    // The method call carries its receiver as argument 0 (1 argument
    // total: just the receiver), targeting the method symbol itself.
    assert!(
        calls.contains(&(CallTarget::Function(_placeholder), 1)),
        "{calls:?}"
    );
}
