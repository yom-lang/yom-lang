//! Phase 3 parameter ownership mode tests (P3.01): `x: T` reads,
//! `mut x: T` exclusively borrows, `take x: T` owns; explicit `mut`/
//! `move` call arguments must match, name mutable/owned bindings, and
//! never overlap on the same root within one call.

use yom_diagnostics::DiagnosticCode;
use yom_lexer::lex;
use yom_parser::parse;
use yom_resolve::resolve_module;
use yom_source::{SourceFile, SourceId};
use yom_types::check_module;

fn check(source: &str) -> Vec<String> {
    let file = SourceFile::new(SourceId::from_index(0), "phase3.yom", source);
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
    checked
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str().to_owned())
        .collect()
}

fn src(parts: &[&str]) -> String {
    parts.concat()
}

fn check_full(source: &str) -> Vec<yom_diagnostics::Diagnostic> {
    let file = SourceFile::new(SourceId::from_index(0), "phase3.yom", source);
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
    check_module(&parsed.module, &resolved.resolution).diagnostics
}

fn span_text<'a>(source: &'a str, diagnostic: &yom_diagnostics::Diagnostic) -> &'a str {
    let span = diagnostic.span.expect("diagnostic span");
    &source[span.start()..span.end()]
}

fn related_text<'a>(source: &'a str, diagnostic: &yom_diagnostics::Diagnostic) -> &'a str {
    let span = diagnostic.related[0].span.expect("related span");
    &source[span.start()..span.end()]
}

fn expect_clean(source: &str) {
    let codes = check(source);
    assert!(codes.is_empty(), "expected clean check, got {codes:?}");
}

fn expect_codes(source: &str, expected: &[&str]) {
    let codes = check(source);
    let expected: Vec<String> = expected.iter().map(|code| code.to_string()).collect();
    assert_eq!(codes, expected, "source:\n{source}");
}

const PRELUDE: &str = concat!(
    "struct Account:\n",
    "    balance: int\n",
    "fn deposit(mut account: Account, amount: int):\n",
    "    account.balance += amount\n",
    "fn increment(mut n: int):\n",
    "    n += 1\n",
    "fn read_twice(s: string):\n",
    "    print(s)\n",
    "    print(s)\n",
    "fn consume(take message: string):\n",
    "    print(message)\n",
    "fn take_int(take n: int) -> int:\n",
    "    return n\n",
);

#[test]
fn valid_modes_and_forwarding_check_cleanly() {
    expect_clean(&src(&[
        PRELUDE,
        "fn forward_mut(mut n: int):\n",
        "    increment(mut n)\n",
        "    increment(mut n)\n",
        "fn forward_take(take s: string):\n",
        "    consume(move s)\n",
        "fn forward_read(s: string):\n",
        "    read_twice(s)\n",
        "fn pass_through(take s: string) -> string:\n",
        "    return s\n",
        "fn store_taken(take a: Account) -> Account:\n",
        "    return a\n",
        "fn main():\n",
        "    var account = Account { balance: 100 }\n",
        "    deposit(mut account, 50)\n",
        "    var n = 2\n",
        "    increment(mut n)\n",
        "    let message = \"Yom\"\n",
        "    read_twice(message)\n",
        "    read_twice(message)\n",
        "    let taken = pass_through(move message)\n",
        "    print(taken)\n",
        "    var m = 1\n",
        "    print(take_int(move m))\n",
    ]));
}

#[test]
fn method_mut_parameters_and_receivers_check_cleanly() {
    expect_clean(concat!(
        "struct Counter:\n",
        "    n: int\n",
        "    fn add(mut self, mut amount: int):\n",
        "        amount += 1\n",
        "        self.n += amount\n",
        "    fn bump_twice(mut self):\n",
        "        self.add_again()\n",
        "    fn add_again(mut self):\n",
        "        self.n += 2\n",
        "fn main():\n",
        "    var c = Counter { n: 0 }\n",
        "    var x = 10\n",
        "    c.add(mut x)\n",
        "    c.bump_twice()\n",
        "    print(c.n)\n",
        "    print(x)\n",
    ));
}

