//! Contract clause lexer/parser tests (P1.25) driven by the P0.12 corpus.

mod common;

use std::fs;
use std::path::PathBuf;

use common::{codes, parse_ok, parse_source, render_module};
use yom_ast::ContractKind;
use yom_diagnostics::DiagnosticCode;
use yom_lexer::{Keyword, TokenKind, lex};
use yom_source::{SourceFile, SourceId};
use yom_test_support::assert_snapshot;

fn contracts_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("fixtures")
        .join("contracts")
}

struct Fixture {
    id: String,
    path: String,
    expect: String,
    expected_codes: Vec<String>,
}

fn manifest() -> Vec<Fixture> {
    let text = fs::read_to_string(contracts_dir().join("manifest.json")).expect("manifest");
    let value: serde_json::Value = serde_json::from_str(&text).expect("manifest JSON");
    value["fixtures"]
        .as_array()
        .expect("fixtures array")
        .iter()
        .map(|entry| Fixture {
            id: entry["id"].as_str().expect("id").to_owned(),
            path: entry["path"].as_str().expect("path").to_owned(),
            expect: entry["expect"].as_str().expect("expect").to_owned(),
            expected_codes: entry
                .get("expected_codes")
                .and_then(|codes| codes.as_array())
                .map(|codes| {
                    codes
                        .iter()
                        .map(|code| code.as_str().expect("code").to_owned())
                        .collect()
                })
                .unwrap_or_default(),
        })
        .collect()
}

fn fixture<'a>(fixtures: &'a [Fixture], id: &str) -> &'a Fixture {
    fixtures
        .iter()
        .find(|fixture| fixture.id == id)
        .unwrap_or_else(|| panic!("missing fixture {id}"))
}

fn fixture_source(fixture: &Fixture) -> String {
    fs::read_to_string(contracts_dir().join(&fixture.path)).expect("fixture readable")
}

#[test]
fn contract_keywords_are_reserved_and_result_is_contextual() {
    let file = SourceFile::new(
        SourceId::from_index(0),
        "keywords.yom",
        "requires ensures invariant old result\n",
    );
    let lexed = lex(&file);
    assert!(lexed.diagnostics.is_empty());
    let kinds: Vec<&TokenKind> = lexed.tokens.iter().map(|token| &token.kind).collect();
    assert!(kinds.contains(&&TokenKind::Keyword(Keyword::Requires)));
    assert!(kinds.contains(&&TokenKind::Keyword(Keyword::Ensures)));
    assert!(kinds.contains(&&TokenKind::Keyword(Keyword::Invariant)));
    assert!(kinds.contains(&&TokenKind::Keyword(Keyword::Old)));
    assert!(kinds.contains(&&TokenKind::Identifier("result".to_owned())));
}

#[test]
fn valid_contract_fixtures_parse_with_prefix_clauses() {
    for fixture in manifest()
        .iter()
        .filter(|fixture| fixture.expect == "accept")
    {
        let source = fixture_source(fixture);
        let module = parse_ok(&source);
        assert!(!module.functions.is_empty(), "{}", fixture.id);
        let contracts: usize = module
            .functions
            .iter()
            .map(|function| function.contracts.len())
            .sum();
        assert!(contracts >= 2, "{} has contract clauses", fixture.id);
        for function in &module.functions {
            let mut seen_ensures = false;
            for clause in &function.contracts {
                match clause.kind {
                    ContractKind::Requires => {
                        assert!(!seen_ensures, "{} requires after ensures", fixture.id);
                    }
                    ContractKind::Ensures => seen_ensures = true,
                }
                assert!(clause.span.start() < clause.span.end());
                let keyword = match clause.kind {
                    ContractKind::Requires => "requires",
                    ContractKind::Ensures => "ensures",
                };
                assert!(
                    source[clause.span.start()..clause.span.end()].starts_with(keyword),
                    "{}: clause span starts at keyword",
                    fixture.id
                );
                // The clause runs through the predicate's final closing
                // delimiter; beyond the inner expression's own span only
                // grouping `)` characters may follow.
                assert!(clause.span.end() >= clause.expr.span.end());
                assert!(
                    source[clause.expr.span.end()..clause.span.end()]
                        .chars()
                        .all(|ch| ch == ')'),
                    "{}: clause span extends past the expression only over grouping parens",
                    fixture.id
                );
            }
        }
    }
}

