//! Type inference and checking for the Phase 1 foundation.

use std::collections::HashMap;

use yom_ast::{
    AssignOp, BinaryOp, Block, ContractClause, Expr, ExprKind, Function, Ident, Module, Stmt,
    StmtKind, TypeExpr, UnaryOp,
};
use yom_diagnostics::{Diagnostic, DiagnosticCode};
use yom_resolve::{Resolution, SymbolId, SymbolKind};
use yom_source::SourceSpan;

use crate::ops::{negative_literal_fits, unsigned_literal_fits};
use crate::primitive::{Primitive, Type};

/// Side tables produced by type checking for later HIR lowering.
#[derive(Clone, Debug, Default)]
pub struct TypeInfo {
    expr_types: Vec<(SourceSpan, Type)>,
    symbol_types: Vec<(SymbolId, Type)>,
    function_returns: Vec<(SymbolId, Type)>,
}

impl TypeInfo {
    /// Returns the checked type recorded for an expression span.
    pub fn expr_type(&self, span: SourceSpan) -> Option<Type> {
        self.expr_types
            .iter()
            .rev()
            .find(|(recorded, _)| *recorded == span)
            .map(|(_, ty)| *ty)
    }

    /// Returns the inferred/declared type of a local, parameter or symbol.
    pub fn symbol_type(&self, symbol: SymbolId) -> Option<Type> {
        self.symbol_types
            .iter()
            .rev()
            .find(|(recorded, _)| *recorded == symbol)
            .map(|(_, ty)| *ty)
    }

    /// Returns the declared return type of a function symbol.
    pub fn function_return_type(&self, symbol: SymbolId) -> Option<Type> {
        self.function_returns
            .iter()
            .rev()
            .find(|(recorded, _)| *recorded == symbol)
            .map(|(_, ty)| *ty)
    }

    fn record_expr(&mut self, span: SourceSpan, ty: Type) {
        self.expr_types.push((span, ty));
    }

    fn record_symbol(&mut self, symbol: SymbolId, ty: Type) {
        self.symbol_types.push((symbol, ty));
    }

    fn record_function_return(&mut self, symbol: SymbolId, ty: Type) {
        self.function_returns.push((symbol, ty));
    }
}

/// The result of type checking one module.
#[derive(Clone, Debug)]
pub struct TypeCheckResult {
    /// Side tables for HIR lowering.
    pub info: TypeInfo,
    /// Type/name diagnostics (`E2xxx`).
    pub diagnostics: Vec<Diagnostic>,
}

impl TypeCheckResult {
    /// Returns whether any type error was reported.
    pub fn has_errors(&self) -> bool {
        !self.diagnostics.is_empty()
    }
}

/// Type-checks `module` using its name resolution.
///
/// The function assumes `resolution` was produced from `module`; it is
/// resilient to missing resolution entries for recovery tests. It never runs
/// after resolution errors in the compiler pipeline.
pub fn check_module(module: &Module, resolution: &Resolution) -> TypeCheckResult {
    let mut checker = TypeChecker::new(resolution);
    checker.check_module(module);
    TypeCheckResult {
        info: checker.info,
        diagnostics: checker.diagnostics,
    }
}

#[derive(Clone, Debug)]
struct FunctionSig {
    params: Vec<Type>,
    return_type: Type,
}

struct TypeChecker<'a> {
    resolution: &'a Resolution,
    info: TypeInfo,
    diagnostics: Vec<Diagnostic>,
    signatures: HashMap<SymbolId, FunctionSig>,
    local_types: HashMap<SymbolId, Type>,
    current_return: Type,
    loop_depth: usize,
}

impl<'a> TypeChecker<'a> {
    fn new(resolution: &'a Resolution) -> Self {
        Self {
            resolution,
            info: TypeInfo::default(),
            diagnostics: Vec::new(),
            signatures: HashMap::new(),
            local_types: HashMap::new(),
            current_return: Type::void(),
            loop_depth: 0,
        }
    }

    fn error(&mut self, code: DiagnosticCode, message: impl Into<String>, span: SourceSpan) {
        self.diagnostics
            .push(Diagnostic::error(code, message).with_span(span));
    }

