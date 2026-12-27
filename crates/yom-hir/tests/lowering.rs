//! Typed HIR lowering tests: types, symbols, spans and literals.

use std::fs;
use std::path::PathBuf;

use yom_hir::{
    BinaryOp, CallTarget, ConstValue, HirExprKind, HirModule, HirStmtKind, lower_module,
};
use yom_lexer::lex;
use yom_parser::parse;
use yom_resolve::{Resolution, resolve_module};
use yom_source::{SourceFile, SourceId};
use yom_types::{Primitive, Type, check_module};

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("fixtures")
        .join("phase-1")
}

struct Lowered {
    source: String,
    resolution: Resolution,
    hir: HirModule,
}

fn lower(source: &str) -> Lowered {
    let file = SourceFile::new(SourceId::from_index(0), "test.yom", source);
    let lexed = lex(&file);
    assert!(lexed.diagnostics.is_empty(), "{:?}", lexed.diagnostics);
    let parsed = parse(&lexed.tokens);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let resolved = resolve_module(&parsed.module);
    // Shadow warnings (`W2001`, P3.25) do not block lowering.
    assert!(!resolved.has_errors(), "{:?}", resolved.diagnostics);
    let checked = check_module(&parsed.module, &resolved.resolution);
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    let hir = lower_module(&parsed.module, &resolved.resolution, &checked.info)
        .expect("valid module lowers");
    Lowered {
        source: source.to_owned(),
        resolution: resolved.resolution,
        hir,
    }
}

fn lower_fixture(name: &str) -> Lowered {
    let path = fixtures_dir().join("valid").join(name);
    let source = fs::read_to_string(&path).expect("fixture readable");
    lower(&source)
}

#[test]
fn all_valid_phase1_fixtures_lower_to_typed_hir() {
    let expected = [
        ("arith_control.yom", 1, 0),
        ("factorial.yom", 2, 0),
        ("hello.yom", 2, 1),
        ("print_builtins.yom", 1, 0),
        ("tests.yom", 1, 4),
    ];
    for (name, functions, tests) in expected {
        let lowered = lower_fixture(name);
        assert_eq!(lowered.hir.functions.len(), functions, "{name}");
        assert_eq!(lowered.hir.tests.len(), tests, "{name}");
        assert!(lowered.hir.span.end() <= lowered.source.len());
    }
}

#[test]
fn factorial_hir_preserves_symbols_types_and_spans() {
    let lowered = lower_fixture("factorial.yom");
    let factorial = lowered
        .hir
        .functions
        .iter()
        .find(|function| function.name == "factorial")
        .expect("factorial");
    assert_eq!(factorial.return_type, Type::int());
    assert_eq!(factorial.params.len(), 1);
    let param = &factorial.params[0];
    assert_eq!(param.name, "n");
    assert_eq!(param.ty, Type::int());

    // if n <= 1: return 1 ; return n * factorial(n - 1)
    assert_eq!(factorial.body.statements.len(), 2);
    let HirStmtKind::If { condition, .. } = &factorial.body.statements[0].kind else {
        panic!("expected if");
    };
    assert_eq!(condition.ty, Type::bool());
    assert!(matches!(
        &condition.kind,
        HirExprKind::Binary {
            op: BinaryOp::Le,
            ..
        }
    ));

    let HirStmtKind::Return { value: Some(value) } = &factorial.body.statements[1].kind else {
        panic!("expected return");
    };
    assert_eq!(value.ty, Type::int());
    let HirExprKind::Binary { op, left, right } = &value.kind else {
        panic!("expected multiplication");
    };
    assert_eq!(*op, BinaryOp::Mul);
    assert!(matches!(&left.kind, HirExprKind::Local(symbol) if *symbol == param.symbol));
    let HirExprKind::Call { target, args } = &right.kind else {
        panic!("expected recursive call");
    };
    assert_eq!(*target, CallTarget::Function(factorial.symbol));
    assert_eq!(args.len(), 1);
    assert_eq!(args[0].ty, Type::int());
    assert!(matches!(
        &args[0].kind,
        HirExprKind::Binary {
            op: BinaryOp::Sub,
            ..
        }
    ));
    // The recursive call span covers the original call text.
    let call_text = &lowered.source[right.span.start()..right.span.end()];
    assert_eq!(call_text, "factorial(n - 1)");
    let value_text = &lowered.source[value.span.start()..value.span.end()];
    assert_eq!(value_text, "n * factorial(n - 1)");
}

