//! Typed high-level intermediate representation for Yom.
//!
//! HIR preserves the resolved symbols, checked types and source spans of the
//! AST while normalizing literals into typed [`ConstValue`] constants and call
//! targets into direct function/builtin references. It has no CFG or backend
//! types; MIR lowering consumes it next.

use yom_resolve::SymbolId;
use yom_source::SourceSpan;
pub use yom_types::ConstValue;
use yom_types::Type;

pub use yom_ast::{AssignOp, BinaryOp, ContractKind, UnaryOp};

mod lower;

pub use lower::lower_module;

/// An import declaration preserved for later module phases.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HirImport {
    /// Dotted path segments.
    pub path: Vec<String>,
    /// The import's source span.
    pub span: SourceSpan,
}

/// A module in typed HIR form.
#[derive(Clone, Debug, PartialEq)]
pub struct HirModule {
    /// Imports in source order.
    pub imports: Vec<HirImport>,
    /// Functions in source order.
    pub functions: Vec<HirFunction>,
    /// Tests in source order.
    pub tests: Vec<HirTest>,
    /// The module span.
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
    /// The function name.
    pub name: String,
    /// Whether the function is marked `pub`.
    pub is_pub: bool,
    /// Parameters in source order.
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
        /// The typed initializer.
        value: HirExpr,
    },
    /// An assignment to an existing local.
    Assign {
        /// The resolved target symbol.
        target: SymbolId,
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
    /// A while loop.
    While {
        /// The typed boolean condition.
        condition: HirExpr,
        /// The loop body.
        body: HirBlock,
    },
    /// A break statement.
    Break,
    /// A continue statement.
    Continue,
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

/// The direct call target of a HIR call expression.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallTarget {
    /// A module function by resolved symbol.
    Function(SymbolId),
    /// The `print` builtin.
    Print,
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
    /// Member access (rejected by Phase 1 type checking; retained for
    /// representation completeness).
    Member {
        /// The object expression.
        object: Box<HirExpr>,
        /// The member name.
        field: String,
    },
    /// Indexing (rejected by Phase 1 type checking; retained for
    /// representation completeness).
    Index {
        /// The object expression.
        object: Box<HirExpr>,
        /// The index expression.
        index: Box<HirExpr>,
    },
}
