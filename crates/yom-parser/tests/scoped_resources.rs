//! P3.12 parser tests: scoped resource blocks (ADR-023).
//!
//! `with name = initializer:` is recognised contextually at
//! statement start before an identifier only; everywhere else
//! `with` stays an ordinary identifier. The suite is one ordinary
//! block level toward the shared 128-level bound. Malformed
//! headers report the established codes (`E1101` for a missing
//! `=` or `:`, `E1104` for a missing initializer, `E1102` for a
//! missing suite, `E1108` past the depth bound) with bounded
//! recovery: the suite still parses when one is present.

mod common;

use common::{codes, parse_ok, render_module};
use yom_ast::{ExprKind, StmtKind};

#[test]
fn parses_with_literal_call_and_name_initializers() {
    let module = parse_ok(concat!(
        "fn main():\n",
        "    with ticket = Ticket { id: 7 }:\n",
        "        print(ticket.id)\n",
        "    with made = make_ticket():\n",
        "        print(made.id)\n",
        "    with copy = ticket:\n",
        "        print(copy.id)\n",
    ));
    let main = &module.functions[0];
    assert_eq!(main.body.statements.len(), 3);

    let StmtKind::With { name, value, body } = &main.body.statements[0].kind else {
        panic!("expected a with statement");
    };
    assert_eq!(name.name, "ticket");
    assert!(matches!(value.kind, ExprKind::StructLit { .. }));
    assert_eq!(body.statements.len(), 1);

    let StmtKind::With { name, value, .. } = &main.body.statements[1].kind else {
        panic!("expected a with statement");
    };
    assert_eq!(name.name, "made");
    assert!(matches!(value.kind, ExprKind::Call { .. }));

    let StmtKind::With { name, value, .. } = &main.body.statements[2].kind else {
        panic!("expected a with statement");
    };
    assert_eq!(name.name, "copy");
    match &value.kind {
        ExprKind::Name(source) => assert_eq!(source.name, "ticket"),
        other => panic!("expected the source name, found {other:?}"),
    }

    let rendered = render_module(&module);
    assert!(
        rendered.contains("with ticket = Struct(Ticket, {id: Int(7)})"),
        "{rendered}"
    );
    assert!(
        rendered.contains("with made = Call(Name(make_ticket), [])"),
        "{rendered}"
    );
    assert!(rendered.contains("with copy = Name(ticket)"), "{rendered}");
}

#[test]
fn parses_nested_with_suites() {
    let module = parse_ok(concat!(
        "fn main():\n",
        "    with outer = make():\n",
        "        with inner = make():\n",
        "            print(inner.id)\n",
        "        print(outer.id)\n",
    ));
    let main = &module.functions[0];
    let StmtKind::With { body, .. } = &main.body.statements[0].kind else {
        panic!("expected a with statement");
    };
    assert_eq!(body.statements.len(), 2);
    let StmtKind::With { name, body, .. } = &body.statements[0].kind else {
        panic!("expected a nested with statement");
    };
    assert_eq!(name.name, "inner");
    assert_eq!(body.statements.len(), 1);
    let rendered = render_module(&module);
    assert!(rendered.contains("with outer ="), "{rendered}");
    assert!(rendered.contains("with inner ="), "{rendered}");
}

#[test]
fn with_remains_an_ordinary_identifier_elsewhere() {
    // A function literally named `with`.
    let module = parse_ok(concat!(
        "fn with() -> int:\n",
        "    return 11\n",
        "\n",
        "fn main():\n",
        "    var with = 1\n",
        "    with = 2\n",
        "    print(with + 1)\n",
        "    let value = with()\n",
    ));
    assert_eq!(module.functions[0].name.name, "with");
    assert_eq!(module.functions[1].name.name, "main");

    // A bare `with` expression statement and a field assignment
    // through a variable named `with` are not `with` blocks.
    let module = parse_ok(concat!(
        "fn main():\n",
        "    var with = make()\n",
        "    with\n",
        "    with.id = 3\n",
    ));
    let main = &module.functions[0];
    assert!(matches!(main.body.statements[1].kind, StmtKind::Expr(_)));
    assert!(matches!(
        main.body.statements[2].kind,
        StmtKind::Assign { .. }
    ));
}

