//! Lexer behavior, diagnostics and core-grammar fixture tests.

use std::fs;
use std::path::PathBuf;

use serde_json::Value;
use yom_diagnostics::DiagnosticCode;
use yom_lexer::{Keyword, LexResult, TokenKind, lex};
use yom_source::{SourceFile, SourceId};

fn lex_text(text: &str) -> LexResult {
    let file = SourceFile::new(SourceId::from_index(0), "test.yom", text);
    lex(&file)
}

fn code_text(code: DiagnosticCode) -> String {
    code.as_str().to_owned()
}

#[test]
fn empty_source_yields_only_eof() {
    let result = lex_text("");
    assert!(result.diagnostics.is_empty());
    assert_eq!(result.tokens.len(), 1);
    assert_eq!(result.tokens[0].kind, TokenKind::Eof);
    assert_eq!(result.tokens[0].span.start(), 0);
    assert_eq!(result.tokens[0].span.end(), 0);
}

#[test]
fn nested_indentation_emits_indent_and_dedent() {
    let result = lex_text("fn main():\n    if true:\n        let x = 1\n    let y = 2\n");
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let kinds: Vec<&TokenKind> = result.tokens.iter().map(|token| &token.kind).collect();
    assert_eq!(
        kinds,
        vec![
            &TokenKind::Keyword(Keyword::Fn),
            &TokenKind::Identifier("main".to_owned()),
            &TokenKind::LParen,
            &TokenKind::RParen,
            &TokenKind::Colon,
            &TokenKind::Newline,
            &TokenKind::Indent,
            &TokenKind::Keyword(Keyword::If),
            &TokenKind::Keyword(Keyword::True),
            &TokenKind::Colon,
            &TokenKind::Newline,
            &TokenKind::Indent,
            &TokenKind::Keyword(Keyword::Let),
            &TokenKind::Identifier("x".to_owned()),
            &TokenKind::Eq,
            &TokenKind::Int(1),
            &TokenKind::Newline,
            &TokenKind::Dedent,
            &TokenKind::Keyword(Keyword::Let),
            &TokenKind::Identifier("y".to_owned()),
            &TokenKind::Eq,
            &TokenKind::Int(2),
            &TokenKind::Newline,
            &TokenKind::Dedent,
            &TokenKind::Eof,
        ]
    );
    let indent = &result.tokens[6];
    assert_eq!((indent.span.start(), indent.span.end()), (11, 15));
    let dedent = &result.tokens[17];
    // The dedent is emitted before the first token of the dedented line (`let`
    // at byte 46), with an empty span there.
    assert_eq!((dedent.span.start(), dedent.span.end()), (46, 46));
}

#[test]
fn blank_and_comment_lines_do_not_affect_indentation_or_newlines() {
    let result =
        lex_text("# leading\n\nfn main():\n    # inside\n\n    let x = 1\n    # trailing\n");
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let newlines = result
        .tokens
        .iter()
        .filter(|token| token.kind == TokenKind::Newline)
        .count();
    // One newline after the function header and one after the let binding.
    assert_eq!(newlines, 2);
    // Exactly one INDENT and one DEDENT.
    assert_eq!(
        result
            .tokens
            .iter()
            .filter(|token| token.kind == TokenKind::Indent)
            .count(),
        1
    );
    assert_eq!(
        result
            .tokens
            .iter()
            .filter(|token| token.kind == TokenKind::Dedent)
            .count(),
        1
    );
}

#[test]
fn crlf_is_a_single_newline_span() {
    let result = lex_text("fn main():\r\n    let x = 1\r\n");
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let newline = result
        .tokens
        .iter()
        .find(|token| token.kind == TokenKind::Newline)
        .expect("newline token");
    assert_eq!((newline.span.start(), newline.span.end()), (10, 12));
    assert_eq!(
        result.tokens.last().map(|token| &token.kind),
        Some(&TokenKind::Eof)
    );
}

#[test]
fn newlines_inside_delimiters_are_suppressed() {
    let result = lex_text("let x = f(\n    1,\n    2\n)\n");
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    assert_eq!(
        result
            .tokens
            .iter()
            .filter(|token| token.kind == TokenKind::Newline)
            .count(),
        1
    );
    assert!(
        result
            .tokens
            .iter()
            .all(|token| token.kind != TokenKind::Indent && token.kind != TokenKind::Dedent)
    );
}

#[test]
fn eof_closes_open_blocks_and_unterminated_lines() {
    let result = lex_text("fn main():\n    let x = 1");
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let tail: Vec<&TokenKind> = result
        .tokens
        .iter()
        .rev()
        .take(4)
        .map(|token| &token.kind)
        .collect();
    assert_eq!(
        tail,
        vec![
            &TokenKind::Eof,
            &TokenKind::Dedent,
            &TokenKind::Newline,
            &TokenKind::Int(1)
        ]
    );
}

