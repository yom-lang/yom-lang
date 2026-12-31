//! Pure syntax data for the Yom foundation grammar.
//!
//! Every node carries a half-open byte [`SourceSpan`] into its source file.
//! The AST contains no symbols, types, resolved calls or backend information;
//! those are added by later pipeline crates.

use yom_source::SourceSpan;

/// An identifier together with its source span.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ident {
    /// The identifier spelling.
    pub name: String,
    /// The identifier's source span.
    pub span: SourceSpan,
}

impl Ident {
    /// Creates an identifier.
    pub fn new(name: impl Into<String>, span: SourceSpan) -> Self {
        Self {
            name: name.into(),
            span,
        }
    }
}

/// A type annotation (named type, fixed-size array `[T; N]`, or a
/// compiler-known type application such as `Option[T]`/`Result[T, E]`,
/// P3.08/P3.09).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TypeExpr {
    /// Optional imported module qualifier (`arithmetic` in `arithmetic.Point`).
    pub qualifier: Option<Ident>,
    /// The type name (`[]` for array annotations).
    pub name: Ident,
    /// Fixed-size array element/length details.
    pub array: Option<ArrayTypeExpr>,
    /// Type arguments of a bracket application (`Option[int]`,
    /// `Result[int, string]`) when the annotation is written with
    /// square brackets; `None` for an ordinary named or array type.
    /// An empty list means the brackets were written but contain no
    /// arguments (`Option[]`), which the checker rejects.
    pub type_args: Option<Vec<TypeExpr>>,
    /// The full annotation span.
    pub span: SourceSpan,
}

/// Fixed-size array type details for `[T; N]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArrayTypeExpr {
    /// Element type.
    pub element: Box<TypeExpr>,
    /// Constant length.
    pub length: usize,
}

impl TypeExpr {
    /// Replaces `Self` with the implementation target, preserving the
    /// original `Self` span on the substituted root.
    pub fn expand_self(&mut self, target: &TypeExpr) {
        if let Some(array) = &mut self.array {
            array.element.expand_self(target);
        } else if self.name.name == "Self" && self.type_args.is_none() {
            let span = self.span;
            *self = target.clone();
            self.span = span;
        } else if let Some(args) = &mut self.type_args {
            for arg in args {
                arg.expand_self(target);
            }
        }
    }

    /// Creates a named type annotation from an identifier.
    pub fn new(name: Ident) -> Self {
        let span = name.span;
        Self {
            qualifier: None,
            name,
            array: None,
            type_args: None,
            span,
        }
    }

    /// Creates a fixed-size array type annotation.
    pub fn array(name: Ident, element: TypeExpr, length: usize, span: SourceSpan) -> Self {
        Self {
            qualifier: None,
            name,
            array: Some(ArrayTypeExpr {
                element: Box::new(element),
                length,
            }),
            type_args: None,
            span,
        }
    }

    /// Creates a bracket type application such as `Option[T]` or
    /// `Result[T, E]` (P3.08/P3.09, ADR-016). Only the compiler-known
    /// `Option`/`Result` constructors accept arguments; the checker
    /// diagnoses every other application.
    pub fn application(name: Ident, args: Vec<TypeExpr>, span: SourceSpan) -> Self {
        Self {
            qualifier: None,
            name,
            array: None,
            type_args: Some(args),
            span,
        }
    }
}

/// A parsed source module.
#[derive(Clone, Debug, PartialEq)]
pub struct Module {
    /// Import declarations in source order.
    pub imports: Vec<Import>,
    /// Struct declarations in source order.
    pub structs: Vec<StructDecl>,
    /// Enum declarations in source order.
    pub enums: Vec<EnumDecl>,
    /// Trait declarations in source order (ADR-032).
    pub traits: Vec<TraitDecl>,
    /// Trait implementations in source order (ADR-032).
    pub impls: Vec<ImplDecl>,
    /// Function declarations in source order.
    pub functions: Vec<Function>,
    /// Test declarations in source order.
    pub tests: Vec<Test>,
    /// The span covering the whole module.
    pub span: SourceSpan,
}

