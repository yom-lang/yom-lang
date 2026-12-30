//! Inference across executable generic signatures and still-gated template forms.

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

fn span(source: &str, call: &str) -> SourceSpan {
    let start = source.rfind(call).unwrap();
    SourceSpan::from_bounds(SourceId::from_index(0), start, start + call.len()).unwrap()
}

fn gated(source: &str, count: usize) -> TypeCheckResult {
    let checked = check(source);
    assert_eq!(
        checked.diagnostics.len(),
        count,
        "{:?}",
        checked.diagnostics
    );
    for gate in &checked.diagnostics {
        assert_eq!(gate.code, DiagnosticCode::INVALID_GENERIC);
        assert!(gate.message.contains("execution"), "{gate:?}");
    }
    checked
}

fn inferred(source: &str, call: &str, types: &[Type], gates: usize) {
    let checked = gated(source, gates);
    assert_eq!(
        checked.info.generic_arguments(span(source, call)),
        Some(types)
    );
}

#[test]
fn nested_constructor_and_array_evidence_precedes_literal_defaults() {
    let byte = "fn byte() -> u8:\n    return 3\n";
    for call in [
        "same(Option.Some(2), Option.Some(byte()))",
        "same(Option.Some(byte()), Option.Some(2))",
    ] {
        let source = format!("{SAME}{byte}fn main():\n    let n = {call}\n");
        let checked = gated(&source, 0);
        let option = checked
            .info
            .expr_type(span(&source, "Option.Some(byte())"))
            .unwrap();
        assert_eq!(checked.info.expr_type(span(&source, "2")), Some(BYTE));
        assert_eq!(
            checked.info.generic_arguments(span(&source, call)),
            Some([option].as_slice())
        );
    }
    let first = "fn first[T](a: [T; 2]) -> T:\n    return a[0]\n";
    for call in [
        "same(first([byte(), byte()]), 2)",
        "same(2, first([byte(), byte()]))",
    ] {
        let source = format!("{SAME}{first}{byte}fn main():\n    let n = {call}\n");
        let checked = gated(&source, 1);
        for expr in [call, "first([byte(), byte()])"] {
            assert_eq!(
                checked.info.generic_arguments(span(&source, expr)),
                Some([BYTE].as_slice())
            );
        }
    }
}

#[test]
fn partially_known_result_slots_survive_payload_inference() {
    for (pattern, value, ty) in [
        ("Result[T, string]", "Result.Ok(1)", Type::int()),
        (
            "Result[void, T]",
            "Result.Err(\"x\")",
            Type::Primitive(Primitive::String),
        ),
        (
            "Option[Result[T, string]]",
            "Option.Some(Result.Ok(1))",
            Type::int(),
        ),
    ] {
        let call = format!("accept({value})");
        let source = format!("fn accept[T](x: {pattern}):\n    print(1)\nfn main():\n    {call}\n");
        inferred(&source, &call, &[ty], 0);
    }
    let source = "fn pair[T, E](a: Result[T, E], b: Result[T, E]):\n    print(1)\nfn main():\n    pair(Result.Ok(1), Result.Err(true))\n";
    inferred(
        source,
        "pair(Result.Ok(1), Result.Err(true))",
        &[Type::int(), Type::bool()],
        0,
    );
}

#[test]
fn substituted_payloads_reject_resource_storage() {
    for output in ["Option[T]", "Result[T, string]", "Result[void, T]"] {
        let source = format!(
            "resource Ticket:\n    id: int\n    fn close(mut self):\n        print(self.id)\nfn wrap[T](x: T) -> {output}:\n    return x\nfn f(t: Ticket):\n    let n = wrap(t)\n"
        );
        let checked = check(&source);
        assert!(
            checked
                .diagnostics
                .iter()
                .any(|d| d.code == DiagnosticCode::INVALID_RESOURCE),
            "{:?}",
            checked.diagnostics
        );
        assert!(
            checked
                .info
                .generic_arguments(span(&source, "wrap(t)"))
                .is_none()
        );
    }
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
            0,
        );
    }
    for call in ["same(1, b)", "same(b, 1)"] {
        inferred(
            &format!("{SAME}fn main():\n    let b: u8 = 2\n    let n = {call}\n"),
            call,
            &[BYTE],
            0,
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
        inferred(&source, call, &[BYTE], 0);
        inferred(&source, "same(1, 2)", &[BYTE], 0);
    }
}

#[test]
fn nested_types_and_parameter_order() {
    let source = concat!(
        "fn inspect[E, T](x: Option[Result[T, E]]) -> bool:\n    return true\n",
        "fn use_it(x: Option[Result[u8, bool]]):\n    let ok = inspect(x)\n",
    );
    inferred(source, "inspect(x)", &[Type::bool(), BYTE], 0);
    let source =
        "fn first[T](a: [T; 2]) -> T:\n    return a[0]\nfn f(a: [u8; 2]):\n    let n = first(a)\n";
    inferred(source, "first(a)", &[BYTE], 1);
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
fn unused_parameter_needs_evidence_even_for_a_constant_body() {
    let decl = "fn constant[T]() -> int:\n    return 1\n";
    let checked = check(&format!("{decl}fn main():\n    let n = constant()\n"));
    assert!(checked.diagnostics[0].message.contains("cannot infer `T`"));
    inferred(
        &format!("{decl}fn main():\n    let n = constant[u8]()\n"),
        "constant[u8]()",
        &[BYTE],
        0,
    );
    assert!(!check(decl).has_errors());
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
