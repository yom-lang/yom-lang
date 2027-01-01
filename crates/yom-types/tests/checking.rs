//! Type inference and checking tests, including the Phase 1 semantic fixture
//! corpus.

use std::fs;
use std::path::PathBuf;

use yom_diagnostics::DiagnosticCode;
use yom_lexer::lex;
use yom_parser::parse;
use yom_resolve::resolve_module;
use yom_source::{SourceFile, SourceId};
use yom_types::{Primitive, Type, check_module};

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("fixtures")
        .join("phase-1")
}

fn all_diagnostics(source: &str) -> (Vec<String>, Option<yom_types::TypeCheckResult>) {
    let file = SourceFile::new(SourceId::from_index(0), "test.yom", source);
    let lexed = lex(&file);
    if !lexed.diagnostics.is_empty() {
        return (
            lexed
                .diagnostics
                .iter()
                .map(|d| d.code.as_str().to_owned())
                .collect(),
            None,
        );
    }
    let parsed = parse(&lexed.tokens);
    if !parsed.diagnostics.is_empty() {
        return (
            parsed
                .diagnostics
                .iter()
                .map(|d| d.code.as_str().to_owned())
                .collect(),
            None,
        );
    }
    let resolved = resolve_module(&parsed.module);
    if !resolved.diagnostics.is_empty() {
        return (
            resolved
                .diagnostics
                .iter()
                .map(|d| d.code.as_str().to_owned())
                .collect(),
            None,
        );
    }
    let checked = check_module(&parsed.module, &resolved.resolution);
    let codes = checked
        .diagnostics
        .iter()
        .map(|d| d.code.as_str().to_owned())
        .collect();
    (codes, Some(checked))
}

fn expect_clean(source: &str) -> yom_types::TypeCheckResult {
    let (codes, checked) = all_diagnostics(source);
    assert!(codes.is_empty(), "expected no diagnostics, got {codes:?}");
    checked.expect("checked")
}

fn expect_code(source: &str, code: DiagnosticCode) {
    let (codes, _) = all_diagnostics(source);
    assert!(
        codes.contains(&code.as_str().to_owned()),
        "expected {} in {codes:?} for source:\n{source}",
        code.as_str()
    );
}

#[test]
fn valid_phase1_fixtures_type_check_cleanly() {
    let valid: Vec<PathBuf> = [
        "arith_control.yom",
        "factorial.yom",
        "hello.yom",
        "print_builtins.yom",
        "tests.yom",
    ]
    .iter()
    .map(|name| fixtures_dir().join("valid").join(name))
    .collect();
    for path in valid {
        let source = fs::read_to_string(&path).expect("fixture readable");
        let (codes, checked) = all_diagnostics(&source);
        assert!(
            codes.is_empty(),
            "fixture {} should type check cleanly, got {codes:?}",
            path.display()
        );
        assert!(!checked.expect("checked").has_errors());
    }
}

#[test]
fn invalid_phase1_fixtures_report_expected_codes() {
    let expectations = [
        ("type_mismatch.yom", DiagnosticCode::TYPE_MISMATCH),
        ("immutable_assign.yom", DiagnosticCode::IMMUTABLE_ASSIGNMENT),
        ("undefined_name.yom", DiagnosticCode::UNDEFINED_NAME),
        ("duplicate_name.yom", DiagnosticCode::DUPLICATE_NAME),
        ("overflow_literal.yom", DiagnosticCode::LITERAL_OUT_OF_RANGE),
        ("missing_return.yom", DiagnosticCode::MISSING_RETURN),
        ("member_index.yom", DiagnosticCode::INVALID_OPERATION),
    ];
    for (name, code) in expectations {
        let path = fixtures_dir().join("invalid").join(name);
        let source = fs::read_to_string(&path).expect("fixture readable");
        expect_code(&source, code);
    }

    // Runtime-trap fixtures are type-correct.
    for name in ["div_zero.yom", "overflow_runtime.yom"] {
        let path = fixtures_dir().join("invalid").join(name);
        let source = fs::read_to_string(&path).expect("fixture readable");
        let (codes, _) = all_diagnostics(&source);
        assert!(codes.is_empty(), "{name} should type check: {codes:?}");
    }
}