    fn check_module(&mut self, module: &Module) {
        // First pass: resolve signatures, parameter/local symbol types and the
        // entry point contract.
        for function in &module.functions {
            self.declare_function_signature(function);
        }

        // Second pass: check function bodies.
        for function in &module.functions {
            let signature = self
                .resolution
                .symbol_at(function.name.span)
                .and_then(|symbol| self.signatures.get(&symbol).cloned());
            let (return_type, has_signature) = match signature {
                Some(signature) => (signature.return_type, true),
                None => (Type::Error, false),
            };
            self.current_return = return_type;
            self.local_types.clear();
            self.loop_depth = 0;
            for clause in &function.contracts {
                self.check_contract_clause(clause);
            }
            self.check_block(&function.body);
            if has_signature
                && !return_type.is_error()
                && !return_type.is_void()
                && !block_always_returns(&function.body)
            {
                self.error(
                    DiagnosticCode::MISSING_RETURN,
                    format!("not all paths return a value of type `{return_type}`"),
                    function.name.span,
                );
            }
        }

        // Test bodies behave like void functions with their own local scope.
        for test in &module.tests {
            self.current_return = Type::void();
            self.local_types.clear();
            self.loop_depth = 0;
            self.check_block(&test.body);
        }
    }

    fn declare_function_signature(&mut self, function: &Function) {
        let Some(symbol) = self.resolution.symbol_at(function.name.span) else {
            return;
        };
        let mut params = Vec::with_capacity(function.params.len());
        for param in &function.params {
            let ty = self.resolve_type(&param.ty, false);
            params.push(ty);
            if let Some(param_symbol) = self.resolution.symbol_at(param.name.span) {
                self.info.record_symbol(param_symbol, ty);
            }
        }
        let return_type = match &function.return_type {
            Some(ty) => self.resolve_type(ty, true),
            None => Type::void(),
        };
        self.info.record_function_return(symbol, return_type);

        if function.name.name == "main"
            && (!params.is_empty() || !(return_type.is_void() || return_type == Type::int()))
        {
            self.error(
                DiagnosticCode::INVALID_CONTROL_FLOW,
                "entry point `main` must take no parameters and return `void` or `int`",
                function.name.span,
            );
        }

        self.signatures.insert(
            symbol,
            FunctionSig {
                params,
                return_type,
            },
        );
    }

    fn resolve_type(&mut self, ty: &TypeExpr, allow_void: bool) -> Type {
        match Primitive::from_name(&ty.name.name) {
            Some(Primitive::Void) if !allow_void => {
                self.error(
                    DiagnosticCode::UNKNOWN_TYPE,
                    "`void` is only valid as a function return type",
                    ty.span,
                );
                Type::Error
            }
            Some(primitive) => Type::Primitive(primitive),
            None => {
                self.error(
                    DiagnosticCode::UNKNOWN_TYPE,
                    format!("unknown type `{}`", ty.name.name),
                    ty.span,
                );
                Type::Error
            }
        }
    }

    fn check_contract_clause(&mut self, clause: &ContractClause) {
        let mut call_spans = Vec::new();
        collect_contract_calls(&clause.expr, &mut call_spans);
        if !call_spans.is_empty() {
            for span in call_spans {
                self.error(
                    DiagnosticCode::CONTRACT_NOT_PURE,
                    "contract expressions must be pure; calls are not allowed in Phase 1 contracts",
                    span,
                );
            }
            return;
        }
        let actual = self.infer_expr(&clause.expr, None);
        if !actual.is_error() && actual != Type::bool() {
            self.error(
                DiagnosticCode::CONTRACT_NOT_BOOL,
                format!("contract expression must have type `bool`, found `{actual}`"),
                clause.expr.span,
            );
        }
    }

    fn check_block(&mut self, block: &Block) {
        for statement in &block.statements {
            self.check_statement(statement);
        }
    }

