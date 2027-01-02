//! Typed high-level intermediate representation for Yom.
//!
//! HIR preserves the resolved symbols, checked types and source spans of the
//! AST while normalizing literals into typed [`ConstValue`] constants and call
//! targets into direct function/builtin references. It has no CFG or backend
//! types; MIR lowering consumes it next.

use yom_resolve::SymbolId;
use yom_source::SourceSpan;
use yom_types::Type;
pub use yom_types::{
    CollectionInfo, CollectionKind, CollectionOp, ConstValue, EnumInfo, StructInfo,
};

pub use yom_ast::{AssignOp, BinaryOp, ContractKind, ParamMode, ReceiverMode, UnaryOp};

mod lower;
mod monomorphize;

pub use lower::{lower_module, lower_module_with_foreign};
pub use monomorphize::monomorphize;

/// An import declaration preserved for later module phases.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HirImport {
    /// Dotted path segments.
    pub path: Vec<String>,
    /// The import's source span.
    pub span: SourceSpan,
}

/// A specialization request with its checked, instance-local predicates.
#[derive(Clone, Debug, PartialEq)]
pub struct HirInstance {
    /// Checked substitution and body.
    pub request: yom_types::GenericInstance,
    /// Clauses in declaration order, with original source spans.
    pub contracts: Vec<HirContractClause>,
    /// Branches whose parameter returns still need concrete types.
    pub block: TemplateBlock,
}

/// Template control flow. Concrete expressions are ordinary typed HIR;
/// parameter references get their types only after relocation.
#[derive(Clone, Debug, PartialEq)]
pub struct TemplateBlock {
    /// Original suite location.
    pub span: SourceSpan,
    /// Source-ordered statements and locations.
    pub statements: Vec<(SourceSpan, TemplateStmt)>,
}

/// An operand which may still depend on a formal type.
#[derive(Clone, Debug, PartialEq)]
pub enum TemplateValue {
    /// Fixed conversion and result, with a possibly substituted operand.
    Convert(
        SourceSpan,
        yom_types::IntegerConversion,
        Type,
        Box<TemplateValue>,
    ),
    /// Formal by declaration index, at the indicated use site.
    Parameter(usize, SourceSpan),
    /// Substitution-dependent binding by declaration index.
    Local(usize, SourceSpan),
    /// Direct call identified by its expression span.
    Call(SourceSpan, Vec<TemplateValue>),
    /// `Display` `print(x)`: the target at this span is the resolved
    /// `to_text` method called once before printing its string result.
    Print(SourceSpan, Box<TemplateValue>),
    /// Explicit transfer or exclusive borrow, retaining the modifier span.
    Argument(SourceSpan, yom_ast::ParamMode, Box<TemplateValue>),
    /// Checked field selection on a nominal binding.
    Member(SourceSpan, String, Box<TemplateValue>),
    /// Source-ordered initializers paired with declaration indices.
    Struct(SourceSpan, Vec<(usize, TemplateValue)>),
    /// Variant with a per-instance enum identity and source-ordered payloads.
    Variant(SourceSpan, usize, Vec<TemplateValue>),
    /// A checked expression independent of the substitution.
    Fixed(HirExpr),
}

/// Iterable source in a generic `for` template.
#[derive(Clone, Debug, PartialEq)]
pub enum TemplateForSource {
    /// Exclusive-next integer range with concrete bounds.
    Range {
        /// Inclusive start expression, evaluated once.
        start: TemplateValue,
        /// Exclusive end expression, evaluated once.
        end: TemplateValue,
    },
    /// Array, collection or owned iterator expression.
    Value(TemplateValue),
}

