//! Data model for the Phase 1 MIR: typed locals, basic blocks, instructions,
//! terminators, functions and tests.

use std::fmt;

pub use yom_hir::{CallTarget, UnaryOp};
use yom_resolve::SymbolId;
use yom_source::SourceSpan;
use yom_types::{ConstValue, Type};

/// A dense index into a [`MirFunction`]'s locals.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LocalId(u32);

impl LocalId {
    /// Creates a local identifier from a zero-based index.
    pub const fn from_index(index: usize) -> Self {
        Self(index as u32)
    }

    /// Returns the zero-based local index.
    pub const fn index(self) -> usize {
        self.0 as usize
    }
}

impl fmt::Display for LocalId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "%{}", self.0)
    }
}

/// A dense index into a [`MirFunction`]'s basic blocks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BlockId(u32);

impl BlockId {
    /// Creates a block identifier from a zero-based index.
    pub const fn from_index(index: usize) -> Self {
        Self(index as u32)
    }

    /// Returns the zero-based block index.
    pub const fn index(self) -> usize {
        self.0 as usize
    }
}

impl fmt::Display for BlockId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "bb{}", self.0)
    }
}

/// A typed local slot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MirLocal {
    /// The local's type (never `void` or the recovery type).
    pub ty: Type,
    /// A human-readable name used in dumps/tests.
    pub name: String,
    /// The declaration/parameter source span, if any.
    pub span: Option<SourceSpan>,
    /// Whether assignment is allowed (locals only; parameters are immutable).
    pub mutable: bool,
    /// Whether this local is a function parameter.
    pub is_param: bool,
}

/// The kinds of traps a MIR terminator can raise.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TrapKind {
    /// Checked integer arithmetic overflow/underflow.
    Overflow,
    /// Integer or float division/remainder by zero.
    DivideByZero,
    /// An `assert` condition evaluated to false.
    AssertionFailed,
    /// A `requires` contract predicate evaluated to false.
    PreconditionFailed,
    /// An `ensures` contract predicate evaluated to false.
    PostconditionFailed,
    /// Control reached an unreachable block.
    Unreachable,
}

impl TrapKind {
    /// Returns a stable lowercase message fragment used by the runtime,
    /// interpreter tests and differential harness.
    pub const fn message(self) -> &'static str {
        match self {
            Self::Overflow => "integer overflow",
            Self::DivideByZero => "division by zero",
            Self::AssertionFailed => "assertion failed",
            Self::PreconditionFailed => "precondition failed",
            Self::PostconditionFailed => "postcondition failed",
            Self::Unreachable => "unreachable code reached",
        }
    }
}

impl fmt::Display for TrapKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.message())
    }
}

/// An instruction operand: a local slot or an inline constant.
#[derive(Clone, Debug, PartialEq)]
pub enum Operand {
    /// Read a local slot.
    Local(LocalId),
    /// Use a typed constant value.
    Const(ConstValue),
}

/// A binary operation executable by a single MIR instruction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BinaryOp {
    /// Checked addition.
    Add,
    /// Checked subtraction.
    Sub,
    /// Checked multiplication.
    Mul,
    /// Checked division.
    Div,
    /// Checked remainder.
    Rem,
    /// Equality comparison.
    Eq,
    /// Inequality comparison.
    Ne,
    /// Less-than comparison.
    Lt,
    /// Less-than-or-equal comparison.
    Le,
    /// Greater-than comparison.
    Gt,
    /// Greater-than-or-equal comparison.
    Ge,
}

impl BinaryOp {
    /// Returns whether this is an arithmetic operation.
    pub const fn is_arithmetic(self) -> bool {
        matches!(
            self,
            Self::Add | Self::Sub | Self::Mul | Self::Div | Self::Rem
        )
    }

    /// Returns whether this is a comparison operation.
    pub const fn is_comparison(self) -> bool {
        !self.is_arithmetic()
    }
}

/// A MIR instruction with its source span.
#[derive(Clone, Debug, PartialEq)]
pub struct Instruction {
    /// The instruction payload.
    pub kind: InstructionKind,
    /// The instruction's source span.
    pub span: SourceSpan,
}

