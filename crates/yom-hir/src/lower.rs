//! Lowering checked AST + resolution + type information into typed HIR.

use yom_ast::{Block, Expr, ExprKind, Function, Ident, Module, Stmt, StmtKind, Test, UnaryOp};
use yom_diagnostics::{Diagnostic, DiagnosticCode};
use yom_resolve::{Resolution, SymbolId, SymbolKind};
use yom_source::SourceSpan;
use yom_types::{ConstValue, Primitive, Type, TypeInfo};

use crate::{
    CallTarget, HirBlock, HirContractClause, HirExpr, HirExprKind, HirFunction, HirImport,
    HirModule, HirParam, HirStmt, HirStmtKind, HirTest,
};

/// Lowers a type-checked module into typed HIR.
///
/// The caller must only invoke this when lexing, parsing, resolution and type
/// checking produced no diagnostics. Inconsistent inputs (missing resolution
/// or type entries) are reported as an internal `E9001` diagnostic instead of
/// panicking.
pub fn lower_module(
    module: &Module,
    resolution: &Resolution,
    type_info: &TypeInfo,
) -> Result<HirModule, Box<Diagnostic>> {
    let mut lowerer = Lowerer {
        resolution,
        type_info,
    };
    let imports = module
        .imports
        .iter()
        .map(|import| HirImport {
            path: import.path.iter().map(|part| part.name.clone()).collect(),
            span: import.span,
        })
        .collect();
    let mut functions = Vec::with_capacity(module.functions.len());
    for function in &module.functions {
        functions.push(lowerer.lower_function(function)?);
    }
    let mut tests = Vec::with_capacity(module.tests.len());
    for test in &module.tests {
        tests.push(lowerer.lower_test(test)?);
    }
    Ok(HirModule {
        imports,
        functions,
        tests,
        span: module.span,
    })
}

fn collect_result_symbol(expr: &Expr, resolution: &Resolution) -> Option<SymbolId> {
    match &expr.kind {
        ExprKind::Name(ident) => resolution.symbol_at(ident.span).filter(|symbol| {
            resolution
                .symbols()
                .get(*symbol)
                .is_some_and(|entry| entry.kind == SymbolKind::Result)
        }),
        ExprKind::Unary { operand, .. } => collect_result_symbol(operand, resolution),
        ExprKind::Binary { left, right, .. } => collect_result_symbol(left, resolution)
            .or_else(|| collect_result_symbol(right, resolution)),
        ExprKind::Call { callee, args } => {
            collect_result_symbol(callee, resolution).or_else(|| {
                args.iter()
                    .find_map(|arg| collect_result_symbol(arg, resolution))
            })
        }
        ExprKind::Member { object, .. } => collect_result_symbol(object, resolution),
        ExprKind::Index { object, index } => collect_result_symbol(object, resolution)
            .or_else(|| collect_result_symbol(index, resolution)),
        ExprKind::IntLit(_)
        | ExprKind::FloatLit(_)
        | ExprKind::BoolLit(_)
        | ExprKind::StringLit(_) => None,
    }
}

struct Lowerer<'a> {
    resolution: &'a Resolution,
    type_info: &'a TypeInfo,
}

