//! Checked predicate helper tests (P3.19, ADR-024 section C): which
//! same-module free functions may be called from `requires`/`ensures`,
//! structure/resource and loop invariants (including selected field
//! defaults), by resolved identity and with the usual `E2013`/`E2020`/
//! `E2019` precedence for everything else.

use yom_diagnostics::Diagnostic;
use yom_lexer::lex;
use yom_parser::parse;
use yom_resolve::resolve_module;
use yom_source::{SourceFile, SourceId};
use yom_types::check_module;

/// Runs lex -> parse -> resolve -> check, asserting the pipeline up to
/// type checking is clean (every source here is), and returning the
/// type-checker diagnostics in order.
fn check_diagnostics(source: &str) -> Vec<Diagnostic> {
    let file = SourceFile::new(SourceId::from_index(0), "test.yom", source);
    let lexed = lex(&file);
    assert!(
        lexed.diagnostics.is_empty(),
        "{:?}\n{source}",
        lexed.diagnostics
    );
    let parsed = parse(&lexed.tokens);
    assert!(
        parsed.diagnostics.is_empty(),
        "{:?}\n{source}",
        parsed.diagnostics
    );
    let resolved = resolve_module(&parsed.module);
    assert!(
        resolved.diagnostics.is_empty(),
        "{:?}\n{source}",
        resolved.diagnostics
    );
    check_module(&parsed.module, &resolved.resolution).diagnostics
}

fn codes(source: &str) -> Vec<String> {
    check_diagnostics(source)
        .iter()
        .map(|diagnostic| diagnostic.code.as_str().to_owned())
        .collect()
}

fn expect_clean(source: &str) {
    let diagnostics = check_diagnostics(source);
    assert!(
        diagnostics.is_empty(),
        "expected clean, got {diagnostics:?}\n{source}"
    );
}

fn span_text(source: &str, diagnostic: &Diagnostic) -> String {
    let span = diagnostic.span.expect("diagnostic carries a span");
    source[span.start()..span.end()].to_owned()
}

/// Asserts exactly one diagnostic with `code` whose span is `text`.
fn expect_single(source: &str, code: &str, text: &str) {
    let diagnostics = check_diagnostics(source);
    assert_eq!(
        diagnostics.len(),
        1,
        "expected one diagnostic, got {diagnostics:?}\n{source}"
    );
    assert_eq!(diagnostics[0].code.as_str(), code, "{diagnostics:?}");
    assert_eq!(span_text(source, &diagnostics[0]), text, "{diagnostics:?}");
}

#[test]
fn eligible_helpers_are_accepted_before_their_definition() {
    // The helper is defined after every use; eligibility is computed
    // from the resolved declarations, not checkout order.
    expect_clean(concat!(
        "fn check(x: int) -> int:\n",
        "    requires positive(x)\n",
        "    ensures positive(result)\n",
        "    return x\n",
        "\n",
        "fn positive(x: int) -> bool:\n",
        "    return x > 0\n",
        "\n",
        "fn main():\n",
        "    print(check(7))\n",
    ));
    // `true and helper(x)` and two calls, the shapes the old blanket
    // rejection covered at checker level (see the ineligible control
    // in `contracts.rs`).
    expect_clean(concat!(
        "fn bad(x: int) -> int:\n",
        "    requires true and positive(x)\n",
        "    return x\n",
        "\n",
        "fn positive(x: int) -> bool:\n",
        "    return x > 0\n",
        "\n",
        "fn main():\n",
        "    print(bad(1))\n",
    ));
    expect_clean(concat!(
        "fn bad(x: int) -> int:\n",
        "    requires positive(x) and positive(x + 1)\n",
        "    return x\n",
        "\n",
        "fn positive(x: int) -> bool:\n",
        "    return x > 0\n",
        "\n",
        "fn main():\n",
        "    print(bad(1))\n",
    ));
}