#[test]
fn contract_only_void_body_is_accepted() {
    let fixtures = manifest();
    let source = fixture_source(fixture(&fixtures, "valid_contracts_only"));
    let module = parse_ok(&source);
    let function = &module.functions[0];
    assert_eq!(function.contracts.len(), 2);
    assert!(function.body.statements.is_empty());
    assert!(function.return_type.is_none());
}

#[test]
fn parser_stage_invalid_fixtures_report_exact_expected_codes() {
    let parser_stage = [
        "invalid_requires_after_ensures",
        "invalid_requires_after_statement",
        "invalid_ensures_after_statement",
        "invalid_ensures_in_test",
        "invalid_clause_in_nested_block",
        "invalid_requires_at_top_level",
        "invalid_invariant_p1",
        "invalid_malformed_clause_missing_expr",
    ];
    let fixtures = manifest();
    for id in parser_stage {
        let fixture = fixture(&fixtures, id);
        let source = fixture_source(fixture);
        let found = codes(&source);
        assert_eq!(
            found, fixture.expected_codes,
            "fixture {id} diagnostics mismatch"
        );
    }
}

#[test]
fn remaining_invalid_contract_fixtures_parse_cleanly_for_later_stages() {
    let later_stage = [
        "invalid_result_in_requires",
        "invalid_result_in_void_ensures",
        "invalid_result_in_body_unbound",
        "invalid_non_bool_requires",
        "invalid_non_bool_ensures",
        "invalid_effectful_call_requires",
        "invalid_print_in_ensures",
        "invalid_member_access_in_contract",
        "invalid_local_in_requires",
        "invalid_old_capture_p1",
    ];
    let fixtures = manifest();
    for id in later_stage {
        let fixture = fixture(&fixtures, id);
        let source = fixture_source(fixture);
        let (lexed, parsed) = parse_source(&source);
        assert!(
            lexed.diagnostics.is_empty() && parsed.diagnostics.is_empty(),
            "fixture {id} should parse cleanly for later stages: {:?} {:?}",
            lexed.diagnostics,
            parsed.diagnostics
        );
    }
}

#[test]
fn misplaced_contract_clauses_are_rejected_with_e1106() {
    let cases = [
        "test \"t\":\n    requires true\n    assert true\n",
        "fn f(flag: bool):\n    if flag:\n        ensures true\n        return\n",
        "fn f(x: int) -> int:\n    let y = x\n    requires x > 0\n    return y\n",
        "fn f(x: int) -> int:\n    ensures result == x\n    requires x > 0\n    return x\n",
        "requires true\nfn main():\n    return\n",
    ];
    for source in cases {
        let found = codes(source);
        assert_eq!(
            found,
            vec![
                DiagnosticCode::CONTRACT_CLAUSE_PLACEMENT
                    .as_str()
                    .to_owned()
            ],
            "source:\n{source}"
        );
    }
}

#[test]
fn invariant_keyword_remains_rejected_with_e1107_and_old_parses() {
    let old_call = codes("fn f(x: int) -> int:\n    ensures result == old(x)\n    return x\n");
    assert!(old_call.is_empty(), "old(...) should parse: {old_call:?}");
    let old_expr = codes("fn f(x: int) -> bool:\n    requires old(x) > 0\n    return true\n");
    assert!(
        old_expr.is_empty(),
        "old(...) placement is a type-stage diagnostic: {old_expr:?}"
    );
    let invariant = codes("fn f(x: int):\n    invariant x > 0\n    return\n");
    assert_eq!(
        invariant,
        vec![
            DiagnosticCode::RESERVED_CONTRACT_KEYWORD
                .as_str()
                .to_owned()
        ]
    );
}

