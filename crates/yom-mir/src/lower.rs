//! Lowering typed HIR into non-SSA control-flow MIR.

use std::collections::HashMap;

use yom_diagnostics::{Diagnostic, DiagnosticCode};
use yom_hir::{
    AssignOp, BinaryOp as HirBinaryOp, CallTarget, ConstValue, ContractKind, HirBlock,
    HirContractClause, HirExpr, HirExprKind, HirFunction, HirModule, HirStmt, HirStmtKind, HirTest,
};
use yom_resolve::SymbolId;
use yom_source::SourceSpan;
use yom_types::Type;

use crate::ir::{
    BasicBlock, BinaryOp, BlockId, Instruction, InstructionKind, LocalId, MirFunction, MirLocal,
    MirModule, MirTest, Operand, Terminator, TerminatorKind, TrapKind,
};

/// Lowers a typed HIR module into MIR functions and tests.
///
/// Inconsistent HIR (for example a missing local symbol or void expression
/// used as a value) is reported as an internal `E9001` diagnostic instead of
/// panicking.
pub fn lower_module(module: &HirModule) -> Result<MirModule, Box<Diagnostic>> {
    let mut functions = Vec::with_capacity(module.functions.len());
    for function in &module.functions {
        functions.push(lower_function(function)?);
    }
    let mut tests = Vec::with_capacity(module.tests.len());
    for (index, test) in module.tests.iter().enumerate() {
        tests.push(lower_test(index, test)?);
    }
    Ok(MirModule { functions, tests })
}

fn lower_function(function: &HirFunction) -> Result<MirFunction, Box<Diagnostic>> {
    let requires: Vec<HirContractClause> = function
        .contracts
        .iter()
        .filter(|clause| clause.kind == ContractKind::Requires)
        .cloned()
        .collect();
    let ensures: Vec<HirContractClause> = function
        .contracts
        .iter()
        .filter(|clause| clause.kind == ContractKind::Ensures)
        .cloned()
        .collect();
    let return_void = function.return_type.is_void();
    let mut lowerer = FunctionLowerer::new(function.return_type, function.span, ensures);

    let mut params = Vec::with_capacity(function.params.len());
    for param in &function.params {
        if lowerer.symbols.contains_key(&param.symbol) {
            return Err(lowerer.internal(
                param.span,
                format!("duplicate parameter symbol for `{}`", param.name),
            ));
        }
        let local = lowerer.add_local(param.ty, &param.name, Some(param.span), false, true);
        lowerer.symbols.insert(param.symbol, local);
        params.push(local);
    }

    if !return_void && lowerer.has_ensures() {
        let result_local = lowerer.add_local(
            function.return_type,
            "$result",
            Some(function.span),
            false,
            false,
        );
        lowerer.result_local = Some(result_local);
        if let Some(result_symbol) = function.result_symbol
            && lowerer
                .symbols
                .insert(result_symbol, result_local)
                .is_some()
        {
            return Err(lowerer.internal(
                function.span,
                "result pseudo-binding symbol conflicts with a parameter",
            ));
        }
    }
    if lowerer.has_ensures() {
        let ensures_entry = lowerer.new_block(function.span);
        lowerer.ensures_entry = Some(ensures_entry);
    }

    // Preconditions execute in source order in the entry block, before any
    // body instruction. Each false clause branches to its own trap block.
    for clause in &requires {
        lowerer.lower_contract_check(clause, TrapKind::PreconditionFailed)?;
    }

    lowerer.lower_block(&function.body)?;
    let (locals, blocks) = lowerer.finish()?;
    Ok(MirFunction {
        symbol: Some(function.symbol),
        name: function.name.clone(),
        params,
        locals,
        blocks,
        return_type: function.return_type,
        span: function.span,
    })
}