    fn check_statement(&mut self, statement: &Stmt) {
        match &statement.kind {
            StmtKind::Let {
                name, ty, value, ..
            } => {
                let annotation = ty
                    .as_ref()
                    .map(|type_expr| self.resolve_type(type_expr, false));
                let value_ty = self.infer_expr(value, annotation);
                let binding_ty = match annotation {
                    Some(annotation) if annotation.is_error() => Type::Error,
                    Some(_) if value_ty.is_error() => Type::Error,
                    Some(annotation) => annotation,
                    None if value_ty.is_void() => {
                        self.error(
                            DiagnosticCode::TYPE_MISMATCH,
                            "cannot bind a value of type `void`",
                            value.span,
                        );
                        Type::Error
                    }
                    None => value_ty,
                };
                if let Some(symbol) = self.resolution.symbol_at(name.span) {
                    self.local_types.insert(symbol, binding_ty);
                    self.info.record_symbol(symbol, binding_ty);
                }
            }
            StmtKind::Assign { target, op, value } => {
                let symbol = self.resolution.symbol_at(target.span);
                let mut target_ty = Type::Error;
                let mut mutable = false;
                let mut found_symbol = false;
                if let Some(symbol_id) = symbol {
                    if let Some(info) = self.resolution.symbols().get(symbol_id) {
                        found_symbol = true;
                        mutable = info.mutable && info.kind == SymbolKind::Local;
                    }
                    target_ty = self
                        .local_types
                        .get(&symbol_id)
                        .copied()
                        .or_else(|| self.info.symbol_type(symbol_id))
                        .unwrap_or(Type::Error);
                }
                if !found_symbol {
                    self.error(
                        DiagnosticCode::UNDEFINED_NAME,
                        format!("undefined name `{}`", target.name),
                        target.span,
                    );
                } else if !mutable {
                    self.error(
                        DiagnosticCode::IMMUTABLE_ASSIGNMENT,
                        format!("cannot assign to immutable binding `{}`", target.name),
                        target.span,
                    );
                }

                match op {
                    AssignOp::Assign => {
                        let expected = if target_ty.is_error() {
                            None
                        } else {
                            Some(target_ty)
                        };
                        let _ = self.infer_expr(value, expected);
                    }
                    AssignOp::AddAssign | AssignOp::SubAssign => {
                        if !target_ty.is_error() && !target_ty.is_numeric() {
                            self.error(
                                DiagnosticCode::INVALID_OPERATION,
                                format!(
                                    "compound assignment requires a numeric binding, found `{target_ty}`"
                                ),
                                statement.span,
                            );
                            let _ = self.infer_expr(value, None);
                        } else {
                            let expected = if target_ty.is_error() {
                                None
                            } else {
                                Some(target_ty)
                            };
                            let _ = self.infer_expr(value, expected);
                        }
                    }
                }
            }
            StmtKind::Expr(expr) => {
                let _ = self.infer_expr(expr, None);
            }
            StmtKind::Return { value } => match (self.current_return, value) {
                (return_type, _) if return_type.is_error() => {
                    if let Some(value) = value {
                        let _ = self.infer_expr(value, None);
                    }
                }
                (return_type, None) if return_type.is_void() => {}
                (return_type, None) => {
                    self.error(
                        DiagnosticCode::TYPE_MISMATCH,
                        format!("missing return value of type `{return_type}`"),
                        statement.span,
                    );
                }
                (return_type, Some(value)) if return_type.is_void() => {
                    let value_ty = self.infer_expr(value, None);
                    if !value_ty.is_error() {
                        self.error(
                            DiagnosticCode::TYPE_MISMATCH,
                            "void function cannot return a value",
                            value.span,
                        );
                    }
                }
                (return_type, Some(value)) => {
                    let _ = self.infer_expr(value, Some(return_type));
                }
            },
            StmtKind::Assert { condition } => {
                let _ = self.infer_expr(condition, Some(Type::bool()));
            }
            StmtKind::If {
                condition,
                then_block,
                else_block,
            } => {
                let _ = self.infer_expr(condition, Some(Type::bool()));
                self.check_block(then_block);
                if let Some(else_block) = else_block {
                    self.check_block(else_block);
                }
            }
            StmtKind::While { condition, body } => {
                let _ = self.infer_expr(condition, Some(Type::bool()));
                self.loop_depth += 1;
                self.check_block(body);
                self.loop_depth -= 1;
            }
            StmtKind::Break => {
                if self.loop_depth == 0 {
                    self.error(
                        DiagnosticCode::INVALID_CONTROL_FLOW,
                        "`break` is only allowed inside a `while` loop",
                        statement.span,
                    );
                }
            }
            StmtKind::Continue => {
                if self.loop_depth == 0 {
                    self.error(
                        DiagnosticCode::INVALID_CONTROL_FLOW,
                        "`continue` is only allowed inside a `while` loop",
                        statement.span,
                    );
                }
            }
        }
    }

