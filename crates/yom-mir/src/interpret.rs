//! Reference MIR interpreter: an independent execution oracle for verified
//! MIR. It captures stdout, reports traps with source spans and enforces step
//! and recursion limits to protect host tests.

use yom_hir::{CallTarget, UnaryOp};
use yom_source::SourceSpan;
use yom_types::{
    ArithmeticError, ArithmeticOp, ConstValue, Primitive, Type, checked_binary, checked_neg,
};

use crate::ir::{
    BinaryOp, Instruction, InstructionKind, MirFunction, MirModule, Operand, TrapKind,
};
use crate::verify::VerifiedMir;

/// Configuration and entry points for the reference interpreter.
#[derive(Clone, Copy, Debug)]
pub struct Interpreter {
    step_limit: u64,
    recursion_limit: usize,
}

impl Default for Interpreter {
    fn default() -> Self {
        Self::new()
    }
}

impl Interpreter {
    /// Creates an interpreter with default limits (1,000,000 steps and 1024
    /// nested calls).
    pub const fn new() -> Self {
        Self {
            step_limit: 1_000_000,
            recursion_limit: 1024,
        }
    }

    /// Creates an interpreter with custom limits.
    pub const fn with_limits(step_limit: u64, recursion_limit: usize) -> Self {
        Self {
            step_limit,
            recursion_limit,
        }
    }

    /// Executes the module's `main` function on verified MIR.
    pub fn run_main(&self, module: &VerifiedMir) -> ExecutionResult {
        let module = module.module();
        let Some(main) = module
            .functions
            .iter()
            .find(|function| function.name == "main")
        else {
            return ExecutionResult {
                stdout: String::new(),
                outcome: ExecutionOutcome::InvalidEntry(
                    "entry point `main` was not found".to_owned(),
                ),
            };
        };
        let mut runner = Runner::new(module, self.step_limit, self.recursion_limit);
        let result = runner.exec_function(main, Vec::new());
        let outcome = match result {
            Ok(None) => ExecutionOutcome::Exited { code: 0 },
            Ok(Some(Value::Int(value))) => ExecutionOutcome::Exited { code: value as u8 },
            Ok(Some(other)) => ExecutionOutcome::InternalError(format!(
                "entry point `main` returned a non-int value: {other:?}"
            )),
            Err(error) => error.into_outcome(self.step_limit, self.recursion_limit),
        };
        ExecutionResult {
            stdout: runner.stdout,
            outcome,
        }
    }

    /// Executes the test body at `test_index` in source order on verified MIR.
    pub fn run_test(&self, module: &VerifiedMir, test_index: usize) -> ExecutionResult {
        let module = module.module();
        let Some(test) = module.tests.get(test_index) else {
            return ExecutionResult {
                stdout: String::new(),
                outcome: ExecutionOutcome::InvalidEntry(format!(
                    "test index {test_index} does not exist"
                )),
            };
        };
        let mut runner = Runner::new(module, self.step_limit, self.recursion_limit);
        let result = runner.exec_function(&test.function, Vec::new());
        let outcome = match result {
            Ok(None) => ExecutionOutcome::Exited { code: 0 },
            Ok(Some(other)) => {
                ExecutionOutcome::InternalError(format!("void test returned a value: {other:?}"))
            }
            Err(error) => error.into_outcome(self.step_limit, self.recursion_limit),
        };
        ExecutionResult {
            stdout: runner.stdout,
            outcome,
        }
    }
}

/// The observable result of interpreting one entry point.
#[derive(Clone, Debug, PartialEq)]
pub struct ExecutionResult {
    /// Everything printed to stdout, in order.
    pub stdout: String,
    /// Normal exit, trap, limit or internal failure.
    pub outcome: ExecutionOutcome,
}

