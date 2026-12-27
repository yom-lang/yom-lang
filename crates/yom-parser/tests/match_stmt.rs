//! P3.07 parser tests: `match` statements with `case Enum.Variant`
//! arms, reserved `match`/`case` keywords, and the exact diagnostics
//! for malformed arms and suites (ADR-013).

mod common;

use common::{codes, parse_ok, parse_source, render_module};
use yom_ast::StmtKind;

#[test]
fn parses_match_arms_bindings_and_unit_parentheses() {
    let source = concat!(
        "enum Message:\n",
        "    Empty = 4294967295\n",
        "    Text(string) = 7\n",
        "    Pair(int, int) = 0\n",
        "fn show(take m: Message):\n",
        "    match m:\n",
        "        case Message.Pair(a, b):\n",
        "            print(a + b)\n",
        "        case Message.Text(text):\n",
        "            print(text)\n",
        "        case Message.Empty:\n",
        "            print(0)\n",
        "        case Message.Empty():\n",
        "            print(0)\n",
    );
    let module = parse_ok(source);
    let show = &module.functions[0];
    assert_eq!(show.body.statements.len(), 1);
    let StmtKind::Match { scrutinee, arms } = &show.body.statements[0].kind else {
        panic!("expected a match statement");
    };
    match &scrutinee.kind {
        yom_ast::ExprKind::Name(name) => assert_eq!(name.name, "m"),
        other => panic!("expected the scrutinee name, found {other:?}"),
    }
    assert_eq!(arms.len(), 4);
    assert_eq!(arms[0].enum_name.name, "Message");
    assert_eq!(arms[0].variant.name, "Pair");
    let pair_bindings: Vec<&str> = arms[0]
        .bindings
        .iter()
        .map(|binding| binding.name.as_str())
        .collect();
    assert_eq!(pair_bindings, ["a", "b"]);
    assert_eq!(arms[0].body.statements.len(), 1);
    assert_eq!(arms[2].bindings.len(), 0);
    // Unit parentheses are optional and equivalent at parse level.
    assert_eq!(arms[3].bindings.len(), 0);
    assert_eq!(arms[2].variant.name, arms[3].variant.name);

    let rendered = render_module(&module);
    assert!(rendered.contains("match Name(m)"), "{rendered}");
    assert!(rendered.contains("case Message.Pair(a, b)"), "{rendered}");
    assert!(rendered.contains("case Message.Empty()"), "{rendered}");
}

#[test]
fn match_and_case_keywords_are_reserved() {
    for source in [
        "fn main():\n    var match = 1\n",
        "fn main():\n    var case = 1\n",
        "fn match():\n    return\n",
    ] {
        let found = codes(source);
        assert!(
            found.contains(&"E1101".to_owned()),
            "{source:?} -> {found:?}"
        );
    }
    // `_` is an ordinary identifier: it parses as a binding name.
    let module = parse_ok(concat!(
        "fn main():\n",
        "    match c:\n",
        "        case Message.Pair(_, b):\n",
        "            print(b)\n",
    ));
    let StmtKind::Match { arms, .. } = &module.functions[0].body.statements[0].kind else {
        panic!("expected a match statement");
    };
    assert_eq!(arms[0].bindings[0].name, "_");
    assert_eq!(arms[0].bindings[1].name, "b");
}

#[test]
fn malformed_match_headers_are_e1101_or_e1102() {
    // No newline/indented arm list after the colon.
    let found = codes("fn main():\n    match c:\n    print(1)\n");
    assert!(found.contains(&"E1102".to_owned()), "{found:?}");
    // A non-`case` line where arms belong.
    let found = codes("fn main():\n    match c:\n        print(1)\n");
    assert!(
        found.contains(&"E1101".to_owned()),
        "expected a `case` arm: {found:?}"
    );
    // Missing colon after the scrutinee.
    let found = codes("fn main():\n    match c\n");
    assert!(found.contains(&"E1101".to_owned()), "{found:?}");
    // An arm with no indented suite.
    let found = codes(concat!(
        "fn main():\n",
        "    match c:\n",
        "        case Color.Red:\n",
        "        case Color.Blue:\n",
        "            print(3)\n",
    ));
    assert!(found.contains(&"E1102".to_owned()), "{found:?}");
}

#[test]
fn guards_wildcards_and_nested_patterns_are_rejected() {
    // Guards are not part of the grammar.
    let (_lexed, parsed) = parse_source(concat!(
        "fn main():\n",
        "    match c:\n",
        "        case Color.Red if ready:\n",
        "            print(1)\n",
    ));
    assert!(
        parsed
            .diagnostics
            .iter()
            .any(|d| d.code.as_str() == "E1101"),
        "{:?}",
        parsed.diagnostics
    );
    // A wildcard arm has no enum qualifier to parse.
    let (_lexed, parsed) = parse_source(concat!(
        "fn main():\n",
        "    match c:\n",
        "        case _:\n",
        "            print(1)\n",
    ));
    assert!(
        parsed
            .diagnostics
            .iter()
            .any(|d| d.code.as_str() == "E1101"),
        "{:?}",
        parsed.diagnostics
    );
    // Nested patterns are not bindings.
    let (_lexed, parsed) = parse_source(concat!(
        "fn main():\n",
        "    match c:\n",
        "        case Outer.Box(Inner.Num(n)):\n",
        "            print(n)\n",
    ));
    assert!(
        parsed
            .diagnostics
            .iter()
            .any(|d| d.code.as_str() == "E1101"),
        "{:?}",
        parsed.diagnostics
    );
    // Trailing comma in bindings, with the exact message.
    let (_lexed, parsed) = parse_source(concat!(
        "fn main():\n",
        "    match c:\n",
        "        case Message.Pair(a, b,):\n",
        "            print(a)\n",
    ));
    assert!(
        parsed.diagnostics.iter().any(|d| d.code.as_str() == "E1101"
            && d.message == "trailing comma in match arm bindings is not allowed"),
        "{:?}",
        parsed.diagnostics
    );
}

#[test]
fn match_is_a_statement_not_an_expression() {
    // `match` cannot be an initializer expression.
    let found = codes(concat!(
        "fn main():\n",
        "    let x = match c:\n",
        "        case Color.Red:\n",
        "            print(1)\n",
    ));
    assert!(found.contains(&"E1104".to_owned()), "{found:?}");
    // A stray `case` outside a match is a syntax error.
    let (_lexed, parsed) = parse_source("fn main():\n    case Color.Red:\n        print(1)\n");
    assert!(
        parsed.diagnostics.iter().any(|d| d.code.as_str() == "E1101"
            && d.message == "`case` arms are only allowed directly inside a `match` statement"),
        "{:?}",
        parsed.diagnostics
    );
}

#[test]
fn deeply_nested_matches_hit_the_block_limit_once() {
    // Each nested match contributes an arm-list level and an arm
    // suite level to the shared 128-level block bound.
    let mut source = String::from("enum Color:\n    Red\nfn main():\n    var c = Color.Red\n");
    let depth = 200usize;
    for level in 0..depth {
        let pad = " ".repeat(4 + level * 8);
        source.push_str(&format!("{pad}match c:\n"));
        source.push_str(&format!("{pad}    case Color.Red:\n"));
    }
    source.push_str(&format!("{}print(1)\n", " ".repeat(4 + depth * 8)));
    let found = codes(&source);
    assert!(
        found.iter().filter(|code| *code == "E1108").count() == 1,
        "expected exactly one E1108, got {found:?}"
    );
}