    fn infer_expr(&mut self, expr: &Expr, expected: Option<Type>) -> Type {
        let actual = self.infer_expr_inner(expr, expected);
        let final_type = match expected {
            Some(expected) if expected.is_error() || actual.is_error() => Type::Error,
            Some(expected) if actual != expected => {
                self.error(
                    DiagnosticCode::TYPE_MISMATCH,
                    format!("expected `{expected}`, found `{actual}`"),
                    expr.span,
                );
                Type::Error
            }
            Some(_) => actual,
            None => actual,
        };
        self.info.record_expr(expr.span, final_type);
        final_type
    }

    fn infer_expr_inner(&mut self, expr: &Expr, expected: Option<Type>) -> Type {
        match &expr.kind {
            ExprKind::IntLit(value) => self.infer_int_literal(*value, expected, expr.span),
            ExprKind::FloatLit(value) => self.infer_float_literal(*value, expected, expr.span),
            ExprKind::BoolLit(_) => Type::bool(),
            ExprKind::StringLit(_) => Type::Primitive(Primitive::String),
            ExprKind::Name(ident) => self.resolve_name_value(ident),
            ExprKind::Unary { op, operand } => self.infer_unary(*op, operand, expected, expr.span),
            ExprKind::Binary { op, left, right } => {
                self.infer_binary(*op, left, right, expected, expr.span)
            }
            ExprKind::Call { callee, args } => self.infer_call(callee, args, expr.span),
            ExprKind::Member { object, field } => {
                let object_ty = self.infer_expr(object, None);
                if !object_ty.is_error() {
                    self.error(
                        DiagnosticCode::INVALID_OPERATION,
                        format!(
                            "member access `.{}` is not supported for `{object_ty}` in Phase 1",
                            field.name
                        ),
                        expr.span,
                    );
                }
                Type::Error
            }
            ExprKind::Index { object, index } => {
                let object_ty = self.infer_expr(object, None);
                let _ = self.infer_expr(index, None);
                if !object_ty.is_error() {
                    self.error(
                        DiagnosticCode::INVALID_OPERATION,
                        format!("indexing is not supported for `{object_ty}` in Phase 1"),
                        expr.span,
                    );
                }
                Type::Error
            }
        }
    }

    fn infer_int_literal(&mut self, value: u128, expected: Option<Type>, span: SourceSpan) -> Type {
        let target = match expected {
            Some(expected) if expected.is_error() => return Type::Error,
            Some(expected) if expected.is_integer() => expected,
            _ => Type::int(),
        };
        if let Some(primitive) = target.as_primitive()
            && !unsigned_literal_fits(primitive, value)
        {
            self.error(
                DiagnosticCode::LITERAL_OUT_OF_RANGE,
                format!("integer literal {value} is out of range for `{target}`"),
                span,
            );
        }
        target
    }

    fn infer_float_literal(
        &mut self,
        value: f64,
        expected: Option<Type>,
        span: SourceSpan,
    ) -> Type {
        let target = match expected {
            Some(expected) if expected.is_error() => return Type::Error,
            Some(expected) if expected.is_float() => expected,
            _ => Type::Primitive(Primitive::Float),
        };
        if target == Type::Primitive(Primitive::F32) && !(value as f32).is_finite() {
            self.error(
                DiagnosticCode::LITERAL_OUT_OF_RANGE,
                "float literal is out of range for `f32`",
                span,
            );
        }
        target
    }

