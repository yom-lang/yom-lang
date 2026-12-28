//! P3.06 type-system tests: enum discriminants, payload layout,
//! copyability, cycles and construction diagnostics (ADR-012).

use yom_diagnostics::DiagnosticCode;
use yom_lexer::lex;
use yom_parser::parse;
use yom_resolve::resolve_module;
use yom_source::{SourceFile, SourceId};
use yom_types::{Layout, Type, check_module};

fn check(source: &str) -> (Vec<String>, yom_types::TypeCheckResult) {
    let file = SourceFile::new(SourceId::from_index(0), "enums.yom", source);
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

fn expect_message(source: &str, code: &str, message: &str) {
    let (_, checked) = check(source);
    assert!(
        checked
            .diagnostics
            .iter()
            .any(|d| d.code.as_str() == code && d.message == message),
        "expected {code} `{message}` in {:?}",
        checked.diagnostics
    );
}

#[test]
fn unit_enum_layout_and_implicit_discriminants() {
    let checked = expect_clean(concat!(
        "enum Color:\n",
        "    Red\n",
        "    Green\n",
        "    Blue\n",
        "enum Status:\n",
        "    Pending = 0\n",
        "    Active = 2\n",
        "    Done\n",
    ));
    let color = checked.info.enum_by_name("Color").expect("Color info");
    assert_eq!(color.layout, Layout { size: 4, align: 4 });
    assert_eq!(color.payload_offset, 4);
    assert!(color.copyable);
    let discriminants: Vec<u32> = color
        .variants
        .iter()
        .map(|variant| variant.discriminant)
        .collect();
    assert_eq!(discriminants, vec![0, 1, 2]);

    let status = checked.info.enum_by_name("Status").expect("Status info");
    let discriminants: Vec<u32> = status
        .variants
        .iter()
        .map(|variant| variant.discriminant)
        .collect();
    assert_eq!(discriminants, vec![0, 2, 3]);
}

#[test]
fn payload_layouts_match_adr_012_examples() {
    let checked = expect_clean(concat!(
        "enum Shape:\n",
        "    Circle(float)\n",
        "    Rect(float, float)\n",
        "    Empty\n",
        "enum Label:\n",
        "    Text(string)\n",
        "    Blank\n",
        "enum Small:\n",
        "    Tiny(u8)\n",
        "    Wide(u8, f64)\n",
    ));
    let shape = checked.info.enum_by_name("Shape").expect("Shape info");
    assert_eq!(shape.payload_offset, 8);
    assert_eq!(shape.layout, Layout { size: 24, align: 8 });
    assert!(shape.copyable);
    assert_eq!(shape.variants[0].payload[0].offset, 8);
    assert_eq!(shape.variants[1].payload[0].offset, 8);
    assert_eq!(shape.variants[1].payload[1].offset, 16);

    let label = checked.info.enum_by_name("Label").expect("Label info");
    assert_eq!(label.payload_offset, 8);
    assert_eq!(label.layout, Layout { size: 16, align: 8 });
    assert!(!label.copyable, "string payload is not Copy");
    assert_eq!(
        checked.info.is_copy_type(Type::Enum(label.symbol)),
        label.copyable
    );

    let small = checked.info.enum_by_name("Small").expect("Small info");
    assert_eq!(
        small.payload_offset, 8,
        "f64 field forces 8-byte payload alignment"
    );
    assert_eq!(small.variants[1].payload[0].offset, 8);
    assert_eq!(small.variants[1].payload[1].offset, 16);
    assert_eq!(small.layout, Layout { size: 24, align: 8 });
}

#[test]
fn tiny_payload_stays_after_the_tag() {
    let checked = expect_clean("enum Tiny:\n    One(u8)\n    None\n");
    let tiny = checked.info.enum_by_name("Tiny").expect("Tiny info");
    assert_eq!(tiny.payload_offset, 4);
    assert_eq!(tiny.variants[0].payload[0].offset, 4);
    assert_eq!(tiny.layout, Layout { size: 8, align: 4 });
}

#[test]
fn duplicate_variant_is_e2022_with_exact_message() {
    expect_message(
        "enum Color:\n    Red\n    Red\n",
        "E2022",
        "duplicate variant `Red` in enum `Color`",
    );
}

#[test]
fn duplicate_discriminant_is_e2022_with_exact_message() {
    expect_message(
        "enum Status:\n    Ok = 1\n    Err = 1\n",
        "E2022",
        "duplicate discriminant 1 in enum `Status`: variant `Err` repeats `Ok`",
    );
    // Implicit discriminant colliding with a later explicit value.
    expect_message(
        "enum Status:\n    First = 1\n    Second\n    Third = 1\n",
        "E2022",
        "duplicate discriminant 1 in enum `Status`: variant `Third` repeats `First`",
    );
}

#[test]
fn out_of_range_and_implicit_overflow_discriminants_are_e2022() {
    expect_message(
        "enum Status:\n    Ok = 4294967296\n",
        "E2022",
        "discriminant 4294967296 of variant `Ok` is out of range for the enum discriminant type (0..=4294967295)",
    );
    expect_message(
        "enum Big:\n    Max = 4294967295\n    Blocked\n",
        "E2022",
        "implicit discriminant of variant `Blocked` overflows the enum discriminant type (0..=4294967295)",
    );
    // The boundary itself is in range.
    expect_clean("enum Big:\n    Max = 4294967295\n");
}

#[test]
fn unknown_and_void_payload_types_are_e2006() {
    expect_codes("enum E:\n    V(Missing)\n", &["E2006"]);
    expect_codes("enum E:\n    V(void)\n", &["E2006"]);
}

#[test]
fn recursive_cycles_are_e2022() {
    let (codes, _) = check("enum Node:\n    Leaf\n    Branch(Node)\n");
    assert!(codes.contains(&"E2022".to_owned()), "{codes:?}");
    let (codes, _) = check(concat!(
        "struct S:\n",
        "    e: E\n",
        "enum E:\n",
        "    V(S)\n",
    ));
    assert!(codes.contains(&"E2022".to_owned()), "{codes:?}");
    assert!(codes.contains(&"E2017".to_owned()), "{codes:?}");
}

#[test]
fn enum_array_elements_remain_e2006() {
    let (codes, _) = check(concat!(
        "enum Color:\n",
        "    Red\n",
        "    Green\n",
        "fn main():\n",
        "    var xs: [Color; 2] = [Color.Red, Color.Green]\n",
    ));
    assert!(
        !codes.is_empty() && codes.iter().all(|code| code == "E2006"),
        "annotated case: {codes:?}"
    );
    expect_codes(
        concat!(
            "enum Color:\n",
            "    Red\n",
            "    Green\n",
            "fn main():\n",
            "    let xs = [Color.Red, Color.Green]\n",
        ),
        &["E2006"],
    );
}

#[test]
fn construction_diagnostics_are_exact() {
    let prelude = concat!(
        "enum Color:\n",
        "    Red\n",
        "    Green\n",
        "    Blue\n",
        "enum Shape:\n",
        "    Circle(float)\n",
        "    Rect(float, float)\n",
        "    Empty\n",
    );
    // Unknown variant.
    expect_message(
        &format!("{prelude}fn main():\n    var c = Color.Purple\n"),
        "E2022",
        "enum `Color` has no variant `Purple`",
    );
    // Arity.
    expect_codes(
        &format!("{prelude}fn main():\n    var s = Shape.Circle()\n"),
        &["E2010"],
    );
    expect_codes(
        &format!("{prelude}fn main():\n    var c = Color.Red(1)\n"),
        &["E2010"],
    );
    expect_codes(
        &format!("{prelude}fn main():\n    var s = Shape.Circle\n"),
        &["E2010"],
    );
    // Payload type mismatch.
    expect_codes(
        &format!("{prelude}fn main():\n    var s = Shape.Circle(true)\n"),
        &["E2005"],
    );
    // Enum name as a value or a call.
    expect_codes(
        &format!("{prelude}fn main():\n    var c = Color\n"),
        &["E2010"],
    );
    expect_codes(
        &format!("{prelude}fn main():\n    var c = Color()\n"),
        &["E2010"],
    );
    // Printing and equality stay unsupported.
    expect_codes(
        &[
            prelude,
            "fn main():\n",
            "    var c = Color.Red\n",
            "    print(c)\n",
        ]
        .concat(),
        &["E2010"],
    );
    expect_codes(
        &[
            prelude,
            "fn main():\n",
            "    var c = Color.Red\n",
            "    var same = c == Color.Red\n",
        ]
        .concat(),
        &["E2007"],
    );
    // Member access on an enum value stays unsupported.
    expect_codes(
        &[
            prelude,
            "fn main():\n",
            "    var c = Color.Red\n",
            "    var x = c.Red\n",
        ]
        .concat(),
        &["E2007"],
    );
    // Wrong assignment type.
    expect_codes(
        &[
            prelude,
            "fn main():\n",
            "    var c = Color.Red\n",
            "    c = 1\n",
        ]
        .concat(),
        &["E2005"],
    );
}

#[test]
fn duplicate_enum_declaration_is_e2003_in_resolution() {
    let source = "enum Color:\n    Red\nenum Color:\n    Blue\n";
    let file = SourceFile::new(SourceId::from_index(0), "dup.yom", source);
    let lexed = lex(&file);
    let parsed = parse(&lexed.tokens);
    let resolved = resolve_module(&parsed.module);
    assert!(
        resolved
            .diagnostics
            .iter()
            .any(|d| d.code == DiagnosticCode::DUPLICATE_NAME),
        "{:?}",
        resolved.diagnostics
    );
    // Enum vs struct with the same name conflicts the same way.
    let source = "struct Thing:\n    x: int\nenum Thing:\n    A\n";
    let file = SourceFile::new(SourceId::from_index(0), "dup2.yom", source);
    let lexed = lex(&file);
    let parsed = parse(&lexed.tokens);
    let resolved = resolve_module(&parsed.module);
    assert!(
        resolved
            .diagnostics
            .iter()
            .any(|d| d.code == DiagnosticCode::DUPLICATE_NAME),
        "{:?}",
        resolved.diagnostics
    );
}

#[test]
fn enum_payload_mode_wrappers_are_e2010() {
    let prelude = concat!(
        "enum Shape:\n",
        "    Circle(float)\n",
        "enum Label:\n",
        "    Text(string)\n",
        "    Blank\n",
    );
    for (label, body) in [
        (
            "mut-float",
            "    var x = 1.5\n    var s = Shape.Circle(mut x)\n",
        ),
        (
            "move-expr-float",
            "    var x = 1.5\n    var s = Shape.Circle(move x + 1.0)\n",
        ),
        (
            "mut-string",
            "    var s = \"hi\"\n    var l = Label.Text(mut s)\n",
        ),
        (
            "move-string",
            "    var s = \"hi\"\n    var l = Label.Text(move s)\n",
        ),
    ] {
        let source = format!("{prelude}fn main():\n{body}");
        let (codes, _) = check(&source);
        assert_eq!(codes, vec!["E2010".to_owned()], "{label}: {codes:?}");
    }
}

#[test]
fn enum_repeat_rejects_e2006_before_copy_check() {
    let prelude = concat!(
        "enum Color:\n",
        "    Red\n",
        "enum Label:\n",
        "    Text(string)\n",
        "    Blank\n",
    );
    // Non-Copy enum repeat: only the deferred-element `E2006`, no `E2016`.
    let (codes, _) = check(&format!(
        "{prelude}fn main():\n    let xs = [Label.Blank; 2]\n"
    ));
    assert_eq!(codes, vec!["E2006".to_owned()], "repeat: {codes:?}");
    // Annotated form: every diagnostic is `E2006`, none is `E2016`.
    let (codes, _) = check(&format!(
        "{prelude}fn main():\n    var xs: [Label; 2] = [Label.Blank; 2]\n"
    ));
    assert!(
        !codes.is_empty() && codes.iter().all(|code| code == "E2006"),
        "annotated repeat: {codes:?}"
    );
    // Non-Copy enum literal elements: `E2006`.
    let (codes, _) = check(&format!(
        "{prelude}fn main():\n    let xs = [Label.Text(\"a\"), Label.Text(\"b\")]\n"
    ));
    assert_eq!(codes, vec!["E2006".to_owned()], "literal: {codes:?}");
    // Copy enum repeat stays the deferred `E2006` as well.
    let (codes, _) = check(&format!(
        "{prelude}fn main():\n    let xs = [Color.Red; 2]\n"
    ));
    assert_eq!(codes, vec!["E2006".to_owned()], "copy repeat: {codes:?}");
}

#[test]
fn struct_holding_enum_layout_and_copyability() {
    let checked = expect_clean(concat!(
        "enum Label:\n",
        "    Text(string)\n",
        "    Blank\n",
        "struct Tagged:\n",
        "    label: Label\n",
        "    n: int\n",
        "fn main():\n",
        "    var t = Tagged { label: Label.Text(\"x\"), n: 1 }\n",
    ));
    let tagged = checked.info.struct_by_name("Tagged").expect("Tagged info");
    assert!(
        !tagged.copyable,
        "non-Copy enum field makes the struct non-Copy"
    );
    let label = checked.info.enum_by_name("Label").expect("Label info");
    assert_eq!(
        checked.info.layout_of(Type::Enum(label.symbol)),
        Some(label.layout)
    );
}
