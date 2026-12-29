//! Expression parser precedence, associativity and malformed-input tests.

mod common;

use std::path::PathBuf;

use common::{codes, parse_ok, parse_source, render_module};
use yom_ast::{BinaryOp, ExprKind, UnaryOp};
use yom_diagnostics::DiagnosticCode;
use yom_test_support::assert_snapshot;

const WRAP_PREFIX: &str = "fn main():\n    let result = ";
const WRAP_SUFFIX: &str = "\n";

fn wrapped(expr: &str) -> String {
    format!("{WRAP_PREFIX}{expr}{WRAP_SUFFIX}")
}

fn initializer(expr: &str) -> yom_ast::Expr {
    let module = parse_ok(&wrapped(expr));
    let statement = &module.functions[0].body.statements[0];
    match &statement.kind {
        yom_ast::StmtKind::Let { value, .. } => value.clone().expect("initializer"),
        other => panic!("expected let statement, got {other:?}"),
    }
}

fn binary_op(expr: &yom_ast::Expr) -> Option<BinaryOp> {
    match &expr.kind {
        ExprKind::Binary { op, .. } => Some(*op),
        _ => None,
    }
}

#[test]
fn explicit_types_belong_only_to_the_named_call() {
    let expr = initializer("make[Option[u8], bool](x)[i](y)");
    let ExprKind::Call {
        callee,
        type_args: None,
        ..
    } = expr.kind
    else {
        panic!("expected ordinary outer call");
    };
    let ExprKind::Index { object, .. } = callee.kind else {
        panic!("expected index");
    };
    let ExprKind::Call {
        type_args: Some(types),
        ..
    } = object.kind
    else {
        panic!("expected explicit inner call");
    };
    assert_eq!(types.len(), 2);
    assert_eq!(types[0].name.name, "Option");
    assert_eq!(types[0].type_args.as_ref().unwrap()[0].name.name, "u8");
    assert_eq!(types[1].name.name, "bool");
}

#[test]
fn precedence_levels_are_enforced() {
    let expr = initializer("a or b and c < d + e * f");
    // or
    assert_eq!(binary_op(&expr), Some(BinaryOp::Or));
    let ExprKind::Binary {
        right: and_expr, ..
    } = &expr.kind
    else {
        unreachable!()
    };
    assert_eq!(binary_op(and_expr), Some(BinaryOp::And));
    let ExprKind::Binary {
        left: and_left,
        right: lt_expr,
        ..
    } = &and_expr.kind
    else {
        unreachable!()
    };
    assert_eq!(binary_op(and_left), None); // b
    assert_eq!(binary_op(lt_expr), Some(BinaryOp::Lt));
    let ExprKind::Binary {
        right: add_expr, ..
    } = &lt_expr.kind
    else {
        unreachable!()
    };
    assert_eq!(binary_op(add_expr), Some(BinaryOp::Add));
    let ExprKind::Binary {
        right: mul_expr, ..
    } = &add_expr.kind
    else {
        unreachable!()
    };
    assert_eq!(binary_op(mul_expr), Some(BinaryOp::Mul));

    // Equality sits between `and` and comparison and does not chain here.
    let eq_expr = initializer("a and b == c");
    assert_eq!(binary_op(&eq_expr), Some(BinaryOp::And));
    let ExprKind::Binary {
        right: eq_right, ..
    } = &eq_expr.kind
    else {
        unreachable!()
    };
    assert_eq!(binary_op(eq_right), Some(BinaryOp::Eq));
}

#[test]
fn binary_operators_are_left_associative() {
    let expr = initializer("a - b - c - d");
    let ExprKind::Binary {
        op: BinaryOp::Sub,
        left,
        right,
    } = &expr.kind
    else {
        panic!("expected subtraction root");
    };
    assert!(matches!(&right.kind, ExprKind::Name(name) if name.name == "d"));
    let ExprKind::Binary {
        op: BinaryOp::Sub,
        left: inner_left,
        right: inner_right,
    } = &left.kind
    else {
        panic!("expected nested subtraction");
    };
    assert!(matches!(&inner_right.kind, ExprKind::Name(name) if name.name == "c"));
    assert_eq!(binary_op(inner_left), Some(BinaryOp::Sub));

    let mul = initializer("a * b / c % d");
    assert_eq!(binary_op(&mul), Some(BinaryOp::Rem));
    let ExprKind::Binary { left, .. } = &mul.kind else {
        unreachable!()
    };
    assert_eq!(binary_op(left), Some(BinaryOp::Div));
    let ExprKind::Binary { left, .. } = &left.kind else {
        unreachable!()
    };
    assert_eq!(binary_op(left), Some(BinaryOp::Mul));
}

