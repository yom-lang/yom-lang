//! P3.31 lexer tests (ADR-025): a contract clause may continue onto a
//! more deeply indented physical line after a trailing binary operator
//! at delimiter depth zero. The continuation joins the clause's one
//! logical line (no `NEWLINE`/`INDENT` tokens, no suite level pushed),
//! later continuations are measured from the clause keyword's line, and
//! lines that cannot be continuations (the next clause, a dedent, EOF)
//! end the clause at the suppressed newline instead of being absorbed.

use std::fs;
use std::path::PathBuf;

use yom_diagnostics::DiagnosticCode;
use yom_lexer::{Keyword, Token, TokenKind, lex};
use yom_source::{SourceFile, SourceId};

fn lex_text(text: &str) -> yom_lexer::LexResult {
    let file = SourceFile::new(SourceId::from_index(0), "test.yom", text);
    lex(&file)
}

fn fixture_source(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("fixtures")
        .join("phase-3")
        .join("multiline-contracts")
        .join(name);
    fs::read_to_string(path).expect("fixture readable")
}

fn kinds(tokens: &[Token]) -> Vec<TokenKind> {
    tokens.iter().map(|token| token.kind.clone()).collect()
}

fn codes(result: &yom_lexer::LexResult) -> Vec<String> {
    result
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str().to_owned())
        .collect()
}

fn index_of(tokens: &[Token], kind: &TokenKind) -> usize {
    tokens
        .iter()
        .position(|token| &token.kind == kind)
        .unwrap_or_else(|| panic!("token {kind} not present in {tokens:?}"))
}

fn count_kind(tokens: &[Token], kind: &TokenKind) -> usize {
    tokens.iter().filter(|token| &token.kind == kind).count()
}

#[test]
fn transfer_split_at_twelve_spaces_matches_one_line_token_stream() {
    let one_line = fixture_source("transfer_one_line.yom");
    let split = fixture_source("transfer_split.yom");
    let one_line_result = lex_text(&one_line);
    let split_result = lex_text(&split);
    assert!(
        one_line_result.diagnostics.is_empty(),
        "{:?}",
        one_line_result.diagnostics
    );
    assert!(
        split_result.diagnostics.is_empty(),
        "{:?}",
        split_result.diagnostics
    );
    // Only the whitespace changed: the split clause is the same logical
    // line, so the token-kind streams are identical.
    assert_eq!(kinds(&split_result.tokens), kinds(&one_line_result.tokens));

    let eqeq = index_of(&split_result.tokens, &TokenKind::EqEq);
    assert_eq!(
        split_result.tokens[eqeq + 1].kind,
        TokenKind::Keyword(Keyword::Old),
        "no NEWLINE/INDENT may intervene after the trailing `==`"
    );
    let between =
        &split[split_result.tokens[eqeq].span.end()..split_result.tokens[eqeq + 1].span.start()];
    assert_eq!(
        between, "\n            ",
        "continuation is indented 12 spaces"
    );
}