/// MIR instruction forms for Phase 1.
#[derive(Clone, Debug, PartialEq)]
pub enum InstructionKind {
    /// Store a typed constant into a local.
    Const {
        /// Destination local.
        dest: LocalId,
        /// Constant value (must match the destination type).
        value: ConstValue,
    },
    /// Copy a value from an operand into a local.
    Copy {
        /// Destination local.
        dest: LocalId,
        /// Source value.
        source: Operand,
    },
    /// Apply a unary operator (`not` or checked `-`) to an operand.
    Unary {
        /// Destination local.
        dest: LocalId,
        /// Operator.
        op: UnaryOp,
        /// Operand.
        operand: Operand,
    },
    /// Apply a binary arithmetic or comparison operation.
    Binary {
        /// Destination local.
        dest: LocalId,
        /// Operator.
        op: BinaryOp,
        /// Type of both operands (also the result type for arithmetic, and the
        /// compared type for comparisons).
        operand_ty: Type,
        /// Left operand.
        lhs: Operand,
        /// Right operand.
        rhs: Operand,
    },
    /// Direct call to a user function or the `print` builtin.
    Call {
        /// Destination local for a non-void result; `None` discards/ignores a
        /// result or calls a void target.
        dest: Option<LocalId>,
        /// Call target.
        target: CallTarget,
        /// Arguments in source order.
        args: Vec<Operand>,
    },
}

/// A block terminator with its source span.
#[derive(Clone, Debug, PartialEq)]
pub struct Terminator {
    /// The terminator payload.
    pub kind: TerminatorKind,
    /// The terminator's source span.
    pub span: SourceSpan,
}

/// Block terminator forms.
#[derive(Clone, Debug, PartialEq)]
pub enum TerminatorKind {
    /// Unconditional jump.
    Goto {
        /// Target block.
        target: BlockId,
    },
    /// Conditional branch on a `bool` operand.
    Branch {
        /// Condition operand.
        condition: Operand,
        /// Taken when the condition is true.
        then_block: BlockId,
        /// Taken when the condition is false.
        else_block: BlockId,
    },
    /// Return from the function with an optional value.
    Return {
        /// Return value; `None` for `void` functions.
        value: Option<Operand>,
    },
    /// Raise a runtime trap.
    Trap {
        /// Trap category.
        kind: TrapKind,
    },
}

/// A basic block: instructions followed by exactly one terminator.
#[derive(Clone, Debug, PartialEq)]
pub struct BasicBlock {
    /// Instructions in execution order.
    pub instructions: Vec<Instruction>,
    /// The block terminator.
    pub terminator: Terminator,
    /// A span covering the block's origin (used for unreachable fallback
    /// terminators).
    pub span: SourceSpan,
}

/// A MIR function (or test body).
#[derive(Clone, Debug, PartialEq)]
pub struct MirFunction {
    /// The resolved HIR function symbol; `None` for test bodies.
    pub symbol: Option<SymbolId>,
    /// The function name (unique in the module).
    pub name: String,
    /// Parameter local IDs in declaration order.
    pub params: Vec<LocalId>,
    /// All typed locals; valid local IDs index this vector.
    pub locals: Vec<MirLocal>,
    /// Basic blocks; block 0 is the entry block.
    pub blocks: Vec<BasicBlock>,
    /// The declared return type (`void` when omitted).
    pub return_type: Type,
    /// The function's source span.
    pub span: SourceSpan,
}

/// A discovered test declaration and its lowered body function.
#[derive(Clone, Debug, PartialEq)]
pub struct MirTest {
    /// The decoded test name.
    pub name: String,
    /// The test declaration's source span.
    pub span: SourceSpan,
    /// The lowered test body (no parameters, `void` return).
    pub function: MirFunction,
}

/// A lowered module ready for verification.
#[derive(Clone, Debug, PartialEq)]
pub struct MirModule {
    /// Module functions in source order.
    pub functions: Vec<MirFunction>,
    /// Test declarations in source order.
    pub tests: Vec<MirTest>,
}
