//! P3.10 type-system tests: postfix `?` propagation typing
//! (ADR-018) — only the compiler-known `Result[T, E]` specialization
//! with an exactly matching enclosing error type propagates, the
//! operand is independently typed, consumption mirrors `match`, and
//! contracts/invariants/tests/defaults reject propagation.

use yom_lexer::lex;
use yom_parser::parse;
use yom_resolve::resolve_module;
use yom_source::{SourceFile, SourceId};
use yom_types::check_module;

fn check(source: &str) -> (Vec<String>, yom_types::TypeCheckResult) {
    let file = SourceFile::new(SourceId::from_index(0), "propagation.yom", source);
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
    let checked = check_module(&parsed.module, &resolved.resolution);
    let codes = checked
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str().to_owned())
        .collect();
    (codes, checked)
}

fn expect_clean(source: &str) {
    let (codes, _) = check(source);
    assert!(codes.is_empty(), "expected clean check, got {codes:?}");
}

fn expect_codes(source: &str, expected: &[&str]) {
    let (codes, _) = check(source);
    let expected: Vec<String> = expected.iter().map(|code| code.to_string()).collect();
    assert_eq!(codes, expected);
}

fn expect_message(source: &str, code: &str, needle: &str) {
    let (_, checked) = check(source);
    assert!(
        checked
            .diagnostics
            .iter()
            .any(|d| d.code.as_str() == code && d.message.contains(needle)),
        "expected {code} containing `{needle}` in {:?}",
        checked.diagnostics
    );
}

const QUANTITY: &str = concat!(
    "fn quantity(n: int) -> Result[int, string]:\n",
    "    if n < 0:\n",
    "        return Result.Err(\"negative quantity\")\n",
    "    return Result.Ok(n)\n",
);

fn with_quantity(rest: &str) -> String {
    format!("{QUANTITY}{rest}")
}

#[test]
fn different_success_types_with_same_error_are_clean() {
    expect_clean(&with_quantity(concat!(
        "fn to_text(n: int) -> Result[string, string]:\n",
        "    let value = quantity(n)?\n",
        "    return Result.Ok(to_string(value))\n",
        "fn to_flag(n: int) -> Result[bool, string]:\n",
        "    let value = quantity(n)?\n",
        "    return Result.Ok(value > 0)\n",
        "fn main():\n",
        "    print(1)\n",
    )));
}

#[test]
fn nested_and_void_statement_propagation_are_clean() {
    expect_clean(&with_quantity(concat!(
        "fn nested_source(n: int) -> Result[Result[int, string], string]:\n",
        "    if n < 0:\n",
        "        return Result.Err(\"outer\")\n",
        "    return Result.Ok(Result.Ok(n))\n",
        "fn nested(n: int) -> Result[int, string]:\n",
        "    let value = nested_source(n)??\n",
        "    return Result.Ok(value)\n",
        "fn perform() -> Result[void, string]:\n",
        "    return Result.Ok()\n",
        "fn void_statement() -> Result[int, string]:\n",
        "    perform()?\n",
        "    return Result.Ok(1)\n",
        "fn main():\n",
        "    print(1)\n",
    )));
}

#[test]
fn copy_reuse_and_take_consumption_are_clean() {
    expect_clean(concat!(
        "fn copy_twice(value: Result[int, int]) -> Result[int, int]:\n",
        "    let first = value?\n",
        "    let second = value?\n",
        "    return Result.Ok(first + second)\n",
        "fn unwrap_owned(take value: Result[string, string]) -> Result[string, string]:\n",
        "    let text = value?\n",
        "    return Result.Ok(text)\n",
        "fn main():\n",
        "    print(1)\n",
    ));
}