/// The outcome of a reference-interpreter execution.
#[derive(Clone, Debug, PartialEq)]
pub enum ExecutionOutcome {
    /// Normal return; `code` is the low 8 bits of `main`'s `int` result (0 for
    /// `void`/tests).
    Exited {
        /// Linux-style process exit status.
        code: u8,
    },
    /// A checked trap was raised.
    Trapped {
        /// Trap category.
        kind: TrapKind,
        /// Source span of the trapping instruction/terminator.
        span: Option<SourceSpan>,
    },
    /// The step limit was exhausted (for example an infinite loop).
    StepLimitExceeded {
        /// Configured step limit.
        limit: u64,
    },
    /// The recursion limit was exceeded.
    RecursionLimitExceeded {
        /// Configured recursion depth limit.
        limit: usize,
    },
    /// The requested entry function or test does not exist.
    InvalidEntry(String),
    /// The verified MIR was internally inconsistent, violating verifier
    /// assumptions.
    InternalError(String),
}

#[derive(Clone, Debug, PartialEq)]
enum Value {
    Bool(bool),
    Int(i64),
    Uint(u64),
    F32(f32),
    F64(f64),
    String(String),
}

impl Value {
    fn from_const(value: &ConstValue) -> Self {
        match value {
            ConstValue::Bool(value) => Self::Bool(*value),
            ConstValue::Int(value) => Self::Int(*value),
            ConstValue::Uint(value) => Self::Uint(*value),
            ConstValue::Float32(value) => Self::F32(*value),
            ConstValue::Float64(value) => Self::F64(*value),
            ConstValue::String(value) => Self::String(value.clone()),
        }
    }

    fn format_for_print(&self) -> String {
        match self {
            Self::Bool(value) => value.to_string(),
            Self::Int(value) => value.to_string(),
            Self::Uint(value) => value.to_string(),
            Self::F32(value) => format_float_g((*value).into()),
            Self::F64(value) => format_float_g(*value),
            Self::String(value) => value.clone(),
        }
    }
}

/// Formats a float using the canonical Phase 1 `%g` format (precision 6).
///
/// This matches the native runtime's `printf("%g", (double)value)` exactly:
/// six significant digits, trailing fractional zeros removed, fixed notation
/// for decimal exponents -4..=5 and signed two-digit scientific exponents
/// otherwise. Both `f32` and `f64` are formatted after exact promotion to
/// `f64`, matching C's default-argument promotion of `float` in `printf`.
fn format_float_g(value: f64) -> String {
    if value.is_nan() {
        return if value.is_sign_negative() {
            "-nan".to_owned()
        } else {
            "nan".to_owned()
        };
    }
    if value.is_infinite() {
        return if value.is_sign_negative() {
            "-inf".to_owned()
        } else {
            "inf".to_owned()
        };
    }
    if value == 0.0 {
        return if value.is_sign_negative() {
            "-0".to_owned()
        } else {
            "0".to_owned()
        };
    }

    const PRECISION: usize = 6;
    let negative = value.is_sign_negative();
    let magnitude = value.abs();
    let scientific = format!("{:.*e}", PRECISION - 1, magnitude);
    let (mantissa, exponent_text) = scientific
        .split_once('e')
        .expect("scientific formatting includes an exponent");
    let exponent: i32 = exponent_text
        .parse()
        .expect("scientific exponent is an integer");
    let digits: String = mantissa
        .chars()
        .filter(|character| *character != '.')
        .collect();
    debug_assert_eq!(digits.len(), PRECISION);

    let rendered = if (-4..PRECISION as i32).contains(&exponent) {
        let point = exponent + 1;
        if point <= 0 {
            let mut fraction = "0".repeat((-point) as usize);
            fraction.push_str(&digits);
            let fraction = fraction.trim_end_matches('0');
            if fraction.is_empty() {
                "0".to_owned()
            } else {
                format!("0.{fraction}")
            }
        } else if point as usize >= digits.len() {
            digits
        } else {
            let (integer, fraction) = digits.split_at(point as usize);
            let fraction = fraction.trim_end_matches('0');
            if fraction.is_empty() {
                integer.to_owned()
            } else {
                format!("{integer}.{fraction}")
            }
        }
    } else {
        let fraction = digits[1..].trim_end_matches('0');
        let mantissa = if fraction.is_empty() {
            digits[..1].to_owned()
        } else {
            format!("{}.{}", &digits[..1], fraction)
        };
        let sign = if exponent < 0 { '-' } else { '+' };
        let absolute = exponent.unsigned_abs();
        format!("{mantissa}e{sign}{absolute:02}")
    };

    if negative {
        format!("-{rendered}")
    } else {
        rendered
    }
}