impl Module {
    /// Returns whether the module has no declarations.
    pub fn is_empty(&self) -> bool {
        self.imports.is_empty()
            && self.structs.is_empty()
            && self.enums.is_empty()
            && self.traits.is_empty()
            && self.impls.is_empty()
            && self.functions.is_empty()
            && self.tests.is_empty()
    }
}

/// A nominal struct declaration (or, with `is_resource`, a `resource`
/// declaration: the same syntax with a mandatory destruction hook,
/// P3.11/ADR-021).
#[derive(Clone, Debug, PartialEq)]
pub struct StructDecl {
    /// Type parameters in declaration order (empty for resources).
    pub type_params: Vec<Ident>,
    /// Trait bounds parallel to `type_params` (`[T: Shape + Named]`).
    pub type_param_bounds: Vec<Vec<TypeExpr>>,
    /// Whether the struct is marked `pub`.
    pub is_pub: bool,
    /// Whether this is a `resource` declaration rather than an ordinary
    /// `struct` declaration.
    pub is_resource: bool,
    /// The struct name.
    pub name: Ident,
    /// Fields in declaration order.
    pub fields: Vec<Field>,
    /// Structure invariants in source order.
    pub invariants: Vec<InvariantClause>,
    /// Methods in declaration order.
    pub methods: Vec<Function>,
    /// The full declaration span.
    pub span: SourceSpan,
}

/// A nominal enum declaration (P3.06, ADR-012).
#[derive(Clone, Debug, PartialEq)]
pub struct EnumDecl {
    /// Type parameters in declaration order.
    pub type_params: Vec<Ident>,
    /// Trait bounds parallel to `type_params`.
    pub type_param_bounds: Vec<Vec<TypeExpr>>,
    /// Whether the enum is marked `pub`.
    pub is_pub: bool,
    /// The enum name.
    pub name: Ident,
    /// Variants in declaration order.
    pub variants: Vec<EnumVariant>,
    /// The full declaration span.
    pub span: SourceSpan,
}

/// One enum variant: a name, positional payload types in declaration order
/// (empty for a unit variant), and an optional explicit discriminant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnumVariant {
    /// Variant name.
    pub name: Ident,
    /// Positional payload types in declaration order (no field names).
    pub payload: Vec<TypeExpr>,
    /// Explicit discriminant literal as written (the raw `u128` token value,
    /// so an out-of-`u32` literal survives parsing for the checker to
    /// diagnose); `None` means the implicit previous-plus-one rule.
    pub discriminant: Option<u128>,
    /// Span of the explicit discriminant token, when present.
    pub discriminant_span: Option<SourceSpan>,
    /// The full variant span.
    pub span: SourceSpan,
}

/// One trait declaration (ADR-032). A trait names methods that implementing
/// types must define; it contains signatures only, never bodies.
#[derive(Clone, Debug, PartialEq)]
pub struct TraitDecl {
    /// Trait type parameters in declaration order.
    pub type_params: Vec<Ident>,
    /// Trait parameter bounds in declaration order.
    pub type_param_bounds: Vec<Vec<TypeExpr>>,
    /// Whether the trait is marked `pub`.
    pub is_pub: bool,
    /// The trait name.
    pub name: Ident,
    /// Supertraits named after `extends`, in written order.
    pub supertraits: Vec<TypeExpr>,
    /// Method signatures in declaration order.
    pub methods: Vec<TraitMethod>,
    /// The full declaration span.
    pub span: SourceSpan,
}

/// A method signature inside a trait declaration.
#[derive(Clone, Debug, PartialEq)]
pub struct TraitMethod {
    /// Method name.
    pub name: Ident,
    /// Require receiver (`self` or `mut self`); invalid declarations are
    /// reported by the type checker.
    pub receiver: Option<Receiver>,
    /// Parameters after the receiver.
    pub params: Vec<Param>,
    /// Declared return type; `None` means `void`.
    pub return_type: Option<TypeExpr>,
    /// Contract clauses in source order.
    pub contracts: Vec<ContractClause>,
    /// The full signature span.
    pub span: SourceSpan,
}

