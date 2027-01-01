//! Data model for the Phase 1 MIR: typed locals, basic blocks, instructions,
//! terminators, functions and tests.

use std::fmt;

pub use yom_hir::{CallTarget, ParamMode, UnaryOp};
use yom_resolve::SymbolId;
use yom_source::SourceSpan;
use yom_types::{ArrayElement, CollectionInfo, ConstValue, Layout, Primitive, Type};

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
    /// Whether this local is a borrowed view (never dropped by a temporary).
    pub is_borrowed: bool,
    /// Ownership mode for parameters (P3.01): read parameters borrow
    /// read-only, `mut` parameters are exclusive copy-in/copy-out
    /// borrows, and `take` parameters own their value. Always `Read`
    /// for non-parameter locals. The verifier rejects mode metadata
    /// that contradicts `is_param`/`is_borrowed`.
    pub param_mode: ParamMode,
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
    /// A structure or loop invariant predicate evaluated to false.
    InvariantFailed,
    /// An array or buffer index was out of bounds.
    BoundsCheck,
    /// A heap allocation failed or overflowed its size calculation.
    AllocationFailed,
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
            Self::InvariantFailed => "invariant failed",
            Self::BoundsCheck => "index out of bounds",
            Self::AllocationFailed => "allocation failed",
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

/// A checked physical struct field layout attached to a MIR module.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MirField {
    /// Field name.
    pub name: String,
    /// Checked field type.
    pub ty: Type,
    /// Physical byte offset within the struct payload. Owned handles occupy
    /// pointer-sized slots even when their logical aggregate layout is smaller.
    pub offset: usize,
}

/// Checked physical struct payload metadata attached to a MIR module.
#[derive(Clone, Debug, PartialEq)]
pub struct MirStruct {
    /// Resolved struct symbol.
    pub symbol: SymbolId,
    /// Struct name.
    pub name: String,
    /// Fields in declaration order with physical handle-slot offsets.
    pub fields: Vec<MirField>,
    /// Destruction hook for a resource (ADR-021): `Some(hook_symbol)`
    /// for a resource declaration, `None` for an ordinary struct. The
    /// verifier recomputes copyability and hook correspondence without
    /// trusting this or the `copyable` bit.
    pub destruction_hook: Option<SymbolId>,
    /// Whether all fields are Copy.
    pub copyable: bool,
    /// Collection metadata for compiler-known collection handle types.
    pub collection: Option<CollectionInfo>,
    /// Physical payload layout used for allocation and clone/drop descriptors.
    pub layout: Layout,
}

/// One positional payload field of a MIR enum variant (P3.06).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MirEnumField {
    /// Checked payload type.
    pub ty: Type,
    /// Absolute physical byte offset within the enum payload (the tag
    /// occupies offsets 0..4; payload fields start at `payload_offset`).
    pub offset: usize,
}

/// One variant of a MIR enum (P3.06).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MirVariant {
    /// Variant name.
    pub name: String,
    /// Unsigned 32-bit discriminant stored in the tag at offset 0.
    pub discriminant: u32,
    /// Positional payload fields in declaration order (empty for a unit
    /// variant), with absolute physical offsets.
    pub payload: Vec<MirEnumField>,
}

/// Checked physical enum metadata attached to a MIR module (P3.06).
#[derive(Clone, Debug, PartialEq)]
pub struct MirEnum {
    /// Resolved enum symbol.
    pub symbol: SymbolId,
    /// Enum name.
    pub name: String,
    /// Variants in declaration order.
    pub variants: Vec<MirVariant>,
    /// Whether every payload field of every variant is Copy.
    pub copyable: bool,
    /// Offset of the payload union after the 4-byte tag at offset 0.
    pub payload_offset: usize,
    /// Physical payload layout (tag plus payload union) used for
    /// allocation and clone/drop descriptors.
    pub layout: Layout,
}

/// Concrete iterable category for `IterNext`/`IterWriteBack` (ADR-041).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IterSourceKind {
    /// Fixed-size array with its static length.
    Array {
        /// Static element count.
        length: usize,
    },
    /// Compiler-known `List[T]` handle.
    List,
    /// Compiler-known `Map[K, V]` key table.
    MapKeys,
    /// Compiler-known `Set[T]` key table.
    Set,
}