enum RunError {
    Trap {
        kind: TrapKind,
        span: Option<SourceSpan>,
    },
    StepLimit,
    RecursionLimit,
    Internal(String),
}

impl RunError {
    fn into_outcome(self, step_limit: u64, recursion_limit: usize) -> ExecutionOutcome {
        match self {
            Self::Trap { kind, span } => ExecutionOutcome::Trapped { kind, span },
            Self::StepLimit => ExecutionOutcome::StepLimitExceeded { limit: step_limit },
            Self::RecursionLimit => ExecutionOutcome::RecursionLimitExceeded {
                limit: recursion_limit,
            },
            Self::Internal(message) => ExecutionOutcome::InternalError(message),
        }
    }
}

struct Runner<'a> {
    module: &'a MirModule,
    stdout: String,
    steps: u64,
    step_limit: u64,
    call_depth: usize,
    recursion_limit: usize,
}

impl<'a> Runner<'a> {
    fn new(module: &'a MirModule, step_limit: u64, recursion_limit: usize) -> Self {
        Self {
            module,
            stdout: String::new(),
            steps: 0,
            step_limit,
            call_depth: 0,
            recursion_limit,
        }
    }

    fn tick(&mut self) -> Result<(), RunError> {
        if self.steps >= self.step_limit {
            return Err(RunError::StepLimit);
        }
        self.steps += 1;
        Ok(())
    }

    fn exec_function(
        &mut self,
        function: &MirFunction,
        args: Vec<Value>,
    ) -> Result<Option<Value>, RunError> {
        if args.len() != function.params.len() {
            return Err(RunError::Internal(format!(
                "argument count mismatch calling `{}`",
                function.name
            )));
        }
        self.call_depth += 1;
        if self.call_depth > self.recursion_limit {
            self.call_depth -= 1;
            return Err(RunError::RecursionLimit);
        }
        let result = self.exec_function_inner(function, args);
        self.call_depth -= 1;
        result
    }

    fn exec_function_inner(
        &mut self,
        function: &MirFunction,
        args: Vec<Value>,
    ) -> Result<Option<Value>, RunError> {
        let mut locals: Vec<Option<Value>> = vec![None; function.locals.len()];
        for (param, arg) in function.params.iter().zip(args) {
            match locals.get_mut(param.index()) {
                Some(slot) => *slot = Some(arg),
                None => {
                    return Err(RunError::Internal(format!(
                        "parameter {param} is out of range for `{}`",
                        function.name
                    )));
                }
            }
        }
        let mut current_block = 0usize;
        loop {
            let Some(block) = function.blocks.get(current_block) else {
                return Err(RunError::Internal(format!(
                    "block index {current_block} is out of range in `{}`",
                    function.name
                )));
            };
            for instruction in &block.instructions {
                self.tick()?;
                self.exec_instruction(function, &mut locals, instruction)?;
            }
            self.tick()?;
            match &block.terminator.kind {
                crate::ir::TerminatorKind::Goto { target } => {
                    current_block = target.index();
                }
                crate::ir::TerminatorKind::Branch {
                    condition,
                    then_block,
                    else_block,
                } => {
                    let value = self.read_operand(&locals, condition)?;
                    let Value::Bool(flag) = value else {
                        return Err(RunError::Internal(
                            "branch condition evaluated to a non-bool value".to_owned(),
                        ));
                    };
                    current_block = if flag {
                        then_block.index()
                    } else {
                        else_block.index()
                    };
                }
                crate::ir::TerminatorKind::Return { value } => {
                    return match value {
                        Some(operand) => Ok(Some(self.read_operand(&locals, operand)?)),
                        None => Ok(None),
                    };
                }
                crate::ir::TerminatorKind::Trap { kind } => {
                    return Err(RunError::Trap {
                        kind: *kind,
                        span: Some(block.terminator.span),
                    });
                }
            }
        }
    }

