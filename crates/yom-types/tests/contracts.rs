//! Contract scope/purity/type checking tests (P1.26/P1.27) using the P0.12
//! corpus and exact expected_codes assertions.

use std::fs;
use std::path::PathBuf;

use yom_diagnostics::DiagnosticCode;
use yom_lexer::lex;
use yom_parser::parse;
use yom_resolve::resolve_module;
use yom_source::{SourceFile, SourceId};
use yom_types::check_module;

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

fn fixture_source(fixture: &Fixture) -> String {
    fs::read_to_string(contracts_dir().join(&fixture.path)).expect("fixture readable")
}

/// Runs lex -> parse -> resolve -> check, stopping at the first stage with
/// diagnostics and returning those diagnostic codes in order (matching the
/// P0.12 precedence rules).
fn pipeline_codes(source: &str) -> Vec<String> {
    let file = SourceFile::new(SourceId::from_index(0), "test.yom", source);
    let lexed = lex(&file);
    if !lexed.diagnostics.is_empty() {
        return lexed
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code.as_str().to_owned())
            .collect();
    }
    let parsed = parse(&lexed.tokens);
    if !parsed.diagnostics.is_empty() {
        return parsed
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code.as_str().to_owned())
            .collect();
    }
    let resolved = resolve_module(&parsed.module);
    if !resolved.diagnostics.is_empty() {
        return resolved
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code.as_str().to_owned())
            .collect();
    }
    let checked = check_module(&parsed.module, &resolved.resolution);
    checked
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str().to_owned())
        .collect()
}

fn expect_clean(source: &str) {
    let codes = pipeline_codes(source);
    assert!(codes.is_empty(), "expected clean, got {codes:?}\n{source}");
}

#[test]
fn valid_contract_fixtures_pass_parse_resolve_and_type_check() {
    let fixtures = manifest();
    for fixture in fixtures.iter().filter(|fixture| fixture.expect == "accept") {
        let source = fixture_source(fixture);
        let file = SourceFile::new(SourceId::from_index(0), &fixture.path, source);
        let lexed = lex(&file);
        assert!(
            lexed.diagnostics.is_empty(),
            "{} lex: {:?}",
            fixture.id,
            lexed.diagnostics
        );
        let parsed = parse(&lexed.tokens);
        assert!(
            parsed.diagnostics.is_empty(),
            "{} parse: {:?}",
            fixture.id,
            parsed.diagnostics
        );
        let resolved = resolve_module(&parsed.module);
        assert!(
            resolved.diagnostics.is_empty(),
            "{} resolve: {:?}",
            fixture.id,
            resolved.diagnostics
        );
        let checked = check_module(&parsed.module, &resolved.resolution);
        assert!(
            checked.diagnostics.is_empty(),
            "{} check: {:?}",
            fixture.id,
            checked.diagnostics
        );
    }
}

#[test]
fn invalid_contract_fixtures_produce_exactly_their_manifest_codes() {
    let fixtures = manifest();
    for fixture in fixtures.iter().filter(|fixture| fixture.expect == "reject") {
        let source = fixture_source(fixture);
        let codes = pipeline_codes(&source);
        assert_eq!(
            codes, fixture.expected_codes,
            "fixture {} diagnostics mismatch for source:\n{source}",
            fixture.id
        );
    }
}

#[test]
fn purity_rejects_calls_and_takes_precedence_over_bool_checking() {
    let nested = pipeline_codes(
        "fn helper(x: int) -> bool:\n    return x > 0\nfn bad(x: int) -> int:\n    requires true and helper(x)\n    return x\n",
    );
    assert_eq!(nested, vec!["E2013".to_owned()]);

    let print_call = pipeline_codes("fn bad(x: int) -> int:\n    ensures print(x)\n    return x\n");
    assert_eq!(print_call, vec!["E2013".to_owned()]);

    let call_plus_int = pipeline_codes(
        "fn helper(x: int) -> bool:\n    return x > 0\nfn bad(x: int) -> int:\n    requires helper(x) + 1\n    return x\n",
    );
    assert_eq!(call_plus_int, vec!["E2013".to_owned()]);

    let two_calls = pipeline_codes(
        "fn helper(x: int) -> bool:\n    return x > 0\nfn bad(x: int) -> int:\n    requires helper(x) and helper(x + 1)\n    return x\n",
    );
    assert_eq!(
        two_calls,
        vec![
            DiagnosticCode::CONTRACT_NOT_PURE.as_str().to_owned(),
            DiagnosticCode::CONTRACT_NOT_PURE.as_str().to_owned(),
        ]
    );
}