#[test]
fn unary_and_postfix_bind_tighter_than_binary() {
    let expr = initializer("-a + not b");
    assert_eq!(binary_op(&expr), Some(BinaryOp::Add));
    let ExprKind::Binary { left, right, .. } = &expr.kind else {
        unreachable!()
    };
    assert!(matches!(
        &left.kind,
        ExprKind::Unary {
            op: UnaryOp::Neg,
            ..
        }
    ));
    assert!(matches!(
        &right.kind,
        ExprKind::Unary {
            op: UnaryOp::Not,
            ..
        }
    ));

    let expr = initializer("f(1, 2).member[0](3)");
    let ExprKind::Call { callee, args, .. } = &expr.kind else {
        panic!("expected outer call");
    };
    assert_eq!(args.len(), 1);
    let ExprKind::Index { object, .. } = &callee.kind else {
        panic!("expected index");
    };
    let ExprKind::Member { object, field } = &object.kind else {
        panic!("expected member");
    };
    assert_eq!(field.name, "member");
    let ExprKind::Call {
        callee: inner,
        args,
        ..
    } = &object.kind
    else {
        panic!("expected inner call");
    };
    assert!(matches!(&inner.kind, ExprKind::Name(name) if name.name == "f"));
    assert_eq!(args.len(), 2);
}

#[test]
fn grouping_overrides_precedence() {
    let expr = initializer("(a + b) * c");
    assert_eq!(binary_op(&expr), Some(BinaryOp::Mul));
    let ExprKind::Binary { left, .. } = &expr.kind else {
        unreachable!()
    };
    assert_eq!(binary_op(left), Some(BinaryOp::Add));
}

#[test]
fn short_circuit_operators_are_keywords_not_tokens() {
    let expr = initializer("a and b or c");
    assert_eq!(binary_op(&expr), Some(BinaryOp::Or));
}

#[test]
fn snapshot_precedence_expression_tree() {
    let source = concat!(
        "fn precedence(a: int, b: int, c: int, p: bool, q: bool) -> bool:\n",
        "    let arithmetic = a + b * c - a / b % c\n",
        "    let comparison = a + b < c * a\n",
        "    let equality = a == b + c\n",
        "    let logical = not p or q and p == q\n",
        "    let chained = f(1).member[0]\n",
        "    return logical\n",
    );
    let module = parse_ok(source);
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("snapshots");
    assert_snapshot(dir, "expressions.snap", &render_module(&module));
}

#[test]
fn malformed_expressions_produce_specific_diagnostics() {
    assert!(
        codes(&wrapped("1 +")).contains(&DiagnosticCode::EXPECTED_EXPRESSION.as_str().to_owned())
    );
    assert!(
        codes(&wrapped("* 1")).contains(&DiagnosticCode::EXPECTED_EXPRESSION.as_str().to_owned())
    );
    assert!(
        codes(&wrapped("a < b < c"))
            .contains(&DiagnosticCode::CHAINED_COMPARISON.as_str().to_owned())
    );
    assert!(
        codes(&wrapped("a == b < c"))
            .contains(&DiagnosticCode::CHAINED_COMPARISON.as_str().to_owned())
    );
    assert!(
        codes(&wrapped("a < b == c"))
            .contains(&DiagnosticCode::CHAINED_COMPARISON.as_str().to_owned())
    );
    assert!(
        codes(&wrapped("a == b == c"))
            .contains(&DiagnosticCode::CHAINED_COMPARISON.as_str().to_owned())
    );
    assert!(
        codes(&wrapped("x = 1"))
            .contains(&DiagnosticCode::ASSIGNMENT_EXPRESSION.as_str().to_owned())
    );
    assert!(
        codes(&wrapped("(x = 1) + 2"))
            .contains(&DiagnosticCode::ASSIGNMENT_EXPRESSION.as_str().to_owned())
    );
    assert!(codes(&wrapped("f(1")).contains(&DiagnosticCode::SYNTAX_ERROR.as_str().to_owned()));
    assert!(codes(&wrapped("a[0")).contains(&DiagnosticCode::SYNTAX_ERROR.as_str().to_owned()));
    assert!(codes(&wrapped("a.")).contains(&DiagnosticCode::SYNTAX_ERROR.as_str().to_owned()));
    assert!(codes(&wrapped("(1 + 2")).contains(&DiagnosticCode::SYNTAX_ERROR.as_str().to_owned()));
    assert!(codes(&wrapped("f(1,)")).contains(&DiagnosticCode::SYNTAX_ERROR.as_str().to_owned()));
}

#[test]
fn grouped_comparisons_are_not_treated_as_chained() {
    for expr in [
        "a == (b < c)",
        "(a < b) == c",
        "a != ((b == c))",
        "a < b and (c < d) == true",
    ] {
        let module = parse_ok(&wrapped(expr));
        assert_eq!(module.functions.len(), 1);
    }
    assert!(
        codes(&wrapped("(a) == b < c"))
            .contains(&DiagnosticCode::CHAINED_COMPARISON.as_str().to_owned())
    );
    assert!(
        codes(&wrapped("a == (b) < c"))
            .contains(&DiagnosticCode::CHAINED_COMPARISON.as_str().to_owned())
    );
}

#[test]
fn separate_comparisons_combined_with_and_are_allowed() {
    let module = parse_ok(&wrapped("a < b and b < c"));
    assert_eq!(module.functions.len(), 1);
    let (_, parsed) = parse_source(&wrapped("a < b and b < c"));
    assert!(parsed.diagnostics.is_empty());
    let expr = initializer("a < b and b < c");
    assert_eq!(binary_op(&expr), Some(BinaryOp::And));
}
