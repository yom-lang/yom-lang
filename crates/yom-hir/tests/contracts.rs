//! Contract AST -> HIR lowering tests (P1.26): owner IDs, ordinals, spans,
//! result pseudo-binding and resolved types.

use std::fs;
use std::path::PathBuf;

use yom_hir::{ContractKind, HirExprKind, HirModule, HirStmtKind, lower_module};
use yom_lexer::lex;
use yom_parser::parse;
use yom_resolve::{SymbolKind, resolve_module};
use yom_source::{SourceFile, SourceId};
use yom_types::{Primitive, Type, check_module};

fn contracts_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("fixtures")
        .join("contracts")
}

struct Lowered {
    source: String,
    hir: HirModule,
    result_kinds: Vec<(String, SymbolKind)>,
}

fn lower(source: &str) -> Lowered {
    let file = SourceFile::new(SourceId::from_index(0), "contracts.yom", source);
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
    let hir = lower_module(&parsed.module, &resolved.resolution, &checked.info)
        .expect("valid HIR lowers");
    let result_kinds = resolved
        .resolution
        .symbols()
        .symbols()
        .iter()
        .map(|symbol| (symbol.name.clone(), symbol.kind))
        .collect();
    Lowered {
        source: source.to_owned(),
        hir,
        result_kinds,
    }
}

fn fixture_source(relative: &str) -> String {
    fs::read_to_string(contracts_dir().join(relative)).expect("fixture readable")
}

#[test]
fn withdraw_contract_clauses_preserve_owner_ordinal_spans_and_types() {
    let source = fixture_source("valid/withdraw.yom");
    let lowered = lower(&source);
    let function = &lowered.hir.functions[0];
    assert_eq!(function.contracts.len(), 4);
    let expected = [
        (ContractKind::Requires, "requires amount > 0"),
        (ContractKind::Requires, "requires amount <= balance"),
        (ContractKind::Ensures, "ensures result >= 0"),
        (ContractKind::Ensures, "ensures result == balance - amount"),
    ];
    for (ordinal, (clause, (kind, text))) in function.contracts.iter().zip(expected).enumerate() {
        assert_eq!(clause.owner, function.symbol);
        assert_eq!(clause.ordinal, ordinal);
        assert_eq!(clause.kind, kind);
        assert_eq!(clause.expr.ty, Type::bool());
        assert_eq!(
            &lowered.source[clause.span.start()..clause.span.end()],
            text
        );
        assert_eq!(clause.expr.span.end(), clause.span.end());
    }
    assert!(function.result_symbol.is_some());
    let result_symbol = function.result_symbol.expect("result symbol");
    let first_ensure = &function.contracts[2];
    let HirExprKind::Binary { left, .. } = &first_ensure.expr.kind else {
        panic!("expected comparison in first ensure");
    };
    assert!(matches!(
        left.kind,
        HirExprKind::Local(symbol) if symbol == result_symbol
    ));
    assert_eq!(left.ty, Type::int());
    assert_eq!(left.span.start(), first_ensure.expr.span.start());
    assert_eq!(
        first_ensure.span.start() + "ensures ".len(),
        first_ensure.expr.span.start()
    );
    let result_entries: Vec<&(String, SymbolKind)> = lowered
        .result_kinds
        .iter()
        .filter(|(name, kind)| name == "result" && *kind == SymbolKind::Result)
        .collect();
    assert_eq!(result_entries.len(), 1);
}

#[test]
fn all_valid_contract_fixtures_lower_with_owned_clauses() {
    let sources = [
        ("valid/withdraw.yom", 4, true),
        ("valid/void_contracts.yom", 4, false),
        ("valid/short_circuit_order.yom", 4, true),
        ("valid/early_return.yom", 3, true),
        ("valid/primitive_ops.yom", 5, true),
        ("valid/contracts_only.yom", 2, false),
    ];
    for (relative, clause_count, has_result) in sources {
        let source = fixture_source(relative);
        let lowered = lower(&source);
        let total: usize = lowered
            .hir
            .functions
            .iter()
            .map(|function| function.contracts.len())
            .sum();
        assert_eq!(total, clause_count, "{relative}");
        for function in &lowered.hir.functions {
            for (expected_ordinal, clause) in function.contracts.iter().enumerate() {
                assert_eq!(clause.owner, function.symbol);
                assert_eq!(clause.ordinal, expected_ordinal);
                assert_eq!(clause.expr.ty, Type::bool());
                let keyword = match clause.kind {
                    ContractKind::Requires => "requires ",
                    ContractKind::Ensures => "ensures ",
                };
                assert!(
                    lowered.source[clause.span.start()..clause.span.end()].starts_with(keyword)
                );
            }
            assert_eq!(
                function.result_symbol.is_some(),
                has_result && !function.contracts.is_empty(),
                "{relative}: {} result symbol",
                function.name
            );
        }
    }
}