#[test]
fn disjoint_and_repeated_reads_check_cleanly() {
    expect_clean(&src(&[
        PRELUDE,
        "fn bump_both(mut a: int, mut b: int):\n",
        "    a += 1\n",
        "    b += 2\n",
        "fn read_pair(a: string, b: string):\n",
        "    print(a)\n",
        "    print(b)\n",
        "fn main():\n",
        "    var x = 1\n",
        "    var y = 2\n",
        "    bump_both(mut x, mut y)\n",
        "    increment(mut x)\n",
        "    let s = \"hi\"\n",
        "    read_pair(s, s)\n",
        "    read_twice(s)\n",
    ]));
}

#[test]
fn nested_calls_with_distinct_roots_check_cleanly() {
    expect_clean(&src(&[
        PRELUDE,
        "fn twice(mut n: int) -> int:\n",
        "    increment(mut n)\n",
        "    return n\n",
        "fn main():\n",
        "    var n = 1\n",
        "    var m = 10\n",
        "    print(twice(mut n) + twice(mut m))\n",
        "    print(n)\n",
        "    print(m)\n",
    ]));
}

#[test]
fn missing_extra_and_wrong_modifiers_are_e2010() {
    // Missing `mut`.
    expect_codes(
        &src(&[
            PRELUDE,
            "fn main():\n",
            "    var account = Account { balance: 1 }\n",
            "    deposit(account, 1)\n",
        ]),
        &["E2010"],
    );
    // Missing `move`.
    expect_codes(
        &src(&[
            PRELUDE,
            "fn main():\n",
            "    let s = \"x\"\n",
            "    consume(s)\n",
        ]),
        &["E2010"],
    );
    // Extra `mut` on a read parameter.
    expect_codes(
        &src(&[
            PRELUDE,
            "fn main():\n",
            "    var s = \"x\"\n",
            "    read_twice(mut s)\n",
        ]),
        &["E2010"],
    );
    // Extra `move` on a read parameter.
    expect_codes(
        &src(&[
            PRELUDE,
            "fn main():\n",
            "    var s = \"x\"\n",
            "    read_twice(move s)\n",
        ]),
        &["E2010"],
    );
    // Wrong modifier: `move` where `mut` is required.
    expect_codes(
        &src(&[
            PRELUDE,
            "fn main():\n",
            "    var account = Account { balance: 1 }\n",
            "    deposit(move account, 1)\n",
        ]),
        &["E2010"],
    );
    // Wrong modifier: `mut` where `move` is required.
    expect_codes(
        &src(&[
            PRELUDE,
            "fn main():\n",
            "    var s = \"x\"\n",
            "    consume(mut s)\n",
        ]),
        &["E2010"],
    );
    // Modifiers on builtin arguments.
    expect_codes(
        "fn main():\n    var s = \"x\"\n    print(mut s)\n",
        &["E2010"],
    );
    expect_codes(
        "fn main():\n    var s = \"x\"\n    print(move s)\n",
        &["E2010"],
    );
}

#[test]
fn mut_requires_a_mutable_binding() {
    // Immutable local.
    expect_codes(
        &src(&[
            PRELUDE,
            "fn main():\n",
            "    let n = 1\n",
            "    increment(mut n)\n",
        ]),
        &["E2004"],
    );
    // Read-only parameter forwarded as `mut`.
    expect_codes(
        &src(&[
            PRELUDE,
            "fn f(n: int):\n",
            "    increment(mut n)\n",
            "fn main():\n",
            "    var n = 1\n",
            "    f(n)\n",
        ]),
        &["E2004"],
    );
    // An owned `take` parameter is an immutable binding (like `let`),
    // so it cannot be forwarded as `mut` either.
    expect_codes(
        &src(&[
            PRELUDE,
            "fn replace(mut s: string):\n",
            "    s = \"new\"\n",
            "fn f(take s: string):\n",
            "    replace(mut s)\n",
            "fn main():\n",
            "    let s = \"x\"\n",
            "    f(move s)\n",
        ]),
        &["E2004"],
    );
}

