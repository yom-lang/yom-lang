//! P3.31 parser tests (ADR-025): contract clauses (`requires`,
//! `ensures`, structure/loop `invariant`) may continue after a trailing
//! binary operator onto a more deeply indented line, forming one
//! logical line with the whole clause span and unchanged subspans.
//! Missing operands report `E1104` at the logical newline without
//! swallowing the following line, lexical indentation diagnostics are
//! preserved, and ordinary statements do not continue.

mod common;

use std::fs;
use std::path::PathBuf;

use common::{codes, parse_ok, parse_source, render_expr, render_module};
use yom_ast::{BinaryOp, ContractKind, Expr, ExprKind, StmtKind};
use yom_diagnostics::DiagnosticCode;
use yom_lexer::TokenKind;
use yom_source::{SourceFile, SourceId};

fn fixture_source(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("fixtures")
        .join("phase-3")
        .join("multiline-contracts")
        .join(name);
    fs::read_to_string(path).expect("fixture readable")
}

fn slice(source: &str, span: yom_source::SourceSpan) -> &str {
    &source[span.start()..span.end()]
}

fn line_column(source: &str, byte_offset: usize) -> (usize, usize) {
    let file = SourceFile::new(SourceId::from_index(0), "test.yom", source);
    let position = file.line_column(byte_offset);
    (position.line, position.column)
}

fn expected(code: DiagnosticCode) -> String {
    code.as_str().to_owned()
}

fn binary_parts(expr: &Expr) -> (BinaryOp, &Expr, &Expr) {
    match &expr.kind {
        ExprKind::Binary { op, left, right } => (*op, left, right),
        other => panic!("expected a binary expression, found {other:?}"),
    }
}

#[test]
fn transfer_split_matches_one_line_and_grouped_parse_trees() {
    let one_line = fixture_source("transfer_one_line.yom");
    let split = fixture_source("transfer_split.yom");
    let grouped = fixture_source("transfer_grouped.yom");

    let one_line_module = parse_ok(&one_line);
    let split_module = parse_ok(&split);
    let grouped_module = parse_ok(&grouped);
    assert_eq!(
        render_module(&split_module),
        render_module(&one_line_module)
    );
    assert_eq!(
        render_module(&grouped_module),
        render_module(&one_line_module)
    );

    let clause = &split_module.functions[0].contracts[1];
    assert_eq!(clause.kind, ContractKind::Ensures);
    assert_eq!(
        slice(&split, clause.span),
        "ensures sender.balance + receiver.balance ==\n            \
         old(sender.balance) + old(receiver.balance)"
    );
    assert_eq!(
        slice(&split, clause.expr.span),
        "sender.balance + receiver.balance ==\n            \
         old(sender.balance) + old(receiver.balance)"
    );
    assert_eq!(line_column(&split, clause.span.start()), (14, 5));

    // The grouped control keeps the parentheses outside the expression
    // span but inside the clause span, exactly as before P3.31.
    let grouped_clause = &grouped_module.functions[0].contracts[1];
    assert_eq!(
        slice(&grouped, grouped_clause.span),
        "ensures (sender.balance + receiver.balance ==\n            \
         old(sender.balance) + old(receiver.balance))"
    );
    assert_eq!(
        slice(&grouped, grouped_clause.expr.span),
        "sender.balance + receiver.balance ==\n            \
         old(sender.balance) + old(receiver.balance)"
    );
}

#[test]
fn split_requires_keeps_whole_span_and_rendering() {
    let source = fixture_source("requires_split.yom");
    let module = parse_ok(&source);
    let clause = &module.functions[0].contracts[0];
    assert_eq!(clause.kind, ContractKind::Requires);
    assert_eq!(
        slice(&source, clause.span),
        "requires score >= 0 and\n            score <= 100 and\n            bonus >= 0"
    );
    assert_eq!(
        render_expr(&clause.expr),
        "(And (And (Ge Name(score) Int(0)) (Le Name(score) Int(100))) \
         (Ge Name(bonus) Int(0)))"
    );
}

