//! Control-flow MIR, verifier and reference interpreter for Yom.
//!
//! Lowering turns typed HIR into non-SSA functions with typed locals, basic
//! blocks, instructions and explicit terminators. `verify_module` is the only
//! constructor of the opaque [`VerifiedMir`] token accepted by the reference
//! interpreter and (in `yom-codegen`) by object emission.

mod borrow;
mod interpret;
mod ir;
mod lower;
mod verify;

pub use interpret::{ExecutionOutcome, ExecutionResult, Interpreter};
pub use ir::{
    BasicBlock, BinaryOp, BlockId, EnumEdge, Instruction, InstructionKind, LocalId, MirEnum,
    MirEnumField, MirField, MirFunction, MirLocal, MirModule, MirStruct, MirTest, MirVariant,
    Operand, ParamMode, Terminator, TerminatorKind, TrapKind,
};
pub use lower::lower_module;
pub use verify::{VerifiedMir, verify_module};
pub use yom_hir::CallTarget;
pub use yom_hir::UnaryOp;
pub use yom_types::ConstValue;