    fn resolve_name_value(&mut self, ident: &Ident) -> Type {
        let Some(symbol_id) = self.resolution.symbol_at(ident.span) else {
            // Resolution should have reported this; keep the checker usable on
            // partial resolution tables.
            return Type::Error;
        };
        let Some(kind) = self
            .resolution
            .symbols()
            .get(symbol_id)
            .map(|symbol| symbol.kind)
        else {
            return Type::Error;
        };
        match kind {
            SymbolKind::Local | SymbolKind::Parameter => self
                .local_types
                .get(&symbol_id)
                .copied()
                .or_else(|| self.info.symbol_type(symbol_id))
                .unwrap_or(Type::Error),
            SymbolKind::Result => {
                let ty = self.current_return;
                if self.info.symbol_type(symbol_id).is_none() {
                    self.info.record_symbol(symbol_id, ty);
                }
                ty
            }
            SymbolKind::Builtin | SymbolKind::Function => {
                self.error(
                    DiagnosticCode::INVALID_CALL,
                    format!(
                        "`{}` is a function and cannot be used as a value; call it with `(...)`",
                        ident.name
                    ),
                    ident.span,
                );
                Type::Error
            }
        }
    }

    fn infer_unary(
        &mut self,
        op: UnaryOp,
        operand: &Expr,
        expected: Option<Type>,
        span: SourceSpan,
    ) -> Type {
        match op {
            UnaryOp::Not => {
                let operand_ty = self.infer_expr(operand, Some(Type::bool()));
                if operand_ty.is_error() {
                    Type::Error
                } else {
                    Type::bool()
                }
            }
            UnaryOp::Neg => {
                if let ExprKind::IntLit(magnitude) = &operand.kind {
                    return self.infer_negative_int_literal(
                        *magnitude,
                        expected,
                        operand.span,
                        span,
                    );
                }
                let operand_expected = expected.filter(|ty| {
                    !ty.is_error()
                        && (ty
                            .as_primitive()
                            .is_some_and(|p| p.is_signed_integer() || p.is_float()))
                });
                let operand_ty = self.infer_expr(operand, operand_expected);
                if operand_ty.is_error() {
                    return Type::Error;
                }
                match operand_ty.as_primitive() {
                    Some(primitive) if primitive.is_signed_integer() || primitive.is_float() => {
                        operand_ty
                    }
                    Some(primitive) if primitive.is_unsigned_integer() => {
                        self.error(
                            DiagnosticCode::INVALID_OPERATION,
                            format!("cannot apply unary `-` to unsigned type `{operand_ty}`"),
                            span,
                        );
                        Type::Error
                    }
                    _ => {
                        self.error(
                            DiagnosticCode::INVALID_OPERATION,
                            format!("cannot apply unary `-` to `{operand_ty}`"),
                            span,
                        );
                        Type::Error
                    }
                }
            }
        }
    }

    fn infer_negative_int_literal(
        &mut self,
        magnitude: u128,
        expected: Option<Type>,
        operand_span: SourceSpan,
        span: SourceSpan,
    ) -> Type {
        let target = match expected {
            Some(expected) if expected.is_error() => return Type::Error,
            Some(expected) if expected.is_integer() => expected,
            _ => Type::int(),
        };
        if let Some(primitive) = target.as_primitive() {
            if !negative_literal_fits(primitive, magnitude) {
                self.error(
                    DiagnosticCode::LITERAL_OUT_OF_RANGE,
                    format!("integer literal -{magnitude} is out of range for `{target}`"),
                    span,
                );
            }
            // The inner literal is not independently range-checked: the
            // negated literal as a whole has been checked against the target.
            self.info.record_expr(operand_span, target);
        }
        target
    }

