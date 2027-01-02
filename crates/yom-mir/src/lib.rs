//! Control-flow MIR, verifier and reference interpreter for Yom.
//!
//! Lowering turns typed HIR into non-SSA functions with typed locals, basic
//! blocks, instructions and explicit terminators. Only the verifier can
//! construct the opaque [`VerifiedMir`] token accepted by the reference
//! interpreter and (in `yom-codegen`) by object emission.

mod borrow;
mod interpret;
mod ir;
mod lower;
mod verify;

pub use interpret::{
    ContractDetail, ContractDetailInput, ContractDetailKind, DetailMode, ExecutionOutcome,
    ExecutionResult, Interpreter,
};
pub use ir::{
    BasicBlock, BinaryOp, BlockId, BlockLexicalMutLoops, ContractTrapInput, EnumEdge, Instruction,
    InstructionKind, IterMode, IterSourceKind, LexicalMutLoopBinding, LocalId,
    MAX_CONTRACT_DETAIL_INPUTS, MAX_CONTRACT_DETAIL_LABEL_BYTES, MAX_CONTRACT_DETAIL_LINE_BYTES,
    MirEnum, MirEnumField, MirField, MirFunction, MirLocal, MirModule, MirStruct, MirTest,
    MirVariant, Operand, ParamMode, Terminator, TerminatorKind, TrapKind,
    is_valid_contract_detail_label,
};
pub use lower::{lower_module, lower_module_with_bindings};
pub use verify::{
    AggregateFacts, AggregateRow, CollectionFacts, EnvGrants, ForeignGrants, ForeignSignature,
    FrameNode, FrameResult, ObservationFacts, SignatureFacts, SignatureRow, VerifiedMir, verify_module,
    verify_module_with_aggregate_facts, verify_module_with_env, verify_module_with_facts,
    verify_module_with_grants, verify_module_with_observation_facts,
    verify_module_with_signature_facts,
};
pub use yom_hir::UnaryOp;
pub use yom_hir::{CallTarget, OperationId};
pub use yom_types::ConstValue;