/// A statement in a checked template.
#[derive(Clone, Debug, PartialEq)]
pub enum TemplateStmt {
    /// Local index, source name, mutability and initializer.
    Bind(usize, String, bool, TemplateValue),
    /// Reassign a local or a mutable parameter.
    Assign(Box<TemplateValue>, TemplateValue),
    /// A fully checked statement independent of the substitution.
    Fixed(Box<HirStmt>),
    /// Call evaluated for its effects.
    Expr(TemplateValue),
    /// Return a parameter or a concrete expression.
    Return(TemplateValue),
    /// Check an assertion.
    Assert(TemplateValue),
    /// Conditional control flow.
    If(TemplateValue, TemplateBlock, Option<TemplateBlock>),
    /// Loop with a boolean condition and checked invariants.
    While(TemplateValue, Vec<HirInvariant>, TemplateBlock),
    /// Iteration with a template-local binding and symbolic source.
    For {
        /// Local index in `GenericInstance::locals` for the loop binding.
        local: usize,
        /// Source binding name.
        name: String,
        /// Whether the binding is declared `mut`.
        mutable: bool,
        /// Ownership access of the loop binding.
        access: HirForAccess,
        /// Checked iterable source.
        source: TemplateForSource,
        /// Loop invariants checked around the body.
        invariants: Vec<HirInvariant>,
        /// Loop body.
        body: TemplateBlock,
    },
    /// Match on a specialization-dependent enum value.
    Match(TemplateValue, Vec<TemplateMatchArm>),
}

/// One arm of a template match before concrete enum identity is attached.
#[derive(Clone, Debug, PartialEq)]
pub struct TemplateMatchArm {
    /// Index of the variant in declaration order.
    pub variant_index: usize,
    /// Variant name as written.
    pub variant_name: String,
    /// Concrete arm bindings for this instance.
    pub bindings: Vec<HirBinding>,
    /// Typed arm body.
    pub body: TemplateBlock,
    /// Pattern span.
    pub pattern_span: SourceSpan,
    /// Full arm span.
    pub span: SourceSpan,
}

/// A module in typed HIR form.
#[derive(Clone, Debug, PartialEq)]
pub struct HirModule {
    /// Checked symbolic bodies and their reserved direct targets, pending merge.
    pub instances: Vec<HirInstance>,
    /// Imports in source order.
    pub imports: Vec<HirImport>,
    /// Struct definitions in source order.
    pub structs: Vec<HirStruct>,
    /// Enum definitions in source order.
    pub enums: Vec<HirEnum>,
    /// Functions and flattened struct methods in source order.
    pub functions: Vec<HirFunction>,
    /// Tests in source order.
    pub tests: Vec<HirTest>,
    /// The module span.
    pub span: SourceSpan,
}

/// A typed struct definition.
#[derive(Clone, Debug, PartialEq)]
pub struct HirStruct {
    /// Counts toward the merged program's specialization budget.
    pub is_specialization: bool,
    /// Resolved struct symbol.
    pub symbol: SymbolId,
    /// Struct name.
    pub name: String,
    /// Whether the struct is `pub`.
    pub is_pub: bool,
    /// Fields in declaration order.
    pub fields: Vec<HirField>,
    /// Structure invariants in source order.
    pub invariants: Vec<HirInvariant>,
    /// Method symbols in declaration order.
    pub methods: Vec<SymbolId>,
    /// Whether this is a `resource` declaration (ADR-021).
    pub is_resource: bool,
    /// The resolved destruction-hook (`close(mut self)`) symbol for a
    /// resource; `None` for an ordinary struct.
    pub destruction_hook: Option<SymbolId>,
    /// Whether all fields are Copy.
    pub copyable: bool,
    /// Collection metadata for compiler-known collection handle types.
    pub collection: Option<CollectionInfo>,
    /// Target layout.
    pub layout: yom_types::Layout,
    /// Source span.
    pub span: SourceSpan,
}

/// A typed enum definition (P3.06, ADR-012).
#[derive(Clone, Debug, PartialEq)]
pub struct HirEnum {
    /// User generic layout counted against the merged instance budget.
    pub is_specialization: bool,
    /// Resolved enum symbol.
    pub symbol: SymbolId,
    /// Enum name.
    pub name: String,
    /// Whether the enum is `pub`.
    pub is_pub: bool,
    /// Variants in declaration order.
    pub variants: Vec<HirEnumVariant>,
    /// Whether every payload field of every variant is Copy.
    pub copyable: bool,
    /// Offset of the payload union after the 4-byte tag at offset 0.
    pub payload_offset: usize,
    /// Physical layout (tag plus payload union).
    pub layout: yom_types::Layout,
    /// Source span.
    pub span: SourceSpan,
}

/// A typed enum variant.
#[derive(Clone, Debug, PartialEq)]
pub struct HirEnumVariant {
    /// Variant name.
    pub name: String,
    /// Resolved `u32` discriminant.
    pub discriminant: u32,
    /// Positional payload fields in declaration order.
    pub payload: Vec<HirEnumField>,
    /// Source span.
    pub span: SourceSpan,
}