fn lower_test(index: usize, test: &HirTest) -> Result<MirTest, Box<Diagnostic>> {
    let mut lowerer = FunctionLowerer::new(Type::void(), test.span, Vec::new());
    lowerer.lower_block(&test.body)?;
    let (locals, blocks) = lowerer.finish()?;
    let function = MirFunction {
        symbol: None,
        name: format!("test #{index}"),
        params: Vec::new(),
        locals,
        blocks,
        return_type: Type::void(),
        span: test.span,
    };
    Ok(MirTest {
        name: test.name.clone(),
        span: test.span,
        function,
    })
}

struct OpenBlock {
    instructions: Vec<Instruction>,
    terminator: Option<Terminator>,
    span: SourceSpan,
}

impl OpenBlock {
    fn new(span: SourceSpan) -> Self {
        Self {
            instructions: Vec::new(),
            terminator: None,
            span,
        }
    }
}

#[derive(Clone, Copy)]
struct LoopTargets {
    break_block: BlockId,
    continue_block: BlockId,
}

struct FunctionLowerer {
    locals: Vec<MirLocal>,
    blocks: Vec<OpenBlock>,
    current: usize,
    symbols: HashMap<SymbolId, LocalId>,
    loops: Vec<LoopTargets>,
    return_type: Type,
    ensures: Vec<HirContractClause>,
    ensures_entry: Option<BlockId>,
    result_local: Option<LocalId>,
}

impl FunctionLowerer {
    fn new(return_type: Type, entry_span: SourceSpan, ensures: Vec<HirContractClause>) -> Self {
        Self {
            locals: Vec::new(),
            blocks: vec![OpenBlock::new(entry_span)],
            current: 0,
            symbols: HashMap::new(),
            loops: Vec::new(),
            return_type,
            ensures,
            ensures_entry: None,
            result_local: None,
        }
    }

    fn has_ensures(&self) -> bool {
        !self.ensures.is_empty()
    }

    fn internal(&self, span: SourceSpan, message: impl Into<String>) -> Box<Diagnostic> {
        Box::new(
            Diagnostic::error(
                DiagnosticCode::INTERNAL_ERROR,
                format!("internal compiler error: {}", message.into()),
            )
            .with_span(span),
        )
    }

    fn add_local(
        &mut self,
        ty: Type,
        name: &str,
        span: Option<SourceSpan>,
        mutable: bool,
        is_param: bool,
    ) -> LocalId {
        let id = LocalId::from_index(self.locals.len());
        self.locals.push(MirLocal {
            ty,
            name: name.to_owned(),
            span,
            mutable,
            is_param,
        });
        id
    }

    fn temp_local(&mut self, ty: Type, span: SourceSpan, label: &str) -> LocalId {
        self.add_local(ty, label, Some(span), false, false)
    }

    fn lookup_symbol(
        &self,
        symbol: SymbolId,
        span: SourceSpan,
    ) -> Result<LocalId, Box<Diagnostic>> {
        self.symbols
            .get(&symbol)
            .copied()
            .ok_or_else(|| self.internal(span, format!("no MIR local for symbol {symbol}")))
    }

    fn new_block(&mut self, span: SourceSpan) -> BlockId {
        let id = BlockId::from_index(self.blocks.len());
        self.blocks.push(OpenBlock::new(span));
        id
    }

    fn set_current(&mut self, block: BlockId) {
        self.current = block.index();
    }

    fn current_terminated(&self) -> bool {
        self.blocks[self.current].terminator.is_some()
    }

    fn ensure_open(&mut self, span: SourceSpan) {
        if self.current_terminated() {
            let block = self.new_block(span);
            self.current = block.index();
        }
    }

    fn emit(&mut self, kind: InstructionKind, span: SourceSpan) {
        self.blocks[self.current]
            .instructions
            .push(Instruction { kind, span });
    }

    fn terminate(&mut self, kind: TerminatorKind, span: SourceSpan) {
        if self.blocks[self.current].terminator.is_none() {
            self.blocks[self.current].terminator = Some(Terminator { kind, span });
        }
    }