#[test]
fn move_requires_an_owned_binding() {
    // Read parameter cannot be moved out of.
    expect_codes(
        &src(&[
            PRELUDE,
            "fn f(s: string):\n",
            "    consume(move s)\n",
            "fn main():\n",
            "    let s = \"x\"\n",
            "    f(s)\n",
        ]),
        &["E2001"],
    );
    // `mut` parameter is borrowed, so it cannot be moved out of either.
    expect_codes(
        &src(&[
            PRELUDE,
            "fn f(mut s: string):\n",
            "    consume(move s)\n",
            "fn main():\n",
            "    var s = \"x\"\n",
            "    f(mut s)\n",
        ]),
        &["E2001"],
    );
    // Partial move through a field.
    expect_codes(
        concat!(
            "struct Inner:\n",
            "    s: string\n",
            "fn consume(take s: string):\n",
            "    print(s)\n",
            "fn main():\n",
            "    var holder = Inner { s: \"x\" }\n",
            "    consume(move holder.s)\n",
        ),
        &["E2001"],
    );
    // Arbitrary move expression.
    expect_codes(
        &src(&[
            PRELUDE,
            "fn main():\n",
            "    var s = \"x\"\n",
            "    consume(move s + \"y\")\n",
        ]),
        &["E2001"],
    );
    // `mut` on a projection is not a named binding.
    expect_codes(
        &src(&[
            PRELUDE,
            "struct Outer:\n",
            "    account: Account\n",
            "fn main():\n",
            "    var o = Outer { account: Account { balance: 1 } }\n",
            "    deposit(mut o.account, 1)\n",
        ]),
        &["E2010"],
    );
}

#[test]
fn same_root_mode_conflicts_are_e2021_in_both_orders() {
    let prelude = concat!(
        "fn pair(mut a: int, b: int):\n",
        "    a += b\n",
        "fn pair_read_first(a: int, mut b: int):\n",
        "    b += a\n",
        "fn pair_mut_mut(mut a: int, mut b: int):\n",
        "    a += b\n",
        "fn pair_take_read(take a: string, b: string):\n",
        "    print(a)\n",
        "    print(b)\n",
        "fn pair_read_take(a: string, take b: string):\n",
        "    print(a)\n",
        "    print(b)\n",
        "fn pair_take_take(take a: string, take b: string):\n",
        "    print(a)\n",
        "    print(b)\n",
    );
    for (call, binding) in [
        ("    pair(mut x, x)\n", "    var x = 1\n"),
        ("    pair_read_first(x, mut x)\n", "    var x = 1\n"),
        ("    pair_mut_mut(mut x, mut x)\n", "    var x = 1\n"),
    ] {
        expect_codes(&format!("{prelude}fn main():\n{binding}{call}"), &["E2021"]);
    }
    for (call, binding) in [
        ("    pair_take_read(move s, s)\n", "    let s = \"x\"\n"),
        ("    pair_read_take(s, move s)\n", "    let s = \"x\"\n"),
        (
            "    pair_take_take(move s, move s)\n",
            "    let s = \"x\"\n",
        ),
    ] {
        expect_codes(&format!("{prelude}fn main():\n{binding}{call}"), &["E2021"]);
    }
}

#[test]
fn receiver_plain_name_conflicts_are_e2021() {
    let prelude = concat!(
        "struct Outer:\n",
        "    n: int\n",
        "    fn replace(mut self, other: Outer) -> int:\n",
        "        self.n = other.n\n",
        "        return self.n\n",
        "    fn poke(mut self, mut other: Outer) -> int:\n",
        "        other.n += 1\n",
        "        return other.n\n",
        "    fn look(self, mut other: Outer) -> int:\n",
        "        other.n += 1\n",
        "        return other.n\n",
        "    fn read_both(self, other: Outer) -> int:\n",
        "        return self.n + other.n\n",
    );
    // Mutating receiver plus plain read of the same root.
    expect_codes(
        &format!("{prelude}fn main():\n    var o = Outer {{ n: 1 }}\n    print(o.replace(o))\n"),
        &["E2021"],
    );
    // Mutating receiver plus `mut` argument on the same root.
    expect_codes(
        &format!("{prelude}fn main():\n    var o = Outer {{ n: 1 }}\n    print(o.poke(mut o))\n"),
        &["E2021"],
    );
    // Read receiver plus `mut` argument on the same root.
    expect_codes(
        &format!("{prelude}fn main():\n    var o = Outer {{ n: 1 }}\n    print(o.look(mut o))\n"),
        &["E2021"],
    );
    // Controls: disjoint roots, read/read on one root, and a scalar
    // projection of the receiver root (a completed copy, P2.26).
    expect_clean(&format!(
        "{prelude}fn main():\n    var o = Outer {{ n: 1 }}\n    var p = Outer {{ n: 2 }}\n    print(o.replace(p))\n    print(o.read_both(o))\n    print(o.replace(clone(o)))\n"
    ));
}