impl Lowerer<'_> {
    fn internal(&self, span: SourceSpan, message: impl Into<String>) -> Box<Diagnostic> {
        Box::new(
            Diagnostic::error(
                DiagnosticCode::INTERNAL_ERROR,
                format!("internal compiler error: {}", message.into()),
            )
            .with_span(span),
        )
    }

    fn symbol_at(&self, ident: &Ident, what: &str) -> Result<SymbolId, Box<Diagnostic>> {
        self.resolution.symbol_at(ident.span).ok_or_else(|| {
            self.internal(
                ident.span,
                format!("missing resolved symbol for {what} `{}`", ident.name),
            )
        })
    }

    fn symbol_type(&self, symbol: SymbolId, span: SourceSpan) -> Result<Type, Box<Diagnostic>> {
        self.type_info
            .symbol_type(symbol)
            .ok_or_else(|| self.internal(span, format!("missing checked type for symbol {symbol}")))
    }

    fn expr_type(&self, expr: &Expr) -> Result<Type, Box<Diagnostic>> {
        match self.type_info.expr_type(expr.span) {
            Some(ty) if !ty.is_error() => Ok(ty),
            Some(_) => Err(self.internal(
                expr.span,
                "cannot lower an expression with the error recovery type",
            )),
            None => Err(self.internal(
                expr.span,
                format!(
                    "missing checked type for expression at bytes {}..{}",
                    expr.span.start(),
                    expr.span.end()
                ),
            )),
        }
    }

    fn lower_function(&mut self, function: &Function) -> Result<HirFunction, Box<Diagnostic>> {
        let symbol = self.symbol_at(&function.name, "function")?;
        let return_type = self.type_info.function_return_type(symbol).ok_or_else(|| {
            self.internal(
                function.name.span,
                format!("missing return type for function `{}`", function.name.name),
            )
        })?;
        let mut params = Vec::with_capacity(function.params.len());
        for param in &function.params {
            let param_symbol = self.symbol_at(&param.name, "parameter")?;
            let ty = self.symbol_type(param_symbol, param.name.span)?;
            params.push(HirParam {
                symbol: param_symbol,
                name: param.name.name.clone(),
                ty,
                span: param.span,
            });
        }
        let mut contracts = Vec::with_capacity(function.contracts.len());
        let mut result_symbol = None;
        for (ordinal, clause) in function.contracts.iter().enumerate() {
            if result_symbol.is_none() {
                result_symbol = collect_result_symbol(&clause.expr, self.resolution);
            }
            let expr = self.lower_expr(&clause.expr)?;
            contracts.push(HirContractClause {
                owner: symbol,
                ordinal,
                kind: clause.kind,
                expr,
                span: clause.span,
            });
        }
        let body = self.lower_block(&function.body)?;
        Ok(HirFunction {
            symbol,
            name: function.name.name.clone(),
            is_pub: function.is_pub,
            params,
            return_type,
            contracts,
            result_symbol,
            body,
            span: function.span,
        })
    }

    fn lower_test(&mut self, test: &Test) -> Result<HirTest, Box<Diagnostic>> {
        let body = self.lower_block(&test.body)?;
        Ok(HirTest {
            name: test.name.clone(),
            body,
            span: test.span,
        })
    }

    fn lower_block(&mut self, block: &Block) -> Result<HirBlock, Box<Diagnostic>> {
        let mut statements = Vec::with_capacity(block.statements.len());
        for statement in &block.statements {
            statements.push(self.lower_statement(statement)?);
        }
        Ok(HirBlock {
            statements,
            span: block.span,
        })
    }

    fn lower_statement(&mut self, statement: &Stmt) -> Result<HirStmt, Box<Diagnostic>> {
        let kind = match &statement.kind {
            StmtKind::Let {
                mutable,
                name,
                value,
                ..
            } => {
                let symbol = self.symbol_at(name, "binding")?;
                let ty = self.symbol_type(symbol, name.span)?;
                let value = self.lower_expr(value)?;
                HirStmtKind::Let {
                    symbol,
                    name: name.name.clone(),
                    mutable: *mutable,
                    ty,
                    value,
                }
            }
            StmtKind::Assign { target, op, value } => {
                let symbol = self.symbol_at(target, "assignment target")?;
                let target_ty = self.symbol_type(symbol, target.span)?;
                let value = self.lower_expr(value)?;
                HirStmtKind::Assign {
                    target: symbol,
                    target_ty,
                    op: *op,
                    value,
                }
            }
            StmtKind::Expr(expr) => HirStmtKind::Expr(self.lower_expr(expr)?),
            StmtKind::Return { value } => HirStmtKind::Return {
                value: value
                    .as_ref()
                    .map(|expr| self.lower_expr(expr))
                    .transpose()?,
            },
            StmtKind::Assert { condition } => HirStmtKind::Assert {
                condition: self.lower_expr(condition)?,
            },
            StmtKind::If {
                condition,
                then_block,
                else_block,
            } => HirStmtKind::If {
                condition: self.lower_expr(condition)?,
                then_block: self.lower_block(then_block)?,
                else_block: else_block
                    .as_ref()
                    .map(|block| self.lower_block(block))
                    .transpose()?,
            },
            StmtKind::While { condition, body } => HirStmtKind::While {
                condition: self.lower_expr(condition)?,
                body: self.lower_block(body)?,
            },
            StmtKind::Break => HirStmtKind::Break,
            StmtKind::Continue => HirStmtKind::Continue,
        };
        Ok(HirStmt {
            kind,
            span: statement.span,
        })
    }

    fn lower_expr(&mut self, expr: &Expr) -> Result<HirExpr, Box<Diagnostic>> {
        let ty = self.expr_type(expr)?;
        let kind = match &expr.kind {
            ExprKind::IntLit(value) => {
                HirExprKind::Literal(self.integer_literal(*value, ty, expr.span)?)
            }
            ExprKind::FloatLit(value) => {
                HirExprKind::Literal(self.float_literal(*value, ty, expr.span)?)
            }
            ExprKind::BoolLit(value) => HirExprKind::Literal(ConstValue::Bool(*value)),
            ExprKind::StringLit(value) => HirExprKind::Literal(ConstValue::String(value.clone())),
            ExprKind::Name(ident) => {
                let symbol = self.symbol_at(ident, "name")?;
                match self
                    .resolution
                    .symbols()
                    .get(symbol)
                    .map(|symbol| symbol.kind)
                {
                    Some(SymbolKind::Local | SymbolKind::Parameter | SymbolKind::Result) => {
                        HirExprKind::Local(symbol)
                    }
                    Some(SymbolKind::Function | SymbolKind::Builtin) => {
                        HirExprKind::FunctionRef(symbol)
                    }
                    None => {
                        return Err(self.internal(
                            ident.span,
                            format!("missing symbol record for `{}`", ident.name),
                        ));
                    }
                }
            }
            ExprKind::Unary { op, operand } => {
                if *op == UnaryOp::Neg
                    && let ExprKind::IntLit(magnitude) = &operand.kind
                {
                    let value = self.negative_integer_literal(*magnitude, ty, expr.span)?;
                    HirExprKind::Literal(value)
                } else {
                    HirExprKind::Unary {
                        op: *op,
                        operand: Box::new(self.lower_expr(operand)?),
                    }
                }
            }
            ExprKind::Binary { op, left, right } => HirExprKind::Binary {
                op: *op,
                left: Box::new(self.lower_expr(left)?),
                right: Box::new(self.lower_expr(right)?),
            },
            ExprKind::Call { callee, args } => {
                let target = self.lower_call_target(callee)?;
                let mut lowered_args = Vec::with_capacity(args.len());
                for arg in args {
                    lowered_args.push(self.lower_expr(arg)?);
                }
                HirExprKind::Call {
                    target,
                    args: lowered_args,
                }
            }
            ExprKind::Member { object, field } => HirExprKind::Member {
                object: Box::new(self.lower_expr(object)?),
                field: field.name.clone(),
            },
            ExprKind::Index { object, index } => HirExprKind::Index {
                object: Box::new(self.lower_expr(object)?),
                index: Box::new(self.lower_expr(index)?),
            },
        };
        Ok(HirExpr {
            kind,
            ty,
            span: expr.span,
        })
    }

    fn lower_call_target(&self, callee: &Expr) -> Result<CallTarget, Box<Diagnostic>> {
        let ExprKind::Name(ident) = &callee.kind else {
            return Err(self.internal(
                callee.span,
                "call target is not a named function or builtin",
            ));
        };
        let symbol = self.symbol_at(ident, "call target")?;
        match self
            .resolution
            .symbols()
            .get(symbol)
            .map(|symbol| symbol.kind)
        {
            Some(SymbolKind::Builtin) => Ok(CallTarget::Print),
            Some(SymbolKind::Function) => Ok(CallTarget::Function(symbol)),
            _ => Err(self.internal(
                callee.span,
                format!("call target `{}` is not callable", ident.name),
            )),
        }
    }

    fn integer_literal(
        &self,
        value: u128,
        ty: Type,
        span: SourceSpan,
    ) -> Result<ConstValue, Box<Diagnostic>> {
        match ty.as_primitive() {
            Some(primitive) if primitive.is_signed_integer() => {
                let value = i64::try_from(value).map_err(|_| {
                    self.internal(span, "signed integer literal does not fit in i64")
                })?;
                let constant = ConstValue::Int(value);
                if constant.matches_type(ty) {
                    Ok(constant)
                } else {
                    Err(self.internal(span, format!("integer literal {value} does not fit `{ty}`")))
                }
            }
            Some(primitive) if primitive.is_unsigned_integer() => {
                let value = u64::try_from(value).map_err(|_| {
                    self.internal(span, "unsigned integer literal does not fit in u64")
                })?;
                let constant = ConstValue::Uint(value);
                if constant.matches_type(ty) {
                    Ok(constant)
                } else {
                    Err(self.internal(span, format!("integer literal {value} does not fit `{ty}`")))
                }
            }
            _ => Err(self.internal(span, format!("integer literal has non-integer type `{ty}`"))),
        }
    }

    fn negative_integer_literal(
        &self,
        magnitude: u128,
        ty: Type,
        span: SourceSpan,
    ) -> Result<ConstValue, Box<Diagnostic>> {
        let Some(primitive) = ty.as_primitive() else {
            return Err(self.internal(span, "negative literal has invalid type"));
        };
        if !primitive.is_signed_integer() {
            return Err(self.internal(
                span,
                format!("negative integer literal has non-signed type `{ty}`"),
            ));
        }
        let magnitude = i128::try_from(magnitude)
            .map_err(|_| self.internal(span, "integer literal magnitude is too large"))?;
        let value = i64::try_from(-magnitude)
            .map_err(|_| self.internal(span, "negative integer literal does not fit in i64"))?;
        let constant = ConstValue::Int(value);
        if constant.matches_type(ty) {
            Ok(constant)
        } else {
            Err(self.internal(
                span,
                format!("integer literal -{magnitude} does not fit `{ty}`"),
            ))
        }
    }

    fn float_literal(
        &self,
        value: f64,
        ty: Type,
        span: SourceSpan,
    ) -> Result<ConstValue, Box<Diagnostic>> {
        match ty.as_primitive() {
            Some(Primitive::F32) => Ok(ConstValue::Float32(value as f32)),
            Some(Primitive::F64 | Primitive::Float) => Ok(ConstValue::Float64(value)),
            _ => Err(self.internal(span, format!("float literal has non-float type `{ty}`"))),
        }
    }
}