#[test]
fn string_escapes_decode_and_spans_include_quotes() {
    let source = "let s = \"a\\n\\t\\\"\\\\\\0b\"\n";
    let result = lex_text(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let string = result
        .tokens
        .iter()
        .find(|token| matches!(token.kind, TokenKind::String(_)))
        .expect("string token");
    assert_eq!(string.kind, TokenKind::String("a\n\t\"\\\0b".to_owned()));
    assert_eq!(
        &source[string.span.start()..string.span.end()],
        "\"a\\n\\t\\\"\\\\\\0b\""
    );
}

#[test]
fn string_literal_preserves_unicode() {
    let result = lex_text("let s = \"héllo 日本\"\n");
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    assert!(
        result
            .tokens
            .iter()
            .any(|token| token.kind == TokenKind::String("héllo 日本".to_owned()))
    );
}

#[test]
fn float_literals_require_a_digit_after_the_dot() {
    let float = lex_text("let x = 12.25\n");
    assert!(float.diagnostics.is_empty());
    assert!(
        float
            .tokens
            .iter()
            .any(|token| matches!(token.kind, TokenKind::Float(value) if value == 12.25))
    );

    let member = lex_text("let x = 1.foo\n");
    assert!(member.diagnostics.is_empty(), "{:?}", member.diagnostics);
    assert!(
        member
            .tokens
            .iter()
            .any(|token| token.kind == TokenKind::Int(1))
    );
    assert!(
        member
            .tokens
            .iter()
            .any(|token| token.kind == TokenKind::Dot)
    );
    assert!(
        member
            .tokens
            .iter()
            .any(|token| token.kind == TokenKind::Identifier("foo".to_owned()))
    );
}

#[test]
fn lexical_errors_have_stable_codes_and_spans() {
    let cases: [(&str, DiagnosticCode, &str); 8] = [
        ("let x = @\n", DiagnosticCode::INVALID_CHARACTER, "@"),
        (
            "fn main():\n\tlet x = 1\n",
            DiagnosticCode::TAB_CHARACTER,
            "\t",
        ),
        (
            "fn main():\n  let x = 1\n",
            DiagnosticCode::INVALID_INDENTATION,
            "  ",
        ),
        (
            "fn main():\n    if true:\n        let x = 1\n      let y = 2\n",
            DiagnosticCode::INCONSISTENT_DEDENT,
            "      ",
        ),
        (
            "let s = \"oops\n",
            DiagnosticCode::UNTERMINATED_STRING,
            "\"oops",
        ),
        (
            "let s = \"bad \\q\"\n",
            DiagnosticCode::INVALID_ESCAPE,
            "\\q",
        ),
        ("let 1value = 1\n", DiagnosticCode::INVALID_NUMBER, "1value"),
        ("let x = (1\n", DiagnosticCode::DELIMITER_ERROR, "("),
    ];
    for (source, code, expected_text) in cases {
        let result = lex_text(source);
        assert!(
            result.has_errors(),
            "source {source:?} should produce diagnostics"
        );
        let diagnostic = result
            .diagnostics
            .iter()
            .find(|diagnostic| diagnostic.code == code)
            .unwrap_or_else(|| {
                panic!(
                    "source {source:?} missing {} in {:?}",
                    code.as_str(),
                    result.diagnostics
                )
            });
        let span = diagnostic.span.expect("lexical diagnostic has a span");
        assert_eq!(
            &source[span.start()..span.end()],
            expected_text,
            "span text for {}",
            code.as_str()
        );
    }
}

#[test]
fn nul_bytes_in_comments_report_e1001_at_each_byte() {
    let cases = [
        "# leading \0 comment\nfn main():\n    return\n",
        "fn main():\n    # indented \0 comment\n    return\n",
        "fn main():\n    return # trailing \0 comment\n",
        "# two \0 bytes \0 here\nfn main():\n    return\n",
        "# comment at eof \0",
    ];
    for source in cases {
        let result = lex_text(source);
        let expected: Vec<usize> = source
            .match_indices('\0')
            .map(|(position, _)| position)
            .collect();
        assert_eq!(
            result.diagnostics.len(),
            expected.len(),
            "source {source:?}: {:?}",
            result.diagnostics
        );
        for (diagnostic, position) in result.diagnostics.iter().zip(&expected) {
            assert_eq!(diagnostic.code, DiagnosticCode::INVALID_CHARACTER);
            assert_eq!(diagnostic.code.as_str(), "E1001");
            let span = diagnostic.span.expect("comment NUL diagnostic has a span");
            assert_eq!((span.start(), span.end()), (*position, position + 1));
            assert_eq!(&source[span.start()..span.end()], "\0");
        }
    }

    // Ordinary comments, full-line, indented and trailing, stay clean.
    let clean = lex_text("# fine\nfn main(): # fine\n    # fine\n    return # fine\n");
    assert!(clean.diagnostics.is_empty(), "{:?}", clean.diagnostics);
}

#[test]
fn invalid_escape_message_lists_supported_escapes() {
    let result = lex_text("let s = \"\\q\"\n");
    let diagnostic = &result.diagnostics[0];
    assert_eq!(diagnostic.code, DiagnosticCode::INVALID_ESCAPE);
    assert!(diagnostic.message.contains("invalid escape sequence"));
    assert!(diagnostic.message.contains("\\n"));
    assert!(diagnostic.message.contains("\\0"));
}

#[test]
fn malformed_tokens_never_panic_and_always_end_in_eof() {
    let inputs = [
        "\"",
        "\"\\",
        "let x = 1_000\n",
        "let x = 999999999999999999999999999999999999999999\n",
        "let x = 1.5x\n",
        "let x = ) ]\n",
        "let x = (]\n",
        "let x = \0\n",
        "let x = \"a\tb\"\n",
        "let x = 1\r2\n",
        "fn main():\n    x\n\t# tab comment\n",
    ];
    for input in inputs {
        let result = lex_text(input);
        assert_eq!(
            result.tokens.last().map(|token| &token.kind),
            Some(&TokenKind::Eof),
            "input {input:?}"
        );
        assert!(result.has_errors(), "input {input:?} should report errors");
    }
}

#[test]
fn tab_in_token_whitespace_is_rejected() {
    let result = lex_text("let\tx = 1\n");
    assert!(
        result
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::TAB_CHARACTER)
    );
}