    fn lower_contract_check(
        &mut self,
        clause: &HirContractClause,
        trap_kind: TrapKind,
    ) -> Result<(), Box<Diagnostic>> {
        let Some(condition) = self.lower_expr(&clause.expr)? else {
            return Err(self.internal(clause.span, "void contract predicate in HIR"));
        };
        let ok_block = self.new_block(clause.span);
        let fail_block = self.new_block(clause.span);
        self.terminate(
            TerminatorKind::Branch {
                condition,
                then_block: ok_block,
                else_block: fail_block,
            },
            clause.span,
        );
        self.set_current(fail_block);
        self.terminate(TerminatorKind::Trap { kind: trap_kind }, clause.span);
        self.set_current(ok_block);
        Ok(())
    }

    fn finish(mut self) -> Result<(Vec<MirLocal>, Vec<BasicBlock>), Box<Diagnostic>> {
        let return_void = self.return_type.is_void();
        let ensures_entry = self.ensures_entry;
        let ensures_entry_index = ensures_entry.map(BlockId::index);

        // Open fallthrough/dead blocks: void functions route normal fallthrough
        // through the shared ensures block when present; non-void fallthrough is
        // unreachable (all-path return checking already rejected reachable
        // fallthrough).
        for index in 0..self.blocks.len() {
            if Some(index) == ensures_entry_index || self.blocks[index].terminator.is_some() {
                continue;
            }
            let kind = if return_void {
                match ensures_entry {
                    Some(target) => TerminatorKind::Goto { target },
                    None => TerminatorKind::Return { value: None },
                }
            } else {
                TerminatorKind::Trap {
                    kind: TrapKind::Unreachable,
                }
            };
            let span = self.blocks[index].span;
            self.blocks[index].terminator = Some(Terminator { kind, span });
        }

        // Emit the shared ensures block: every normal return (and implicit void
        // fallthrough) reaches here exactly once; the return value lives in the
        // single result local and is returned after all ensures pass.
        if let Some(entry) = ensures_entry {
            self.set_current(entry);
            let ensures = std::mem::take(&mut self.ensures);
            for clause in &ensures {
                self.lower_contract_check(clause, TrapKind::PostconditionFailed)?;
            }
            let return_value = if return_void {
                None
            } else {
                let Some(result_local) = self.result_local else {
                    return Err(self.internal(
                        self.blocks[0].span,
                        "missing result local for postconditions",
                    ));
                };
                Some(Operand::Local(result_local))
            };
            let span = self.blocks[0].span;
            self.terminate(
                TerminatorKind::Return {
                    value: return_value,
                },
                span,
            );
        }

        let mut blocks = Vec::with_capacity(self.blocks.len());
        for open in self.blocks.drain(..) {
            let terminator = open.terminator.unwrap_or(Terminator {
                kind: TerminatorKind::Trap {
                    kind: TrapKind::Unreachable,
                },
                span: open.span,
            });
            blocks.push(BasicBlock {
                instructions: open.instructions,
                terminator,
                span: open.span,
            });
        }
        Ok((self.locals, blocks))
    }

    fn lower_block(&mut self, block: &HirBlock) -> Result<(), Box<Diagnostic>> {
        for statement in &block.statements {
            self.ensure_open(statement.span);
            self.lower_statement(statement)?;
        }
        Ok(())
    }

