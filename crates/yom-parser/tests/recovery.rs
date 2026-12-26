//! Parser error-recovery tests: malformed input must terminate with useful
//! diagnostics and recover subsequent declarations.

mod common;

use common::{codes, parse_source};
use yom_diagnostics::DiagnosticCode;

#[test]
fn empty_and_eof_only_streams_terminate() {
    let parsed = yom_parser::parse(&[]);
    assert!(parsed.module.is_empty());

    let parsed = yom_parser::parse(&[yom_lexer::Token {
        kind: yom_lexer::TokenKind::Eof,
        span: yom_source::SourceSpan::new(
            yom_source::SourceId::from_index(0),
            yom_source::Span::empty(0),
        ),
    }]);
    assert!(parsed.module.is_empty());
    assert!(parsed.diagnostics.is_empty());
}

#[test]
fn non_eof_terminated_token_slices_terminate() {
    let span = yom_source::SourceSpan::new(
        yom_source::SourceId::from_index(0),
        yom_source::Span::new(0, 1).expect("valid span"),
    );
    for token in [
        yom_lexer::Token {
            kind: yom_lexer::TokenKind::Newline,
            span,
        },
        yom_lexer::Token {
            kind: yom_lexer::TokenKind::Keyword(yom_lexer::Keyword::Fn),
            span,
        },
        yom_lexer::Token {
            kind: yom_lexer::TokenKind::Identifier("stray".to_owned()),
            span,
        },
    ] {
        let parsed = yom_parser::parse(std::slice::from_ref(&token));
        assert!(
            parsed.module.span.end() <= span.end() + 1,
            "token {:?}",
            token.kind
        );
    }
}

#[test]
fn recovers_after_malformed_function_and_parses_later_function() {
    let source = concat!(
        "fn broken(a: , b: int):\n",
        "    let x =\n",
        "fn good() -> int:\n",
        "    return 42\n",
    );
    let (_, parsed) = parse_source(source);
    assert!(!parsed.diagnostics.is_empty());
    assert_eq!(parsed.module.functions.len(), 2);
    let good = &parsed.module.functions[1];
    assert_eq!(good.name.name, "good");
    assert_eq!(good.body.statements.len(), 1);
}

#[test]
fn recovers_at_statement_boundaries_inside_blocks() {
    let source = concat!(
        "fn main():\n",
        "    let x = 1 +\n",
        "    let y = 2\n",
        "    @@@\n",
        "    assert y == 2\n",
    );
    let (_, parsed) = parse_source(source);
    let codes: Vec<String> = parsed
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str().to_owned())
        .collect();
    assert!(codes.contains(&DiagnosticCode::EXPECTED_EXPRESSION.as_str().to_owned()));
    assert!(parsed.module.functions[0].body.statements.len() >= 2);
}

#[test]
fn recovers_from_extra_declarations_inside_block() {
    let source = concat!(
        "fn main():\n",
        "    fn nested():\n",
        "        return\n",
        "    let ok = 1\n",
        "fn after():\n",
        "    return\n",
    );
    let (_, parsed) = parse_source(source);
    assert!(!parsed.diagnostics.is_empty());
    assert_eq!(parsed.module.functions.len(), 2);
    assert_eq!(parsed.module.functions[1].name.name, "after");
}

#[test]
fn stray_closing_delimiters_and_junk_do_not_hang() {
    let inputs = [
        ")\n",
        "]\n",
        ") ) ] }\n",
        "let\n",
        "fn\n",
        "fn f(\n",
        "fn f()\n",
        "fn f():\n",
        "test\n",
        "test \"x\"\n",
        "import\n",
        "if\n",
        "while\n",
        "return return return\n",
        "let x = (((((\n",
        "let x = (((((1)\n",
        ")))))\n",
        "fn f(a: int, b: int, c: int:\n    return\n",
        "fn f() -> :\n    return\n",
        "else:\n    let x = 1\n",
        "break\n",
    ];
    for input in inputs {
        let (_, parsed) = parse_source(input);
        assert!(
            parsed.module.span.end() <= input.len() + 1,
            "input {input:?}"
        );
    }
}

#[test]
fn deeply_nested_expressions_terminate() {
    for depth in [64usize, 100, 127] {
        let source = format!(
            "fn main():\n    let x = {}1{}\n",
            "(".repeat(depth),
            ")".repeat(depth)
        );
        let (lexed, parsed) = parse_source(&source);
        assert!(lexed.diagnostics.is_empty(), "depth {depth}");
        assert!(
            parsed.diagnostics.is_empty(),
            "depth {depth}: {:?}",
            parsed.diagnostics
        );
        assert_eq!(parsed.module.functions[0].body.statements.len(), 1);
    }
}