#[test]
fn non_result_operands_are_e2005() {
    expect_codes(
        concat!(
            "fn f(n: int) -> Result[int, string]:\n",
            "    let value = n?\n",
            "    return Result.Ok(value)\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        &["E2005"],
    );
    expect_codes(
        concat!(
            "fn f(value: Option[int]) -> Result[int, string]:\n",
            "    let taken_value = value?\n",
            "    return Result.Ok(taken_value)\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        &["E2005"],
    );
    // A same-shaped user enum is a lookalike, never the compiler
    // specialization.
    expect_codes(
        concat!(
            "enum Outcome:\n",
            "    Ok(int)\n",
            "    Err(string)\n",
            "fn f(value: Outcome) -> Result[int, string]:\n",
            "    let taken_value = value?\n",
            "    return Result.Ok(taken_value)\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        &["E2005"],
    );
    expect_message(
        concat!(
            "fn f(value: Option[int]) -> Result[int, string]:\n",
            "    let taken_value = value?\n",
            "    return Result.Ok(taken_value)\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        "E2005",
        "no error to return",
    );
}

#[test]
fn incompatible_contexts_are_e2005() {
    // The operand error type differs from the return error type.
    expect_codes(
        concat!(
            "fn quantity_code(n: int) -> Result[int, bool]:\n",
            "    if n < 0:\n",
            "        return Result.Err(true)\n",
            "    return Result.Ok(n)\n",
            "fn f(n: int) -> Result[int, string]:\n",
            "    let value = quantity_code(n)?\n",
            "    return Result.Ok(value)\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        &["E2005"],
    );
    expect_message(
        concat!(
            "fn quantity_code(n: int) -> Result[int, bool]:\n",
            "    if n < 0:\n",
            "        return Result.Err(true)\n",
            "    return Result.Ok(n)\n",
            "fn f(n: int) -> Result[int, string]:\n",
            "    let value = quantity_code(n)?\n",
            "    return Result.Ok(value)\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        "E2005",
        "error types must match exactly",
    );
    // A non-Result return type.
    expect_codes(
        &with_quantity(concat!(
            "fn f(n: int) -> int:\n",
            "    let value = quantity(n)?\n",
            "    return value\n",
            "fn main():\n",
            "    print(1)\n",
        )),
        &["E2005"],
    );
    // A void function.
    expect_codes(
        &with_quantity(concat!(
            "fn f(n: int):\n",
            "    quantity(n)?\n",
            "fn main():\n",
            "    print(1)\n",
        )),
        &["E2005"],
    );
    // A test body has no enclosing return context.
    expect_codes(
        &with_quantity(concat!(
            "test \"propagation needs a function\":\n",
            "    let value = quantity(1)?\n",
            "    assert value == 1\n",
            "fn main():\n",
            "    print(1)\n",
        )),
        &["E2005"],
    );
    // A field default has no enclosing return context.
    expect_codes(
        &with_quantity(concat!(
            "struct Holder:\n",
            "    value: int = quantity(1)?\n",
            "fn main():\n",
            "    print(1)\n",
        )),
        &["E2005"],
    );
    expect_message(
        &with_quantity(concat!(
            "test \"propagation needs a function\":\n",
            "    let value = quantity(1)?\n",
            "    assert value == 1\n",
            "fn main():\n",
            "    print(1)\n",
        )),
        "E2005",
        "no enclosing `Result`-returning function",
    );
}

#[test]
fn borrowed_and_projection_consumption_are_e2001() {
    expect_codes(
        concat!(
            "fn f(value: Result[int, string]) -> Result[int, string]:\n",
            "    let taken_value = value?\n",
            "    return Result.Ok(taken_value)\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        &["E2001"],
    );
    expect_message(
        concat!(
            "fn f(value: Result[int, string]) -> Result[int, string]:\n",
            "    let taken_value = value?\n",
            "    return Result.Ok(taken_value)\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        "E2001",
        "cannot propagate borrowed parameter",
    );
    expect_codes(
        concat!(
            "struct Holder:\n",
            "    outcome: Result[int, string]\n",
            "fn f(holder: Holder) -> Result[int, string]:\n",
            "    let value = holder.outcome?\n",
            "    return Result.Ok(value)\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        &["E2001"],
    );
}

#[test]
fn contract_and_invariant_propagation_are_impure() {
    expect_codes(
        concat!(
            "fn f(value: Result[int, int]) -> Result[int, int]:\n",
            "    ensures value? == 1\n",
            "    return value\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        &["E2013"],
    );
    expect_codes(
        concat!(
            "fn f(value: Result[int, int]) -> Result[int, int]:\n",
            "    while true:\n",
            "        invariant value? == 1\n",
            "        break\n",
            "    return Result.Ok(1)\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        &["E2020"],
    );
    // Propagation inside `old(...)` keeps the capture diagnostic.
    expect_codes(
        concat!(
            "fn f(value: Result[int, int]) -> Result[int, int]:\n",
            "    ensures old(value?) == 1\n",
            "    return value\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        &["E2019"],
    );
}

#[test]
fn borrow_conflicts_inside_the_operand_are_e2021() {
    // The earlier `s` operand stays live across the later argument
    // evaluation, so a `mut` effect on `s` inside a propagation
    // operand conflicts exactly as it would without the `?`.
    expect_codes(
        concat!(
            "fn bump_result(mut text: string) -> Result[int, string]:\n",
            "    text = \"changed\"\n",
            "    return Result.Ok(1)\n",
            "fn pair(a: string, b: int) -> int:\n",
            "    return b\n",
            "fn f() -> Result[int, string]:\n",
            "    var s = \"original\"\n",
            "    let total = pair(s, bump_result(mut s)?)\n",
            "    return Result.Ok(total)\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        &["E2021"],
    );
}

#[test]
fn propagation_selected_through_a_default_in_a_predicate_is_impure() {
    // The default itself has no return context (`E2005`); the
    // predicate selecting it reports the propagation and its operand
    // call as impure (`E2013` twice, at the default declaration).
    expect_codes(
        &with_quantity(concat!(
            "struct Holder:\n",
            "    value: int = quantity(1)?\n",
            "fn f() -> Result[int, string]:\n",
            "    ensures Holder { }.value == 1\n",
            "    return Result.Ok(1)\n",
            "fn main():\n",
            "    print(1)\n",
        )),
        &["E2005", "E2013", "E2013"],
    );
}

#[test]
fn missing_constructor_context_and_void_binding_are_rejected() {
    // `?` never invents the other payload side of a construction.
    expect_codes(
        concat!(
            "fn f() -> Result[int, string]:\n",
            "    let value = Result.Ok(7)?\n",
            "    return Result.Ok(value)\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        &["E2006"],
    );
    // A void success is a statement, not a storable value.
    expect_codes(
        concat!(
            "fn perform() -> Result[void, string]:\n",
            "    return Result.Ok()\n",
            "fn f() -> Result[int, string]:\n",
            "    let value = perform()?\n",
            "    return Result.Ok(1)\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        &["E2005"],
    );
}
