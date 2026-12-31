//! Stage 6 `for` parser tests (ADR-041).

mod common;

use common::{codes, parse_ok, render_module};
use yom_ast::{ForSource, StmtKind};
use yom_diagnostics::DiagnosticCode;

#[test]
fn parses_all_loop_headers_ranges_moves_and_invariants() {
    let module = parse_ok(concat!(
        "fn main():\n",
        "    var xs: List[int] = List[int]()\n",
        "    for i in 0..4:\n",
        "        invariant i >= 0\n",
        "        invariant i <= 4\n",
        "        print(i)\n",
        "    for mut x in xs:\n",
        "        x += 1\n",
        "    for y in move xs:\n",
        "        print(y)\n",
        "    for mut z in move xs:\n",
        "        print(z)\n",
    ));
    let body = &module.functions[0].body;
    assert_eq!(body.statements.len(), 5);

    let StmtKind::For {
        name,
        binding_mutable,
        move_source,
        source,
        invariants,
        body: loop_body,
    } = &body.statements[1].kind
    else {
        panic!("expected range for");
    };
    assert_eq!(name.name, "i");
    assert!(!binding_mutable);
    assert!(!move_source);
    match source {
        ForSource::Range { start, end } => {
            assert!(matches!(start.kind, yom_ast::ExprKind::IntLit(0)));
            assert!(matches!(end.kind, yom_ast::ExprKind::IntLit(4)));
        }
        other => panic!("expected range source, got {other:?}"),
    }
    assert_eq!(invariants.len(), 2);
    assert_eq!(loop_body.statements.len(), 1);

    let StmtKind::For {
        name,
        binding_mutable,
        move_source,
        source,
        ..
    } = &body.statements[2].kind
    else {
        panic!("expected mut borrowed for");
    };
    assert_eq!(name.name, "x");
    assert!(binding_mutable);
    assert!(!move_source);
    assert!(matches!(source, ForSource::Value(_)));

    let StmtKind::For {
        move_source,
        binding_mutable,
        ..
    } = &body.statements[3].kind
    else {
        panic!("expected move for");
    };
    assert!(move_source);
    assert!(!binding_mutable);

    let StmtKind::For {
        move_source,
        binding_mutable,
        ..
    } = &body.statements[4].kind
    else {
        panic!("expected mut move for");
    };
    assert!(move_source);
    assert!(binding_mutable);

    let rendered = render_module(&module);
    assert!(rendered.contains("for mut x in Name(xs)"));
    assert!(rendered.contains("for y in move Name(xs)"));
    assert!(rendered.contains("invariant (Ge Name(i) Int(0))"));
}

#[test]
fn parses_nested_loops_and_contextual_keyword_identifiers() {
    let module = parse_ok(concat!(
        "fn main():\n",
        "    let for = 1\n",
        "    let in = 2\n",
        "    let move = 3\n",
        "    var xs: List[int] = List[int]()\n",
        "    for x in xs:\n",
        "        for y in xs:\n",
        "            print(x + y)\n",
        "    for = for + in + move\n",
        "    print(for)\n",
    ));
    let body = &module.functions[0].body;
    assert_eq!(body.statements.len(), 7);
    match &body.statements[4].kind {
        StmtKind::For { body, .. } => {
            assert!(matches!(body.statements[0].kind, StmtKind::For { .. }));
        }
        other => panic!("expected outer for, got {other:?}"),
    }
    assert!(matches!(body.statements[5].kind, StmtKind::Assign { .. }));
}

#[test]
fn malformed_for_headers_report_stable_diagnostics() {
    let missing_in = codes("fn main():\n    for x xs:\n        print(x)\n");
    assert!(
        missing_in.contains(&DiagnosticCode::SYNTAX_ERROR.as_str().to_owned()),
        "{missing_in:?}"
    );

    let missing_source = codes("fn main():\n    for x in :\n        print(x)\n");
    assert!(
        missing_source.contains(&DiagnosticCode::EXPECTED_EXPRESSION.as_str().to_owned()),
        "{missing_source:?}"
    );

    let missing_range_end = codes("fn main():\n    for x in 0..:\n        print(x)\n");
    assert!(
        missing_range_end.contains(&DiagnosticCode::EXPECTED_EXPRESSION.as_str().to_owned()),
        "{missing_range_end:?}"
    );

    let missing_block = codes("fn main():\n    for x in 0..2:\n");
    assert!(
        missing_block.contains(&DiagnosticCode::EXPECTED_BLOCK.as_str().to_owned()),
        "{missing_block:?}"
    );

    let late_invariant = codes(concat!(
        "fn main():\n",
        "    for x in 0..2:\n",
        "        print(x)\n",
        "        invariant x >= 0\n",
    ));
    assert!(
        late_invariant.contains(&DiagnosticCode::INVALID_INVARIANT.as_str().to_owned()),
        "{late_invariant:?}"
    );

    let range_outside_header = codes("fn main():\n    let x = 0..3\n");
    assert!(!range_outside_header.is_empty(), "{range_outside_header:?}");
}