/// Ownership mode of `IterNext` (ADR-041).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IterMode {
    /// Read-only borrowed element view.
    Read,
    /// Exclusive mutable borrowed element view.
    Mut,
    /// Owned moved-out element.
    Take,
}

/// A mutable `for` loop binding lexically enclosing a lowered MIR block
/// (ADR-041). Preserved by lowering for disconnected dead-code blocks inside
/// a `for mut` body so structural verification can seed the enclosing loop's
/// active binding instead of inferring lexical context from CFG reachability.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LexicalMutLoopBinding {
    /// Borrowed mutable loop binding local.
    pub binding: LocalId,
    /// Iteration root local.
    pub root: LocalId,
    /// Iteration slot local.
    pub slot: LocalId,
    /// Iteration source kind.
    pub source: IterSourceKind,
}

/// Sparse per-block lexical `for mut` loop context recorded by lowering.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockLexicalMutLoops {
    /// Index into the function's basic blocks.
    pub block: usize,
    /// Mutable loop bindings lexically enclosing that block.
    pub bindings: Vec<LexicalMutLoopBinding>,
}

/// MIR instruction forms for Phase 1 and Phase 2.
#[derive(Clone, Debug, PartialEq)]
pub enum InstructionKind {
    /// Explicit, range-classified integer conversion (ADR-043).
    Convert {
        /// Original integer type.
        source: Primitive,
        /// Requested integer type.
        destination: Primitive,
        /// Total or checked, independently verified.
        mode: yom_types::ConversionMode,
        /// Live scalar read once.
        operand: LocalId,
        /// Fresh scalar or checked Result.
        dest: LocalId,
    },
    /// Store a typed constant into a local.
    Const {
        /// Destination local.
        dest: LocalId,
        /// Constant value (must match the destination type).
        value: ConstValue,
    },
    /// Copy a Copy-typed value from an operand into a local.
    Copy {
        /// Destination local.
        dest: LocalId,
        /// Source value.
        source: Operand,
    },
    /// Move a uniquely owned value from a local into a destination local.
    Move {
        /// Destination local.
        dest: LocalId,
        /// Source local.
        source: LocalId,
    },
    /// Start a read borrow of `local` for argument `arg_index` of the
    /// immediately following user call (P3.02). Representation only:
    /// no runtime effect, allocation or CFG edge.
    Borrow {
        /// Argument position in the following call.
        arg_index: usize,
        /// Borrowed local (the call operand for that position).
        local: LocalId,
    },
    /// Start an exclusive borrow of `local` for argument `arg_index`
    /// of the immediately following user call (P3.02). Representation
    /// only: no runtime effect, allocation or CFG edge.
    BorrowMut {
        /// Argument position in the following call.
        arg_index: usize,
        /// Borrowed local (the call operand for that position).
        local: LocalId,
    },
    /// End the borrow for argument `arg_index` started before the
    /// immediately preceding user call; ends appear in reverse
    /// argument order (P3.02). Representation only.
    EndBorrow {
        /// Argument position in the preceding call.
        arg_index: usize,
        /// Borrowed local (the call operand for that position).
        local: LocalId,
    },
    /// Allocate a fresh owned UTF-8 string from a literal value.
    MakeString {
        /// Destination local.
        dest: LocalId,
        /// Literal contents.
        value: String,
    },
    /// Drop the owned value currently held in a local.
    Drop {
        /// Local holding the value to drop.
        local: LocalId,
    },
    /// Allocate a zero-initialized struct payload.
    StructAlloc {
        /// Destination handle local.
        dest: LocalId,
        /// Struct symbol.
        struct_symbol: SymbolId,
    },
    /// Load a struct field into a borrowed destination local.
    FieldLoad {
        /// Destination local.
        dest: LocalId,
        /// Struct handle operand.
        object: Operand,
        /// Struct symbol.
        struct_symbol: SymbolId,
        /// Field index.
        field_index: usize,
    },
    /// Store a field value into a struct payload (dropping an existing owned
    /// field value if present).
    FieldStore {
        /// Struct handle local.
        object: LocalId,
        /// Struct symbol.
        struct_symbol: SymbolId,
        /// Field index.
        field_index: usize,
        /// New value operand.
        value: Operand,
    },
    /// Allocate a zero-initialized enum payload and write the active
    /// variant's discriminant tag at offset 0 (P3.06).
    EnumAlloc {
        /// Destination handle local.
        dest: LocalId,
        /// Enum symbol.
        enum_symbol: SymbolId,
        /// Active variant index in declaration order.
        variant_index: usize,
    },
    /// Store one positional payload field into an enum payload (dropping
    /// an existing owned field value if present), like `FieldStore`.
    EnumFieldStore {
        /// Enum handle local.
        object: LocalId,
        /// Enum symbol.
        enum_symbol: SymbolId,
        /// Active variant index in declaration order.
        variant_index: usize,
        /// Positional payload field index within the variant.
        field_index: usize,
        /// New value operand.
        value: Operand,
    },
    /// Atomically transfer every payload field of the active variant
    /// out of an owned enum temporary into distinct destination locals
    /// and retire the enum shell exactly once (P3.07, ADR-013). The
    /// destinations are in payload order, one per field; the shell
    /// allocation is freed without dropping the transferred fields.
    /// There is no partial or repeated extraction: the object is
    /// consumed, fields move without implicit copying, and the
    /// verifier requires the object's known active variant to be this
    /// variant with complete construction.
    EnumUnpack {
        /// Owned enum shell local, consumed by the unpack.
        object: LocalId,
        /// Enum symbol.
        enum_symbol: SymbolId,
        /// Active variant index in declaration order.
        variant_index: usize,
        /// Destination locals, one per payload field in order.
        dests: Vec<LocalId>,
    },
    /// Allocate a zero-initialized array payload.
    ArrayAlloc {
        /// Destination handle local.
        dest: LocalId,
        /// Element type.
        element: ArrayElement,
        /// Element count.
        length: usize,
    },
    /// Load an array element with a mandatory bounds check.
    IndexLoad {
        /// Destination local.
        dest: LocalId,
        /// Array handle operand.
        object: Operand,
        /// Index operand.
        index: Operand,
        /// Element count.
        length: usize,
    },
    /// Store an array element with a mandatory bounds check.
    IndexStore {
        /// Array handle local.
        object: LocalId,
        /// Index operand.
        index: Operand,
        /// Element count.
        length: usize,
        /// New value operand.
        value: Operand,
    },
    /// Deep clone an explicit value (`clone(x)`).
    Clone {
        /// Destination local.
        dest: LocalId,
        /// Source operand.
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
    /// Advance an array/collection iteration cursor (ADR-041). Writes the
    /// element/key into `dest` (borrowed view for Read/Mut, moved owner for
    /// Take), records its storage index in `slot`, and writes whether an
    /// element exists into `found`.
    IterNext {
        /// Yielded binding local.
        dest: LocalId,
        /// Array/collection handle local.
        root: LocalId,
        /// Cursor scan/index local updated in place.
        cursor: LocalId,
        /// Storage slot/index local written for the current element.
        slot: LocalId,
        /// Bool local indicating whether an element was found.
        found: LocalId,
        /// Concrete iterable kind.
        source: IterSourceKind,
        /// Read, exclusive mut or consuming mode.
        mode: IterMode,
    },
    /// Commit a mutable loop binding back to its array/List storage slot
    /// (ADR-041). Emitted after direct mutation of a `for mut` binding.
    IterWriteBack {
        /// Mutable borrowed loop binding local.
        value: LocalId,
        /// Array/collection handle local.
        root: LocalId,
        /// Storage slot/index local from the matching `IterNext`.
        slot: LocalId,
        /// Concrete iterable kind (Array or List).
        source: IterSourceKind,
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

/// Maximum number of eligible scalar inputs carried by a
/// [`TerminatorKind::ContractTrap`] (ADR-025, P3.33).
pub const MAX_CONTRACT_DETAIL_INPUTS: usize = 4;

/// Maximum byte length of one contract-detail input label.
pub const MAX_CONTRACT_DETAIL_LABEL_BYTES: usize = 128;

/// Maximum byte length of one encoded contract-detail line, including
/// its trailing LF. Longer lines are not emitted at all.
pub const MAX_CONTRACT_DETAIL_LINE_BYTES: usize = 2048;

/// One eligible scalar input of a [`TerminatorKind::ContractTrap`]
/// (ADR-025, P3.33): a direct integer parameter read or a use of an
/// integer `old(...)` parameter/field-path capture, snapshotted as a
/// scalar at the predicate's original evaluation. `label` is the
/// parameter identifier or `old(path)` spelling; `ty` is the integer
/// primitive the operand is formatted at.
#[derive(Clone, Debug, PartialEq)]
pub struct ContractTrapInput {
    /// The `input` label (`amount`, `old(sender.balance)`, ...).
    pub label: String,
    /// The preserved scalar operand holding the input's value.
    pub operand: Operand,
    /// The input's declared integer type.
    pub ty: Type,
}

/// Whether `label` is a valid contract-detail input label: an ASCII
/// identifier `[A-Za-z_][A-Za-z0-9_]*` of at most
/// [`MAX_CONTRACT_DETAIL_LABEL_BYTES`] bytes, or `old(path)` with a
/// dot-separated identifier path under the same total bound. Labels
/// never contain commas, quotes, whitespace or other characters that
/// could break the text/JSON encodings or the comma-separated C
/// labels list.
pub fn is_valid_contract_detail_label(label: &str) -> bool {
    fn identifier(text: &str) -> bool {
        let mut chars = text.chars();
        match chars.next() {
            Some(first) if first.is_ascii_alphabetic() || first == '_' => {}
            _ => return false,
        }
        chars.all(|character| character.is_ascii_alphanumeric() || character == '_')
    }
    if label.is_empty() || label.len() > MAX_CONTRACT_DETAIL_LABEL_BYTES {
        return false;
    }
    if let Some(path) = label
        .strip_prefix("old(")
        .and_then(|rest| rest.strip_suffix(')'))
    {
        return path.split('.').all(identifier);
    }
    identifier(label)
}

/// One variant edge of an [`TerminatorKind::EnumDispatch`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EnumEdge {
    /// Variant index in declaration order.
    pub variant_index: usize,
    /// Successor block entered when the tag names this variant.
    pub target: BlockId,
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
    /// Checked dispatch on an enum value's stored `u32` discriminant
    /// tag (P3.07, ADR-013): exactly one edge per variant, in any
    /// order. The verifier refines the object's known active variant
    /// to the edge's variant along that edge only; an unmatched tag
    /// traps as unreachable at runtime. The object is read, not
    /// consumed — `EnumUnpack` on the taken edge retires it.
    EnumDispatch {
        /// Enum value operand (a local).
        object: Operand,
        /// Enum symbol.
        enum_symbol: SymbolId,
        /// One edge per variant.
        edges: Vec<EnumEdge>,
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
    /// Raise a contract failure with opt-in scalar comparison detail
    /// (ADR-025, P3.33). This is the additive false-edge terminator
    /// for an eligible `requires`/`ensures` check: a top-level integer
    /// equality whose already-evaluated operands are preserved as
    /// scalars at their original evaluation. All other contract
    /// failures keep [`TerminatorKind::Trap`]. The terminator is
    /// terminal like `Trap` (no successors): on the detail-enabled
    /// path the native runtime prints the unchanged fatal line plus
    /// one bounded detail line before aborting, and the interpreter
    /// reports the same structured detail without aborting its host.
    /// The verifier requires `kind` to be
    /// [`TrapKind::PreconditionFailed`] or
    /// [`TrapKind::PostconditionFailed`], `left`/`right` to match the
    /// integer `operand_ty`, and at most
    /// [`MAX_CONTRACT_DETAIL_INPUTS`] inputs with valid unique labels
    /// and matching integer operand types, all live on this edge.
    ContractTrap {
        /// Contract failure category (precondition or postcondition).
        kind: TrapKind,
        /// Preserved left comparison operand, at `operand_ty`.
        left: Operand,
        /// Preserved right comparison operand, at `operand_ty`.
        right: Operand,
        /// The declared comparison operand type (an integer primitive).
        operand_ty: Type,
        /// Eligible scalar inputs in predicate use order (at most four).
        inputs: Vec<ContractTrapInput>,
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
    /// Destruction-hook identity (ADR-021): `Some(owner_symbol)` when
    /// this function is the verified `close(mut self)` hook of that
    /// resource owner; `None` for ordinary functions. Explicit calls
    /// to a hook function are invalid MIR; only the guarded drop path
    /// invokes it.
    pub destruction_hook_for: Option<SymbolId>,
    /// Sparse per-block lexically enclosing `for mut` loop bindings recorded
    /// by lowering (ADR-041); empty for hand-built MIR. Structural
    /// verification uses these only to seed disconnected unreachable blocks
    /// lowered inside a mutable loop body.
    pub lexical_mut_loops: Vec<BlockLexicalMutLoops>,
}

impl MirFunction {
    /// Diagnostics use the declaration name, not the specialization's
    /// `$<symbol>` suffix needed for distinct verifier and linker identities.
    pub fn diagnostic_name(&self) -> &str {
        if let Some((name, suffix)) = self.name.rsplit_once('$')
            && !suffix.is_empty()
            && suffix.chars().all(|character| character.is_ascii_digit())
        {
            return name;
        }
        &self.name
    }

    /// Returns the locals used as read-only loop bindings by any `IterNext`
    /// in this function (ADR-041). These bindings share the ordinary
    /// borrowed-local representation, so verifier and ownership passes use
    /// this identity to distinguish them from projected borrowed temporaries
    /// that may still be mutated through a mutable receiver.
    pub fn read_loop_bindings(&self) -> std::collections::HashSet<LocalId> {
        self.blocks
            .iter()
            .flat_map(|block| block.instructions.iter())
            .filter_map(|instruction| match &instruction.kind {
                InstructionKind::IterNext {
                    dest,
                    mode: IterMode::Read,
                    ..
                } => Some(*dest),
                _ => None,
            })
            .collect()
    }

    /// Returns the read-only loop bindings and every handle-valued view
    /// transitively derived from them through `FieldLoad`/`IndexLoad`
    /// (ADR-041). Such views are immutable for receiver calls, in-place
    /// stores and `buffer_push`; views derived from `for mut` bindings are
    /// deliberately not included.
    pub fn read_loop_views(&self) -> std::collections::HashSet<LocalId> {
        fn is_handle(ty: Type) -> bool {
            matches!(
                ty,
                Type::Struct(_)
                    | Type::Enum(_)
                    | Type::Array { .. }
                    | Type::Arguments
                    | Type::ProcessOutput
                    | Type::JsonValue
                    | Type::Child
                    | Type::Primitive(Primitive::String | Primitive::Buffer)
            )
        }
        let mut views = self.read_loop_bindings();
        loop {
            let mut changed = false;
            for block in &self.blocks {
                for instruction in &block.instructions {
                    let dest_handle = |dest: LocalId| {
                        self.locals
                            .get(dest.index())
                            .is_some_and(|entry| is_handle(entry.ty))
                    };
                    match &instruction.kind {
                        InstructionKind::FieldLoad {
                            dest,
                            object: Operand::Local(object),
                            ..
                        }
                        | InstructionKind::IndexLoad {
                            dest,
                            object: Operand::Local(object),
                            ..
                        } => {
                            if views.contains(object) && dest_handle(*dest) && views.insert(*dest) {
                                changed = true;
                            }
                        }
                        InstructionKind::Move { dest, source } => {
                            if views.contains(source) && dest_handle(*dest) && views.insert(*dest) {
                                changed = true;
                            }
                        }
                        InstructionKind::EnumUnpack { object, dests, .. }
                            if views.contains(object) =>
                        {
                            for dest in dests {
                                if dest_handle(*dest) && views.insert(*dest) {
                                    changed = true;
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            if !changed {
                break;
            }
        }
        views
    }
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
    /// Struct layout metadata in source order.
    pub structs: Vec<MirStruct>,
    /// Enum layout metadata in source order.
    pub enums: Vec<MirEnum>,
    /// Module functions and flattened methods in source order.
    pub functions: Vec<MirFunction>,
    /// Test declarations in source order.
    pub tests: Vec<MirTest>,
}