#[test]
fn eligible_helper_shapes_cover_zero_args_bool_params_and_combinations() {
    // Zero-argument helper returning a literal alone.
    expect_clean(concat!(
        "fn g() -> bool:\n",
        "    return true\n",
        "\n",
        "fn f() -> bool:\n",
        "    requires g()\n",
        "    return true\n",
        "\n",
        "fn main():\n",
        "    print(1)\n",
    ));
    // Bool parameters, `not`/`and`/`or` and scalar comparisons.
    expect_clean(concat!(
        "fn ready(flag: bool, level: int) -> bool:\n",
        "    return flag and not (level < 0) or level == 7\n",
        "\n",
        "fn f(flag: bool, x: int) -> bool:\n",
        "    requires ready(flag, x)\n",
        "    return true\n",
        "\n",
        "fn main():\n",
        "    print(1)\n",
    ));
    // Nested caller arguments: arithmetic and projections in the
    // argument are ordinary predicate expressions, recursively
    // purity-checked but otherwise unrestricted.
    expect_clean(concat!(
        "struct Measure:\n",
        "    x: int\n",
        "\n",
        "fn f(x: int, m: Measure) -> bool:\n",
        "    requires positive(x + 1) and positive(m.x)\n",
        "    return true\n",
        "\n",
        "fn positive(x: int) -> bool:\n",
        "    return x > 0\n",
        "\n",
        "fn main():\n",
        "    print(1)\n",
    ));
}

#[test]
fn eligible_helpers_apply_in_struct_resource_and_loop_invariants() {
    expect_clean(concat!(
        "struct Measure:\n",
        "    x: int\n",
        "    invariant positive(self.x)\n",
        "\n",
        "fn positive(x: int) -> bool:\n",
        "    return x > 0\n",
        "\n",
        "fn main():\n",
        "    let m = Measure { x: 7 }\n",
        "    print(m.x)\n",
    ));
    // Resource invariants (P3.17) admit the same helpers.
    expect_clean(concat!(
        "resource Ticket:\n",
        "    id: int\n",
        "    invariant positive(self.id)\n",
        "\n",
        "    fn close(mut self):\n",
        "        print(self.id)\n",
        "\n",
        "fn positive(x: int) -> bool:\n",
        "    return x > 0\n",
        "\n",
        "fn main():\n",
        "    let t = Ticket { id: 7 }\n",
        "    print(t.id)\n",
    ));
    // Loop invariants admit them too.
    expect_clean(concat!(
        "fn positive(x: int) -> bool:\n",
        "    return x > 0\n",
        "\n",
        "fn main():\n",
        "    var i = 0\n",
        "    while i < 1:\n",
        "        invariant positive(7 - i)\n",
        "        i += 1\n",
    ));
    // `old(...)` inside a helper argument stays a normal scalar
    // capture in `ensures`; the helper call itself is outside `old`.
    expect_clean(concat!(
        "fn bump(x: int) -> int:\n",
        "    ensures positive(result - old(x))\n",
        "    return x + 1\n",
        "\n",
        "fn positive(x: int) -> bool:\n",
        "    return x > 0\n",
        "\n",
        "fn main():\n",
        "    print(bump(7))\n",
    ));
}

#[test]
fn selected_defaults_may_call_helpers_and_overridden_defaults_are_not_inspected() {
    // Selected default calling an eligible helper: pure.
    expect_clean(concat!(
        "struct Flag:\n",
        "    ok: bool = positive(7)\n",
        "    n: int\n",
        "\n",
        "fn f() -> bool:\n",
        "    requires Flag { n: 1 }.ok\n",
        "    return true\n",
        "\n",
        "fn positive(x: int) -> bool:\n",
        "    return x > 0\n",
        "\n",
        "fn main():\n",
        "    print(1)\n",
    ));
    // The same predicate selecting an ineligible effectful default
    // fails at the call inside the default declaration.
    let source = concat!(
        "fn effect() -> bool:\n",
        "    print(42)\n",
        "    return true\n",
        "\n",
        "struct Flag:\n",
        "    ok: bool = effect()\n",
        "    n: int\n",
        "\n",
        "fn f() -> bool:\n",
        "    requires Flag { n: 1 }.ok\n",
        "    return true\n",
        "\n",
        "fn main():\n",
        "    print(1)\n",
    );
    expect_single(source, "E2013", "effect()");
    // Overriding the field selects no default, so the impure default
    // is never inspected.
    expect_clean(concat!(
        "fn effect() -> bool:\n",
        "    print(42)\n",
        "    return true\n",
        "\n",
        "struct Flag:\n",
        "    ok: bool = effect()\n",
        "    n: int\n",
        "\n",
        "fn f() -> bool:\n",
        "    requires Flag { ok: true, n: 1 }.ok\n",
        "    return true\n",
        "\n",
        "fn main():\n",
        "    print(1)\n",
    ));
}

