//! P3.10 HIR tests: `?` lowering records the operand and enclosing
//! `Result` specializations with their `Ok`/`Err` variant indices
//! (ADR-018), and the expression type is the success payload.

use yom_hir::{HirBlock, HirExpr, HirExprKind, HirModule, HirStmtKind};
use yom_lexer::lex;
use yom_parser::parse;
use yom_resolve::resolve_module;
use yom_source::{SourceFile, SourceId, SourceSpan};
use yom_types::{Type, check_module};

fn lower(source: &str) -> HirModule {
    let file = SourceFile::new(SourceId::from_index(0), "propagation.yom", source);
    let lexed = lex(&file);
    assert!(lexed.diagnostics.is_empty(), "{:?}", lexed.diagnostics);
    let parsed = parse(&lexed.tokens);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let resolved = resolve_module(&parsed.module);
    assert!(
        resolved.diagnostics.is_empty(),
        "{:?}",
        resolved.diagnostics
    );
    let checked = check_module(&parsed.module, &resolved.resolution);
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    yom_hir::lower_module(&parsed.module, &resolved.resolution, &checked.info).expect("HIR lowers")
}

fn find_propagations(expr: &HirExpr, found: &mut Vec<HirExpr>) {
    match &expr.kind {
        HirExprKind::Propagate { operand, .. } => {
            found.push(expr.clone());
            find_propagations(operand, found);
        }
        HirExprKind::Unary { operand, .. } => find_propagations(operand, found),
        HirExprKind::Binary { left, right, .. } => {
            find_propagations(left, found);
            find_propagations(right, found);
        }
        HirExprKind::Call { args, .. } => {
            for arg in args {
                find_propagations(arg, found);
            }
        }
        HirExprKind::Member { object, .. } => find_propagations(object, found),
        HirExprKind::Index { object, index } => {
            find_propagations(object, found);
            find_propagations(index, found);
        }
        HirExprKind::StructLit { fields, .. } => {
            for (_, value) in fields {
                find_propagations(value, found);
            }
        }
        HirExprKind::ArrayLit(elements) => {
            for element in elements {
                find_propagations(element, found);
            }
        }
        HirExprKind::ArrayRepeat { value, .. } => find_propagations(value, found),
        HirExprKind::EnumLit { args, .. } => {
            for arg in args {
                find_propagations(arg, found);
            }
        }
        HirExprKind::Old(inner) | HirExprKind::MutArg(inner) | HirExprKind::MoveArg(inner) => {
            find_propagations(inner, found)
        }
        HirExprKind::Literal(_) | HirExprKind::Local(_) | HirExprKind::FunctionRef(_) => {}
    }
}

fn find_in_block(block: &HirBlock, found: &mut Vec<HirExpr>) {
    for statement in &block.statements {
        match &statement.kind {
            HirStmtKind::Let { value, .. } => {
                if let Some(value) = value {
                    find_propagations(value, found);
                }
            }
            HirStmtKind::Assign { value, .. } => find_propagations(value, found),
            HirStmtKind::Expr(expr) => find_propagations(expr, found),
            HirStmtKind::Return { value } => {
                if let Some(value) = value {
                    find_propagations(value, found);
                }
            }
            HirStmtKind::Assert { condition } => find_propagations(condition, found),
            HirStmtKind::If {
                condition,
                then_block,
                else_block,
            } => {
                find_propagations(condition, found);
                find_in_block(then_block, found);
                if let Some(else_block) = else_block {
                    find_in_block(else_block, found);
                }
            }
            HirStmtKind::While {
                condition, body, ..
            } => {
                find_propagations(condition, found);
                find_in_block(body, found);
            }
            HirStmtKind::For {
                source,
                invariants,
                body,
                ..
            } => {
                match source {
                    yom_hir::HirForSource::Range { start, end, .. } => {
                        find_propagations(start, found);
                        find_propagations(end, found);
                    }
                    yom_hir::HirForSource::Array { value, .. }
                    | yom_hir::HirForSource::List { value }
                    | yom_hir::HirForSource::MapKeys { value }
                    | yom_hir::HirForSource::Set { value }
                    | yom_hir::HirForSource::Iterator { value, .. } => {
                        find_propagations(value, found);
                    }
                }
                for invariant in invariants {
                    find_propagations(&invariant.expr, found);
                }
                find_in_block(body, found);
            }
            HirStmtKind::With { value, body, .. } => {
                find_propagations(value, found);
                find_in_block(body, found);
            }
            HirStmtKind::Match { scrutinee, arms } => {
                find_propagations(scrutinee, found);
                for arm in arms {
                    find_in_block(&arm.body, found);
                }
            }
            HirStmtKind::Break | HirStmtKind::Continue => {}
        }
    }
}

fn enum_name(hir: &HirModule, symbol: yom_resolve::SymbolId) -> String {
    hir.enums
        .iter()
        .find(|enumeration| enumeration.symbol == symbol)
        .map(|enumeration| enumeration.name.clone())
        .unwrap_or_default()
}

#[test]
fn propagation_records_both_specializations_and_variants() {
    let hir = lower(concat!(
        "fn quantity(n: int) -> Result[int, string]:\n",
        "    if n < 0:\n",
        "        return Result.Err(\"negative quantity\")\n",
        "    return Result.Ok(n)\n",
        "fn increment(n: int) -> Result[string, string]:\n",
        "    let value = quantity(n)?\n",
        "    return Result.Ok(to_string(value))\n",
        "fn main():\n",
        "    print(1)\n",
    ));
    let increment = hir
        .functions
        .iter()
        .find(|function| function.name == "increment")
        .expect("increment function");
    let mut found = Vec::new();
    find_in_block(&increment.body, &mut found);
    assert_eq!(found.len(), 1, "exactly one propagation lowers");
    let expr = &found[0];
    assert_eq!(expr.ty, Type::int(), "success payload type");
    let HirExprKind::Propagate {
        operand_enum,
        ok_variant,
        err_variant,
        return_enum,
        return_err_variant,
        ..
    } = &expr.kind
    else {
        panic!("expected a Propagate HIR expression");
    };
    assert_eq!(enum_name(&hir, *operand_enum), "Result[int, string]");
    assert_eq!(enum_name(&hir, *return_enum), "Result[string, string]");
    assert_eq!((*ok_variant, *err_variant, *return_err_variant), (0, 1, 1));
    let _: SourceSpan = expr.span;
}
