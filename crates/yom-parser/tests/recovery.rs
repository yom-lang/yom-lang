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
    for depth in [128usize, 300, 1000, 5000] {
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
        assert!(
            parsed
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == DiagnosticCode::NESTING_TOO_DEEP),
            "depth {depth} should report E1108"
        );
        assert!(
            parsed
                .diagnostics
                .iter()
                .all(|diagnostic| diagnostic.code.as_str().starts_with("E11")),
            "depth {depth}: {:?}",
            parsed.diagnostics
        );
    }

    for (label, source) in [
        (
            "unary",
            format!("fn main():\n    let x = {}true\n", "not ".repeat(300)),
        ),
        (
            "binary",
            format!("fn main():\n    let x = {}1\n", "1 + ".repeat(300)),
        ),
        (
            "block",
            format!(
                "fn main():\n{}    let x = 1\n",
                (0..300)
                    .map(|level| format!("{}if true:\n", "    ".repeat(level + 1)))
                    .collect::<String>()
            ),
        ),
    ] {
        let (_, parsed) = parse_source(&source);
        assert!(
            parsed
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == DiagnosticCode::NESTING_TOO_DEEP),
            "{label} nesting should report E1108"
        );
    }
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
