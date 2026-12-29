//! ADR-030 type tests: the sealed non-Copy `JsonValue` owner and
//! the reserved Copy canonical `JsonError` enum (tags 0-8), with
//! synthetic interning, true-absence fallback construction and
//! matching, reservation against declarations, lexical shadowing,
//! and canonical materialization round-trips.

use std::collections::{HashMap, HashSet};

use yom_lexer::lex;
use yom_parser::parse;
use yom_resolve::{ResolveOutput, resolve_module};
use yom_source::{SourceFile, SourceId, SourceSpan};
use yom_types::{
    CanonicalType, HANDLE_LAYOUT, JSON_ERROR_VARIANTS, Layout, OwnershipCategory, Primitive, Type,
    TypeCheckResult, check_module, check_module_with_external_canonical, slot_layout,
};

fn parse_and_resolve(source: &str) -> (yom_ast::Module, ResolveOutput) {
    let file = SourceFile::new(SourceId::from_index(0), "json_types.yom", source);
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
    (parsed.module, resolved)
}

fn check(source: &str) -> (Vec<String>, TypeCheckResult) {
    let (module, resolved) = parse_and_resolve(source);
    let checked = check_module(&module, &resolved.resolution);
    let codes = checked
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str().to_owned())
        .collect();
    (codes, checked)
}

/// Like [`check`], but tolerates resolution diagnostics. Used only
/// for bare sealed-owner construction syntax, where resolution
/// deliberately leaves `JsonValue` undefined (it is not a fallback
/// constructor) while the checker itself must still reject the use
/// with its sealed-owner diagnostic when run standalone.
fn check_ignoring_resolution(source: &str) -> (Vec<String>, TypeCheckResult) {
    let file = SourceFile::new(SourceId::from_index(0), "json_types.yom", source);
    let lexed = lex(&file);
    assert!(lexed.diagnostics.is_empty(), "{:?}", lexed.diagnostics);
    let parsed = parse(&lexed.tokens);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let resolved = resolve_module(&parsed.module);
    let checked = check_module(&parsed.module, &resolved.resolution);
    let codes = checked
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str().to_owned())
        .collect();
    (codes, checked)
}

fn expect_clean(source: &str) -> TypeCheckResult {
    let (codes, checked) = check(source);
    assert!(codes.is_empty(), "expected clean check, got {codes:?}");
    checked
}

