//! Phase 2 parser tests: structs, methods, defaults, invariants, arrays and
//! old-value capture syntax.

mod common;

use common::{codes, parse_ok, parse_source, render_module};
use yom_ast::{ExprKind, ReceiverMode, StmtKind};
use yom_diagnostics::DiagnosticCode;

#[test]
fn parses_struct_declarations_methods_defaults_and_invariants() {
    let source = concat!(
        "pub struct Account:\n",
        "    balance: int\n",
        "    label: string = \"main\"\n",
        "    invariant self.balance >= 0\n",
        "    fn deposit(mut self, amount: int) -> int:\n",
        "        requires amount > 0\n",
        "        ensures self.balance == old(self.balance) + amount\n",
        "        self.balance += amount\n",
        "        return self.balance\n",
        "    fn peek(self) -> int:\n",
        "        return self.balance\n",
    );
    let module = parse_ok(source);
    assert_eq!(module.structs.len(), 1);
    let structure = &module.structs[0];
    assert!(structure.is_pub);
    assert_eq!(structure.name.name, "Account");
    assert_eq!(structure.fields.len(), 2);
    assert_eq!(structure.fields[0].name.name, "balance");
    assert!(structure.fields[0].default.is_none());
    assert_eq!(structure.fields[1].name.name, "label");
    assert!(structure.fields[1].default.is_some());
    assert_eq!(structure.invariants.len(), 1);
    assert_eq!(structure.methods.len(), 2);
    assert_eq!(
        structure.methods[0].receiver.map(|receiver| receiver.mode),
        Some(ReceiverMode::Mut)
    );
    assert_eq!(
        structure.methods[1].receiver.map(|receiver| receiver.mode),
        Some(ReceiverMode::Value)
    );
    assert_eq!(structure.methods[0].params.len(), 1);
    assert_eq!(structure.methods[0].contracts.len(), 2);

    // Contract expression contains an Old node.
    let ensures = &structure.methods[0].contracts[1];
    let ExprKind::Binary { right, .. } = &ensures.expr.kind else {
        panic!("expected comparison");
    };
    let ExprKind::Binary { left, .. } = &right.kind else {
        panic!("expected addition");
    };
    assert!(matches!(&left.kind, ExprKind::Old(_)));

    let rendered = render_module(&module);
    assert!(rendered.contains("pub struct Account"));
    assert!(rendered.contains("fn deposit(mut self, amount: int) -> int"));
    assert!(rendered.contains("Old("));
}

#[test]
fn parses_struct_literals_array_literals_types_and_empty_arrays() {
    let module = parse_ok(concat!(
        "fn main():\n",
        "    let p = Point { x: 1, y: 2 }\n",
        "    let e = Empty { }\n",
        "    let a: [int; 4] = [1, 2, 3, 4]\n",
        "    let r = [7; 3]\n",
        "    let z: [int; 0] = []\n",
        "    let r0 = [1; 0]\n",
    ));
    let statements = &module.functions[0].body.statements;
    assert_eq!(statements.len(), 6);
    let StmtKind::Let {
        value: Some(value), ..
    } = &statements[0].kind
    else {
        panic!("expected let");
    };
    let ExprKind::StructLit {
        type_name, fields, ..
    } = &value.kind
    else {
        panic!("expected struct literal");
    };
    assert_eq!(type_name.name, "Point");
    assert_eq!(fields.len(), 2);
    assert_eq!(fields[0].name.name, "x");

    let StmtKind::Let {
        ty: Some(ty),
        value: Some(value),
        ..
    } = &statements[2].kind
    else {
        panic!("expected typed array let");
    };
    assert_eq!(ty.array.as_ref().map(|array| array.length), Some(4));
    assert!(matches!(value.kind, ExprKind::ArrayLit(ref elements) if elements.len() == 4));

    let StmtKind::Let {
        value: Some(value), ..
    } = &statements[3].kind
    else {
        panic!("expected repeat let");
    };
    assert!(matches!(value.kind, ExprKind::ArrayRepeat { count: 3, .. }));

    let StmtKind::Let {
        ty: Some(ty),
        value: Some(value),
        ..
    } = &statements[4].kind
    else {
        panic!("expected zero array let");
    };
    assert_eq!(ty.array.as_ref().map(|array| array.length), Some(0));
    assert!(matches!(value.kind, ExprKind::ArrayLit(ref elements) if elements.is_empty()));
}

#[test]
fn parses_loop_invariants_before_statements_and_rejects_late_ones() {
    let module = parse_ok(concat!(
        "fn main():\n",
        "    var i = 0\n",
        "    while i < 3:\n",
        "        invariant i >= 0\n",
        "        invariant i <= 3\n",
        "        i += 1\n",
    ));
    let StmtKind::While {
        invariants, body, ..
    } = &module.functions[0].body.statements[1].kind
    else {
        panic!("expected while");
    };
    assert_eq!(invariants.len(), 2);
    assert_eq!(body.statements.len(), 1);

    let late = codes(concat!(
        "fn main():\n",
        "    var i = 0\n",
        "    while i < 3:\n",
        "        i += 1\n",
        "        invariant i >= 0\n",
    ));
    assert!(
        late.contains(&DiagnosticCode::INVALID_INVARIANT.as_str().to_owned()),
        "{late:?}"
    );

    let (_, parsed) = parse_source("fn main():\n    invariant 1 > 0\n    return\n");
    assert_eq!(parsed.diagnostics.len(), 1);
    assert!(
        parsed.diagnostics[0]
            .message
            .contains("only allowed in struct declarations or at the start of a `while` body"),
        "{}",
        parsed.diagnostics[0].message
    );
    let (_, parsed) =
        parse_source("fn f(x: int) -> bool:\n    requires old(x) > 0\n    return true\n");
    assert!(parsed.diagnostics.is_empty());
    let (_, parsed) = parse_source("old(1)\n");
    assert_eq!(parsed.diagnostics.len(), 1);
    assert!(
        parsed.diagnostics[0]
            .message
            .contains("only allowed in `ensures` clauses"),
        "{}",
        parsed.diagnostics[0].message
    );
}

#[test]
fn old_expression_syntax_errors_are_reported_without_hanging() {
    let old_ok = parse_source("fn f(x: int) -> int:\n    ensures result == old(x)\n    return x\n");
    assert!(old_ok.0.diagnostics.is_empty());
    assert!(old_ok.1.diagnostics.is_empty());

    for source in [
        "fn f(x: int) -> bool:\n    ensures old(x == x\n    return true\n",
        "fn f(x: int) -> bool:\n    ensures old()\n    return true\n",
        "fn main():\n    let y = old(x\n",
    ] {
        let (_, parsed) = parse_source(source);
        assert!(!parsed.diagnostics.is_empty(), "source: {source}");
    }
}

#[test]
fn pub_functions_and_structs_parse_together() {
    let module = parse_ok(concat!(
        "pub fn helper() -> int:\n",
        "    return 1\n",
        "pub struct Data:\n",
        "    value: int\n",
    ));
    assert_eq!(module.functions.len(), 1);
    assert!(module.functions[0].is_pub);
    assert_eq!(module.structs.len(), 1);
    assert!(module.structs[0].is_pub);
}