#[test]
fn nesting_beyond_the_limit_reports_e1108_without_hanging() {
    for depth in [128usize, 300, 1000, 5000, 20000] {
        let source = format!(
            "fn main():\n    let x = {}1{}\n",
            "(".repeat(depth),
            ")".repeat(depth)
        );
        let (lexed, parsed) = parse_source(&source);
        assert!(
            lexed.diagnostics.is_empty(),
            "depth {depth}: {:?}",
            lexed.diagnostics
        );
        assert_eq!(
            parsed.diagnostics.len(),
            1,
            "depth {depth} should report one linear E1108 without cascade: {:?}",
            parsed.diagnostics
        );
        assert_eq!(
            parsed.diagnostics[0].code,
            DiagnosticCode::NESTING_TOO_DEEP,
            "depth {depth}"
        );
        assert!(
            parsed.diagnostics[0].message.contains("expression nesting"),
            "depth {depth}: {}",
            parsed.diagnostics[0].message
        );
    }

    for (label, source, expected_message) in [
        (
            "unary",
            format!("fn main():\n    let x = {}true\n", "not ".repeat(300)),
            "expression nesting",
        ),
        (
            "binary",
            format!("fn main():\n    let x = {}1\n", "1 + ".repeat(300)),
            "expression node count",
        ),
        (
            "block",
            format!(
                "fn main():\n{}    let x = 1\n",
                (0..300)
                    .map(|level| format!("{}if true:\n", "    ".repeat(level + 1)))
                    .collect::<String>()
            ),
            "block nesting",
        ),
    ] {
        let (_, parsed) = parse_source(&source);
        assert_eq!(
            parsed.diagnostics.len(),
            1,
            "{label} nesting should report one E1108: {:?}",
            parsed.diagnostics
        );
        assert_eq!(
            parsed.diagnostics[0].code,
            DiagnosticCode::NESTING_TOO_DEEP,
            "{label}"
        );
        assert!(
            parsed.diagnostics[0].message.contains(expected_message),
            "{label}: {}",
            parsed.diagnostics[0].message
        );
    }

    let after_limit = format!(
        "fn main():\n    let x = {}1{}\n    let y =\n",
        "(".repeat(300),
        ")".repeat(300)
    );
    let (_, parsed) = parse_source(&after_limit);
    let codes: Vec<String> = parsed
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str().to_owned())
        .collect();
    assert_eq!(
        codes,
        vec![
            DiagnosticCode::NESTING_TOO_DEEP.as_str().to_owned(),
            DiagnosticCode::EXPECTED_EXPRESSION.as_str().to_owned(),
        ],
        "diagnostics after nesting recovery should not be suppressed"
    );
}

#[test]
fn assignment_target_and_rhs_each_start_a_fresh_expression_budget() {
    // `-1` plus 63 additions is exactly 128 expression nodes (the limit):
    // the unary and literal count 2, each `+ 1` adds a literal and a binary
    // node. The assignment that follows parsed its target through the
    // leftover count before, so both the target and the right-hand side
    // must start with a budget of their own.
    let at_limit = format!("-1{}", " + 1".repeat(63));
    let source = format!("fn main():\n    var x = {at_limit}\n    x = 2\n    print(x)\n");
    let (lexed, parsed) = parse_source(&source);
    assert!(
        lexed.diagnostics.is_empty(),
        "at-limit: {:?}",
        lexed.diagnostics
    );
    assert!(
        parsed.diagnostics.is_empty(),
        "128-node initializer followed by an assignment must parse cleanly: {:?}",
        parsed.diagnostics
    );
    assert_eq!(parsed.module.functions[0].body.statements.len(), 3);

    // The same shape with one more addition exceeds the node budget on
    // either side of an assignment, with a single node-count E1108.
    let over_limit = format!("-1{}", " + 1".repeat(64));
    for (label, source) in [
        (
            "rhs",
            format!("fn main():\n    var x = 0\n    x = {over_limit}\n"),
        ),
        (
            "target",
            format!("fn main():\n    var xs: [int; 1] = [0]\n    xs[{over_limit}] = 2\n"),
        ),
    ] {
        let (lexed, parsed) = parse_source(&source);
        assert!(
            lexed.diagnostics.is_empty(),
            "{label}: {:?}",
            lexed.diagnostics
        );
        assert_eq!(
            parsed.diagnostics.len(),
            1,
            "{label} over the node budget: {:?}",
            parsed.diagnostics
        );
        assert_eq!(
            parsed.diagnostics[0].code,
            DiagnosticCode::NESTING_TOO_DEEP,
            "{label}"
        );
        assert!(
            parsed.diagnostics[0]
                .message
                .contains("expression node count"),
            "{label}: {}",
            parsed.diagnostics[0].message
        );
    }

    // The fresh target budget does not bypass the nesting safeguard: a
    // deeply grouped index expression in a target is still rejected.
    let deep_target = format!(
        "fn main():\n    var xs: [int; 1] = [0]\n    xs[{}1{}] = 2\n",
        "(".repeat(300),
        ")".repeat(300)
    );
    let (_, parsed) = parse_source(&deep_target);
    assert!(
        parsed.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == DiagnosticCode::NESTING_TOO_DEEP
                && diagnostic.message.contains("expression nesting")
        }),
        "deep target nesting should report E1108: {:?}",
        parsed.diagnostics
    );
}

