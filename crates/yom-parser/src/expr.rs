//! Expression parsing with foundation precedence and associativity.

use yom_ast::{BinaryOp, Expr, ExprKind, Ident, UnaryOp};
use yom_diagnostics::DiagnosticCode;
use yom_lexer::{Keyword, TokenKind};

use crate::parser::{MAX_NESTING_DEPTH, Parser};

impl Parser<'_> {
    pub(crate) fn parse_expr(&mut self) -> Expr {
        let outermost = self.expression_nesting == 0;
        if outermost {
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
            return self.error_expression(empty);
        }
        self.expression_nesting += 1;
        let expr = self.parse_expr_inner();
        self.expression_nesting -= 1;
        expr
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
        let mut expr = self.parse_primary();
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
            args.push(self.parse_expr());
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

    fn parse_primary(&mut self) -> Expr {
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
            TokenKind::Identifier(name) => {
                let span = self.bump().span;
                self.make_expr(ExprKind::Name(Ident::new(name, span)), span)
            }
            TokenKind::LParen => {
                self.bump();
                let inner = self.parse_expr();
                self.expect_kind(&TokenKind::RParen, "`)` after parenthesized expression");
                inner
            }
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
                self.diagnostic(
                    DiagnosticCode::RESERVED_CONTRACT_KEYWORD,
                    "`old` is reserved for Phase 2 contracts (old-value capture) and is not supported in Phase 1",
                    old_token.span,
                );
                let mut end = old_token.span.end();
                if self.eat(&TokenKind::LParen).is_some() {
                    if !self.check(&TokenKind::RParen) {
                        loop {
                            let before = self.pos;
                            let _ = self.parse_expr();
                            if self.eat(&TokenKind::Comma).is_some() {
                                if self.check(&TokenKind::RParen) {
                                    break;
                                }
                                continue;
                            }
                            if self.pos == before
                                && !self.at_eof()
                                && !self.check(&TokenKind::RParen)
                            {
                                self.bump();
                            }
                            break;
                        }
                    }
                    if let Some(close) =
                        self.expect_kind(&TokenKind::RParen, "`)` after `old(...)`")
                    {
                        end = close.span.end();
                    } else {
                        end = self.current().span.end().max(old_token.span.end());
                    }
                }
                let span = self.make_span(old_token.span.start(), end);
                self.make_expr(ExprKind::Name(error_ident(span)), span)
            }
            TokenKind::Keyword(Keyword::Invariant) => {
                let token = self.bump();
                self.diagnostic(
                    DiagnosticCode::RESERVED_CONTRACT_KEYWORD,
                    "`invariant` is reserved for Phase 2 contracts and is not supported in Phase 1",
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
