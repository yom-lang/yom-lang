//! Module, declaration, statement and block parsing plus recovery.

use yom_ast::{
    AssignOp, Block, ContractClause, ContractKind, EnumDecl, EnumVariant, Expr, ExprKind, Field,
    ForSource, Function, Ident, ImplDecl, Import, InvariantClause, MatchArm, Module, Param,
    ParamMode, Receiver, ReceiverMode, ResultSelector, Stmt, StmtKind, StructDecl, Test, TraitDecl,
    TraitMethod, TypeExpr,
};
use yom_diagnostics::{Diagnostic, DiagnosticCode};
use yom_lexer::{Keyword, Token, TokenKind};
use yom_source::{SourceId, SourceSpan, Span};

/// The result of parsing a token stream.
#[derive(Debug)]
pub struct ParseResult {
    /// The (possibly recovered) module.
    pub module: Module,
    /// Parser diagnostics in discovery order.
    pub diagnostics: Vec<Diagnostic>,
}

impl ParseResult {
    /// Returns whether any parse error was reported.
    pub fn has_errors(&self) -> bool {
        !self.diagnostics.is_empty()
    }
}

/// Parses a token stream into a module and parse diagnostics.
///
/// The parser never panics, hangs, or recursively descends without bound on
/// malformed input. A token stream that does not end in [`TokenKind::Eof`] has
/// a synthetic EOF appended at the last token's end offset (an empty slice is
/// treated as a single EOF token at offset zero), matching `yom-lexer`'s
/// guarantee while keeping library callers safe.
pub fn parse(tokens: &[Token]) -> ParseResult {
    let synthetic;
    let tokens = if tokens
        .last()
        .is_some_and(|token| matches!(token.kind, TokenKind::Eof))
    {
        tokens
    } else {
        let mut owned = Vec::with_capacity(tokens.len() + 1);
        owned.extend_from_slice(tokens);
        let span = match tokens.last() {
            Some(last) => SourceSpan::new(last.span.file(), Span::empty(last.span.end())),
            None => SourceSpan::new(SourceId::from_index(0), Span::empty(0)),
        };
        owned.push(Token {
            kind: TokenKind::Eof,
            span,
        });
        synthetic = owned;
        &synthetic
    };
    let mut parser = Parser::new(tokens);
    let module = parser.parse_module();
    ParseResult {
        module,
        diagnostics: parser.diagnostics,
    }
}

pub(crate) const MAX_NESTING_DEPTH: usize = 128;
pub(crate) const MAX_EXPRESSION_NODES: usize = 128;

pub(crate) struct Parser<'a> {
    pub(crate) tokens: &'a [Token],
    pub(crate) pos: usize,
    pub(crate) file: SourceId,
    pub(crate) diagnostics: Vec<Diagnostic>,
    pub(crate) expression_nesting: usize,
    pub(crate) expression_nodes: usize,
    pub(crate) expression_limit_reported: bool,
    pub(crate) suppress_cascades: bool,
    pub(crate) block_nesting: usize,
    pub(crate) type_nesting: usize,
}

impl<'a> Parser<'a> {
    pub(crate) fn new(tokens: &'a [Token]) -> Self {
        let file = tokens
            .first()
            .map(|token| token.span.file())
            .unwrap_or(SourceId::from_index(0));
        Self {
            tokens,
            pos: 0,
            file,
            diagnostics: Vec::new(),
            expression_nesting: 0,
            expression_nodes: 0,
            expression_limit_reported: false,
            suppress_cascades: false,
            block_nesting: 0,
            type_nesting: 0,
        }
    }

    pub(crate) fn report_nesting_limit(&mut self, span: SourceSpan, what: &str) {
        self.diagnostics.push(
            Diagnostic::error(
                DiagnosticCode::NESTING_TOO_DEEP,
                format!("{what} nesting exceeds the Phase 1 limit of {MAX_NESTING_DEPTH} levels"),
            )
            .with_span(span),
        );
    }

    pub(crate) fn report_expression_node_limit(&mut self, span: SourceSpan) {
        self.diagnostics.push(
            Diagnostic::error(
                DiagnosticCode::NESTING_TOO_DEEP,
                format!(
                    "expression node count exceeds the Phase 1 limit of {MAX_EXPRESSION_NODES} nodes"
                ),
            )
            .with_span(span),
        );
    }

    pub(crate) fn skip_to_line_end_keep_newline(&mut self) {
        while !self.at_eof() && !self.check(&TokenKind::Newline) && !self.check(&TokenKind::Dedent)
        {
            self.bump();
        }
    }

    pub(crate) fn error_expression(&self, span: SourceSpan) -> Expr {
        Expr::new(ExprKind::Name(Ident::new("<error>", span)), span)
    }

    pub(crate) fn make_expr(&mut self, kind: ExprKind, span: SourceSpan) -> Expr {
        if self.expression_nodes >= MAX_EXPRESSION_NODES {
            if !self.expression_limit_reported {
                self.expression_limit_reported = true;
                self.report_expression_node_limit(span);
            }
            return self.error_expression(span);
        }
        self.expression_nodes += 1;
        Expr::new(kind, span)
    }

    pub(crate) fn current(&self) -> &Token {
        self.tokens
            .get(self.pos)
            .unwrap_or_else(|| self.tokens.last().expect("parser has at least EOF"))
    }

    pub(crate) fn peek(&self, offset: usize) -> &Token {
        self.tokens
            .get(self.pos + offset)
            .unwrap_or_else(|| self.tokens.last().expect("parser has at least EOF"))
    }

    pub(crate) fn at_eof(&self) -> bool {
        matches!(self.current().kind, TokenKind::Eof)
    }

    pub(crate) fn bump(&mut self) -> Token {
        let token = self.current().clone();
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        token
    }

    pub(crate) fn check(&self, kind: &TokenKind) -> bool {
        &self.current().kind == kind
    }

    pub(crate) fn check_keyword(&self, keyword: Keyword) -> bool {
        self.current().kind.is_keyword(keyword)
    }

    pub(crate) fn eat(&mut self, kind: &TokenKind) -> Option<Token> {
        if self.check(kind) {
            Some(self.bump())
        } else {
            None
        }
    }

    pub(crate) fn eat_keyword(&mut self, keyword: Keyword) -> Option<Token> {
        if self.check_keyword(keyword) {
            Some(self.bump())
        } else {
            None
        }
    }

    pub(crate) fn make_span(&self, start: usize, end: usize) -> SourceSpan {
        let end = end.max(start);
        let span = Span::new(start, end).unwrap_or_else(|| Span::empty(start));
        SourceSpan::new(self.file, span)
    }

    pub(crate) fn token_range_is_parenthesized(&self, start_pos: usize, end_pos: usize) -> bool {
        if end_pos <= start_pos + 1 {
            return false;
        }
        if !matches!(
            self.tokens.get(start_pos).map(|token| &token.kind),
            Some(TokenKind::LParen)
        ) {
            return false;
        }
        if !matches!(
            self.tokens.get(end_pos - 1).map(|token| &token.kind),
            Some(TokenKind::RParen)
        ) {
            return false;
        }
        let mut depth = 0i32;
        for (index, token) in self.tokens.iter().enumerate().take(end_pos).skip(start_pos) {
            match &token.kind {
                TokenKind::LParen => depth += 1,
                TokenKind::RParen => {
                    depth -= 1;
                    if depth == 0 {
                        return index == end_pos - 1;
                    }
                }
                _ => {}
            }
        }
        false
    }

    pub(crate) fn join(&self, start: SourceSpan, end: SourceSpan) -> SourceSpan {
        self.make_span(start.start().min(end.start()), start.end().max(end.end()))
    }

    pub(crate) fn diagnostic(
        &mut self,
        code: DiagnosticCode,
        message: impl Into<String>,
        span: SourceSpan,
    ) {
        self.diagnostics
            .push(Diagnostic::error(code, message).with_span(span));
    }

    pub(crate) fn error_here(&mut self, code: DiagnosticCode, message: impl Into<String>) {
        let span = self.current().span;
        self.diagnostic(code, message, span);
    }

    pub(crate) fn unexpected(&mut self, expected: &str) {
        if self.suppress_cascades {
            return;
        }
        let found = self.current().kind.describe();
        let span = self.current().span;
        self.diagnostic(
            DiagnosticCode::SYNTAX_ERROR,
            format!("expected {expected}, found `{found}`"),
            span,
        );
    }

    pub(crate) fn expect_kind(&mut self, kind: &TokenKind, expected: &str) -> Option<Token> {
        if self.check(kind) {
            Some(self.bump())
        } else {
            self.unexpected(expected);
            None
        }
    }

    pub(crate) fn expect_keyword(&mut self, keyword: Keyword) -> Option<Token> {
        if self.check_keyword(keyword) {
            Some(self.bump())
        } else {
            self.unexpected(&format!("`{keyword}`"));
            None
        }
    }

    pub(crate) fn expect_identifier(&mut self, expected: &str) -> Ident {
        let kind = self.current().kind.clone();
        match kind {
            TokenKind::Identifier(name) => {
                let span = self.current().span;
                self.bump();
                Ident::new(name, span)
            }
            _ => {
                let span = self.current().span;
                self.unexpected(expected);
                if !self.at_eof()
                    && !matches!(
                        self.current().kind,
                        TokenKind::Newline | TokenKind::Dedent | TokenKind::Indent
                    )
                {
                    self.bump();
                }
                Ident::new("<error>", span)
            }
        }
    }