#[test]
fn local_inference_and_contextual_literal_typing_use_type_info() {
    let source = concat!(
        "fn main():\n",
        "    let inferred = 1\n",
        "    let typed: u8 = 255\n",
        "    let sum: u8 = 1 + typed\n",
        "    let mixed: i8 = -128\n",
        "    let floating = 1.5\n",
        "    let single: f32 = 2.5\n",
    );
    let file = SourceFile::new(SourceId::from_index(0), "test.yom", source);
    let lexed = lex(&file);
    let parsed = parse(&lexed.tokens);
    let resolved = resolve_module(&parsed.module);
    let checked = check_module(&parsed.module, &resolved.resolution);
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);

    let symbol_type = |ident: &str| {
        let start = source.find(ident).expect("identifier present");
        let span = yom_source::SourceSpan::from_bounds(
            SourceId::from_index(0),
            start,
            start + ident.len(),
        )
        .expect("valid span");
        let symbol = resolved
            .resolution
            .symbol_at(span)
            .expect("resolved symbol");
        checked.info.symbol_type(symbol).expect("symbol type")
    };
    assert_eq!(symbol_type("inferred"), Type::int());
    assert_eq!(symbol_type("typed"), Type::primitive(Primitive::U8));
    assert_eq!(symbol_type("sum"), Type::primitive(Primitive::U8));
    assert_eq!(symbol_type("mixed"), Type::primitive(Primitive::I8));
    assert_eq!(symbol_type("floating"), Type::primitive(Primitive::Float));
    assert_eq!(symbol_type("single"), Type::primitive(Primitive::F32));
}

#[test]
fn literal_operand_context_is_inferred_from_the_other_operand() {
    expect_clean(concat!(
        "fn main():\n",
        "    let small: u8 = 10\n",
        "    let a: u8 = 1 + small\n",
        "    let b: u8 = small * 2\n",
        "    let c: bool = 1 == small\n",
        "    let d: bool = small < 20\n",
    ));
}

#[test]
fn literal_range_errors_cover_signed_unsigned_and_negative_cases() {
    for source in [
        "fn main():\n    let x: i8 = 128\n",
        "fn main():\n    let x: i8 = -129\n",
        "fn main():\n    let x: u8 = 256\n",
        "fn main():\n    let x: u8 = -1\n",
        "fn main():\n    let x = 9223372036854775808\n",
        "fn main():\n    let x: i64 = -9223372036854775809\n",
    ] {
        expect_code(source, DiagnosticCode::LITERAL_OUT_OF_RANGE);
    }
    expect_clean(concat!(
        "fn main():\n",
        "    let a: i8 = 127\n",
        "    let b: i8 = -128\n",
        "    let c: u8 = 255\n",
        "    let d: i64 = -9223372036854775808\n",
        "    let e: u64 = 18446744073709551615\n",
    ));
    expect_code(
        "fn main():\n    let x: f32 = 100000000000000000000000000000000000000000.0\n",
        DiagnosticCode::LITERAL_OUT_OF_RANGE,
    );
}

#[test]
fn string_ordering_concrete() {
    expect_clean(concat!(
        "fn main():\n",
        "    let a: bool = \"a\" < \"b\"\n",
        "    let b: bool = \"a\" <= \"b\"\n",
        "    let c: bool = \"a\" > \"b\"\n",
        "    let d: bool = \"a\" >= \"b\"\n",
    ));
}

#[test]
fn string_ordering_invalid() {
    let prefix = concat!(
        "fn main():\n",
        "    let text = \"a\"\n",
        "    let number: int = 1\n",
        "    let narrow: i8 = 1\n",
        "    let wide: i16 = 2\n",
        "    let x = ",
    );
    for (comparison, code, start_offset) in [
        ("text < number", "E2005", 0),
        ("number <= text", "E2005", "number <= ".len()),
        ("text > 1", "E2005", 0),
        ("1 >= text", "E2005", 0),
        ("narrow < wide", "E2005", "narrow < ".len()),
        ("true < false", "E2007", 0),
    ] {
        let source = format!("{prefix}{comparison}\n");
        let (codes, checked) = all_diagnostics(&source);
        assert_eq!(codes, [code], "{comparison}");
        let span = checked.unwrap().diagnostics[0].span.unwrap();
        assert_eq!(span.start(), prefix.len() + start_offset, "{comparison}");
        assert_eq!(span.end(), prefix.len() + comparison.len(), "{comparison}");
    }
}