#[test]
fn print_calls_have_builtin_target_void_type_and_preserved_args() {
    let lowered = lower_fixture("hello.yom");
    let main = lowered
        .hir
        .functions
        .iter()
        .find(|function| function.name == "main")
        .expect("main");
    assert_eq!(main.return_type, Type::void());
    let HirStmtKind::While { body, .. } = &main.body.statements[2].kind else {
        panic!("expected while");
    };
    let HirStmtKind::Expr(expr) = &body.statements[0].kind else {
        panic!("expected print call");
    };
    assert_eq!(expr.ty, Type::void());
    let HirExprKind::Call { target, args } = &expr.kind else {
        panic!("expected call");
    };
    assert_eq!(*target, CallTarget::Print);
    assert_eq!(args.len(), 1);
    assert_eq!(args[0].ty, Type::primitive(Primitive::String));
    let HirExprKind::Local(symbol) = &args[0].kind else {
        panic!("expected local name argument");
    };
    assert_eq!(
        lowered
            .resolution
            .symbols()
            .get(*symbol)
            .map(|s| s.name.as_str()),
        Some("name")
    );

    // The test declaration is lowered with its body.
    assert_eq!(lowered.hir.tests.len(), 1);
    assert_eq!(lowered.hir.tests[0].name, "addition");
    assert_eq!(lowered.hir.tests[0].body.statements.len(), 1);
}

#[test]
fn literals_lower_to_typed_constant_values() {
    let source = concat!(
        "fn main():\n",
        "    let a: i8 = -128\n",
        "    let b: u64 = 18446744073709551615\n",
        "    let c: i64 = -9223372036854775808\n",
        "    let d: f32 = 2.5\n",
        "    let e = 1.5\n",
        "    let f = -7\n",
        "    let g = \"text\"\n",
        "    let h = true\n",
    );
    let lowered = lower(source);
    let statements = &lowered.hir.functions[0].body.statements;
    let expected = [
        ("a", Type::primitive(Primitive::I8), ConstValue::Int(-128)),
        (
            "b",
            Type::primitive(Primitive::U64),
            ConstValue::Uint(u64::MAX),
        ),
        (
            "c",
            Type::primitive(Primitive::I64),
            ConstValue::Int(i64::MIN),
        ),
        (
            "d",
            Type::primitive(Primitive::F32),
            ConstValue::Float32(2.5),
        ),
        (
            "e",
            Type::primitive(Primitive::Float),
            ConstValue::Float64(1.5),
        ),
        ("f", Type::int(), ConstValue::Int(-7)),
        (
            "g",
            Type::primitive(Primitive::String),
            ConstValue::String("text".to_owned()),
        ),
        ("h", Type::bool(), ConstValue::Bool(true)),
    ];
    for (statement, (name, ty, value)) in statements.iter().zip(expected) {
        let HirStmtKind::Let {
            name: found_name,
            ty: found_ty,
            value: found_value,
            ..
        } = &statement.kind
        else {
            panic!("expected let");
        };
        assert_eq!(found_name, name);
        assert_eq!(*found_ty, ty);
        let found_value = found_value.as_ref().expect("initializer present");
        assert_eq!(found_value.ty, ty);
        assert_eq!(found_value.kind, HirExprKind::Literal(value));
    }
}

#[test]
fn bindings_assignments_and_params_carry_resolved_symbols() {
    let source = concat!(
        "fn f(x: int) -> int:\n",
        "    var y = x\n",
        "    y += 1\n",
        "    return y\n",
    );
    let lowered = lower(source);
    let function = &lowered.hir.functions[0];
    let x = function.params[0].symbol;
    let HirStmtKind::Let {
        symbol: y,
        mutable,
        ty,
        value,
        ..
    } = &function.body.statements[0].kind
    else {
        panic!("expected let");
    };
    assert!(*mutable);
    assert_eq!(*ty, Type::int());
    let value = value.as_ref().expect("initializer present");
    assert!(matches!(&value.kind, HirExprKind::Local(symbol) if *symbol == x));
    let HirStmtKind::Assign {
        target,
        target_ty,
        value,
        ..
    } = &function.body.statements[1].kind
    else {
        panic!("expected assignment");
    };
    assert_eq!(*target, yom_hir::HirLValue::Local(*y));
    assert_eq!(*target_ty, Type::int());
    assert!(matches!(
        &value.kind,
        HirExprKind::Literal(ConstValue::Int(1))
    ));
    assert_ne!(x, *y);
    assert_eq!(
        lowered
            .resolution
            .symbols()
            .get(*y)
            .map(|s| s.name.as_str()),
        Some("y")
    );
}

