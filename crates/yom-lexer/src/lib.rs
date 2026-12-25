//! Lexical analysis for Yom.
//!
//! The lexer turns a validated [`SourceFile`](yom_source::SourceFile) into a
//! token stream with half-open byte spans and lexical diagnostics
//! (`E1001`-`E1008`). It owns indentation processing (`INDENT`/`DEDENT`),
//! blank/comment-line skipping, newline suppression inside `()`/`[]`, string
//! escape decoding and EOF handling. It performs no parsing and reports all
//! errors as [`yom_diagnostics::Diagnostic`] values rather than formatted
//! text.

mod lexer;
mod token;

pub use lexer::{LexResult, lex};
pub use token::{Keyword, Token, TokenKind};
