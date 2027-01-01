//! Length observation type tests (ADR-045, F05-04A): resolved
//! builtin `buffer_len`/`string_len` are admitted in contract and
//! invariant predicates and as `old(...)` entry captures, while
//! impostors, other calls, invalid captures and wrong shapes keep
//! their exact stable diagnostics. No check is weakened: `len`,
//! `to_string`, allocation, mutation, conversions (in driver
//! tests) and resource construction stay impure, and checked
//! helper eligibility is unchanged.

use yom_diagnostics::{Diagnostic, Severity};
use yom_lexer::lex;
use yom_parser::parse;
use yom_resolve::resolve_module;
use yom_source::{SourceFile, SourceId};
use yom_types::check_module;

fn errors(source: &str) -> Vec<Diagnostic> {
    let file = SourceFile::new(SourceId::from_index(0), "observations.yom", source);
    let lexed = lex(&file);
    assert!(lexed.diagnostics.is_empty(), "{:?}", lexed.diagnostics);
    let parsed = parse(&lexed.tokens);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let resolved = resolve_module(&parsed.module);
    assert!(
        !resolved.has_errors(),
        "resolution: {:?}",
        resolved.diagnostics
    );
    check_module(&parsed.module, &resolved.resolution)
        .diagnostics
        .into_iter()
        .filter(|diagnostic| diagnostic.severity == Severity::Error)
        .collect()
}

fn codes(source: &str) -> Vec<String> {
    errors(source)
        .iter()
        .map(|diagnostic| diagnostic.code.as_str().to_owned())
        .collect()
}

fn expect_clean(source: &str) {
    let diagnostics = errors(source);
    assert!(diagnostics.is_empty(), "expected clean, got {diagnostics:?}");
}

/// Asserts exactly one error with `code` whose span covers
/// exactly `slice` in the source (the primary span).
fn expect_one(source: &str, code: &str, slice: &str) {
    let diagnostics = errors(source);
    assert_eq!(
        diagnostics.len(),
        1,
        "expected one {code} at {slice:?}, got {diagnostics:?}\nsource:\n{source}"
    );
    let diagnostic = &diagnostics[0];
    assert_eq!(diagnostic.code.as_str(), code, "{diagnostics:?}");
    let span = diagnostic.span.expect("diagnostic carries a span");
    assert_eq!(
        &source[span.start()..span.end()],
        slice,
        "primary span for {code}: {diagnostics:?}"
    );
}

#[test]
fn observation_clean_requires_ensures_invariants_and_old() {
    expect_clean(concat!(
        "fn measure(b: buffer, s: string) -> int:\n",
        "    requires buffer_len(b) == 2\n",
        "    requires string_len(s) == 3\n",
        "    ensures result == buffer_len(b)\n",
        "    ensures old(buffer_len(b)) == 2\n",
        "    ensures old(string_len(s)) == 3\n",
        "    return buffer_len(b)\n",
        "struct Holder:\n",
        "    text: string\n",
        "    data: buffer\n",
        "    invariant string_len(self.text) >= 0\n",
        "    invariant buffer_len(self.data) >= 0\n",
        "resource Bag:\n",
        "    data: buffer\n",
        "    invariant buffer_len(self.data) <= 300\n",
        "\n",
        "    fn close(mut self):\n",
        "        print(0)\n",
        "\n",
        "fn fill(mut b: buffer):\n",
        "    var i = 0\n",
        "    while i < 2:\n",
        "        invariant buffer_len(b) == i\n",
        "        buffer_push(b, 65)\n",
        "        i += 1\n",
        "fn main():\n",
        "    print(0)\n",
    ));
}

#[test]
fn observation_clean_method_receiver_old_capture() {
    expect_clean(concat!(
        "struct Bag:\n",
        "    data: buffer\n",
        "    fn grow(mut self) -> int:\n",
        "        ensures old(buffer_len(self.data)) == 0\n",
        "        ensures buffer_len(self.data) == 1\n",
        "        buffer_push(self.data, 65)\n",
        "        return 1\n",
        "fn main():\n",
        "    print(0)\n",
    ));
}

#[test]
fn observation_clean_generic_concrete_lengths() {
    // The operand types are established at the definition (a
    // fixed `string` field and a concrete `buffer` parameter), so
    // the clauses are valid for every specialization.
    expect_clean(concat!(
        "struct Holder[T]:\n",
        "    item: T\n",
        "    text: string\n",
        "fn measure[A, B](x: Holder[A], y: Holder[B]) -> int:\n",
        "    requires string_len(x.text) == string_len(y.text)\n",
        "    ensures old(string_len(x.text)) == result + 2\n",
        "    return 0\n",
        "fn measure_buffer[T](b: buffer, x: T) -> int:\n",
        "    ensures old(buffer_len(b)) == result\n",
        "    return 0\n",
        "fn main():\n",
        "    print(0)\n",
    ));
}