#[test]
fn nested_mut_call_against_held_projection_is_e2021() {
    let prelude = concat!(
        "struct Inner:\n",
        "    n: int\n",
        "struct Outer:\n",
        "    inner: Inner\n",
        "fn touch(mut o: Outer) -> int:\n",
        "    o.inner.n += 1\n",
        "    return o.inner.n\n",
        "fn read_pair(other: Inner, n: int) -> int:\n",
        "    return other.n + n\n",
    );
    // The earlier handle projection stays live while the nested call
    // mutates its root through an explicit `mut` argument.
    expect_codes(
        &format!(
            "{prelude}fn main():\n    var o = Outer {{ inner: Inner {{ n: 1 }} }}\n    print(read_pair(o.inner, touch(mut o)))\n"
        ),
        &["E2021"],
    );
    // Reverse order is sequential: the mutating call completes before
    // the projection is evaluated, so this form is clean.
    expect_clean(&format!(
        "{prelude}fn combined(n: int, other: Inner) -> int:\n    return n + other.n\nfn main():\n    var o = Outer {{ inner: Inner {{ n: 1 }} }}\n    print(combined(touch(mut o), o.inner))\n"
    ));
}

#[test]
fn protected_invariant_mutation_through_mut_parameter_is_e2018() {
    expect_codes(
        concat!(
            "struct Account:\n",
            "    balance: int\n",
            "    invariant self.balance >= 0\n",
            "fn evil(mut a: Account):\n",
            "    a.balance = -1\n",
            "fn main():\n",
            "    var a = Account { balance: 1 }\n",
            "    evil(mut a)\n",
        ),
        &["E2018"],
    );
    // The checked boundary remains the method itself.
    expect_clean(concat!(
        "struct Account:\n",
        "    balance: int\n",
        "    invariant self.balance >= 0\n",
        "    fn set(mut self, v: int):\n",
        "        self.balance = v\n",
        "fn main():\n",
        "    var a = Account { balance: 1 }\n",
        "    a.set(2)\n",
        "    print(a.balance)\n",
    ));
}

#[test]
fn old_and_ensures_observe_mut_parameters() {
    expect_clean(concat!(
        "fn bump(mut n: int):\n",
        "    ensures n == old(n) + 1\n",
        "    n += 1\n",
        "fn main():\n",
        "    var n = 2\n",
        "    bump(mut n)\n",
        "    print(n)\n",
    ));
    // Contracts remain pure: calls (with any argument modes) are E2013.
    let codes = check(&src(&[
        PRELUDE,
        "fn f(mut n: int):\n",
        "    requires increment(mut n) == 0\n",
        "    n += 1\n",
        "fn main():\n",
        "    var n = 1\n",
        "    f(mut n)\n",
    ]));
    assert!(
        codes.contains(&DiagnosticCode::CONTRACT_NOT_PURE.as_str().to_owned()),
        "expected E2013 in {codes:?}"
    );
}