#[test]
fn ineligible_helpers_are_rejected_at_the_use_site() {
    // Each source defines one ineligible helper first (its own body
    // checks cleanly) and then uses it in `requires`; the single
    // diagnostic is `E2013` at the whole call in the clause.
    let cases: [(&str, &str, &str); 11] = [
        (
            "extra-let",
            concat!(
                "fn h(x: int) -> bool:\n",
                "    let y = x\n",
                "    return x > 0\n",
            ),
            "h(x)",
        ),
        (
            "extra-assert-after-return",
            concat!(
                "fn h(x: int) -> bool:\n",
                "    return x > 0\n",
                "    assert x > 0\n",
            ),
            "h(x)",
        ),
        (
            "arithmetic",
            concat!("fn h(x: int) -> bool:\n", "    return x + 0 > 0\n"),
            "h(x)",
        ),
        (
            "nested-call",
            concat!(
                "fn other(x: int) -> bool:\n",
                "    return x > 0\n",
                "\n",
                "fn h(x: int) -> bool:\n",
                "    return other(x)\n",
            ),
            "h(x)",
        ),
        (
            "recursive",
            concat!("fn h(x: int) -> bool:\n", "    return h(x)\n"),
            "h(x)",
        ),
        (
            "looping",
            concat!(
                "fn h(x: int) -> bool:\n",
                "    while x > 0:\n",
                "        break\n",
                "    return x > 0\n",
            ),
            "h(x)",
        ),
        (
            "effectful",
            concat!(
                "fn h(x: int) -> bool:\n",
                "    print(x)\n",
                "    return x > 0\n",
            ),
            "h(x)",
        ),
        (
            "contract-bearing",
            concat!(
                "fn h(x: int) -> bool:\n",
                "    requires x > 0\n",
                "    return x > 0\n",
            ),
            "h(x)",
        ),
        (
            "mut-param",
            concat!("fn h(mut x: int) -> bool:\n", "    return x > 0\n"),
            "h(x)",
        ),
        (
            "take-param",
            concat!("fn h(take x: int) -> bool:\n", "    return x > 0\n"),
            "h(x)",
        ),
        (
            "int-return",
            concat!("fn h(x: int) -> int:\n", "    return x\n\n"),
            "h(x)",
        ),
    ];
    for (label, helper, call) in cases {
        let caller = if call == "h(x) == 0" {
            "fn bad(x: int) -> int:\n    requires h(x) == 0\n    return x\n"
        } else {
            "fn bad(x: int) -> int:\n    requires h(x)\n    return x\n"
        };
        let source = format!("{helper}\n{caller}\nfn main():\n    print(1)\n");
        let diagnostics = check_diagnostics(&source);
        assert_eq!(diagnostics.len(), 1, "{label}: {diagnostics:?}\n{source}");
        assert_eq!(
            diagnostics[0].code.as_str(),
            "E2013",
            "{label}: {diagnostics:?}"
        );
        assert_eq!(span_text(&source, &diagnostics[0]), call, "{label}");
        assert!(
            diagnostics[0].message.contains("calls are not allowed")
                && diagnostics[0]
                    .message
                    .contains("only checked predicate helpers"),
            "{label}: {}",
            diagnostics[0].message
        );
    }
}

#[test]
fn mutually_recursive_and_unreachable_impurity_stay_ineligible() {
    // Mutual recursion: neither body is a call-free whitelist return.
    let mutual = concat!(
        "fn a(x: int) -> bool:\n",
        "    return b(x)\n",
        "\n",
        "fn b(x: int) -> bool:\n",
        "    return a(x)\n",
        "\n",
        "fn bad(x: int) -> int:\n",
        "    requires a(x)\n",
        "    return x\n",
        "\n",
        "fn main():\n",
        "    print(1)\n",
    );
    expect_single(mutual, "E2013", "a(x)");

    // An impure operand behind `or` is inspected even though it is
    // unreachable when the left side is true.
    let unreachable = concat!(
        "fn bad_call() -> bool:\n",
        "    print(1)\n",
        "    return true\n",
        "\n",
        "fn h(x: int) -> bool:\n",
        "    return true or bad_call()\n",
        "\n",
        "fn bad(x: int) -> int:\n",
        "    requires h(x)\n",
        "    return x\n",
        "\n",
        "fn main():\n",
        "    print(1)\n",
    );
    expect_single(unreachable, "E2013", "h(x)");

    // The same helper shape in an invariant is E2020.
    let invariant = concat!(
        "fn bad_call() -> bool:\n",
        "    print(1)\n",
        "    return true\n",
        "\n",
        "fn h(x: int) -> bool:\n",
        "    return true or bad_call()\n",
        "\n",
        "struct S:\n",
        "    x: int\n",
        "    invariant h(self.x)\n",
        "\n",
        "fn main():\n",
        "    print(1)\n",
    );
    expect_single(invariant, "E2020", "h(self.x)");
}