    fn lower_statement(&mut self, statement: &HirStmt) -> Result<(), Box<Diagnostic>> {
        match &statement.kind {
            HirStmtKind::Let {
                symbol,
                name,
                mutable,
                ty,
                value,
            } => {
                let Some(operand) = self.lower_expr(value)? else {
                    return Err(self.internal(value.span, "void expression in binding initializer"));
                };
                if ty.is_error() || ty.is_void() {
                    return Err(self.internal(statement.span, format!("invalid local type `{ty}`")));
                }
                if self.symbols.contains_key(symbol) {
                    return Err(self.internal(
                        statement.span,
                        format!("duplicate local symbol for `{name}`"),
                    ));
                }
                let local = self.add_local(*ty, name, Some(statement.span), *mutable, false);
                self.symbols.insert(*symbol, local);
                self.emit(
                    InstructionKind::Copy {
                        dest: local,
                        source: operand,
                    },
                    statement.span,
                );
            }
            HirStmtKind::Assign {
                target,
                target_ty,
                op,
                value,
            } => {
                let Some(rhs) = self.lower_expr(value)? else {
                    return Err(self.internal(value.span, "void expression in assignment"));
                };
                let dest = self.lookup_symbol(*target, statement.span)?;
                match op {
                    AssignOp::Assign => {
                        self.emit(InstructionKind::Copy { dest, source: rhs }, statement.span);
                    }
                    AssignOp::AddAssign | AssignOp::SubAssign => {
                        let op = if *op == AssignOp::AddAssign {
                            BinaryOp::Add
                        } else {
                            BinaryOp::Sub
                        };
                        let temp = self.temp_local(*target_ty, statement.span, "assign_tmp");
                        self.emit(
                            InstructionKind::Binary {
                                dest: temp,
                                op,
                                operand_ty: *target_ty,
                                lhs: Operand::Local(dest),
                                rhs,
                            },
                            statement.span,
                        );
                        self.emit(
                            InstructionKind::Copy {
                                dest,
                                source: Operand::Local(temp),
                            },
                            statement.span,
                        );
                    }
                }
            }
            HirStmtKind::Expr(expr) => {
                let _ = self.lower_expr(expr)?;
            }
            HirStmtKind::Return { value } => {
                let operand = match value {
                    Some(expr) => Some(
                        self.lower_expr(expr)?
                            .ok_or_else(|| self.internal(expr.span, "void return value"))?,
                    ),
                    None => None,
                };
                if let Some(ensures_entry) = self.ensures_entry {
                    if self.return_type.is_void() {
                        if operand.is_some() {
                            return Err(
                                self.internal(statement.span, "void return with a value in HIR")
                            );
                        }
                    } else {
                        let Some(operand) = operand else {
                            return Err(self
                                .internal(statement.span, "value return without operand in HIR"));
                        };
                        let Some(result_local) = self.result_local else {
                            return Err(self.internal(
                                statement.span,
                                "missing result local for postconditions",
                            ));
                        };
                        self.emit(
                            InstructionKind::Copy {
                                dest: result_local,
                                source: operand,
                            },
                            statement.span,
                        );
                    }
                    self.terminate(
                        TerminatorKind::Goto {
                            target: ensures_entry,
                        },
                        statement.span,
                    );
                } else {
                    self.terminate(TerminatorKind::Return { value: operand }, statement.span);
                }
            }
            HirStmtKind::Assert { condition } => {
                let Some(condition) = self.lower_expr(condition)? else {
                    return Err(self.internal(statement.span, "void assert condition"));
                };
                let ok_block = self.new_block(statement.span);
                let fail_block = self.new_block(statement.span);
                self.terminate(
                    TerminatorKind::Branch {
                        condition,
                        then_block: ok_block,
                        else_block: fail_block,
                    },
                    statement.span,
                );
                self.set_current(fail_block);
                self.terminate(
                    TerminatorKind::Trap {
                        kind: TrapKind::AssertionFailed,
                    },
                    statement.span,
                );
                self.set_current(ok_block);
            }
            HirStmtKind::If {
                condition,
                then_block,
                else_block,
            } => {
                let Some(condition) = self.lower_expr(condition)? else {
                    return Err(self.internal(statement.span, "void if condition"));
                };
                let then_id = self.new_block(statement.span);
                let else_id = self.new_block(statement.span);
                let join_id = self.new_block(statement.span);
                self.terminate(
                    TerminatorKind::Branch {
                        condition,
                        then_block: then_id,
                        else_block: else_id,
                    },
                    statement.span,
                );
                self.set_current(then_id);
                self.lower_block(then_block)?;
                if !self.current_terminated() {
                    self.terminate(TerminatorKind::Goto { target: join_id }, statement.span);
                }
                self.set_current(else_id);
                if let Some(else_block) = else_block {
                    self.lower_block(else_block)?;
                }
                if !self.current_terminated() {
                    self.terminate(TerminatorKind::Goto { target: join_id }, statement.span);
                }
                self.set_current(join_id);
            }
            HirStmtKind::While { condition, body } => {
                let cond_id = self.new_block(statement.span);
                let body_id = self.new_block(statement.span);
                let exit_id = self.new_block(statement.span);
                self.terminate(TerminatorKind::Goto { target: cond_id }, statement.span);
                self.set_current(cond_id);
                let Some(condition) = self.lower_expr(condition)? else {
                    return Err(self.internal(statement.span, "void while condition"));
                };
                self.terminate(
                    TerminatorKind::Branch {
                        condition,
                        then_block: body_id,
                        else_block: exit_id,
                    },
                    statement.span,
                );
                self.set_current(body_id);
                self.loops.push(LoopTargets {
                    break_block: exit_id,
                    continue_block: cond_id,
                });
                self.lower_block(body)?;
                self.loops.pop();
                if !self.current_terminated() {
                    self.terminate(TerminatorKind::Goto { target: cond_id }, statement.span);
                }
                self.set_current(exit_id);
            }
            HirStmtKind::Break => {
                let Some(target) = self.loops.last().map(|loop_target| loop_target.break_block)
                else {
                    return Err(self.internal(statement.span, "`break` outside loop in HIR"));
                };
                self.terminate(TerminatorKind::Goto { target }, statement.span);
            }
            HirStmtKind::Continue => {
                let Some(target) = self
                    .loops
                    .last()
                    .map(|loop_target| loop_target.continue_block)
                else {
                    return Err(self.internal(statement.span, "`continue` outside loop in HIR"));
                };
                self.terminate(TerminatorKind::Goto { target }, statement.span);
            }
        }
        Ok(())
    }