#[test]
fn conflict_diagnostics_carry_exact_spans_and_messages() {
    // Direct same-call conflict: primary span is the later operand,
    // related span is the earlier `mut` operand.
    let source = concat!(
        "fn pair(mut a: int, b: int):\n",
        "    a += b\n",
        "fn main():\n",
        "    var x = 1\n",
        "    pair(mut x, x)\n",
    );
    let diagnostics = check_full(source);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    let diagnostic = &diagnostics[0];
    assert_eq!(diagnostic.code, DiagnosticCode::CONFLICTING_BORROW);
    assert_eq!(span_text(source, diagnostic), "x");
    assert_eq!(related_text(source, diagnostic), "mut x");
    assert!(
        diagnostic.message.contains("still in use"),
        "{}",
        diagnostic.message
    );

    // Nested conflict: primary span is the nested mutating call,
    // related span is the earlier held operand.
    let source = concat!(
        "fn replace(mut s: string) -> int:\n",
        "    s = \"new\"\n",
        "    return string_len(s)\n",
        "fn pair_s(a: string, b: int):\n",
        "    print(a)\n",
        "    print(b)\n",
        "fn main():\n",
        "    var s = \"old\"\n",
        "    pair_s(s, replace(mut s))\n",
    );
    let diagnostics = check_full(source);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    let diagnostic = &diagnostics[0];
    assert_eq!(diagnostic.code, DiagnosticCode::CONFLICTING_BORROW);
    assert_eq!(span_text(source, diagnostic), "replace(mut s)");
    assert_eq!(related_text(source, diagnostic), "s");
}

#[test]
fn invalid_builtin_signature_does_not_cascade_e2021() {
    let source = "fn main():\n    var x = 1\n    print(mut x, x)\n";
    let diagnostics = check_full(source);
    assert!(
        diagnostics
            .iter()
            .all(|diagnostic| diagnostic.code != DiagnosticCode::CONFLICTING_BORROW),
        "builtin signature errors must not cascade E2021: {diagnostics:?}"
    );
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::INVALID_CALL
                && span_text(source, diagnostic) == "mut x"),
        "expected E2010 at `mut x`: {diagnostics:?}"
    );
}

#[test]
fn method_argument_modifiers_are_checked_with_spans() {
    let prelude = concat!(
        "struct Counter:\n",
        "    n: int\n",
        "    fn add(mut self, mut amount: int):\n",
        "        self.n += amount\n",
    );
    // Missing `mut` on a method parameter.
    let source = format!(
        "{prelude}fn main():\n    var c = Counter {{ n: 0 }}\n    var x = 1\n    c.add(x)\n"
    );
    let diagnostics = check_full(&source);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!(diagnostics[0].code, DiagnosticCode::INVALID_CALL);
    assert_eq!(span_text(&source, &diagnostics[0]), "x");
    // Wrong modifier (`move` where `mut` is required).
    let source = format!(
        "{prelude}fn main():\n    var c = Counter {{ n: 0 }}\n    var x = 1\n    c.add(move x)\n"
    );
    let diagnostics = check_full(&source);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!(diagnostics[0].code, DiagnosticCode::INVALID_CALL);
    assert_eq!(span_text(&source, &diagnostics[0]), "move x");
}

#[test]
fn mut_self_forwarding_is_e2004_at_the_argument() {
    let source = concat!(
        "struct Inner:\n",
        "    n: int\n",
        "    fn reset_via(mut self):\n",
        "        reset(mut self)\n",
        "fn reset(mut x: Inner):\n",
        "    x = Inner { n: 0 }\n",
        "fn main():\n",
        "    var i = Inner { n: 1 }\n",
        "    i.reset_via()\n",
    );
    let diagnostics = check_full(source);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    let diagnostic = &diagnostics[0];
    assert_eq!(diagnostic.code, DiagnosticCode::IMMUTABLE_ASSIGNMENT);
    assert_eq!(span_text(source, diagnostic), "mut self");
    assert!(
        diagnostic.message.contains("not replacing `self`"),
        "{}",
        diagnostic.message
    );
}

#[test]
fn partial_index_move_is_e2001() {
    expect_codes(
        concat!(
            "fn consume(take s: string):\n",
            "    print(s)\n",
            "fn main():\n",
            "    var xs = [\"a\", \"b\"]\n",
            "    consume(move xs[0])\n",
        ),
        &["E2001"],
    );
}

