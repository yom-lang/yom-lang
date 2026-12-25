//! Statement parser tests for bindings, assignments, branches and loops.

mod common;

use std::fs;
use std::path::PathBuf;

use common::{codes, parse_ok, render_module};
use yom_ast::{AssignOp, StmtKind};
use yom_diagnostics::DiagnosticCode;

fn statement_fixture() -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("fixtures")
        .join("grammar")
        .join("valid")
        .join("statement_forms.yom");
    fs::read_to_string(path).expect("statement fixture readable")
}

#[test]
fn parses_bindings_assignments_and_compound_assignments() {
    let module = parse_ok(concat!(
        "fn main():\n",
        "    let answer: int = 1\n",
        "    var count = 0\n",
        "    count = answer\n",
        "    count += 1\n",
        "    count -= 1\n",
    ));
    let body = &module.functions[0].body;
    assert_eq!(body.statements.len(), 5);
    match &body.statements[0].kind {
        StmtKind::Let {
            mutable, ty, name, ..
        } => {
            assert!(!mutable);
            assert_eq!(name.name, "answer");
            assert_eq!(ty.as_ref().map(|ty| ty.name.name.as_str()), Some("int"));
        }
        other => panic!("expected let, got {other:?}"),
    }
    match &body.statements[1].kind {
        StmtKind::Let { mutable, ty, .. } => {
            assert!(mutable);
            assert!(ty.is_none());
        }
        other => panic!("expected var, got {other:?}"),
    }
    let ops: Vec<AssignOp> = body.statements[2..]
        .iter()
        .map(|statement| match &statement.kind {
            StmtKind::Assign { op, .. } => *op,
            other => panic!("expected assignment, got {other:?}"),
        })
        .collect();
    assert_eq!(
        ops,
        vec![AssignOp::Assign, AssignOp::AddAssign, AssignOp::SubAssign]
    );
}

#[test]
fn parses_return_assert_and_control_flow() {
    let module = parse_ok(concat!(
        "fn main():\n",
        "    assert true\n",
        "    if true:\n",
        "        return\n",
        "    else:\n",
        "        return\n",
        "    while false:\n",
        "        break\n",
        "    while true:\n",
        "        continue\n",
    ));
    let statements = &module.functions[0].body.statements;
    assert_eq!(statements.len(), 4);
    assert!(matches!(statements[0].kind, StmtKind::Assert { .. }));
    match &statements[1].kind {
        StmtKind::If {
            then_block,
            else_block,
            ..
        } => {
            assert_eq!(then_block.statements.len(), 1);
            assert!(matches!(
                then_block.statements[0].kind,
                StmtKind::Return { value: None }
            ));
            assert_eq!(
                else_block.as_ref().map(|block| block.statements.len()),
                Some(1)
            );
        }
        other => panic!("expected if, got {other:?}"),
    }
    assert!(matches!(statements[2].kind, StmtKind::While { .. }));
    match &statements[3].kind {
        StmtKind::While { body, .. } => {
            assert!(matches!(body.statements[0].kind, StmtKind::Continue));
        }
        other => panic!("expected while, got {other:?}"),
    }
}

#[test]
fn parses_nested_blocks_from_indentation_fixture() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("fixtures")
        .join("grammar")
        .join("valid")
        .join("indentation_and_blocks.yom");
    let source = fs::read_to_string(path).expect("fixture readable");
    let module = parse_ok(&source);
    assert_eq!(module.functions.len(), 2);
    let classify = &module.functions[0];
    assert_eq!(classify.name.name, "classify");
    let StmtKind::If {
        then_block,
        else_block,
        ..
    } = &classify.body.statements[0].kind
    else {
        panic!("expected if");
    };
    assert_eq!(then_block.statements.len(), 1);
    let nested_else = else_block.as_ref().expect("else block");
    assert!(matches!(
        nested_else.statements[0].kind,
        StmtKind::If { .. }
    ));
}

#[test]
fn parses_statement_forms_fixture() {
    let source = statement_fixture();
    let module = parse_ok(&source);
    assert_eq!(module.imports.len(), 1);
    assert_eq!(module.functions.len(), 2);
    assert!(module.functions[0].is_pub);
    assert_eq!(module.tests.len(), 1);
    assert_eq!(module.tests[0].name, "addition");
    let rendered = render_module(&module);
    assert!(rendered.contains("import std.io"));
    assert!(rendered.contains("pub fn add(a: int, b: int) -> int"));
    assert!(rendered.contains("assert (Eq Name(count) Name(answer))"));
}

#[test]
fn missing_indent_is_reported_as_expected_block() {
    let source = "fn main():\nlet value = 1\n";
    let codes = codes(source);
    assert!(
        codes.contains(&DiagnosticCode::EXPECTED_BLOCK.as_str().to_owned()),
        "codes: {codes:?}"
    );
}

#[test]
fn missing_colon_and_block_errors_are_recovered() {
    let malformed = [
        ("fn main()\n    let x = 1\n", DiagnosticCode::SYNTAX_ERROR),
        (
            "fn main():\n    if true\n        let x = 1\n",
            DiagnosticCode::SYNTAX_ERROR,
        ),
        (
            "fn main():\n    while true:\n",
            DiagnosticCode::EXPECTED_BLOCK,
        ),
        ("fn main():\n    let = 1\n", DiagnosticCode::SYNTAX_ERROR),
        ("fn main():\n    var x\n", DiagnosticCode::SYNTAX_ERROR),
        (
            "fn main():\n    x => 1\n",
            DiagnosticCode::EXPECTED_EXPRESSION,
        ),
    ];
    for (source, code) in malformed {
        let found = codes(source);
        assert!(
            found.contains(&code.as_str().to_owned()),
            "source {source:?} expected {} in {found:?}",
            code.as_str()
        );
    }
}

#[test]
fn if_without_else_is_allowed_and_else_requires_block() {
    let module = parse_ok("fn main():\n    if true:\n        let x = 1\n");
    let StmtKind::If { else_block, .. } = &module.functions[0].body.statements[0].kind else {
        panic!("expected if");
    };
    assert!(else_block.is_none());

    let missing_else_block =
        codes("fn main():\n    if true:\n        let x = 1\n    else:\n        let y = 2\n");
    assert!(missing_else_block.is_empty());

    let bad_else =
        codes("fn main():\n    if true:\n        let x = 1\n    else\n        let y = 2\n");
    assert!(bad_else.contains(&DiagnosticCode::SYNTAX_ERROR.as_str().to_owned()));
}