/// A typed positional enum payload field.
#[derive(Clone, Debug, PartialEq)]
pub struct HirEnumField {
    /// Payload type.
    pub ty: Type,
    /// Absolute byte offset within the enum layout.
    pub offset: usize,
    /// Source span.
    pub span: SourceSpan,
}

/// A typed struct field.
#[derive(Clone, Debug, PartialEq)]
pub struct HirField {
    /// Field name.
    pub name: String,
    /// Field type.
    pub ty: Type,
    /// Byte offset.
    pub offset: usize,
    /// Default expression, if any.
    pub default: Option<HirExpr>,
    /// Source span.
    pub span: SourceSpan,
}

/// A typed structure invariant.
#[derive(Clone, Debug, PartialEq)]
pub struct HirInvariant {
    /// Resolved synthetic `self` symbol for structure invariants.
    pub self_symbol: Option<SymbolId>,
    /// Typed predicate expression.
    pub expr: HirExpr,
    /// Invariant span from keyword through expression.
    pub span: SourceSpan,
}

/// The outcome tag selected by a guarded `ensures` clause (P3.32,
/// ADR-025): the predicate runs only when the actual `Result` return
/// carries this tag. Unknown tags never reach HIR (the checker rejects
/// them with `E2027`); lowering fails closed on any other spelling.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HirResultTag {
    /// `Result.Ok:`.
    Ok,
    /// `Result.Err:`.
    Err,
}

/// Selector metadata on a guarded `ensures` clause (P3.32, ADR-025),
/// carried from the AST selector through HIR lowering and the bundled
/// module merge (which relocates `enum_symbol` like every other symbol).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HirContractSelector {
    /// The selected outcome tag.
    pub tag: HirResultTag,
    /// The enclosing function's checked `Result[T, E]` specialization
    /// symbol (the same symbol as the function's return type).
    pub enum_symbol: SymbolId,
    /// The selector span from `Result` through the tag, excluding the
    /// colon.
    pub span: SourceSpan,
}

/// A typed function contract clause with owner identity and stable ordinal.
#[derive(Clone, Debug, PartialEq)]
pub struct HirContractClause {
    /// The owning function's resolved symbol.
    pub owner: SymbolId,
    /// Zero-based source-order ordinal across the owning function's contract
    /// prefix (requires clauses first, then ensures).
    pub ordinal: usize,
    /// Precondition or postcondition.
    pub kind: ContractKind,
    /// The optional `Result.<tag>:` outcome selector guarding this
    /// clause (P3.32, ADR-025); `None` runs the predicate on every
    /// normal return, as before.
    pub selector: Option<HirContractSelector>,
    /// The typed predicate expression (type `bool`).
    pub expr: HirExpr,
    /// The clause span from keyword through expression end, excluding newline.
    pub span: SourceSpan,
}

/// A typed function.
#[derive(Clone, Debug, PartialEq)]
pub struct HirFunction {
    /// The function's resolved symbol.
    pub symbol: SymbolId,
    /// The function name (mangled `Type.method` for methods).
    pub name: String,
    /// Whether the function is marked `pub`.
    pub is_pub: bool,
    /// Method receiver mode (`None` for module-level functions).
    pub receiver: Option<ReceiverMode>,
    /// Owning struct symbol for methods.
    pub owner_struct: Option<SymbolId>,
    /// When this function is the destruction hook of a resource, the
    /// owner resource symbol (ADR-021); `None` for ordinary functions.
    pub destruction_hook_for: Option<SymbolId>,
    /// Parameters in source order (receiver first for methods).
    pub params: Vec<HirParam>,
    /// Checked return type (`void` when omitted).
    pub return_type: Type,
    /// Typed contract clauses in source order.
    pub contracts: Vec<HirContractClause>,
    /// Resolved `result` pseudo-binding symbol when referenced by ensures.
    pub result_symbol: Option<SymbolId>,
    /// The typed body.
    pub body: HirBlock,
    /// The function's source span.
    pub span: SourceSpan,
}