#[test]
fn completed_scalar_reads_are_clean_against_nested_mutation() {
    // The snapshot rule (ADR-009): a completed scalar read may precede
    // a nested `mut` call on the same binding in evaluation order.
    expect_clean(concat!(
        "fn bump(mut n: int) -> int:\n",
        "    n += 1\n",
        "    return n\n",
        "fn pair(a: int, b: int):\n",
        "    print(a)\n",
        "    print(b)\n",
        "fn main():\n",
        "    var n = 1\n",
        "    pair(n, bump(mut n))\n",
        "    print(n + bump(mut n))\n",
    ));
}

#[test]
fn wrapped_read_conflicts_carry_exact_spans() {
    // mut first, wrapped read later: primary is the read occurrence.
    let source = concat!(
        "fn pair(mut a: int, b: int):\n",
        "    a += b\n",
        "fn main():\n",
        "    var x = 1\n",
        "    pair(mut x, x + 0)\n",
    );
    let diagnostics = check_full(source);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!(diagnostics[0].code, DiagnosticCode::CONFLICTING_BORROW);
    assert_eq!(span_text(source, &diagnostics[0]), "x");
    assert_eq!(related_text(source, &diagnostics[0]), "mut x");

    // Wrapped read first, mut later: primary is the `mut` operand.
    let source = concat!(
        "fn pair_read_first(a: int, mut b: int):\n",
        "    b += a\n",
        "fn main():\n",
        "    var x = 1\n",
        "    pair_read_first(x + 0, mut x)\n",
    );
    let diagnostics = check_full(source);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!(diagnostics[0].code, DiagnosticCode::CONFLICTING_BORROW);
    assert_eq!(span_text(source, &diagnostics[0]), "mut x");
    assert_eq!(related_text(source, &diagnostics[0]), "x");

    // Nested read-only call argument during a live `mut` operand.
    let source = concat!(
        "fn read_it(n: int) -> int:\n",
        "    return n\n",
        "fn f(mut a: int, b: int):\n",
        "    a += b\n",
        "fn main():\n",
        "    var n = 1\n",
        "    f(mut n, read_it(n))\n",
    );
    let diagnostics = check_full(source);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!(diagnostics[0].code, DiagnosticCode::CONFLICTING_BORROW);
    assert_eq!(span_text(source, &diagnostics[0]), "n");
    assert_eq!(related_text(source, &diagnostics[0]), "mut n");

    // Multiple roots: only the conflicting root is reported.
    let source = concat!(
        "fn pair(mut a: int, b: int):\n",
        "    a += b\n",
        "fn main():\n",
        "    var x = 1\n",
        "    var y = 2\n",
        "    pair(mut x, y + x)\n",
    );
    let diagnostics = check_full(source);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!(span_text(source, &diagnostics[0]), "x");
    assert_eq!(related_text(source, &diagnostics[0]), "mut x");
}

#[test]
fn extra_modified_argument_reports_only_arity_e2010() {
    // A modified argument past the signature arity must not duplicate
    // the arity diagnostic with a second mode `E2010` (review note).
    let source = concat!(
        "fn one(a: int):\n",
        "    print(a)\n",
        "fn main():\n",
        "    var x = 1\n",
        "    one(x, mut x)\n",
    );
    let diagnostics = check_full(source);
    let mode_errors: Vec<_> = diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.code == DiagnosticCode::INVALID_CALL)
        .collect();
    assert_eq!(mode_errors.len(), 1, "{diagnostics:?}");
    assert!(
        mode_errors[0].message.contains("expects 1 argument(s)")
            || mode_errors[0].message.contains("expect"),
        "{}",
        mode_errors[0].message
    );
    // Builtin extra modified argument: arity only, no mode duplicate.
    let codes = check("fn main():\n    var x = 1\n    print(x, mut x)\n");
    assert_eq!(codes, vec!["E2010".to_owned()], "{codes:?}");
}