/// A trait implementation block (`impl Trait for Type:`) (ADR-032).
#[derive(Clone, Debug, PartialEq)]
pub struct ImplDecl {
    /// Type parameters in declaration order (generic implementations).
    pub type_params: Vec<Ident>,
    /// Type parameter bounds parallel to `type_params`.
    pub type_param_bounds: Vec<Vec<TypeExpr>>,
    /// The implemented trait, optionally with type arguments.
    pub trait_ref: TypeExpr,
    /// The implementing type.
    pub target: TypeExpr,
    /// Trait method implementations in declaration order.
    pub methods: Vec<Function>,
    /// The full declaration span.
    pub span: SourceSpan,
}

impl Module {
    /// View generic implementation methods as templates with an explicit
    /// receiver. Keep the resolved receiver span and its ownership mode.
    pub fn generic_impl_methods(&self) -> Vec<Function> {
        let mut templates = Vec::new();
        for decl in self.impls.iter().filter(|d| !d.type_params.is_empty()) {
            for method in &decl.methods {
                let Some(receiver) = method.receiver else {
                    continue;
                };
                let mut f = method.clone();
                f.name = Ident::new(
                    format!("{}.{}", decl.target.name.name, method.name.name),
                    method.name.span,
                );
                f.type_params.clone_from(&decl.type_params);
                f.type_param_bounds.clone_from(&decl.type_param_bounds);
                for bounds in &mut f.type_param_bounds {
                    for bound in bounds {
                        bound.expand_self(&decl.target);
                    }
                }
                for param in &mut f.params {
                    param.ty.expand_self(&decl.target);
                }
                if let Some(ty) = &mut f.return_type {
                    ty.expand_self(&decl.target);
                }
                f.params.insert(
                    0,
                    Param {
                        name: Ident::new("self", receiver.span),
                        mode: match receiver.mode {
                            ReceiverMode::Mut => ParamMode::MutReceiver,
                            ReceiverMode::Value => ParamMode::Read,
                        },
                        ty: decl.target.clone(),
                        span: receiver.span,
                    },
                );
                templates.push(f);
            }
        }
        templates
    }
}

/// A struct field declaration.
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    /// Field name.
    pub name: Ident,
    /// Field type.
    pub ty: TypeExpr,
    /// Optional default expression evaluated per construction.
    pub default: Option<Expr>,
    /// The full field span.
    pub span: SourceSpan,
}

/// An invariant clause (`invariant expr`) on a struct or loop.
#[derive(Clone, Debug, PartialEq)]
pub struct InvariantClause {
    /// The invariant predicate expression.
    pub expr: Expr,
    /// The span from the `invariant` keyword through the expression end.
    pub span: SourceSpan,
}

/// A method receiver mode (`self` or `mut self`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ReceiverMode {
    /// Read-only receiver (`self`).
    Value,
    /// Mutable exclusive receiver (`mut self`).
    Mut,
}

/// A method receiver declaration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Receiver {
    /// Receiver mode.
    pub mode: ReceiverMode,
    /// Receiver source span.
    pub span: SourceSpan,
}

/// An `import path.to.module` declaration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Import {
    /// Dotted path segments, each an identifier.
    pub path: Vec<Ident>,
    /// The span from `import` through the last path segment.
    pub span: SourceSpan,
}

/// A function contract clause kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ContractKind {
    /// `requires` precondition clause.
    Requires,
    /// `ensures` postcondition clause.
    Ensures,
}