#[test]
fn missing_contract_expression_is_e1104() {
    let found = codes("fn f(x: int):\n    requires\n    return\n");
    assert_eq!(
        found,
        vec![DiagnosticCode::EXPECTED_EXPRESSION.as_str().to_owned()]
    );
}

#[test]
fn grouped_clause_spans_run_through_the_final_closing_delimiter() {
    let source = concat!(
        "fn f(x: int) -> int:\n",
        "    requires ((x > 0))\n",
        "    requires ((false)) # trailing comment stays outside the span\n",
        "    ensures (result == x)\n",
        "    return x\n",
        "\n",
        "fn g(x: int) -> int:\n",
        "    requires x > 0\n",
        "    return x\n",
        "\n",
        "struct Guard:\n",
        "    v: int\n",
        "    invariant ((self.v > 0))\n",
        "\n",
        "fn main():\n",
        "    var i = 0\n",
        "    while i < 1:\n",
        "        invariant ((i >= 0))\n",
        "        i += 1\n",
    );
    let module = parse_ok(source);
    let text = |start: usize, end: usize| &source[start..end];

    let clauses = &module.functions[0].contracts;
    assert_eq!(clauses.len(), 3);
    assert_eq!(
        text(clauses[0].span.start(), clauses[0].span.end()),
        "requires ((x > 0))"
    );
    assert_eq!(
        text(clauses[0].expr.span.start(), clauses[0].expr.span.end()),
        "x > 0"
    );
    assert_eq!(
        text(clauses[1].span.start(), clauses[1].span.end()),
        "requires ((false))"
    );
    assert_eq!(
        text(clauses[1].expr.span.start(), clauses[1].expr.span.end()),
        "false"
    );
    assert_eq!(
        text(clauses[2].span.start(), clauses[2].span.end()),
        "ensures (result == x)"
    );
    assert_eq!(
        text(clauses[2].expr.span.start(), clauses[2].expr.span.end()),
        "result == x"
    );

    // An ungrouped clause keeps the expression end as its span end.
    let plain = &module.functions[1].contracts[0];
    assert_eq!(text(plain.span.start(), plain.span.end()), "requires x > 0");
    assert_eq!(plain.span.end(), plain.expr.span.end());

    let invariant = &module.structs[0].invariants[0];
    assert_eq!(
        text(invariant.span.start(), invariant.span.end()),
        "invariant ((self.v > 0))"
    );
    assert_eq!(
        text(invariant.expr.span.start(), invariant.expr.span.end()),
        "self.v > 0"
    );

    let main_body = &module.functions[2].body.statements;
    let yom_ast::StmtKind::While { invariants, .. } = &main_body[1].kind else {
        panic!("main's second statement should be a while loop");
    };
    assert_eq!(invariants.len(), 1);
    assert_eq!(
        text(invariants[0].span.start(), invariants[0].span.end()),
        "invariant ((i >= 0))"
    );
    assert_eq!(
        text(
            invariants[0].expr.span.start(),
            invariants[0].expr.span.end()
        ),
        "i >= 0"
    );
}

#[test]
fn result_remains_parseable_as_contextual_identifier() {
    let module = parse_ok(concat!(
        "fn f(x: int) -> int:\n",
        "    ensures result == x\n",
        "    return x\n",
        "\n",
        "fn g(result: int) -> int:\n",
        "    requires result > 0\n",
        "    return result\n",
    ));
    assert_eq!(module.functions.len(), 2);
    assert_eq!(module.functions[0].contracts.len(), 1);
    assert_eq!(module.functions[1].contracts.len(), 1);
}

#[test]
fn snapshot_contract_prefix_parse_tree() {
    let source = concat!(
        "fn withdraw(balance: int, amount: int) -> int:\n",
        "    requires amount > 0\n",
        "    requires amount <= balance\n",
        "    ensures result >= 0\n",
        "    ensures result == balance - amount\n",
        "    return balance - amount\n",
    );
    let module = parse_ok(source);
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("snapshots");
    assert_snapshot(dir, "contracts.snap", &render_module(&module));
}