#[test]
fn every_trailing_binary_operator_class_continues() {
    let cases = [
        (
            "x +\n            y > 0",
            "(Gt (Add Name(x) Name(y)) Int(0))",
        ),
        (
            "x -\n            y > 0",
            "(Gt (Sub Name(x) Name(y)) Int(0))",
        ),
        (
            "x *\n            y > 0",
            "(Gt (Mul Name(x) Name(y)) Int(0))",
        ),
        (
            "x /\n            y > 0",
            "(Gt (Div Name(x) Name(y)) Int(0))",
        ),
        (
            "x %\n            y > 0",
            "(Gt (Rem Name(x) Name(y)) Int(0))",
        ),
        ("x <\n            y", "(Lt Name(x) Name(y))"),
        ("x <=\n            y", "(Le Name(x) Name(y))"),
        ("x >\n            y", "(Gt Name(x) Name(y))"),
        ("x >=\n            y", "(Ge Name(x) Name(y))"),
        ("x ==\n            y", "(Eq Name(x) Name(y))"),
        ("x !=\n            y", "(Ne Name(x) Name(y))"),
        (
            "x > 0 and\n            y > 0",
            "(And (Gt Name(x) Int(0)) (Gt Name(y) Int(0)))",
        ),
        (
            "x > 0 or\n            y > 0",
            "(Or (Gt Name(x) Int(0)) (Gt Name(y) Int(0)))",
        ),
    ];
    for (predicate, expected_render) in cases {
        let source = format!("fn f(x: int, y: int):\n    requires {predicate}\n    print(x)\n");
        let module = parse_ok(&source);
        assert_eq!(
            render_expr(&module.functions[0].contracts[0].expr),
            expected_render,
            "predicate:\n{predicate}"
        );
    }
}

#[test]
fn later_continuation_may_be_shallower_than_the_first_but_deeper_than_the_clause() {
    let source = concat!(
        "fn f(x: int, y: int, z: int):\n",
        "    requires x +\n",
        "            y +\n",
        "        z > 0\n",
        "    print(x)\n",
    );
    let module = parse_ok(source);
    assert_eq!(
        render_expr(&module.functions[0].contracts[0].expr),
        "(Gt (Add (Add Name(x) Name(y)) Name(z)) Int(0))"
    );
}

#[test]
fn method_clause_baseline_is_its_own_indent() {
    for indent in [12usize, 16] {
        let source = format!(
            concat!(
                "struct S:\n",
                "    v: int\n",
                "\n",
                "    fn get(self, x: int) -> int:\n",
                "        requires x > 0 and\n",
                "{}x < 10\n",
                "        return self.v\n",
            ),
            " ".repeat(indent)
        );
        let module = parse_ok(&source);
        let clause = &module.structs[0].methods[0].contracts[0];
        assert!(
            slice(&source, clause.span).contains(&format!("\n{}x < 10", " ".repeat(indent))),
            "clause span at continuation indent {indent}"
        );
    }

    // At the method clause's own indent (8) the line is not a
    // continuation: the operand is missing and the next clause parses.
    let source = concat!(
        "struct S:\n",
        "    v: int\n",
        "\n",
        "    fn get(self, x: int) -> int:\n",
        "        requires x > 0 and\n",
        "        ensures result == self.v\n",
        "        return self.v\n",
    );
    assert_eq!(
        codes(source),
        vec![expected(DiagnosticCode::EXPECTED_EXPRESSION)]
    );
    let (_, parsed) = parse_source(source);
    assert_eq!(parsed.module.structs[0].methods[0].contracts.len(), 2);
    assert_eq!(
        parsed.module.structs[0].methods[0].contracts[1].kind,
        ContractKind::Ensures
    );
}

#[test]
fn split_struct_and_loop_invariants_keep_whole_clause_spans() {
    let source = fixture_source("invariant_split.yom");
    let module = parse_ok(&source);
    let invariant = &module.structs[0].invariants[0];
    assert_eq!(
        slice(&source, invariant.span),
        "invariant self.value >= 0 and\n            self.value < 1000"
    );

    let main = &module.functions[0];
    let StmtKind::While { invariants, .. } = &main.body.statements[4].kind else {
        panic!("main's fifth statement should be the while loop");
    };
    assert_eq!(invariants.len(), 1);
    assert_eq!(
        slice(&source, invariants[0].span),
        "invariant i >= 0 and\n                i < 100"
    );
    assert_eq!(line_column(&source, invariants[0].span.start()), (15, 9));
}

#[test]
fn trap_subexpression_span_stays_on_the_second_line() {
    let source = fixture_source("requires_trap.yom");
    let module = parse_ok(&source);
    let clause = &module.functions[0].contracts[0];
    assert_eq!(line_column(&source, clause.span.start()), (2, 5));
    let (op, _, right) = binary_parts(&clause.expr);
    assert_eq!(op, BinaryOp::And);
    let (op, left, _) = binary_parts(right);
    assert_eq!(op, BinaryOp::Gt);
    assert_eq!(slice(&source, left.span), "10 / x");
    assert_eq!(line_column(&source, left.span.start()), (3, 13));
}