/// An outcome selector on an `ensures` clause (`ensures Result.Ok: expr`
/// or `ensures Result.Err: expr`, P3.32, ADR-025): the predicate runs
/// only when the function's actual `Result` return carries this tag.
/// The selector is contextual syntax, not a value lookup, so the tag
/// spelling is preserved verbatim here (including an unknown tag, which
/// the checker later rejects with `E2027` after the parser's syntax
/// checks); no payload is bound, moved or extracted by a selector.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResultSelector {
    /// The tag identifier after `Result.` (`Ok`, `Err`, or an unknown
    /// name reported by the checker).
    pub tag: Ident,
    /// The span from `Result` through the tag, excluding the colon.
    pub span: SourceSpan,
}

/// A contract clause (`requires expr` or `ensures expr`).
#[derive(Clone, Debug, PartialEq)]
pub struct ContractClause {
    /// Whether this is a precondition or postcondition.
    pub kind: ContractKind,
    /// The optional `Result.<tag>:` outcome selector guarding an
    /// `ensures` predicate (P3.32, ADR-025); `None` for an unconditional
    /// clause and for every `requires` clause.
    pub selector: Option<ResultSelector>,
    /// The predicate expression.
    pub expr: Expr,
    /// The span from the clause keyword through the end of the expression,
    /// excluding the terminating newline.
    pub span: SourceSpan,
}

/// A function declaration and its body.
#[derive(Clone, Debug, PartialEq)]
pub struct Function {
    /// Type parameters in declaration order (empty for methods).
    pub type_params: Vec<Ident>,
    /// Trait bounds parallel to `type_params`.
    pub type_param_bounds: Vec<Vec<TypeExpr>>,
    /// Whether the function is marked `pub`.
    pub is_pub: bool,
    /// The function name.
    pub name: Ident,
    /// Parameters in source order.
    pub params: Vec<Param>,
    /// The declared return type; `None` means `void`.
    pub return_type: Option<TypeExpr>,
    /// Method receiver (`None` for module-level functions).
    pub receiver: Option<Receiver>,
    /// Contract clauses in source order (requires before ensures).
    pub contracts: Vec<ContractClause>,
    /// The function body block.
    pub body: Block,
    /// The span from `pub`/`fn` through the closing block.
    pub span: SourceSpan,
}

/// Ownership mode of a function parameter (P3.01, ADR-005 INV-BORROW-1 /
/// INV-MOVE-2): `x: T` reads, `mut x: T` exclusively borrows for mutation,
/// `take x: T` owns the transferred value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum ParamMode {
    /// Ordinary read-only parameter (`x: T`), passed as `f(x)`.
    #[default]
    Read,
    /// Exclusive mutable borrow (`mut x: T`), called as `f(mut x)`.
    Mut,
    /// Owning consuming parameter (`take x: T`), called as `f(move x)`.
    Take,
    /// Mutable method receiver (`mut self`), internal to HIR/MIR mode
    /// metadata (P3.01 review B1/B4, ADR-009): distinct from an ordinary
    /// `mut` parameter because the receiver binding may change contents
    /// but may never be replaced, and may not be forwarded as an explicit
    /// `mut` argument. Never produced by the parser for a declaration.
    MutReceiver,
}

impl ParamMode {
    /// Returns the source modifier spelling (`""` for an ordinary parameter).
    pub const fn modifier(self) -> &'static str {
        match self {
            Self::Read => "",
            Self::Mut | Self::MutReceiver => "mut ",
            Self::Take => "take ",
        }
    }

    /// Returns whether this mode receives a copy-in/copy-out exclusive
    /// slot at call boundaries (ordinary `mut` and mutable receivers).
    pub const fn is_exclusive(self) -> bool {
        matches!(self, Self::Mut | Self::MutReceiver)
    }
}

/// A function parameter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Param {
    /// Parameter name.
    pub name: Ident,
    /// Ownership mode declared for the parameter.
    pub mode: ParamMode,
    /// Parameter type annotation.
    pub ty: TypeExpr,
    /// The span from the mode modifier (when present) or parameter name
    /// through the type annotation.
    pub span: SourceSpan,
}