#[test]
fn mismatch_and_invalid_operation_errors_are_reported() {
    expect_code(
        "fn main():\n    let x: int = true\n",
        DiagnosticCode::TYPE_MISMATCH,
    );
    expect_code(
        "fn main():\n    let a: i8 = 1\n    let b: i16 = 2\n    let c = a + b\n",
        DiagnosticCode::TYPE_MISMATCH,
    );
    expect_code(
        "fn main():\n    let x = true + false\n",
        DiagnosticCode::INVALID_OPERATION,
    );
    expect_code(
        "fn main():\n    let x = true < false\n",
        DiagnosticCode::INVALID_OPERATION,
    );
    expect_code(
        "fn main():\n    let x: u8 = 1\n    let y = -x\n",
        DiagnosticCode::INVALID_OPERATION,
    );
    expect_code(
        "fn main():\n    let x: f64 = 1.5\n    let y = x % x\n",
        DiagnosticCode::INVALID_OPERATION,
    );
    expect_code(
        "fn main():\n    let x = 1\n    let y = x.field\n",
        DiagnosticCode::INVALID_OPERATION,
    );
    expect_code(
        "fn main():\n    let x = 1\n    let y = x[0]\n",
        DiagnosticCode::INVALID_OPERATION,
    );
    expect_code(
        "fn main():\n    let x = print(1)\n",
        DiagnosticCode::TYPE_MISMATCH,
    );
}

#[test]
fn logical_and_comparison_rules_are_enforced() {
    expect_clean(concat!(
        "fn main():\n",
        "    let a = true and false or true\n",
        "    let b = not a\n",
        "    let c = 1 < 2 and 3 >= 3\n",
        "    let d = 1 != 2 and 2 == 2\n",
        "    let s: string = \"a\"\n",
        "    let same = s == \"a\"\n",
        "    let different = s != \"b\"\n",
    ));
    expect_code(
        "fn main():\n    let x = 1 and true\n",
        DiagnosticCode::TYPE_MISMATCH,
    );
    expect_code(
        "fn main():\n    let x = not 1\n",
        DiagnosticCode::TYPE_MISMATCH,
    );
    expect_code(
        "fn main():\n    let a = true\n    let b = 1\n    let c = a == b\n",
        DiagnosticCode::TYPE_MISMATCH,
    );
    expect_code(
        "fn main():\n    let x = print(1) == print(2)\n",
        DiagnosticCode::INVALID_OPERATION,
    );
}

#[test]
fn assignment_requires_a_mutable_local_and_compatible_type() {
    expect_clean(concat!(
        "fn main():\n",
        "    var x = 1\n",
        "    x = 2\n",
        "    x += 3\n",
        "    x -= 1\n",
    ));
    expect_code(
        "fn main():\n    let x = 1\n    x = 2\n",
        DiagnosticCode::IMMUTABLE_ASSIGNMENT,
    );
    expect_code(
        "fn main():\n    let x = 1\n    x += 1\n",
        DiagnosticCode::IMMUTABLE_ASSIGNMENT,
    );
    expect_code(
        "fn f(x: int):\n    x = 2\n",
        DiagnosticCode::IMMUTABLE_ASSIGNMENT,
    );
    expect_code(
        "fn main():\n    var x = 1\n    x = true\n",
        DiagnosticCode::TYPE_MISMATCH,
    );
    expect_code(
        "fn main():\n    var x = 1\n    x += true\n",
        DiagnosticCode::TYPE_MISMATCH,
    );
    expect_code(
        "fn main():\n    var x = true\n    x += true\n",
        DiagnosticCode::INVALID_OPERATION,
    );
    expect_code(
        "fn main():\n    var small: u8 = 1\n    small = true\n",
        DiagnosticCode::TYPE_MISMATCH,
    );
    expect_clean("fn main():\n    var small: u8 = 1\n    small = 2 + small\n    small += 1\n");
}