/// A typed function parameter.
#[derive(Clone, Debug, PartialEq)]
pub struct HirParam {
    /// The parameter's resolved symbol.
    pub symbol: SymbolId,
    /// The parameter name.
    pub name: String,
    /// Ownership mode (`x`, `mut x` or `take x`; receivers map
    /// `self`/`mut self` to read/`mut`).
    pub mode: ParamMode,
    /// The checked parameter type.
    pub ty: Type,
    /// The parameter's source span.
    pub span: SourceSpan,
}

/// A typed test declaration.
#[derive(Clone, Debug, PartialEq)]
pub struct HirTest {
    /// The decoded test name.
    pub name: String,
    /// The typed test body.
    pub body: HirBlock,
    /// The test declaration's source span.
    pub span: SourceSpan,
}

/// A typed block of statements.
#[derive(Clone, Debug, PartialEq)]
pub struct HirBlock {
    /// Statements in source order.
    pub statements: Vec<HirStmt>,
    /// The block span.
    pub span: SourceSpan,
}

/// A typed statement.
#[derive(Clone, Debug, PartialEq)]
pub struct HirStmt {
    /// The typed statement kind.
    pub kind: HirStmtKind,
    /// The statement span.
    pub span: SourceSpan,
}

/// Ownership access of a `for` loop binding (ADR-041).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HirForAccess {
    /// Read-only borrowed element view.
    Read,
    /// Exclusive mutable borrowed element view.
    Mut,
    /// Owned consuming element binding.
    Owned,
}

/// Checked iterable source of a `for` statement (ADR-041).
#[derive(Clone, Debug, PartialEq)]
pub enum HirForSource {
    /// Exclusive-next integer range.
    Range {
        /// Bound integer type.
        ty: Type,
        /// Inclusive start expression, evaluated once.
        start: Box<HirExpr>,
        /// Exclusive end expression, evaluated once.
        end: Box<HirExpr>,
    },
    /// Fixed-size array borrowed or consumed by the loop.
    Array {
        /// Static element count.
        length: usize,
        /// Array expression evaluated at entry.
        value: Box<HirExpr>,
    },
    /// `List[T]` borrowed or consumed by the loop.
    List {
        /// List expression evaluated at entry.
        value: Box<HirExpr>,
    },
    /// `Map[K, V]` key iteration.
    MapKeys {
        /// Map expression evaluated at entry.
        value: Box<HirExpr>,
    },
    /// `Set[T]` key iteration.
    Set {
        /// Set expression evaluated at entry.
        value: Box<HirExpr>,
    },
    /// Owned `Iterator[E]` consumption.
    Iterator {
        /// Yielded item type.
        item: Type,
        /// Resolved `next` method symbol.
        next_method: SymbolId,
        /// Canonical `Option[item]` return shell.
        option_type: Type,
        /// Iterator expression moved at entry.
        value: Box<HirExpr>,
    },
}

/// Typed statement forms.
#[derive(Clone, Debug, PartialEq)]
pub enum HirStmtKind {
    /// A local binding with its symbol and checked type.
    Let {
        /// The binding's resolved symbol.
        symbol: SymbolId,
        /// The binding name.
        name: String,
        /// Whether the binding is mutable.
        mutable: bool,
        /// The checked binding type.
        ty: Type,
        /// The typed initializer (`None` for uninitialized `var`).
        value: Option<HirExpr>,
    },
    /// An assignment to a local, field, or array element.
    Assign {
        /// Assignment target lvalue.
        target: HirLValue,
        /// The target's checked type.
        target_ty: Type,
        /// The assignment operator.
        op: AssignOp,
        /// The typed right-hand expression.
        value: HirExpr,
    },
    /// An expression statement.
    Expr(HirExpr),
    /// A return statement.
    Return {
        /// The optional typed return value.
        value: Option<HirExpr>,
    },
    /// An assertion statement.
    Assert {
        /// The typed boolean condition.
        condition: HirExpr,
    },
    /// A conditional statement.
    If {
        /// The typed boolean condition.
        condition: HirExpr,
        /// The taken block.
        then_block: HirBlock,
        /// The optional else block.
        else_block: Option<HirBlock>,
    },
    /// `for [mut] name in [move] source: invariant* body` (ADR-041).
    For {
        /// Resolved loop binding symbol.
        symbol: SymbolId,
        /// Source binding name.
        name: String,
        /// Checked binding type.
        binding_type: Type,
        /// Whether the binding is declared `mut`.
        binding_mutable: bool,
        /// Ownership access of the binding.
        access: HirForAccess,
        /// Checked iterable source evaluated once at entry.
        source: HirForSource,
        /// Loop invariants checked at entry, back edges and exit.
        invariants: Vec<HirInvariant>,
        /// Loop body block.
        body: HirBlock,
    },
    /// A scoped resource block (P3.12, ADR-023): the typed
    /// initializer evaluated in the enclosing scope into the mutable
    /// scoped binding, then the suite block that binding lives in.
    /// The binding symbol and checked type travel with the node so
    /// module relocation remaps both like a `let` binding.
    With {
        /// The scoped binding's resolved symbol.
        symbol: SymbolId,
        /// The binding name.
        name: String,
        /// The checked binding (resource) type.
        ty: Type,
        /// The typed initializer expression.
        value: HirExpr,
        /// The suite block.
        body: HirBlock,
    },
    /// A while loop.
    While {
        /// The typed boolean condition.
        condition: HirExpr,
        /// Loop invariants checked before entry, at back edges and on exit.
        invariants: Vec<HirInvariant>,
        /// The loop body.
        body: HirBlock,
    },
    /// An exhaustive enum match (P3.07, ADR-013): the typed scrutinee
    /// (evaluated once into a fresh value) and one arm per variant.
    Match {
        /// The typed scrutinee expression.
        scrutinee: HirExpr,
        /// Arms in source order.
        arms: Vec<HirMatchArm>,
    },
    /// A break statement.
    Break,
    /// A continue statement.
    Continue,
}