/// A `test "name":` declaration and its body.
#[derive(Clone, Debug, PartialEq)]
pub struct Test {
    /// The decoded test name.
    pub name: String,
    /// The span of the string literal naming the test.
    pub name_span: SourceSpan,
    /// The test body block.
    pub body: Block,
    /// The span from `test` through the closing block.
    pub span: SourceSpan,
}

/// A sequence of statements making up a block.
#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    /// Statements in source order.
    pub statements: Vec<Stmt>,
    /// The span from the opening newline/indent through the closing dedent.
    pub span: SourceSpan,
}

/// The iterable source of a `for` statement.
#[derive(Clone, Debug, PartialEq)]
pub enum ForSource {
    /// An exclusive-next integer range `start..end` (ADR-041).
    Range {
        /// The inclusive start expression, evaluated once.
        start: Expr,
        /// The exclusive end expression, evaluated once.
        end: Expr,
    },
    /// An array, collection or owned iterator expression (ADR-041).
    Value(Expr),
}

/// A statement with its full source span.
#[derive(Clone, Debug, PartialEq)]
pub struct Stmt {
    /// The statement kind and operands.
    pub kind: StmtKind,
    /// The full statement span.
    pub span: SourceSpan,
}

/// The statement forms of the foundation grammar.
#[derive(Clone, Debug, PartialEq)]
pub enum StmtKind {
    /// `let name [: type] = value` or uninitialized `var name: type`.
    Let {
        /// Whether the binding is mutable (`var`) or immutable (`let`).
        mutable: bool,
        /// The binding name.
        name: Ident,
        /// Optional type annotation.
        ty: Option<TypeExpr>,
        /// Initializer expression (`None` for uninitialized `var`).
        value: Option<Expr>,
    },
    /// Assignment to a name, field, or index lvalue.
    Assign {
        /// Assignment target expression.
        target: Expr,
        /// Assignment operator.
        op: AssignOp,
        /// The right-hand expression.
        value: Expr,
    },
    /// An expression evaluated for its value or side effects.
    Expr(Expr),
    /// `return` with an optional value.
    Return {
        /// The returned expression, if present.
        value: Option<Expr>,
    },
    /// `assert condition`.
    Assert {
        /// The asserted boolean expression.
        condition: Expr,
    },
    /// `if condition: block [else: block]`.
    If {
        /// The branch condition.
        condition: Expr,
        /// The `if` body.
        then_block: Block,
        /// The optional `else` body.
        else_block: Option<Block>,
    },
    /// `while condition: invariant* body`.
    While {
        /// The loop condition.
        condition: Expr,
        /// Loop invariants at the start of the loop body.
        invariants: Vec<InvariantClause>,
        /// The loop body.
        body: Block,
    },
    /// `for [mut] name in [move] source: invariant* body` (ADR-041).
    For {
        /// The loop element binding name.
        name: Ident,
        /// Whether the binding is `mut` (mutable/exclusive access).
        binding_mutable: bool,
        /// Whether the source is prefixed by `move` (consuming iteration).
        move_source: bool,
        /// The evaluated-once iterable source.
        source: ForSource,
        /// Loop invariants at the start of the loop body.
        invariants: Vec<InvariantClause>,
        /// The loop body block.
        body: Block,
    },
    /// `with name = initializer:` followed by an indented suite
    /// (P3.12, ADR-023): the initializer evaluates once in the
    /// enclosing scope into a mutable binding that lives only in the
    /// suite block and cannot be moved or replaced there.
    With {
        /// The scoped binding name.
        name: Ident,
        /// The initializer expression, evaluated in the enclosing scope.
        value: Expr,
        /// The suite block introducing the binding.
        body: Block,
    },
    /// `match scrutinee:` with one `case Enum.Variant(bindings):` arm per
    /// variant (P3.07, ADR-013). Exhaustiveness and ownership are checked
    /// in later passes; the AST preserves them in source order.
    Match {
        /// The value evaluated once and destructured by the arms.
        scrutinee: Expr,
        /// Arms in source order (any order is allowed semantically).
        arms: Vec<MatchArm>,
    },
    /// `break`.
    Break,
    /// `continue`.
    Continue,
}