    fn parse_module(&mut self) -> Module {
        let module_start = self.current().span;
        let mut imports = Vec::new();
        let mut structs = Vec::new();
        let mut enums = Vec::new();
        let mut traits = Vec::new();
        let mut impls = Vec::new();
        let mut functions = Vec::new();
        let mut tests = Vec::new();

        while !self.at_eof() {
            self.suppress_cascades = false;
            let before = self.pos;
            let kind = self.current().kind.clone();
            match kind {
                TokenKind::Newline => {
                    self.bump();
                }
                TokenKind::Keyword(Keyword::Import) => {
                    if let Some(import) = self.parse_import() {
                        imports.push(import);
                    }
                }
                TokenKind::Keyword(Keyword::Pub) => {
                    if matches!(self.peek(1).kind, TokenKind::Keyword(Keyword::Struct)) {
                        let pub_span = self.bump().span;
                        structs.push(self.parse_struct(true, pub_span, false));
                    } else if self.at_resource_declaration(1) {
                        let pub_span = self.bump().span;
                        structs.push(self.parse_struct(true, pub_span, true));
                    } else if matches!(self.peek(1).kind, TokenKind::Keyword(Keyword::Enum)) {
                        let pub_span = self.bump().span;
                        enums.push(self.parse_enum(true, pub_span));
                    } else if matches!(self.peek(1).kind, TokenKind::Keyword(Keyword::Trait)) {
                        let pub_span = self.bump().span;
                        traits.push(self.parse_trait(true, pub_span));
                    } else {
                        functions.push(self.parse_function(true));
                    }
                }
                TokenKind::Keyword(Keyword::Struct) => {
                    structs.push(self.parse_struct(false, self.current().span, false));
                }
                TokenKind::Identifier(name)
                    if name == "resource" && self.at_resource_declaration(0) =>
                {
                    structs.push(self.parse_struct(false, self.current().span, true));
                }
                TokenKind::Keyword(Keyword::Enum) => {
                    enums.push(self.parse_enum(false, self.current().span));
                }
                TokenKind::Keyword(Keyword::Trait) => {
                    traits.push(self.parse_trait(false, self.current().span));
                }
                TokenKind::Keyword(Keyword::Impl) => {
                    impls.push(self.parse_impl(self.current().span));
                }
                TokenKind::Keyword(Keyword::Fn) => {
                    functions.push(self.parse_function(false));
                }
                TokenKind::Keyword(Keyword::Test) => {
                    tests.push(self.parse_test());
                }
                TokenKind::Keyword(Keyword::Requires) | TokenKind::Keyword(Keyword::Ensures) => {
                    let span = self.current().span;
                    self.diagnostic(
                        DiagnosticCode::CONTRACT_CLAUSE_PLACEMENT,
                        "contract clauses are only allowed at the start of a function body",
                        span,
                    );
                    self.sync_to_declaration();
                }
                TokenKind::Keyword(Keyword::Invariant) | TokenKind::Keyword(Keyword::Old) => {
                    let span = self.current().span;
                    let message = if kind.is_keyword(Keyword::Invariant) {
                        "`invariant` is only allowed in struct declarations or at the start of a `while` body"
                    } else {
                        "`old(...)` is only allowed in `ensures` clauses"
                    };
                    self.diagnostic(DiagnosticCode::RESERVED_CONTRACT_KEYWORD, message, span);
                    self.sync_to_declaration();
                }
                _ => {
                    self.unexpected("an import, function or test declaration");
                    self.sync_to_declaration();
                }
            }
            if self.pos == before && !self.at_eof() {
                // Guarantee forward progress even if recovery did not consume.
                self.bump();
            }
        }

        let module_end = self.make_span(
            module_start.start(),
            self.current().span.end().max(module_start.end()),
        );
        Module {
            imports,
            structs,
            enums,
            traits,
            impls,
            functions,
            tests,
            span: module_end,
        }
    }

    fn parse_import(&mut self) -> Option<Import> {
        let start = self.bump().span;
        if !matches!(self.current().kind, TokenKind::Identifier(_)) {
            self.unexpected("an import path");
            self.sync_to_line_end();
            return None;
        }
        let first = self.expect_identifier("an import path segment");
        let mut path = vec![first];
        while self.eat(&TokenKind::Dot).is_some() {
            path.push(self.expect_identifier("an import path segment"));
        }
        let end = path.last().map(|ident| ident.span).unwrap_or(start);
        self.expect_statement_newline("after import path");
        Some(Import {
            span: self.join(start, end),
            path,
        })
    }

    /// Returns whether the tokens at `offset` spell a contextual
    /// `resource` declaration head (`resource Name:`; ADR-021). `resource`
    /// is an ordinary identifier everywhere else, so a struct, function,
    /// parameter or local actually named `resource` keeps its meaning:
    /// only the declaration position with this exact head is special.
    fn at_resource_declaration(&self, offset: usize) -> bool {
        matches!(&self.peek(offset).kind, TokenKind::Identifier(name) if name == "resource")
            && matches!(self.peek(offset + 1).kind, TokenKind::Identifier(_))
            && matches!(self.peek(offset + 2).kind, TokenKind::Colon)
    }

    fn parse_struct(&mut self, is_pub: bool, start: SourceSpan, is_resource: bool) -> StructDecl {
        if is_resource {
            // `resource` is a contextual identifier, not a keyword.
            self.bump();
        } else {
            self.expect_keyword(Keyword::Struct);
        }
        let name = self.expect_identifier("a struct name");
        let (type_params, type_param_bounds) = if is_resource {
            (Vec::new(), Vec::new())
        } else {
            self.parse_type_params()
        };
        self.expect_kind(&TokenKind::Colon, "`:` before struct body");
        let mut fields = Vec::new();
        let mut invariants = Vec::new();
        let mut methods = Vec::new();
        if self.eat(&TokenKind::Newline).is_none() {
            let span = self.current().span;
            self.diagnostic(
                DiagnosticCode::EXPECTED_BLOCK,
                "expected a newline and indented struct body after `:`",
                span,
            );
            return StructDecl {
                type_params,
                type_param_bounds,
                is_pub,
                is_resource,
                name: name.clone(),
                fields,
                invariants,
                methods,
                span: self.join(start, name.span),
            };
        }
        let Some(indent) = self.eat(&TokenKind::Indent) else {
            let span = self.current().span;
            self.diagnostic(
                DiagnosticCode::EXPECTED_BLOCK,
                "expected an indented struct body after `:`",
                span,
            );
            return StructDecl {
                type_params,
                type_param_bounds,
                is_pub,
                is_resource,
                name: name.clone(),
                fields,
                invariants,
                methods,
                span: self.join(start, name.span),
            };
        };
        let mut end = indent.span;
        while !self.at_eof() && !self.check(&TokenKind::Dedent) {
            let before = self.pos;
            if self.check(&TokenKind::Newline) {
                self.bump();
                continue;
            }
            let kind = self.current().kind.clone();
            match kind {
                TokenKind::Keyword(Keyword::Invariant) => {
                    let clause = self.parse_invariant_clause();
                    end = clause.span;
                    invariants.push(clause);
                }
                TokenKind::Keyword(Keyword::Fn) => {
                    let method = self.parse_method(false, self.current().span);
                    end = method.span;
                    methods.push(method);
                }
                TokenKind::Keyword(Keyword::Pub)
                    if matches!(self.peek(1).kind, TokenKind::Keyword(Keyword::Fn)) =>
                {
                    let pub_span = self.bump().span;
                    let method = self.parse_method(true, pub_span);
                    end = method.span;
                    methods.push(method);
                }
                TokenKind::Identifier(_) => {
                    let field_name = self.expect_identifier("a field name");
                    self.expect_kind(&TokenKind::Colon, "`:` after field name");
                    let ty = self.parse_type_expr();
                    let default = if self.eat(&TokenKind::Eq).is_some() {
                        Some(self.parse_expr())
                    } else {
                        None
                    };
                    let span = self.join(field_name.span, ty.span);
                    self.expect_statement_newline("after struct field");
                    fields.push(Field {
                        name: field_name,
                        ty,
                        default,
                        span,
                    });
                    end = span;
                }
                _ => {
                    let span = self.current().span;
                    self.error_here(
                        DiagnosticCode::SYNTAX_ERROR,
                        "expected a struct field, invariant or method",
                    );
                    self.sync_to_line_end();
                    end = span;
                }
            }
            if self.pos == before && !self.at_eof() && !self.check(&TokenKind::Dedent) {
                self.bump();
            }
        }
        if self.check(&TokenKind::Dedent) {
            self.bump();
        }
        StructDecl {
            type_params,
            type_param_bounds,
            is_pub,
            is_resource,
            name: name.clone(),
            fields,
            invariants,
            methods,
            span: self.join(start, end),
        }
    }

    fn parse_enum(&mut self, is_pub: bool, start: SourceSpan) -> EnumDecl {
        self.expect_keyword(Keyword::Enum);
        let name = self.expect_identifier("an enum name");
        let (type_params, type_param_bounds) = self.parse_type_params();
        self.expect_kind(&TokenKind::Colon, "`:` before enum body");
        let mut variants = Vec::new();
        if self.eat(&TokenKind::Newline).is_none() {
            let span = self.current().span;
            self.diagnostic(
                DiagnosticCode::EXPECTED_BLOCK,
                "expected a newline and indented enum body after `:`",
                span,
            );
            return EnumDecl {
                type_params,
                type_param_bounds,
                is_pub,
                name: name.clone(),
                variants,
                span: self.join(start, name.span),
            };
        }
        let Some(indent) = self.eat(&TokenKind::Indent) else {
            let span = self.current().span;
            self.diagnostic(
                DiagnosticCode::EXPECTED_BLOCK,
                "expected an indented enum body after `:`",
                span,
            );
            return EnumDecl {
                type_params,
                type_param_bounds,
                is_pub,
                name: name.clone(),
                variants,
                span: self.join(start, name.span),
            };
        };
        let mut end = indent.span;
        let body_diagnostics = self.diagnostics.len();
        while !self.at_eof() && !self.check(&TokenKind::Dedent) {
            let before = self.pos;
            if self.check(&TokenKind::Newline) {
                self.bump();
                continue;
            }
            match self.current().kind.clone() {
                TokenKind::Identifier(_) => {
                    let variant_name = self.expect_identifier("an enum variant");
                    let mut span_end = variant_name.span;
                    let mut payload = Vec::new();
                    if self.eat(&TokenKind::LParen).is_some() {
                        if !self.check(&TokenKind::RParen) {
                            loop {
                                let ty = self.parse_type_expr();
                                span_end = ty.span;
                                payload.push(ty);
                                if self.eat(&TokenKind::Comma).is_none() {
                                    break;
                                }
                            }
                        }
                        if let Some(close) =
                            self.expect_kind(&TokenKind::RParen, "`)` after enum variant payload")
                        {
                            span_end = close.span;
                        }
                    }
                    let mut discriminant = None;
                    let mut discriminant_span = None;
                    if self.eat(&TokenKind::Eq).is_some() {
                        let (value, found_span) = self.parse_discriminant();
                        discriminant = value;
                        discriminant_span = found_span;
                        if let Some(span) = found_span {
                            span_end = span;
                        }
                    }
                    let span = self.join(variant_name.span, span_end);
                    self.expect_statement_newline("after enum variant");
                    variants.push(EnumVariant {
                        name: variant_name,
                        payload,
                        discriminant,
                        discriminant_span,
                        span,
                    });
                    end = span;
                }
                _ => {
                    let span = self.current().span;
                    self.error_here(DiagnosticCode::SYNTAX_ERROR, "expected an enum variant");
                    self.sync_to_line_end();
                    end = span;
                }
            }
            if self.pos == before && !self.at_eof() && !self.check(&TokenKind::Dedent) {
                self.bump();
            }
        }
        if variants.is_empty() && self.diagnostics.len() == body_diagnostics {
            let span = self.current().span;
            self.error_here(DiagnosticCode::SYNTAX_ERROR, "expected an enum variant");
            end = span;
        }
        if self.check(&TokenKind::Dedent) {
            self.bump();
        }
        EnumDecl {
            type_params,
            type_param_bounds,
            is_pub,
            name: name.clone(),
            variants,
            span: self.join(start, end),
        }
    }