/// One typed `case Enum.Variant(bindings):` arm of a `match` (P3.07).
#[derive(Clone, Debug, PartialEq)]
pub struct HirMatchArm {
    /// Resolved enum symbol (the arm qualifier).
    pub enum_symbol: SymbolId,
    /// Active variant index in declaration order.
    pub variant_index: usize,
    /// The variant name as written.
    pub variant_name: String,
    /// Immutable positional bindings in payload order.
    pub bindings: Vec<HirBinding>,
    /// The typed arm body.
    pub body: HirBlock,
    /// The pattern span (qualifier through bindings).
    pub pattern_span: SourceSpan,
    /// The full arm span.
    pub span: SourceSpan,
}

/// One typed match-arm binding.
#[derive(Clone, Debug, PartialEq)]
pub struct HirBinding {
    /// The binding's resolved symbol.
    pub symbol: SymbolId,
    /// The binding name.
    pub name: String,
    /// The checked payload type.
    pub ty: Type,
    /// The binding identifier span.
    pub span: SourceSpan,
}

/// A typed assignment target lvalue.
#[derive(Clone, Debug, PartialEq)]
pub enum HirLValue {
    /// Direct local binding.
    Local(SymbolId),
    /// Field of a struct value.
    Field {
        /// Struct expression.
        object: Box<HirExpr>,
        /// Struct symbol.
        struct_symbol: SymbolId,
        /// Field index in declaration order.
        field_index: usize,
        /// Full lvalue expression span.
        span: SourceSpan,
    },
    /// Fixed-size array element.
    Index {
        /// Array expression.
        object: Box<HirExpr>,
        /// Index expression.
        index: Box<HirExpr>,
        /// Full lvalue expression span.
        span: SourceSpan,
    },
}

/// A typed expression.
#[derive(Clone, Debug, PartialEq)]
pub struct HirExpr {
    /// The expression form.
    pub kind: HirExprKind,
    /// The checked expression type.
    pub ty: Type,
    /// The expression source span.
    pub span: SourceSpan,
}

/// Content identity of an operation within a resolved native package.
/// The digest is an index, not authority: verification requires driver facts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct OperationId(pub [u8; 32]);