#[test]
fn index_reads_inside_projection_chains_conflict_with_explicit_modes() {
    // f(mut i, a[i]): the index computation reads `i` during the live
    // exclusive operand (review R3.1).
    let source = concat!(
        "fn f(mut idx: int, s: string):\n",
        "    print(s)\n",
        "fn main():\n",
        "    var a = [\"x\", \"y\"]\n",
        "    var i = 0\n",
        "    f(mut i, a[i])\n",
    );
    let diagnostics = check_full(source);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!(diagnostics[0].code, DiagnosticCode::CONFLICTING_BORROW);
    assert_eq!(span_text(source, &diagnostics[0]), "i");
    assert_eq!(related_text(source, &diagnostics[0]), "mut i");

    // Reverse order: primary is the later `mut` operand.
    let source = concat!(
        "fn f(s: string, mut idx: int):\n",
        "    print(s)\n",
        "fn main():\n",
        "    var a = [\"x\", \"y\"]\n",
        "    var i = 0\n",
        "    f(a[i], mut i)\n",
    );
    let diagnostics = check_full(source);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!(span_text(source, &diagnostics[0]), "mut i");
    assert_eq!(related_text(source, &diagnostics[0]), "i");

    // Field projection over an index also computes the index read.
    let source = concat!(
        "struct Elem:\n",
        "    s: string\n",
        "fn f(mut idx: int, s: string):\n",
        "    print(s)\n",
        "fn main():\n",
        "    var a = [Elem { s: \"x\" }, Elem { s: \"y\" }]\n",
        "    var i = 0\n",
        "    f(mut i, a[i].s)\n",
    );
    let diagnostics = check_full(source);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!(span_text(source, &diagnostics[0]), "i");
    assert_eq!(related_text(source, &diagnostics[0]), "mut i");

    // Nested indices: the inner index read counts too.
    let source = concat!(
        "fn f(mut idx: int, s: string):\n",
        "    print(s)\n",
        "fn main():\n",
        "    var a = [\"x\", \"y\"]\n",
        "    var b = [0, 1]\n",
        "    var i = 0\n",
        "    f(mut i, a[b[i]])\n",
    );
    let diagnostics = check_full(source);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!(span_text(source, &diagnostics[0]), "i");

    // Mutating receiver place: base access is the mutation, but the
    // index computing the receiver still reads `i`.
    let source = concat!(
        "struct Elem:\n",
        "    n: int\n",
        "    fn bump(mut self) -> int:\n",
        "        self.n += 1\n",
        "        return self.n\n",
        "fn f(mut idx: int, v: int):\n",
        "    print(v)\n",
        "fn main():\n",
        "    var a = [Elem { n: 1 }, Elem { n: 2 }]\n",
        "    var i = 0\n",
        "    f(mut i, a[i].bump())\n",
    );
    let diagnostics = check_full(source);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!(span_text(source, &diagnostics[0]), "i");
    assert_eq!(related_text(source, &diagnostics[0]), "mut i");

    // Outer receiver place: a[i].read_m(mut i) reads `i` in the
    // receiver while the explicit `mut` argument is live.
    let source = concat!(
        "struct Elem:\n",
        "    n: int\n",
        "    fn read_m(self, mut other: int) -> int:\n",
        "        return self.n + other\n",
        "fn main():\n",
        "    var a = [Elem { n: 1 }, Elem { n: 2 }]\n",
        "    var i = 0\n",
        "    print(a[i].read_m(mut i))\n",
    );
    let diagnostics = check_full(source);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!(diagnostics[0].code, DiagnosticCode::CONFLICTING_BORROW);

    // Disjoint index root is a clean control.
    expect_clean(concat!(
        "fn f(mut idx: int, s: string):\n",
        "    print(s)\n",
        "fn main():\n",
        "    var a = [\"x\", \"y\"]\n",
        "    var i = 0\n",
        "    var j = 1\n",
        "    f(mut j, a[i])\n",
    ));
}

