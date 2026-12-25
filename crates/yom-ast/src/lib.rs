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

/// A type annotation. The foundation grammar allows only a single identifier.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TypeExpr {
    /// The type name.
    pub name: Ident,
    /// The full annotation span.
    pub span: SourceSpan,
}

impl TypeExpr {
    /// Creates a type annotation from an identifier.
    pub fn new(name: Ident) -> Self {
        let span = name.span;
        Self { name, span }
    }
}

/// A parsed source module.
#[derive(Clone, Debug, PartialEq)]
pub struct Module {
    /// Import declarations in source order.
    pub imports: Vec<Import>,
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
        self.imports.is_empty() && self.functions.is_empty() && self.tests.is_empty()
    }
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

/// A contract clause (`requires expr` or `ensures expr`).
#[derive(Clone, Debug, PartialEq)]
pub struct ContractClause {
    /// Whether this is a precondition or postcondition.
    pub kind: ContractKind,
    /// The predicate expression.
    pub expr: Expr,
    /// The span from the clause keyword through the end of the expression,
    /// excluding the terminating newline.
    pub span: SourceSpan,
}

/// A function declaration and its body.
#[derive(Clone, Debug, PartialEq)]
pub struct Function {
    /// Whether the function is marked `pub`.
    pub is_pub: bool,
    /// The function name.
    pub name: Ident,
    /// Parameters in source order.
    pub params: Vec<Param>,
    /// The declared return type; `None` means `void`.
    pub return_type: Option<TypeExpr>,
    /// Contract clauses in source order (requires before ensures).
    pub contracts: Vec<ContractClause>,
    /// The function body block.
    pub body: Block,
    /// The span from `pub`/`fn` through the closing block.
    pub span: SourceSpan,
}

/// A function parameter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Param {
    /// Parameter name.
    pub name: Ident,
    /// Parameter type annotation.
    pub ty: TypeExpr,
    /// The span from the parameter name through the type annotation.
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
    /// `let name [: type] = value` or `var name [: type] = value`.
    Let {
        /// Whether the binding is mutable (`var`) or immutable (`let`).
        mutable: bool,
        /// The binding name.
        name: Ident,
        /// Optional type annotation.
        ty: Option<TypeExpr>,
        /// The initializer expression.
        value: Expr,
    },
    /// `name = value`, `name += value` or `name -= value`.
    Assign {
        /// The assigned identifier.
        target: Ident,
        /// The assignment operator.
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
    /// `while condition: block`.
    While {
        /// The loop condition.
        condition: Expr,
        /// The loop body.
        body: Block,
    },
    /// `break`.
    Break,
    /// `continue`.
    Continue,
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
            ty: TypeExpr::new(ident("int", 10, 13)),
            span: span(7, 13),
        };
        let ret = TypeExpr::new(ident("int", 19, 22));
        let init = Expr::new(ExprKind::IntLit(2), span(40, 41));
        let call = Expr::new(
            ExprKind::Call {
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
                value: Expr::new(
                    ExprKind::Unary {
                        op: UnaryOp::Neg,
                        operand: Box::new(init),
                    },
                    span(39, 41),
                ),
            },
            span: span(4, 41),
        };
        let assign_stmt = Stmt {
            kind: StmtKind::Assign {
                target: ident("x", 4, 5),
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
            is_pub: true,
            name,
            params: vec![param],
            return_type: Some(ret),
            contracts: vec![super::ContractClause {
                kind: super::ContractKind::Requires,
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
            functions: Vec::new(),
            tests: Vec::new(),
            span: span(0, 0),
        };
        assert!(module.is_empty());
    }
}
