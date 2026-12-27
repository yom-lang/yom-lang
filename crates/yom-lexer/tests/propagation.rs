//! P3.10 lexer test: `?` is a single postfix token (ADR-018).

use yom_lexer::{TokenKind, lex};
use yom_source::{SourceFile, SourceId};

#[test]
fn question_mark_is_one_token_with_a_one_byte_span() {
    let file = SourceFile::new(SourceId::from_index(0), "test.yom", "value?\n");
    let lexed = lex(&file);
    assert!(lexed.diagnostics.is_empty(), "{:?}", lexed.diagnostics);
    let question = lexed
        .tokens
        .iter()
        .find(|token| token.kind == TokenKind::Question)
        .expect("question token");
    assert_eq!(question.kind.describe(), "?");
    assert_eq!(question.span.end() - question.span.start(), 1);
}