/// One `case Enum.Variant(bindings): suite` arm of a `match` statement
/// (P3.07, ADR-013).
#[derive(Clone, Debug, PartialEq)]
pub struct MatchArm {
    /// Optional imported module qualifier (`arithmetic` in `arithmetic.Color.Red`).
    pub module: Option<Ident>,
    /// The enum qualifier as written (`Enum` in `Enum.Variant`).
    pub enum_name: Ident,
    /// The variant name as written.
    pub variant: Ident,
    /// Positional binding names in payload order (empty when the arm
    /// writes no parentheses or empty parentheses). `_` is an ordinary
    /// identifier here, with no special meaning.
    pub bindings: Vec<Ident>,
    /// The arm body block.
    pub body: Block,
    /// The span from the enum qualifier through the closing `)` of the
    /// bindings (or the variant name when no parentheses are written).
    pub pattern_span: SourceSpan,
    /// The full arm span from `case` through the body block.
    pub span: SourceSpan,
}

/// An assignment operator.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AssignOp {
    /// `=`
    Assign,
    /// `+=`
    AddAssign,
    /// `-=`
    SubAssign,
}

/// An expression with its source span.
#[derive(Clone, Debug, PartialEq)]
pub struct Expr {
    /// The expression kind and operands.
    pub kind: ExprKind,
    /// The expression span.
    pub span: SourceSpan,
}

impl Expr {
    /// Creates an expression node.
    pub fn new(kind: ExprKind, span: SourceSpan) -> Self {
        Self { kind, span }
    }
}

/// Expression forms of the foundation grammar.
#[derive(Clone, Debug, PartialEq)]
pub enum ExprKind {
    /// An integer literal. The value is untyped until type checking.
    IntLit(u128),
    /// A floating-point literal.
    FloatLit(f64),
    /// A boolean literal.
    BoolLit(bool),
    /// A decoded string literal.
    StringLit(String),
    /// A name reference.
    Name(Ident),
    /// A prefix unary operation.
    Unary {
        /// The operator.
        op: UnaryOp,
        /// The operand expression.
        operand: Box<Expr>,
    },
    /// A binary operation.
    Binary {
        /// The operator.
        op: BinaryOp,
        /// Left operand.
        left: Box<Expr>,
        /// Right operand.
        right: Box<Expr>,
    },
    /// A call expression `callee(args...)`.
    Call {
        /// Explicit type arguments on a named call, in source order.
        type_args: Option<Box<[TypeExpr]>>,
        /// The callee expression.
        callee: Box<Expr>,
        /// Arguments in source order.
        args: Vec<Expr>,
    },
    /// Member access `object.field`.
    Member {
        /// The object expression.
        object: Box<Expr>,
        /// The member name.
        field: Ident,
    },
    /// Index expression `object[index]`.
    Index {
        /// The indexed expression.
        object: Box<Expr>,
        /// The index expression.
        index: Box<Expr>,
    },
    /// Struct literal `Name { field: value, ... }`.
    StructLit {
        /// Optional imported module qualifier.
        qualifier: Option<Ident>,
        /// The struct type name.
        type_name: Ident,
        /// Named field initializers in source order.
        fields: Vec<FieldInit>,
    },
    /// Fixed-size array literal `[a, b, c]`.
    ArrayLit(Vec<Expr>),
    /// Repeat array literal `[value; count]`.
    ArrayRepeat {
        /// Repeated value expression.
        value: Box<Expr>,
        /// Constant element count.
        count: usize,
    },
    /// Old-value capture `old(expr)` (valid only in `ensures`).
    Old(Box<Expr>),
    /// Explicit mutable argument `mut x` in a call argument list (P3.01).
    /// Only valid directly as an argument to a `mut` parameter; P3.01
    /// requires the operand to be a plain named binding.
    MutArg(Box<Expr>),
    /// Explicit owning argument `move x` in a call argument list (P3.01).
    /// Only valid directly as an argument to a `take` parameter; P3.01
    /// requires the operand to be a plain named binding and invalidates
    /// that binding (including Copy bindings) exactly once.
    MoveArg(Box<Expr>),
    /// Postfix Result propagation `operand?` (P3.10, ADR-018): yields
    /// the success payload, or returns the error through the enclosing
    /// function's ordinary return path. The node joins the postfix
    /// chain, so `operand??` and `operand?.field` nest naturally.
    Propagate(Box<Expr>),
}