#[test]
fn comments_blank_lines_and_crlf_all_parse_as_one_clause() {
    let lf = concat!(
        "fn f(x: int) -> int:\n",
        "    ensures result == # trailing comment\n",
        "\n",
        "    # intervening comment line\n",
        "            old(x)\n",
        "    return x\n",
    );
    let module = parse_ok(lf);
    let clause = &module.functions[0].contracts[0];
    assert_eq!(
        slice(lf, clause.span),
        "ensures result == # trailing comment\n\n    # intervening comment line\n            old(x)"
    );

    let crlf = lf.replace('\n', "\r\n");
    let crlf_module = parse_ok(&crlf);
    assert_eq!(render_module(&crlf_module), render_module(&module));
    let crlf_clause = &crlf_module.functions[0].contracts[0];
    assert!(
        slice(&crlf, crlf_clause.span).contains("\r\n            old(x)"),
        "CRLF continuation stays inside the clause span"
    );
}

#[test]
fn grouped_and_continued_parts_combine() {
    let source = concat!(
        "fn f(x: int) -> int:\n",
        "    ensures (result ==\n",
        "            old(x)) and\n",
        "            result > 0\n",
        "    return x\n",
    );
    let module = parse_ok(source);
    assert_eq!(
        render_expr(&module.functions[0].contracts[0].expr),
        "(And (Eq Name(result) Old(Name(x))) (Gt Name(result) Int(0)))"
    );
}

#[test]
fn missing_operand_next_clause_is_e1104_and_the_clause_survives() {
    let source = fixture_source("missing_operand_next_clause.yom");
    let (lexed, parsed) = parse_source(&source);
    assert!(lexed.diagnostics.is_empty(), "{:?}", lexed.diagnostics);
    assert_eq!(
        codes(&source),
        vec![expected(DiagnosticCode::EXPECTED_EXPRESSION)]
    );
    let function = &parsed.module.functions[0];
    assert_eq!(function.contracts.len(), 2);
    assert_eq!(function.contracts[0].kind, ContractKind::Requires);
    assert_eq!(function.contracts[1].kind, ContractKind::Ensures);
    assert_eq!(
        render_expr(&function.contracts[1].expr),
        "(Eq Name(result) Name(x))"
    );
    assert_eq!(function.body.statements.len(), 1);
}

#[test]
fn missing_operand_same_indent_is_e1104_and_the_line_survives_as_a_statement() {
    let source = fixture_source("missing_operand_same_indent.yom");
    assert_eq!(
        codes(&source),
        vec![expected(DiagnosticCode::EXPECTED_EXPRESSION)]
    );
    let (_, parsed) = parse_source(&source);
    let function = &parsed.module.functions[0];
    assert_eq!(function.contracts.len(), 1);
    assert_eq!(function.body.statements.len(), 2);
    let StmtKind::Expr(expr) = &function.body.statements[0].kind else {
        panic!("first body statement should be the preserved `x + 1` line");
    };
    assert_eq!(render_expr(expr), "(Add Name(x) Int(1))");
}

#[test]
fn missing_operand_at_dedent_is_e1104_and_the_next_function_survives() {
    let source = fixture_source("missing_operand_dedent.yom");
    assert_eq!(
        codes(&source),
        vec![expected(DiagnosticCode::EXPECTED_EXPRESSION)]
    );
    let (_, parsed) = parse_source(&source);
    assert_eq!(parsed.module.functions.len(), 2);
    assert_eq!(parsed.module.functions[1].name.name, "main");
    assert_eq!(parsed.module.functions[1].body.statements.len(), 1);
}

#[test]
fn missing_operand_at_eof_is_e1104_at_the_missing_expression() {
    let source = fixture_source("missing_operand_eof.yom");
    assert_eq!(
        codes(&source),
        vec![expected(DiagnosticCode::EXPECTED_EXPRESSION)]
    );
    let (_, parsed) = parse_source(&source);
    let span = parsed.diagnostics[0].span.expect("diagnostic span");
    assert_eq!(line_column(&source, span.start()), (2, 17));

    let unterminated = "fn f(x: int):\n    requires x >";
    assert_eq!(
        codes(unterminated),
        vec![expected(DiagnosticCode::EXPECTED_EXPRESSION)]
    );
    let (_, parsed) = parse_source(unterminated);
    let span = parsed.diagnostics[0].span.expect("diagnostic span");
    assert_eq!(span.start(), unterminated.len());
}

#[test]
fn deeper_next_clause_is_not_absorbed_as_an_operand() {
    let source = concat!(
        "fn f(x: int) -> int:\n",
        "    requires x > 0 and\n",
        "        ensures result == x\n",
        "    return x\n",
    );
    let (lexed, parsed) = parse_source(source);
    assert!(lexed.diagnostics.is_empty(), "{:?}", lexed.diagnostics);
    assert_eq!(
        codes(source),
        vec![expected(DiagnosticCode::EXPECTED_EXPRESSION)]
    );
    assert_eq!(parsed.module.functions[0].contracts.len(), 2);
    assert_eq!(
        parsed.module.functions[0].contracts[1].kind,
        ContractKind::Ensures
    );
}

