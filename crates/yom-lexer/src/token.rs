//! Token kinds and tokens produced by the Yom lexer.

use std::fmt;

use yom_source::SourceSpan;

/// A reserved keyword in the foundation grammar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Keyword {
    /// `import`
    Import,
    /// `pub`
    Pub,
    /// `fn`
    Fn,
    /// `test`
    Test,
    /// `let`
    Let,
    /// `var`
    Var,
    /// `return`
    Return,
    /// `assert`
    Assert,
    /// `if`
    If,
    /// `else`
    Else,
    /// `while`
    While,
    /// `break`
    Break,
    /// `continue`
    Continue,
    /// `and`
    And,
    /// `or`
    Or,
    /// `not`
    Not,
    /// `true`
    True,
    /// `false`
    False,
    /// `requires` (contract precondition keyword)
    Requires,
    /// `ensures` (contract postcondition keyword)
    Ensures,
    /// `invariant` (structure/loop invariant keyword)
    Invariant,
    /// `old` (reserved old-value capture keyword; P2.18)
    Old,
    /// `struct` (nominal struct declaration)
    Struct,
    /// `enum` (nominal enum declaration; P3.06)
    Enum,
    /// `mut` (mutable receiver modifier)
    Mut,
    /// `self` (method receiver and receiver expression)
    SelfParam,
    /// `match` (exhaustive enum statement; P3.07)
    Match,
    /// `case` (one match arm; P3.07)
    Case,
    /// `trait` (trait declaration; ADR-032)
    Trait,
    /// `impl` (trait implementation; ADR-032)
    Impl,
    /// `extends` (supertrait list; ADR-032)
    Extends,
}

impl Keyword {
    /// Returns the keyword for `text`, if it is reserved.
    pub fn lookup(text: &str) -> Option<Self> {
        match text {
            "import" => Some(Self::Import),
            "pub" => Some(Self::Pub),
            "fn" => Some(Self::Fn),
            "test" => Some(Self::Test),
            "let" => Some(Self::Let),
            "var" => Some(Self::Var),
            "return" => Some(Self::Return),
            "assert" => Some(Self::Assert),
            "if" => Some(Self::If),
            "else" => Some(Self::Else),
            "while" => Some(Self::While),
            "break" => Some(Self::Break),
            "continue" => Some(Self::Continue),
            "and" => Some(Self::And),
            "or" => Some(Self::Or),
            "not" => Some(Self::Not),
            "true" => Some(Self::True),
            "false" => Some(Self::False),
            "requires" => Some(Self::Requires),
            "ensures" => Some(Self::Ensures),
            "invariant" => Some(Self::Invariant),
            "old" => Some(Self::Old),
            "struct" => Some(Self::Struct),
            "enum" => Some(Self::Enum),
            "mut" => Some(Self::Mut),
            "self" => Some(Self::SelfParam),
            "match" => Some(Self::Match),
            "case" => Some(Self::Case),
            "trait" => Some(Self::Trait),
            "impl" => Some(Self::Impl),
            "extends" => Some(Self::Extends),
            _ => None,
        }
    }

    /// Returns the source spelling of the keyword.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Import => "import",
            Self::Pub => "pub",
            Self::Fn => "fn",
            Self::Test => "test",
            Self::Let => "let",
            Self::Var => "var",
            Self::Return => "return",
            Self::Assert => "assert",
            Self::If => "if",
            Self::Else => "else",
            Self::While => "while",
            Self::Break => "break",
            Self::Continue => "continue",
            Self::And => "and",
            Self::Or => "or",
            Self::Not => "not",
            Self::True => "true",
            Self::False => "false",
            Self::Requires => "requires",
            Self::Ensures => "ensures",
            Self::Invariant => "invariant",
            Self::Old => "old",
            Self::Struct => "struct",
            Self::Enum => "enum",
            Self::Mut => "mut",
            Self::SelfParam => "self",
            Self::Match => "match",
            Self::Case => "case",
            Self::Trait => "trait",
            Self::Impl => "impl",
            Self::Extends => "extends",
        }
    }
}