/// A named field initializer in a struct literal.
#[derive(Clone, Debug, PartialEq)]
pub struct FieldInit {
    /// Field name.
    pub name: Ident,
    /// Initializer expression.
    pub value: Expr,
    /// The field initializer span.
    pub span: SourceSpan,
}

/// A prefix unary operator.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UnaryOp {
    /// `not`
    Not,
    /// `-`
    Neg,
}

/// A binary operator in precedence order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BinaryOp {
    /// `+`
    Add,
    /// `-`
    Sub,
    /// `*`
    Mul,
    /// `/`
    Div,
    /// `%`
    Rem,
    /// `==`
    Eq,
    /// `!=`
    Ne,
    /// `<`
    Lt,
    /// `<=`
    Le,
    /// `>`
    Gt,
    /// `>=`
    Ge,
    /// `and`
    And,
    /// `or`
    Or,
}

impl BinaryOp {
    /// Returns whether this is an equality comparison operator.
    pub const fn is_equality(self) -> bool {
        matches!(self, Self::Eq | Self::Ne)
    }

    /// Returns whether this is an ordering comparison operator.
    pub const fn is_ordering(self) -> bool {
        matches!(self, Self::Lt | Self::Le | Self::Gt | Self::Ge)
    }

    /// Returns whether this operator is any comparison (`==`, `!=`, `<`,
    /// `<=`, `>`, `>=`).
    pub const fn is_comparison(self) -> bool {
        self.is_equality() || self.is_ordering()
    }
}

#[cfg(test)]
mod tests {
    use yom_source::{SourceId, SourceSpan};

    use super::{
        AssignOp, BinaryOp, Block, Expr, ExprKind, Function, Ident, Import, Module, Param, Stmt,
        StmtKind, Test, TypeExpr, UnaryOp,
    };

    fn span(start: usize, end: usize) -> SourceSpan {
        SourceSpan::from_bounds(SourceId::from_index(0), start, end).expect("valid span")
    }

    fn ident(name: &str, start: usize, end: usize) -> Ident {
        Ident::new(name, span(start, end))
    }

