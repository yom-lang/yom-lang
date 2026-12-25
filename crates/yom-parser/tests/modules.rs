//! Module, function and test declaration parser tests, including the grammar
//! fixture manifest.

mod common;

use std::fs;
use std::path::PathBuf;

use common::{codes, parse_ok, parse_source, render_module};
use yom_ast::StmtKind;
use yom_diagnostics::DiagnosticCode;
use yom_lexer::lex;
use yom_source::{SourceFile, SourceId};

fn grammar_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("fixtures")
        .join("grammar")
}

struct ManifestFixture {
    id: String,
    path: String,
    expect: String,
}

fn manifest() -> Vec<ManifestFixture> {
    let text = fs::read_to_string(grammar_dir().join("manifest.json")).expect("manifest");
    let value: serde_json::Value = serde_json::from_str(&text).expect("manifest JSON");
    value["fixtures"]
        .as_array()
        .expect("fixtures array")
        .iter()
        .map(|entry| ManifestFixture {
            id: entry["id"].as_str().expect("id").to_owned(),
            path: entry["path"].as_str().expect("path").to_owned(),
            expect: entry["expect"].as_str().expect("expect").to_owned(),
        })
        .collect()
}

#[test]
fn parses_empty_module_and_blank_lines() {
    let module = parse_ok("\n\n# comment only\n\n");
    assert!(module.is_empty());
}

#[test]
fn parses_imports_functions_and_tests() {
    let module = parse_ok(concat!(
        "import std.io\n",
        "import app.math.helpers\n",
        "\n",
        "pub fn add(a: int, b: int) -> int:\n",
        "    return a + b\n",
        "\n",
        "fn greet():\n",
        "    print(\"hi\")\n",
        "\n",
        "test \"addition\":\n",
        "    assert add(2, 3) == 5\n",
    ));
    assert_eq!(module.imports.len(), 2);
    assert_eq!(module.imports[1].path.len(), 3);
    assert_eq!(module.imports[1].path[2].name, "helpers");
    assert_eq!(module.functions.len(), 2);
    let add = &module.functions[0];
    assert!(add.is_pub);
    assert_eq!(add.name.name, "add");
    assert_eq!(add.params.len(), 2);
    assert_eq!(add.params[0].name.name, "a");
    assert_eq!(add.params[0].ty.name.name, "int");
    assert_eq!(
        add.return_type.as_ref().map(|ty| ty.name.name.as_str()),
        Some("int")
    );
    assert_eq!(add.body.statements.len(), 1);
    assert!(matches!(
        add.body.statements[0].kind,
        StmtKind::Return { value: Some(_) }
    ));
    let greet = &module.functions[1];
    assert!(!greet.is_pub);
    assert!(greet.return_type.is_none());
    assert_eq!(module.tests.len(), 1);
    assert_eq!(module.tests[0].name, "addition");
    assert_eq!(module.tests[0].body.statements.len(), 1);
    let rendered = render_module(&module);
    assert!(rendered.starts_with("import std.io\nimport app.math.helpers\n"));
    assert!(rendered.contains("pub fn add(a: int, b: int) -> int"));
    assert!(rendered.contains("fn greet()"));
    assert!(rendered.contains("test \"addition\""));
}

#[test]
fn parses_zero_and_many_parameters() {
    let module = parse_ok(concat!(
        "fn zero():\n",
        "    return\n",
        "fn three(a: i8, b: u64, c: string) -> bool:\n",
        "    return true\n",
    ));
    assert!(module.functions[0].params.is_empty());
    let params = &module.functions[1].params;
    assert_eq!(params.len(), 3);
    let names: Vec<&str> = params
        .iter()
        .map(|param| param.name.name.as_str())
        .collect();
    assert_eq!(names, vec!["a", "b", "c"]);
}