    fn parse_trait(&mut self, is_pub: bool, start: SourceSpan) -> TraitDecl {
        self.expect_keyword(Keyword::Trait);
        let name = self.expect_identifier("a trait name");
        let (type_params, type_param_bounds) = self.parse_type_params();
        let mut supertraits = Vec::new();
        let mut tail = name.span;
        if self.eat_keyword(Keyword::Extends).is_some() {
            loop {
                let supertrait = self.parse_type_expr();
                tail = supertrait.span;
                supertraits.push(supertrait);
                if self.eat(&TokenKind::Plus).is_none() {
                    break;
                }
            }
        }
        self.expect_kind(&TokenKind::Colon, "`:` before trait body");
        let mut methods = Vec::new();
        if self.eat(&TokenKind::Newline).is_none() {
            let span = self.current().span;
            self.diagnostic(
                DiagnosticCode::EXPECTED_BLOCK,
                "expected a newline and indented trait body after `:`",
                span,
            );
            return TraitDecl {
                type_params,
                type_param_bounds,
                is_pub,
                name: name.clone(),
                supertraits,
                methods,
                span: self.join(start, tail),
            };
        }
        let Some(indent) = self.eat(&TokenKind::Indent) else {
            let span = self.current().span;
            self.diagnostic(
                DiagnosticCode::EXPECTED_BLOCK,
                "expected an indented trait body after `:`",
                span,
            );
            return TraitDecl {
                type_params,
                type_param_bounds,
                is_pub,
                name: name.clone(),
                supertraits,
                methods,
                span: self.join(start, tail),
            };
        };
        let mut end = indent.span;
        while !self.at_eof() && !self.check(&TokenKind::Dedent) {
            let before = self.pos;
            if self.check(&TokenKind::Newline) {
                self.bump();
                continue;
            }
            match self.current().kind.clone() {
                TokenKind::Keyword(Keyword::Fn) => {
                    let method = self.parse_trait_method();
                    end = method.span;
                    methods.push(method);
                }
                TokenKind::Keyword(Keyword::Requires) | TokenKind::Keyword(Keyword::Ensures) => {
                    let span = self.current().span;
                    self.diagnostic(
                        DiagnosticCode::CONTRACT_CLAUSE_PLACEMENT,
                        "trait method contract clauses must be indented under the method signature",
                        span,
                    );
                    self.sync_to_line_end();
                }
                _ => {
                    let span = self.current().span;
                    self.error_here(
                        DiagnosticCode::SYNTAX_ERROR,
                        "expected a trait method signature `fn name(self, ...)`",
                    );
                    self.sync_to_line_end();
                    end = span;
                }
            }
            if self.pos == before && !self.at_eof() && !self.check(&TokenKind::Dedent) {
                self.bump();
            }
        }
        if self.check(&TokenKind::Dedent) {
            self.bump();
        }
        TraitDecl {
            type_params,
            type_param_bounds,
            is_pub,
            name: name.clone(),
            supertraits,
            methods,
            span: self.join(start, end),
        }
    }

    fn parse_trait_method(&mut self) -> TraitMethod {
        let start = self
            .expect_keyword(Keyword::Fn)
            .map(|token| token.span)
            .unwrap_or_else(|| self.current().span);
        let name = self.expect_identifier("a trait method name");
        self.expect_kind(&TokenKind::LParen, "`(` after trait method name");
        let receiver = if self.check_keyword(Keyword::SelfParam) {
            let span = self.bump().span;
            Some(Receiver {
                mode: ReceiverMode::Value,
                span,
            })
        } else if self.check_keyword(Keyword::Mut)
            && matches!(self.peek(1).kind, TokenKind::Keyword(Keyword::SelfParam))
        {
            let mut_span = self.bump().span;
            let self_span = self.bump().span;
            Some(Receiver {
                mode: ReceiverMode::Mut,
                span: self.join(mut_span, self_span),
            })
        } else {
            None
        };
        let mut params = Vec::new();
        if receiver.is_some() {
            if self.eat(&TokenKind::Comma).is_some() {
                self.parse_params_tail(&mut params);
            } else {
                self.expect_kind(&TokenKind::RParen, "`)` after receiver");
            }
        } else {
            self.parse_params_tail(&mut params);
        }
        let return_type = if self.eat(&TokenKind::Arrow).is_some() {
            Some(self.parse_type_expr())
        } else {
            None
        };
        let mut end = return_type
            .as_ref()
            .map(|ty| ty.span)
            .or(receiver.map(|receiver| receiver.span))
            .unwrap_or(name.span);
        if let Some(colon) = self.eat(&TokenKind::Colon) {
            self.diagnostic(
                DiagnosticCode::SYNTAX_ERROR,
                "trait method signatures have no body and must not end with `:`",
                colon.span,
            );
            end = colon.span;
        }
        let mut contracts = Vec::new();
        if self.check(&TokenKind::Newline) {
            self.bump();
        }
        if self.check(&TokenKind::Indent) {
            let indent = self.bump();
            end = indent.span;
            let mut seen_ensures = false;
            while !self.at_eof() && !self.check(&TokenKind::Dedent) {
                let before = self.pos;
                if self.check(&TokenKind::Newline) {
                    self.bump();
                    continue;
                }
                match self.current().kind.clone() {
                    TokenKind::Keyword(Keyword::Requires) => {
                        if seen_ensures {
                            let span = self.current().span;
                            self.diagnostic(
                                DiagnosticCode::CONTRACT_CLAUSE_PLACEMENT,
                                "`requires` clauses must appear before any `ensures` clause",
                                span,
                            );
                        }
                        let clause = self.parse_contract_clause(ContractKind::Requires);
                        end = clause.span;
                        contracts.push(clause);
                    }
                    TokenKind::Keyword(Keyword::Ensures) => {
                        let clause = self.parse_contract_clause(ContractKind::Ensures);
                        end = clause.span;
                        contracts.push(clause);
                        seen_ensures = true;
                    }
                    _ => {
                        let span = self.current().span;
                        self.error_here(
                            DiagnosticCode::CONTRACT_CLAUSE_PLACEMENT,
                            "only `requires` and `ensures` clauses are allowed under a trait method signature",
                        );
                        self.sync_to_line_end();
                        end = span;
                    }
                }
                if self.pos == before && !self.at_eof() && !self.check(&TokenKind::Dedent) {
                    self.bump();
                }
            }
            if self.check(&TokenKind::Dedent) {
                self.bump();
            }
        }
        TraitMethod {
            name,
            receiver,
            params,
            return_type,
            contracts,
            span: self.join(start, end),
        }
    }

    fn parse_impl(&mut self, start: SourceSpan) -> ImplDecl {
        self.expect_keyword(Keyword::Impl);
        let (type_params, type_param_bounds) = self.parse_type_params();
        let trait_ref = self.parse_type_expr();
        if matches!(&self.current().kind, TokenKind::Identifier(name) if name == "for") {
            self.bump();
        } else {
            let span = self.current().span;
            self.diagnostic(
                DiagnosticCode::SYNTAX_ERROR,
                "expected `for` between the trait and implementing type",
                span,
            );
        }
        let target = self.parse_type_expr();
        self.expect_kind(&TokenKind::Colon, "`:` before trait implementation body");
        let mut methods = Vec::new();
        if self.eat(&TokenKind::Newline).is_none() {
            let span = self.current().span;
            self.diagnostic(
                DiagnosticCode::EXPECTED_BLOCK,
                "expected a newline and indented trait implementation body after `:`",
                span,
            );
            return ImplDecl {
                type_params,
                type_param_bounds,
                trait_ref,
                target,
                methods,
                span: self.join(start, self.current().span),
            };
        }
        let Some(indent) = self.eat(&TokenKind::Indent) else {
            let span = self.current().span;
            self.diagnostic(
                DiagnosticCode::EXPECTED_BLOCK,
                "expected an indented trait implementation body after `:`",
                span,
            );
            return ImplDecl {
                type_params,
                type_param_bounds,
                trait_ref,
                target,
                methods,
                span: self.join(start, self.current().span),
            };
        };
        let mut end = indent.span;
        while !self.at_eof() && !self.check(&TokenKind::Dedent) {
            let before = self.pos;
            if self.check(&TokenKind::Newline) {
                self.bump();
                continue;
            }
            match self.current().kind.clone() {
                TokenKind::Keyword(Keyword::Fn) => {
                    let method = self.parse_method(false, self.current().span);
                    end = method.span;
                    methods.push(method);
                }
                _ => {
                    let span = self.current().span;
                    self.error_here(
                        DiagnosticCode::SYNTAX_ERROR,
                        "expected a trait implementation method `fn name(self, ...)`",
                    );
                    self.sync_to_line_end();
                    end = span;
                }
            }
            if self.pos == before && !self.at_eof() && !self.check(&TokenKind::Dedent) {
                self.bump();
            }
        }
        if self.check(&TokenKind::Dedent) {
            self.bump();
        }
        ImplDecl {
            type_params,
            type_param_bounds,
            trait_ref,
            target,
            methods,
            span: self.join(start, end),
        }
    }

