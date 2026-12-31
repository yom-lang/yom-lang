//! Expression parsing with foundation precedence and associativity.

use yom_ast::{BinaryOp, Expr, ExprKind, FieldInit, Ident, TypeExpr, UnaryOp};
use yom_diagnostics::DiagnosticCode;
use yom_lexer::{Keyword, TokenKind};

use crate::parser::{MAX_NESTING_DEPTH, Parser};

impl Parser<'_> {
    pub(crate) fn parse_expr(&mut self) -> Expr {
        if let Some(error) = self.begin_bounded_expression() {
            return error;
        }
        let expr = self.parse_expr_inner();
        self.end_bounded_expression();
        expr
    }

    /// Starts one independent expression budget: an outermost expression
    /// (nesting level zero) starts with a fresh node count and reports,
    /// while nested expressions share the enclosing expression's budget.
    /// Returns the recovery expression when the nesting limit is already
    /// reached, after reporting it once and skipping to the end of the line.
    fn begin_bounded_expression(&mut self) -> Option<Expr> {
        if self.expression_nesting == 0 {
            self.expression_nodes = 0;
            self.expression_limit_reported = false;
            self.suppress_cascades = false;
        }
        if self.expression_nesting >= MAX_NESTING_DEPTH {
            let span = self.current().span;
            if !self.expression_limit_reported {
                self.expression_limit_reported = true;
                self.report_nesting_limit(span, "expression");
            }
            self.suppress_cascades = true;
            self.skip_to_line_end_keep_newline();
            let empty = self.make_span(span.start(), span.start());
            return Some(self.error_expression(empty));
        }
        self.expression_nesting += 1;
        None
    }

    fn end_bounded_expression(&mut self) {
        self.expression_nesting -= 1;
    }

    fn parse_expr_inner(&mut self) -> Expr {
        let expr = self.parse_or();
        if matches!(
            self.current().kind,
            TokenKind::Eq | TokenKind::PlusEq | TokenKind::MinusEq
        ) {
            let op = self.bump();
            self.diagnostic(
                DiagnosticCode::ASSIGNMENT_EXPRESSION,
                "assignment is a statement, not an expression",
                op.span,
            );
            let rhs = self.parse_expr();
            let span = self.make_span(expr.span.start(), rhs.span.end().max(op.span.end()));
            let mut expr = expr;
            expr.span = span;
            return expr;
        }
        expr
    }

    fn parse_or(&mut self) -> Expr {
        let mut left = self.parse_and();
        while self.eat_keyword(Keyword::Or).is_some() {
            let right = self.parse_and();
            left = self.binary(BinaryOp::Or, left, right);
        }
        left
    }

    fn parse_and(&mut self) -> Expr {
        let mut left = self.parse_equality();
        while self.eat_keyword(Keyword::And).is_some() {
            let right = self.parse_equality();
            left = self.binary(BinaryOp::And, left, right);
        }
        left
    }

    fn parse_equality(&mut self) -> Expr {
        let left_start = self.pos;
        let mut left = self.parse_comparison();
        let left_grouped = self.token_range_is_parenthesized(left_start, self.pos);
        let mut chained = is_comparison(&left) && !left_grouped;
        loop {
            let op = match self.current().kind {
                TokenKind::EqEq => BinaryOp::Eq,
                TokenKind::BangEq => BinaryOp::Ne,
                _ => break,
            };
            let op_span = self.bump().span;
            if chained {
                self.chained_comparison(op_span);
            }
            let right_start = self.pos;
            let right = self.parse_comparison();
            if is_comparison(&right) && !self.token_range_is_parenthesized(right_start, self.pos) {
                self.chained_comparison(right.span);
            }
            left = self.binary(op, left, right);
            chained = true;
        }
        left
    }

    fn parse_comparison(&mut self) -> Expr {
        let mut left = self.parse_additive();
        let mut chained = false;
        loop {
            let op = match self.current().kind {
                TokenKind::Lt => BinaryOp::Lt,
                TokenKind::LtEq => BinaryOp::Le,
                TokenKind::Gt => BinaryOp::Gt,
                TokenKind::GtEq => BinaryOp::Ge,
                _ => break,
            };
            let op_span = self.bump().span;
            if chained {
                self.chained_comparison(op_span);
            }
            let right = self.parse_additive();
            left = self.binary(op, left, right);
            chained = true;
        }
        left
    }

    fn parse_additive(&mut self) -> Expr {
        let mut left = self.parse_multiplicative();
        loop {
            let op = match self.current().kind {
                TokenKind::Plus => BinaryOp::Add,
                TokenKind::Minus => BinaryOp::Sub,
                _ => break,
            };
            self.bump();
            let right = self.parse_multiplicative();
            left = self.binary(op, left, right);
        }
        left
    }

    fn parse_multiplicative(&mut self) -> Expr {
        let mut left = self.parse_unary();
        loop {
            let op = match self.current().kind {
                TokenKind::Star => BinaryOp::Mul,
                TokenKind::Slash => BinaryOp::Div,
                TokenKind::Percent => BinaryOp::Rem,
                _ => break,
            };
            self.bump();
            let right = self.parse_unary();
            left = self.binary(op, left, right);
        }
        left
    }

    fn parse_unary(&mut self) -> Expr {
        let op = if self.check_keyword(Keyword::Not) {
            Some(UnaryOp::Not)
        } else if self.check(&TokenKind::Minus) {
            Some(UnaryOp::Neg)
        } else {
            None
        };
        if let Some(op) = op {
            let start = self.bump().span;
            let operand = if self.expression_nesting >= MAX_NESTING_DEPTH {
                let span = self.current().span;
                if !self.expression_limit_reported {
                    self.expression_limit_reported = true;
                    self.report_nesting_limit(span, "expression");
                }
                self.suppress_cascades = true;
                self.skip_to_line_end_keep_newline();
                let empty = self.make_span(span.start(), span.start());
                self.error_expression(empty)
            } else {
                self.expression_nesting += 1;
                let operand = self.parse_unary();
                self.expression_nesting -= 1;
                operand
            };
            let span = self.make_span(start.start(), operand.span.end().max(start.end()));
            return self.make_expr(
                ExprKind::Unary {
                    op,
                    operand: Box::new(operand),
                },
                span,
            );
        }
        self.parse_postfix()
    }

    fn parse_postfix(&mut self) -> Expr {
        let mut type_args = None;
        let expr = self.parse_primary(&mut type_args);
        self.finish_postfix(expr, type_args)
    }

    fn finish_postfix(&mut self, mut expr: Expr, mut type_args: Option<Box<[TypeExpr]>>) -> Expr {
        loop {
            match self.current().kind {
                TokenKind::LParen => {
                    let open = self.bump();
                    let args = self.parse_args();
                    let close = self.expect_kind(&TokenKind::RParen, "`)` after call arguments");
                    let end = close
                        .map(|token| token.span.end())
                        .or_else(|| args.last().map(|arg| arg.span.end()))
                        .unwrap_or(open.span.end());
                    let span = self.make_span(expr.span.start(), end.max(expr.span.end()));
                    expr = self.make_expr(
                        ExprKind::Call {
                            type_args: type_args.take(),
                            callee: Box::new(expr),
                            args,
                        },
                        span,
                    );
                }
                TokenKind::Dot => {
                    self.bump();
                    let field = self.expect_identifier("a member name after `.`");
                    let span =
                        self.make_span(expr.span.start(), field.span.end().max(expr.span.end()));
                    expr = self.make_expr(
                        ExprKind::Member {
                            object: Box::new(expr),
                            field,
                        },
                        span,
                    );
                }
                TokenKind::Question => {
                    let question = self.bump();
                    let span =
                        self.make_span(expr.span.start(), question.span.end().max(expr.span.end()));
                    expr = self.make_expr(ExprKind::Propagate(Box::new(expr)), span);
                }
                TokenKind::LBracket => {
                    let open = self.bump();
                    let index = self.parse_expr();
                    let close =
                        self.expect_kind(&TokenKind::RBracket, "`]` after index expression");
                    let end = close
                        .map(|token| token.span.end())
                        .unwrap_or_else(|| index.span.end().max(open.span.end()));
                    let span = self.make_span(expr.span.start(), end.max(expr.span.end()));
                    expr = self.make_expr(
                        ExprKind::Index {
                            object: Box::new(expr),
                            index: Box::new(index),
                        },
                        span,
                    );
                }
                _ => break,
            }
        }
        expr
    }

    fn parse_args(&mut self) -> Vec<Expr> {
        let mut args = Vec::new();
        if self.check(&TokenKind::RParen) {
            return args;
        }
        loop {
            if self.at_eof()
                || matches!(
                    self.current().kind,
                    TokenKind::Newline | TokenKind::Dedent | TokenKind::Indent
                )
            {
                self.unexpected("an argument expression or `)`");
                break;
            }
            args.push(self.parse_call_argument());
            if self.eat(&TokenKind::Comma).is_some() {
                if self.check(&TokenKind::RParen) {
                    let span = self.current().span;
                    self.diagnostic(
                        DiagnosticCode::SYNTAX_ERROR,
                        "trailing comma in argument list is not allowed",
                        span,
                    );
                    break;
                }
                continue;
            }
            break;
        }
        args
    }

    /// Parses one call argument, recognising the explicit ownership
    /// modifiers of P3.01 only in this position: `mut x` for a `mut`
    /// parameter and `move x` for a `take` parameter. `move` stays a
    /// contextual identifier: it is a modifier only when followed by a
    /// name/`self` operand, so a variable actually named `move` passed
    /// plainly (`f(move)`, `f(move, x)`, `f(move + 1)`) still parses as an
    /// ordinary read. The operand is parsed as a full expression so
    /// unsupported forms (`mut x.y`, `move x + 1`) reach the checker,
    /// which rejects anything but a plain named binding, instead of
    /// silently reading as a different expression.
    fn parse_call_argument(&mut self) -> Expr {
        if self.check_keyword(Keyword::Mut) {
            let start = self.bump().span;
            let operand = self.parse_expr();
            let span = self.make_span(start.start(), operand.span.end().max(start.end()));
            return self.make_expr(ExprKind::MutArg(Box::new(operand)), span);
        }
        if matches!(&self.current().kind, TokenKind::Identifier(name) if name == "move")
            && matches!(
                self.peek(1).kind,
                TokenKind::Identifier(_) | TokenKind::Keyword(Keyword::SelfParam)
            )
        {
            let start = self.bump().span;
            let operand = self.parse_expr();
            let span = self.make_span(start.start(), operand.span.end().max(start.end()));
            return self.make_expr(ExprKind::MoveArg(Box::new(operand)), span);
        }
        self.parse_expr()
    }

    pub(crate) fn parse_lvalue_expr(&mut self) -> Expr {
        // The assignment target is parsed through `parse_postfix` alone,
        // but for budgets it is an independent expression just like the
        // right-hand side parsed afterwards by `parse_assignment`: each
        // starts with a fresh node count instead of inheriting the
        // previous statement's count. Entering it as a bounded expression
        // also keeps subexpressions (indices, call arguments) counting
        // toward the target rather than resetting the budget.
        if let Some(error) = self.begin_bounded_expression() {
            return error;
        }
        let expr = self.parse_postfix();
        self.end_bounded_expression();
        expr
    }

    // Only `name[...](...)` supplies types. Ordinary indexing stays an
    // expression, including when the index contains a nested call.
    fn starts_explicit_call(&self) -> bool {
        let mut tokens = self.tokens.iter().skip(self.pos + 1);
        if !matches!(tokens.next().map(|t| &t.kind), Some(TokenKind::LBracket)) {
            return false;
        }
        let mut depth = 1;
        while let Some(token) = tokens.next() {
            match token.kind {
                TokenKind::LBracket => depth += 1,
                TokenKind::RBracket if depth == 1 => {
                    return matches!(tokens.next().map(|t| &t.kind), Some(TokenKind::LParen));
                }
                TokenKind::RBracket => depth -= 1,
                TokenKind::Identifier(_)
                | TokenKind::Comma
                | TokenKind::Semicolon
                | TokenKind::Int(_) => {}
                _ => return false,
            }
        }
        false
    }

    fn parse_primary(&mut self, type_args: &mut Option<Box<[TypeExpr]>>) -> Expr {
        // Grouping can recurse to the full nesting limit. Keep the larger
        // literal and constructor temporaries out of that stack frame.
        if self.eat(&TokenKind::LParen).is_some() {
            let inner = self.parse_expr();
            self.expect_kind(&TokenKind::RParen, "`)` after parenthesized expression");
            return inner;
        }
        self.parse_atom(type_args)
    }

    fn parse_atom(&mut self, type_args: &mut Option<Box<[TypeExpr]>>) -> Expr {
        let kind = self.current().kind.clone();
        match kind {
            TokenKind::Int(value) => {
                let span = self.bump().span;
                self.make_expr(ExprKind::IntLit(value), span)
            }
            TokenKind::Float(value) => {
                let span = self.bump().span;
                self.make_expr(ExprKind::FloatLit(value), span)
            }
            TokenKind::String(value) => {
                let span = self.bump().span;
                self.make_expr(ExprKind::StringLit(value), span)
            }
            TokenKind::Keyword(Keyword::True) => {
                let span = self.bump().span;
                self.make_expr(ExprKind::BoolLit(true), span)
            }
            TokenKind::Keyword(Keyword::False) => {
                let span = self.bump().span;
                self.make_expr(ExprKind::BoolLit(false), span)
            }
            TokenKind::Identifier(_) if self.starts_explicit_call() => {
                let application = self.parse_type_expr();
                *type_args = application.type_args.map(Vec::into_boxed_slice);
                self.make_expr(ExprKind::Name(application.name), application.span)
            }
            TokenKind::Identifier(name) => {
                if self.starts_qualified_struct_literal() {
                    let qualifier = self.expect_identifier("a module qualifier");
                    self.expect_kind(&TokenKind::Dot, "`'.'` after module qualifier");
                    let type_name = self.expect_identifier("a struct type name");
                    return self.parse_struct_literal(Some(qualifier), type_name);
                }
                let span = self.bump().span;
                let ident = Ident::new(name, span);
                if self.check(&TokenKind::LBrace) {
                    self.parse_struct_literal(None, ident)
                } else {
                    self.make_expr(ExprKind::Name(ident), span)
                }
            }
            TokenKind::Keyword(Keyword::SelfParam) => {
                let span = self.bump().span;
                self.make_expr(ExprKind::Name(Ident::new("self", span)), span)
            }
            TokenKind::LBracket => self.parse_array_literal(),
            TokenKind::Eq | TokenKind::PlusEq | TokenKind::MinusEq => {
                let op = self.bump();
                self.diagnostic(
                    DiagnosticCode::ASSIGNMENT_EXPRESSION,
                    "assignment is a statement, not an expression",
                    op.span,
                );
                let rhs = self.parse_expr();
                let span = self.make_span(op.span.start(), rhs.span.end().max(op.span.end()));
                self.make_expr(ExprKind::Name(error_ident(span)), span)
            }
            TokenKind::Keyword(Keyword::Old) => {
                let old_token = self.bump();
                self.expect_kind(&TokenKind::LParen, "`(` after `old`");
                let inner = if self.check(&TokenKind::RParen) {
                    let span = self.current().span;
                    self.diagnostic(
                        DiagnosticCode::EXPECTED_EXPRESSION,
                        "expected a scalar projection expression inside `old(...)`",
                        span,
                    );
                    let empty = self.make_span(span.start(), span.start());
                    self.error_expression(empty)
                } else {
                    self.parse_expr()
                };
                let close = self.expect_kind(&TokenKind::RParen, "`)` after `old(...)`");
                let end = close
                    .map(|token| token.span)
                    .or_else(|| {
                        if inner.span.end() > inner.span.start() {
                            Some(inner.span)
                        } else {
                            None
                        }
                    })
                    .unwrap_or(old_token.span);
                let span = self.make_span(old_token.span.start(), end.end());
                self.make_expr(ExprKind::Old(Box::new(inner)), span)
            }
            TokenKind::Keyword(Keyword::Invariant) => {
                let token = self.bump();
                self.diagnostic(
                    DiagnosticCode::RESERVED_CONTRACT_KEYWORD,
                    "`invariant` is only allowed in struct declarations or at the start of a `while` body",
                    token.span,
                );
                self.make_expr(ExprKind::Name(error_ident(token.span)), token.span)
            }
            _ => {
                let span = self.current().span;
                let found = self.current().kind.describe();
                self.diagnostic(
                    DiagnosticCode::EXPECTED_EXPRESSION,
                    format!("expected an expression, found `{found}`"),
                    span,
                );
                let empty = self.make_span(span.start(), span.start());
                self.make_expr(ExprKind::Name(error_ident(empty)), empty)
            }
        }
    }

    fn starts_qualified_struct_literal(&self) -> bool {
        matches!(self.peek(0).kind, TokenKind::Identifier(_))
            && matches!(self.peek(1).kind, TokenKind::Dot)
            && matches!(self.peek(2).kind, TokenKind::Identifier(_))
            && matches!(self.peek(3).kind, TokenKind::LBrace)
    }

    fn parse_struct_literal(&mut self, qualifier: Option<Ident>, type_name: Ident) -> Expr {
        let open = self.bump(); // `{`
        let mut fields = Vec::new();
        if !self.check(&TokenKind::RBrace) {
            loop {
                if self.at_eof()
                    || matches!(
                        self.current().kind,
                        TokenKind::Newline | TokenKind::Dedent | TokenKind::Indent
                    )
                {
                    self.unexpected("a struct field initializer or `}`");
                    break;
                }
                let name = self.expect_identifier("a struct field name");
                self.expect_kind(&TokenKind::Colon, "`:` after field name");
                let value = self.parse_expr();
                let span = self.join(name.span, value.span);
                fields.push(FieldInit { name, value, span });
                if self.eat(&TokenKind::Comma).is_some() {
                    if self.check(&TokenKind::RBrace) {
                        break;
                    }
                    continue;
                }
                break;
            }
        }
        let close = self.expect_kind(&TokenKind::RBrace, "`}` after struct literal");
        let end = close
            .map(|token| token.span)
            .or_else(|| fields.last().map(|field| field.span))
            .unwrap_or(open.span);
        let start = qualifier
            .as_ref()
            .map_or(type_name.span.start(), |qualifier| qualifier.span.start());
        let span = self.make_span(start, end.end());
        self.make_expr(
            ExprKind::StructLit {
                qualifier,
                type_name,
                fields,
            },
            span,
        )
    }

    fn parse_array_literal(&mut self) -> Expr {
        let open = self.bump(); // `[`
        if self.check(&TokenKind::RBracket) {
            let close = self.bump();
            let span = self.make_span(open.span.start(), close.span.end());
            return self.make_expr(ExprKind::ArrayLit(Vec::new()), span);
        }
        let first = self.parse_expr();
        if self.eat(&TokenKind::Semicolon).is_some() {
            let count_token = self.current().clone();
            let count = match count_token.kind {
                TokenKind::Int(value) => {
                    self.bump();
                    usize::try_from(value).unwrap_or_else(|_| {
                        self.diagnostic(
                            DiagnosticCode::LITERAL_OUT_OF_RANGE,
                            "array repeat count is too large for this target",
                            count_token.span,
                        );
                        1
                    })
                }
                _ => {
                    self.unexpected("a non-negative integer array repeat count");
                    1
                }
            };
            let close = self.expect_kind(&TokenKind::RBracket, "`]` after array repeat");
            let end = close.map(|t| t.span).unwrap_or(first.span);
            let span = self.make_span(open.span.start(), end.end());
            return self.make_expr(
                ExprKind::ArrayRepeat {
                    value: Box::new(first),
                    count,
                },
                span,
            );
        }
        let mut elements = vec![first];
        while self.eat(&TokenKind::Comma).is_some() {
            if self.check(&TokenKind::RBracket) {
                let span = self.current().span;
                self.diagnostic(
                    DiagnosticCode::SYNTAX_ERROR,
                    "trailing comma in array literal is not allowed",
                    span,
                );
                break;
            }
            elements.push(self.parse_expr());
        }
        let close = self.expect_kind(&TokenKind::RBracket, "`]` after array literal");
        let end = close
            .map(|t| t.span)
            .or_else(|| elements.last().map(|e| e.span))
            .unwrap_or(open.span);
        let span = self.make_span(open.span.start(), end.end());
        self.make_expr(ExprKind::ArrayLit(elements), span)
    }

    fn binary(&mut self, op: BinaryOp, left: Expr, right: Expr) -> Expr {
        let span = self.make_span(left.span.start(), right.span.end().max(left.span.end()));
        self.make_expr(
            ExprKind::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
            },
            span,
        )
    }

    fn chained_comparison(&mut self, span: yom_source::SourceSpan) {
        self.diagnostic(
            DiagnosticCode::CHAINED_COMPARISON,
            "chained comparisons are not allowed; combine separate comparisons with `and`",
            span,
        );
    }
}

fn is_comparison(expr: &Expr) -> bool {
    matches!(&expr.kind, ExprKind::Binary { op, .. } if op.is_comparison())
}

fn error_ident(span: yom_source::SourceSpan) -> Ident {
    Ident::new("<error>", span)
}