#[test]
fn misindent_and_tab_diagnostics_are_preserved() {
    let shallow = fixture_source("misindent_shallow.yom");
    assert_eq!(
        codes(&shallow),
        vec![expected(DiagnosticCode::INVALID_INDENTATION)]
    );
    let (_, parsed) = parse_source(&shallow);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    assert_eq!(
        render_expr(&parsed.module.functions[0].contracts[0].expr),
        "(Eq Name(result) Old(Name(x)))"
    );

    let tab = fixture_source("misindent_tab.yom");
    assert_eq!(codes(&tab), vec![expected(DiagnosticCode::TAB_CHARACTER)]);
    let (_, parsed) = parse_source(&tab);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    assert_eq!(parsed.module.functions[0].contracts.len(), 1);
}

#[test]
fn unary_minus_and_ordinary_statements_do_not_continue() {
    let unary = concat!(
        "fn f(x: int) -> int:\n",
        "    ensures result == -\n",
        "            5\n",
        "    return x\n",
    );
    let (lexed, parsed) = parse_source(unary);
    let minus = lexed
        .tokens
        .iter()
        .position(|token| token.kind == TokenKind::Minus)
        .expect("minus token");
    assert_eq!(lexed.tokens[minus + 1].kind, TokenKind::Newline);
    assert!(
        codes(unary).contains(&expected(DiagnosticCode::EXPECTED_EXPRESSION)),
        "unary minus operand is missing at the newline: {:?}",
        codes(unary)
    );
    assert_eq!(
        render_expr(&parsed.module.functions[0].contracts[0].expr),
        "(Eq Name(result) Unary(Neg, Name(<error>)))"
    );

    let ordinary = concat!(
        "fn main():\n",
        "    let x = 1 +\n",
        "        2\n",
        "    print(x)\n",
    );
    assert!(
        codes(ordinary).contains(&expected(DiagnosticCode::EXPECTED_EXPRESSION)),
        "ordinary statements keep the old behaviour: {:?}",
        codes(ordinary)
    );
}

#[test]
fn a_completed_clause_does_not_continue_to_a_leading_operator() {
    let source = concat!(
        "fn f(x: int) -> int:\n",
        "    ensures result == x\n",
        "        + 1\n",
        "    return x\n",
    );
    assert!(
        codes(source).contains(&expected(DiagnosticCode::EXPECTED_EXPRESSION)),
        "{:?}",
        codes(source)
    );
    let (_, parsed) = parse_source(source);
    assert_eq!(
        render_expr(&parsed.module.functions[0].contracts[0].expr),
        "(Eq Name(result) Name(x))",
        "the completed clause is unchanged"
    );
}

#[test]
fn expression_budgets_still_apply_across_continuations() {
    // Node-count budget: a long addition chain split after a `+` is
    // still one expression with one shared budget, one E1108, and the
    // following clause survives recovery.
    let source = format!(
        "fn f(x: int):\n    requires {}1 +\n            {}1 > 0\n    ensures true\n    print(x)\n",
        "1 + ".repeat(150),
        "1 + ".repeat(150)
    );
    let (lexed, parsed) = parse_source(&source);
    assert!(lexed.diagnostics.is_empty(), "{:?}", lexed.diagnostics);
    assert_eq!(
        codes(&source),
        vec![expected(DiagnosticCode::NESTING_TOO_DEEP)],
        "{:?}",
        parsed.diagnostics
    );
    assert!(
        parsed.diagnostics[0]
            .message
            .contains("expression node count"),
        "{}",
        parsed.diagnostics[0].message
    );
    assert_eq!(parsed.module.functions[0].contracts.len(), 2);
    assert_eq!(
        parsed.module.functions[0].contracts[1].kind,
        ContractKind::Ensures
    );

    // Nesting-depth budget: parentheses split at the comparison still
    // recover with a single E1108 at the clause's logical newline.
    let source = format!(
        "fn f(x: int):\n    requires {}x >\n            0{}\n    ensures true\n    print(x)\n",
        "(".repeat(300),
        ")".repeat(300)
    );
    let (lexed, parsed) = parse_source(&source);
    assert!(lexed.diagnostics.is_empty(), "{:?}", lexed.diagnostics);
    assert_eq!(
        codes(&source),
        vec![expected(DiagnosticCode::NESTING_TOO_DEEP)],
        "{:?}",
        parsed.diagnostics
    );
    assert_eq!(parsed.module.functions[0].contracts.len(), 2);
}