fn expect_any_code(source: &str, expected: &str) {
    let (codes, _) = check(source);
    assert!(
        codes.iter().any(|code| code == expected),
        "expected {expected} in {codes:?}"
    );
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

fn spans_of(source: &str, needle: &str) -> Vec<SourceSpan> {
    let mut spans = Vec::new();
    let mut offset = 0;
    while let Some(index) = source[offset..].find(needle) {
        let start = offset + index;
        let end = start + needle.len();
        let is_boundary =
            |byte: Option<u8>| !matches!(byte, Some(b) if b.is_ascii_alphanumeric() || b == b'_');
        let before = if start == 0 {
            None
        } else {
            Some(source.as_bytes()[start - 1])
        };
        let after = source.as_bytes().get(end).copied();
        offset = end;
        if is_boundary(before) && is_boundary(after) {
            spans.push(SourceSpan::from_bounds(SourceId::from_index(0), start, end).expect("span"));
        }
    }
    spans
}

const ALL_ARMS: &str = concat!(
    "        case JsonError.InvalidSyntax(offset):\n            return offset\n",
    "        case JsonError.TrailingData(offset):\n            return offset\n",
    "        case JsonError.DuplicateKey(offset):\n            return offset\n",
    "        case JsonError.InvalidUnicode(offset):\n            return offset\n",
    "        case JsonError.LimitExceeded(offset):\n            return offset\n",
    "        case JsonError.InvalidText(offset):\n            return offset\n",
    "        case JsonError.WrongKind:\n            return 6\n",
    "        case JsonError.NotInteger:\n            return 7\n",
    "        case JsonError.OutOfRange:\n            return 8\n",
);

#[test]
fn json_error_variants_are_exact_in_tag_order() {
    assert_eq!(
        JSON_ERROR_VARIANTS,
        [
            "InvalidSyntax",
            "TrailingData",
            "DuplicateKey",
            "InvalidUnicode",
            "LimitExceeded",
            "InvalidText",
            "WrongKind",
            "NotInteger",
            "OutOfRange",
        ]
    );
    assert_eq!(CanonicalType::JsonError.display_name(), "JsonError");
    assert_eq!(CanonicalType::JsonValue.display_name(), "JsonValue");
}

#[test]
fn json_error_interns_once_copyable_with_exact_layout() {
    let checked = expect_clean(concat!(
        "fn f() -> int:\n",
        "    let a: JsonError = JsonError.InvalidSyntax(3)\n",
        "    let b: JsonError = JsonError.WrongKind\n",
        "    let c: JsonError = JsonError.OutOfRange\n",
        "    return 0\n",
    ));
    let infos: Vec<_> = checked
        .info
        .enums()
        .iter()
        .filter(|info| info.name == "JsonError")
        .collect();
    assert_eq!(infos.len(), 1, "one interned JsonError enum");
    let info = infos[0];
    assert!(info.copyable, "JsonError is Copy");
    let names: Vec<&str> = info.variants.iter().map(|v| v.name.as_str()).collect();
    assert_eq!(names, JSON_ERROR_VARIANTS);
    let tags: Vec<u32> = info.variants.iter().map(|v| v.discriminant).collect();
    assert_eq!(tags, (0..9).collect::<Vec<_>>());
    for (tag, variant) in info.variants.iter().enumerate() {
        if tag < 6 {
            assert_eq!(variant.payload.len(), 1, "{}", variant.name);
            assert_eq!(variant.payload[0].ty, Type::int());
            assert_eq!(variant.payload[0].offset, 8, "int payload offset");
        } else {
            assert!(variant.payload.is_empty(), "{} is unit", variant.name);
        }
    }
    // u32 tag at offset 0 (payload_offset 8), sole int payload at
    // offset 8, size 16, alignment 8.
    assert_eq!(info.payload_offset, 8);
    assert_eq!(info.layout, Layout { size: 16, align: 8 });
    assert_eq!(
        checked.info.canonical_type_of(Type::Enum(info.symbol)),
        Some(CanonicalType::JsonError)
    );
    let stored = expect_clean(concat!(
        "struct Failure:\n",
        "    error: JsonError\n",
        "fn main():\n",
        "    let failure = Failure { error: JsonError.TrailingData(2) }\n",
        "    print(1)\n",
    ));
    let failure = stored.info.struct_by_name("Failure").expect("Failure");
    assert!(failure.copyable, "a JsonError field keeps the struct Copy");
}

#[test]
fn json_error_constructions_and_errors_are_exact() {
    for construction in [
        "JsonError.InvalidSyntax(0)",
        "JsonError.TrailingData(1)",
        "JsonError.DuplicateKey(2)",
        "JsonError.InvalidUnicode(3)",
        "JsonError.LimitExceeded(4)",
        "JsonError.InvalidText(5)",
        "JsonError.WrongKind",
        "JsonError.NotInteger",
        "JsonError.OutOfRange",
    ] {
        let source =
            format!("fn main():\n    let error: JsonError = {construction}\n    print(1)\n");
        expect_clean(&source);
    }
    // Payload arity and type follow ordinary enum construction.
    expect_any_code(
        "fn main():\n    let error = JsonError.InvalidSyntax()\n    print(1)\n",
        "E2010",
    );
    expect_any_code(
        "fn main():\n    let error = JsonError.InvalidSyntax\n    print(1)\n",
        "E2010",
    );
    expect_any_code(
        "fn main():\n    let error = JsonError.WrongKind(1)\n    print(1)\n",
        "E2010",
    );
    expect_any_code(
        "fn main():\n    let error = JsonError.InvalidSyntax(\"x\")\n    print(1)\n",
        "E2005",
    );
    expect_message(
        "fn main():\n    let error = JsonError.Nope\n    print(1)\n",
        "E2022",
        "enum `JsonError` has no variant `Nope`",
    );
    expect_message(
        "fn main():\n    let error = JsonError.Nope(1)\n    print(1)\n",
        "E2022",
        "enum `JsonError` has no variant `Nope`",
    );
}

#[test]
fn json_error_match_is_exhaustive_with_int_bindings() {
    let source = format!("fn f(take error: JsonError) -> int:\n    match error:\n{ALL_ARMS}");
    let (module, resolved) = parse_and_resolve(&source);
    let checked = check_module(&module, &resolved.resolution);
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    // The first `offset` occurrence is its binding in InvalidSyntax.
    let binding = resolved
        .resolution
        .symbol_at(spans_of(&source, "offset")[0])
        .expect("offset binding symbol");
    assert_eq!(checked.info.symbol_type(binding), Some(Type::int()));

    // Missing the last variant is E2022 naming it.
    expect_message(
        concat!(
            "fn f(take error: JsonError) -> int:\n",
            "    match error:\n",
            "        case JsonError.InvalidSyntax(offset):\n            return offset\n",
            "        case JsonError.TrailingData(offset):\n            return offset\n",
            "        case JsonError.DuplicateKey(offset):\n            return offset\n",
            "        case JsonError.InvalidUnicode(offset):\n            return offset\n",
            "        case JsonError.LimitExceeded(offset):\n            return offset\n",
            "        case JsonError.InvalidText(offset):\n            return offset\n",
            "        case JsonError.WrongKind:\n            return 6\n",
            "        case JsonError.NotInteger:\n            return 7\n",
        ),
        "E2022",
        "non-exhaustive match on enum `JsonError`: missing variant `OutOfRange`",
    );
    // Binding arity: payload variant without binding, unit with one.
    expect_any_code(
        concat!(
            "fn f(take error: JsonError) -> int:\n",
            "    match error:\n",
            "        case JsonError.InvalidSyntax:\n            return 0\n",
            "        case JsonError.TrailingData(offset):\n            return offset\n",
            "        case JsonError.DuplicateKey(offset):\n            return offset\n",
            "        case JsonError.InvalidUnicode(offset):\n            return offset\n",
            "        case JsonError.LimitExceeded(offset):\n            return offset\n",
            "        case JsonError.InvalidText(offset):\n            return offset\n",
            "        case JsonError.WrongKind:\n            return 6\n",
            "        case JsonError.NotInteger:\n            return 7\n",
            "        case JsonError.OutOfRange:\n            return 8\n",
        ),
        "E2010",
    );
    expect_any_code(
        concat!(
            "fn f(take error: JsonError) -> int:\n",
            "    match error:\n",
            "        case JsonError.WrongKind(value):\n            return value\n",
            "        case JsonError.InvalidSyntax(offset):\n            return offset\n",
            "        case JsonError.TrailingData(offset):\n            return offset\n",
            "        case JsonError.DuplicateKey(offset):\n            return offset\n",
            "        case JsonError.InvalidUnicode(offset):\n            return offset\n",
            "        case JsonError.LimitExceeded(offset):\n            return offset\n",
            "        case JsonError.InvalidText(offset):\n            return offset\n",
            "        case JsonError.NotInteger:\n            return 7\n",
            "        case JsonError.OutOfRange:\n            return 8\n",
        ),
        "E2010",
    );
}

#[test]
fn bare_json_error_is_not_a_value_and_takes_no_type_arguments() {
    expect_message(
        "fn main():\n    let error = JsonError\n    print(1)\n",
        "E2010",
        "`JsonError` alone is not a value; construct a variant such as `JsonError.WrongKind` (the type `JsonError` needs no import)",
    );
    expect_message(
        "fn main():\n    let error = JsonError(0)\n    print(1)\n",
        "E2010",
        "`JsonError` alone is not callable; construct a variant such as `JsonError.WrongKind`",
    );
    expect_message(
        "fn f(error: JsonError[int]) -> int:\n    return 0\n",
        "E2006",
        "`JsonError` does not take type arguments, found 1; write `JsonError` as the type",
    );
}

#[test]
fn json_names_are_reserved_against_declarations() {
    for name in ["JsonValue", "JsonError"] {
        let struct_source = format!("struct {name}:\n    x: int\n\nfn main():\n    print(1)\n");
        expect_message(
            &struct_source,
            "E2023",
            &format!(
                "`{name}` is a compiler-provided type name and cannot be redefined; choose a distinct type name for this declaration"
            ),
        );
        let enum_source = format!("enum {name}:\n    Variant\n\nfn main():\n    print(1)\n");
        expect_any_code(&enum_source, "E2023");
    }
}

#[test]
fn lexical_shadows_win_over_json_error_fallback() {
    // A local receiver keeps its ordinary meaning; no JsonError enum
    // is interned for it.
    let checked = expect_clean(concat!(
        "struct Holder:\n",
        "    WrongKind: int\n",
        "fn main():\n",
        "    let JsonError = Holder { WrongKind: 3 }\n",
        "    print(JsonError.WrongKind)\n",
    ));
    assert!(checked.info.enum_by_name("JsonError").is_none());

    // A module function of the same spelling is an ordinary call.
    let checked = expect_clean(concat!(
        "fn JsonError() -> int:\n",
        "    return 7\n",
        "fn main():\n",
        "    print(JsonError())\n",
    ));
    assert!(checked.info.enum_by_name("JsonError").is_none());

    // A parameter named JsonValue is an ordinary int, never the
    // sealed type or a construction attempt.
    expect_clean(concat!(
        "fn f(JsonValue: int) -> int:\n",
        "    return JsonValue\n",
        "fn main():\n",
        "    print(1)\n",
    ));
    expect_any_code(
        concat!(
            "fn f(JsonValue: int) -> int:\n",
            "    let value = JsonValue.len\n",
            "    return 0\n",
        ),
        "E2007",
    );

    // A lexical shadow in match-arm position is E2022, not a
    // fallback arm: the type annotation still denotes the compiler
    // enum (no E2006), so only arm-qualifier errors appear.
    let (codes, _) = check(concat!(
        "fn f(take error: JsonError) -> int:\n",
        "    let JsonError = 1\n",
        "    match error:\n",
        "        case JsonError.WrongKind:\n            return 6\n",
        "fn main():\n",
        "    print(f(JsonError.WrongKind))\n",
    ));
    assert!(codes.iter().any(|code| code == "E2022"), "{codes:?}");
    assert!(!codes.iter().any(|code| code == "E2006"), "{codes:?}");
}

#[test]
fn json_value_identity_layout_and_ownership() {
    assert_ne!(Type::JsonValue, Type::Arguments);
    assert_ne!(Type::JsonValue, Type::ProcessOutput);
    assert_eq!(Type::JsonValue.name(), "JsonValue");
    assert_eq!(Type::JsonValue.as_primitive(), None);
    assert!(!Type::JsonValue.is_printable());
    assert_eq!(Type::JsonValue.layout(), Some(HANDLE_LAYOUT));
    assert_eq!(slot_layout(Type::JsonValue), Ok(HANDLE_LAYOUT));
    assert_eq!(
        Type::JsonValue.ownership_category(),
        OwnershipCategory::Owned
    );
    assert_eq!(CanonicalType::JsonValue.display_name(), "JsonValue");
}

#[test]
fn json_value_annotations_transport_read_mut_take_and_clone() {
    let checked = expect_clean(concat!(
        "fn read_value(value: JsonValue) -> int:\n",
        "    return 0\n",
        "fn touch(mut value: JsonValue):\n",
        "    read_value(value)\n",
        "fn forward_mut(mut value: JsonValue):\n",
        "    touch(mut value)\n",
        "fn consume(take value: JsonValue) -> JsonValue:\n",
        "    return value\n",
        "fn clone_value(value: JsonValue) -> JsonValue:\n",
        "    return clone(value)\n",
        "fn make_none() -> Option[JsonValue]:\n",
        "    return Option.None\n",
        "fn make_err() -> Result[JsonValue, JsonError]:\n",
        "    return Result.Err(JsonError.WrongKind)\n",
        "fn main():\n",
        "    print(1)\n",
    ));
    assert!(!checked.info.is_copy_type(Type::JsonValue));
    assert_eq!(
        checked.info.ownership_of(Type::JsonValue),
        OwnershipCategory::Owned
    );
    assert_eq!(
        checked.info.canonical_type_of(Type::JsonValue),
        Some(CanonicalType::JsonValue)
    );
    let option = checked
        .info
        .enum_by_name("Option[JsonValue]")
        .expect("Option[JsonValue]");
    assert!(!option.copyable, "Option[JsonValue] is non-Copy");
    assert_eq!(
        checked.info.canonical_type_of(Type::Enum(option.symbol)),
        Some(CanonicalType::Option(Box::new(CanonicalType::JsonValue)))
    );
    let result = checked
        .info
        .enum_by_name("Result[JsonValue, JsonError]")
        .expect("Result[JsonValue, JsonError]");
    assert!(!result.copyable);
    assert_eq!(
        checked.info.canonical_type_of(Type::Enum(result.symbol)),
        Some(CanonicalType::Result(
            Box::new(CanonicalType::JsonValue),
            Box::new(CanonicalType::JsonError),
        ))
    );
}

#[test]
fn json_value_in_aggregates_is_handle_non_copy_and_never_array_element() {
    let checked = expect_clean(concat!(
        "struct Holder:\n",
        "    value: JsonValue\n",
        "    error: JsonError\n",
        "    n: int\n",
        "fn keep(holder: Holder) -> int:\n",
        "    return 0\n",
        "fn main():\n",
        "    print(1)\n",
    ));
    let holder = checked.info.struct_by_name("Holder").expect("Holder");
    assert!(!holder.copyable, "a JsonValue field is never Copy");
    assert_eq!(holder.layout, Layout { size: 32, align: 8 });
    let field_types: Vec<Type> = holder.fields.iter().map(|f| f.ty).collect();
    assert_eq!(field_types[0], Type::JsonValue);
    assert_eq!(field_types[2], Type::int());
    let offsets: Vec<usize> = holder.fields.iter().map(|f| f.offset).collect();
    assert_eq!(
        offsets,
        [0, 8, 24],
        "JsonValue is a handle slot and JsonError is a 16-byte enum"
    );
    assert!(!checked.info.is_copy_type(Type::Struct(holder.symbol)));

    let checked = expect_clean(concat!(
        "enum Stored:\n",
        "    Value(JsonValue)\n",
        "    Empty\n",
        "fn keep(take stored: Stored) -> int:\n",
        "    return 0\n",
        "fn main():\n",
        "    print(1)\n",
    ));
    let stored = checked.info.enum_by_name("Stored").expect("Stored");
    assert!(!stored.copyable, "an enum carrying JsonValue is non-Copy");
    assert_eq!(stored.layout, Layout { size: 16, align: 8 });
    assert_eq!(stored.payload_offset, 8);
    assert_eq!(stored.variants[0].payload[0].ty, Type::JsonValue);
    assert_eq!(stored.variants[0].payload[0].offset, 8);

    // Direct arrays are rejected by annotation, literal and repeat.
    expect_any_code(
        "fn f(values: [JsonValue; 2]) -> int:\n    return 0\n",
        "E2006",
    );
    expect_any_code(
        concat!(
            "fn f(value: JsonValue) -> int:\n",
            "    let values = [value, value]\n",
            "    return 0\n",
        ),
        "E2006",
    );
    expect_any_code(
        concat!(
            "fn f(value: JsonValue) -> int:\n",
            "    let values = [value; 2]\n",
            "    return 0\n",
        ),
        "E2006",
    );
    // JsonError enum elements stay deferred like every enum.
    expect_any_code(
        "fn f(errors: [JsonError; 2]) -> int:\n    return 0\n",
        "E2006",
    );
}

#[test]
fn json_value_cannot_be_forged_or_substituted() {
    expect_message(
        "fn main():\n    let value: JsonValue = 1\n    print(1)\n",
        "E2005",
        "expected `JsonValue`, found `int`",
    );
    expect_message(
        "fn main():\n    let value: JsonValue = buffer_new()\n    print(1)\n",
        "E2005",
        "expected `JsonValue`, found `buffer`",
    );
    expect_any_code(
        concat!("fn f(args: Arguments) -> JsonValue:\n", "    return args\n",),
        "E2005",
    );
    expect_any_code(
        concat!(
            "fn f(value: JsonValue) -> Arguments:\n",
            "    return value\n",
        ),
        "E2005",
    );
    // A plain read cannot feed a take parameter, and vice versa.
    expect_any_code(
        concat!(
            "fn consume(take value: JsonValue) -> int:\n",
            "    return 0\n",
            "fn f(value: JsonValue) -> int:\n",
            "    return consume(value)\n",
        ),
        "E2010",
    );
}

#[test]
fn json_value_bare_names_calls_members_print_and_equality_are_rejected() {
    for source in [
        "fn main():\n    let value = JsonValue\n    print(1)\n",
        "fn main():\n    let value = JsonValue(1)\n    print(1)\n",
        "fn main():\n    let value = JsonValue.new\n    print(1)\n",
        "fn main():\n    let value = JsonValue.new(1)\n    print(1)\n",
    ] {
        let (codes, _) = check_ignoring_resolution(source);
        assert!(
            codes.iter().any(|code| code == "E2010"),
            "expected E2010 in {codes:?} for {source:?}"
        );
    }
    let (_, checked) =
        check_ignoring_resolution("fn main():\n    let value = JsonValue(1)\n    print(1)\n");
    assert!(
        checked
            .diagnostics
            .iter()
            .any(|d| d.code.as_str() == "E2010" && d.message.contains("cannot be constructed")),
        "expected a sealed-construction diagnostic in {:?}",
        checked.diagnostics
    );
    expect_message(
        "fn f(value: JsonValue[int]) -> int:\n    return 0\n",
        "E2006",
        "`JsonValue` does not take type arguments, found 1; write `JsonValue` as the type",
    );
    // No user-accessible members, methods, printing or equality.
    expect_any_code(
        concat!(
            "fn f(value: JsonValue) -> int:\n",
            "    let field = value.len\n",
            "    return 0\n",
        ),
        "E2007",
    );
    expect_any_code(
        concat!(
            "fn f(value: JsonValue) -> int:\n",
            "    let text = value.as_string()\n",
            "    return 0\n",
        ),
        "E2010",
    );
    expect_any_code("fn f(value: JsonValue):\n    print(value)\n", "E2010");
    expect_any_code(
        concat!(
            "fn f(value: JsonValue) -> bool:\n",
            "    return value == value\n",
        ),
        "E2007",
    );
}

#[test]
fn json_canonical_shapes_materialize_and_hash_round_trip() {
    let source = concat!(
        "fn keep(value: JsonValue) -> JsonValue:\n",
        "    return clone(value)\n",
        "fn fail() -> Result[JsonValue, JsonError]:\n",
        "    return Result.Err(JsonError.InvalidText(4))\n",
        "fn main():\n",
        "    print(1)\n",
    );
    let (module, resolved) = parse_and_resolve(source);
    let span = spans_of(source, "print")[0];
    let shapes: Vec<CanonicalType> = vec![
        CanonicalType::JsonValue,
        CanonicalType::JsonError,
        CanonicalType::Result(
            Box::new(CanonicalType::JsonValue),
            Box::new(CanonicalType::JsonError),
        ),
        CanonicalType::Result(
            Box::new(CanonicalType::Option(Box::new(CanonicalType::JsonValue))),
            Box::new(CanonicalType::JsonError),
        ),
        CanonicalType::Result(
            Box::new(CanonicalType::Primitive(Primitive::String)),
            Box::new(CanonicalType::JsonError),
        ),
        CanonicalType::Result(
            Box::new(CanonicalType::Primitive(Primitive::Int)),
            Box::new(CanonicalType::JsonError),
        ),
        CanonicalType::Result(
            Box::new(CanonicalType::Primitive(Primitive::Bool)),
            Box::new(CanonicalType::JsonError),
        ),
    ];
    // CanonicalType is Hash: the exact transport shapes are distinct
    // set members, and near misses are not.
    let mut set = HashSet::new();
    for shape in &shapes {
        assert!(set.insert(shape.clone()), "{shape:?} is distinct");
    }
    assert!(!set.contains(&CanonicalType::Result(
        Box::new(CanonicalType::JsonValue),
        Box::new(CanonicalType::Os(yom_types::OsEnum::FileError)),
    )));
    assert!(!set.contains(&CanonicalType::Option(Box::new(CanonicalType::JsonError))));

    let materialize: Vec<(CanonicalType, SourceSpan)> = shapes
        .iter()
        .cloned()
        .map(|canonical| (canonical, span))
        .collect();
    let checked = check_module_with_external_canonical(
        &module,
        &resolved.resolution,
        &HashMap::new(),
        &materialize,
    );
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);

    // The materialized JsonValue is the very type the annotation
    // resolves to, reached the other way round.
    let value_symbol = resolved
        .resolution
        .symbol_at(spans_of(source, "value")[0])
        .expect("value parameter symbol");
    assert_eq!(
        checked.info.symbol_type(value_symbol),
        Some(Type::JsonValue)
    );
    assert_eq!(
        checked.info.canonical_type_of(Type::JsonValue),
        Some(CanonicalType::JsonValue)
    );

    for (name, expected) in [
        ("JsonError", CanonicalType::JsonError),
        (
            "Result[JsonValue, JsonError]",
            CanonicalType::Result(
                Box::new(CanonicalType::JsonValue),
                Box::new(CanonicalType::JsonError),
            ),
        ),
        (
            "Result[Option[JsonValue], JsonError]",
            CanonicalType::Result(
                Box::new(CanonicalType::Option(Box::new(CanonicalType::JsonValue))),
                Box::new(CanonicalType::JsonError),
            ),
        ),
        (
            "Result[int, JsonError]",
            CanonicalType::Result(
                Box::new(CanonicalType::Primitive(Primitive::Int)),
                Box::new(CanonicalType::JsonError),
            ),
        ),
    ] {
        let infos: Vec<_> = checked
            .info
            .enums()
            .iter()
            .filter(|info| info.name == name)
            .collect();
        assert_eq!(infos.len(), 1, "one specialization for {name}");
        assert_eq!(
            checked.info.canonical_type_of(Type::Enum(infos[0].symbol)),
            Some(expected),
            "canonical round-trip for {name}"
        );
    }

    // Copyability of the JSON-bearing specializations: only a
    // Copy payload pair is Copy.
    let int_result = checked
        .info
        .enum_by_name("Result[int, JsonError]")
        .expect("Result[int, JsonError]");
    assert!(int_result.copyable, "int + JsonError payloads are Copy");
    let bool_result = checked
        .info
        .enum_by_name("Result[bool, JsonError]")
        .expect("Result[bool, JsonError]");
    assert!(bool_result.copyable);
    let string_result = checked
        .info
        .enum_by_name("Result[string, JsonError]")
        .expect("Result[string, JsonError]");
    assert!(!string_result.copyable, "a string payload is non-Copy");
}