#[test]
fn non_bool_contract_roots_report_e2012() {
    for source in [
        "fn bad(x: int) -> int:\n    requires x + 1\n    return x\n",
        "fn bad(x: int) -> int:\n    ensures x\n    return x\n",
        "fn bad(x: int) -> int:\n    requires 1\n    return x\n",
    ] {
        assert_eq!(
            pipeline_codes(source),
            vec![DiagnosticCode::CONTRACT_NOT_BOOL.as_str().to_owned()]
        );
    }
}

#[test]
fn result_shadowing_and_contextual_scope_rules() {
    // Non-void ensures: `result` is the return-value pseudo-binding and shadows
    // a parameter also named `result`.
    expect_clean(concat!(
        "fn f(result: bool) -> bool:\n",
        "    ensures result == true\n",
        "    return true\n",
    ));
    // Requires sees the parameter `result` normally.
    expect_clean(concat!(
        "fn f(result: int) -> int:\n",
        "    requires result > 0\n",
        "    return result\n",
    ));
    // Void ensures: `result` is the parameter when one exists.
    expect_clean(concat!(
        "fn f(result: bool):\n",
        "    ensures result\n",
        "    return\n",
    ));
    // Void ensures without a parameter `result` is E2014.
    assert_eq!(
        pipeline_codes("fn f():\n    ensures result == true\n    return\n"),
        vec![DiagnosticCode::RESULT_OUT_OF_SCOPE.as_str().to_owned()]
    );
    // Requires without a parameter `result` is E2014.
    assert_eq!(
        pipeline_codes("fn f(x: int) -> int:\n    requires result == x\n    return x\n"),
        vec![DiagnosticCode::RESULT_OUT_OF_SCOPE.as_str().to_owned()]
    );
    // Body `result` is an ordinary identifier: unbound is E2002, local is fine.
    assert_eq!(
        pipeline_codes("fn f() -> int:\n    return result\n"),
        vec![DiagnosticCode::UNDEFINED_NAME.as_str().to_owned()]
    );
    expect_clean("fn f() -> int:\n    let result = 1\n    return result\n");
    // Body locals are not visible in the contract prefix.
    assert_eq!(
        pipeline_codes(
            "fn f(x: int) -> int:\n    requires local > 0\n    let local = x\n    return local\n"
        ),
        vec![DiagnosticCode::UNDEFINED_NAME.as_str().to_owned()]
    );
}

#[test]
fn result_has_the_declared_return_type_in_ensures() {
    expect_clean(concat!(
        "fn f(x: int) -> i8:\n",
        "    ensures result >= -128\n",
        "    ensures result <= 127\n",
        "    return 1\n",
    ));
    assert_eq!(
        pipeline_codes("fn f(x: int) -> bool:\n    ensures result >= 0\n    return true\n"),
        vec![DiagnosticCode::TYPE_MISMATCH.as_str().to_owned()]
    );
}

#[test]
fn contract_expressions_allow_checked_arithmetic_and_traps_are_runtime() {
    expect_clean(concat!(
        "fn f(x: int) -> int:\n",
        "    requires (x + 1) * 2 % 3 != 4\n",
        "    ensures result == x / 2\n",
        "    return x / 2\n",
    ));
    expect_clean(concat!(
        "fn f(x: int) -> int:\n",
        "    requires 10 / x > 0\n",
        "    return x\n",
    ));
}

#[test]
fn contract_member_access_uses_existing_invalid_operation_code() {
    assert_eq!(
        pipeline_codes("fn bad(x: int) -> bool:\n    requires x.field == 1\n    return true\n"),
        vec![DiagnosticCode::INVALID_OPERATION.as_str().to_owned()]
    );
}

#[test]
fn function_body_rules_still_apply_with_contracts() {
    // Non-void functions still need an all-path return; contracts do not count.
    assert_eq!(
        pipeline_codes("fn f(x: int) -> int:\n    requires x > 0\n"),
        vec![DiagnosticCode::MISSING_RETURN.as_str().to_owned()]
    );
    // Contract-only void bodies are valid.
    expect_clean("fn f(x: int):\n    requires x > 0\n    ensures x > 0\n");
    // Main signature rules still apply with contracts.
    assert_eq!(
        pipeline_codes("fn main(x: int):\n    requires x > 0\n    return\n"),
        vec![DiagnosticCode::INVALID_CONTROL_FLOW.as_str().to_owned()]
    );
}