/// The direct call target of a HIR call expression.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallTarget {
    /// A concrete numeric pair. Lowered to a dedicated MIR instruction.
    Convert(yom_types::IntegerConversion),
    /// A module function or flattened method by resolved symbol.
    Function(SymbolId),
    /// A checked native operation; no source text participates in dispatch.
    Foreign(OperationId),
    /// The `print` builtin.
    Print,
    /// Deep-copy builtin `clone(x)`.
    Clone,
    /// `buffer_new()`.
    BufferNew,
    /// `buffer_push(buffer, byte)`.
    BufferPush,
    /// `buffer_get(buffer, index)`.
    BufferGet,
    /// `buffer_len(buffer)`.
    BufferLen,
    /// Checked, flushed stream output, returning byte count or -1.
    WriteStdout,
    /// Checked diagnostic stream output.
    WriteStderr,
    /// Private std.bytes buffer to validated text conversion.
    DecodeUtf8,
    /// Private std.bytes text to owned buffer conversion.
    EncodeUtf8,
    /// `string_len(string)`.
    StringLen,
    /// `len(array)` fixed-array element count (fallback builtin).
    ArrayLen,
    /// `to_string(int)` owned decimal string (fallback builtin).
    IntToString,
    /// Compiler-synthesized `Hashable.hash` for primitive values.
    HashValue,
    /// `alloc_count()` instrumentation builtin.
    AllocCount,
    /// `free_count()` instrumentation builtin.
    FreeCount,
    /// `live_allocations()` instrumentation builtin.
    LiveAllocations,
    /// Explicit Result discard `discard_result(expr)` (fallback
    /// builtin, ADR-019): evaluates its argument once as a read and
    /// has no runtime effect; the ownership pass acknowledges the
    /// outcome group there.
    DiscardResult,
    /// Trusted private `__monotonic_ns()` (P3.40): bound by resolved
    /// identity only inside the bundled `std.time` source; returns
    /// nanoseconds from a portable monotonic origin.
    MonotonicNs,
    /// Trusted private `__unix_ns()` (P3.40): bound by resolved
    /// identity only inside the bundled `std.time` source; returns
    /// nanoseconds since the Unix epoch from the wall clock.
    UnixNs,
    /// Bundled `std.testing.assert_eq_int(actual, expected)` direct
    /// call (ADR-027, P3.40): HIR lowering dispatches a qualified
    /// call by the resolved external identity (module path
    /// `std.testing`, export `assert_eq_int`) before the merge, so
    /// the trap carries the caller's span and both integer values
    /// instead of the bundled helper body's `assert` line. The
    /// bundled function keeps its reviewed signature (arity/type
    /// checking is unchanged) and its body remains the reference
    /// check; user functions of the same name stay ordinary calls.
    AssertEqInt,
    /// Bundled `std.testing.assert_ne_int(actual, expected)` direct
    /// call (ADR-027, P3.40): the not-equal counterpart of
    /// [`CallTarget::AssertEqInt`], dispatched by the same resolved
    /// identity.
    AssertNeInt,
    /// Trusted private `__read_line()` (ADR-020): bound by resolved
    /// identity only inside the bundled `std.io` source; reads one
    /// stdin line as `Result[string, InputError]`.
    ReadLine,
    /// Trusted private `__byte_at(text, index)` (ADR-020): bound by
    /// resolved identity only inside the bundled `std.convert`
    /// source; checked UTF-8 byte access returning `int` 0-255.
    StringByteAt,
    /// Trusted private `__slice(text, start, end)` (ADR-027): bound
    /// by resolved identity only inside the bundled `std.string`
    /// source; checked UTF-8 byte-range slice returning freshly
    /// owned `string` on scalar boundaries.
    StringSlice,
    /// Trusted private operation (ADR-029/ADR-030/ADR-031): one
    /// of the thirty-two intrinsics (the six `__env_*` operations
    /// bound by resolved identity only inside the bundled
    /// `std.env` source, `__fs_read_text`/`__fs_write_text` bound
    /// only inside the bundled `std.fs` source, the eight
    /// `__json_*` operations bound only inside the bundled
    /// `std.json` source, and the sixteen `__process_*`
    /// operations — the six ADR-029 operations plus the ten
    /// ADR-031 interactive-child operations — bound only inside
    /// the bundled `std.process` source), keyed by
    /// the single [`EnvOp`](yom_types::EnvOp) descriptor (spelling,
    /// modes, canonical signature) in `yom-types`. Arguments keep
    /// their written `mut`/`move` wrappers, exactly as for an
    /// ordinary call with the descriptor signature.
    Env(yom_types::EnvOp),
    /// Compiler-provided collection operation (ADR-040): receiver first for
    /// every op except `New`, which has no arguments and writes its result
    /// local. `hash`/`equals` are the resolved key/element protocol method
    /// symbols for operations that call them.
    Collection {
        /// Collection operation.
        op: CollectionOp,
        /// Resolved `Hashable.hash` for Map/Set operations.
        hash: Option<SymbolId>,
        /// Resolved `Equatable.equals` for equality-using operations.
        equals: Option<SymbolId>,
        /// Copy slot flags selecting read+clone versus move call modes.
        copy_a: bool,
        /// Copy slot flags selecting read+clone versus move call modes.
        copy_b: bool,
    },
}