#[test]
fn malformed_with_headers_report_the_established_codes() {
    // Missing `=`: recovery still parses the initializer and suite.
    let found = codes(concat!(
        "fn main():\n",
        "    with ticket Ticket { id: 7 }:\n",
        "        print(ticket.id)\n",
    ));
    assert_eq!(found, vec!["E1101".to_owned()], "{found:?}");

    // Missing `:` after the initializer.
    let found = codes(concat!(
        "fn main():\n",
        "    with ticket = Ticket { id: 7 }\n",
        "        print(ticket.id)\n",
    ));
    assert_eq!(found, vec!["E1101".to_owned()], "{found:?}");

    // Missing initializer expression before the colon.
    let found = codes(concat!(
        "fn main():\n",
        "    with ticket =:\n",
        "        print(ticket.id)\n",
    ));
    assert_eq!(found, vec!["E1104".to_owned()], "{found:?}");

    // Missing initializer expression at the end of the line.
    let found = codes(concat!(
        "fn main():\n",
        "    with ticket =\n",
        "        print(ticket.id)\n",
    ));
    assert!(found.contains(&"E1104".to_owned()), "{found:?}");

    // Missing indented suite after the colon.
    let found = codes(concat!(
        "fn main():\n",
        "    with ticket = make():\n",
        "    print(1)\n",
    ));
    assert!(found.contains(&"E1102".to_owned()), "{found:?}");

    // An annotation form is not part of the grammar.
    let found = codes(concat!(
        "fn main():\n",
        "    with ticket: Ticket = make():\n",
        "        print(ticket.id)\n",
    ));
    assert!(found.contains(&"E1101".to_owned()), "{found:?}");
}

#[test]
fn malformed_with_header_recovers_the_suite_and_following_statements() {
    let module = parse_ok_recovery(concat!(
        "fn main():\n",
        "    with ticket Ticket { id: 7 }\n",
        "        print(ticket.id)\n",
        "    print(9)\n",
    ));
    let main = &module.functions[0];
    // The malformed header still produced one `with` statement
    // whose suite kept its statement, and the following statement
    // in the enclosing block parsed normally.
    assert_eq!(main.body.statements.len(), 2);
    let StmtKind::With { body, .. } = &main.body.statements[0].kind else {
        panic!("expected the recovered with statement");
    };
    assert_eq!(body.statements.len(), 1);
}

fn parse_ok_recovery(source: &str) -> yom_ast::Module {
    // Recovery helper: parsing may report the header diagnostic,
    // but the recovered tree is the subject under test.
    let (_lexed, parsed) = common::parse_source(source);
    assert!(
        parsed
            .diagnostics
            .iter()
            .all(|diagnostic| diagnostic.code.as_str() == "E1101"),
        "{:?}",
        parsed.diagnostics
    );
    parsed.module
}

fn nested_with_source(depth: usize) -> String {
    let mut source = String::from("fn main():\n");
    for level in 0..depth {
        let pad = " ".repeat(4 + level * 4);
        source.push_str(&format!("{pad}with t{level} = make():\n"));
    }
    source.push_str(&format!("{}print(1)\n", " ".repeat(4 + depth * 4)));
    source
}

#[test]
fn with_suites_share_the_128_block_level_bound() {
    // The function body adds no level; each `with` suite adds one,
    // so 128 nested suites parse cleanly and the 129th reports
    // `E1108` exactly once with bounded recovery to EOF.
    let accepted = nested_with_source(128);
    assert!(codes(&accepted).is_empty(), "{:?}", codes(&accepted));
    let parse_ok_module = parse_ok(&accepted);
    assert_eq!(parse_ok_module.functions.len(), 1);

    let rejected = nested_with_source(129);
    let found = codes(&rejected);
    assert!(
        found.iter().filter(|code| *code == "E1108").count() == 1,
        "expected exactly one E1108, got {found:?}"
    );
}