#[test]
fn methods_and_other_param_shapes_are_never_helpers() {
    // A method with an eligible-looking body is still a method call.
    let method = concat!(
        "struct S:\n",
        "    x: int\n",
        "\n",
        "    fn check(self, v: int) -> bool:\n",
        "        return v > 0\n",
        "\n",
        "fn f(s: S) -> bool:\n",
        "    requires s.check(s.x)\n",
        "    return true\n",
        "\n",
        "fn main():\n",
        "    print(1)\n",
    );
    expect_single(method, "E2013", "s.check(s.x)");

    // A string parameter disqualifies even a `return true` body.
    let string_param = concat!(
        "fn h(s: string) -> bool:\n",
        "    return true\n",
        "\n",
        "fn bad(s: string) -> bool:\n",
        "    requires h(s)\n",
        "    return true\n",
        "\n",
        "fn main():\n",
        "    print(1)\n",
    );
    expect_single(string_param, "E2013", "h(s)");

    // A parameter (or local) shadowing the helper name is not the
    // helper: identity, not spelling, decides.
    let shadowed = concat!(
        "fn positive(x: int) -> bool:\n",
        "    return x > 0\n",
        "\n",
        "\n",
        "fn f(positive: int, x: int) -> bool:\n",
        "    requires positive(x)\n",
        "    return true\n",
        "\n",
        "fn main():\n",
        "    print(1)\n",
    );
    expect_single(shadowed, "E2013", "positive(x)");
}

#[test]
fn ill_typed_helper_bodies_cannot_qualify_and_are_not_duplicated() {
    // `return x` is int where bool is required: the ordinary body
    // check reports it once (E2005), the silent eligibility pass must
    // not duplicate it, and the use is still E2013.
    let source = concat!(
        "fn broken(x: int) -> bool:\n",
        "    return x\n",
        "\n",
        "fn bad(x: int) -> int:\n",
        "    requires broken(x)\n",
        "    return x\n",
        "\n",
        "fn main():\n",
        "    print(1)\n",
    );
    let diagnostics = check_diagnostics(source);
    let found: Vec<&str> = diagnostics.iter().map(|d| d.code.as_str()).collect();
    assert_eq!(found, ["E2005", "E2013"], "{diagnostics:?}");
    assert_eq!(span_text(source, &diagnostics[1]), "broken(x)");
}

#[test]
fn hidden_impure_arguments_fail_at_the_underlying_site() {
    let source = concat!(
        "fn effect() -> int:\n",
        "    print(42)\n",
        "    return 1\n",
        "\n",
        "fn positive(x: int) -> bool:\n",
        "    return x > 0\n",
        "\n",
        "\n",
        "fn bad() -> bool:\n",
        "    requires positive(effect())\n",
        "    return true\n",
        "\n",
        "fn main():\n",
        "    print(1)\n",
    );
    expect_single(source, "E2013", "effect()");
}

#[test]
fn old_captures_never_admit_helper_calls() {
    // Even an eligible helper call directly inside `old(...)` keeps
    // the E2019 capture diagnostic, never a purity conversion.
    let source = concat!(
        "fn positive(x: int) -> bool:\n",
        "    return x > 0\n",
        "\n",
        "\n",
        "fn f(x: int) -> bool:\n",
        "    ensures old(positive(x))\n",
        "    return true\n",
        "\n",
        "fn main():\n",
        "    print(1)\n",
    );
    assert_eq!(codes(source), ["E2019"]);
}

#[test]
fn helper_call_arguments_still_use_normal_type_rules() {
    // A `mut` wrapper around an argument to a read-only helper
    // parameter is the ordinary call-argument error, not a purity
    // error: eligibility never bypasses normal checking.
    let source = concat!(
        "fn positive(x: int) -> bool:\n",
        "    return x > 0\n",
        "\n",
        "\n",
        "fn f(x: int) -> bool:\n",
        "    requires positive(mut x)\n",
        "    return true\n",
        "\n",
        "fn main():\n",
        "    print(1)\n",
    );
    let found = codes(source);
    assert!(
        found.contains(&"E2010".to_owned()) && !found.contains(&"E2013".to_owned()),
        "expected E2010 without E2013, got {found:?}"
    );
}