fn nested_block_source(depth: usize, mixed: bool) -> String {
    let mut source = String::from("fn main():\n");
    for level in 0..depth {
        let keyword = if mixed && level % 2 == 1 {
            "if true"
        } else {
            "while true"
        };
        source.push_str(&" ".repeat((level + 1) * 4));
        source.push_str(keyword);
        source.push_str(":\n");
    }
    source.push_str(&" ".repeat((depth + 1) * 4));
    source.push_str("break\n");
    source
}

fn nested_else_source(depth: usize) -> String {
    let mut source = String::from("fn main():\n");
    for level in 0..depth {
        let indent = " ".repeat((level + 1) * 4);
        source.push_str(&indent);
        source.push_str("if true:\n");
        source.push_str(&indent);
        source.push_str("    let x = 1\n");
        source.push_str(&indent);
        source.push_str("else:\n");
    }
    source.push_str(&" ".repeat((depth + 1) * 4));
    source.push_str("break\n");
    source
}

fn nested_array_type(depth: usize) -> String {
    let mut ty = String::from("int");
    for _ in 0..depth {
        ty = format!("[{ty}; 1]");
    }
    ty
}

#[test]
fn nested_while_blocks_share_the_block_depth_limit() {
    for depth in [100usize, 128] {
        let (lexed, parsed) = parse_source(&nested_block_source(depth, false));
        assert!(lexed.diagnostics.is_empty(), "depth {depth}");
        assert!(
            parsed.diagnostics.is_empty(),
            "depth {depth}: {:?}",
            parsed.diagnostics
        );
    }
    for depth in [129usize, 150] {
        let (lexed, parsed) = parse_source(&nested_block_source(depth, false));
        assert!(lexed.diagnostics.is_empty(), "depth {depth}");
        assert_eq!(
            parsed.diagnostics.len(),
            1,
            "depth {depth} should report one E1108 without cascade: {:?}",
            parsed.diagnostics
        );
        assert_eq!(
            parsed.diagnostics[0].code,
            DiagnosticCode::NESTING_TOO_DEEP,
            "depth {depth}"
        );
        assert!(
            parsed.diagnostics[0].message.contains("block nesting"),
            "depth {depth}: {}",
            parsed.diagnostics[0].message
        );
    }
}

#[test]
fn mixed_if_and_while_blocks_share_the_block_depth_limit() {
    let (_, parsed) = parse_source(&nested_block_source(128, true));
    assert!(
        parsed.diagnostics.is_empty(),
        "128 mixed blocks: {:?}",
        parsed.diagnostics
    );

    let (_, parsed) = parse_source(&nested_block_source(150, true));
    assert_eq!(
        parsed.diagnostics.len(),
        1,
        "150 mixed blocks should report one shared-limit E1108: {:?}",
        parsed.diagnostics
    );
    assert_eq!(parsed.diagnostics[0].code, DiagnosticCode::NESTING_TOO_DEEP);
    assert!(
        parsed.diagnostics[0].message.contains("block nesting"),
        "{}",
        parsed.diagnostics[0].message
    );
}