#[test]
fn result_binding_is_preserved_in_ensure_expressions_only() {
    let lowered = lower(concat!(
        "fn f(x: int) -> int:\n",
        "    requires x > 0\n",
        "    ensures result == x\n",
        "    return x\n",
    ));
    let function = &lowered.hir.functions[0];
    assert_eq!(function.contracts.len(), 2);
    let result_symbol = function.result_symbol.expect("result symbol");
    let requires = &function.contracts[0];
    assert_eq!(requires.kind, ContractKind::Requires);
    let HirExprKind::Binary { left, right, .. } = &requires.expr.kind else {
        panic!("expected comparison");
    };
    assert!(matches!(
        left.kind,
        HirExprKind::Local(symbol) if symbol == function.params[0].symbol
    ));
    assert_ne!(left.kind, HirExprKind::Local(result_symbol));
    assert!(matches!(&right.kind, HirExprKind::Literal(_)));

    let ensures = &function.contracts[1];
    assert_eq!(ensures.owner, function.symbol);
    assert_eq!(ensures.ordinal, 1);
    let HirExprKind::Binary { left, right, .. } = &ensures.expr.kind else {
        panic!("expected comparison");
    };
    assert!(matches!(
        left.kind,
        HirExprKind::Local(symbol) if symbol == result_symbol
    ));
    assert_ne!(left.kind, HirExprKind::Local(function.params[0].symbol));
    assert!(matches!(
        right.kind,
        HirExprKind::Local(symbol) if symbol == function.params[0].symbol
    ));
}

#[test]
fn clause_without_result_has_no_result_symbol_binding() {
    let lowered = lower(concat!(
        "fn g(x: int) -> int:\n",
        "    ensures true\n",
        "    return x\n",
        "\n",
        "fn h(x: int):\n",
        "    ensures x > 0\n",
        "    return\n",
    ));
    assert_eq!(lowered.hir.functions[0].result_symbol, None);
    assert_eq!(lowered.hir.functions[1].result_symbol, None);
    assert_eq!(lowered.hir.functions[0].contracts.len(), 1);
    assert_eq!(lowered.hir.functions[1].contracts.len(), 1);
}

#[test]
fn contract_only_void_body_lowers_with_clauses_and_empty_body() {
    let source = fixture_source("valid/contracts_only.yom");
    let lowered = lower(&source);
    let function = &lowered.hir.functions[0];
    assert_eq!(function.contracts.len(), 2);
    assert!(
        function
            .contracts
            .iter()
            .all(|clause| clause.expr.ty == Type::bool())
    );
    assert!(function.body.statements.is_empty());
    assert_eq!(function.return_type, Type::void());
    assert_eq!(function.result_symbol, None);
}

#[test]
fn result_pseudo_binding_shadows_parameter_named_result_in_non_void_ensures() {
    let lowered = lower(concat!(
        "fn shadow(result: bool) -> bool:\n",
        "    requires result\n",
        "    ensures result\n",
        "    return true\n",
    ));
    let function = &lowered.hir.functions[0];
    let param_symbol = function.params[0].symbol;
    let result_symbol = function.result_symbol.expect("pseudo binding");
    assert_ne!(param_symbol, result_symbol);
    let requires = &function.contracts[0];
    assert!(matches!(
        requires.expr.kind,
        HirExprKind::Local(symbol) if symbol == param_symbol
    ));
    let ensures = &function.contracts[1];
    assert!(matches!(
        ensures.expr.kind,
        HirExprKind::Local(symbol) if symbol == result_symbol
    ));
    assert_eq!(ensures.expr.ty, Type::bool());
}

#[test]
fn early_return_fixture_lowers_three_returns_under_one_contract_prefix() {
    let source = fixture_source("valid/early_return.yom");
    let lowered = lower(&source);
    let function = &lowered.hir.functions[0];
    assert_eq!(function.contracts.len(), 3);
    assert!(function.result_symbol.is_some());
    let returns = function
        .body
        .statements
        .iter()
        .filter(|statement| matches!(statement.kind, HirStmtKind::Return { .. }))
        .count();
    // One return inside each if block and the final return.
    let mut nested_returns = 0;
    for statement in &function.body.statements {
        if let HirStmtKind::If { then_block, .. } = &statement.kind {
            nested_returns += then_block
                .statements
                .iter()
                .filter(|inner| matches!(inner.kind, HirStmtKind::Return { .. }))
                .count();
        }
    }
    assert_eq!(returns + nested_returns, 3);
    assert_eq!(function.return_type, Type::int());
}

#[test]
fn contract_expression_types_are_recorded_for_diagnostics() {
    let source = fixture_source("valid/primitive_ops.yom");
    let lowered = lower(&source);
    let function = &lowered.hir.functions[0];
    for clause in &function.contracts {
        assert_eq!(clause.expr.ty, Type::bool());
        assert!(clause.ordinal < function.contracts.len());
    }
    assert_eq!(function.contracts.len(), 5);
    let ensures_result_eq = &function.contracts[3];
    let HirExprKind::Binary { op, left, .. } = &ensures_result_eq.expr.kind else {
        panic!("expected equality");
    };
    assert_eq!(*op, yom_hir::BinaryOp::Eq);
    assert_eq!(left.ty, Type::bool());
    assert_eq!(
        function.contracts[4].expr.ty,
        Type::bool(),
        "second ensure is bool"
    );
    assert_eq!(function.return_type, Type::bool());
    assert_eq!(function.params[1].ty, Type::primitive(Primitive::U8));
}
