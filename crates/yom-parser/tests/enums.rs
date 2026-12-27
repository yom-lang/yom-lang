//! P3.06 parser tests: enum declarations with unit/positional-payload
//! variants and optional discriminants, `pub` enums, and the exact
//! `E1101`/`E1102` diagnostics for malformed bodies.

mod common;

use common::{codes, parse_ok, parse_source, render_module};

#[test]
fn parses_unit_payload_and_discriminant_variants() {
    let source = concat!(
        "enum Color:\n",
        "    Red\n",
        "    Green()\n",
        "    Blue\n",
        "enum Shape:\n",
        "    Circle(float)\n",
        "    Rect(float, float)\n",
        "    Empty\n",
        "enum Status:\n",
        "    Pending = 0\n",
        "    Active = 2\n",
        "    Done\n",
        "pub enum Priority:\n",
        "    Low = 10\n",
        "    High\n",
    );
    let module = parse_ok(source);
    assert_eq!(module.enums.len(), 4);

    let color = &module.enums[0];
    assert!(!color.is_pub);
    assert_eq!(color.name.name, "Color");
    assert_eq!(color.variants.len(), 3);
    assert!(color.variants.iter().all(|v| v.payload.is_empty()));
    assert!(color.variants.iter().all(|v| v.discriminant.is_none()));

    let shape = &module.enums[1];
    assert_eq!(shape.variants[0].payload.len(), 1);
    assert_eq!(shape.variants[0].payload[0].name.name, "float");
    assert_eq!(shape.variants[1].payload.len(), 2);
    assert_eq!(shape.variants[2].name.name, "Empty");

    let status = &module.enums[2];
    assert_eq!(status.variants[0].discriminant, Some(0));
    assert_eq!(status.variants[1].discriminant, Some(2));
    assert_eq!(status.variants[2].discriminant, None);

    let priority = &module.enums[3];
    assert!(priority.is_pub);
    assert_eq!(priority.variants[0].discriminant, Some(10));

    let rendered = render_module(&module);
    assert!(rendered.contains("enum Color"), "{rendered}");
    assert!(rendered.contains("pub enum Priority"), "{rendered}");
}

#[test]
fn payload_types_cover_struct_array_and_enum_types() {
    let source = concat!(
        "struct Point:\n",
        "    x: int\n",
        "enum Color:\n",
        "    Red\n",
        "enum Mixed:\n",
        "    Pt(Point)\n",
        "    Xs([int; 3])\n",
        "    Shade(Color)\n",
    );
    let module = parse_ok(source);
    let mixed = &module.enums[1];
    assert_eq!(mixed.variants[0].payload[0].name.name, "Point");
    assert!(mixed.variants[1].payload[0].array.is_some());
    assert_eq!(mixed.variants[2].payload[0].name.name, "Color");
}

#[test]
fn enum_keyword_is_reserved() {
    // `enum` is a keyword like `struct`: using it as a binding name is a
    // syntax error, not an identifier.
    let codes = codes("fn main():\n    var enum = 1\n");
    assert!(codes.contains(&"E1101".to_owned()), "{codes:?}");
}

#[test]
fn negative_discriminant_is_e1101_with_exact_message() {
    let source = "enum Status:\n    Bad = -1\n";
    let (_lexed, parsed) = parse_source(source);
    assert_eq!(parsed.diagnostics.len(), 1, "{:?}", parsed.diagnostics);
    let diagnostic = &parsed.diagnostics[0];
    assert_eq!(diagnostic.code.as_str(), "E1101");
    assert_eq!(
        diagnostic.message,
        "expected a non-negative integer discriminant, found `-1`"
    );
}

#[test]
fn non_integer_discriminant_is_e1101() {
    let source = "enum Status:\n    Bad = 1.5\n";
    let (_lexed, parsed) = parse_source(source);
    assert!(
        parsed.diagnostics.iter().any(|d| d.code.as_str() == "E1101"
            && d.message
                .starts_with("expected a non-negative integer discriminant")),
        "{:?}",
        parsed.diagnostics
    );
}

#[test]
fn missing_indented_body_is_e1102() {
    // No newline after the colon.
    let found = codes("enum Color: Red\n");
    assert!(found.contains(&"E1102".to_owned()), "{found:?}");
    // Newline but no indent.
    let found = codes("enum Color:\nRed\n");
    assert!(found.contains(&"E1102".to_owned()), "{found:?}");
}

#[test]
fn malformed_variant_item_is_e1101_expected_an_enum_variant() {
    let source = "enum Color:\n    42\n";
    let (_lexed, parsed) = parse_source(source);
    assert!(
        parsed
            .diagnostics
            .iter()
            .any(|d| d.code.as_str() == "E1101" && d.message == "expected an enum variant"),
        "{:?}",
        parsed.diagnostics
    );
}

#[test]
fn empty_enum_body_is_e1102() {
    // With no indented line the lexer never opens a body block, so an
    // empty enum body reports the missing indented block (like structs).
    let source = "enum Color:\nfn main():\n    return\n";
    let (_lexed, parsed) = parse_source(source);
    assert!(
        parsed
            .diagnostics
            .iter()
            .any(|d| d.code.as_str() == "E1102"),
        "{:?}",
        parsed.diagnostics
    );
}
