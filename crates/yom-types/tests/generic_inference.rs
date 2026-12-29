//! Calls are inferred before the temporary template execution gate.

use yom_diagnostics::DiagnosticCode;
use yom_lexer::lex;
use yom_parser::parse;
use yom_resolve::resolve_module;
use yom_source::{SourceFile, SourceId, SourceSpan};
use yom_types::{Primitive, Type, TypeCheckResult, check_module};

const ID: &str = "fn identity[T](x: T) -> T:\n    return x\n";
const SAME: &str = "fn same[T](x: T, y: T) -> T:\n    return x\n";
const BYTE: Type = Type::Primitive(Primitive::U8);

fn check(source: &str) -> TypeCheckResult {
    let file = SourceFile::new(SourceId::from_index(0), "generic.yom", source);
    let lexed = lex(&file);
    assert!(lexed.diagnostics.is_empty(), "{:?}", lexed.diagnostics);
    let parsed = parse(&lexed.tokens);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let resolved = resolve_module(&parsed.module);
    assert!(
        resolved.diagnostics.is_empty(),
        "{:?}",
        resolved.diagnostics
    );
    check_module(&parsed.module, &resolved.resolution)
}

fn inferred(source: &str, call: &str, types: &[Type]) {
    let checked = check(source);
    assert_eq!(checked.diagnostics.len(), 1, "{:?}", checked.diagnostics);
    let gate = &checked.diagnostics[0];
    assert_eq!(gate.code, DiagnosticCode::INVALID_GENERIC);
    assert!(gate.message.contains("execution"));
    let start = source.rfind(call).unwrap();
    let span = SourceSpan::from_bounds(SourceId::from_index(0), start, start + call.len()).unwrap();
    assert_eq!(checked.info.generic_arguments(span), Some(types));
}

#[test]
fn literals_use_result_or_explicit_evidence_before_defaults() {
    for (binding, call, ty) in [
        ("n", "identity(1)", Type::int()),
        ("n: u8", "identity(1)", BYTE),
        ("n", "identity[u8](1)", BYTE),
        ("n: i8", "identity(-128)", Type::Primitive(Primitive::I8)),
        ("n: f32", "identity(1.0)", Type::Primitive(Primitive::F32)),
    ] {
        inferred(
            &format!("{ID}fn main():\n    let {binding} = {call}\n"),
            call,
            &[ty],
        );
    }
    for call in ["same(1, b)", "same(b, 1)"] {
        inferred(
            &format!("{SAME}fn main():\n    let b: u8 = 2\n    let n = {call}\n"),
            call,
            &[BYTE],
        );
    }
}

#[test]
fn nested_calls_get_context_from_concrete_calls_in_either_order() {
    for call in [
        "same(same(1, 2), byte())",
        "same(byte(), same(1, 2))",
        "same(same(1, 2), same(3, byte()))",
        "same(same(byte(), 3), same(1, 2))",
    ] {
        let source =
            format!("{SAME}fn byte() -> u8:\n    return 3\nfn main():\n    let n = {call}\n");
        inferred(&source, call, &[BYTE]);
        inferred(&source, "same(1, 2)", &[BYTE]);
    }
}

#[test]
fn nested_types_and_parameter_order() {
    let source = concat!(
        "fn inspect[E, T](x: Option[Result[T, E]]) -> bool:\n    return true\n",
        "fn use_it(x: Option[Result[u8, bool]]):\n    let ok = inspect(x)\n",
    );
    inferred(source, "inspect(x)", &[Type::bool(), BYTE]);
    let source =
        "fn first[T](a: [T; 2]) -> T:\n    return a[0]\nfn f(a: [u8; 2]):\n    let n = first(a)\n";
    inferred(source, "first(a)", &[BYTE]);
}

#[test]
fn conflicts_keep_the_first_constraint_location() {
    for prefix in [
        "fn f(a: int, b: i64):",
        "struct A:\n    x: int\nstruct B:\n    x: int\nfn f(a: A, b: B):",
        "fn f(a: [int; 2], b: [int; 3]):",
    ] {
        let checked = check(&format!("{SAME}{prefix}\n    let n = same(a, b)\n"));
        let conflict = &checked.diagnostics[0];
        assert_eq!(conflict.code, DiagnosticCode::INVALID_GENERIC);
        assert!(conflict.message.contains("conflicting types"));
        assert!(conflict.related[0].span.is_some());
    }
}

#[test]
fn unused_parameter_needs_evidence_and_execution_stays_gated() {
    let decl = "fn constant[T]() -> int:\n    return 1\n";
    let checked = check(&format!("{decl}fn main():\n    let n = constant()\n"));
    assert!(checked.diagnostics[0].message.contains("cannot infer `T`"));
    inferred(
        &format!("{decl}fn main():\n    let n = constant[u8]()\n"),
        "constant[u8]()",
        &[BYTE],
    );
    assert!(check(decl).has_errors());
}

#[test]
fn invalid_calls_keep_range_arity_and_ownership_errors() {
    for (decl, body, code) in [
        (
            ID,
            "let n: u8 = identity(256)",
            DiagnosticCode::LITERAL_OUT_OF_RANGE,
        ),
        (
            ID,
            "let n = identity[u8, int](1)",
            DiagnosticCode::INVALID_GENERIC,
        ),
        (ID, "let n = identity()", DiagnosticCode::INVALID_CALL),
        (
            "fn consume[T](take x: T):\n    print(1)\n",
            "let s = \"x\"\n    consume(s)",
            DiagnosticCode::INVALID_CALL,
        ),
        (
            "fn plain(x: int):\n    print(x)\n",
            "plain[int](1)",
            DiagnosticCode::INVALID_GENERIC,
        ),
    ] {
        let checked = check(&format!("{decl}fn main():\n    {body}\n"));
        assert_eq!(checked.diagnostics[0].code, code, "{body}");
        assert!(!checked.diagnostics[0].message.contains("execution"));
    }
}
