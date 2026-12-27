//! P3.09 type-system tests: `Result[T, E]` interning, ordered-pair
//! identity/layout/copyability, user-`Result` shadowing and the
//! construction diagnostics (ADR-016).

use yom_lexer::lex;
use yom_parser::parse;
use yom_resolve::resolve_module;
use yom_source::{SourceFile, SourceId};
use yom_types::{Layout, Type, check_module};

fn check(source: &str) -> (Vec<String>, yom_types::TypeCheckResult) {
    let file = SourceFile::new(SourceId::from_index(0), "result.yom", source);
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
    let codes = checked
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str().to_owned())
        .collect();
    (codes, checked)
}

fn expect_clean(source: &str) -> yom_types::TypeCheckResult {
    let (codes, checked) = check(source);
    assert!(codes.is_empty(), "expected clean check, got {codes:?}");
    checked
}

fn expect_codes(source: &str, expected: &[&str]) {
    let (codes, _) = check(source);
    let expected: Vec<String> = expected.iter().map(|code| code.to_string()).collect();
    assert_eq!(codes, expected);
}

fn expect_message(source: &str, code: &str, needle: &str) {
    let (_, checked) = check(source);
    assert!(
        checked
            .diagnostics
            .iter()
            .any(|d| d.code.as_str() == code && d.message.contains(needle)),
        "expected {code} containing `{needle}` in {:?}",
        checked.diagnostics
    );
}

#[test]
fn same_pair_interns_once_with_adr012_layout() {
    let checked = expect_clean(concat!(
        "fn f(value: Result[int, int]) -> int:\n",
        "    return 1\n",
        "fn g(value: Result[int, int]) -> int:\n",
        "    let found: Result[int, int] = Result.Ok(7)\n",
        "    return f(found) + g2(value)\n",
        "fn g2(value: Result[int, int]) -> int:\n",
        "    return 2\n",
    ));
    let infos: Vec<_> = checked
        .info
        .enums()
        .iter()
        .filter(|info| info.name == "Result[int, int]")
        .collect();
    assert_eq!(infos.len(), 1, "one specialization for Result[int, int]");
    let result = infos[0];
    assert!(result.copyable, "int payloads are Copy");
    assert_eq!(result.payload_offset, 8);
    assert_eq!(result.layout, Layout { size: 16, align: 8 });
    let names: Vec<&str> = result.variants.iter().map(|v| v.name.as_str()).collect();
    assert_eq!(names, ["Ok", "Err"]);
    let discriminants: Vec<u32> = result.variants.iter().map(|v| v.discriminant).collect();
    assert_eq!(discriminants, [0, 1]);
    assert_eq!(result.variants[0].payload[0].ty, Type::int());
    assert_eq!(result.variants[0].payload[0].offset, 8);
    assert_eq!(result.variants[1].payload[0].ty, Type::int());
    assert_eq!(result.variants[1].payload[0].offset, 8);
    assert!(checked.info.is_copy_type(Type::Enum(result.symbol)));
    assert_eq!(checked.info.synthetic_symbol_count(), 1);
}

#[test]
fn ordered_pair_identity_is_sensitive_to_payload_order() {
    let checked = expect_clean(concat!(
        "fn f(value: Result[int, string]) -> int:\n",
        "    return 1\n",
        "fn g(value: Result[string, int]) -> int:\n",
        "    return 2\n",
        "fn h(value: Option[int]) -> int:\n",
        "    return 3\n",
        "fn i(value: Result[int, int]) -> int:\n",
        "    return 4\n",
    ));
    let int_string = checked
        .info
        .enum_by_name("Result[int, string]")
        .expect("Result[int, string]");
    let string_int = checked
        .info
        .enum_by_name("Result[string, int]")
        .expect("Result[string, int]");
    let option = checked
        .info
        .enum_by_name("Option[int]")
        .expect("Option[int]");
    let int_int = checked
        .info
        .enum_by_name("Result[int, int]")
        .expect("Result[int, int]");
    assert_ne!(int_string.symbol, string_int.symbol);
    assert_ne!(int_string.symbol, option.symbol);
    assert_ne!(int_int.symbol, option.symbol);
    assert_eq!(int_string.variants[0].payload[0].ty, Type::int());
    assert_eq!(
        int_string.variants[1].payload[0].ty,
        Type::Primitive(yom_types::Primitive::String)
    );
    assert_eq!(
        string_int.variants[0].payload[0].ty,
        Type::Primitive(yom_types::Primitive::String)
    );
    assert_eq!(string_int.variants[1].payload[0].ty, Type::int());
    // A string on either side makes the whole result non-Copy, even
    // though the active variant at runtime may be the int side.
    assert!(!int_string.copyable);
    assert!(!string_int.copyable);
    assert!(int_int.copyable);
    assert_eq!(checked.info.synthetic_symbol_count(), 4);
}