    /// Parses an explicit enum discriminant literal (`= INT`, ADR-012). A
    /// negative or non-integer token is `E1101` at that token; recovery
    /// consumes the offending token(s) so the variant line can finish.
    fn parse_discriminant(&mut self) -> (Option<u128>, Option<SourceSpan>) {
        let token = self.current().clone();
        match token.kind {
            TokenKind::Int(value) => {
                self.bump();
                (Some(value), Some(token.span))
            }
            TokenKind::Minus => {
                let span = token.span;
                self.bump();
                match self.current().kind.clone() {
                    TokenKind::Int(value) => {
                        let end = self.bump().span;
                        let span = self.join(span, end);
                        self.diagnostic(
                            DiagnosticCode::SYNTAX_ERROR,
                            format!(
                                "expected a non-negative integer discriminant, found `-{value}`"
                            ),
                            span,
                        );
                        (None, Some(span))
                    }
                    _ => {
                        self.diagnostic(
                            DiagnosticCode::SYNTAX_ERROR,
                            "expected a non-negative integer discriminant, found `-`",
                            span,
                        );
                        (None, Some(span))
                    }
                }
            }
            _ => {
                let found = token.kind.describe();
                let span = token.span;
                self.diagnostic(
                    DiagnosticCode::SYNTAX_ERROR,
                    format!("expected a non-negative integer discriminant, found `{found}`"),
                    span,
                );
                if !self.at_eof()
                    && !matches!(
                        self.current().kind,
                        TokenKind::Newline | TokenKind::Dedent | TokenKind::Indent
                    )
                {
                    self.bump();
                }
                (None, Some(span))
            }
        }
    }

    fn parse_invariant_clause(&mut self) -> InvariantClause {
        self.suppress_cascades = false;
        let start = self.bump().span;
        // Outcome selectors are `ensures`-only syntax (P3.32, ADR-025);
        // in an invariant they are one `E1101`, with the predicate still
        // parsed for bounded recovery.
        self.consume_rejected_result_selector(
            "`Result.<tag>:` outcome selectors are only allowed in `ensures` clauses",
        );
        let expr =
            if self.check(&TokenKind::Newline) || self.check(&TokenKind::Dedent) || self.at_eof() {
                let span = self.current().span;
                self.diagnostic(
                    DiagnosticCode::EXPECTED_EXPRESSION,
                    "expected an invariant predicate expression",
                    span,
                );
                let empty = self.make_span(span.start(), span.start());
                self.error_expression(empty)
            } else {
                self.parse_expr()
            };
        let span = self.clause_span(start, &expr);
        self.expect_statement_newline("after invariant clause");
        InvariantClause { expr, span }
    }

    /// The full span of a contract or invariant clause: from its keyword
    /// through the end of its predicate, including a closing delimiter of a
    /// grouping whose span the inner expression does not carry (for example
    /// the final `)` of `requires ((false))`). The inner expression span is
    /// unchanged, and trailing comments or the newline are excluded because
    /// they are consumed only after this span is taken.
    fn clause_span(&self, start: SourceSpan, expr: &Expr) -> SourceSpan {
        let mut end = expr.span;
        if let Some(previous) = self
            .pos
            .checked_sub(1)
            .and_then(|index| self.tokens.get(index))
            && matches!(previous.kind, TokenKind::RParen)
        {
            end = self.join(end, previous.span);
        }
        self.join(start, end)
    }

    fn parse_method(&mut self, is_pub: bool, start: SourceSpan) -> Function {
        self.expect_keyword(Keyword::Fn);
        let name = self.expect_identifier("a method name");
        self.expect_kind(&TokenKind::LParen, "`(` after method name");
        let receiver = if self.check_keyword(Keyword::SelfParam) {
            let span = self.bump().span;
            Some(Receiver {
                mode: ReceiverMode::Value,
                span,
            })
        } else if self.check_keyword(Keyword::Mut)
            && matches!(self.peek(1).kind, TokenKind::Keyword(Keyword::SelfParam))
        {
            let mut_span = self.bump().span;
            let self_span = self.bump().span;
            Some(Receiver {
                mode: ReceiverMode::Mut,
                span: self.join(mut_span, self_span),
            })
        } else {
            None
        };
        let mut params = Vec::new();
        if receiver.is_some() {
            if self.eat(&TokenKind::Comma).is_some() {
                self.parse_params_tail(&mut params);
            } else {
                self.expect_kind(&TokenKind::RParen, "`)` after receiver");
            }
        } else {
            self.parse_params_tail(&mut params);
        }
        let return_type = if self.eat(&TokenKind::Arrow).is_some() {
            Some(self.parse_type_expr())
        } else {
            None
        };
        self.expect_kind(&TokenKind::Colon, "`:` before method body");
        let (contracts, body) = self.parse_function_body();
        let end = body.span;
        Function {
            type_params: Vec::new(),
            type_param_bounds: Vec::new(),
            is_pub,
            name,
            params,
            return_type,
            receiver,
            contracts,
            body,
            span: self.join(start, end),
        }
    }

    fn parse_function(&mut self, is_pub: bool) -> Function {
        let start = if is_pub {
            let pub_span = self.bump().span;
            match self.expect_keyword(Keyword::Fn) {
                Some(_) => pub_span,
                None => pub_span,
            }
        } else {
            match self.expect_keyword(Keyword::Fn) {
                Some(token) => token.span,
                None => self.current().span,
            }
        };
        let name = self.expect_identifier("a function name");
        let (type_params, type_param_bounds) = self.parse_type_params();
        let params = self.parse_params();
        let return_type = if self.eat(&TokenKind::Arrow).is_some() {
            Some(self.parse_type_expr())
        } else {
            None
        };
        self.expect_kind(&TokenKind::Colon, "`:` before function body");
        let (contracts, body) = self.parse_function_body();
        let end = body.span;
        Function {
            type_params,
            type_param_bounds,
            is_pub,
            name,
            params,
            return_type,
            receiver: None,
            contracts,
            body,
            span: self.join(start, end),
        }
    }

    fn parse_type_params(&mut self) -> (Vec<Ident>, Vec<Vec<TypeExpr>>) {
        let mut params = Vec::new();
        let mut bounds = Vec::new();
        if self.eat(&TokenKind::LBracket).is_none() {
            return (params, bounds);
        }
        loop {
            if !matches!(self.current().kind, TokenKind::Identifier(_)) {
                self.unexpected("a type parameter name");
                if self.eat(&TokenKind::Comma).is_some() {
                    continue;
                }
                break;
            }
            let name = self.expect_identifier("a type parameter name");
            let mut param_bounds = Vec::new();
            if self.eat(&TokenKind::Colon).is_some() {
                loop {
                    param_bounds.push(self.parse_type_expr());
                    if self.eat(&TokenKind::Plus).is_none() {
                        break;
                    }
                }
            }
            params.push(name);
            bounds.push(param_bounds);
            if self.eat(&TokenKind::Comma).is_none() {
                break;
            }
        }
        self.expect_kind(&TokenKind::RBracket, "`]` after type parameters");
        (params, bounds)
    }

    fn parse_params(&mut self) -> Vec<Param> {
        let mut params = Vec::new();
        let Some(_open) = self.expect_kind(&TokenKind::LParen, "`(` after function name") else {
            return params;
        };
        self.parse_params_tail(&mut params);
        params
    }

    fn parse_params_tail(&mut self, params: &mut Vec<Param>) {
        if self.eat(&TokenKind::RParen).is_some() {
            return;
        }
        loop {
            if self.at_eof()
                || matches!(self.current().kind, TokenKind::Newline | TokenKind::Dedent)
            {
                self.unexpected("parameter or `)`");
                break;
            }
            let before = self.pos;
            // Parameter ownership modes (P3.01): `mut x: T` uses the `mut`
            // keyword; `take x: T` is contextual so an ordinary parameter
            // literally named `take` (`take: T`) and a `take` parameter
            // named `take` (`take take: T`) both remain unambiguous.
            let mut mode = ParamMode::Read;
            let mut mode_span: Option<SourceSpan> = None;
            if self.check_keyword(Keyword::Mut) {
                mode_span = Some(self.bump().span);
                mode = ParamMode::Mut;
            } else if matches!(&self.current().kind, TokenKind::Identifier(name) if name == "take")
                && matches!(self.peek(1).kind, TokenKind::Identifier(_))
            {
                mode_span = Some(self.bump().span);
                mode = ParamMode::Take;
            }
            let name = self.expect_identifier("a parameter name");
            self.expect_kind(&TokenKind::Colon, "`:` and a parameter type");
            let ty = self.parse_type_expr();
            let span = match mode_span {
                Some(start) => self.join(start, ty.span),
                None => self.join(name.span, ty.span),
            };
            params.push(Param {
                name,
                mode,
                ty,
                span,
            });
            if self.eat(&TokenKind::Comma).is_some() {
                if self.check(&TokenKind::RParen) {
                    let span = self.current().span;
                    self.diagnostic(
                        DiagnosticCode::SYNTAX_ERROR,
                        "trailing comma in parameter list is not allowed",
                        span,
                    );
                    self.bump();
                    return;
                }
                if self.pos == before {
                    self.bump();
                }
                continue;
            }
            if self.eat(&TokenKind::RParen).is_some() {
                return;
            }
            if self.at_eof()
                || matches!(self.current().kind, TokenKind::Newline | TokenKind::Dedent)
            {
                self.unexpected("`)` after parameters");
                return;
            }
            self.unexpected("`,` or `)` after parameter");
            if self.pos == before {
                self.bump();
            }
        }
        if self.eat(&TokenKind::RParen).is_none()
            && !self.at_eof()
            && !self.check(&TokenKind::Newline)
        {
            self.sync_to_line_end();
        }
    }