#[test]
fn imports_and_pub_are_preserved_in_hir() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("fixtures")
        .join("grammar")
        .join("valid")
        .join("statement_forms.yom");
    let source = fs::read_to_string(path).expect("fixture readable");
    let lowered = lower(&source);
    assert_eq!(lowered.hir.imports.len(), 1);
    assert_eq!(lowered.hir.imports[0].path, vec!["std", "io"]);
    let add = lowered
        .hir
        .functions
        .iter()
        .find(|function| function.name == "add")
        .expect("add function");
    assert!(add.is_pub);
    assert!(!lowered.hir.functions[1].is_pub);
    assert_eq!(lowered.hir.tests[0].name, "addition");
}

#[test]
fn all_if_else_and_loop_statements_are_lowered_with_spans() {
    let lowered = lower_fixture("arith_control.yom");
    let main = &lowered.hir.functions[0];
    assert_eq!(main.body.statements.len(), 10);
    let HirStmtKind::If {
        then_block,
        else_block,
        ..
    } = &main.body.statements[3].kind
    else {
        panic!("expected if");
    };
    assert_eq!(then_block.statements.len(), 1);
    assert_eq!(else_block.as_ref().map(|b| b.statements.len()), Some(1));
    let HirStmtKind::While { body, .. } = &main.body.statements[6].kind else {
        panic!("expected while");
    };
    // i += 1; if i == 2 { continue }; if i == 5 { break }; sum += i
    assert_eq!(body.statements.len(), 4);
    let HirStmtKind::If {
        then_block: inner, ..
    } = &body.statements[1].kind
    else {
        panic!("expected inner if");
    };
    assert!(matches!(&inner.statements[0].kind, HirStmtKind::Continue));
    let HirStmtKind::If {
        then_block: inner, ..
    } = &body.statements[2].kind
    else {
        panic!("expected inner if");
    };
    assert!(matches!(&inner.statements[0].kind, HirStmtKind::Break));
}

#[test]
fn len_and_to_string_lower_by_resolved_builtin_identity() {
    let lowered = lower(concat!(
        "fn main():\n",
        "    let values: [int; 3] = [1, 2, 3]\n",
        "    let n: int = len(values)\n",
        "    let s: string = to_string(n)\n",
    ));
    let main = &lowered.hir.functions[0];
    let call_of = |index: usize| {
        let HirStmtKind::Let { value, ty, .. } = &main.body.statements[index].kind else {
            panic!("expected let at {index}");
        };
        let value = value.as_ref().expect("initializer");
        (value.clone(), *ty)
    };
    let (len_expr, len_ty) = call_of(1);
    assert_eq!(len_ty, Type::int());
    assert_eq!(len_expr.ty, Type::int());
    let HirExprKind::Call { target, args } = &len_expr.kind else {
        panic!("expected len call");
    };
    assert_eq!(*target, CallTarget::ArrayLen);
    assert_eq!(args.len(), 1);
    assert_eq!(
        args[0].ty,
        Type::Array {
            element: yom_types::ArrayElement::Primitive(Primitive::Int),
            length: 3,
        }
    );
    let (to_string_expr, to_string_ty) = call_of(2);
    assert_eq!(to_string_ty, Type::primitive(Primitive::String));
    assert_eq!(to_string_expr.ty, Type::primitive(Primitive::String));
    let HirExprKind::Call { target, args } = &to_string_expr.kind else {
        panic!("expected to_string call");
    };
    assert_eq!(*target, CallTarget::IntToString);
    assert_eq!(args.len(), 1);
    assert_eq!(args[0].ty, Type::int());

    // A user function named len is a direct function call, not the builtin.
    let lowered = lower(concat!(
        "fn len(n: int) -> int:\n",
        "    return n + 1\n",
        "fn main():\n",
        "    let n: int = len(1)\n",
    ));
    let main = lowered
        .hir
        .functions
        .iter()
        .find(|function| function.name == "main")
        .expect("main");
    let HirStmtKind::Let { value, .. } = &main.body.statements[0].kind else {
        panic!("expected let");
    };
    let value = value.as_ref().expect("initializer");
    let HirExprKind::Call { target, .. } = &value.kind else {
        panic!("expected user len call");
    };
    let CallTarget::Function(symbol) = *target else {
        panic!("expected function target, got {target:?}");
    };
    assert_eq!(
        lowered
            .resolution
            .symbols()
            .get(symbol)
            .map(|s| (s.kind, s.name.as_str())),
        Some((yom_resolve::SymbolKind::Function, "len"))
    );
}
