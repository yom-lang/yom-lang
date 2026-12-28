//! P3.10 parser tests: postfix `?` joins the postfix chain
//! (ADR-018) — tighter than binary operators, repeatable for nested
//! Results, composable with member/index/call postfixes, and bounded
//! by the shared expression-node limit.

mod common;

use common::{codes, parse_ok, render_expr};
use yom_ast::{ExprKind, StmtKind};

fn wrapped(expr: &str) -> String {
    format!("fn main():\n    let result = {expr}\n")
}

fn initializer(expr: &str) -> yom_ast::Expr {
    let module = parse_ok(&wrapped(expr));
    let statement = &module.functions[0].body.statements[0];
    match &statement.kind {
        StmtKind::Let { value, .. } => value.clone().expect("initializer"),
        other => panic!("expected let statement, got {other:?}"),
    }
}

#[test]
fn propagation_binds_tighter_than_binary() {
    let expr = initializer("value? + 1");
    assert_eq!(render_expr(&expr), "(Add Propagate(Name(value)) Int(1))");
    let ExprKind::Binary { left, .. } = &expr.kind else {
        panic!("expected binary root");
    };
    assert!(matches!(left.kind, ExprKind::Propagate(_)));
}

#[test]
fn repeated_propagation_nests() {
    let expr = initializer("value??");
    assert_eq!(render_expr(&expr), "Propagate(Propagate(Name(value)))");
}

#[test]
fn postfix_chain_continues_after_propagation() {
    let member = initializer("value?.field");
    assert!(matches!(
        &member.kind,
        ExprKind::Member { object, .. } if matches!(object.kind, ExprKind::Propagate(_))
    ));
    let index = initializer("value?[0]");
    assert!(matches!(
        &index.kind,
        ExprKind::Index { object, .. } if matches!(object.kind, ExprKind::Propagate(_))
    ));
    let call = initializer("make()?.method()");
    assert!(matches!(
        &call.kind,
        ExprKind::Call { callee, .. }
            if matches!(&callee.kind, ExprKind::Member { object, .. } if matches!(object.kind, ExprKind::Propagate(_)))
    ));
}

#[test]
fn void_propagation_statement_parses() {
    let module =
        parse_ok("fn f() -> Result[int, string]:\n    perform()?\n    return Result.Ok(1)\n");
    let statement = &module.functions[0].body.statements[0];
    assert!(matches!(
        &statement.kind,
        StmtKind::Expr(expr) if matches!(expr.kind, ExprKind::Propagate(_))
    ));
}

#[test]
fn leading_question_mark_is_an_expected_expression_error() {
    assert_eq!(codes(&wrapped("?")), ["E1104"]);
}

#[test]
fn excessive_propagation_depth_is_one_e1108() {
    let expr = format!("value{}", "?".repeat(200));
    assert_eq!(codes(&wrapped(&expr)), ["E1108"]);
}