    fn infer_binary(
        &mut self,
        op: BinaryOp,
        left: &Expr,
        right: &Expr,
        expected: Option<Type>,
        span: SourceSpan,
    ) -> Type {
        match op {
            BinaryOp::And | BinaryOp::Or => {
                let left_ty = self.infer_expr(left, Some(Type::bool()));
                let right_ty = self.infer_expr(right, Some(Type::bool()));
                if left_ty.is_error() || right_ty.is_error() {
                    Type::Error
                } else {
                    Type::bool()
                }
            }
            BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Rem => {
                let forced = expected.filter(|ty| ty.is_numeric());
                let (left_ty, right_ty) =
                    self.infer_operand_pair(left, right, forced, |ty| ty.is_numeric());
                if left_ty.is_error() || right_ty.is_error() {
                    return Type::Error;
                }
                if left_ty != right_ty {
                    self.error(
                        DiagnosticCode::TYPE_MISMATCH,
                        format!(
                            "operator `{}` requires operands of the same type, found `{left_ty}` and `{right_ty}`",
                            binary_op_name(op)
                        ),
                        span,
                    );
                    return Type::Error;
                }
                if !left_ty.is_numeric() {
                    self.error(
                        DiagnosticCode::INVALID_OPERATION,
                        format!(
                            "operator `{}` is not valid for `{left_ty}`",
                            binary_op_name(op)
                        ),
                        span,
                    );
                    return Type::Error;
                }
                if op == BinaryOp::Rem && left_ty.is_float() {
                    self.error(
                        DiagnosticCode::INVALID_OPERATION,
                        format!("operator `%` is only valid for integers, found `{left_ty}`"),
                        span,
                    );
                    return Type::Error;
                }
                left_ty
            }
            BinaryOp::Eq | BinaryOp::Ne => {
                let (left_ty, right_ty) =
                    self.infer_operand_pair(left, right, None, |ty| ty.is_value_type());
                self.check_comparison_result(left_ty, right_ty, op, span, true)
            }
            BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge => {
                let (left_ty, right_ty) =
                    self.infer_operand_pair(left, right, None, |ty| ty.is_numeric());
                self.check_comparison_result(left_ty, right_ty, op, span, false)
            }
        }
    }

    fn check_comparison_result(
        &mut self,
        left_ty: Type,
        right_ty: Type,
        op: BinaryOp,
        span: SourceSpan,
        equality: bool,
    ) -> Type {
        if left_ty.is_error() || right_ty.is_error() {
            return Type::Error;
        }
        if left_ty != right_ty {
            self.error(
                DiagnosticCode::TYPE_MISMATCH,
                format!(
                    "operator `{}` requires operands of the same type, found `{left_ty}` and `{right_ty}`",
                    binary_op_name(op)
                ),
                span,
            );
            return Type::Error;
        }
        let valid = if equality {
            left_ty.is_value_type()
        } else {
            left_ty.is_numeric()
        };
        if !valid {
            self.error(
                DiagnosticCode::INVALID_OPERATION,
                format!(
                    "operator `{}` is not valid for `{left_ty}`",
                    binary_op_name(op)
                ),
                span,
            );
            return Type::Error;
        }
        Type::bool()
    }

    fn infer_operand_pair(
        &mut self,
        left: &Expr,
        right: &Expr,
        forced: Option<Type>,
        compatible: impl Fn(Type) -> bool,
    ) -> (Type, Type) {
        if let Some(target) = forced {
            let left_ty = self.infer_expr(left, Some(target));
            let right_ty = self.infer_expr(right, Some(target));
            return (left_ty, right_ty);
        }
        let left_literal = is_untyped_numeric_literal(left);
        let right_literal = is_untyped_numeric_literal(right);
        if left_literal && !right_literal {
            let right_ty = self.infer_expr(right, None);
            let target = if compatible(right_ty) {
                Some(right_ty)
            } else {
                None
            };
            let left_ty = self.infer_expr(left, target);
            (left_ty, right_ty)
        } else {
            let left_ty = self.infer_expr(left, None);
            let target = if compatible(left_ty) {
                Some(left_ty)
            } else {
                None
            };
            let right_ty = self.infer_expr(right, target);
            (left_ty, right_ty)
        }
    }