#[test]
fn observation_clean_trait_contract_and_helper_argument() {
    // A trait clause over a concrete `buffer` parameter is fixed
    // for every implementation, and an unchanged checked helper
    // may be applied to a length observation result.
    expect_clean(concat!(
        "trait Measured:\n",
        "    fn measure(self, data: buffer) -> int\n",
        "        requires buffer_len(data) >= 0\n",
        "        ensures old(buffer_len(data)) == result\n",
        "struct Bag:\n",
        "    n: int\n",
        "impl Measured for Bag:\n",
        "    fn measure(self, payload: buffer) -> int:\n",
        "        return buffer_len(payload)\n",
        "fn positive(n: int) -> bool:\n",
        "    return n > 0\n",
        "fn checked(b: buffer) -> int:\n",
        "    requires positive(buffer_len(b))\n",
        "    return 0\n",
        "fn main():\n",
        "    print(0)\n",
    ));
}

#[test]
fn observation_rejects_impostor_shadow_and_method_at_call_span() {
    expect_one(
        concat!(
            "fn buffer_len(b: buffer) -> int:\n",
            "    return 0\n",
            "fn f(b: buffer) -> int:\n",
            "    ensures buffer_len(b) == 0\n",
            "    return 0\n",
        ),
        "E2013",
        "buffer_len(b)",
    );
    expect_one(
        concat!(
            "fn f(buffer_len: int, b: buffer) -> int:\n",
            "    ensures buffer_len(b) == 0\n",
            "    return 0\n",
        ),
        "E2013",
        "buffer_len(b)",
    );
    expect_one(
        concat!(
            "struct S:\n",
            "    n: int\n",
            "    fn buffer_len(self) -> int:\n",
            "        return self.n\n",
            "fn f(s: S) -> int:\n",
            "    ensures s.buffer_len() == 0\n",
            "    return 0\n",
        ),
        "E2013",
        "s.buffer_len()",
    );
}

#[test]
fn observation_rejects_allocation_mutation_len_and_to_string() {
    expect_one(
        "fn f() -> int:\n    ensures buffer_len(buffer_new()) == 0\n    return 0\n",
        "E2013",
        "buffer_new()",
    );
    expect_one(
        "fn f(mut b: buffer) -> int:\n    ensures buffer_len(b) == 0 and buffer_push(b, 65) == 0\n    return 0\n",
        "E2013",
        "buffer_push(b, 65)",
    );
    expect_one(
        "fn f(values: [int; 3]) -> int:\n    requires len(values) == 3\n    return 0\n",
        "E2013",
        "len(values)",
    );
    expect_one(
        "fn f(n: int) -> bool:\n    requires to_string(n) == \"3\"\n    return true\n",
        "E2013",
        "to_string(n)",
    );
}

#[test]
fn observation_rejects_selected_default_and_resource_construction() {
    expect_one(
        concat!(
            "fn make(n: int) -> int:\n",
            "    print(n)\n",
            "    return n\n",
            "struct S:\n",
            "    x: int = make(3)\n",
            "fn f() -> int:\n",
            "    requires S {}.x == 3\n",
            "    return 0\n",
        ),
        "E2013",
        "make(3)",
    );
    expect_one(
        concat!(
            "resource Ticket:\n",
            "    id: int\n",
            "\n",
            "    fn close(mut self):\n",
            "        print(self.id)\n",
            "\n",
            "fn f() -> int:\n",
            "    requires Ticket { id: 1 }.id == 1\n",
            "    return 0\n",
        ),
        "E2013",
        "Ticket { id: 1 }",
    );
}

#[test]
fn observation_rejects_invariant_calls_with_e2020() {
    expect_one(
        "struct S:\n    values: [int; 2]\n    invariant len(self.values) == 2\n",
        "E2020",
        "len(self.values)",
    );
    expect_one(
        concat!(
            "fn f(values: [int; 3]):\n",
            "    var i = 0\n",
            "    while i < 1:\n",
            "        invariant len(values) == 3\n",
            "        i += 1\n",
        ),
        "E2020",
        "len(values)",
    );
}