#[test]
fn void_success_is_a_unit_copyable_ok_variant() {
    let checked = expect_clean(concat!(
        "fn f(value: Result[void, int]) -> int:\n",
        "    return 1\n",
        "fn g(value: Result[void, string]) -> int:\n",
        "    return 2\n",
    ));
    let void_int = checked
        .info
        .enum_by_name("Result[void, int]")
        .expect("Result[void, int]");
    assert!(void_int.variants[0].payload.is_empty(), "unit Ok");
    assert_eq!(void_int.variants[0].discriminant, 0);
    assert_eq!(void_int.variants[1].payload[0].ty, Type::int());
    assert!(void_int.copyable, "void success plus Copy error is Copy");
    let void_string = checked
        .info
        .enum_by_name("Result[void, string]")
        .expect("Result[void, string]");
    assert!(void_string.variants[0].payload.is_empty());
    assert!(!void_string.copyable, "string error is not Copy");
}

#[test]
fn nested_result_and_option_payloads_intern_recursively() {
    let checked = expect_clean(concat!(
        "fn f(value: Result[Option[int], int]) -> int:\n",
        "    return 1\n",
        "fn g(value: Result[int, Option[string]]) -> int:\n",
        "    return 2\n",
        "fn h(value: Option[Result[int, int]]) -> int:\n",
        "    return 3\n",
    ));
    let nested = checked
        .info
        .enum_by_name("Result[Option[int], int]")
        .expect("nested option in Ok");
    let inner = checked
        .info
        .enum_by_name("Option[int]")
        .expect("inner option");
    assert_eq!(nested.variants[0].payload[0].ty, Type::Enum(inner.symbol));
    assert!(nested.copyable);
    let nested_err = checked
        .info
        .enum_by_name("Result[int, Option[string]]")
        .expect("nested option in Err");
    assert!(!nested_err.copyable, "Option[string] error is not Copy");
    let wrapped = checked
        .info
        .enum_by_name("Option[Result[int, int]]")
        .expect("result inside option");
    let result = checked
        .info
        .enum_by_name("Result[int, int]")
        .expect("inner result");
    assert_eq!(wrapped.variants[1].payload[0].ty, Type::Enum(result.symbol));
    assert!(wrapped.copyable);
}

#[test]
fn early_interned_copyability_is_finalized() {
    // `Wrap` is resolved before `C`, so `Result[C, int]` is interned
    // while `C`'s checked copyability does not exist yet; the
    // finalized flag must still be exact for both the specialization
    // and its holder.
    let checked = expect_clean(concat!(
        "struct Wrap:\n",
        "    outcome: Result[C, int]\n",
        "struct C:\n",
        "    v: int\n",
        "fn f(value: Wrap) -> int:\n",
        "    return 1\n",
    ));
    let result = checked
        .info
        .enum_by_name("Result[C, int]")
        .expect("Result[C, int]");
    assert!(result.copyable, "Copy struct payload is Copy");
    let wrap = checked.info.struct_by_name("Wrap").expect("Wrap");
    assert!(wrap.copyable);
}

#[test]
fn user_result_enum_keeps_its_plain_type_meaning() {
    let checked = expect_clean(concat!(
        "enum Result:\n",
        "    Ok(string)\n",
        "    Failed\n",
        "fn f(value: Result) -> int:\n",
        "    return 1\n",
    ));
    assert!(checked.info.enum_by_name("Result").is_some());
    assert!(
        checked
            .info
            .enums()
            .iter()
            .all(|info| !info.name.starts_with("Result[")),
        "no fallback specialization is interned behind a user Result"
    );
    assert_eq!(checked.info.synthetic_symbol_count(), 0);
}