#[test]
fn functions_calls_builtin_and_void_rules_are_checked() {
    expect_clean(concat!(
        "fn add(a: int, b: int) -> int:\n",
        "    return a + b\n",
        "fn main():\n",
        "    let x = add(1, 2)\n",
        "    print(\"s\")\n",
        "    print(true)\n",
        "    print(1)\n",
        "    print(1.5)\n",
        "    print(x)\n",
    ));
    expect_code(
        "fn main():\n    let x = add(1)\nfn add(a: int, b: int) -> int:\n    return a\n",
        DiagnosticCode::INVALID_CALL,
    );
    expect_code(
        "fn add(a: int) -> int:\n    return a\nfn main():\n    let x = add()\n",
        DiagnosticCode::INVALID_CALL,
    );
    expect_code(
        "fn add(a: int) -> int:\n    return a\nfn main():\n    let x = add(true)\n",
        DiagnosticCode::TYPE_MISMATCH,
    );
    expect_code(
        "fn main():\n    let x = 1\n    x()\n",
        DiagnosticCode::INVALID_CALL,
    );
    expect_code(
        "fn add(a: int) -> int:\n    return a\nfn main():\n    let x = add\n",
        DiagnosticCode::INVALID_CALL,
    );
    expect_code("fn main():\n    print()\n", DiagnosticCode::INVALID_CALL);
    expect_code(
        "fn main():\n    print(1, 2)\n",
        DiagnosticCode::INVALID_CALL,
    );
    expect_code(
        "fn main():\n    print(print(1))\n",
        DiagnosticCode::INVALID_CALL,
    );
    expect_code(
        "fn main():\n    let x = print(1)\n",
        DiagnosticCode::TYPE_MISMATCH,
    );
}

#[test]
fn return_checking_requires_values_on_all_paths() {
    expect_clean(concat!(
        "fn choose(flag: bool) -> int:\n",
        "    if flag:\n",
        "        return 1\n",
        "    else:\n",
        "        return 2\n",
        "fn main():\n",
        "    return\n",
    ));
    expect_code(
        "fn choose(flag: bool) -> int:\n    if flag:\n        return 1\n",
        DiagnosticCode::MISSING_RETURN,
    );
    expect_code(
        "fn f() -> int:\n    return\n",
        DiagnosticCode::TYPE_MISMATCH,
    );
    expect_code("fn f():\n    return 1\n", DiagnosticCode::TYPE_MISMATCH);
    expect_code(
        "fn f() -> int:\n    return true\n",
        DiagnosticCode::TYPE_MISMATCH,
    );
    expect_code("test \"t\":\n    return 1\n", DiagnosticCode::TYPE_MISMATCH);
    expect_clean("test \"t\":\n    return\n");
}

#[test]
fn break_and_continue_require_a_while_loop() {
    expect_clean(concat!(
        "fn main():\n",
        "    while true:\n",
        "        if true:\n",
        "            break\n",
        "        continue\n",
    ));
    expect_code(
        "fn main():\n    break\n",
        DiagnosticCode::INVALID_CONTROL_FLOW,
    );
    expect_code(
        "fn main():\n    continue\n",
        DiagnosticCode::INVALID_CONTROL_FLOW,
    );
}

#[test]
fn main_signature_and_type_annotations_are_validated() {
    expect_clean("fn main():\n    return\n");
    expect_clean("fn main() -> void:\n    return\n");
    expect_clean("fn main() -> int:\n    return 0\n");
    expect_code(
        "fn main(x: int):\n    return\n",
        DiagnosticCode::INVALID_CONTROL_FLOW,
    );
    expect_code(
        "fn main() -> bool:\n    return true\n",
        DiagnosticCode::INVALID_CONTROL_FLOW,
    );
    expect_code(
        "fn main() -> i64:\n    return 0\n",
        DiagnosticCode::INVALID_CONTROL_FLOW,
    );
    expect_code(
        "fn f(x: missing) -> int:\n    return 0\n",
        DiagnosticCode::UNKNOWN_TYPE,
    );
    expect_code("fn f(x: void):\n    return\n", DiagnosticCode::UNKNOWN_TYPE);
    expect_code(
        "fn main():\n    let x: void = print(1)\n",
        DiagnosticCode::UNKNOWN_TYPE,
    );
    expect_clean("fn helper(x: int) -> int:\n    return x\n");
}