    pub(crate) fn parse_type_expr(&mut self) -> TypeExpr {
        if self.check(&TokenKind::LBracket) {
            // Cascade suppression for an over-deep array type is scoped to
            // this outermost type: unwinding the enclosing levels may need
            // it, but later fields/statements must report their own errors.
            let outermost = self.type_nesting == 0;
            let saved_suppress_cascades = self.suppress_cascades;
            if self.type_nesting >= MAX_NESTING_DEPTH {
                let span = self.current().span;
                self.report_nesting_limit(span, "array type");
                self.suppress_cascades = true;
                self.skip_array_type();
                return TypeExpr::new(Ident::new("<error>", span));
            }
            let open = self.eat(&TokenKind::LBracket).expect("checked `[`");
            self.type_nesting += 1;
            let element = self.parse_type_expr();
            self.type_nesting -= 1;
            self.expect_kind(
                &TokenKind::Semicolon,
                "`;` between array element type and length",
            );
            let length = self.expect_array_length();
            let close = self.expect_kind(&TokenKind::RBracket, "`]` after array type");
            let end = close.map(|token| token.span).unwrap_or(element.span);
            let span = self.join(open.span, end);
            let name = Ident::new("[]", span);
            let ty = TypeExpr::array(name, element, length, span);
            if outermost {
                self.suppress_cascades = saved_suppress_cascades;
            }
            return ty;
        }
        let first = self.expect_identifier("a type name");
        let (qualifier, ident) = if self.eat(&TokenKind::Dot).is_some() {
            let second = self.expect_identifier("a type name after `.`");
            let ident = Ident::new(second.name, self.join(first.span, second.span));
            (Some(first), ident)
        } else {
            (None, first)
        };
        if self.check(&TokenKind::LBracket) {
            // Bracket type application `Option[T]`/`Result[T, E]`
            // (P3.08/P3.09, ADR-016): a named type followed by `[` can
            // only be an application here.
            // It shares the array-type nesting budget, so deeply nested
            // applications report `E1108` once and recover at the matching
            // `]` instead of recursing without bound.
            let outermost = self.type_nesting == 0;
            let saved_suppress_cascades = self.suppress_cascades;
            if self.type_nesting >= MAX_NESTING_DEPTH {
                let span = self.current().span;
                self.report_nesting_limit(span, "type application");
                self.suppress_cascades = true;
                self.skip_array_type();
                if outermost {
                    self.suppress_cascades = saved_suppress_cascades;
                }
                return TypeExpr::new(Ident::new("<error>", span));
            }
            let open = self.bump();
            self.type_nesting += 1;
            let mut args = Vec::new();
            if !self.check(&TokenKind::RBracket) {
                loop {
                    args.push(self.parse_type_expr());
                    if self.eat(&TokenKind::Comma).is_some() {
                        if self.check(&TokenKind::RBracket) {
                            let span = self.current().span;
                            self.diagnostic(
                                DiagnosticCode::SYNTAX_ERROR,
                                "trailing comma in type argument list is not allowed",
                                span,
                            );
                            break;
                        }
                        continue;
                    }
                    break;
                }
            }
            self.type_nesting -= 1;
            let close = self.expect_kind(&TokenKind::RBracket, "`]` after type arguments");
            let end = close
                .map(|token| token.span)
                .unwrap_or_else(|| args.last().map(|arg| arg.span).unwrap_or(open.span));
            let span = self.join(ident.span, end);
            let mut ty = TypeExpr::application(ident, args, span);
            ty.qualifier = qualifier;
            if outermost {
                self.suppress_cascades = saved_suppress_cascades;
            }
            return ty;
        }
        let mut ty = TypeExpr::new(ident);
        ty.qualifier = qualifier;
        ty
    }

    /// Skips one bracket-balanced array type starting at `[` without
    /// recursing, so excess nesting recovers at the matching `]` and the
    /// enclosing type levels (and the rest of the line) can still be parsed.
    fn skip_array_type(&mut self) {
        let mut depth = 0usize;
        while !self.at_eof() {
            match self.current().kind {
                TokenKind::LBracket => {
                    depth += 1;
                    self.bump();
                }
                TokenKind::RBracket => {
                    depth = depth.saturating_sub(1);
                    self.bump();
                    if depth == 0 {
                        break;
                    }
                }
                TokenKind::Newline | TokenKind::Dedent | TokenKind::Indent => break,
                _ => {
                    self.bump();
                }
            }
        }
    }

    fn expect_array_length(&mut self) -> usize {
        let token = self.current().clone();
        match token.kind {
            TokenKind::Int(value) => {
                self.bump();
                match usize::try_from(value) {
                    Ok(length) => length,
                    Err(_) => {
                        self.diagnostic(
                            DiagnosticCode::LITERAL_OUT_OF_RANGE,
                            "array length is too large for this target",
                            token.span,
                        );
                        1
                    }
                }
            }
            _ => {
                self.unexpected("a non-negative integer array length");
                1
            }
        }
    }

    fn parse_test(&mut self) -> Test {
        let start = match self.expect_keyword(Keyword::Test) {
            Some(token) => token.span,
            None => self.current().span,
        };
        let kind = self.current().kind.clone();
        let (name, name_span) = match kind {
            TokenKind::String(value) => {
                let span = self.current().span;
                self.bump();
                (value, span)
            }
            _ => {
                let span = self.current().span;
                self.unexpected("a string test name");
                if !self.at_eof()
                    && !matches!(self.current().kind, TokenKind::Newline | TokenKind::Dedent)
                {
                    self.bump();
                }
                (String::new(), span)
            }
        };
        self.expect_kind(&TokenKind::Colon, "`:` before test body");
        let body = self.parse_block();
        let end = body.span;
        Test {
            name,
            name_span,
            body,
            span: self.join(start, end),
        }
    }

    fn parse_block(&mut self) -> Block {
        if self.block_nesting >= MAX_NESTING_DEPTH {
            return self.recover_from_block_nesting_limit();
        }
        self.block_nesting += 1;
        let block = self.parse_block_inner();
        self.block_nesting -= 1;
        block
    }

    /// Shared bounded recovery for an over-deep block, whether from an
    /// `if`/`else`, a `while` loop, or another counted block: report one
    /// `E1108` and jump to EOF so enclosing parsers unwind without a
    /// cascade of further block diagnostics.
    fn recover_from_block_nesting_limit(&mut self) -> Block {
        let span = self.current().span;
        self.report_nesting_limit(span, "block");
        self.pos = self.tokens.len().saturating_sub(1);
        let empty = self.make_span(span.start(), span.start());
        Block {
            statements: Vec::new(),
            span: empty,
        }
    }

    fn parse_block_inner(&mut self) -> Block {
        if self.eat(&TokenKind::Newline).is_some() {
            if let Some(indent) = self.eat(&TokenKind::Indent) {
                let mut statements = Vec::new();
                let mut end = indent.span;
                while !self.at_eof() && !self.check(&TokenKind::Dedent) {
                    let before = self.pos;
                    if self.check(&TokenKind::Newline) {
                        self.bump();
                        continue;
                    }
                    let statement = self.parse_statement();
                    end = statement.span;
                    statements.push(statement);
                    if self.pos == before && !self.at_eof() && !self.check(&TokenKind::Dedent) {
                        self.bump();
                    }
                }
                if self.check(&TokenKind::Dedent) {
                    self.bump();
                }
                let span = if statements.is_empty() {
                    indent.span
                } else {
                    self.make_span(indent.span.start(), end.end())
                };
                Block { statements, span }
            } else {
                let span = self.current().span;
                self.diagnostic(
                    DiagnosticCode::EXPECTED_BLOCK,
                    "expected an indented block after `:` (use four spaces per indentation level)",
                    span,
                );
                Block {
                    statements: Vec::new(),
                    span: self.make_span(span.start(), span.start()),
                }
            }
        } else {
            let span = self.current().span;
            self.diagnostic(
                DiagnosticCode::EXPECTED_BLOCK,
                "expected a newline and indented block after `:`",
                span,
            );
            Block {
                statements: Vec::new(),
                span: self.make_span(span.start(), span.start()),
            }
        }
    }

    fn parse_function_body(&mut self) -> (Vec<ContractClause>, Block) {
        if self.eat(&TokenKind::Newline).is_none() {
            let span = self.current().span;
            self.diagnostic(
                DiagnosticCode::EXPECTED_BLOCK,
                "expected a newline and indented block after `:`",
                span,
            );
            return (
                Vec::new(),
                Block {
                    statements: Vec::new(),
                    span: self.make_span(span.start(), span.start()),
                },
            );
        }
        let Some(indent) = self.eat(&TokenKind::Indent) else {
            let span = self.current().span;
            self.diagnostic(
                DiagnosticCode::EXPECTED_BLOCK,
                "expected an indented block after `:` (use four spaces per indentation level)",
                span,
            );
            return (
                Vec::new(),
                Block {
                    statements: Vec::new(),
                    span: self.make_span(span.start(), span.start()),
                },
            );
        };

        let mut contracts = Vec::new();
        let mut statements = Vec::new();
        let mut seen_statement = false;
        let mut seen_ensures = false;
        let mut end = indent.span;

        while !self.at_eof() && !self.check(&TokenKind::Dedent) {
            let before = self.pos;
            if self.check(&TokenKind::Newline) {
                self.bump();
                continue;
            }
            let kind = self.current().kind.clone();
            match kind {
                TokenKind::Keyword(Keyword::Requires) => {
                    if seen_statement || seen_ensures {
                        let span = self.current().span;
                        self.diagnostic(
                            DiagnosticCode::CONTRACT_CLAUSE_PLACEMENT,
                            "`requires` clauses must appear before any `ensures` clause and before body statements",
                            span,
                        );
                    }
                    let clause = self.parse_contract_clause(ContractKind::Requires);
                    end = clause.span;
                    contracts.push(clause);
                }
                TokenKind::Keyword(Keyword::Ensures) => {
                    if seen_statement {
                        let span = self.current().span;
                        self.diagnostic(
                            DiagnosticCode::CONTRACT_CLAUSE_PLACEMENT,
                            "`ensures` clauses must appear before body statements",
                            span,
                        );
                    }
                    let clause = self.parse_contract_clause(ContractKind::Ensures);
                    end = clause.span;
                    contracts.push(clause);
                    seen_ensures = true;
                }
                TokenKind::Keyword(Keyword::Invariant) | TokenKind::Keyword(Keyword::Old) => {
                    let span = self.current().span;
                    let message = if kind.is_keyword(Keyword::Invariant) {
                        "`invariant` is only allowed in struct declarations or at the start of a `while` body"
                    } else {
                        "`old(...)` is only allowed in `ensures` clauses"
                    };
                    self.diagnostic(DiagnosticCode::RESERVED_CONTRACT_KEYWORD, message, span);
                    self.bump();
                    self.sync_to_line_end();
                }
                _ => {
                    let statement = self.parse_statement();
                    end = statement.span;
                    statements.push(statement);
                    seen_statement = true;
                }
            }
            if self.pos == before && !self.at_eof() && !self.check(&TokenKind::Dedent) {
                self.bump();
            }
        }
        if self.check(&TokenKind::Dedent) {
            self.bump();
        }
        let span = if contracts.is_empty() && statements.is_empty() {
            indent.span
        } else {
            self.make_span(indent.span.start(), end.end())
        };
        (contracts, Block { statements, span })
    }