    #[test]
    fn constructs_all_foundation_nodes_with_spans() {
        let name = ident("add", 3, 6);
        let param = Param {
            name: ident("a", 7, 8),
            mode: super::ParamMode::Read,
            ty: TypeExpr::new(ident("int", 10, 13)),
            span: span(7, 13),
        };
        let ret = TypeExpr::new(ident("int", 19, 22));
        let init = Expr::new(ExprKind::IntLit(2), span(40, 41));
        let call = Expr::new(
            ExprKind::Call {
                type_args: None,
                callee: Box::new(Expr::new(
                    ExprKind::Name(ident("puts", 30, 34)),
                    span(30, 34),
                )),
                args: vec![Expr::new(
                    ExprKind::StringLit("hi".to_owned()),
                    span(35, 39),
                )],
            },
            span(30, 40),
        );
        let expr_stmt = Stmt {
            kind: StmtKind::Expr(call),
            span: span(30, 40),
        };
        let let_stmt = Stmt {
            kind: StmtKind::Let {
                mutable: false,
                name: ident("x", 8, 9),
                ty: Some(TypeExpr::new(ident("i8", 11, 13))),
                value: Some(Expr::new(
                    ExprKind::Unary {
                        op: UnaryOp::Neg,
                        operand: Box::new(init),
                    },
                    span(39, 41),
                )),
            },
            span: span(4, 41),
        };
        let assign_stmt = Stmt {
            kind: StmtKind::Assign {
                target: Expr::new(ExprKind::Name(ident("x", 4, 5)), span(4, 5)),
                op: AssignOp::AddAssign,
                value: Expr::new(
                    ExprKind::Binary {
                        op: BinaryOp::Add,
                        left: Box::new(Expr::new(ExprKind::Name(ident("x", 10, 11)), span(10, 11))),
                        right: Box::new(Expr::new(ExprKind::IntLit(1), span(14, 15))),
                    },
                    span(10, 15),
                ),
            },
            span: span(4, 15),
        };
        let control_stmt = Stmt {
            kind: StmtKind::If {
                condition: Expr::new(ExprKind::BoolLit(true), span(7, 11)),
                then_block: Block {
                    statements: vec![Stmt {
                        kind: StmtKind::Return { value: None },
                        span: span(20, 26),
                    }],
                    span: span(12, 27),
                },
                else_block: Some(Block {
                    statements: vec![Stmt {
                        kind: StmtKind::Continue,
                        span: span(38, 46),
                    }],
                    span: span(34, 47),
                }),
            },
            span: span(4, 47),
        };
        let body = Block {
            statements: vec![let_stmt, assign_stmt, expr_stmt, control_stmt],
            span: span(26, 48),
        };
        let function = Function {
            type_params: Vec::new(),
            type_param_bounds: Vec::new(),
            is_pub: true,
            name,
            params: vec![param],
            return_type: Some(ret),
            receiver: None,
            contracts: vec![super::ContractClause {
                kind: super::ContractKind::Requires,
                selector: None,
                expr: Expr::new(ExprKind::BoolLit(true), span(24, 24)),
                span: span(24, 24),
            }],
            body,
            span: span(0, 48),
        };
        let test = Test {
            name: "addition".to_owned(),
            name_span: span(59, 69),
            body: Block {
                statements: Vec::new(),
                span: span(71, 80),
            },
            span: span(53, 80),
        };
        let import = Import {
            path: vec![ident("std", 7, 10), ident("io", 11, 13)],
            span: span(0, 13),
        };
        let module = Module {
            imports: vec![import],
            structs: Vec::new(),
            enums: Vec::new(),
            traits: Vec::new(),
            impls: Vec::new(),
            functions: vec![function],
            tests: vec![test],
            span: span(0, 80),
        };

        assert!(!module.is_empty());
        assert_eq!(module.functions[0].name.name, "add");
        assert_eq!(module.functions[0].params[0].ty.name.name, "int");
        assert_eq!(module.functions[0].body.statements.len(), 4);
        assert_eq!(module.functions[0].contracts.len(), 1);
        assert_eq!(
            module.functions[0].contracts[0].kind,
            super::ContractKind::Requires
        );
        assert_eq!(module.tests[0].name, "addition");
        assert_eq!(module.imports[0].path.len(), 2);
        assert_eq!(module.span, span(0, 80));
    }

    #[test]
    fn binary_operator_categories_are_consistent() {
        assert!(BinaryOp::Eq.is_equality());
        assert!(BinaryOp::Ne.is_equality());
        assert!(BinaryOp::Lt.is_ordering());
        assert!(BinaryOp::Ge.is_comparison());
        assert!(BinaryOp::Eq.is_comparison());
        assert!(!BinaryOp::Add.is_comparison());
        assert!(!BinaryOp::And.is_comparison());
    }

    #[test]
    fn empty_module_reports_empty() {
        let module = Module {
            imports: Vec::new(),
            structs: Vec::new(),
            enums: Vec::new(),
            traits: Vec::new(),
            impls: Vec::new(),
            functions: Vec::new(),
            tests: Vec::new(),
            span: span(0, 0),
        };
        assert!(module.is_empty());
    }
}