#[test]
fn malformed_signatures_produce_diagnostics() {
    let cases = [
        ("fn ():\n    return\n", DiagnosticCode::SYNTAX_ERROR),
        ("fn f(a):\n    return\n", DiagnosticCode::SYNTAX_ERROR),
        ("fn f(a:):\n    return\n", DiagnosticCode::SYNTAX_ERROR),
        ("fn f(a: int,):\n    return\n", DiagnosticCode::SYNTAX_ERROR),
        ("fn f() -> :\n    return\n", DiagnosticCode::SYNTAX_ERROR),
        ("pub main():\n    return\n", DiagnosticCode::SYNTAX_ERROR),
        ("test 1:\n    assert true\n", DiagnosticCode::SYNTAX_ERROR),
        ("import\n", DiagnosticCode::SYNTAX_ERROR),
        ("import std.1io\n", DiagnosticCode::SYNTAX_ERROR),
    ];
    for (source, expected) in cases {
        let found = codes(source);
        assert!(
            found.contains(&expected.as_str().to_owned()),
            "source {source:?} expected {} in {found:?}",
            expected.as_str()
        );
    }
}

#[test]
fn all_valid_grammar_fixtures_parse_without_diagnostics() {
    for fixture in manifest()
        .iter()
        .filter(|fixture| fixture.expect == "accept")
    {
        let source = fs::read_to_string(grammar_dir().join(&fixture.path)).expect("fixture");
        let file = SourceFile::new(SourceId::from_index(0), &fixture.path, source);
        let lexed = lex(&file);
        assert!(
            lexed.diagnostics.is_empty(),
            "{} lex diagnostics: {:?}",
            fixture.id,
            lexed.diagnostics
        );
        let parsed = yom_parser::parse(&lexed.tokens);
        assert!(
            parsed.diagnostics.is_empty(),
            "{} parse diagnostics: {:?}",
            fixture.id,
            parsed.diagnostics
        );
        assert!(parsed.module.span.end() <= file.len());
    }
}

#[test]
fn all_invalid_grammar_fixtures_are_rejected_by_lexer_or_parser() {
    let expected_parser_codes = [
        (
            "invalid_chained_comparison",
            DiagnosticCode::CHAINED_COMPARISON,
        ),
        (
            "invalid_assignment_expression",
            DiagnosticCode::ASSIGNMENT_EXPRESSION,
        ),
        (
            "invalid_missing_operand",
            DiagnosticCode::EXPECTED_EXPRESSION,
        ),
        ("invalid_missing_indent", DiagnosticCode::EXPECTED_BLOCK),
    ];
    for fixture in manifest()
        .iter()
        .filter(|fixture| fixture.expect == "reject")
    {
        let source = fs::read_to_string(grammar_dir().join(&fixture.path)).expect("fixture");
        let file = SourceFile::new(SourceId::from_index(0), &fixture.path, source);
        let lexed = lex(&file);
        let parsed = yom_parser::parse(&lexed.tokens);
        let all: Vec<String> = lexed
            .diagnostics
            .iter()
            .chain(parsed.diagnostics.iter())
            .map(|diagnostic| diagnostic.code.as_str().to_owned())
            .collect();
        assert!(
            !all.is_empty(),
            "reject fixture {} must produce a diagnostic",
            fixture.id
        );
        if let Some((_, code)) = expected_parser_codes
            .iter()
            .find(|(id, _)| *id == fixture.id)
        {
            assert!(
                all.contains(&code.as_str().to_owned()),
                "fixture {} expected {} in {all:?}",
                fixture.id,
                code.as_str()
            );
        } else {
            assert!(
                all.iter().any(|code| code.starts_with("E1")),
                "fixture {} expected E1xxx diagnostic in {all:?}",
                fixture.id
            );
        }
    }
}

#[test]
fn parser_never_rejects_a_valid_grammar_fixture_via_tokens_only() {
    // The accept fixtures parsed via parse_source produce no diagnostics from
    // either phase, which is the error-oracle used by the driver.
    for fixture in manifest()
        .iter()
        .filter(|fixture| fixture.expect == "accept")
    {
        let source = fs::read_to_string(grammar_dir().join(&fixture.path)).expect("fixture");
        let (lexed, parsed) = parse_source(&source);
        assert!(lexed.diagnostics.is_empty(), "{}", fixture.path);
        assert!(parsed.diagnostics.is_empty(), "{}", fixture.path);
        assert!(parsed.module.span.end() <= source.len());
    }
}