#[test]
fn observation_rejects_invalid_old_captures_with_e2019() {
    for (source, slice) in [
        (
            "fn f(b: buffer) -> int:\n    ensures old(b) == result\n    return 0\n",
            "old(b)",
        ),
        (
            "fn f() -> int:\n    ensures old(result) == 0\n    return 0\n",
            "result",
        ),
        (
            "fn f() -> buffer:\n    ensures old(buffer_len(result)) == 0\n    return buffer_new()\n",
            "result",
        ),
        (
            "fn f(b: buffer) -> int:\n    ensures old(old(buffer_len(b))) == 0\n    return 0\n",
            "old(buffer_len(b))",
        ),
        (
            "fn f(buffers: [buffer; 2]) -> int:\n    ensures old(buffer_len(buffers[0])) == 0\n    return 0\n",
            "buffers[0]",
        ),
        (
            "fn f(b: buffer) -> int:\n    ensures old(buffer_len(clone(b))) == 0\n    return 0\n",
            "clone(b)",
        ),
        (
            "fn f(values: [int; 3]) -> int:\n    ensures old(len(values)) == 0\n    return 0\n",
            "len(values)",
        ),
        (
            "fn f(b: buffer) -> int:\n    ensures old(buffer_len(mut b)) == 0\n    return 0\n",
            "mut b",
        ),
        (
            "fn f(b: buffer) -> int:\n    requires old(buffer_len(b)) == 0\n    return 0\n",
            "old(buffer_len(b))",
        ),
    ] {
        expect_one(source, "E2019", slice);
    }
}

#[test]
fn observation_rejects_wrong_type_mode_arity_and_non_bool() {
    expect_one(
        "fn f(data: string) -> int:\n    requires buffer_len(data) == 0\n    return 0\n",
        "E2005",
        "data",
    );
    expect_one(
        "fn f(bytes: buffer) -> int:\n    requires string_len(bytes) == 0\n    return 0\n",
        "E2005",
        "bytes",
    );
    expect_one(
        "fn f(b: buffer) -> int:\n    ensures old(buffer_len(b)) == 0\n    return 0\nfn g(data: string) -> int:\n    ensures old(buffer_len(data)) == 0\n    return 0\n",
        "E2005",
        "data",
    );
    expect_one(
        "fn f(b: buffer) -> int:\n    requires buffer_len(mut b) == 0\n    return 0\n",
        "E2010",
        "mut b",
    );
    expect_one(
        "fn f() -> int:\n    requires buffer_len() == 0\n    return 0\n",
        "E2010",
        "buffer_len()",
    );
    expect_one(
        "fn f(b: buffer) -> int:\n    requires buffer_len(b, b) == 0\n    return 0\n",
        "E2010",
        "buffer_len(b, b)",
    );
    expect_one(
        "fn f(b: buffer) -> int:\n    ensures buffer_len(b)\n    return 0\n",
        "E2012",
        "buffer_len(b)",
    );
}

#[test]
fn observation_rejects_unguarded_result_payload() {
    // A selector binds no payload (ADR-025), so projecting the
    // `Result` value itself into a length builtin is a plain type
    // mismatch with or without a selector.
    expect_one(
        "fn f() -> Result[int, int]:\n    ensures buffer_len(result) == 0\n    return Result.Ok(0)\n",
        "E2005",
        "result",
    );
    expect_one(
        "fn f() -> Result[int, int]:\n    ensures Result.Ok: buffer_len(result) == 0\n    return Result.Ok(0)\n",
        "E2005",
        "result",
    );
}

#[test]
fn observation_does_not_widen_checked_helpers() {
    expect_one(
        "fn sneaky(n: int) -> bool:\n    return len([n]) == 1\nfn f() -> int:\n    requires sneaky(1)\n    return 0\n",
        "E2013",
        "sneaky(1)",
    );
    expect_one(
        "fn small(b: buffer) -> bool:\n    return buffer_len(b) == 0\nfn f(b: buffer) -> int:\n    requires small(b)\n    return 0\n",
        "E2013",
        "small(b)",
    );
}

#[test]
fn observation_rejects_generic_parameter_and_strengthened_requires() {
    // A generic parameter's type is not established at the
    // definition, so its length is not a fixed generic clause.
    let generic = "fn f[T](x: T) -> int:\n    ensures buffer_len(x) == 0\n    return 0\n";
    assert_eq!(codes(generic), ["E2032"], "{:?}", errors(generic));

    // An implementation may not strengthen an inherited length
    // precondition (renamed parameters still normalize by
    // position, so only the changed operator is rejected).
    let strengthened = concat!(
        "trait Measured:\n",
        "    fn measure(self, data: buffer) -> int\n",
        "        requires buffer_len(data) >= 0\n",
        "struct Bag:\n",
        "    n: int\n",
        "impl Measured for Bag:\n",
        "    fn measure(self, payload: buffer) -> int:\n",
        "        requires buffer_len(payload) > 0\n",
        "        return 0\n",
        "fn main():\n",
        "    print(0)\n",
    );
    assert_eq!(
        codes(strengthened),
        ["E2029"],
        "{:?}",
        errors(strengthened)
    );
}