#[test]
fn buffer_push_target_index_snapshots_before_nested_effects() {
    // Interpretation (documented in CONTRACTS.md): the buffer_push
    // target place — including buffers[i] index computation — is
    // evaluated and loaded before the nested bump_i(mut i) call runs,
    // so the completed index snapshot is legal, exactly like the
    // ADR-009 completed scalar read. A nested effect on the *buffers*
    // root itself would still conflict via the held rule.
    expect_clean(concat!(
        "fn bump_i(mut i: int) -> u8:\n",
        "    i += 1\n",
        "    return 65\n",
        "fn main():\n",
        "    var buffers = [buffer_new(), buffer_new()]\n",
        "    var i = 0\n",
        "    buffer_push(buffers[i], bump_i(mut i))\n",
        "    print(i)\n",
    ));
    expect_codes(
        concat!(
            "fn bump_buffers(mut bs: [buffer; 2]) -> u8:\n",
            "    buffer_push(bs[0], 66)\n",
            "    return 65\n",
            "fn main():\n",
            "    var buffers = [buffer_new(), buffer_new()]\n",
            "    var i = 0\n",
            "    buffer_push(buffers[i], bump_buffers(mut buffers))\n",
        ),
        &["E2021"],
    );
}

#[test]
fn wrong_take_modifier_wording_says_move_not_take() {
    // Declaration spelling is `take`, argument spelling is `move`
    // (review R3.2): diagnostics about a written argument say `move`.
    let source = concat!(
        "fn read_twice(s: string):\n",
        "    print(s)\n",
        "    print(s)\n",
        "fn main():\n",
        "    var s = \"x\"\n",
        "    read_twice(move s)\n",
    );
    let diagnostics = check_full(source);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert!(
        diagnostics[0]
            .message
            .contains("remove the `move` modifier"),
        "{}",
        diagnostics[0].message
    );
    assert!(
        !diagnostics[0].message.contains("`take`"),
        "{}",
        diagnostics[0].message
    );
    let source = "fn main():\n    var s = \"x\"\n    print(move s)\n";
    let diagnostics = check_full(source);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert!(
        diagnostics[0]
            .message
            .contains("does not accept a `move` argument"),
        "{}",
        diagnostics[0].message
    );
}

#[test]
fn extra_operands_report_only_arity_without_e2021() {
    // Exact full diagnostic lists (review R3.3): extra operands are
    // covered by the arity `E2010` alone — no `E2021` cascade from
    // direct, wrapped-read, or held-root overlap checks.
    let source = concat!(
        "fn one(a: int):\n",
        "    print(a)\n",
        "fn main():\n",
        "    var x = 1\n",
        "    one(x, mut x)\n",
    );
    let codes: Vec<String> = check_full(source)
        .iter()
        .map(|diagnostic| diagnostic.code.as_str().to_owned())
        .collect();
    assert_eq!(codes, vec!["E2010".to_owned()]);

    let source = concat!(
        "struct Counter:\n",
        "    n: int\n",
        "    fn add(mut self, amount: int):\n",
        "        self.n += amount\n",
        "fn main():\n",
        "    var c = Counter { n: 0 }\n",
        "    var x = 1\n",
        "    c.add(x, mut x)\n",
    );
    let codes: Vec<String> = check_full(source)
        .iter()
        .map(|diagnostic| diagnostic.code.as_str().to_owned())
        .collect();
    assert_eq!(codes, vec!["E2010".to_owned()]);

    // Held-root path: a nested mutating call in the extra operand
    // must not cascade either.
    let source = concat!(
        "fn bump(mut n: int) -> int:\n",
        "    n += 1\n",
        "    return n\n",
        "fn one(a: int):\n",
        "    print(a)\n",
        "fn main():\n",
        "    var x = 1\n",
        "    one(x, bump(mut x))\n",
    );
    let codes: Vec<String> = check_full(source)
        .iter()
        .map(|diagnostic| diagnostic.code.as_str().to_owned())
        .collect();
    assert_eq!(codes, vec!["E2010".to_owned()]);
}

#[test]
fn contextual_take_and_move_identifiers_still_parse_as_names() {
    expect_clean(concat!(
        "fn id(take: int) -> int:\n",
        "    return take\n",
        "fn main():\n",
        "    var move = 1\n",
        "    var take = 2\n",
        "    print(move)\n",
        "    print(take + 1)\n",
        "    print(id(move))\n",
    ));
}