    fn lower_expr(&mut self, expr: &HirExpr) -> Result<Option<Operand>, Box<Diagnostic>> {
        match &expr.kind {
            HirExprKind::Literal(value) => Ok(Some(Operand::Const(value.clone()))),
            HirExprKind::Local(symbol) => {
                let local = self.lookup_symbol(*symbol, expr.span)?;
                Ok(Some(Operand::Local(local)))
            }
            HirExprKind::FunctionRef(_) => {
                Err(self.internal(expr.span, "function reference used as a value"))
            }
            HirExprKind::Unary { op, operand } => {
                let Some(operand) = self.lower_expr(operand)? else {
                    return Err(self.internal(expr.span, "void unary operand"));
                };
                let dest = self.temp_local(expr.ty, expr.span, "unary");
                self.emit(
                    InstructionKind::Unary {
                        dest,
                        op: *op,
                        operand,
                    },
                    expr.span,
                );
                Ok(Some(Operand::Local(dest)))
            }
            HirExprKind::Binary { op, left, right } => match op {
                HirBinaryOp::And | HirBinaryOp::Or => {
                    let result = self.lower_logical(*op, left, right, expr.ty, expr.span)?;
                    Ok(Some(result))
                }
                other => {
                    let Some(op) = convert_binary(*other) else {
                        return Err(self.internal(expr.span, "unsupported binary operator in HIR"));
                    };
                    let Some(lhs) = self.lower_expr(left)? else {
                        return Err(self.internal(expr.span, "void binary operand"));
                    };
                    let Some(rhs) = self.lower_expr(right)? else {
                        return Err(self.internal(expr.span, "void binary operand"));
                    };
                    let dest = self.temp_local(expr.ty, expr.span, "binary");
                    self.emit(
                        InstructionKind::Binary {
                            dest,
                            op,
                            operand_ty: left.ty,
                            lhs,
                            rhs,
                        },
                        expr.span,
                    );
                    Ok(Some(Operand::Local(dest)))
                }
            },
            HirExprKind::Call { target, args } => {
                let mut operands = Vec::with_capacity(args.len());
                for arg in args {
                    let Some(operand) = self.lower_expr(arg)? else {
                        return Err(self.internal(arg.span, "void call argument in HIR"));
                    };
                    operands.push(operand);
                }
                match target {
                    CallTarget::Print => {
                        self.emit(
                            InstructionKind::Call {
                                dest: None,
                                target: CallTarget::Print,
                                args: operands,
                            },
                            expr.span,
                        );
                        Ok(None)
                    }
                    CallTarget::Function(symbol) => {
                        if expr.ty.is_void() {
                            self.emit(
                                InstructionKind::Call {
                                    dest: None,
                                    target: CallTarget::Function(*symbol),
                                    args: operands,
                                },
                                expr.span,
                            );
                            Ok(None)
                        } else {
                            let dest = self.temp_local(expr.ty, expr.span, "call");
                            self.emit(
                                InstructionKind::Call {
                                    dest: Some(dest),
                                    target: CallTarget::Function(*symbol),
                                    args: operands,
                                },
                                expr.span,
                            );
                            Ok(Some(Operand::Local(dest)))
                        }
                    }
                }
            }
            HirExprKind::Member { .. } => {
                Err(self.internal(expr.span, "member access is not supported in MIR"))
            }
            HirExprKind::Index { .. } => {
                Err(self.internal(expr.span, "indexing is not supported in MIR"))
            }
        }
    }