impl fmt::Display for Keyword {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// A token kind. Literal tokens carry their decoded value; string tokens carry
/// decoded characters (without the surrounding quotes).
#[derive(Clone, Debug, PartialEq)]
pub enum TokenKind {
    /// A reserved keyword.
    Keyword(Keyword),
    /// An identifier (ASCII letters, digits, underscore; not digit-initial).
    Identifier(String),
    /// A decimal integer literal.
    Int(u128),
    /// A decimal floating-point literal.
    Float(f64),
    /// A decoded string literal.
    String(String),
    /// `+`
    Plus,
    /// `-`
    Minus,
    /// `*`
    Star,
    /// `/`
    Slash,
    /// `%`
    Percent,
    /// `==`
    EqEq,
    /// `!=`
    BangEq,
    /// `<`
    Lt,
    /// `<=`
    LtEq,
    /// `>`
    Gt,
    /// `>=`
    GtEq,
    /// `=`
    Eq,
    /// `+=`
    PlusEq,
    /// `-=`
    MinusEq,
    /// `->`
    Arrow,
    /// `(`
    LParen,
    /// `)`
    RParen,
    /// `[`
    LBracket,
    /// `]`
    RBracket,
    /// `{`
    LBrace,
    /// `}`
    RBrace,
    /// `;`
    Semicolon,
    /// `:`
    Colon,
    /// `,`
    Comma,
    /// `.`
    Dot,
    /// `..`
    DotDot,
    /// `?` (postfix Result propagation; P3.10, ADR-018)
    Question,
    /// End of a logical line.
    Newline,
    /// Start of an indented block.
    Indent,
    /// End of an indented block.
    Dedent,
    /// End of the token stream.
    Eof,
}

impl TokenKind {
    /// Returns whether this token is a keyword with the given value.
    pub fn is_keyword(&self, keyword: Keyword) -> bool {
        matches!(self, Self::Keyword(found) if *found == keyword)
    }

    /// Returns a short stable label for diagnostics and snapshots.
    pub fn describe(&self) -> String {
        match self {
            Self::Keyword(keyword) => format!("KW_{keyword}"),
            Self::Identifier(name) => format!("IDENT({name})"),
            Self::Int(value) => format!("INT({value})"),
            Self::Float(value) => format!("FLOAT({value:?})"),
            Self::String(value) => format!("STRING({value:?})"),
            Self::Plus => "+".to_owned(),
            Self::Minus => "-".to_owned(),
            Self::Star => "*".to_owned(),
            Self::Slash => "/".to_owned(),
            Self::Percent => "%".to_owned(),
            Self::EqEq => "==".to_owned(),
            Self::BangEq => "!=".to_owned(),
            Self::Lt => "<".to_owned(),
            Self::LtEq => "<=".to_owned(),
            Self::Gt => ">".to_owned(),
            Self::GtEq => ">=".to_owned(),
            Self::Eq => "=".to_owned(),
            Self::PlusEq => "+=".to_owned(),
            Self::MinusEq => "-=".to_owned(),
            Self::Arrow => "->".to_owned(),
            Self::LParen => "(".to_owned(),
            Self::RParen => ")".to_owned(),
            Self::LBracket => "[".to_owned(),
            Self::RBracket => "]".to_owned(),
            Self::LBrace => "{".to_owned(),
            Self::RBrace => "}".to_owned(),
            Self::Semicolon => ";".to_owned(),
            Self::Colon => ":".to_owned(),
            Self::Comma => ",".to_owned(),
            Self::Dot => ".".to_owned(),
            Self::DotDot => "..".to_owned(),
            Self::Question => "?".to_owned(),
            Self::Newline => "NEWLINE".to_owned(),
            Self::Indent => "INDENT".to_owned(),
            Self::Dedent => "DEDENT".to_owned(),
            Self::Eof => "EOF".to_owned(),
        }
    }
}

impl fmt::Display for TokenKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.describe())
    }
}

/// A lexed token with its half-open byte span in the source file.
#[derive(Clone, Debug, PartialEq)]
pub struct Token {
    /// The token kind and decoded payload.
    pub kind: TokenKind,
    /// Half-open byte span in the source file.
    pub span: SourceSpan,
}

impl fmt::Display for Token {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{} {}..{}",
            self.kind.describe(),
            self.span.start(),
            self.span.end()
        )
    }
}