struct Fixture {
    id: String,
    path: String,
    expect: String,
}

fn grammar_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("fixtures")
        .join("grammar")
}

fn load_manifest() -> Vec<Fixture> {
    let dir = grammar_dir();
    let text = fs::read_to_string(dir.join("manifest.json")).expect("manifest readable");
    let value: Value = serde_json::from_str(&text).expect("manifest JSON");
    value["fixtures"]
        .as_array()
        .expect("fixtures array")
        .iter()
        .map(|entry| Fixture {
            id: entry["id"].as_str().expect("id").to_owned(),
            path: entry["path"].as_str().expect("path").to_owned(),
            expect: entry["expect"].as_str().expect("expect").to_owned(),
        })
        .collect()
}

#[test]
fn grammar_fixtures_lex_according_to_manifest() {
    let dir = grammar_dir();
    let fixtures = load_manifest();
    assert_eq!(fixtures.len(), 16);
    for fixture in fixtures {
        let source = fs::read_to_string(dir.join(&fixture.path)).expect("fixture readable");
        let file = SourceFile::new(SourceId::from_index(0), &fixture.path, source);
        let result = lex(&file);
        assert_eq!(
            result.tokens.last().map(|token| &token.kind),
            Some(&TokenKind::Eof),
            "{} must end with EOF",
            fixture.id
        );
        match fixture.expect.as_str() {
            "accept" => {
                assert!(
                    result.diagnostics.is_empty(),
                    "valid fixture {} must lex cleanly: {:?}",
                    fixture.id,
                    result.diagnostics
                );
            }
            "reject" => {
                // These fixtures are rejected by the lexer; the remaining
                // invalid fixtures are lexically valid and are rejected by the
                // parser in the yom-parser test suite.
                let lexer_rejects = matches!(
                    fixture.id.as_str(),
                    "invalid_tab_indentation"
                        | "invalid_misaligned_dedent"
                        | "invalid_two_space_indent"
                        | "invalid_escape_sequence"
                        | "invalid_unterminated_string"
                        | "invalid_identifier_starts_with_digit"
                );
                if lexer_rejects {
                    assert!(
                        result
                            .diagnostics
                            .iter()
                            .any(|diagnostic| diagnostic.code.as_str().starts_with("E1")),
                        "reject fixture {} must have a lexical diagnostic: {:?}",
                        fixture.id,
                        result.diagnostics
                    );
                } else {
                    assert!(
                        result.diagnostics.is_empty(),
                        "fixture {} is rejected by the parser, not lexer: {:?}",
                        fixture.id,
                        result.diagnostics
                    );
                }
            }
            other => panic!("unknown expect {other}"),
        }
    }
}

#[test]
fn grammar_fixture_lexical_codes_are_specific() {
    let dir = grammar_dir();
    let expectations = [
        (
            "invalid/tab_indentation.yom",
            code_text(DiagnosticCode::TAB_CHARACTER),
        ),
        (
            "invalid/two_space_indent.yom",
            code_text(DiagnosticCode::INVALID_INDENTATION),
        ),
        (
            "invalid/misaligned_dedent.yom",
            code_text(DiagnosticCode::INCONSISTENT_DEDENT),
        ),
        (
            "invalid/invalid_escape.yom",
            code_text(DiagnosticCode::INVALID_ESCAPE),
        ),
        (
            "invalid/unterminated_string.yom",
            code_text(DiagnosticCode::UNTERMINATED_STRING),
        ),
        (
            "invalid/identifier_starts_with_digit.yom",
            code_text(DiagnosticCode::INVALID_NUMBER),
        ),
    ];
    for (path, code) in expectations {
        let source = fs::read_to_string(dir.join(path)).expect("fixture readable");
        let file = SourceFile::new(SourceId::from_index(0), path, source);
        let result = lex(&file);
        assert!(
            result
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code.as_str() == code),
            "{path} should report {code}: {:?}",
            result.diagnostics
        );
    }
}
