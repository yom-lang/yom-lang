//! P3.11 parser tests: contextual `resource` declarations (ADR-021).
//!
//! `resource` is an ordinary identifier everywhere except the
//! top-level declaration head `resource Name:` (and `pub resource
//! Name:`), so existing identifiers named `resource` keep working.

mod common;

use common::{codes, parse_ok};
use yom_ast::ReceiverMode;

#[test]
fn parses_resource_declaration_reusing_struct_syntax() {
    let module = parse_ok(concat!(
        "resource Ticket:\n",
        "    id: int\n",
        "    label: string = \"ticket\"\n",
        "\n",
        "    fn close(mut self):\n",
        "        print(self.id)\n",
        "\n",
        "pub resource Handle:\n",
        "    token: int\n",
        "\n",
        "    fn close(mut self):\n",
        "        print(self.token)\n",
    ));
    assert_eq!(module.structs.len(), 2);
    let ticket = &module.structs[0];
    assert!(ticket.is_resource);
    assert!(!ticket.is_pub);
    assert_eq!(ticket.name.name, "Ticket");
    assert_eq!(ticket.fields.len(), 2);
    assert!(ticket.fields[1].default.is_some());
    assert_eq!(ticket.methods.len(), 1);
    assert_eq!(ticket.methods[0].name.name, "close");
    assert_eq!(
        ticket.methods[0].receiver.map(|receiver| receiver.mode),
        Some(ReceiverMode::Mut)
    );
    let handle = &module.structs[1];
    assert!(handle.is_resource);
    assert!(handle.is_pub);
    assert_eq!(handle.name.name, "Handle");
}

#[test]
fn parses_zero_field_resource() {
    let module = parse_ok(concat!(
        "resource Empty:\n",
        "    fn close(mut self):\n",
        "        print(1)\n",
        "\n",
        "fn main():\n",
        "    let e = Empty {}\n",
    ));
    assert_eq!(module.structs.len(), 1);
    assert!(module.structs[0].is_resource);
    assert!(module.structs[0].fields.is_empty());
}

#[test]
fn resource_remains_an_ordinary_identifier_elsewhere() {
    // A struct literally named `resource`.
    let module = parse_ok(concat!(
        "struct resource:\n",
        "    value: int\n",
        "\n",
        "fn main():\n",
        "    let r = resource { value: 6 }\n",
    ));
    assert_eq!(module.structs.len(), 1);
    assert!(!module.structs[0].is_resource);
    assert_eq!(module.structs[0].name.name, "resource");

    // A function and a local named `resource`.
    let module = parse_ok(concat!(
        "fn resource() -> int:\n",
        "    return 11\n",
        "\n",
        "fn main():\n",
        "    let copy = resource()\n",
        "    let resource = copy + 1\n",
        "    print(resource)\n",
    ));
    assert!(module.structs.is_empty());
    assert_eq!(module.functions.len(), 2);
    assert_eq!(module.functions[0].name.name, "resource");
}

#[test]
fn malformed_resource_head_is_a_syntax_error_not_a_declaration() {
    // `resource` with no following type name is not a declaration.
    assert_eq!(codes("resource:\n    id: int\n"), vec!["E1101".to_owned()]);
}