#[test]
fn type_application_diagnostics_are_e2006() {
    expect_codes("fn main():\n    var x: Result\n", &["E2006"]);
    expect_codes("fn main():\n    var x: Result[]\n", &["E2006"]);
    expect_codes("fn main():\n    var x: Result[int]\n", &["E2006"]);
    expect_codes(
        "fn main():\n    var x: Result[int, string, bool]\n",
        &["E2006"],
    );
    expect_codes("fn main():\n    var x: Result[int, void]\n", &["E2006"]);
    expect_codes("fn main():\n    var x: Result[Missing, int]\n", &["E2006"]);
    expect_codes("fn main():\n    var x: Result[int, Missing]\n", &["E2006"]);
    expect_codes("fn main():\n    var x: [Result[int, int]; 2]\n", &["E2006"]);
    expect_message(
        "fn main():\n    var x: Result[int, void]\n",
        "E2006",
        "error payload cannot be `void`",
    );
    expect_message(
        "fn main():\n    var x: Result\n",
        "E2006",
        "not a concrete type",
    );
    expect_message(
        "fn main():\n    var x: Result[int]\n",
        "E2006",
        "expects exactly two payload type arguments",
    );
}

#[test]
fn construction_requires_a_concrete_expected_type() {
    // Neither constructor specifies the other payload side, so a
    // bare construction can never infer the specialization.
    expect_codes("fn main():\n    let x = Result.Ok(7)\n", &["E2006"]);
    expect_codes("fn main():\n    let x = Result.Err(7)\n", &["E2006"]);
    expect_codes("fn main():\n    let x = Result.Ok()\n", &["E2006"]);
    expect_codes(
        "fn main():\n    let x = Option.Some(Result.Ok(7))\n",
        &["E2006"],
    );
    // A `match` scrutinee is not an expected-type context either: the
    // arms resolve from the scrutinee's specialization, which does
    // not exist until the other payload side is known.
    expect_codes(
        concat!(
            "fn main():\n",
            "    match Result.Ok(1):\n",
            "        case Result.Ok(n):\n",
            "            print(n)\n",
            "        case Result.Err(n):\n",
            "            print(n)\n",
        ),
        &["E2006"],
    );
    expect_message(
        "fn main():\n    let x = Result.Ok(7)\n",
        "E2006",
        "requires a concrete expected type",
    );
    expect_message(
        "fn main():\n    let x = Result.Err(7)\n",
        "E2006",
        "requires a concrete expected type",
    );
}

#[test]
fn construction_diagnostics_keep_their_codes() {
    // Arity (E2010), including the void-success unit form.
    expect_codes(
        "fn main():\n    let x: Result[int, int] = Result.Ok(1, 2)\n",
        &["E2010"],
    );
    expect_codes(
        "fn main():\n    let x: Result[int, int] = Result.Err()\n",
        &["E2010"],
    );
    expect_codes(
        "fn main():\n    let x: Result[int, int] = Result.Err(1, 2)\n",
        &["E2010"],
    );
    expect_codes(
        "fn main():\n    let x: Result[int, int] = Result.Ok()\n",
        &["E2010"],
    );
    expect_codes(
        "fn main():\n    let x: Result[void, int] = Result.Ok(7)\n",
        &["E2010"],
    );
    expect_codes(
        "fn main():\n    let x: Result[int, int] = Result.Ok\n",
        &["E2010"],
    );
    // Explicit argument modes are plain-value violations (E2010).
    expect_codes(
        "fn main():\n    var n = 7\n    let x: Result[int, int] = Result.Ok(mut n)\n",
        &["E2010"],
    );
    expect_codes(
        "fn main():\n    var n = 7\n    let x: Result[int, int] = Result.Err(move n)\n",
        &["E2010"],
    );
    // Contextual payload mismatches on either side (E2005).
    expect_codes(
        "fn main():\n    let x: Result[int, string] = Result.Ok(\"bad\")\n",
        &["E2005"],
    );
    expect_codes(
        "fn main():\n    let x: Result[int, string] = Result.Err(7)\n",
        &["E2005"],
    );
    // Unknown variant and bare fallback name.
    expect_codes("fn main():\n    let x = Result.Other(1)\n", &["E2022"]);
    expect_codes("fn main():\n    let x = Result\n", &["E2010"]);
    expect_codes("fn main():\n    let x = Result(1)\n", &["E2010"]);
}

