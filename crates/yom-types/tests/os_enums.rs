//! ADR-029 type-system tests: the four compiler-provided OS enums
//! (`FileError`, `EnvError`, `ProcessError`, `Termination`) with
//! exact variants/payloads, the six reserved type names,
//! true-absence shadowing for constructors and `match`, and
//! canonical materialization round-trips.

use std::collections::{HashMap, HashSet};

use yom_lexer::lex;
use yom_parser::parse;
use yom_resolve::{ResolveOutput, resolve_module};
use yom_source::{SourceFile, SourceId, SourceSpan};
use yom_types::{
    CanonicalType, Layout, OsEnum, Primitive, Type, TypeCheckResult, check_module,
    check_module_with_external_canonical,
};

fn parse_and_resolve(source: &str) -> (yom_ast::Module, ResolveOutput) {
    let file = SourceFile::new(SourceId::from_index(0), "os_enums.yom", source);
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

#[test]
fn os_enum_identities_name_and_variants_in_tag_order() {
    let copied = OsEnum::FileError;
    let reused = copied;
    assert_eq!(reused, OsEnum::FileError, "OsEnum is Copy");

    assert_eq!(
        OsEnum::ALL,
        [
            OsEnum::FileError,
            OsEnum::EnvError,
            OsEnum::ProcessError,
            OsEnum::Termination,
        ]
    );
    let mut seen = HashSet::new();
    for os in OsEnum::ALL {
        assert!(seen.insert(os), "OsEnum is Hash/Eq");
    }

    assert_eq!(OsEnum::FileError.name(), "FileError");
    assert_eq!(OsEnum::EnvError.name(), "EnvError");
    assert_eq!(OsEnum::ProcessError.name(), "ProcessError");
    assert_eq!(OsEnum::Termination.name(), "Termination");

    assert_eq!(
        OsEnum::FileError.variants(),
        [
            "InvalidPath",
            "NotFound",
            "PermissionDenied",
            "InvalidText",
            "TooLarge",
            "Io",
        ]
    );
    assert_eq!(
        OsEnum::EnvError.variants(),
        ["InvalidName", "InvalidText", "Io"]
    );
    assert_eq!(
        OsEnum::ProcessError.variants(),
        [
            "InvalidPath",
            "InvalidArgument",
            "Launch",
            "Capture",
            "Wait"
        ]
    );
    assert_eq!(OsEnum::Termination.variants(), ["Exited", "Signaled"]);
}

#[test]
fn all_four_enums_intern_once_with_exact_variants_and_layouts() {
    let checked = expect_clean(concat!(
        "fn all() -> int:\n",
        "    let file: FileError = FileError.Io\n",
        "    let env: EnvError = EnvError.InvalidName\n",
        "    let process: ProcessError = ProcessError.Wait\n",
        "    let status: Termination = Termination.Signaled(9)\n",
        "    let again: FileError = FileError.NotFound\n",
        "    return 0\n",
    ));

    for os in OsEnum::ALL {
        let infos: Vec<_> = checked
            .info
            .enums()
            .iter()
            .filter(|info| info.name == os.name())
            .collect();
        assert_eq!(infos.len(), 1, "one interned enum for {}", os.name());
        let info = infos[0];
        assert!(info.copyable, "{} is Copy", os.name());
        let names: Vec<&str> = info.variants.iter().map(|v| v.name.as_str()).collect();
        assert_eq!(names, os.variants(), "tag order for {}", os.name());
        let tags: Vec<u32> = info.variants.iter().map(|v| v.discriminant).collect();
        assert_eq!(tags, (0..os.variants().len() as u32).collect::<Vec<_>>());
        for variant in &info.variants {
            if os == OsEnum::Termination {
                assert_eq!(variant.payload.len(), 1, "{} payload", variant.name);
                assert_eq!(variant.payload[0].ty, Type::int());
                assert_eq!(variant.payload[0].offset, 8);
            } else {
                assert!(
                    variant.payload.is_empty(),
                    "{} is a unit variant",
                    variant.name
                );
            }
        }
        assert_eq!(
            checked.info.canonical_type_of(Type::Enum(info.symbol)),
            Some(CanonicalType::Os(os))
        );
        assert_eq!(CanonicalType::Os(os).display_name(), os.name());
    }

    let file = checked.info.enum_by_name("FileError").expect("FileError");
    assert_eq!(file.layout, Layout { size: 4, align: 4 });
    assert_eq!(file.payload_offset, 4);

    let termination = checked
        .info
        .enum_by_name("Termination")
        .expect("Termination");
    assert_eq!(termination.layout, Layout { size: 16, align: 8 });
    assert_eq!(termination.payload_offset, 8);
}

#[test]
fn every_unit_variant_constructs_without_imports() {
    for (os, construction) in [
        ("FileError", "FileError.InvalidPath"),
        ("FileError", "FileError.NotFound"),
        ("EnvError", "EnvError.InvalidText"),
        ("ProcessError", "ProcessError.Launch"),
    ] {
        let source = format!("fn main():\n    let error: {os} = {construction}\n    print(1)\n");
        expect_clean(&source);
    }
    expect_clean("fn main():\n    let status: Termination = Termination.Exited(7)\n    print(1)\n");
}

#[test]
fn os_enum_in_struct_field_interns_once_and_stays_copyable() {
    let checked = expect_clean(concat!(
        "struct Failure:\n",
        "    error: FileError\n",
        "    status: Termination\n",
        "fn main():\n",
        "    let failure = Failure { error: FileError.TooLarge, status: Termination.Exited(0) }\n",
        "    print(1)\n",
    ));
    for name in ["FileError", "Termination"] {
        let infos: Vec<_> = checked
            .info
            .enums()
            .iter()
            .filter(|info| info.name == name)
            .collect();
        assert_eq!(infos.len(), 1, "one interned enum for {name}");
        assert!(infos[0].copyable);
    }
}

#[test]
fn exhaustive_matches_on_all_four_enums_are_clean() {
    expect_clean(concat!(
        "fn f(take error: FileError) -> int:\n",
        "    match error:\n",
        "        case FileError.InvalidPath:\n            return 0\n",
        "        case FileError.NotFound:\n            return 1\n",
        "        case FileError.PermissionDenied:\n            return 2\n",
        "        case FileError.InvalidText:\n            return 3\n",
        "        case FileError.TooLarge:\n            return 4\n",
        "        case FileError.Io:\n            return 5\n",
    ));
    expect_clean(concat!(
        "fn f(take error: EnvError) -> int:\n",
        "    match error:\n",
        "        case EnvError.InvalidName:\n            return 0\n",
        "        case EnvError.InvalidText:\n            return 1\n",
        "        case EnvError.Io:\n            return 2\n",
    ));
    expect_clean(concat!(
        "fn f(take error: ProcessError) -> int:\n",
        "    match error:\n",
        "        case ProcessError.InvalidPath:\n            return 0\n",
        "        case ProcessError.InvalidArgument:\n            return 1\n",
        "        case ProcessError.Launch:\n            return 2\n",
        "        case ProcessError.Capture:\n            return 3\n",
        "        case ProcessError.Wait:\n            return 4\n",
    ));
}

#[test]
fn termination_match_bindings_carry_int_payloads() {
    let source = concat!(
        "fn f(take status: Termination) -> int:\n",
        "    match status:\n",
        "        case Termination.Exited(code):\n",
        "            return code + 1\n",
        "        case Termination.Signaled(signal):\n",
        "            return signal\n",
    );
    let (module, resolved) = parse_and_resolve(source);
    let checked = check_module(&module, &resolved.resolution);
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    // Occurrences of `code`: the binding, then its use in `code + 1`.
    let code_spans = spans_of(source, "code");
    assert_eq!(code_spans.len(), 2);
    let binding_symbol = resolved
        .resolution
        .symbol_at(code_spans[0])
        .expect("binding symbol");
    assert_eq!(checked.info.symbol_type(binding_symbol), Some(Type::int()));
}

#[test]
fn match_exhaustiveness_and_qualifier_errors_are_e2022() {
    expect_message(
        concat!(
            "fn f(take error: FileError) -> int:\n",
            "    match error:\n",
            "        case FileError.InvalidPath:\n            return 0\n",
            "        case FileError.NotFound:\n            return 1\n",
            "        case FileError.PermissionDenied:\n            return 2\n",
            "        case FileError.InvalidText:\n            return 3\n",
            "        case FileError.TooLarge:\n            return 4\n",
        ),
        "E2022",
        "non-exhaustive match on enum `FileError`: missing variant `Io`",
    );
    expect_message(
        concat!(
            "fn f(take status: Termination) -> int:\n",
            "    match status:\n",
            "        case Termination.Exited(code):\n",
            "            return code\n",
        ),
        "E2022",
        "non-exhaustive match on enum `Termination`: missing variant `Signaled`",
    );
    // Wrong-enum qualifier.
    expect_any_code(
        concat!(
            "fn f(take error: FileError) -> int:\n",
            "    match error:\n",
            "        case EnvError.InvalidName:\n            return 0\n",
            "        case FileError.InvalidPath:\n            return 1\n",
            "        case FileError.NotFound:\n            return 2\n",
            "        case FileError.PermissionDenied:\n            return 3\n",
            "        case FileError.InvalidText:\n            return 4\n",
            "        case FileError.TooLarge:\n            return 5\n",
            "        case FileError.Io:\n            return 6\n",
        ),
        "E2022",
    );
    // Unknown variant in pattern position.
    expect_any_code(
        concat!(
            "fn f(take error: EnvError) -> int:\n",
            "    match error:\n",
            "        case EnvError.Nope:\n            return 0\n",
            "        case EnvError.InvalidName:\n            return 1\n",
            "        case EnvError.InvalidText:\n            return 2\n",
            "        case EnvError.Io:\n            return 3\n",
        ),
        "E2022",
    );
    // Duplicate arm.
    expect_any_code(
        concat!(
            "fn f(take status: Termination) -> int:\n",
            "    match status:\n",
            "        case Termination.Exited(code):\n",
            "            return code\n",
            "        case Termination.Exited(code):\n",
            "            return code\n",
            "        case Termination.Signaled(signal):\n",
            "            return signal\n",
        ),
        "E2022",
    );
}

#[test]
fn match_binding_arity_errors_are_e2010() {
    // Payload variant matched without its binding.
    expect_any_code(
        concat!(
            "fn f(take status: Termination) -> int:\n",
            "    match status:\n",
            "        case Termination.Exited:\n",
            "            return 0\n",
            "        case Termination.Signaled(signal):\n",
            "            return signal\n",
        ),
        "E2010",
    );
    // Unit variant matched with a binding.
    expect_any_code(
        concat!(
            "fn f(take error: EnvError) -> int:\n",
            "    match error:\n",
            "        case EnvError.InvalidName(value):\n",
            "            return value\n",
            "        case EnvError.InvalidText:\n",
            "            return 1\n",
            "        case EnvError.Io:\n",
            "            return 2\n",
        ),
        "E2010",
    );
}

#[test]
fn constructor_payload_and_variant_errors_are_exact() {
    // Termination payload arity (call and bare forms).
    expect_codes_termination_exited_empty();
    expect_any_code(
        "fn main():\n    let status = Termination.Exited\n    print(1)\n",
        "E2010",
    );
    expect_any_code(
        "fn main():\n    let status = Termination.Exited(1, 2)\n    print(1)\n",
        "E2010",
    );
    // Termination payload type.
    expect_any_code(
        "fn main():\n    let status = Termination.Exited(\"x\")\n    print(1)\n",
        "E2005",
    );
    // Explicit mut/move payload wrappers are E2010, as for declared enums.
    expect_any_code(
        "fn main():\n    var code = 1\n    let status = Termination.Exited(mut code)\n    print(1)\n",
        "E2010",
    );
    // Unit variants take no call arguments.
    expect_any_code(
        "fn main():\n    let error = FileError.NotFound(1)\n    print(1)\n",
        "E2010",
    );
    // Unknown variants, bare and called.
    expect_message(
        "fn main():\n    let error = FileError.Foo\n    print(1)\n",
        "E2022",
        "enum `FileError` has no variant `Foo`",
    );
    expect_message(
        "fn main():\n    let error = EnvError.Foo(1)\n    print(1)\n",
        "E2022",
        "enum `EnvError` has no variant `Foo`",
    );
    // Wrong-type payload assignment.
    expect_any_code(
        concat!(
            "fn main():\n",
            "    var error: ProcessError = ProcessError.Launch\n",
            "    error = 1\n",
            "    print(1)\n",
        ),
        "E2005",
    );
}

fn expect_codes_termination_exited_empty() {
    let source = "fn main():\n    let status = Termination.Exited()\n    print(1)\n";
    let (codes, _) = check(source);
    assert_eq!(codes, vec!["E2010".to_owned()], "{codes:?}");
}

#[test]
fn bare_os_enum_names_are_e2010_in_value_and_call_positions() {
    expect_message(
        "fn main():\n    let error = FileError\n    print(1)\n",
        "E2010",
        "`FileError` alone is not a value; construct a variant such as `FileError.InvalidPath` (the type `FileError` needs no import)",
    );
    expect_message(
        "fn main():\n    let status = Termination\n    print(1)\n",
        "E2010",
        "`Termination` alone is not a value; construct a variant such as `Termination.Exited(0)` (the type `Termination` needs no import)",
    );
    expect_message(
        "fn main():\n    let status = Termination(0)\n    print(1)\n",
        "E2010",
        "`Termination` alone is not callable; construct a variant such as `Termination.Exited(0)`",
    );
}

#[test]
fn os_enum_types_take_no_type_arguments() {
    expect_message(
        "fn f(error: FileError[int]) -> int:\n    return 0\n",
        "E2006",
        "`FileError` does not take type arguments, found 1; write `FileError` as the type",
    );
    expect_any_code(
        "fn f(status: Termination[int, string]) -> int:\n    return 0\n",
        "E2006",
    );
}

#[test]
fn all_six_type_names_are_reserved_against_declarations() {
    for name in [
        "FileError",
        "EnvError",
        "ProcessError",
        "Termination",
        "Arguments",
        "ProcessOutput",
    ] {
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
fn sealed_owner_names_cannot_be_used_as_ordinary_types() {
    for name in ["Arguments", "ProcessOutput"] {
        let source = format!("fn f(value: {name}) -> int:\n    return 0\n");
        expect_message(
            &source,
            "E2006",
            &format!(
                "`{name}` is a reserved sealed type name and cannot be declared or used as an ordinary type"
            ),
        );
    }
}

#[test]
fn lexical_and_module_shadows_win_over_fallback_construction() {
    // A local value receiver keeps its ordinary meaning; the
    // fallback enum is never interned.
    let checked = expect_clean(concat!(
        "struct Holder:\n",
        "    NotFound: int\n",
        "fn main():\n",
        "    let FileError = Holder { NotFound: 3 }\n",
        "    print(FileError.NotFound)\n",
    ));
    assert!(checked.info.enum_by_name("FileError").is_none());

    // A module function of the same spelling keeps its ordinary meaning.
    let checked = expect_clean(concat!(
        "fn EnvError() -> int:\n",
        "    return 7\n",
        "fn main():\n",
        "    print(EnvError())\n",
    ));
    assert!(checked.info.enum_by_name("EnvError").is_none());

    // A parameter named Termination is an ordinary int receiver, not
    // the fallback enum constructor: the call is rejected as an
    // unsupported method call on `int`, never reinterpreted.
    expect_any_code(
        concat!(
            "fn f(Termination: int) -> int:\n",
            "    let status = Termination.Exited(1)\n",
            "    return 0\n",
        ),
        "E2010",
    );
}

#[test]
fn lexical_shadows_win_over_fallback_match_qualifiers() {
    // Local shadow inside the matching function: arms are not
    // Termination variants. The parameter type still denotes the
    // compiler enum (no E2006), so only E2022 arm errors appear.
    let (codes, _) = check(concat!(
        "fn f(take status: Termination) -> int:\n",
        "    let Termination = 1\n",
        "    match status:\n",
        "        case Termination.Exited(code):\n",
        "            return code\n",
        "        case Termination.Signaled(signal):\n",
        "            return signal\n",
        "fn main():\n",
        "    print(f(Termination.Exited(3)))\n",
    ));
    assert!(codes.iter().any(|code| code == "E2022"), "{codes:?}");
    assert!(!codes.iter().any(|code| code == "E2006"), "{codes:?}");

    // Module-function shadow: same pattern-position rule.
    let (codes, _) = check(concat!(
        "fn ProcessError() -> int:\n",
        "    return 1\n",
        "fn f(take error: ProcessError) -> int:\n",
        "    match error:\n",
        "        case ProcessError.InvalidPath:\n",
        "            return 0\n",
        "        case ProcessError.InvalidArgument:\n",
        "            return 1\n",
        "        case ProcessError.Launch:\n",
        "            return 2\n",
        "        case ProcessError.Capture:\n",
        "            return 3\n",
        "        case ProcessError.Wait:\n",
        "            return 4\n",
        "fn main():\n",
        "    print(f(ProcessError.Launch))\n",
    ));
    assert!(codes.iter().any(|code| code == "E2022"), "{codes:?}");
}

#[test]
fn canonical_forms_nest_in_result_and_option_and_reject_user_enums() {
    let checked = expect_clean(concat!(
        "enum Color:\n",
        "    Red\n",
        "    Green\n",
        "fn f() -> Result[string, FileError]:\n",
        "    return Result.Err(FileError.Io)\n",
        "fn g() -> Option[Termination]:\n",
        "    return Option.Some(Termination.Exited(1))\n",
        "fn h(color: Color) -> int:\n",
        "    return 0\n",
    ));

    let result_info = checked
        .info
        .enum_by_name("Result[string, FileError]")
        .expect("Result specialization");
    assert_eq!(
        checked
            .info
            .canonical_type_of(Type::Enum(result_info.symbol)),
        Some(CanonicalType::Result(
            Box::new(CanonicalType::Primitive(Primitive::String)),
            Box::new(CanonicalType::Os(OsEnum::FileError)),
        ))
    );

    let option_info = checked
        .info
        .enum_by_name("Option[Termination]")
        .expect("Option specialization");
    assert_eq!(
        checked
            .info
            .canonical_type_of(Type::Enum(option_info.symbol)),
        Some(CanonicalType::Option(Box::new(CanonicalType::Os(
            OsEnum::Termination
        ))))
    );

    let color = checked.info.enum_by_name("Color").expect("Color");
    assert_eq!(
        checked.info.canonical_type_of(Type::Enum(color.symbol)),
        None
    );
}

#[test]
fn canonical_materialization_round_trips_into_annotations() {
    // Materialize every OS enum (one nested in a Result) before
    // checking a module that never mentions EnvError/ProcessError.
    // Imported and local annotations must share the one interned
    // symbol per identity.
    let source = concat!(
        "fn f() -> Result[string, FileError]:\n",
        "    return Result.Err(FileError.TooLarge)\n",
        "fn g(status: Termination) -> int:\n",
        "    return 0\n",
        "fn main():\n",
        "    print(1)\n",
    );
    let (module, resolved) = parse_and_resolve(source);
    let span = spans_of(source, "print")[0];
    let materialize: Vec<(CanonicalType, SourceSpan)> = [
        CanonicalType::Os(OsEnum::EnvError),
        CanonicalType::Os(OsEnum::ProcessError),
        CanonicalType::Os(OsEnum::Termination),
        CanonicalType::Result(
            Box::new(CanonicalType::Primitive(Primitive::String)),
            Box::new(CanonicalType::Os(OsEnum::FileError)),
        ),
    ]
    .into_iter()
    .map(|canonical| (canonical, span))
    .collect();
    let checked = check_module_with_external_canonical(
        &module,
        &resolved.resolution,
        &HashMap::new(),
        &materialize,
    );
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);

    for os in OsEnum::ALL {
        let infos: Vec<_> = checked
            .info
            .enums()
            .iter()
            .filter(|info| info.name == os.name())
            .collect();
        assert_eq!(infos.len(), 1, "one enum for {}", os.name());
        assert_eq!(
            checked.info.canonical_type_of(Type::Enum(infos[0].symbol)),
            Some(CanonicalType::Os(os)),
            "canonical round-trip for {}",
            os.name()
        );
    }
    let result_infos: Vec<_> = checked
        .info
        .enums()
        .iter()
        .filter(|info| info.name == "Result[string, FileError]")
        .collect();
    assert_eq!(result_infos.len(), 1);
    assert_eq!(
        checked
            .info
            .canonical_type_of(Type::Enum(result_infos[0].symbol)),
        Some(CanonicalType::Result(
            Box::new(CanonicalType::Primitive(Primitive::String)),
            Box::new(CanonicalType::Os(OsEnum::FileError)),
        ))
    );
}