    fn read_operand(&self, locals: &[Option<Value>], operand: &Operand) -> Result<Value, RunError> {
        match operand {
            Operand::Const(value) => Ok(Value::from_const(value)),
            Operand::Local(local) => locals
                .get(local.index())
                .and_then(|slot| slot.clone())
                .ok_or_else(|| RunError::Internal(format!("read of uninitialized local {local}"))),
        }
    }

    fn write_local(
        locals: &mut [Option<Value>],
        dest: crate::ir::LocalId,
        value: Value,
    ) -> Result<(), RunError> {
        match locals.get_mut(dest.index()) {
            Some(slot) => {
                *slot = Some(value);
                Ok(())
            }
            None => Err(RunError::Internal(format!(
                "write to undefined local {dest}"
            ))),
        }
    }

    fn trap(&self, kind: TrapKind, span: SourceSpan) -> RunError {
        RunError::Trap {
            kind,
            span: Some(span),
        }
    }

    fn exec_instruction(
        &mut self,
        function: &MirFunction,
        locals: &mut [Option<Value>],
        instruction: &Instruction,
    ) -> Result<(), RunError> {
        let span = instruction.span;
        match &instruction.kind {
            InstructionKind::Const { dest, value } => {
                Self::write_local(locals, *dest, Value::from_const(value))?;
            }
            InstructionKind::Copy { dest, source } => {
                let value = self.read_operand(locals, source)?;
                Self::write_local(locals, *dest, value)?;
            }
            InstructionKind::Unary { dest, op, operand } => {
                let value = self.read_operand(locals, operand)?;
                let dest_ty = function
                    .locals
                    .get(dest.index())
                    .map(|local| local.ty)
                    .ok_or_else(|| RunError::Internal(format!("undefined local {dest}")))?;
                let result = match op {
                    UnaryOp::Not => match value {
                        Value::Bool(flag) => Value::Bool(!flag),
                        _ => {
                            return Err(RunError::Internal("`not` operand is not bool".to_owned()));
                        }
                    },
                    UnaryOp::Neg => {
                        let Some(primitive) = dest_ty.as_primitive() else {
                            return Err(RunError::Internal(
                                "`-` destination has invalid type".to_owned(),
                            ));
                        };
                        if primitive.is_signed_integer() {
                            let Value::Int(value) = value else {
                                return Err(RunError::Internal(
                                    "signed negation operand is not an int".to_owned(),
                                ));
                            };
                            match checked_neg(primitive, i128::from(value)) {
                                Ok(result) => Value::Int(result as i64),
                                Err(_) => return Err(self.trap(TrapKind::Overflow, span)),
                            }
                        } else if primitive == Primitive::F32 {
                            let Value::F32(value) = value else {
                                return Err(RunError::Internal(
                                    "f32 negation operand is not f32".to_owned(),
                                ));
                            };
                            Value::F32(-value)
                        } else if matches!(primitive, Primitive::F64 | Primitive::Float) {
                            let Value::F64(value) = value else {
                                return Err(RunError::Internal(
                                    "f64 negation operand is not f64".to_owned(),
                                ));
                            };
                            Value::F64(-value)
                        } else {
                            return Err(RunError::Internal(format!(
                                "negation is invalid for `{dest_ty}`"
                            )));
                        }
                    }
                };
                Self::write_local(locals, *dest, result)?;
            }
            InstructionKind::Binary {
                dest,
                op,
                operand_ty,
                lhs,
                rhs,
            } => {
                let left = self.read_operand(locals, lhs)?;
                let right = self.read_operand(locals, rhs)?;
                let result = self.exec_binary(*op, *operand_ty, left, right, span)?;
                Self::write_local(locals, *dest, result)?;
            }
            InstructionKind::Call { dest, target, args } => {
                let mut values = Vec::with_capacity(args.len());
                for arg in args {
                    values.push(self.read_operand(locals, arg)?);
                }
                match target {
                    CallTarget::Print => {
                        let Some(value) = values.first() else {
                            return Err(RunError::Internal(
                                "`print` called without arguments".to_owned(),
                            ));
                        };
                        self.stdout.push_str(&value.format_for_print());
                        self.stdout.push('\n');
                    }
                    CallTarget::Function(symbol) => {
                        let module = self.module;
                        let Some(callee) = module
                            .functions
                            .iter()
                            .find(|function| function.symbol == Some(*symbol))
                        else {
                            return Err(RunError::Internal(format!(
                                "call to unknown function symbol {symbol}"
                            )));
                        };
                        let result = self.exec_function(callee, values)?;
                        if let Some(dest) = dest {
                            let Some(value) = result else {
                                return Err(RunError::Internal(format!(
                                    "void function `{}` returned no value for destination {dest}",
                                    callee.name
                                )));
                            };
                            Self::write_local(locals, *dest, value)?;
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn exec_binary(
        &self,
        op: BinaryOp,
        operand_ty: Type,
        left: Value,
        right: Value,
        span: SourceSpan,
    ) -> Result<Value, RunError> {
        let Some(primitive) = operand_ty.as_primitive() else {
            return Err(RunError::Internal(
                "binary operand type is invalid".to_owned(),
            ));
        };
        if op.is_comparison() {
            return self.exec_comparison(op, primitive, left, right);
        }
        if primitive.is_integer() {
            let lhs = match left {
                Value::Int(value) => i128::from(value),
                Value::Uint(value) => i128::from(value),
                _ => {
                    return Err(RunError::Internal(
                        "integer arithmetic operand is not an integer".to_owned(),
                    ));
                }
            };
            let rhs = match right {
                Value::Int(value) => i128::from(value),
                Value::Uint(value) => i128::from(value),
                _ => {
                    return Err(RunError::Internal(
                        "integer arithmetic operand is not an integer".to_owned(),
                    ));
                }
            };
            let arithmetic = match op {
                BinaryOp::Add => ArithmeticOp::Add,
                BinaryOp::Sub => ArithmeticOp::Sub,
                BinaryOp::Mul => ArithmeticOp::Mul,
                BinaryOp::Div => ArithmeticOp::Div,
                BinaryOp::Rem => ArithmeticOp::Rem,
                _ => {
                    return Err(RunError::Internal(
                        "unexpected comparison in arithmetic".to_owned(),
                    ));
                }
            };
            match checked_binary(primitive, arithmetic, lhs, rhs) {
                Ok(value) => {
                    if primitive.is_signed_integer() {
                        Ok(Value::Int(value as i64))
                    } else {
                        Ok(Value::Uint(value as u64))
                    }
                }
                Err(ArithmeticError::Overflow) => Err(self.trap(TrapKind::Overflow, span)),
                Err(ArithmeticError::DivideByZero) => Err(self.trap(TrapKind::DivideByZero, span)),
            }
        } else if primitive == Primitive::F32 {
            let (Value::F32(lhs), Value::F32(rhs)) = (left, right) else {
                return Err(RunError::Internal(
                    "f32 arithmetic operand is not f32".to_owned(),
                ));
            };
            match op {
                BinaryOp::Add => Ok(Value::F32(lhs + rhs)),
                BinaryOp::Sub => Ok(Value::F32(lhs - rhs)),
                BinaryOp::Mul => Ok(Value::F32(lhs * rhs)),
                BinaryOp::Div => {
                    if rhs == 0.0 {
                        Err(self.trap(TrapKind::DivideByZero, span))
                    } else {
                        Ok(Value::F32(lhs / rhs))
                    }
                }
                _ => Err(RunError::Internal(
                    "unsupported f32 arithmetic operator".to_owned(),
                )),
            }
        } else if matches!(primitive, Primitive::F64 | Primitive::Float) {
            let (Value::F64(lhs), Value::F64(rhs)) = (left, right) else {
                return Err(RunError::Internal(
                    "f64 arithmetic operand is not f64".to_owned(),
                ));
            };
            match op {
                BinaryOp::Add => Ok(Value::F64(lhs + rhs)),
                BinaryOp::Sub => Ok(Value::F64(lhs - rhs)),
                BinaryOp::Mul => Ok(Value::F64(lhs * rhs)),
                BinaryOp::Div => {
                    if rhs == 0.0 {
                        Err(self.trap(TrapKind::DivideByZero, span))
                    } else {
                        Ok(Value::F64(lhs / rhs))
                    }
                }
                _ => Err(RunError::Internal(
                    "unsupported f64 arithmetic operator".to_owned(),
                )),
            }
        } else {
            Err(RunError::Internal(format!(
                "arithmetic is invalid for `{operand_ty}`"
            )))
        }
    }

    fn exec_comparison(
        &self,
        op: BinaryOp,
        primitive: Primitive,
        left: Value,
        right: Value,
    ) -> Result<Value, RunError> {
        let result = match (primitive, left, right) {
            (Primitive::Bool, Value::Bool(lhs), Value::Bool(rhs)) => match op {
                BinaryOp::Eq => lhs == rhs,
                BinaryOp::Ne => lhs != rhs,
                _ => {
                    return Err(RunError::Internal("ordering comparison on bool".to_owned()));
                }
            },
            (primitive, Value::Int(lhs), Value::Int(rhs)) if primitive.is_signed_integer() => {
                match op {
                    BinaryOp::Eq => lhs == rhs,
                    BinaryOp::Ne => lhs != rhs,
                    BinaryOp::Lt => lhs < rhs,
                    BinaryOp::Le => lhs <= rhs,
                    BinaryOp::Gt => lhs > rhs,
                    BinaryOp::Ge => lhs >= rhs,
                    _ => return Err(RunError::Internal("bad integer comparison".to_owned())),
                }
            }
            (primitive, Value::Uint(lhs), Value::Uint(rhs)) if primitive.is_unsigned_integer() => {
                match op {
                    BinaryOp::Eq => lhs == rhs,
                    BinaryOp::Ne => lhs != rhs,
                    BinaryOp::Lt => lhs < rhs,
                    BinaryOp::Le => lhs <= rhs,
                    BinaryOp::Gt => lhs > rhs,
                    BinaryOp::Ge => lhs >= rhs,
                    _ => return Err(RunError::Internal("bad integer comparison".to_owned())),
                }
            }
            (Primitive::F32, Value::F32(lhs), Value::F32(rhs)) => match op {
                BinaryOp::Eq => lhs == rhs,
                BinaryOp::Ne => lhs != rhs,
                BinaryOp::Lt => lhs < rhs,
                BinaryOp::Le => lhs <= rhs,
                BinaryOp::Gt => lhs > rhs,
                BinaryOp::Ge => lhs >= rhs,
                _ => return Err(RunError::Internal("bad float comparison".to_owned())),
            },
            (Primitive::F64 | Primitive::Float, Value::F64(lhs), Value::F64(rhs)) => match op {
                BinaryOp::Eq => lhs == rhs,
                BinaryOp::Ne => lhs != rhs,
                BinaryOp::Lt => lhs < rhs,
                BinaryOp::Le => lhs <= rhs,
                BinaryOp::Gt => lhs > rhs,
                BinaryOp::Ge => lhs >= rhs,
                _ => return Err(RunError::Internal("bad float comparison".to_owned())),
            },
            (Primitive::String, Value::String(lhs), Value::String(rhs)) => match op {
                BinaryOp::Eq => lhs == rhs,
                BinaryOp::Ne => lhs != rhs,
                _ => {
                    return Err(RunError::Internal(
                        "ordering comparison on string".to_owned(),
                    ));
                }
            },
            _ => {
                return Err(RunError::Internal(format!(
                    "comparison operand mismatch for `{primitive}`"
                )));
            }
        };
        Ok(Value::Bool(result))
    }
}