    fn infer_call(&mut self, callee: &Expr, args: &[Expr], span: SourceSpan) -> Type {
        if let ExprKind::Name(ident) = &callee.kind {
            // Function and builtin names have no first-class value type.
            self.info.record_expr(callee.span, Type::Error);
            let Some(symbol_id) = self.resolution.symbol_at(ident.span) else {
                for arg in args {
                    let _ = self.infer_expr(arg, None);
                }
                return Type::Error;
            };
            let Some((kind, name)) = self
                .resolution
                .symbols()
                .get(symbol_id)
                .map(|symbol| (symbol.kind, symbol.name.clone()))
            else {
                for arg in args {
                    let _ = self.infer_expr(arg, None);
                }
                return Type::Error;
            };
            match kind {
                SymbolKind::Builtin => {
                    if args.len() != 1 {
                        self.error(
                            DiagnosticCode::INVALID_CALL,
                            format!("`print` expects exactly 1 argument, found {}", args.len()),
                            span,
                        );
                    }
                    for arg in args {
                        let arg_ty = self.infer_expr(arg, None);
                        if !arg_ty.is_error() && !arg_ty.is_printable() {
                            self.error(
                                DiagnosticCode::INVALID_CALL,
                                format!("`print` cannot print a value of type `{arg_ty}`"),
                                arg.span,
                            );
                        }
                    }
                    Type::void()
                }
                SymbolKind::Function => {
                    let signature = self.signatures.get(&symbol_id).cloned();
                    match signature {
                        Some(signature) => {
                            if args.len() != signature.params.len() {
                                self.error(
                                    DiagnosticCode::INVALID_CALL,
                                    format!(
                                        "function `{name}` expects {} argument(s), found {}",
                                        signature.params.len(),
                                        args.len()
                                    ),
                                    span,
                                );
                            }
                            for (index, arg) in args.iter().enumerate() {
                                let expected = signature.params.get(index).copied();
                                let _ = self.infer_expr(arg, expected);
                            }
                            signature.return_type
                        }
                        None => {
                            for arg in args {
                                let _ = self.infer_expr(arg, None);
                            }
                            Type::Error
                        }
                    }
                }
                SymbolKind::Local | SymbolKind::Parameter | SymbolKind::Result => {
                    self.error(
                        DiagnosticCode::INVALID_CALL,
                        format!("`{name}` is not callable"),
                        callee.span,
                    );
                    for arg in args {
                        let _ = self.infer_expr(arg, None);
                    }
                    Type::Error
                }
            }
        } else {
            let _ = self.infer_expr(callee, None);
            self.error(
                DiagnosticCode::INVALID_CALL,
                "expression is not callable in Phase 1; call a named function or `print`",
                callee.span,
            );
            for arg in args {
                let _ = self.infer_expr(arg, None);
            }
            Type::Error
        }
    }
}

fn collect_contract_calls(expr: &Expr, spans: &mut Vec<SourceSpan>) {
    match &expr.kind {
        ExprKind::IntLit(_)
        | ExprKind::FloatLit(_)
        | ExprKind::BoolLit(_)
        | ExprKind::StringLit(_)
        | ExprKind::Name(_) => {}
        ExprKind::Unary { operand, .. } => collect_contract_calls(operand, spans),
        ExprKind::Binary { left, right, .. } => {
            collect_contract_calls(left, spans);
            collect_contract_calls(right, spans);
        }
        ExprKind::Call { callee, args } => {
            spans.push(expr.span);
            collect_contract_calls(callee, spans);
            for arg in args {
                collect_contract_calls(arg, spans);
            }
        }
        ExprKind::Member { object, .. } => collect_contract_calls(object, spans),
        ExprKind::Index { object, index } => {
            collect_contract_calls(object, spans);
            collect_contract_calls(index, spans);
        }
    }
}

fn is_untyped_numeric_literal(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::IntLit(_) | ExprKind::FloatLit(_) => true,
        ExprKind::Unary {
            op: UnaryOp::Neg,
            operand,
        } => matches!(operand.kind, ExprKind::IntLit(_) | ExprKind::FloatLit(_)),
        _ => false,
    }
}

fn binary_op_name(op: BinaryOp) -> &'static str {
    match op {
        BinaryOp::Add => "+",
        BinaryOp::Sub => "-",
        BinaryOp::Mul => "*",
        BinaryOp::Div => "/",
        BinaryOp::Rem => "%",
        BinaryOp::Eq => "==",
        BinaryOp::Ne => "!=",
        BinaryOp::Lt => "<",
        BinaryOp::Le => "<=",
        BinaryOp::Gt => ">",
        BinaryOp::Ge => ">=",
        BinaryOp::And => "and",
        BinaryOp::Or => "or",
    }
}

fn block_always_returns(block: &Block) -> bool {
    block.statements.iter().any(statement_always_returns)
}

fn statement_always_returns(statement: &Stmt) -> bool {
    match &statement.kind {
        StmtKind::Return { .. } => true,
        StmtKind::If {
            then_block,
            else_block: Some(else_block),
            ..
        } => block_always_returns(then_block) && block_always_returns(else_block),
        _ => false,
    }
}