    /// Returns whether the tokens at the current position spell an
    /// outcome selector head `Result.<identifier>:` (P3.32, ADR-025).
    /// Only this exact shape is contextual selector syntax; every other
    /// `Result.`-headed form (a constructor call such as
    /// `Result.Ok(value)`, a unit variant, a member comparison) is an
    /// ordinary expression and is parsed as one.
    fn at_result_selector(&self) -> bool {
        matches!(&self.peek(0).kind, TokenKind::Identifier(name) if name == "Result")
            && matches!(self.peek(1).kind, TokenKind::Dot)
            && matches!(self.peek(2).kind, TokenKind::Identifier(_))
            && matches!(self.peek(3).kind, TokenKind::Colon)
    }

    /// Returns the offset of the closing `)` when the tokens at the
    /// current position spell a payload pattern `Result.<tag>(...):`
    /// (P3.32, ADR-025): a selector head whose tag is followed by a
    /// parenthesised payload and a colon. Selectors never bind a
    /// payload, so this shape is rejected with `E1101` instead of
    /// being read as a constructor call followed by a stray colon.
    /// A call in an ordinary predicate (`Result.Ok(5) == result`)
    /// never matches because no colon follows its closing paren.
    fn result_payload_pattern_close(&self) -> Option<usize> {
        if !matches!(&self.peek(0).kind, TokenKind::Identifier(name) if name == "Result")
            || !matches!(self.peek(1).kind, TokenKind::Dot)
            || !matches!(self.peek(2).kind, TokenKind::Identifier(_))
            || !matches!(self.peek(3).kind, TokenKind::LParen)
        {
            return None;
        }
        let mut depth = 0usize;
        for offset in 3..self.tokens.len() {
            match &self.peek(offset).kind {
                TokenKind::LParen => depth += 1,
                TokenKind::RParen => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return matches!(self.peek(offset + 1).kind, TokenKind::Colon)
                            .then_some(offset);
                    }
                }
                TokenKind::Eof => return None,
                _ => {}
            }
        }
        None
    }

    /// The tag spelling at the current selector head, for diagnostics.
    fn result_selector_tag_name(&self) -> String {
        match &self.peek(2).kind {
            TokenKind::Identifier(name) => name.clone(),
            _ => "<error>".to_owned(),
        }
    }

    /// Consumes a `Result.<tag>:` selector head at the current position
    /// and returns it as metadata (span from `Result` through the tag,
    /// excluding the colon). The tag spelling is preserved verbatim,
    /// including unknown tags: rejecting those is the checker's `E2027`
    /// job, after the parser's syntax errors (such as a missing
    /// predicate) have taken priority.
    fn eat_result_selector(&mut self) -> Option<ResultSelector> {
        if !self.at_result_selector() {
            return None;
        }
        let result = self.bump();
        self.bump();
        let tag_token = self.bump();
        self.bump();
        let (name, tag_span) = match tag_token.kind.clone() {
            TokenKind::Identifier(name) => (name, tag_token.span),
            _ => ("<error>".to_owned(), tag_token.span),
        };
        Some(ResultSelector {
            span: self.join(result.span, tag_span),
            tag: Ident::new(name, tag_span),
        })
    }

    /// Consumes and rejects a selector head (plain or payload pattern)
    /// at the current position with one `E1101` diagnostic, leaving the
    /// following predicate to be parsed for bounded recovery. Returns
    /// whether a selector head was consumed.
    fn consume_rejected_result_selector(&mut self, message: impl Into<String>) -> bool {
        let message = message.into();
        if let Some(selector) = self.eat_result_selector() {
            self.diagnostic(DiagnosticCode::SYNTAX_ERROR, message, selector.span);
            return true;
        }
        let Some(close_offset) = self.result_payload_pattern_close() else {
            return false;
        };
        let start = self.current().span;
        let mut end = start;
        for _ in 0..=close_offset {
            end = self.bump().span;
        }
        self.bump();
        self.diagnostic(DiagnosticCode::SYNTAX_ERROR, message, self.join(start, end));
        true
    }

    fn parse_contract_clause(&mut self, kind: ContractKind) -> ContractClause {
        self.suppress_cascades = false;
        let start = self.bump().span;
        // Outcome selectors (P3.32, ADR-025) are `ensures`-only syntax:
        // consuming one here leaves the missing-predicate check below
        // (`E1104`) in priority over any later `E2027` tag/return-type
        // rejection, exactly as ADR-025 specifies.
        let mut selector = None;
        match kind {
            ContractKind::Ensures => {
                if self.result_payload_pattern_close().is_some() {
                    self.consume_rejected_result_selector(format!(
                        "`Result.{tag}:` selectors never bind a payload; write \
                         `Result.{tag}:` before the predicate with no payload pattern",
                        tag = self.result_selector_tag_name(),
                    ));
                } else {
                    selector = self.eat_result_selector();
                }
            }
            ContractKind::Requires => {
                self.consume_rejected_result_selector(
                    "`Result.<tag>:` outcome selectors are only allowed in `ensures` clauses",
                );
            }
        }
        let expr =
            if self.check(&TokenKind::Newline) || self.check(&TokenKind::Dedent) || self.at_eof() {
                let span = self.current().span;
                self.diagnostic(
                    DiagnosticCode::EXPECTED_EXPRESSION,
                    "expected a contract predicate expression",
                    span,
                );
                let empty = self.make_span(span.start(), span.start());
                self.error_expression(empty)
            } else {
                self.parse_expr()
            };
        let span = self.clause_span(start, &expr);
        self.expect_statement_newline("after contract clause");
        ContractClause {
            kind,
            selector,
            expr,
            span,
        }
    }

    fn parse_statement(&mut self) -> Stmt {
        self.suppress_cascades = false;
        let kind = self.current().kind.clone();
        match kind {
            TokenKind::Keyword(Keyword::Let) | TokenKind::Keyword(Keyword::Var) => {
                self.parse_binding()
            }
            TokenKind::Keyword(Keyword::Return) => self.parse_return(),
            TokenKind::Keyword(Keyword::Assert) => self.parse_assert(),
            TokenKind::Keyword(Keyword::If) => self.parse_if(),
            TokenKind::Keyword(Keyword::Match) => self.parse_match(),
            TokenKind::Keyword(Keyword::While) => self.parse_while(),
            TokenKind::Keyword(Keyword::Break) => {
                let token = self.bump();
                self.expect_statement_newline("after `break`");
                Stmt {
                    kind: StmtKind::Break,
                    span: token.span,
                }
            }
            TokenKind::Keyword(Keyword::Continue) => {
                let token = self.bump();
                self.expect_statement_newline("after `continue`");
                Stmt {
                    kind: StmtKind::Continue,
                    span: token.span,
                }
            }
            TokenKind::Keyword(Keyword::Import)
            | TokenKind::Keyword(Keyword::Pub)
            | TokenKind::Keyword(Keyword::Fn)
            | TokenKind::Keyword(Keyword::Test)
            | TokenKind::Keyword(Keyword::Struct)
            | TokenKind::Keyword(Keyword::Enum)
            | TokenKind::Keyword(Keyword::Trait)
            | TokenKind::Keyword(Keyword::Impl) => {
                let span = self.current().span;
                self.error_here(
                    DiagnosticCode::SYNTAX_ERROR,
                    "declarations are only allowed at the top level of a module",
                );
                self.sync_to_line_end();
                Stmt {
                    kind: StmtKind::Expr(Expr::new(
                        ExprKind::BoolLit(false),
                        self.make_span(span.start(), span.start()),
                    )),
                    span,
                }
            }
            TokenKind::Keyword(Keyword::Requires) | TokenKind::Keyword(Keyword::Ensures) => {
                let span = self.current().span;
                self.diagnostic(
                    DiagnosticCode::CONTRACT_CLAUSE_PLACEMENT,
                    "contract clauses are only allowed at the start of a function body",
                    span,
                );
                self.sync_to_line_end();
                Stmt {
                    kind: StmtKind::Expr(Expr::new(
                        ExprKind::BoolLit(false),
                        self.make_span(span.start(), span.start()),
                    )),
                    span,
                }
            }
            TokenKind::Keyword(Keyword::Invariant) => {
                let span = self.current().span;
                self.diagnostic(
                    DiagnosticCode::RESERVED_CONTRACT_KEYWORD,
                    "`invariant` is only allowed in struct declarations or at the start of a `while` body",
                    span,
                );
                self.sync_to_line_end();
                Stmt {
                    kind: StmtKind::Expr(Expr::new(
                        ExprKind::BoolLit(false),
                        self.make_span(span.start(), span.start()),
                    )),
                    span,
                }
            }
            TokenKind::Keyword(Keyword::Case) => {
                let span = self.current().span;
                self.diagnostic(
                    DiagnosticCode::SYNTAX_ERROR,
                    "`case` arms are only allowed directly inside a `match` statement",
                    span,
                );
                self.sync_to_line_end();
                Stmt {
                    kind: StmtKind::Expr(Expr::new(
                        ExprKind::BoolLit(false),
                        self.make_span(span.start(), span.start()),
                    )),
                    span,
                }
            }
            TokenKind::Identifier(name)
                if name == "with" && matches!(self.peek(1).kind, TokenKind::Identifier(_)) =>
            {
                self.parse_with()
            }
            TokenKind::Identifier(name) if name == "for" && self.is_for_header() => {
                self.parse_for()
            }
            TokenKind::Identifier(_) if self.statement_has_top_level_assignment() => {
                self.parse_assignment()
            }
            TokenKind::Keyword(Keyword::SelfParam) if self.statement_has_top_level_assignment() => {
                self.parse_assignment()
            }
            TokenKind::Dedent | TokenKind::Eof => {
                let span = self.current().span;
                self.unexpected("a statement");
                Stmt {
                    kind: StmtKind::Continue,
                    span,
                }
            }
            _ => self.parse_expression_statement(),
        }
    }

    fn parse_binding(&mut self) -> Stmt {
        let keyword = self.bump();
        let mutable = keyword.kind.is_keyword(Keyword::Var);
        let name = self.expect_identifier("a binding name");
        let ty = if self.eat(&TokenKind::Colon).is_some() {
            Some(self.parse_type_expr())
        } else {
            None
        };
        let mut end = ty.as_ref().map(|ty| ty.span).unwrap_or(name.span);
        let value = if self.eat(&TokenKind::Eq).is_some() {
            let value = self.parse_expr();
            end = value.span;
            Some(value)
        } else if mutable && ty.is_some() {
            None
        } else {
            self.unexpected("`=` and an initializer expression");
            self.sync_to_line_end();
            Some(Expr::new(
                ExprKind::BoolLit(false),
                self.make_span(end.end(), end.end()),
            ))
        };
        self.expect_statement_newline("after binding");
        Stmt {
            kind: StmtKind::Let {
                mutable,
                name,
                ty,
                value,
            },
            span: self.make_span(keyword.span.start(), end.end()),
        }
    }

    fn statement_has_top_level_assignment(&self) -> bool {
        let mut depth = 0i32;
        for token in self.tokens.iter().skip(self.pos) {
            match token.kind {
                TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth += 1,
                TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => depth -= 1,
                TokenKind::Newline | TokenKind::Dedent | TokenKind::Eof if depth == 0 => {
                    return false;
                }
                TokenKind::Eq | TokenKind::PlusEq | TokenKind::MinusEq if depth == 0 => {
                    return true;
                }
                _ => {}
            }
        }
        false
    }

    fn parse_assignment(&mut self) -> Stmt {
        let target = self.parse_lvalue_expr();
        let op_token = self.bump();
        let op = match op_token.kind {
            TokenKind::Eq => AssignOp::Assign,
            TokenKind::PlusEq => AssignOp::AddAssign,
            TokenKind::MinusEq => AssignOp::SubAssign,
            _ => AssignOp::Assign,
        };
        let value = self.parse_expr();
        let span = self.make_span(target.span.start(), value.span.end());
        self.expect_statement_newline("after assignment");
        Stmt {
            kind: StmtKind::Assign { target, op, value },
            span,
        }
    }

    fn parse_expression_statement(&mut self) -> Stmt {
        let expr = self.parse_expr();
        let span = expr.span;
        self.expect_statement_newline("after expression");
        Stmt {
            kind: StmtKind::Expr(expr),
            span,
        }
    }

    fn parse_return(&mut self) -> Stmt {
        let start = self.bump().span;
        let value =
            if self.check(&TokenKind::Newline) || self.check(&TokenKind::Dedent) || self.at_eof() {
                None
            } else {
                Some(self.parse_expr())
            };
        let end = value.as_ref().map(|expr| expr.span).unwrap_or(start);
        self.expect_statement_newline("after `return`");
        Stmt {
            kind: StmtKind::Return { value },
            span: self.join(start, end),
        }
    }

    fn parse_assert(&mut self) -> Stmt {
        let start = self.bump().span;
        let condition = self.parse_expr();
        let span = self.join(start, condition.span);
        self.expect_statement_newline("after `assert`");
        Stmt {
            kind: StmtKind::Assert { condition },
            span,
        }
    }

    fn parse_if(&mut self) -> Stmt {
        let start = self.bump().span;
        let condition = self.parse_expr();
        self.expect_kind(&TokenKind::Colon, "`:` after `if` condition");
        let then_block = self.parse_block();
        let mut end = then_block.span;
        let else_block = if self.eat_keyword(Keyword::Else).is_some() {
            if self.check_keyword(Keyword::If) {
                // `else if condition:` is the nested `if` inside the
                // implicit `else:` block, written without the extra
                // indentation (ADR-011). Count that implicit block
                // exactly like the expanded form toward the shared
                // 128-level block bound, recover once at the limit,
                // and keep all spans on the original tokens.
                if self.block_nesting >= MAX_NESTING_DEPTH {
                    let block = self.recover_from_block_nesting_limit();
                    end = block.span;
                    Some(block)
                } else {
                    self.block_nesting += 1;
                    let nested = self.parse_if();
                    self.block_nesting -= 1;
                    end = nested.span;
                    let span = nested.span;
                    Some(Block {
                        statements: vec![nested],
                        span,
                    })
                }
            } else {
                self.expect_kind(&TokenKind::Colon, "`:` after `else`");
                let block = self.parse_block();
                end = block.span;
                Some(block)
            }
        } else {
            None
        };
        Stmt {
            kind: StmtKind::If {
                condition,
                then_block,
                else_block,
            },
            span: self.join(start, end),
        }
    }

    /// Parses `match scrutinee:` followed by an indented list of `case`
    /// arms (P3.07, ADR-013). The arm list is one block level and each
    /// arm suite is a usual indented block, so both count toward the
    /// shared 128-level block bound exactly like `if`/`while` bodies.
    fn parse_match(&mut self) -> Stmt {
        let start = self.bump().span;
        let scrutinee = self.parse_expr();
        self.expect_kind(&TokenKind::Colon, "`:` after `match` scrutinee");
        if self.block_nesting >= MAX_NESTING_DEPTH {
            let end = scrutinee.span;
            let block = self.recover_from_block_nesting_limit();
            let _ = block;
            return Stmt {
                kind: StmtKind::Match {
                    scrutinee,
                    arms: Vec::new(),
                },
                span: self.join(start, end),
            };
        }
        self.block_nesting += 1;
        let statement = self.parse_match_arms(start, scrutinee);
        self.block_nesting -= 1;
        statement
    }

    fn parse_match_arms(&mut self, start: SourceSpan, scrutinee: Expr) -> Stmt {
        let scrutinee_end = scrutinee.span;
        if self.eat(&TokenKind::Newline).is_none() {
            let span = self.current().span;
            self.diagnostic(
                DiagnosticCode::EXPECTED_BLOCK,
                "expected a newline and indented `case` arms after `:`",
                span,
            );
            return Stmt {
                kind: StmtKind::Match {
                    scrutinee,
                    arms: Vec::new(),
                },
                span: self.join(start, scrutinee_end),
            };
        }
        let Some(indent) = self.eat(&TokenKind::Indent) else {
            let span = self.current().span;
            self.diagnostic(
                DiagnosticCode::EXPECTED_BLOCK,
                "expected an indented `case` arm after `:` (use four spaces per indentation level)",
                span,
            );
            return Stmt {
                kind: StmtKind::Match {
                    scrutinee,
                    arms: Vec::new(),
                },
                span: self.join(start, scrutinee_end),
            };
        };
        let mut arms = Vec::new();
        let mut end = indent.span;
        let body_diagnostics = self.diagnostics.len();
        while !self.at_eof() && !self.check(&TokenKind::Dedent) {
            let before = self.pos;
            if self.check(&TokenKind::Newline) {
                self.bump();
                continue;
            }
            if self.check_keyword(Keyword::Case) {
                let arm = self.parse_match_arm();
                end = arm.span;
                arms.push(arm);
            } else {
                let span = self.current().span;
                self.error_here(
                    DiagnosticCode::SYNTAX_ERROR,
                    "expected a `case` arm in a `match` statement",
                );
                self.sync_to_line_end();
                end = span;
            }
            if self.pos == before && !self.at_eof() && !self.check(&TokenKind::Dedent) {
                self.bump();
            }
        }
        if arms.is_empty() && self.diagnostics.len() == body_diagnostics {
            let span = self.current().span;
            self.error_here(
                DiagnosticCode::SYNTAX_ERROR,
                "expected a `case` arm in a `match` statement",
            );
            end = span;
        }
        if self.check(&TokenKind::Dedent) {
            self.bump();
        }
        Stmt {
            kind: StmtKind::Match { scrutinee, arms },
            span: self.join(start, end),
        }
    }

    fn parse_match_arm(&mut self) -> MatchArm {
        let start = self.bump().span;
        let first = self.expect_identifier("an enum name in a `case` arm");
        self.expect_kind(
            &TokenKind::Dot,
            "`'.'` between the enum and variant names in a `case` arm",
        );
        let second = self.expect_identifier("a variant or enum name in a `case` arm");
        let (module, enum_name) = if self.eat(&TokenKind::Dot).is_some() {
            (Some(first), second.clone())
        } else {
            (None, first)
        };
        let variant = if module.is_some() {
            self.expect_identifier("a variant name in a `case` arm")
        } else {
            second
        };
        let mut pattern_end = variant.span;
        let mut bindings = Vec::new();
        if self.eat(&TokenKind::LParen).is_some() {
            if !self.check(&TokenKind::RParen) {
                loop {
                    if self.at_eof()
                        || matches!(
                            self.current().kind,
                            TokenKind::Newline | TokenKind::Dedent | TokenKind::Indent
                        )
                    {
                        self.unexpected("a binding name or `)` in a `case` arm");
                        break;
                    }
                    let binding = self.expect_identifier("a binding name in a `case` arm");
                    pattern_end = binding.span;
                    bindings.push(binding);
                    if self.eat(&TokenKind::Comma).is_none() {
                        break;
                    }
                    if self.check(&TokenKind::RParen) {
                        let span = self.current().span;
                        self.diagnostic(
                            DiagnosticCode::SYNTAX_ERROR,
                            "trailing comma in match arm bindings is not allowed",
                            span,
                        );
                        break;
                    }
                }
            }
            if let Some(close) =
                self.expect_kind(&TokenKind::RParen, "`)` after match arm bindings")
            {
                pattern_end = close.span;
            }
        }
        let pattern_span = self.join(enum_name.span, pattern_end);
        self.expect_kind(&TokenKind::Colon, "`:` after match arm pattern");
        let body = self.parse_block();
        let span = self.join(start, body.span);
        MatchArm {
            module,
            enum_name,
            variant,
            bindings,
            body,
            pattern_span,
            span,
        }
    }

    fn parse_while(&mut self) -> Stmt {
        let start = self.bump().span;
        let condition = self.parse_expr();
        self.expect_kind(&TokenKind::Colon, "`:` after `while` condition");
        let (invariants, body) = self.parse_loop_block();
        let span = self.join(start, body.span);
        Stmt {
            kind: StmtKind::While {
                condition,
                invariants,
                body,
            },
            span,
        }
    }

    /// Whether the current `for` identifier begins a contextual `for`
    /// statement (`for [mut] name in ...`) rather than an expression
    /// statement or call using an identifier named `for`.
    fn is_for_header(&self) -> bool {
        if !matches!(&self.current().kind, TokenKind::Identifier(name) if name == "for") {
            return false;
        }
        let mut index = self.pos + 1;
        if matches!(
            self.tokens.get(index).map(|token| &token.kind),
            Some(TokenKind::Keyword(Keyword::Mut))
        ) {
            index += 1;
        }
        if !matches!(
            self.tokens.get(index).map(|token| &token.kind),
            Some(TokenKind::Identifier(_))
        ) {
            return false;
        }
        index += 1;
        matches!(
            self.tokens.get(index).map(|token| &token.kind),
            Some(TokenKind::Identifier(name)) if name == "in"
        )
    }

    /// Whether the current identifier `move` in a `for` source position is
    /// the contextual consuming prefix rather than an ordinary expression
    /// rooted at a binding named `move`. A postfix/infix continuation
    /// (`.`, binary operator, `?`, or an immediately adjacent `(`/`[`)
    /// belongs to the expression; whitespace before `(`/`[` keeps the
    /// prefix form (`move [7, 8]`).
    fn is_move_consuming_prefix(&self) -> bool {
        let move_token = self.current();
        if !matches!(&move_token.kind, TokenKind::Identifier(name) if name == "move") {
            return false;
        }
        let next = self.peek(1);
        match &next.kind {
            TokenKind::Colon
            | TokenKind::Newline
            | TokenKind::DotDot
            | TokenKind::Dedent
            | TokenKind::Eof
            | TokenKind::Dot
            | TokenKind::Question
            | TokenKind::Plus
            | TokenKind::Minus
            | TokenKind::Star
            | TokenKind::Slash
            | TokenKind::Percent
            | TokenKind::EqEq
            | TokenKind::BangEq
            | TokenKind::Lt
            | TokenKind::LtEq
            | TokenKind::Gt
            | TokenKind::GtEq
            | TokenKind::Eq
            | TokenKind::PlusEq
            | TokenKind::MinusEq
            | TokenKind::Keyword(Keyword::And)
            | TokenKind::Keyword(Keyword::Or) => false,
            TokenKind::LParen | TokenKind::LBracket => next.span.start() > move_token.span.end(),
            _ => true,
        }
    }

    /// Parses `for [mut] name in [move] start..end:` or
    /// `for [mut] name in [move] value:` followed by its loop block
    /// (ADR-041). `for`, `in` and `move` remain contextual identifiers
    /// outside this header shape.
    fn parse_for(&mut self) -> Stmt {
        let start = self.bump().span;
        let binding_mutable = self.eat_keyword(Keyword::Mut).is_some();
        let name = self.expect_identifier("a loop binding name");
        if matches!(&self.current().kind, TokenKind::Identifier(name) if name == "in") {
            self.bump();
        } else {
            let span = self.current().span;
            self.diagnostic(
                DiagnosticCode::SYNTAX_ERROR,
                "expected `in` after the `for` binding name",
                span,
            );
        }
        let move_source = if self.is_move_consuming_prefix() {
            self.bump();
            true
        } else {
            false
        };
        let missing_source = matches!(
            self.current().kind,
            TokenKind::Colon | TokenKind::Newline | TokenKind::Dedent | TokenKind::Eof
        ) || self.check(&TokenKind::DotDot);
        let start_expr = if missing_source {
            let span = self.current().span;
            self.diagnostic(
                DiagnosticCode::EXPECTED_EXPRESSION,
                "expected an iterable expression or range start after `in`",
                span,
            );
            let empty = self.make_span(span.start(), span.start());
            self.error_expression(empty)
        } else {
            self.parse_expr()
        };
        let source = if self.eat(&TokenKind::DotDot).is_some() {
            let missing_end = matches!(
                self.current().kind,
                TokenKind::Colon | TokenKind::Newline | TokenKind::Dedent | TokenKind::Eof
            );
            let end_expr = if missing_end {
                let span = self.current().span;
                self.diagnostic(
                    DiagnosticCode::EXPECTED_EXPRESSION,
                    "expected a range end expression after `..`",
                    span,
                );
                let empty = self.make_span(span.start(), span.start());
                self.error_expression(empty)
            } else {
                self.parse_expr()
            };
            ForSource::Range {
                start: start_expr,
                end: end_expr,
            }
        } else {
            ForSource::Value(start_expr)
        };
        if missing_source {
            self.suppress_cascades = true;
        }
        self.expect_kind(&TokenKind::Colon, "`:` after `for` source");
        let (invariants, body) = self.parse_loop_block();
        let span = self.join(start, body.span);
        Stmt {
            kind: StmtKind::For {
                name,
                binding_mutable,
                move_source,
                source,
                invariants,
                body,
            },
            span,
        }
    }

    /// Parses `with name = initializer:` followed by its indented
    /// suite (P3.12, ADR-023). `with` is recognised contextually:
    /// only at statement start before an identifier (the entry guard
    /// in `parse_statement`); everywhere else it stays an ordinary
    /// identifier. The suite is one ordinary [`parse_block`] level
    /// toward the shared 128-level block bound. A missing `=` or
    /// `:`, a missing initializer, and a missing suite recover from
    /// the already-diagnosed token so the suite (when present) still
    /// parses and no cascade of further header diagnostics follows.
    fn parse_with(&mut self) -> Stmt {
        let start = self.bump().span;
        let name = self.expect_identifier("a binding name after `with`");
        let missing_eq = self.eat(&TokenKind::Eq).is_none();
        if missing_eq {
            self.unexpected("`=` after `with` binding name");
        }
        // An initializer is missing when the next token cannot start
        // one (the header colon, the newline ending the header, or
        // the end of the enclosing block/file). With the `=` present
        // the expression parser reports that as `E1104`; with the
        // `=` already reported missing, a synthetic error expression
        // keeps recovery to the one `E1101`.
        let initializer_missing = matches!(
            self.current().kind,
            TokenKind::Colon
                | TokenKind::Newline
                | TokenKind::Dedent
                | TokenKind::Indent
                | TokenKind::Eof
        );
        let value = if initializer_missing && missing_eq {
            let span = self.current().span;
            let empty = self.make_span(span.start(), span.start());
            self.error_expression(empty)
        } else {
            self.parse_expr()
        };
        if initializer_missing {
            // The colon expectation below would only cascade the
            // missing-initializer (or missing-`=`) diagnostic; the
            // suite parser still runs and reports a genuinely
            // missing suite itself.
            self.suppress_cascades = true;
        }
        self.expect_kind(&TokenKind::Colon, "`:` after `with` initializer");
        let body = self.parse_block();
        let span = self.join(start, body.span);
        Stmt {
            kind: StmtKind::With { name, value, body },
            span,
        }
    }

    fn parse_loop_block(&mut self) -> (Vec<InvariantClause>, Block) {
        if self.block_nesting >= MAX_NESTING_DEPTH {
            let block = self.recover_from_block_nesting_limit();
            return (Vec::new(), block);
        }
        self.block_nesting += 1;
        let block = self.parse_loop_block_inner();
        self.block_nesting -= 1;
        block
    }

    fn parse_loop_block_inner(&mut self) -> (Vec<InvariantClause>, Block) {
        if self.eat(&TokenKind::Newline).is_none() {
            let span = self.current().span;
            self.diagnostic(
                DiagnosticCode::EXPECTED_BLOCK,
                "expected a newline and indented block after `:`",
                span,
            );
            let empty = self.make_span(span.start(), span.start());
            return (
                Vec::new(),
                Block {
                    statements: Vec::new(),
                    span: empty,
                },
            );
        }
        let Some(indent) = self.eat(&TokenKind::Indent) else {
            let span = self.current().span;
            self.diagnostic(
                DiagnosticCode::EXPECTED_BLOCK,
                "expected an indented block after `:` (use four spaces per indentation level)",
                span,
            );
            let empty = self.make_span(span.start(), span.start());
            return (
                Vec::new(),
                Block {
                    statements: Vec::new(),
                    span: empty,
                },
            );
        };
        let mut invariants = Vec::new();
        let mut statements = Vec::new();
        let mut end = indent.span;
        let mut seen_statement = false;
        while !self.at_eof() && !self.check(&TokenKind::Dedent) {
            let before = self.pos;
            if self.check(&TokenKind::Newline) {
                self.bump();
                continue;
            }
            if self.check_keyword(Keyword::Invariant) {
                if seen_statement {
                    let span = self.current().span;
                    self.diagnostic(
                        DiagnosticCode::INVALID_INVARIANT,
                        "loop invariants must appear before loop body statements",
                        span,
                    );
                }
                let clause = self.parse_invariant_clause();
                end = clause.span;
                invariants.push(clause);
            } else {
                let statement = self.parse_statement();
                end = statement.span;
                statements.push(statement);
                seen_statement = true;
            }
            if self.pos == before && !self.at_eof() && !self.check(&TokenKind::Dedent) {
                self.bump();
            }
        }
        if self.check(&TokenKind::Dedent) {
            self.bump();
        }
        let span = if invariants.is_empty() && statements.is_empty() {
            indent.span
        } else {
            self.make_span(indent.span.start(), end.end())
        };
        (invariants, Block { statements, span })
    }

    pub(crate) fn expect_statement_newline(&mut self, context: &str) {
        if self.check(&TokenKind::Newline) {
            self.bump();
            return;
        }
        if self.at_eof() || self.check(&TokenKind::Dedent) {
            let span = self.current().span;
            self.diagnostic(
                DiagnosticCode::SYNTAX_ERROR,
                format!("expected end of line {context}"),
                span,
            );
            return;
        }
        self.unexpected(&format!("end of line {context}"));
        self.sync_to_line_end();
    }

    fn sync_to_line_end(&mut self) {
        while !self.at_eof() && !self.check(&TokenKind::Newline) && !self.check(&TokenKind::Dedent)
        {
            self.bump();
        }
        if self.check(&TokenKind::Newline) {
            self.bump();
        }
    }

    fn sync_to_declaration(&mut self) {
        while !self.at_eof() {
            match &self.current().kind {
                TokenKind::Keyword(Keyword::Import)
                | TokenKind::Keyword(Keyword::Pub)
                | TokenKind::Keyword(Keyword::Fn)
                | TokenKind::Keyword(Keyword::Test)
                | TokenKind::Keyword(Keyword::Struct)
                | TokenKind::Keyword(Keyword::Enum)
                | TokenKind::Keyword(Keyword::Trait)
                | TokenKind::Keyword(Keyword::Impl) => return,
                TokenKind::Newline | TokenKind::Dedent | TokenKind::Indent => {
                    self.bump();
                }
                _ => {
                    self.bump();
                }
            }
        }
    }
}