#[test]
fn contextual_constructions_are_clean_in_each_context() {
    expect_clean(concat!(
        "struct Holder:\n",
        "    outcome: Result[int, string]\n",
        "fn make(code: int) -> Result[int, string]:\n",
        "    if code < 0:\n",
        "        return Result.Err(\"negative\")\n",
        "    return Result.Ok(code)\n",
        "fn consume(value: Result[int, string]) -> int:\n",
        "    return 1\n",
        "fn main():\n",
        "    var holder = Holder { outcome: Result.Ok(3) }\n",
        "    var chosen: Result[void, int] = Result.Ok()\n",
        "    chosen = Result.Err(4)\n",
        "    let nested: Option[Result[int, int]] = Option.Some(Result.Ok(5))\n",
        "    print(consume(holder.outcome))\n",
        "    print(consume(make(1)))\n",
        "    print(consume(Result.Err(\"x\")))\n",
    ));
}

#[test]
fn nested_result_constructor_contexts_are_clean() {
    expect_clean(concat!(
        "struct Holder:\n",
        "    outcome: Result[int, int] = Result.Err(2)\n",
        "fn main():\n",
        "    let nested: Result[Result[int, int], string] = Result.Ok(Result.Err(3))\n",
        "    let wrapped: Option[Result[int, string]] = Option.Some(Result.Err(\"bad\"))\n",
        "    print(1)\n",
    ));
}

#[test]
fn lowercase_result_contract_is_unaffected() {
    expect_clean(concat!(
        "fn classify(value: Result[int, int]) -> int:\n",
        "    ensures result == 0 or result == 1\n",
        "    match value:\n",
        "        case Result.Ok(n):\n",
        "            return 0\n",
        "        case Result.Err(n):\n",
        "            return 1\n",
        "fn main():\n",
        "    print(classify(Result.Ok(1)))\n",
    ));
}

#[test]
fn match_diagnostics_are_e2022_and_binding_arity_is_e2010() {
    expect_codes(
        concat!(
            "fn show(value: Result[int, int]) -> int:\n",
            "    match value:\n",
            "        case Result.Ok(n):\n",
            "            return n\n",
            "fn main():\n",
            "    print(show(Result.Ok(1)))\n",
        ),
        &["E2022"],
    );
    expect_codes(
        concat!(
            "fn show(value: Result[int, int]) -> int:\n",
            "    match value:\n",
            "        case Result.Ok():\n",
            "            return 0\n",
            "        case Result.Err(n):\n",
            "            return n\n",
            "fn main():\n",
            "    print(show(Result.Ok(1)))\n",
        ),
        &["E2010"],
    );
    expect_clean(concat!(
        "fn show(value: Result[void, int]) -> int:\n",
        "    match value:\n",
        "        case Result.Ok():\n",
        "            return 1\n",
        "        case Result.Err(n):\n",
        "            return n\n",
        "fn main():\n",
        "    print(show(Result.Ok()))\n",
    ));
}

#[test]
fn recursive_result_layouts_are_rejected_without_internal_error() {
    expect_codes(
        "struct Node:\n    next: Result[Node, int]\nfn main():\n    print(1)\n",
        &["E2017"],
    );
    expect_codes(
        "enum Token:\n    Held(Result[Token, int])\nfn main():\n    print(1)\n",
        &["E2022"],
    );
    expect_codes(
        "struct Node:\n    next: Result[int, Node]\nfn main():\n    print(1)\n",
        &["E2017"],
    );
}

#[test]
fn contract_construction_is_impure() {
    expect_codes(
        concat!(
            "fn f(value: int) -> Result[int, int]:\n",
            "    ensures Result.Ok(value)\n",
            "    return Result.Ok(value)\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        &["E2013"],
    );
}