#[test]
fn grouped_transfer_control_lexes_cleanly_inside_delimiters() {
    let source = fixture_source("transfer_grouped.yom");
    let result = lex_text(&source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let eqeq = index_of(&result.tokens, &TokenKind::EqEq);
    assert_eq!(
        result.tokens[eqeq + 1].kind,
        TokenKind::Keyword(Keyword::Old),
        "the delimiter rule already joins the grouped line"
    );
}

#[test]
fn any_positive_four_space_unit_from_the_clause_line_continues() {
    for indent in [8usize, 12, 16, 20] {
        let source = format!(
            "fn f(x: int) -> int:\n    ensures result ==\n{}old(x)\n    return x\n",
            " ".repeat(indent)
        );
        let result = lex_text(&source);
        assert!(
            result.diagnostics.is_empty(),
            "indent {indent}: {:?}",
            result.diagnostics
        );
        assert_eq!(
            count_kind(&result.tokens, &TokenKind::Indent),
            1,
            "indent {indent}: continuation must not push a suite level"
        );
        assert_eq!(
            count_kind(&result.tokens, &TokenKind::Dedent),
            1,
            "indent {indent}"
        );
        let eqeq = index_of(&result.tokens, &TokenKind::EqEq);
        assert_eq!(
            result.tokens[eqeq + 1].kind,
            TokenKind::Keyword(Keyword::Old)
        );
    }
}

#[test]
fn later_continuations_use_the_first_clause_line_as_baseline() {
    // The second continuation (8 spaces) is shallower than the first
    // (12) but still deeper than the clause keyword (4), so all three
    // physical lines are one logical line.
    let source = concat!(
        "fn f(x: int, y: int, z: int) -> int:\n",
        "    ensures result ==\n",
        "            x +\n",
        "        y +\n",
        "            z\n",
        "    return x\n",
    );
    let result = lex_text(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let pluses: Vec<usize> = result
        .tokens
        .iter()
        .enumerate()
        .filter(|(_, token)| token.kind == TokenKind::Plus)
        .map(|(index, _)| index)
        .collect();
    assert_eq!(pluses.len(), 2);
    for (offset, plus) in pluses.iter().enumerate() {
        let expected = ["y", "z"][offset];
        assert_eq!(
            result.tokens[plus + 1].kind,
            TokenKind::Identifier(expected.to_owned()),
            "continuation after `+`"
        );
    }
}

#[test]
fn requires_struct_invariant_and_loop_invariant_all_continue() {
    let requires = lex_text(concat!(
        "fn f(x: int, y: int):\n",
        "    requires x > 0 and\n",
        "        y > 0\n",
        "    print(x)\n",
    ));
    assert!(
        requires.diagnostics.is_empty(),
        "{:?}",
        requires.diagnostics
    );
    let and = index_of(&requires.tokens, &TokenKind::Keyword(Keyword::And));
    assert_eq!(
        requires.tokens[and + 1].kind,
        TokenKind::Identifier("y".to_owned())
    );

    let invariant = lex_text(concat!(
        "struct Counter:\n",
        "    value: int\n",
        "    invariant self.value >= 0 and\n",
        "            self.value < 1000\n",
    ));
    assert!(
        invariant.diagnostics.is_empty(),
        "{:?}",
        invariant.diagnostics
    );
    let and = index_of(&invariant.tokens, &TokenKind::Keyword(Keyword::And));
    assert_eq!(
        invariant.tokens[and + 1].kind,
        TokenKind::Keyword(Keyword::SelfParam)
    );

    let loop_invariant = lex_text(concat!(
        "fn main():\n",
        "    var i = 0\n",
        "    while i < 3:\n",
        "        invariant i >= 0 and\n",
        "                i < 100\n",
        "        i += 1\n",
    ));
    assert!(
        loop_invariant.diagnostics.is_empty(),
        "{:?}",
        loop_invariant.diagnostics
    );
    let and = index_of(&loop_invariant.tokens, &TokenKind::Keyword(Keyword::And));
    assert_eq!(
        loop_invariant.tokens[and + 1].kind,
        TokenKind::Identifier("i".to_owned())
    );
}

#[test]
fn trailing_comments_and_blank_or_comment_lines_do_not_end_a_continuation() {
    let source = concat!(
        "fn f(x: int) -> int:\n",
        "    ensures result == # trailing comment\n",
        "\n",
        "    # intervening comment line\n",
        "            old(x)\n",
        "    return x\n",
    );
    let result = lex_text(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let eqeq = index_of(&result.tokens, &TokenKind::EqEq);
    assert_eq!(
        result.tokens[eqeq + 1].kind,
        TokenKind::Keyword(Keyword::Old)
    );
}

#[test]
fn crlf_continuation_is_one_logical_line() {
    let source = concat!(
        "fn f(x: int) -> int:\r\n",
        "    ensures result ==\r\n",
        "            old(x)\r\n",
        "    return x\r\n",
    );
    let result = lex_text(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let eqeq = index_of(&result.tokens, &TokenKind::EqEq);
    assert_eq!(
        result.tokens[eqeq + 1].kind,
        TokenKind::Keyword(Keyword::Old)
    );
    let between = &source[result.tokens[eqeq].span.end()..result.tokens[eqeq + 1].span.start()];
    assert_eq!(between, "\r\n            ");
}

#[test]
fn missing_operand_before_next_clause_ends_the_clause_without_absorbing_it() {
    let source = fixture_source("missing_operand_next_clause.yom");
    let result = lex_text(&source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let and = index_of(&result.tokens, &TokenKind::Keyword(Keyword::And));
    assert_eq!(result.tokens[and + 1].kind, TokenKind::Newline);
    assert_eq!(
        result.tokens[and + 2].kind,
        TokenKind::Keyword(Keyword::Ensures),
        "the following clause line stays intact"
    );

    // A clause keyword is never an operand, even on a more deeply
    // indented line: the clause still ends at the suppressed newline.
    let deeper = lex_text(concat!(
        "fn f(x: int) -> int:\n",
        "    requires x > 0 and\n",
        "        ensures result == x\n",
        "    return x\n",
    ));
    assert!(deeper.diagnostics.is_empty(), "{:?}", deeper.diagnostics);
    let and = index_of(&deeper.tokens, &TokenKind::Keyword(Keyword::And));
    assert_eq!(deeper.tokens[and + 1].kind, TokenKind::Newline);
    assert_eq!(
        deeper.tokens[and + 2].kind,
        TokenKind::Keyword(Keyword::Ensures)
    );
}

#[test]
fn missing_operand_at_the_clause_indent_keeps_the_following_line() {
    let source = fixture_source("missing_operand_same_indent.yom");
    let result = lex_text(&source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let eqeq = index_of(&result.tokens, &TokenKind::EqEq);
    assert_eq!(result.tokens[eqeq + 1].kind, TokenKind::Newline);
    assert_eq!(
        result.tokens[eqeq + 2].kind,
        TokenKind::Identifier("x".to_owned())
    );
}

#[test]
fn missing_operand_at_dedent_and_eof_end_the_clause_cleanly() {
    let dedent = fixture_source("missing_operand_dedent.yom");
    let result = lex_text(&dedent);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let eqeq = index_of(&result.tokens, &TokenKind::EqEq);
    assert_eq!(result.tokens[eqeq + 1].kind, TokenKind::Newline);
    assert_eq!(result.tokens[eqeq + 2].kind, TokenKind::Dedent);
    assert_eq!(
        result.tokens[eqeq + 3].kind,
        TokenKind::Keyword(Keyword::Fn)
    );

    let eof = fixture_source("missing_operand_eof.yom");
    let result = lex_text(&eof);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let tail: Vec<TokenKind> = result
        .tokens
        .iter()
        .rev()
        .take(4)
        .map(|token| token.kind.clone())
        .collect();
    assert_eq!(
        tail,
        vec![
            TokenKind::Eof,
            TokenKind::Dedent,
            TokenKind::Newline,
            TokenKind::Gt,
        ]
    );
}

#[test]
fn misindented_and_tab_continuations_keep_their_lexical_diagnostics() {
    let shallow = fixture_source("misindent_shallow.yom");
    let result = lex_text(&shallow);
    assert_eq!(
        codes(&result),
        vec![DiagnosticCode::INVALID_INDENTATION.as_str().to_owned()]
    );
    let diagnostic = &result.diagnostics[0];
    assert!(
        diagnostic.message.contains("four spaces"),
        "{}",
        diagnostic.message
    );
    let span = diagnostic.span.expect("diagnostic span");
    assert_eq!(&shallow[span.start()..span.end()], "      ");
    let eqeq = index_of(&result.tokens, &TokenKind::EqEq);
    assert_eq!(
        result.tokens[eqeq + 1].kind,
        TokenKind::Keyword(Keyword::Old),
        "the misindented operand still joins the one logical line"
    );

    let tab = fixture_source("misindent_tab.yom");
    let result = lex_text(&tab);
    assert_eq!(
        codes(&result),
        vec![DiagnosticCode::TAB_CHARACTER.as_str().to_owned()]
    );
    let span = result.diagnostics[0].span.expect("diagnostic span");
    assert_eq!(&tab[span.start()..span.end()], "\t");
    let eqeq = index_of(&result.tokens, &TokenKind::EqEq);
    assert_eq!(
        result.tokens[eqeq + 1].kind,
        TokenKind::Keyword(Keyword::Old)
    );
}

#[test]
fn unary_minus_does_not_continue_but_infix_minus_does() {
    let unary = lex_text(concat!(
        "fn f(x: int) -> int:\n",
        "    ensures result == -\n",
        "            5\n",
        "    return x\n",
    ));
    let minus = index_of(&unary.tokens, &TokenKind::Minus);
    assert_eq!(
        unary.tokens[minus + 1].kind,
        TokenKind::Newline,
        "a unary minus never suppresses the logical newline"
    );

    let infix = lex_text(concat!(
        "fn f(x: int) -> int:\n",
        "    ensures result -\n",
        "            old(x) == 0\n",
        "    return x\n",
    ));
    assert!(infix.diagnostics.is_empty(), "{:?}", infix.diagnostics);
    let minus = index_of(&infix.tokens, &TokenKind::Minus);
    assert_eq!(
        infix.tokens[minus + 1].kind,
        TokenKind::Keyword(Keyword::Old)
    );
}

#[test]
fn ordinary_statements_and_leading_operators_do_not_continue() {
    // General statement continuation is out of scope: an ordinary
    // binding split after `+` keeps its newline and suite indent.
    let statement = lex_text(concat!(
        "fn main():\n",
        "    let x = 1 +\n",
        "        2\n",
        "    print(x)\n",
    ));
    let plus = index_of(&statement.tokens, &TokenKind::Plus);
    assert_eq!(statement.tokens[plus + 1].kind, TokenKind::Newline);
    assert_eq!(statement.tokens[plus + 2].kind, TokenKind::Indent);
    assert_eq!(statement.tokens[plus + 3].kind, TokenKind::Int(2));

    // A completed clause ends at its newline; an operator leading the
    // next line is not a continuation either.
    let leading = lex_text(concat!(
        "fn f(x: int) -> int:\n",
        "    ensures result == x\n",
        "        + 1\n",
        "    return x\n",
    ));
    let x = index_of(&leading.tokens, &TokenKind::Identifier("x".to_owned()));
    // The first `x` is the parameter; find the clause operand `x`.
    let operand = leading.tokens[x + 1..]
        .iter()
        .position(|token| token.kind == TokenKind::Identifier("x".to_owned()))
        .map(|offset| x + 1 + offset)
        .expect("clause operand");
    assert_eq!(leading.tokens[operand + 1].kind, TokenKind::Newline);
    assert_eq!(leading.tokens[operand + 2].kind, TokenKind::Indent);
    assert_eq!(leading.tokens[operand + 3].kind, TokenKind::Plus);
}
