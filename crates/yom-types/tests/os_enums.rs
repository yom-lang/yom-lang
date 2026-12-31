//! ADR-029 type-system tests: the four compiler-provided OS enums
//! (`FileError`, `EnvError`, `ProcessError`, `Termination`) with
//! exact variants/payloads, the seven reserved type names,
//! true-absence shadowing for constructors and `match`, and
//! canonical materialization round-trips.

use std::collections::{HashMap, HashSet};

use yom_lexer::lex;
use yom_parser::parse;
use yom_resolve::{ResolveOutput, resolve_module};
use yom_source::{SourceFile, SourceId, SourceSpan};
use yom_types::{
    CanonicalType, HANDLE_LAYOUT, Layout, OsEnum, OwnershipCategory, Primitive, Type,
    TypeCheckResult, check_module, check_module_with_external_canonical, slot_layout,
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

/// Like [`check`], but tolerates resolution diagnostics. Used only
/// for bare sealed-owner construction syntax, where resolution
/// deliberately leaves the name undefined (it is not a fallback
/// constructor) while the checker itself must still reject the use
/// with its sealed-owner diagnostic when run standalone.
fn check_ignoring_resolution(source: &str) -> (Vec<String>, TypeCheckResult) {
    let file = SourceFile::new(SourceId::from_index(0), "os_enums.yom", source);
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
fn all_seven_type_names_are_reserved_against_declarations() {
    for name in [
        "FileError",
        "EnvError",
        "ProcessError",
        "Termination",
        "Arguments",
        "ProcessOutput",
        "Child",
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
fn sealed_owner_identities_layout_and_ownership() {
    assert_ne!(Type::Arguments, Type::ProcessOutput);
    assert_eq!(Type::Arguments.name(), "Arguments");
    assert_eq!(Type::ProcessOutput.name(), "ProcessOutput");
    // Neither sealed owner is a primitive (ADR-029), and neither can
    // be printed as one.
    assert_eq!(Type::Arguments.as_primitive(), None);
    assert_eq!(Type::ProcessOutput.as_primitive(), None);
    assert!(!Type::Arguments.is_printable());
    assert!(!Type::ProcessOutput.is_printable());
    // Both have pointer-sized handle layout and owned (non-Copy)
    // ownership, exactly like the string/buffer handles.
    assert_eq!(Type::Arguments.layout(), Some(HANDLE_LAYOUT));
    assert_eq!(Type::ProcessOutput.layout(), Some(HANDLE_LAYOUT));
    assert_eq!(slot_layout(Type::Arguments), Ok(HANDLE_LAYOUT));
    assert_eq!(slot_layout(Type::ProcessOutput), Ok(HANDLE_LAYOUT));
    assert_eq!(
        Type::Arguments.ownership_category(),
        OwnershipCategory::Owned
    );
    assert_eq!(
        Type::ProcessOutput.ownership_category(),
        OwnershipCategory::Owned
    );
    assert_eq!(CanonicalType::Arguments.display_name(), "Arguments");
    assert_eq!(CanonicalType::ProcessOutput.display_name(), "ProcessOutput");
}

#[test]
fn sealed_owner_annotations_transport_read_mut_take_and_clone() {
    let checked = expect_clean(concat!(
        "fn read_args(args: Arguments) -> int:\n",
        "    return 0\n",
        "fn touch(mut args: Arguments):\n",
        "    read_args(args)\n",
        "fn forward_mut(mut args: Arguments):\n",
        "    touch(mut args)\n",
        "fn consume(take output: ProcessOutput) -> ProcessOutput:\n",
        "    return output\n",
        "fn forward_take(take args: Arguments) -> Arguments:\n",
        "    return args\n",
        "fn clone_args(args: Arguments) -> Arguments:\n",
        "    return clone(args)\n",
        "fn clone_output(output: ProcessOutput) -> ProcessOutput:\n",
        "    return clone(output)\n",
        "fn make_args() -> Result[Arguments, EnvError]:\n",
        "    return Result.Err(EnvError.Io)\n",
        "fn make_output() -> Result[ProcessOutput, ProcessError]:\n",
        "    return Result.Err(ProcessError.Launch)\n",
        "fn main():\n",
        "    print(1)\n",
    ));
    assert!(!checked.info.is_copy_type(Type::Arguments));
    assert!(!checked.info.is_copy_type(Type::ProcessOutput));
    assert_eq!(
        checked.info.ownership_of(Type::Arguments),
        OwnershipCategory::Owned
    );
    assert_eq!(
        checked.info.ownership_of(Type::ProcessOutput),
        OwnershipCategory::Owned
    );
}

#[test]
fn sealed_owner_canonical_forms_nest_in_result_and_option() {
    let checked = expect_clean(concat!(
        "fn make_args() -> Result[Arguments, EnvError]:\n",
        "    return Result.Err(EnvError.Io)\n",
        "fn make_output() -> Result[ProcessOutput, ProcessError]:\n",
        "    return Result.Err(ProcessError.Launch)\n",
        "fn maybe_output() -> Option[ProcessOutput]:\n",
        "    return Option.None\n",
        "fn main():\n",
        "    print(1)\n",
    ));

    assert_eq!(
        checked.info.canonical_type_of(Type::Arguments),
        Some(CanonicalType::Arguments)
    );
    assert_eq!(
        checked.info.canonical_type_of(Type::ProcessOutput),
        Some(CanonicalType::ProcessOutput)
    );

    let args_result = checked
        .info
        .enum_by_name("Result[Arguments, EnvError]")
        .expect("Result[Arguments, EnvError] specialization");
    assert_eq!(
        checked
            .info
            .canonical_type_of(Type::Enum(args_result.symbol)),
        Some(CanonicalType::Result(
            Box::new(CanonicalType::Arguments),
            Box::new(CanonicalType::Os(OsEnum::EnvError)),
        ))
    );
    assert!(!args_result.copyable, "a sealed payload is never Copy");
    assert_eq!(args_result.layout, Layout { size: 16, align: 8 });
    assert_eq!(
        CanonicalType::Result(
            Box::new(CanonicalType::Arguments),
            Box::new(CanonicalType::Os(OsEnum::EnvError)),
        )
        .display_name(),
        "Result[Arguments, EnvError]"
    );

    let output_result = checked
        .info
        .enum_by_name("Result[ProcessOutput, ProcessError]")
        .expect("Result[ProcessOutput, ProcessError] specialization");
    assert_eq!(
        checked
            .info
            .canonical_type_of(Type::Enum(output_result.symbol)),
        Some(CanonicalType::Result(
            Box::new(CanonicalType::ProcessOutput),
            Box::new(CanonicalType::Os(OsEnum::ProcessError)),
        ))
    );
    assert!(!output_result.copyable);

    let option = checked
        .info
        .enum_by_name("Option[ProcessOutput]")
        .expect("Option[ProcessOutput] specialization");
    assert_eq!(
        checked.info.canonical_type_of(Type::Enum(option.symbol)),
        Some(CanonicalType::Option(Box::new(
            CanonicalType::ProcessOutput
        )))
    );
    assert!(!option.copyable);
    assert_eq!(option.layout, Layout { size: 16, align: 8 });
}

#[test]
fn sealed_owner_materialization_round_trips_into_annotations() {
    let source = concat!(
        "fn keep_args(args: Arguments) -> Arguments:\n",
        "    return clone(args)\n",
        "fn keep_output(take output: ProcessOutput) -> ProcessOutput:\n",
        "    return output\n",
        "fn main():\n",
        "    print(1)\n",
    );
    let (module, resolved) = parse_and_resolve(source);
    let span = spans_of(source, "print")[0];
    let materialize: Vec<(CanonicalType, SourceSpan)> = [
        CanonicalType::Arguments,
        CanonicalType::ProcessOutput,
        CanonicalType::Result(
            Box::new(CanonicalType::Arguments),
            Box::new(CanonicalType::Os(OsEnum::EnvError)),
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

    // The materialized sealed types are the very types the local
    // annotations resolve to, reached the other way round through
    // the recorded parameter symbols.
    let args_symbol = resolved
        .resolution
        .symbol_at(spans_of(source, "args")[0])
        .expect("args parameter symbol");
    assert_eq!(checked.info.symbol_type(args_symbol), Some(Type::Arguments));
    let output_symbol = resolved
        .resolution
        .symbol_at(spans_of(source, "output")[0])
        .expect("output parameter symbol");
    assert_eq!(
        checked.info.symbol_type(output_symbol),
        Some(Type::ProcessOutput)
    );
    assert_eq!(
        checked.info.canonical_type_of(Type::Arguments),
        Some(CanonicalType::Arguments)
    );

    let result_info = checked
        .info
        .enum_by_name("Result[Arguments, EnvError]")
        .expect("materialized Result specialization");
    assert_eq!(
        checked
            .info
            .canonical_type_of(Type::Enum(result_info.symbol)),
        Some(CanonicalType::Result(
            Box::new(CanonicalType::Arguments),
            Box::new(CanonicalType::Os(OsEnum::EnvError)),
        ))
    );
}

#[test]
fn sealed_owners_in_aggregates_have_handle_layout_and_are_not_copy() {
    let checked = expect_clean(concat!(
        "struct Holder:\n",
        "    args: Arguments\n",
        "    output: ProcessOutput\n",
        "    n: int\n",
        "fn keep(holder: Holder) -> int:\n",
        "    return 0\n",
        "fn main():\n",
        "    print(1)\n",
    ));
    let holder = checked.info.struct_by_name("Holder").expect("Holder");
    assert!(!holder.copyable, "a struct with sealed fields is non-Copy");
    assert_eq!(holder.layout, Layout { size: 24, align: 8 });
    let field_types: Vec<Type> = holder.fields.iter().map(|f| f.ty).collect();
    assert_eq!(
        field_types,
        [Type::Arguments, Type::ProcessOutput, Type::int()]
    );
    let offsets: Vec<usize> = holder.fields.iter().map(|f| f.offset).collect();
    assert_eq!(offsets, [0, 8, 16], "sealed fields are handle slots");
    assert!(!checked.info.is_copy_type(Type::Struct(holder.symbol)));

    let checked = expect_clean(concat!(
        "enum Stored:\n",
        "    Value(Arguments)\n",
        "    Empty\n",
        "fn keep(take stored: Stored) -> int:\n",
        "    return 0\n",
        "fn main():\n",
        "    print(1)\n",
    ));
    let stored = checked.info.enum_by_name("Stored").expect("Stored");
    assert!(
        !stored.copyable,
        "an enum carrying a sealed owner is non-Copy"
    );
    assert_eq!(stored.layout, Layout { size: 16, align: 8 });
    assert_eq!(stored.payload_offset, 8);
    assert_eq!(stored.variants[0].payload[0].ty, Type::Arguments);
    assert_eq!(stored.variants[0].payload[0].offset, 8);
}

#[test]
fn sealed_owner_wrong_owner_and_wrong_mode_calls_are_rejected() {
    // Wrong owner: an `Arguments` is not a `ProcessOutput`, ever.
    expect_any_code(
        concat!(
            "fn f(args: Arguments) -> ProcessOutput:\n",
            "    return args\n",
        ),
        "E2005",
    );
    expect_any_code(
        concat!(
            "fn f(output: ProcessOutput) -> Arguments:\n",
            "    return output\n",
        ),
        "E2005",
    );
    expect_any_code(
        concat!(
            "fn keep_args(args: Arguments) -> int:\n",
            "    return 0\n",
            "fn f(output: ProcessOutput) -> int:\n",
            "    return keep_args(output)\n",
        ),
        "E2005",
    );
    // A plain read cannot feed a `take` parameter.
    expect_any_code(
        concat!(
            "fn consume(take output: ProcessOutput) -> int:\n",
            "    return 0\n",
            "fn f(output: ProcessOutput) -> int:\n",
            "    return consume(output)\n",
        ),
        "E2010",
    );
    // A `move` cannot feed an ordinary read parameter.
    expect_any_code(
        concat!(
            "fn read_args(args: Arguments) -> int:\n",
            "    return 0\n",
            "fn f(take args: Arguments) -> int:\n",
            "    return read_args(move args)\n",
        ),
        "E2010",
    );
}

#[test]
fn sealed_owners_cannot_be_forged_from_integers_or_buffers() {
    expect_message(
        "fn main():\n    let args: Arguments = 1\n    print(1)\n",
        "E2005",
        "expected `Arguments`, found `int`",
    );
    expect_message(
        "fn main():\n    let output: ProcessOutput = buffer_new()\n    print(1)\n",
        "E2005",
        "expected `ProcessOutput`, found `buffer`",
    );
    expect_any_code(
        "fn main():\n    let args: Arguments = \"text\"\n    print(1)\n",
        "E2005",
    );
}

#[test]
fn sealed_owner_bare_names_calls_and_members_are_not_constructors() {
    for source in [
        "fn main():\n    let args = Arguments\n    print(1)\n",
        "fn main():\n    let args = Arguments(1)\n    print(1)\n",
        "fn main():\n    let output = ProcessOutput.new\n    print(1)\n",
        "fn main():\n    let output = ProcessOutput.new(1)\n    print(1)\n",
    ] {
        let (codes, _) = check_ignoring_resolution(source);
        assert!(
            codes.iter().any(|code| code == "E2010"),
            "expected E2010 in {codes:?} for {source:?}"
        );
    }
    let (_, checked) =
        check_ignoring_resolution("fn main():\n    let args = Arguments(1)\n    print(1)\n");
    assert!(
        checked
            .diagnostics
            .iter()
            .any(|d| d.code.as_str() == "E2010" && d.message.contains("cannot be constructed")),
        "expected a sealed-construction diagnostic in {:?}",
        checked.diagnostics
    );
}

#[test]
fn sealed_owner_type_arguments_and_array_elements_are_rejected() {
    expect_message(
        "fn f(args: Arguments[int]) -> int:\n    return 0\n",
        "E2006",
        "`Arguments` does not take type arguments, found 1; write `Arguments` as the type",
    );
    expect_any_code(
        "fn f(output: ProcessOutput[string]) -> int:\n    return 0\n",
        "E2006",
    );
    // Neither sealed owner is an array element, by annotation,
    // literal, or repeat.
    expect_any_code(
        "fn f(values: [Arguments; 2]) -> int:\n    return 0\n",
        "E2006",
    );
    expect_any_code(
        concat!(
            "fn f(args: Arguments) -> int:\n",
            "    let values = [args, args]\n",
            "    return 0\n",
        ),
        "E2006",
    );
    expect_any_code(
        concat!(
            "fn f(output: ProcessOutput) -> int:\n",
            "    let values = [output; 2]\n",
            "    return 0\n",
        ),
        "E2006",
    );
}

#[test]
fn sealed_owner_members_methods_print_and_equality_are_rejected() {
    // Member access on a sealed *value* (true-absence member
    // construction is covered by the constructor test above).
    expect_any_code(
        concat!(
            "fn f(args: Arguments) -> int:\n",
            "    let value = args.len\n",
            "    return 0\n",
        ),
        "E2007",
    );
    expect_any_code(
        concat!(
            "fn f(output: ProcessOutput) -> int:\n",
            "    let value = output.text()\n",
            "    return 0\n",
        ),
        "E2010",
    );
    expect_any_code(
        concat!("fn f(args: Arguments):\n", "    print(args)\n",),
        "E2010",
    );
    expect_any_code(
        concat!(
            "fn f(args: Arguments) -> bool:\n",
            "    return args == args\n",
        ),
        "E2007",
    );
}

#[test]
fn lexical_shadow_named_arguments_keeps_its_ordinary_meaning() {
    // A parameter merely spelled `Arguments` is an ordinary value:
    // it is never reinterpreted as the sealed type or a
    // construction attempt.
    expect_clean(concat!(
        "fn f(Arguments: int) -> int:\n",
        "    return Arguments\n",
        "fn main():\n",
        "    print(1)\n",
    ));
    expect_any_code(
        concat!(
            "fn f(Arguments: int) -> int:\n",
            "    let value = Arguments.len\n",
            "    return 0\n",
        ),
        "E2007",
    );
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
fn canonical_identity_recursive_local_and_external() {
    use CanonicalType::{Option as Optional, Primitive as Scalar, Result as Pair};

    let option = |item| Optional(Box::new(item));
    let result = |ok, err| Pair(Box::new(ok), Box::new(err));
    let int = Scalar(Primitive::Int);
    let string = Scalar(Primitive::String);
    let buffer = Scalar(Primitive::Buffer);
    let nested_buffer = result(option(buffer), int.clone());
    let unit = result(Scalar(Primitive::Void), int.clone());
    let forward = result(string.clone(), int.clone());
    let reverse = result(int, string);
    let cases = [
        ("Result[Option[buffer], int]", nested_buffer),
        ("Result[void, int]", unit),
        ("Option[Result[string, int]]", option(forward.clone())),
        ("Result[int, string]", reverse),
        ("Result[string, int]", forward),
    ];
    let common = concat!(
        "enum Color:\n    Red\n",
        "fn local(value: Option[Color]) -> int:\n    return 0\n",
    );
    let probes = concat!(
        "fn probe(a: Result[Option[buffer], int], b: Result[void, int], ",
        "c: Option[Result[string, int]], d: Result[int, string], ",
        "e: Result[string, int]) -> int:\n    return 0\n",
    );
    let local = expect_clean(&format!("{common}{probes}"));

    // The second module has no local annotations for the positive cases.
    // Its declared enum also shifts every pre-materialized metadata index.
    let (module, resolved) = parse_and_resolve(common);
    let span = spans_of(common, "local")[0];
    let materialize: Vec<_> = cases.iter().map(|(_, key)| (key.clone(), span)).collect();
    let checked = check_module_with_external_canonical(
        &module,
        &resolved.resolution,
        &HashMap::new(),
        &materialize,
    );
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    for info in [local.info, checked.info] {
        let mut keys = HashSet::new();
        for (name, expected) in &cases {
            let symbol = info.enum_by_name(name).unwrap().symbol;
            let key = info.canonical_type_of(Type::Enum(symbol)).unwrap();
            assert_eq!(&key, expected, "{name}");
            assert!(keys.insert(key), "duplicate identity for {name}");
        }
        let user = info.enum_by_name("Option[Color]").unwrap();
        assert_eq!(info.canonical_type_of(Type::Enum(user.symbol)), None);
    }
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

#[test]
fn child_identity_layout_and_ownership() {
    // ADR-031: `Child` is its own sealed owner identity, distinct
    // from every other sealed handle, never a primitive, never
    // printable, pointer-sized and owned (never Copy).
    assert_ne!(Type::Child, Type::Arguments);
    assert_ne!(Type::Child, Type::ProcessOutput);
    assert_ne!(Type::Child, Type::JsonValue);
    assert_eq!(Type::Child.name(), "Child");
    assert_eq!(Type::Child.as_primitive(), None);
    assert!(!Type::Child.is_printable());
    assert_eq!(Type::Child.layout(), Some(HANDLE_LAYOUT));
    assert_eq!(slot_layout(Type::Child), Ok(HANDLE_LAYOUT));
    assert_eq!(Type::Child.ownership_category(), OwnershipCategory::Owned);
    assert_eq!(CanonicalType::Child.display_name(), "Child");
}

#[test]
fn child_annotations_transport_read_mut_and_take() {
    // Moves (including through `take`), plain reads and `mut`
    // borrows transport a `Child`; only cloning is refused.
    let checked = expect_clean(concat!(
        "fn read_child(child: Child) -> int:\n",
        "    return 0\n",
        "fn touch(mut child: Child):\n",
        "    read_child(child)\n",
        "fn forward_mut(mut child: Child):\n",
        "    touch(mut child)\n",
        "fn consume(take child: Child) -> Child:\n",
        "    return child\n",
        "fn make_none() -> Option[Child]:\n",
        "    return Option.None\n",
        "fn make_err() -> Result[Child, ProcessError]:\n",
        "    return Result.Err(ProcessError.Launch)\n",
        "fn main():\n",
        "    print(1)\n",
    ));
    assert!(!checked.info.is_copy_type(Type::Child));
    assert_eq!(
        checked.info.ownership_of(Type::Child),
        OwnershipCategory::Owned
    );
    assert_eq!(
        checked.info.canonical_type_of(Type::Child),
        Some(CanonicalType::Child)
    );
    let option = checked
        .info
        .enum_by_name("Option[Child]")
        .expect("Option[Child] specialization");
    assert!(!option.copyable, "Option[Child] is non-Copy");
    assert_eq!(
        checked.info.canonical_type_of(Type::Enum(option.symbol)),
        Some(CanonicalType::Option(Box::new(CanonicalType::Child)))
    );
    let result = checked
        .info
        .enum_by_name("Result[Child, ProcessError]")
        .expect("Result[Child, ProcessError] specialization");
    assert!(!result.copyable);
    assert_eq!(
        checked.info.canonical_type_of(Type::Enum(result.symbol)),
        Some(CanonicalType::Result(
            Box::new(CanonicalType::Child),
            Box::new(CanonicalType::Os(OsEnum::ProcessError)),
        ))
    );
}

#[test]
fn child_clone_is_rejected_directly_and_transitively() {
    // Direct: a `Child` itself is never cloneable (ADR-031),
    // unlike `Arguments`/`ProcessOutput`/`JsonValue`.
    expect_message(
        concat!(
            "fn f(child: Child) -> Child:\n",
            "    return clone(child)\n",
        ),
        "E2005",
        "cannot clone a value of type `Child`",
    );
    // Inside a struct field.
    expect_message(
        concat!(
            "struct Holder:\n",
            "    child: Child\n",
            "fn f(holder: Holder) -> Holder:\n",
            "    return clone(holder)\n",
        ),
        "E2005",
        "cannot clone",
    );
    // Nested one aggregate deeper.
    expect_any_code(
        concat!(
            "struct Inner:\n",
            "    child: Child\n",
            "struct Outer:\n",
            "    inner: Inner\n",
            "fn f(outer: Outer) -> Outer:\n",
            "    return clone(outer)\n",
        ),
        "E2005",
    );
    // Inside an enum payload.
    expect_message(
        concat!(
            "enum Stored:\n",
            "    Value(Child)\n",
            "    Empty\n",
            "fn f(stored: Stored) -> Stored:\n",
            "    return clone(stored)\n",
        ),
        "E2005",
        "cannot clone a value of type `Stored`",
    );
    // Inside the interned specializations.
    expect_any_code(
        concat!(
            "fn f(child: Option[Child]) -> Option[Child]:\n",
            "    return clone(child)\n",
        ),
        "E2005",
    );
    expect_any_code(
        concat!(
            "fn f(child: Result[Child, ProcessError]) -> Result[Child, ProcessError]:\n",
            "    return clone(child)\n",
        ),
        "E2005",
    );
    // Positive control: the other sealed owners still clone.
    expect_clean(concat!(
        "fn clone_args(args: Arguments) -> Arguments:\n",
        "    return clone(args)\n",
        "fn clone_output(output: ProcessOutput) -> ProcessOutput:\n",
        "    return clone(output)\n",
        "fn main():\n",
        "    print(1)\n",
    ));
}

#[test]
fn child_in_aggregates_has_handle_layout_and_is_never_array_element() {
    let checked = expect_clean(concat!(
        "struct Holder:\n",
        "    child: Child\n",
        "    n: int\n",
        "fn keep(holder: Holder) -> int:\n",
        "    return 0\n",
        "fn main():\n",
        "    print(1)\n",
    ));
    let holder = checked.info.struct_by_name("Holder").expect("Holder");
    assert!(!holder.copyable, "a struct with a Child field is non-Copy");
    assert_eq!(holder.layout, Layout { size: 16, align: 8 });
    let field_types: Vec<Type> = holder.fields.iter().map(|f| f.ty).collect();
    assert_eq!(field_types, [Type::Child, Type::int()]);
    let offsets: Vec<usize> = holder.fields.iter().map(|f| f.offset).collect();
    assert_eq!(offsets, [0, 8], "Child is a handle slot");
    assert!(!checked.info.is_copy_type(Type::Struct(holder.symbol)));

    let checked = expect_clean(concat!(
        "enum Stored:\n",
        "    Value(Child)\n",
        "    Empty\n",
        "fn keep(take stored: Stored) -> int:\n",
        "    return 0\n",
        "fn main():\n",
        "    print(1)\n",
    ));
    let stored = checked.info.enum_by_name("Stored").expect("Stored");
    assert!(!stored.copyable, "an enum carrying Child is non-Copy");
    assert_eq!(stored.layout, Layout { size: 16, align: 8 });
    assert_eq!(stored.payload_offset, 8);
    assert_eq!(stored.variants[0].payload[0].ty, Type::Child);
    assert_eq!(stored.variants[0].payload[0].offset, 8);

    // Direct arrays are rejected by annotation, literal and repeat,
    // and `Child` takes no type arguments, like the other owners.
    expect_any_code("fn f(values: [Child; 2]) -> int:\n    return 0\n", "E2006");
    expect_any_code(
        concat!(
            "fn f(child: Child) -> int:\n",
            "    let values = [child, child]\n",
            "    return 0\n",
        ),
        "E2006",
    );
    expect_any_code(
        concat!(
            "fn f(child: Child) -> int:\n",
            "    let values = [child; 2]\n",
            "    return 0\n",
        ),
        "E2006",
    );
    expect_message(
        "fn f(child: Child[int]) -> int:\n    return 0\n",
        "E2006",
        "`Child` does not take type arguments, found 1; write `Child` as the type",
    );
}

#[test]
fn child_cannot_be_forged_substituted_printed_or_constructed() {
    expect_message(
        "fn main():\n    let child: Child = 1\n    print(1)\n",
        "E2005",
        "expected `Child`, found `int`",
    );
    expect_message(
        "fn main():\n    let child: Child = buffer_new()\n    print(1)\n",
        "E2005",
        "expected `Child`, found `buffer`",
    );
    expect_any_code(
        concat!(
            "fn f(output: ProcessOutput) -> Child:\n",
            "    return output\n",
        ),
        "E2005",
    );
    expect_any_code(
        concat!("fn f(child: Child):\n", "    print(child)\n",),
        "E2010",
    );
    // Bare-name construction syntax is rejected like the other
    // sealed owners (resolution leaves the name undefined; the
    // checker reports the sealed-construction diagnostic).
    let (_, checked) =
        check_ignoring_resolution("fn main():\n    let child = Child(1)\n    print(1)\n");
    assert!(
        checked
            .diagnostics
            .iter()
            .any(|d| d.code.as_str() == "E2010" && d.message.contains("cannot be constructed")),
        "expected a sealed-construction diagnostic in {:?}",
        checked.diagnostics
    );
}