    fn lower_logical(
        &mut self,
        op: HirBinaryOp,
        left: &HirExpr,
        right: &HirExpr,
        ty: Type,
        span: SourceSpan,
    ) -> Result<Operand, Box<Diagnostic>> {
        let Some(lhs) = self.lower_expr(left)? else {
            return Err(self.internal(span, "void logical operand"));
        };
        let dest = self.temp_local(ty, span, "logical");
        let rhs_block = self.new_block(span);
        let short_block = self.new_block(span);
        let join_block = self.new_block(span);
        let (then_block, else_block) = if op == HirBinaryOp::And {
            (rhs_block, short_block)
        } else {
            (short_block, rhs_block)
        };
        self.terminate(
            TerminatorKind::Branch {
                condition: lhs,
                then_block,
                else_block,
            },
            span,
        );

        self.set_current(rhs_block);
        let Some(rhs) = self.lower_expr(right)? else {
            return Err(self.internal(span, "void logical operand"));
        };
        self.emit(InstructionKind::Copy { dest, source: rhs }, span);
        self.terminate(TerminatorKind::Goto { target: join_block }, span);

        self.set_current(short_block);
        self.emit(
            InstructionKind::Const {
                dest,
                value: ConstValue::Bool(op == HirBinaryOp::Or),
            },
            span,
        );
        self.terminate(TerminatorKind::Goto { target: join_block }, span);

        self.set_current(join_block);
        Ok(Operand::Local(dest))
    }
}

fn convert_binary(op: HirBinaryOp) -> Option<BinaryOp> {
    match op {
        HirBinaryOp::Add => Some(BinaryOp::Add),
        HirBinaryOp::Sub => Some(BinaryOp::Sub),
        HirBinaryOp::Mul => Some(BinaryOp::Mul),
        HirBinaryOp::Div => Some(BinaryOp::Div),
        HirBinaryOp::Rem => Some(BinaryOp::Rem),
        HirBinaryOp::Eq => Some(BinaryOp::Eq),
        HirBinaryOp::Ne => Some(BinaryOp::Ne),
        HirBinaryOp::Lt => Some(BinaryOp::Lt),
        HirBinaryOp::Le => Some(BinaryOp::Le),
        HirBinaryOp::Gt => Some(BinaryOp::Gt),
        HirBinaryOp::Ge => Some(BinaryOp::Ge),
        HirBinaryOp::And | HirBinaryOp::Or => None,
    }
}