#[test]
fn nested_else_blocks_share_the_block_depth_limit() {
    let (_, parsed) = parse_source(&nested_else_source(128));
    assert!(
        parsed.diagnostics.is_empty(),
        "128 nested else blocks: {:?}",
        parsed.diagnostics
    );

    let (_, parsed) = parse_source(&nested_else_source(129));
    assert_eq!(
        parsed.diagnostics.len(),
        1,
        "129 nested else blocks should report one E1108: {:?}",
        parsed.diagnostics
    );
    assert_eq!(parsed.diagnostics[0].code, DiagnosticCode::NESTING_TOO_DEEP);
    assert!(
        parsed.diagnostics[0].message.contains("block nesting"),
        "{}",
        parsed.diagnostics[0].message
    );
}

#[test]
fn nested_loop_invariants_still_parse() {
    let source = concat!(
        "fn main():\n",
        "    var i = 0\n",
        "    while i < 1:\n",
        "        invariant i >= 0\n",
        "        while true:\n",
        "            invariant true\n",
        "            break\n",
        "        i += 1\n",
    );
    let (_, parsed) = parse_source(source);
    assert!(
        parsed.diagnostics.is_empty(),
        "loop invariants: {:?}",
        parsed.diagnostics
    );
    let outer = &parsed.module.functions[0].body.statements[1];
    let yom_ast::StmtKind::While {
        invariants: outer_invariants,
        body: outer_body,
        ..
    } = &outer.kind
    else {
        panic!("outer statement should be a while loop");
    };
    assert_eq!(outer_invariants.len(), 1);
    let inner = &outer_body.statements[0];
    let yom_ast::StmtKind::While {
        invariants: inner_invariants,
        ..
    } = &inner.kind
    else {
        panic!("inner statement should be a while loop");
    };
    assert_eq!(inner_invariants.len(), 1);
}

#[test]
fn nested_array_types_are_bounded_at_128_levels() {
    let depth = 128usize;
    let source = format!("fn main():\n    var xs: {}\n", nested_array_type(depth));
    let (lexed, parsed) = parse_source(&source);
    assert!(lexed.diagnostics.is_empty(), "depth {depth}");
    assert!(
        parsed.diagnostics.is_empty(),
        "depth {depth}: {:?}",
        parsed.diagnostics
    );
    assert_eq!(parsed.module.functions[0].body.statements.len(), 1);
    for depth in [129usize, 150, 1000] {
        let source = format!(
            "fn main():\n    var xs: {}\n    let y = 1\n",
            nested_array_type(depth)
        );
        let (lexed, parsed) = parse_source(&source);
        assert!(lexed.diagnostics.is_empty(), "depth {depth}");
        assert_eq!(
            parsed.diagnostics.len(),
            1,
            "depth {depth} should report one E1108 without cascade: {:?}",
            parsed.diagnostics
        );
        assert_eq!(
            parsed.diagnostics[0].code,
            DiagnosticCode::NESTING_TOO_DEEP,
            "depth {depth}"
        );
        assert!(
            parsed.diagnostics[0].message.contains("array type nesting"),
            "depth {depth}: {}",
            parsed.diagnostics[0].message
        );
        // Recovery is bounded to the rejected type: the following
        // statement on the next line is still parsed.
        assert_eq!(
            parsed.module.functions[0].body.statements.len(),
            2,
            "depth {depth}: statement after the rejected type"
        );
    }
}

#[test]
fn array_type_limit_suppression_does_not_hide_later_field_errors() {
    // Cascade suppression is scoped to the over-deep type: the following
    // field's missing `:` is still reported.
    let source = format!(
        "struct S:\n    x: {}\n    y int\nfn main():\n    return\n",
        nested_array_type(150)
    );
    assert_eq!(
        codes(&source),
        vec![
            DiagnosticCode::NESTING_TOO_DEEP.as_str().to_owned(),
            DiagnosticCode::SYNTAX_ERROR.as_str().to_owned(),
        ]
    );
}

#[test]
fn repeated_junk_tokens_advance_and_terminate() {
    let source = "@ ".repeat(500);
    // Lexer rejects @, parser gets a mostly empty token stream; both must
    // terminate without panicking.
    let (lexed, parsed) = parse_source(&source);
    assert!(!lexed.diagnostics.is_empty());
    assert!(parsed.diagnostics.is_empty());
    assert_eq!(parsed.module.span.end(), source.len());
}

#[test]
fn invalid_fixture_diagnostics_are_deterministic() {
    let sources = [
        "fn main():\n    let x = a < b < c\n",
        "fn main():\n    let x = 1 +\n",
        "fn main():\n    let y = x = 1\n",
        "fn main():\nlet x = 1\n",
    ];
    for source in sources {
        let first = codes(source);
        let second = codes(source);
        assert_eq!(first, second);
        assert!(!first.is_empty());
    }
}
