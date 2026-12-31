//! Recursive-descent/Pratt parser for the Yom foundation grammar.
//!
//! Parsing consumes a lexer token stream and produces a
//! [`yom_ast::Module`] plus
//! parse diagnostics (`E11xx`). Expression parsing uses precedence climbing
//! with left-associative binary operators and rejects chained comparisons.
//! Statement and declaration parsing synchronizes at line and block
//! boundaries so malformed input produces diagnostics without hanging.

mod expr;
mod parser;

pub use parser::{ParseResult, parse};

/// Syntax tree consumed and produced by the parser.
pub use yom_ast;
