//! P3.08 type-system tests: `Option[T]` interning, specialization
//! identity/layout/copyability, user-`Option` shadowing and the
//! construction diagnostics (ADR-016).

use yom_lexer::lex;
use yom_parser::parse;
use yom_resolve::resolve_module;
use yom_source::{SourceFile, SourceId};
use yom_types::{Layout, Type, check_module};

fn check(source: &str) -> (Vec<String>, yom_types::TypeCheckResult) {
    let file = SourceFile::new(SourceId::from_index(0), "option.yom", source);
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
fn same_payload_interns_once_with_adr012_layout() {
    let checked = expect_clean(concat!(
        "fn f(value: Option[int]) -> int:\n",
        "    return 1\n",
        "fn g(value: Option[int]) -> int:\n",
        "    let found = Option.Some(7)\n",
        "    return f(found) + g2(value)\n",
        "fn g2(value: Option[int]) -> int:\n",
        "    return 2\n",
    ));
    let infos: Vec<_> = checked
        .info
        .enums()
        .iter()
        .filter(|info| info.name == "Option[int]")
        .collect();
    assert_eq!(infos.len(), 1, "one specialization for Option[int]");
    let option = infos[0];
    assert!(option.copyable, "int payload is Copy");
    assert_eq!(option.payload_offset, 8);
    assert_eq!(option.layout, Layout { size: 16, align: 8 });
    let names: Vec<&str> = option.variants.iter().map(|v| v.name.as_str()).collect();
    assert_eq!(names, ["None", "Some"]);
    let discriminants: Vec<u32> = option.variants.iter().map(|v| v.discriminant).collect();
    assert_eq!(discriminants, [0, 1]);
    assert_eq!(option.variants[1].payload[0].ty, Type::int());
    assert_eq!(option.variants[1].payload[0].offset, 8);
    assert!(checked.info.is_copy_type(Type::Enum(option.symbol)));
    assert_eq!(checked.info.synthetic_symbol_count(), 1);
}

#[test]
fn different_payloads_are_distinct_specializations() {
    let checked = expect_clean(concat!(
        "fn f(value: Option[int]) -> int:\n",
        "    return 1\n",
        "fn g(value: Option[string]) -> int:\n",
        "    return 2\n",
    ));
    let int_info = checked
        .info
        .enum_by_name("Option[int]")
        .expect("int option");
    let string_info = checked
        .info
        .enum_by_name("Option[string]")
        .expect("string option");
    assert_ne!(int_info.symbol, string_info.symbol);
    assert!(int_info.copyable);
    assert!(!string_info.copyable, "string payload is not Copy");
    assert_eq!(checked.info.synthetic_symbol_count(), 2);
}

#[test]
fn nested_options_intern_recursively() {
    let checked = expect_clean(concat!(
        "fn f(value: Option[Option[int]]) -> int:\n",
        "    return 1\n",
        "fn g(value: Option[int]) -> int:\n",
        "    return 2\n",
    ));
    let nested = checked
        .info
        .enum_by_name("Option[Option[int]]")
        .expect("nested option");
    let inner = checked
        .info
        .enum_by_name("Option[int]")
        .expect("inner option");
    assert_eq!(nested.variants[1].payload[0].ty, Type::Enum(inner.symbol));
    assert!(nested.copyable);
    assert_ne!(nested.symbol, inner.symbol);
}

#[test]
fn early_interned_copyability_is_finalized() {
    // `Wrap` is resolved before `C`, so `Option[C]` is interned while
    // `C`'s checked copyability does not exist yet; the finalized flag
    // must still be exact for both the specialization and its holder.
    let checked = expect_clean(concat!(
        "struct Wrap:\n",
        "    maybe: Option[C]\n",
        "struct C:\n",
        "    v: int\n",
        "fn f(value: Wrap) -> int:\n",
        "    return 1\n",
    ));
    let option = checked.info.enum_by_name("Option[C]").expect("Option[C]");
    assert!(option.copyable, "Copy struct payload is Copy");
    let wrap = checked.info.struct_by_name("Wrap").expect("Wrap");
    assert!(wrap.copyable);
}

#[test]
fn user_option_enum_keeps_its_plain_type_meaning() {
    let checked = expect_clean(concat!(
        "enum Option:\n",
        "    Some(string)\n",
        "    Empty\n",
        "fn f(value: Option) -> int:\n",
        "    return 1\n",
    ));
    assert!(checked.info.enum_by_name("Option").is_some());
    assert!(
        checked
            .info
            .enums()
            .iter()
            .all(|info| !info.name.starts_with("Option[")),
        "no fallback specialization is interned behind a user Option"
    );
    assert_eq!(checked.info.synthetic_symbol_count(), 0);
}

#[test]
fn type_application_diagnostics_are_e2006() {
    expect_codes("fn main():\n    var x: Option\n", &["E2006"]);
    expect_codes("fn main():\n    var x: Option[]\n", &["E2006"]);
    expect_codes("fn main():\n    var x: Option[int, string]\n", &["E2006"]);
    expect_codes("fn main():\n    var x: Option[void]\n", &["E2006"]);
    expect_codes("fn main():\n    var x: Option[Missing]\n", &["E2006"]);
    expect_codes("fn main():\n    var x: [Option[int]; 2]\n", &["E2006"]);
    // Unsupported generic applications stay rejected (P3.09 replaced
    // the obsolete `Result[...]` negative here with this case): no
    // general generics were added for `Result`.
    expect_codes("fn main():\n    var x: Sequence[int]\n", &["E2006"]);
    expect_message(
        "fn main():\n    var x: Sequence[int]\n",
        "E2006",
        "does not take type arguments",
    );
    expect_message(
        "fn main():\n    var x: Option[void]\n",
        "E2006",
        "payload cannot be `void`",
    );
    expect_message(
        "fn main():\n    var x: Option\n",
        "E2006",
        "not a concrete type",
    );
}

#[test]
fn construction_diagnostics_keep_their_codes() {
    expect_codes("fn main():\n    let x = Option.None\n", &["E2006"]);
    expect_message(
        "fn main():\n    let x = Option.None\n",
        "E2006",
        "requires a concrete expected type",
    );
    expect_codes(
        "fn main():\n    let x = Option.Some(Option.None)\n",
        &["E2006"],
    );
    expect_codes("fn main():\n    let x = Option.Some(1, 2)\n", &["E2010"]);
    expect_codes("fn main():\n    let x = Option.Some\n", &["E2010"]);
    expect_codes(
        "fn main():\n    let x: Option[string] = Option.Some(7)\n",
        &["E2005"],
    );
    expect_codes("fn main():\n    let x = Option.Other(1)\n", &["E2022"]);
    expect_codes(
        "fn main():\n    let x: Option[int] = Option.None(1)\n",
        &["E2010"],
    );
}

#[test]
fn recursive_option_layout_is_rejected_without_internal_error() {
    expect_codes(
        "struct Node:\n    next: Option[Node]\nfn main():\n    print(1)\n",
        &["E2017"],
    );
}

#[test]
fn nonempty_none_with_expected_context_is_clean() {
    expect_clean(concat!(
        "fn f(value: Option[int]) -> int:\n",
        "    return 1\n",
        "fn main():\n",
        "    var missing: Option[int] = Option.None\n",
        "    missing = Option.Some(3)\n",
        "    print(f(missing))\n",
        "    print(f(Option.None))\n",
    ));
}