/// Typed expression forms.
#[derive(Clone, Debug, PartialEq)]
pub enum HirExprKind {
    /// A typed constant literal.
    Literal(ConstValue),
    /// A reference to a local or parameter symbol.
    Local(SymbolId),
    /// A reference to a function or builtin as a value (not valid in accepted
    /// Phase 1 programs; retained for representation completeness).
    FunctionRef(SymbolId),
    /// A unary operation.
    Unary {
        /// The operator.
        op: UnaryOp,
        /// The typed operand.
        operand: Box<HirExpr>,
    },
    /// A binary operation.
    Binary {
        /// The operator.
        op: BinaryOp,
        /// Left operand.
        left: Box<HirExpr>,
        /// Right operand.
        right: Box<HirExpr>,
    },
    /// A direct call.
    Call {
        /// The call target.
        target: CallTarget,
        /// Typed arguments in source order.
        args: Vec<HirExpr>,
    },
    /// Member access on a struct (field index resolved).
    Member {
        /// The object expression.
        object: Box<HirExpr>,
        /// The member name.
        field: String,
        /// Struct symbol.
        struct_symbol: SymbolId,
        /// Field index in declaration order.
        field_index: usize,
    },
    /// Fixed-size array indexing with bounds checking.
    Index {
        /// The object expression.
        object: Box<HirExpr>,
        /// The index expression.
        index: Box<HirExpr>,
    },
    /// Struct literal with field initializers in evaluation order (ADR-008).
    StructLit {
        /// Struct symbol.
        struct_symbol: SymbolId,
        /// Field initializers in evaluation order: explicit initializers in
        /// source order first, then the omitted fields' defaults in
        /// declaration order. Each pair carries the field's declaration
        /// index, which keeps storage layout and drop rules unchanged.
        fields: Vec<(usize, HirExpr)>,
    },
    /// Fixed-size array literal.
    ArrayLit(Vec<HirExpr>),
    /// Repeat array literal `[value; count]`.
    ArrayRepeat {
        /// Repeated value.
        value: Box<HirExpr>,
        /// Count.
        count: usize,
    },
    /// Enum construction `Enum.Variant(args...)` (P3.06): the enum
    /// symbol, the active variant index, and positional payload
    /// expressions in declaration order (empty for a unit variant).
    EnumLit {
        /// Enum symbol.
        enum_symbol: SymbolId,
        /// Active variant index in declaration order.
        variant_index: usize,
        /// Positional payload expressions in evaluation order.
        args: Vec<HirExpr>,
    },
    /// Old-value capture `old(expr)` (valid only in `ensures`).
    Old(Box<HirExpr>),
    /// Explicit mutable call argument `mut x` (P3.01); only valid
    /// directly against a `mut` parameter.
    MutArg(Box<HirExpr>),
    /// Explicit owning call argument `move x` (P3.01); only valid
    /// directly against a `take` parameter.
    MoveArg(Box<HirExpr>),
    /// Postfix Result propagation `operand?` (P3.10, ADR-018): the
    /// typed operand, its compiler-known `Result[T, E]` specialization
    /// with the `Ok`/`Err` variant indices, and the enclosing
    /// function's `Result[U, E]` specialization (same canonical `E`)
    /// with its `Err` variant index. The HIR expression type is the
    /// success payload `T` (possibly `void` for a statement use).
    Propagate {
        /// The independently typed propagation operand.
        operand: Box<HirExpr>,
        /// Operand specialization symbol (`Result[T, E]`).
        operand_enum: SymbolId,
        /// Index of the operand's `Ok` variant.
        ok_variant: usize,
        /// Index of the operand's `Err` variant.
        err_variant: usize,
        /// Enclosing return specialization symbol (`Result[U, E]`).
        return_enum: SymbolId,
        /// Index of the return specialization's `Err` variant.
        return_err_variant: usize,
    },
}
